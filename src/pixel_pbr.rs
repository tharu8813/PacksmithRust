//! Generic height and tangent-space normal map drafts, never editing the source.
use super::{Pixel,pixel_effects,pixel_selection::Region,pixel_sheet};
use crate::{core::Project,animation::{self,Animation}};
use serde_json::Value;
use eframe::egui::{self,Color32,TextureHandle,Ui};
use image::{Rgba,RgbaImage};
use anyhow::{bail,Result};
#[path="pixel_labpbr.rs"]
mod lab;
const MAX_PIXELS:u64=1024*1024;
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
enum Map{Height,#[default] Normal}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Params{map:Map,strength:u32,invert_height:bool,flip_y:bool,wrap:bool}
impl Default for Params{fn default()->Self{Self{map:Map::Normal,strength:100,invert_height:false,flip_y:false,wrap:false}}}
fn height(p:Rgba<u8>,invert:bool)->u8{
    // Integer approximation of Rec.709 luma on encoded RGB, not physical height.
    let v=((54*p[0] as u32+183*p[1] as u32+19*p[2] as u32+128)/256) as u8;
    if invert{255-v}else{v}
}
fn coordinate(i:i64,n:u32,wrap:bool)->u32{
    if wrap{i.rem_euclid(n as i64) as u32}else{i.clamp(0,n as i64-1) as u32}
}
fn channel(x:f32)->u8{((x*0.5+0.5)*255.).round().clamp(0.,255.) as u8}
type FrameSize=Option<(u32,u32)>;
fn frame_size(meta:Option<&Value>,w:u32,h:u32)->Result<FrameSize>{
    Ok(match meta{Some(v)=>Animation::parse(v,w,h)?.map(|a|(a.width,a.height)),None=>None})
}
fn generate(im:&RgbaImage,p:Params)->Result<RgbaImage>{generate_grid(im,p,None)}
fn generate_grid(im:&RgbaImage,p:Params,grid:FrameSize)->Result<RgbaImage>{
    let(w,h)=im.dimensions();
    if w==0||h==0||w as u64*h as u64>MAX_PIXELS{bail!("PBR generation exceeds 1048576 pixels");}
    if p.strength>800{bail!("Invalid normal strength");}
    let(fw,fh)=grid.unwrap_or((w,h));
    if fw==0||fh==0||w%fw!=0||h%fh!=0||(w/fw)as u64*(h/fh)as u64>4096{bail!("Invalid PBR frame grid");}
    let sample=|x:i64,y:i64,ox:u32,oy:u32,center:u8|{
        let v=*im.get_pixel(ox+coordinate(x,fw,p.wrap),oy+coordinate(y,fh,p.wrap));
        if v[3]==0{center}else{height(v,p.invert_height)}
    };
    Ok(RgbaImage::from_fn(w,h,|x,y|{
        let src=*im.get_pixel(x,y);
        let c=height(src,p.invert_height);
        if p.map==Map::Height{return Rgba([if src[3]==0{0}else{c},if src[3]==0{0}else{c},if src[3]==0{0}else{c},src[3]]);}
        if src[3]==0{return Rgba([128,128,255,0]);}
        let(ox,oy)=(x/fw*fw,y/fh*fh);
        let(x,y)=((x-ox)as i64,(y-oy)as i64);
        let scale=p.strength as f32/100./255.;
        let dx=(sample(x+1,y,ox,oy,c) as f32-sample(x-1,y,ox,oy,c) as f32)*scale;
        let dy=(sample(x,y+1,ox,oy,c) as f32-sample(x,y-1,ox,oy,c) as f32)*scale;
        // X points right, Y points up by default; flip Y for other conventions.
        let nx=-dx;let ny=if p.flip_y{-dy}else{dy};
        let inv=1./(nx*nx+ny*ny+1.).sqrt();
        Rgba([channel(nx*inv),channel(ny*inv),channel(inv),src[3]])
    }))
}
#[derive(Default)]
pub(super) struct Pbr{
    params:Params,output:Option<RgbaImage>,texture:Option<TextureHandle>,notice:Option<String>,lab:lab::Lab,
    local_meta:Option<Result<Option<Value>,String>>,layout:Option<Result<FrameSize,String>>,
}
impl Pbr{
    pub(super) fn invalidate(&mut self){self.clear_generic();self.lab.invalidate();}
    fn clear_generic(&mut self){self.output=None;self.texture=None;self.notice=None;}
}
impl Pixel{
    pub(crate) fn pbr_ui(&mut self,ui:&mut Ui,project:&Project,name:&str,saved:Option<&[u8]>,open_names:&[&str],meta:Option<&Value>,has_meta:bool)->bool{
        // Reuse the current composite; no layer, undo, selection or file mutation.
        if !name.split('/').nth(2).is_some_and(|s|s=="textures")||!name.starts_with("assets/"){return false;}
        let s=&mut self.pbr;
        if has_meta||meta.is_some(){
            if ui.small_button("PBR 애니메이션 설정 다시 읽기").clicked(){s.local_meta=None;s.layout=None;s.clear_generic();s.lab.clear_output();}
        }else{s.local_meta=None;}
        let layout=if let Some(v)=meta{
            frame_size(Some(v),self.image.width(),self.image.height()).map_err(|e|e.to_string())
        }else if has_meta{
            if open_names.iter().any(|n|*n==format!("{name}.mcmeta")){Err("열린 메타데이터가 JSON이 아닙니다.".into())}
            else{
                if s.local_meta.is_none(){s.local_meta=Some(animation::load(project,&format!("{name}.mcmeta")).map_err(|e|format!("{e:#}")));}
                match s.local_meta.as_ref().unwrap(){
                    Ok(Some(v))=>frame_size(Some(v),self.image.width(),self.image.height()).map_err(|e|e.to_string()),
                    Ok(None)=>Err("애니메이션 설정을 로컬에서 읽을 수 없습니다.".into()),
                    Err(e)=>Err(e.clone()),
                }
            }
        }else{Ok(None)};
        if s.layout.as_ref()!=Some(&layout){s.clear_generic();s.lab.clear_output();s.layout=Some(layout.clone());}
        match &layout{
            Ok(Some((w,h)))=>{ui.weak(format!("PBR 프레임 경계: {w} × {h} px · 물리 프레임별 계산"));},
            Err(e)=>{ui.colored_label(Color32::YELLOW,format!("PBR 생성 중지: {e}"));},
            _=>{},
        }
        let grid=layout.as_ref().ok().copied().flatten();
        let valid=layout.is_ok();
        let publish_meta=if grid.is_some()&&meta.is_none(){s.local_meta.as_ref().and_then(|r|r.as_ref().ok()).and_then(|v|v.as_ref()).cloned()}else{None};
        egui::CollapsingHeader::new("PBR 텍스처 생성 (기본 맵)").default_open(false).show(ui,|ui|{
            let s=&mut self.pbr;
            let before=s.params;
            ui.horizontal_wrapped(|ui|{
                ui.selectable_value(&mut s.params.map,Map::Normal,"노멀맵 (RGB)");
                ui.selectable_value(&mut s.params.map,Map::Height,"높이맵");
                ui.checkbox(&mut s.params.invert_height,"높이 반전");
            });
            if s.params.map==Map::Normal{
                ui.add(egui::Slider::new(&mut s.params.strength,0..=800).text("강도 %"));
                ui.horizontal_wrapped(|ui|{
                    ui.checkbox(&mut s.params.flip_y,"Y 방향 반전");
                    ui.checkbox(&mut s.params.wrap,"반복 타일 경계");
                });
            }
            if before!=s.params{s.clear_generic();}
            ui.weak("현재 합성 이미지의 밝기 기반 추정 · 투명도 유지 · 일반 RGB/그레이스케일 PNG");
            ui.weak("프레임 경계 내부에서 샘플링합니다. 이 기본 맵은 LabPBR 채널 패킹이 아닙니다.");
            let(w,h)=self.image.dimensions();let allowed=valid&&w>0&&h>0&&w as u64*h as u64<=MAX_PIXELS;
            if w as u64*h as u64>MAX_PIXELS{ui.colored_label(Color32::YELLOW,"생성 한도: 1,048,576 픽셀");}
            if ui.add_enabled(allowed,egui::Button::new("미리보기 생성")).clicked(){
                s.clear_generic();
                match generate_grid(&self.image,s.params,grid){
                    Ok(out)=>{
                        let q=Region{x:0,y:0,w,h};
                        pixel_effects::upload(ui,&mut s.texture,"pbr-map-preview",&pixel_effects::sample(&out,q));
                        s.output=Some(out);
                    },
                    Err(e)=>s.notice=Some(format!("생성 실패: {e:#}"))
                }
            }
            if let Some(t)=&s.texture{pixel_effects::show_texture(ui,t,ui.available_width().clamp(48.,192.));}
            if let Some(out)=&s.output{
                ui.label(format!("{} × {} px · 원본 크기",out.width(),out.height()));
                if ui.button("외부 PNG로 저장").clicked(){
                    let stem=name.rsplit('/').next().unwrap_or("texture.png").strip_suffix(".png").unwrap_or("texture");
                    let suffix=if s.params.map==Map::Normal{"normal"}else{"height"};
                    if let Some(path)=rfd::FileDialog::new().add_filter("PNG",&["png"]).set_file_name(format!("{stem}-{suffix}.png")).save_file(){
                        s.notice=Some(match pixel_sheet::export_frame(&project.dir,&path,out){
                            Ok(())=>"PNG 저장 완료".into(),Err(e)=>format!("저장 실패: {e:#}")
                        });
                    }
                }
            }
            if let Some(n)=&s.notice{ui.label(n);}
        });
        self.pbr.lab.show(ui,project,name,&self.image,self.selection.region,saved,open_names,grid,valid,publish_meta.as_ref())
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn flat_normal_and_zero_strength_are_neutral(){
        let flat=RgbaImage::from_pixel(4,4,Rgba([12,34,56,128]));
        assert!(generate(&flat,Params::default()).unwrap().pixels().all(|p|p.0==[128,128,255,128]));
        let ramp=RgbaImage::from_fn(3,3,|x,y|Rgba([(x*60+y*20) as u8;4]));
        let out=generate(&ramp,Params{strength:0,..Default::default()}).unwrap();
        assert_eq!(out.get_pixel(1,1).0,[128,128,255,80]);
    }
    #[test]fn height_and_invert_preserve_alpha(){
        let im=RgbaImage::from_pixel(1,1,Rgba([30,30,30,70]));
        let p=Params{map:Map::Height,..Default::default()};
        assert_eq!(generate(&im,p).unwrap().get_pixel(0,0).0,[30,30,30,70]);
        assert_eq!(generate(&im,Params{invert_height:true,..p}).unwrap().get_pixel(0,0).0,[225,225,225,70]);
    }
    #[test]fn gradients_flip_y_and_invert_height(){
        let im=RgbaImage::from_fn(3,3,|x,y|{let v=(x*50+y*30) as u8;Rgba([v,v,v,255])});
        let a=generate(&im,Params::default()).unwrap();
        let b=generate(&im,Params{flip_y:true,..Default::default()}).unwrap();
        let c=generate(&im,Params{invert_height:true,..Default::default()}).unwrap();
        let(a,b,c)=(a.get_pixel(1,1),b.get_pixel(1,1),c.get_pixel(1,1));
        assert!(a[0]<128&&a[1]>128&&a[2]>128);
        assert_eq!(a[0],b[0]);assert!(b[1]<128);assert!(c[0]>128&&c[1]<128);
    }
    #[test]fn transparent_neighbors_do_not_create_false_gradients(){
        let mut im=RgbaImage::from_pixel(3,1,Rgba([255,255,255,0]));
        im.put_pixel(1,0,Rgba([10,10,10,200]));
        let out=generate(&im,Params::default()).unwrap();
        assert_eq!(out.get_pixel(1,0).0,[128,128,255,200]);
        assert_eq!(out.get_pixel(0,0).0,[128,128,255,0]);
    }
    #[test]fn repeat_boundary_differs_from_clamp(){
        let im=RgbaImage::from_fn(3,1,|x,_|{let v=(x*100) as u8;Rgba([v,v,v,255])});
        let a=generate(&im,Params::default()).unwrap();
        let b=generate(&im,Params{wrap:true,..Default::default()}).unwrap();
        assert!(a.get_pixel(0,0)[0]<128&&b.get_pixel(0,0)[0]>128);
    }
    #[test]fn physical_frames_isolate_horizontal_and_vertical_edges(){
        let im=RgbaImage::from_fn(4,4,|x,y|{let v=((x/2+y/2*2)*70)as u8;Rgba([v,v,v,255])});
        for wrap in [false,true]{
            let p=Params{wrap,..Default::default()};
            let out=generate_grid(&im,p,Some((2,2))).unwrap();
            assert!(out.pixels().all(|p|p.0==[128,128,255,255]));
            assert_ne!(generate(&im,p).unwrap(),out);
        }
    }
    #[test]fn frame_wrap_is_local_and_preserves_physical_order(){
        let im=RgbaImage::from_fn(6,1,|x,_|{let v=(x*40)as u8;Rgba([v,v,v,255])});
        let p=Params{wrap:true,..Default::default()};
        let out=generate_grid(&im,p,Some((3,1))).unwrap();
        for col in 0..2{
            let frame=image::imageops::crop_imm(&im,col*3,0,3,1).to_image();
            assert_eq!(image::imageops::crop_imm(&out,col*3,0,3,1).to_image(),generate(&frame,p).unwrap());
        }
    }
    #[test]fn metadata_grid_ignores_playback_order_but_validates_indices(){
        let m=serde_json::json!({"animation":{"width":2,"height":2,"frames":[3,0,3]}});
        assert_eq!(frame_size(Some(&m),4,4).unwrap(),Some((2,2)));
        assert!(frame_size(Some(&serde_json::json!({"animation":{"width":3,"height":2}})),4,4).is_err());
        assert!(frame_size(Some(&serde_json::json!({"animation":{"frames":[99]}})),2,4).is_err());
        assert_eq!(frame_size(Some(&serde_json::json!({})),4,4).unwrap(),None);
        let im=RgbaImage::new(4,4);
        for grid in [(0,2),(3,2),(2,5)]{assert!(generate_grid(&im,Params::default(),Some(grid)).is_err());}
    }
    #[test]fn generation_budget_and_stale_draft(){
        assert!(generate(&RgbaImage::new(0,0),Params::default()).is_err());
        assert!(generate(&RgbaImage::new(1025,1024),Params::default()).is_err());
        let mut p=Pixel::new(RgbaImage::new(2,2));
        p.pbr.output=Some(generate(&p.image,Params::default()).unwrap());
        p.changed();assert!(p.pbr.output.is_none());
    }
}
