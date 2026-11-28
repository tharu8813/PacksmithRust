//! Binary per-pixel material assignment: never interpolate categorical LabPBR bytes.
use super::{Material,Kind,specular,MAX_PIXELS,pixel_effects,Region};
use anyhow::{bail,Result};
use eframe::egui::{self,TextureHandle,Ui};
use image::{Rgba,RgbaImage};

#[derive(Default)]
pub(super) struct Mask{
    dims:Option<(u32,u32)>,bits:Vec<u8>,x:u32,y:u32,tolerance:u8,remove:bool,
    texture:Option<TextureHandle>,
}
impl Mask{
    pub(super) fn reset(&mut self){*self=Self::default();}
    fn edit(&mut self,im:&RgbaImage,mut f:impl FnMut(u32,u32,Rgba<u8>,bool)->bool)->bool{
        let(w,h)=im.dimensions();
        if w==0||h==0||w as u64*h as u64>MAX_PIXELS{return false;}
        if self.dims!=Some((w,h)){
            self.bits=vec![0;(w*h)as usize];self.dims=Some((w,h));self.texture=None;
        }
        let mut changed=false;
        for (x,y,p) in im.enumerate_pixels(){
            let i=(y*w+x)as usize;let old=self.bits[i]!=0;
            let next=p[3]!=0&&f(x,y,*p,old);
            changed|=old!=next;self.bits[i]=u8::from(next);
        }
        if changed{self.texture=None;}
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
    pub(super) fn show(&mut self,ui:&mut Ui,im:&RgbaImage,selection:Option<Region>)->bool{
        let(w,h)=im.dimensions();
        if w==0||h==0||w as u64*h as u64>MAX_PIXELS{return false;}
        let mut changed=false;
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
        if let Some(t)=&self.texture{pixel_effects::show_texture(ui,t,ui.available_width().clamp(48.,192.));}
        ui.weak("주황색 = 두 번째 재질. 경계는 이진 마스크이며 투명 픽셀은 제외됩니다.");
        changed
    }
}
pub(super) fn pack_masked(im:&RgbaImage,base:Material,alternate:Material,mask:&Mask)->Result<RgbaImage>{
    let(w,h)=im.dimensions();
    if w==0||h==0||w as u64*h as u64>MAX_PIXELS||base.kind!=Kind::Specular{bail!("Invalid masked specular source");}
    if mask.dims.is_some_and(|d|d!=(w,h))||mask.dims.is_some()&&mask.bits.len()!=(w*h)as usize{bail!("Mask dimensions changed");}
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
    #[test]fn stale_dimensions_and_budget_rejected(){
        let im=source();let mut m=Mask::default();m.edit(&im,|_,_,_,_|true);
        let a=Material{kind:Kind::Specular,..Default::default()};
        assert!(pack_masked(&RgbaImage::new(2,3),a,a,&m).is_err());
        assert!(pack_masked(&RgbaImage::new(1025,1024),a,a,&Mask::default()).is_err());
    }
}
