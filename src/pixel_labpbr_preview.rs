//! Bounded material sphere preview, independent of the model workbench.
use super::{Lab,Kind,Material,FrameSize,MAX_PIXELS,pack_grid,masks,pixel_effects};
use anyhow::{bail,Result};
use eframe::egui::{self,Ui,TextureHandle};
use image::{Rgba,RgbaImage};
const SIDE:u32=192;
type V=[f32;3];
fn dot(a:V,b:V)->f32{a[0]*b[0]+a[1]*b[1]+a[2]*b[2]}
fn unit(v:V)->V{
    let l=dot(v,v).sqrt();
    if l<1e-6{[0.,0.,1.]}else{v.map(|x|x/l)}
}
fn linear(v:u8)->f32{let x=v as f32/255.;if x<=0.04045{x/12.92}else{((x+0.055)/1.055).powf(2.4)}}
fn srgb(v:f32)->u8{
    let x=v.clamp(0.,1.);
    let x=if x<=0.0031308{x*12.92}else{1.055*x.powf(1./2.4)-0.055};
    (x*255.).round()as u8
}
fn xy(v:u8)->f32{((v as f32-128.)/127.).clamp(-1.,1.)}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Settings{azimuth:i32,elevation:i32,light:u32,ambient:u32,pbr:bool,slot:u32}
impl Default for Settings{fn default()->Self{Self{azimuth: -35,elevation:40,light:100,ambient:25,pbr:true,slot:0}}}
struct Maps{base:RgbaImage,normal:RgbaImage,spec:RgbaImage,fw:u32,fh:u32}
impl Maps{
    fn new(base:&RgbaImage,normal:RgbaImage,spec:RgbaImage,grid:FrameSize)->Result<Self>{
        let(w,h)=base.dimensions();let(fw,fh)=grid.unwrap_or((w,h));
        if w==0||h==0||w as u64*h as u64>MAX_PIXELS||normal.dimensions()!=(w,h)||spec.dimensions()!=(w,h)||fw==0||fh==0||w%fw!=0||h%fh!=0{bail!("Invalid preview material dimensions");}
        Ok(Self{base:base.clone(),normal,spec,fw,fh})
    }
    fn count(&self)->u32{(self.base.width()/self.fw)*(self.base.height()/self.fh)}
}
fn shade(base:Rgba<u8>,nmap:Rgba<u8>,spec:Rgba<u8>,n:V,t:V,b:V,l:V,s:Settings)->Rgba<u8>{
    let rgb=[linear(base[0]),linear(base[1]),linear(base[2])];
    if !s.pbr{return Rgba([base[0],base[1],base[2],base[3]]);}
    let x=xy(nmap[0]);let y=xy(nmap[1]);let z=(1.-x*x-y*y).max(0.).sqrt();
    let n=unit(std::array::from_fn(|i|t[i]*x+b[i]*y+n[i]*z));
    let ao=nmap[2]as f32/255.;
    let metal=spec[1]>=230;
    let f0:V=if metal{rgb}else{[spec[1]as f32/255.;3]};
    let rough=(1.-spec[0]as f32/255.).powi(2).max(0.08);
    let a2=rough.powi(4);
    let v=[0.,0.,1.];let h=unit(std::array::from_fn(|i|l[i]+v[i]));
    let nl=dot(n,l).max(0.);let nv=dot(n,v).max(0.);let nh=dot(n,h).max(0.);let vh=dot(v,h).clamp(0.,1.);
    let d=a2/(std::f32::consts::PI*(nh*nh*(a2-1.)+1.).powi(2)).max(1e-8);
    let k=(rough+1.).powi(2)/8.;
    let g=nl/(nl*(1.-k)+k)*nv/(nv*(1.-k)+k);
    let energy=s.light as f32/100.;
    let ambient=s.ambient as f32/100.;
    let emission=if spec[3]==255{0.}else{spec[3]as f32/254.};
    let mut out=[0u8;4];
    for i in 0..3{
        let f=f0[i]+(1.-f0[i])*(1.-vh).powi(5);
        let diffuse=if metal{0.}else{rgb[i]*(1.-f)/std::f32::consts::PI};
        let reflection=(d*g*f/(4.*nl*nv).max(1e-5)).min(8.);
        let lit=(diffuse+reflection)*nl*energy+rgb[i]*(ambient*ao+emission);
        out[i]=srgb(lit);
    }
    out[3]=base[3];Rgba(out)
}
fn render(m:&Maps,s:Settings)->RgbaImage{
    let az=(s.azimuth as f32).to_radians();let el=(s.elevation as f32).to_radians();
    let l=unit([az.sin()*el.cos(),el.sin(),az.cos()*el.cos()]);
    let cols=m.base.width()/m.fw;
    let slot=s.slot.min(m.count()-1);let ox=(slot%cols)*m.fw;let oy=(slot/cols)*m.fh;
    RgbaImage::from_fn(SIDE,SIDE,|x,y|{
        let px=(2.*(x as f32+0.5)/SIDE as f32-1.)/0.92;
        let py=(1.-2.*(y as f32+0.5)/SIDE as f32)/0.92;
        let r=px*px+py*py;
        if r>=1.{return Rgba([0,0,0,0]);}
        let pz=(1.-r).sqrt();let n=[px,py,pz];
        let lon=px.atan2(pz);let lat=py.clamp(-1.,1.).asin();
        let u=(lon/std::f32::consts::TAU+0.5).rem_euclid(1.);
        let v=(0.5-lat/std::f32::consts::PI).clamp(0.,1.);
        let tx=ox+((u*m.fw as f32)as u32).min(m.fw-1);
        let ty=oy+((v*m.fh as f32)as u32).min(m.fh-1);
        let t=[lon.cos(),0.,-lon.sin()];
        let b=[lat.sin()*lon.sin(),-lat.cos(),lat.sin()*lon.cos()];
        shade(*m.base.get_pixel(tx,ty),*m.normal.get_pixel(tx,ty),*m.spec.get_pixel(tx,ty),n,t,b,l,s)
    })
}
#[derive(Default)]
pub(super) struct View{maps:Option<Maps>,settings:Settings,rendered:Option<Settings>,texture:Option<TextureHandle>,notice:Option<String>}
impl View{
    pub(super) fn clear(&mut self){self.maps=None;self.rendered=None;self.texture=None;self.notice=None;}
}
impl Lab{
    fn preview_maps(&self,im:&RgbaImage,grid:FrameSize)->Result<Maps>{
        let n=Material{kind:Kind::Normal,..self.params};
        let s=Material{kind:Kind::Specular,..self.params};
        let normal=if self.normal_mask_enabled{masks::pack_normal_masked_grid(im,n,self.normal_alternate,&self.normal_mask,grid)?}else{pack_grid(im,n,grid)?};
        let spec=if self.mask_enabled{masks::pack_masked(im,s,self.alternate,&self.mask)?}else{pack_grid(im,s,grid)?};
        Maps::new(im,normal,spec,grid)
    }
    pub(super) fn material_preview_ui(&mut self,ui:&mut Ui,im:&RgbaImage,grid:FrameSize,valid:bool){
        crate::ui_kit::section(ui,"LabPBR 재질 구체 미리보기 (실험)","●","LabPBR 재질 구체 미리보기 (실험)",false,|ui|{
            let(w,h)=im.dimensions();
            let allowed=valid&&w>0&&h>0&&w as u64*h as u64<=MAX_PIXELS;
            ui.weak("현재 편집 설정으로 두 맵을 생성합니다. CPU 구체 렌더링 · 실제 게임 셰이더와 다를 수 있습니다.");
            if ui.add_enabled(allowed,egui::Button::new("재질 미리보기 생성")).clicked(){
                self.material_view.clear();
                match self.preview_maps(im,grid){
                    Ok(m)=>{self.material_view.settings.slot=0;self.material_view.maps=Some(m);},
                    Err(e)=>self.material_view.notice=Some(format!("미리보기 실패: {e:#}")),
                }
            }
            let view=&mut self.material_view;
            if let Some(m)=&view.maps{
                let s=&mut view.settings;
                ui.checkbox(&mut s.pbr,"PBR 조명 적용 (끄면 알베도 비교)");
                ui.add_enabled(s.pbr,egui::Slider::new(&mut s.azimuth,-180..=180).text("광원 방위각"));
                ui.add_enabled(s.pbr,egui::Slider::new(&mut s.elevation,-90..=90).text("광원 고도"));
                ui.add_enabled(s.pbr,egui::Slider::new(&mut s.light,0..=300).text("광원 강도 %"));
                ui.add_enabled(s.pbr,egui::Slider::new(&mut s.ambient,0..=100).text("환경광 %"));
                if m.count()>1{ui.add(egui::Slider::new(&mut s.slot,0..=m.count()-1).text("물리 프레임"));ui.weak("정지 프레임만 표시");}
                if view.rendered!=Some(*s){
                    pixel_effects::upload(ui,&mut view.texture,"labpbr-material-sphere",&render(m,*s));view.rendered=Some(*s);
                }
                if let Some(t)=&view.texture{pixel_effects::show_texture(ui,t,ui.available_width().clamp(80.,256.));}
            }else{ui.weak("재질 설정 또는 원본 변경 후 미리보기를 다시 생성하세요.");}
            if let Some(n)=&view.notice{ui.label(n);}
            ui.weak("높이 변위·다공성·산란·금속별 광학 상수·환경 반사 미지원. 금속은 알베도 기반으로 근사.");
        });
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn material()->Maps{
        let base=RgbaImage::from_pixel(2,2,Rgba([140,100,70,255]));
        Maps::new(&base,RgbaImage::from_pixel(2,2,Rgba([128,128,255,255])),RgbaImage::from_pixel(2,2,Rgba([100,10,0,255])),None).unwrap()
    }
    #[test]fn flat_compare_and_sphere_background(){
        let m=material();let im=render(&m,Settings{pbr:false,..Default::default()});
        assert_eq!(im.get_pixel(0,0).0,[0;4]);
        assert_eq!(im.get_pixel(SIDE/2,SIDE/2).0,[140,100,70,255]);
    }
    #[test]fn light_ao_emission_and_alpha_semantics(){
        let base=Rgba([140,100,70,128]);let n=[0.,0.,1.];let t=[1.,0.,0.];let b=[0.,-1.,0.];
        let s=Settings{light:0,ambient:50,..Default::default()};
        let a=shade(base,Rgba([128,128,255,0]),Rgba([100,10,0,255]),n,t,b,n,s);
        let dark=shade(base,Rgba([128,128,0,255]),Rgba([100,10,0,255]),n,t,b,n,s);
        let emissive=shade(base,Rgba([128,128,0,0]),Rgba([100,10,0,254]),n,t,b,n,s);
        assert!(a[0]>dark[0]&&emissive[0]>a[0]);assert_eq!(a[3],128);assert_eq!(dark.0,[0,0,0,128]);
    }
    #[test]fn normal_and_roughness_affect_lighting(){
        let base=Rgba([140,100,70,255]);let n=[0.,0.,1.];let t=[1.,0.,0.];let b=[0.,-1.,0.];let l=unit([0.5,0.,1.]);let s=Settings{ambient:0,..Default::default()};
        let a=shade(base,Rgba([128,128,255,255]),Rgba([100,10,0,255]),n,t,b,l,s);
        let b1=shade(base,Rgba([30,128,255,255]),Rgba([100,10,0,255]),n,t,b,l,s);
        let c=shade(base,Rgba([128,128,255,255]),Rgba([200,10,0,255]),n,t,b,l,s);
        assert_ne!(a,b1);assert_ne!(a,c);
    }
    #[test]fn physical_slot_and_dimension_validation(){
        let base=RgbaImage::from_fn(2,4,|_,y|Rgba([if y<2{12}else{200},0,0,255]));
        let m=Maps::new(&base,RgbaImage::new(2,4),RgbaImage::new(2,4),Some((2,2))).unwrap();
        let s=Settings{pbr:false,..Default::default()};
        assert_eq!(render(&m,s).get_pixel(SIDE/2,SIDE/2)[0],12);
        assert_eq!(render(&m,Settings{slot:1,..s}).get_pixel(SIDE/2,SIDE/2)[0],200);
        assert!(Maps::new(&base,RgbaImage::new(1,1),RgbaImage::new(2,4),None).is_err());
    }
    #[test]fn lab_preview_is_invalidated_with_drafts(){
        let mut lab=Lab::default();let m=material();
        lab.material_view.maps=Some(lab.preview_maps(&m.base,None).unwrap());
        lab.clear_output();assert!(lab.material_view.maps.is_none());
    }
}
