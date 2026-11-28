//! LabPBR 1.3 channel packing. Alpha is material data, never opacity.
use super::{generate_grid,height,Map,Params,MAX_PIXELS,FrameSize};
use crate::{core::Project,pixel::{pixel_effects,pixel_selection::Region,pixel_sheet}};
use anyhow::{bail,Result};
use serde::{Serialize,Deserialize};
use eframe::egui::{self,Color32,TextureHandle,Ui};
use image::{Rgba,RgbaImage};
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
enum Kind{#[default] Normal,Specular}
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
enum Blue{#[default] Porosity,Scattering}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Material{
    kind:Kind,strength:u32,invert:bool,wrap:bool,ao:u8,height_from_luma:bool,
    roughness:u8,metal:bool,f0:u8,metal_id:u8,blue:Blue,porosity:u8,scattering:u8,
    emission_enabled:bool,emission:u8,
}
impl Default for Material{
    fn default()->Self{Self{kind:Kind::Normal,strength:100,invert:false,wrap:false,ao:255,height_from_luma:true,
        roughness:50,metal:false,f0:10,metal_id:255,blue:Blue::Porosity,porosity:0,scattering:0,
        emission_enabled:false,emission:0}}
}
fn specular(p:Material)->Result<Rgba<u8>>{
    if p.roughness>100||p.f0>229||p.metal_id<230||p.porosity>64||p.scattering>100||p.emission>254{bail!("Invalid LabPBR material values");}
    let r=((1.-(p.roughness as f32/100.).sqrt())*255.).round() as u8;
    let g=if p.metal{p.metal_id}else{p.f0};
    let b=match p.blue{Blue::Porosity=>p.porosity,Blue::Scattering=>65+((p.scattering as u16*190+50)/100) as u8};
    let a=if p.emission_enabled{p.emission}else{255};
    Ok(Rgba([r,g,b,a]))
}
fn pack(im:&RgbaImage,p:Material)->Result<RgbaImage>{pack_grid(im,p,None)}
fn pack_grid(im:&RgbaImage,p:Material,grid:FrameSize)->Result<RgbaImage>{
    let(w,h)=im.dimensions();
    if w==0||h==0||w as u64*h as u64>MAX_PIXELS{bail!("LabPBR generation exceeds 1048576 pixels");}
    if p.kind==Kind::Specular{
        let v=specular(p)?;
        // Neutral, non-emissive defaults for pixels absent from the albedo.
        return Ok(RgbaImage::from_fn(w,h,|x,y|if im.get_pixel(x,y)[3]==0{Rgba([0,10,0,255])}else{v}));
    }
    let mut normal=generate_grid(im,Params{map:Map::Normal,strength:p.strength,invert_height:p.invert,flip_y:true,wrap:p.wrap},grid)?;
    for (x,y,v) in normal.enumerate_pixels_mut(){
        let src=*im.get_pixel(x,y);
        if src[3]==0{*v=Rgba([128,128,255,255]);continue;}
        v[2]=p.ao;
        v[3]=if p.height_from_luma{height(src,p.invert).max(1)}else{255};
    }
    Ok(normal)
}
fn preview(im:&RgbaImage,channel:usize)->RgbaImage{
    let q=Region{x:0,y:0,w:im.width(),h:im.height()};
    let mut sampled=pixel_effects::sample(im,q);
    for v in sampled.pixels_mut(){
        if channel<4{let n=v[channel];*v=Rgba([n,n,n,255]);}else{v[3]=255;}
    }
    sampled
}
fn specular_controls(ui:&mut Ui,p:&mut Material){
    ui.add(egui::Slider::new(&mut p.roughness,0..=100).text("선형 거칠기 %"));
    ui.checkbox(&mut p.metal,"금속 재질");
    if p.metal{ui.add(egui::Slider::new(&mut p.metal_id,230..=255).text("금속 코드 (255 = 알베도 기반)"));}
    else{ui.add(egui::Slider::new(&mut p.f0,0..=229).text("F0 (바이트)"));}
    ui.horizontal_wrapped(|ui|{
        ui.selectable_value(&mut p.blue,Blue::Porosity,"다공성");
        ui.selectable_value(&mut p.blue,Blue::Scattering,"표면하 산란");
    });
    if p.blue==Blue::Porosity{ui.add(egui::Slider::new(&mut p.porosity,0..=64).text("다공성 (바이트)"));}
    else{ui.add(egui::Slider::new(&mut p.scattering,0..=100).text("산란 %"));}
    ui.checkbox(&mut p.emission_enabled,"발광 값 직접 지정");
    if p.emission_enabled{ui.add(egui::Slider::new(&mut p.emission,0..=254).text("발광 (바이트)"));}
    ui.weak("R=인지적 매끄러움 · G=F0/금속 · B=다공성/산란 · A=발광 (255=미사용)");
}
#[path="pixel_labpbr_mask.rs"]
mod masks;
#[path="pixel_labpbr_store.rs"]
mod store;
#[path="pixel_labpbr_companion.rs"]
mod companion;
#[path="pixel_labpbr_preview.rs"]
mod material_preview;
#[derive(Default)]
pub(super) struct Lab{
    params:Material,output:Option<RgbaImage>,texture:Option<TextureHandle>,channel:usize,
    preview_key:Option<usize>,notice:Option<String>,mask:masks::Mask,mask_enabled:bool,alternate:Material,
    normal_mask:masks::Mask,normal_mask_enabled:bool,normal_alternate:masks::NormalOverride,
    store_overwrite:bool,store_replace:bool,store_notice:Option<String>,companions:companion::Companions,material_view:material_preview::View,
}
impl Lab{
    pub(super) fn invalidate(&mut self){self.clear_output();self.mask.reset();self.mask_enabled=false;self.normal_mask.reset();self.normal_mask_enabled=false;self.store_overwrite=false;self.store_replace=false;self.store_notice=None;self.companions=Default::default();}
    pub(super) fn clear_output(&mut self){self.output=None;self.texture=None;self.preview_key=None;self.notice=None;self.material_view.clear();}
    pub(super) fn show(&mut self,ui:&mut Ui,project:&Project,name:&str,im:&RgbaImage,selection:Option<Region>,saved:Option<&[u8]>,open_names:&[&str],grid:FrameSize,valid:bool,publish_meta:Option<&serde_json::Value>)->bool{
        egui::CollapsingHeader::new("LabPBR 1.3 재질 맵").default_open(false).show(ui,|ui|{
            let before=self.params;
            let p=&mut self.params;
            ui.horizontal_wrapped(|ui|{
                ui.selectable_value(&mut p.kind,Kind::Normal,"노멀 / AO / 높이 (_n)");
                ui.selectable_value(&mut p.kind,Kind::Specular,"스페큘러 (_s)");
            });
            if p.kind==Kind::Normal{
                ui.add(egui::Slider::new(&mut p.strength,0..=800).text("노멀 강도 %"));
                ui.add(egui::Slider::new(&mut p.ao,0..=255).text("AO (255 = 차폐 없음)"));
                ui.checkbox(&mut p.height_from_luma,"밝기 기반 높이 채널");
                ui.checkbox(&mut p.invert,"높이 반전 (노멀 포함)");
                ui.checkbox(&mut p.wrap,"반복 타일 경계");
                ui.weak("R=X · G=Y (아래 방향 양수) · B=AO · A=높이 (최소 1)");
            }else{
                specular_controls(ui,p);
            }
            if before!=self.params{self.clear_output();}
            let(w,h)=im.dimensions();
            let allowed=w>0&&h>0&&w as u64*h as u64<=MAX_PIXELS;
            if self.params.kind==Kind::Specular&&allowed{
                let mut dirty=ui.checkbox(&mut self.mask_enabled,"픽셀별 두 번째 재질 마스크").changed();
                if self.mask_enabled{
                    ui.group(|ui|{
                        ui.strong("두 번째 재질 (마스크 영역)");
                        let old=self.alternate;
                        specular_controls(ui,&mut self.alternate);
                        dirty|=old!=self.alternate;
                        dirty|=self.mask.show(ui,im,selection,project,name,"s");
                    });
                }
                if dirty{self.clear_output();}
            }
            if self.params.kind==Kind::Normal&&allowed{
                let mut dirty=ui.checkbox(&mut self.normal_mask_enabled,"노멀맵 AO / 높이 영역 마스크").changed();
                if self.normal_mask_enabled{
                    ui.group(|ui|{
                        let before=self.normal_alternate;
                        ui.strong("선택 영역의 채널 덮어쓰기");
                        ui.checkbox(&mut self.normal_alternate.ao_enabled,"AO 재정의");
                        if self.normal_alternate.ao_enabled{
                            ui.add(egui::Slider::new(&mut self.normal_alternate.ao,0..=255).text("영역 AO"));
                        }
                        ui.checkbox(&mut self.normal_alternate.height_enabled,"높이 재정의");
                        if self.normal_alternate.height_enabled{
                            ui.checkbox(&mut self.normal_alternate.luma,"밝기 기반 (기본 높이 반전 설정 사용)");
                            if !self.normal_alternate.luma{
                                ui.add(egui::Slider::new(&mut self.normal_alternate.fixed_height,1..=255).text("영역 높이"));
                            }
                        }
                        dirty|=before!=self.normal_alternate;
                        ui.weak("노멀 X/Y는 기본 생성 결과를 유지합니다. AO/높이 마스크는 스페큘러 마스크와 별개입니다.");
                        dirty|=self.normal_mask.show(ui,im,selection,project,name,"n");
                    });
                }
                if dirty{self.clear_output();}
            }
            ui.weak("합성 이미지 기준 · 투명 픽셀은 중립 재질 · A는 투명도가 아닙니다.");
            ui.weak("애니메이션은 물리 프레임별 생성 · 새 프로젝트 동반 PNG + mcmeta 저장 지원 · 게임 내 렌더링 미지원.");
            if allowed{self.store_ui(ui,project,name,im);}
            if !allowed{ui.colored_label(Color32::YELLOW,"생성 한도: 1,048,576 픽셀");}
            if ui.add_enabled(allowed&&valid,egui::Button::new("LabPBR 맵 생성")).clicked(){
                self.clear_output();
                let result=match self.params.kind{
                    Kind::Specular if self.mask_enabled=>masks::pack_masked(im,self.params,self.alternate,&self.mask),
                    Kind::Normal if self.normal_mask_enabled=>masks::pack_normal_masked_grid(im,self.params,self.normal_alternate,&self.normal_mask,grid),
                    _=>pack_grid(im,self.params,grid),
                };
                match result{Ok(v)=>self.output=Some(v),Err(e)=>self.notice=Some(format!("생성 실패: {e:#}"))}
            }
            if let Some(out)=&self.output{
                ui.horizontal_wrapped(|ui|{
                    for (i,label) in ["R","G","B","A","RGB"].iter().enumerate(){
                        ui.selectable_value(&mut self.channel,i,*label);
                    }
                });
                if self.preview_key!=Some(self.channel){
                    pixel_effects::upload(ui,&mut self.texture,"labpbr-channel-preview",&preview(out,self.channel));
                    self.preview_key=Some(self.channel);
                }
                if let Some(t)=&self.texture{pixel_effects::show_texture(ui,t,ui.available_width().clamp(48.,192.));}
                ui.label(format!("{} × {} px · RGBA 데이터",out.width(),out.height()));
                if ui.button("LabPBR PNG 외부 저장").clicked(){
                    let stem=name.rsplit('/').next().unwrap_or("texture.png").strip_suffix(".png").unwrap_or("texture");
                    let suffix=if self.params.kind==Kind::Normal{"n"}else{"s"};
                    if let Some(path)=rfd::FileDialog::new().add_filter("PNG",&["png"]).set_file_name(format!("{stem}_{suffix}.png")).save_file(){
                        self.notice=Some(match pixel_sheet::export_frame(&project.dir,&path,out){
                            Ok(())=>"LabPBR PNG 저장 완료".into(),Err(e)=>format!("저장 실패: {e:#}")
                        });
                    }
                }
            }
            if let Some(n)=&self.notice{ui.label(n);}
        });
        self.material_preview_ui(ui,im,grid,valid);
        let suffix=if self.params.kind==Kind::Normal{"n"}else{"s"};
        self.companions.show(ui,project,name,im,saved,open_names,suffix,self.output.as_ref(),publish_meta)
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn specular_roughness_endpoints_and_linear_encoding(){
        let p=Material{roughness:25,..Default::default()};
        assert_eq!(specular(p).unwrap().0,[128,10,0,255]);
        assert_eq!(specular(Material{roughness:0,..p}).unwrap()[0],255);
        assert_eq!(specular(Material{roughness:100,..p}).unwrap()[0],0);
    }
    #[test]fn green_and_blue_ranges(){
        let p=Material{metal:true,metal_id:230,porosity:64,..Default::default()};
        assert_eq!(&specular(p).unwrap().0[1..3],&[230,64]);
        assert_eq!(specular(Material{blue:Blue::Scattering,scattering:0,..p}).unwrap()[2],65);
        assert_eq!(specular(Material{blue:Blue::Scattering,scattering:100,..p}).unwrap()[2],255);
        assert_eq!(specular(Material{metal:false,f0:229,..p}).unwrap()[1],229);
        assert!(specular(Material{f0:230,..p}).is_err());
        assert!(specular(Material{porosity:65,..p}).is_err());
    }
    #[test]fn emission_and_alpha_are_data(){
        let p=Material{kind:Kind::Specular,emission_enabled:true,emission:0,..Default::default()};
        let im=RgbaImage::from_pixel(1,1,Rgba([0,0,0,127]));
        let out=pack(&im,p).unwrap();
        assert_eq!(out.get_pixel(0,0)[3],0);
        assert_eq!(preview(&out,3).get_pixel(0,0).0,[0,0,0,255]);
        assert_eq!(preview(&out,4).get_pixel(0,0)[3],255);
        assert_eq!(specular(Material{emission:254,..p}).unwrap()[3],254);
        assert_eq!(specular(Material{emission_enabled:false,..p}).unwrap()[3],255);
        assert!(specular(Material{emission:255,..p}).is_err());
    }
    #[test]fn normal_packs_ao_height_and_neutral_transparency(){
        let mut im=RgbaImage::from_pixel(2,1,Rgba([0,0,0,55]));
        im.put_pixel(1,0,Rgba([255,255,255,0]));
        let p=Material{ao:42,..Default::default()};
        let out=pack(&im,p).unwrap();
        assert_eq!(out.get_pixel(0,0).0,[128,128,42,1]);
        assert_eq!(out.get_pixel(1,0).0,[128,128,255,255]);
        assert_eq!(pack(&im,Material{height_from_luma:false,..p}).unwrap().get_pixel(0,0)[3],255);
    }
    #[test]fn labpbr_frame_normals_keep_ao_and_height(){
        let im=RgbaImage::from_fn(2,4,|_,y|{let v=if y<2{30}else{200};Rgba([v,v,v,255])});
        let p=Material{ao:42,wrap:true,..Default::default()};
        let out=pack_grid(&im,p,Some((2,2))).unwrap();
        for (_,y,p) in out.enumerate_pixels(){assert_eq!(p.0,[128,128,42,if y<2{30}else{200}]);}
        assert_ne!(pack(&im,p).unwrap(),out);
    }
    #[test]fn normal_y_direction_and_budget(){
        let im=RgbaImage::from_fn(3,3,|_,y|{let v=(y*100)as u8;Rgba([v,v,v,255])});
        assert!(pack(&im,Material::default()).unwrap().get_pixel(1,1)[1]<128);
        assert!(pack(&RgbaImage::new(0,0),Material::default()).is_err());
        assert!(pack(&RgbaImage::new(1025,1024),Material::default()).is_err());
    }
    #[test]fn packed_png_roundtrip_and_no_clobber(){
        let dir=tempfile::tempdir().unwrap();
        let root=dir.path().join("project");std::fs::create_dir(&root).unwrap();
        let dest=dir.path().join("test_s.png");
        let im=RgbaImage::from_pixel(1,1,Rgba([10,20,30,255]));
        let p=Material{kind:Kind::Specular,emission_enabled:true,emission:0,..Default::default()};
        let packed=pack(&im,p).unwrap();
        pixel_sheet::export_frame(&root,&dest,&packed).unwrap();
        assert_eq!(image::open(&dest).unwrap().to_rgba8(),packed);
        assert!(pixel_sheet::export_frame(&root,&dest,&packed).is_err());
    }
    #[test]fn invalidate_drops_output(){
        let mut lab=Lab::default();
        lab.output=Some(RgbaImage::new(1,1));lab.preview_key=Some(3);
        lab.invalidate();assert!(lab.output.is_none()&&lab.preview_key.is_none());
    }
}
