//! Binary per-pixel material assignment: never interpolate categorical LabPBR bytes.
use super::{Material,Kind,specular,MAX_PIXELS,pixel_effects,Region,pixel_sheet,Project};
use anyhow::{bail,Result};
use eframe::egui::{self,TextureHandle,Ui};
use image::{Rgba,RgbaImage};

const HISTORY_STEPS:usize=16;
const HISTORY_BYTES:usize=16*1024*1024;
#[derive(Default)]
pub(super) struct Mask{
    dims:Option<(u32,u32)>,bits:Vec<u8>,x:u32,y:u32,tolerance:u8,remove:bool,
    texture:Option<TextureHandle>,undo:Vec<Vec<u8>>,redo:Vec<Vec<u8>>,brush:u32,last:Option<(u32,u32)>,stroke_saved:bool,notice:Option<String>,
}
impl Mask{
    pub(super) fn reset(&mut self){*self=Self::default();}
    pub(super) fn snapshot(&self,im:&RgbaImage)->Result<Vec<u8>>{
        validate_mask(im,self)?;
        if self.dims.is_none(){return Ok(vec![]);}
        if self.bits.iter().all(|&v|v==0){return Ok(vec![]);}
        Ok(self.bits.clone())
    }
    pub(super) fn from_snapshot(im:&RgbaImage,bits:Vec<u8>)->Result<Self>{
        let(w,h)=im.dimensions();
        if w==0||h==0||w as u64*h as u64>MAX_PIXELS{bail!("Invalid mask source size");}
        if bits.is_empty(){return Ok(Self::default());}
        if bits.len()!=(w*h)as usize||bits.iter().zip(im.pixels()).any(|(&v,p)|v>1||v==1&&p[3]==0){bail!("Invalid stored mask bits");}
        Ok(Self{dims:Some((w,h)),bits,..Self::default()})
    }
    fn ensure(&mut self,im:&RgbaImage)->bool{
        let(w,h)=im.dimensions();
        if w==0||h==0||w as u64*h as u64>MAX_PIXELS{return false;}
        if self.dims!=Some((w,h)){
            self.bits=vec![0;(w*h)as usize];self.dims=Some((w,h));self.texture=None;
            self.undo.clear();self.redo.clear();self.end_stroke();
        }
        true
    }
    fn push(history:&mut Vec<Vec<u8>>,bits:Vec<u8>){
        history.push(bits);
        while history.len()>HISTORY_STEPS||history.iter().map(Vec::len).sum::<usize>()>HISTORY_BYTES{history.remove(0);}
    }
    fn record(&mut self,before:Vec<u8>){Self::push(&mut self.undo,before);self.redo.clear();}
    fn end_stroke(&mut self){self.last=None;self.stroke_saved=false;}
    fn restore(&mut self,redo:bool)->bool{
        self.end_stroke();
        let(from,to)=if redo{(&mut self.redo,&mut self.undo)}else{(&mut self.undo,&mut self.redo)};
        let Some(bits)=from.pop()else{return false;};
        Self::push(to,std::mem::replace(&mut self.bits,bits));self.texture=None;true
    }
    fn edit(&mut self,im:&RgbaImage,mut f:impl FnMut(u32,u32,Rgba<u8>,bool)->bool)->bool{
        self.end_stroke();
        if !self.ensure(im){return false;}
        let w=im.width();
        let before=self.bits.clone();
        let mut changed=false;
        for (x,y,p) in im.enumerate_pixels(){
            let i=(y*w+x)as usize;let old=self.bits[i]!=0;
            let next=p[3]!=0&&f(x,y,*p,old);
            changed|=old!=next;self.bits[i]=u8::from(next);
        }
        if changed{self.record(before);self.texture=None;}
        changed
    }
    fn region(&mut self,im:&RgbaImage,q:Region,remove:bool)->bool{
        if !q.fits(im.dimensions()){return false;}
        self.edit(im,|x,y,_,old|if q.contains(x,y){!remove}else{old})
    }
    fn color(&mut self,im:&RgbaImage,x:u32,y:u32,tolerance:u8,remove:bool)->bool{
        if x>=im.width()||y>=im.height(){return false;}
        let c=*im.get_pixel(x,y);if c[3]==0{return false;}
        self.edit(im,|_,_,p,old|{
            if (0..3).all(|i|p[i].abs_diff(c[i])<=tolerance){!remove}else{old}
        })
    }
    fn selected(&self,x:u32,y:u32,w:u32)->bool{
        self.bits.get((y*w+x)as usize).is_some_and(|&v|v!=0)
    }
    // Integer line interpolation fills gaps between pointer events; one history entry per stroke.
    fn stroke(&mut self,im:&RgbaImage,to:(u32,u32),diameter:u32,remove:bool)->bool{
        if !self.ensure(im)||to.0>=im.width()||to.1>=im.height(){return false;}
        let(w,h)=im.dimensions();
        let from=self.last.unwrap_or(to);self.last=Some(to);
        let before=if self.stroke_saved{None}else{Some(self.bits.clone())};
        let(mut x,mut y)=(from.0 as i64,from.1 as i64);
        let(tx,ty)=(to.0 as i64,to.1 as i64);
        let dx=(tx-x).abs();let dy=-(ty-y).abs();
        let sx=if x<tx{1}else{-1};let sy=if y<ty{1}else{-1};let mut err=dx+dy;
        let diameter=diameter.clamp(1,16) as i64;let lo=-(diameter/2);let hi=lo+diameter;
        let mut changed=false;
        loop{
            for yy in (y+lo).max(0)..(y+hi).min(h as i64){
                for xx in (x+lo).max(0)..(x+hi).min(w as i64){
                    let(xx,yy)=(xx as u32,yy as u32);
                    if im.get_pixel(xx,yy)[3]==0{continue;}
                    let i=(yy*w+xx)as usize;let v=u8::from(!remove);
                    changed|=self.bits[i]!=v;self.bits[i]=v;
                }
            }
            if x==tx&&y==ty{break;}
            let e=2*err;if e>=dy{err+=dy;x+=sx;}if e<=dx{err+=dx;y+=sy;}
        }
        if changed{
            if let Some(before)=before{self.record(before);self.stroke_saved=true;}
            self.texture=None;
        }
        changed
    }
    fn mask_image(&self,im:&RgbaImage)->RgbaImage{
        RgbaImage::from_fn(im.width(),im.height(),|x,y|{
            let v=if self.selected(x,y,im.width())&&im.get_pixel(x,y)[3]!=0{255}else{0};
            Rgba([v,v,v,255])
        })
    }
    fn import(&mut self,im:&RgbaImage,mask:&RgbaImage)->Result<bool>{
        if im.dimensions()!=mask.dimensions()||im.width()==0||im.height()==0||im.width() as u64*im.height() as u64>MAX_PIXELS{bail!("Mask dimensions must match source");}
        for p in mask.pixels(){
            if p[3]!=255||!matches!(p[0],0|255)||p[1]!=p[0]||p[2]!=p[0]{bail!("Mask must contain opaque black/white pixels only");}
        }
        Ok(self.edit(im,|x,y,_,_|mask.get_pixel(x,y)[0]==255))
    }
    pub(super) fn show(&mut self,ui:&mut Ui,im:&RgbaImage,selection:Option<Region>,project:&Project,name:&str,suffix:&str)->bool{
        let(w,h)=im.dimensions();
        if w==0||h==0||w as u64*h as u64>MAX_PIXELS{return false;}
        let mut changed=false;
        self.ensure(im);self.brush=self.brush.clamp(1,16);
        if !ui.input(|i|i.pointer.primary_down()){self.end_stroke();}
        self.x=self.x.min(w-1);self.y=self.y.min(h-1);
        ui.weak("픽셀 편집기의 선택 영역 또는 좌표/색상으로 마스크 추가·제거. 원본 픽셀 수정 시 마스크 초기화.");
        ui.horizontal_wrapped(|ui|{
            ui.selectable_value(&mut self.remove,false,"추가");
            ui.selectable_value(&mut self.remove,true,"제거");
            if ui.add_enabled(selection.is_some_and(|q|q.fits((w,h))),egui::Button::new("현재 선택 영역")).clicked(){
                if let Some(q)=selection{changed|=self.region(im,q,self.remove);}
            }
        });
        ui.horizontal_wrapped(|ui|{
            ui.label("X");ui.add(egui::DragValue::new(&mut self.x).range(0..=w-1));
            ui.label("Y");ui.add(egui::DragValue::new(&mut self.y).range(0..=h-1));
            if ui.button("이 픽셀").clicked(){changed|=self.region(im,Region{x:self.x,y:self.y,w:1,h:1},self.remove);}
        });
        ui.horizontal_wrapped(|ui|{
            ui.add(egui::Slider::new(&mut self.tolerance,0..=255).text("RGB 허용 오차"));
            if ui.add_enabled(im.get_pixel(self.x,self.y)[3]!=0,egui::Button::new("같은 색상")).clicked(){
                changed|=self.color(im,self.x,self.y,self.tolerance,self.remove);
            }
        });
        ui.horizontal_wrapped(|ui|{
            if ui.button("전체 선택").clicked(){changed|=self.edit(im,|_,_,_,_|true);}
            if ui.button("반전").clicked(){changed|=self.edit(im,|_,_,_,old|!old);}
            if ui.button("비우기").clicked(){changed|=self.edit(im,|_,_,_,_|false);}
        });
        ui.horizontal_wrapped(|ui|{
            if ui.add_enabled(!self.undo.is_empty(),egui::Button::new("마스크 실행 취소")).clicked(){changed|=self.restore(false);}
            if ui.add_enabled(!self.redo.is_empty(),egui::Button::new("마스크 다시 실행")).clicked(){changed|=self.restore(true);}
            ui.add(egui::Slider::new(&mut self.brush,1..=16).text("브러시 px"));
        });
        ui.horizontal_wrapped(|ui|{
            if ui.button("마스크 PNG 가져오기").clicked(){
                if let Some(path)=rfd::FileDialog::new().add_filter("PNG",&["png"]).pick_file(){
                    self.notice=Some(match pixel_sheet::read_frame(&path).and_then(|v|self.import(im,&v)){
                        Ok(v)=>{changed|=v;"마스크 읽기 완료".into()},Err(e)=>format!("가져오기 실패: {e:#}")
                    });
                }
            }
            if ui.button("마스크 PNG 외부 저장").clicked(){
                let stem=name.rsplit('/').next().unwrap_or("texture.png").strip_suffix(".png").unwrap_or("texture");
                if let Some(path)=rfd::FileDialog::new().add_filter("PNG",&["png"]).set_file_name(format!("{stem}-{suffix}-material-mask.png")).save_file(){
                    self.notice=Some(match pixel_sheet::export_frame(&project.dir,&path,&self.mask_image(im)){
                        Ok(())=>"마스크 저장 완료".into(),Err(e)=>format!("저장 실패: {e:#}")
                    });
                }
            }
        });
        if let Some(n)=&self.notice{ui.label(n);}
        ui.weak("마스크 PNG: 원본과 동일 크기의 불투명 흑백만 허용. 같은 크기라도 다른 텍스처에 적용할 수 있으니 확인하세요.");
        let count=self.bits.iter().filter(|&&v|v!=0).count();
        ui.label(format!("선택 픽셀 {count}개 / {}",w*h));
        if self.texture.is_none(){
            let mask=RgbaImage::from_fn(w,h,|x,y|{
                let p=*im.get_pixel(x,y);
                if self.selected(x,y,w){Rgba([255,100,40,255])}
                else if p[3]==0{Rgba([0,0,0,0])}
                else{Rgba([p[0]/3,p[1]/3,p[2]/3,255])}
            });
            let q=Region{x:0,y:0,w,h};
            pixel_effects::upload(ui,&mut self.texture,"labpbr-mask-preview",&pixel_effects::sample(&mask,q));
        }
        if let Some(t)=&self.texture{
            let side=ui.available_width().clamp(48.,320.);
            let size=egui::vec2(w as f32,h as f32)*(side/w.max(h) as f32);
            let (rect,response)=ui.allocate_exact_size(size,egui::Sense::click_and_drag());
            let painter=ui.painter_at(rect);
            painter.rect_filled(rect,0.,egui::Color32::from_gray(85));
            painter.image(t.id(),rect,egui::Rect::from_min_max(egui::Pos2::ZERO,egui::pos2(1.,1.)),egui::Color32::WHITE);
            if response.drag_started(){self.end_stroke();}
            if response.clicked()||response.drag_started()||response.dragged(){
                if let Some(pos)=response.interact_pointer_pos(){
                    let x=(((pos.x-rect.left())/rect.width()*w as f32).floor().max(0.) as u32).min(w-1);
                    let y=(((pos.y-rect.top())/rect.height()*h as f32).floor().max(0.) as u32).min(h-1);
                    changed|=self.stroke(im,(x,y),self.brush,self.remove);
                }
            }
            if response.clicked()||response.drag_stopped(){self.end_stroke();}
        }
        ui.weak("캔버스 클릭/드래그로 직접 추가·제거. 주황색 = 재정의 영역. 큰 텍스처의 정밀 선택은 좌표 입력을 사용하세요.");
        changed
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq,serde::Serialize,serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NormalOverride{
    pub(super) ao_enabled:bool,pub(super) ao:u8,
    pub(super) height_enabled:bool,pub(super) luma:bool,pub(super) fixed_height:u8,
}
impl Default for NormalOverride{
    fn default()->Self{Self{ao_enabled:true,ao:128,height_enabled:false,luma:false,fixed_height:255}}
}
fn validate_mask(im:&RgbaImage,mask:&Mask)->Result<()>{
    let(w,h)=im.dimensions();
    if w==0||h==0||w as u64*h as u64>MAX_PIXELS{bail!("Invalid masked source");}
    if mask.dims.is_some_and(|d|d!=(w,h))||mask.dims.is_some()&&mask.bits.len()!=(w*h)as usize||mask.dims.is_none()&&!mask.bits.is_empty(){bail!("Mask dimensions changed");}
    Ok(())
}
#[cfg(test)]
pub(super) fn pack_normal_masked(im:&RgbaImage,base:Material,alt:NormalOverride,mask:&Mask)->Result<RgbaImage>{pack_normal_masked_grid(im,base,alt,mask,None)}
pub(super) fn pack_normal_masked_grid(im:&RgbaImage,base:Material,alt:NormalOverride,mask:&Mask,grid:super::FrameSize)->Result<RgbaImage>{
    validate_mask(im,mask)?;
    if base.kind!=Kind::Normal||alt.height_enabled&&!alt.luma&&alt.fixed_height==0{bail!("Invalid normal override");}
    let mut out=super::pack_grid(im,base,grid)?;
    let w=im.width();
    for (x,y,p) in out.enumerate_pixels_mut(){
        let src=*im.get_pixel(x,y);
        if src[3]==0||!mask.selected(x,y,w){continue;}
        if alt.ao_enabled{p[2]=alt.ao;}
        if alt.height_enabled{
            p[3]=if alt.luma{super::height(src,base.invert).max(1)}else{alt.fixed_height};
        }
    }
    Ok(out)
}
pub(super) fn pack_masked(im:&RgbaImage,base:Material,alternate:Material,mask:&Mask)->Result<RgbaImage>{
    let(w,h)=im.dimensions();
    validate_mask(im,mask)?;
    if base.kind!=Kind::Specular{bail!("Invalid masked specular source");}
    let a=specular(base)?;let b=specular(alternate)?;
    Ok(RgbaImage::from_fn(w,h,|x,y|if im.get_pixel(x,y)[3]==0{Rgba([0,10,0,255])}else if mask.selected(x,y,w){b}else{a}))
}
#[cfg(test)]
mod tests{
    use super::*;
    fn source()->RgbaImage{RgbaImage::from_fn(3,2,|x,y|if x==2&&y==1{Rgba([100,20,30,0])}else if x==0{Rgba([100,20,30,255])}else{Rgba([110,22,30,255])})}
    #[test]fn region_add_remove_and_transparent_exclusion(){
        let im=source();let mut m=Mask::default();
        assert!(m.region(&im,Region{x:0,y:0,w:3,h:2},false));
        assert_eq!(m.bits.iter().filter(|&&v|v!=0).count(),5);
        assert!(m.region(&im,Region{x:0,y:0,w:1,h:1},true));
        assert!(!m.selected(0,0,3));assert!(m.selected(0,1,3));assert!(!m.selected(2,1,3));
        assert!(!m.region(&im,Region{x:3,y:0,w:1,h:1},false));
    }
    #[test]fn color_tolerance_and_removal(){
        let im=source();let mut m=Mask::default();
        assert!(m.color(&im,0,0,0,false));assert_eq!(m.bits,[1,0,0,1,0,0]);
        assert!(m.color(&im,0,0,10,false));assert_eq!(m.bits,[1,1,1,1,1,0]);
        assert!(m.color(&im,0,0,0,true));assert_eq!(m.bits,[0,1,1,0,1,0]);
        assert!(!m.color(&im,2,1,255,false));
    }
    #[test]fn invert_excludes_alpha_and_reset(){
        let im=source();let mut m=Mask::default();
        m.region(&im,Region{x:0,y:0,w:1,h:1},false);
        m.edit(&im,|_,_,_,old|!old);assert_eq!(m.bits,[0,1,1,1,1,0]);
        m.reset();assert!(m.bits.is_empty()&&m.dims.is_none());
    }
    #[test]fn packed_materials_use_exact_bytes_without_blending(){
        let im=source();let mut m=Mask::default();m.region(&im,Region{x:0,y:0,w:1,h:2},false);
        let a=Material{kind:Kind::Specular,..Default::default()};
        let b=Material{metal:true,metal_id:231,emission_enabled:true,emission:254,..a};
        let out=pack_masked(&im,a,b,&m).unwrap();
        assert_eq!(*out.get_pixel(0,0),specular(b).unwrap());
        assert_eq!(*out.get_pixel(1,0),specular(a).unwrap());
        assert_eq!(out.get_pixel(2,1).0,[0,10,0,255]);
        assert_eq!(out,pack_masked(&im,a,b,&m).unwrap());
        assert_eq!(pack_masked(&im,a,b,&Mask::default()).unwrap(),super::super::pack(&im,a).unwrap());
    }
    #[test]fn stroke_interpolates_and_undo_groups(){
        let im=RgbaImage::from_pixel(8,2,Rgba([50,50,50,255]));
        let mut m=Mask::default();
        assert!(m.stroke(&im,(0,0),1,false));assert!(m.stroke(&im,(7,0),1,false));m.end_stroke();
        assert_eq!(&m.bits[..8],&[1;8]);assert_eq!(m.undo.len(),1);
        assert!(m.restore(false));assert_eq!(&m.bits[..8],&[0;8]);
        assert!(m.restore(true));assert_eq!(&m.bits[..8],&[1;8]);
        assert!(m.stroke(&im,(2,0),1,true));m.end_stroke();assert!(!m.selected(2,0,8));
    }
    #[test]fn brush_clips_and_excludes_transparency(){
        let im=source();let mut m=Mask::default();
        assert!(m.stroke(&im,(2,1),16,false));m.end_stroke();
        assert_eq!(m.bits,[1,1,1,1,1,0]);
        assert!(!m.stroke(&im,(3,1),1,false));
    }
    #[test]fn history_bounded_and_redo_cleared(){
        let im=source();let mut m=Mask::default();
        for _ in 0..32{m.edit(&im,|_,_,_,v|!v);}
        assert_eq!(m.undo.len(),HISTORY_STEPS);assert!(m.restore(false));
        assert!(m.edit(&im,|_,_,_,v|!v));assert!(m.redo.is_empty());
    }
    #[test]fn mask_import_export_exact_and_undoable(){
        let im=source();let mut m=Mask::default();m.color(&im,0,0,0,false);
        let png=m.mask_image(&im);let mut n=Mask::default();
        assert!(n.import(&im,&png).unwrap());assert_eq!(n.bits,m.bits);
        assert!(!n.import(&im,&png).unwrap());assert!(n.restore(false));assert!(n.bits.iter().all(|&v|v==0));
        assert!(n.import(&im,&RgbaImage::new(3,2)).is_err());
        assert!(n.import(&im,&RgbaImage::from_pixel(3,2,Rgba([128,128,128,255]))).is_err());
        assert!(n.import(&im,&RgbaImage::from_pixel(2,3,Rgba([255;4]))).is_err());
        assert!(n.import(&im,&RgbaImage::from_pixel(3,2,Rgba([255;4]))).unwrap());assert!(!n.selected(2,1,3));
    }
    #[test]fn mask_png_file_roundtrip(){
        let im=source();let mut m=Mask::default();m.color(&im,0,0,0,false);
        let dir=tempfile::tempdir().unwrap();let root=dir.path().join("project");std::fs::create_dir(&root).unwrap();
        let path=dir.path().join("mask.png");pixel_sheet::export_frame(&root,&path,&m.mask_image(&im)).unwrap();
        let mut n=Mask::default();assert!(n.import(&im,&pixel_sheet::read_frame(&path).unwrap()).unwrap());assert_eq!(m.bits,n.bits);
        assert!(pixel_sheet::export_frame(&root,&path,&m.mask_image(&im)).is_err());
    }
    #[test]fn normal_mask_changes_only_selected_ba(){
        let im=source();let mut m=Mask::default();
        m.region(&im,Region{x:0,y:0,w:1,h:2},false);
        let base=Material::default();
        let plain=super::super::pack(&im,base).unwrap();
        let alt=NormalOverride{ao_enabled:true,ao:17,height_enabled:true,luma:false,fixed_height:31};
        let out=pack_normal_masked(&im,base,alt,&m).unwrap();
        for (x,y,p) in out.enumerate_pixels(){
            let q=plain.get_pixel(x,y);
            assert_eq!(&p.0[..2],&q.0[..2]);
            if x==0{assert_eq!(&p.0[2..],&[17,31]);}else{assert_eq!(p,q);}
        }
        assert_eq!(out.get_pixel(2,1).0,[128,128,255,255]);
    }
    #[test]fn normal_override_channels_independent_and_luma_inversion(){
        let im=source();let mut m=Mask::default();m.edit(&im,|_,_,_,_|true);
        let base=Material{height_from_luma:false,invert:true,..Default::default()};
        let plain=super::super::pack(&im,base).unwrap();
        let alt=NormalOverride{ao_enabled:false,height_enabled:true,luma:true,..Default::default()};
        let out=pack_normal_masked(&im,base,alt,&m).unwrap();
        assert_eq!(out.get_pixel(0,0)[2],plain.get_pixel(0,0)[2]);
        assert_eq!(out.get_pixel(0,0)[3],super::super::height(*im.get_pixel(0,0),true).max(1));
        let ao=NormalOverride{ao:0,..Default::default()};
        assert_eq!(pack_normal_masked(&im,base,ao,&m).unwrap().get_pixel(0,0)[3],255);
    }
    #[test]fn masked_normal_uses_frame_local_gradients(){
        let im=RgbaImage::from_fn(2,4,|_,y|{let v=if y<2{10}else{220};Rgba([v,v,v,255])});
        let mut m=Mask::default();m.region(&im,Region{x:0,y:2,w:2,h:2},false);
        let base=Material{ao:255,wrap:true,..Default::default()};
        let alt=NormalOverride{ao:20,..Default::default()};
        let out=pack_normal_masked_grid(&im,base,alt,&m,Some((2,2))).unwrap();
        for (_,y,p) in out.enumerate_pixels(){assert_eq!(p.0,[128,128,if y<2{255}else{20},if y<2{10}else{220}]);}
    }
    #[test]fn normal_mask_empty_disabled_invalid(){
        let im=source();let mut m=Mask::default();
        let base=Material::default();
        let plain=super::super::pack(&im,base).unwrap();
        assert_eq!(pack_normal_masked(&im,base,NormalOverride::default(),&m).unwrap(),plain);
        m.edit(&im,|_,_,_,_|true);
        let disabled=NormalOverride{ao_enabled:false,height_enabled:false,..Default::default()};
        assert_eq!(pack_normal_masked(&im,base,disabled,&m).unwrap(),plain);
        assert!(pack_normal_masked(&im,base,NormalOverride{height_enabled:true,fixed_height:0,..Default::default()},&m).is_err());
        assert!(pack_normal_masked(&RgbaImage::new(2,3),base,disabled,&m).is_err());
        assert!(pack_normal_masked(&im,Material{kind:Kind::Specular,..base},disabled,&m).is_err());
    }
    #[test]fn separate_normal_specular_mask_state(){
        let im=source();let mut n=Mask::default();let mut s=Mask::default();
        n.region(&im,Region{x:0,y:0,w:1,h:1},false);
        s.region(&im,Region{x:1,y:0,w:1,h:1},false);
        assert!(n.selected(0,0,3)&&!n.selected(1,0,3));
        assert!(s.selected(1,0,3)&&!s.selected(0,0,3));
        n.restore(false);assert!(s.selected(1,0,3));
    }
    #[test]fn stale_dimensions_and_budget_rejected(){
        let im=source();let mut m=Mask::default();m.edit(&im,|_,_,_,_|true);
        let a=Material{kind:Kind::Specular,..Default::default()};
        assert!(pack_masked(&RgbaImage::new(2,3),a,a,&m).is_err());
        assert!(pack_masked(&RgbaImage::new(1025,1024),a,a,&Mask::default()).is_err());
    }
}
