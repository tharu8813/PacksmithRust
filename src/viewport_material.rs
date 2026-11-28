//! Static LabPBR companion inputs for all model preview consumers.
//! Preserve raw RGBA: egui premultiplied alpha is not a material data format.
use crate::core::{Project,pbr_companion_name};
use anyhow::{bail,Context,Result};
use eframe::egui::{self,Color32,ColorImage,TextureHandle,TextureOptions,Ui};
use image::RgbaImage;
use serde_json::Value;
use std::{collections::BTreeMap,io::{Cursor,Read},path::Path,sync::{Arc,atomic::{AtomicBool,Ordering}}};
const MAX_MAPS:usize=32;
const MAX_BYTES:usize=16*1024*1024;
const MAX_FILE:u64=16*1024*1024;
const MAX_PIXELS:u64=1024*1024;
const MAX_ISSUES:usize=32;
const SIDE:u32=128;
#[derive(Default)]
struct Material{normal:Option<Arc<RgbaImage>>,specular:Option<Arc<RgbaImage>>}
#[derive(Default)]
pub(super) struct Prepared{items:BTreeMap<String,Material>,issues:Vec<String>,bytes:usize,count:usize}
fn decode(path:&Path,dims:(u32,u32))->Result<RgbaImage>{
    let f=std::fs::File::open(path)?;
    let m=f.metadata()?;
    if !m.is_file()||m.len()>MAX_FILE{bail!("Invalid or oversized material PNG");}
    let mut bytes=vec![];f.take(MAX_FILE+1).read_to_end(&mut bytes)?;
    if bytes.len()as u64>MAX_FILE{bail!("Material PNG exceeds file limit");}
    let (w,h)=image::ImageReader::with_format(Cursor::new(&bytes),image::ImageFormat::Png).into_dimensions()?;
    if (w,h)!=dims||w==0||h==0||w>4096||h>4096||w as u64*h as u64>MAX_PIXELS{bail!("Material PNG dimensions differ or exceed limit");}
    Ok(image::load_from_memory_with_format(&bytes,image::ImageFormat::Png)?.to_rgba8())
}
fn channel_image(im:&RgbaImage,channel:usize)->ColorImage{
    let scale=(SIDE as f32/im.width().max(im.height())as f32).min(1.);
    let w=(im.width()as f32*scale).round().max(1.)as u32;
    let h=(im.height()as f32*scale).round().max(1.)as u32;
    let mut pixels=Vec::with_capacity((w*h)as usize);
    for y in 0..h{for x in 0..w{
        let p=im.get_pixel((x as u64*im.width()as u64/w as u64)as u32,(y as u64*im.height()as u64/h as u64)as u32);
        pixels.push(if channel<4{Color32::from_gray(p[channel])}else{Color32::from_rgb(p[0],p[1],p[2])});
    }}
    ColorImage{size:[w as usize,h as usize],pixels}
}
fn has_meta(project:&Project,name:&str,metadata:&BTreeMap<String,Value>)->Result<bool>{
    let n=format!("{name}.mcmeta");
    Ok(metadata.contains_key(&n)||project.pbr_resource_exists(&n)?)
}
impl Prepared{
    pub(super) fn has_materials(&self)->bool{!self.items.is_empty()}
    pub(super) fn gpu_inputs(&self,textures:&BTreeMap<String,TextureHandle>)->BTreeMap<egui::TextureId,crate::depth_preview::MaterialMaps>{
        self.items.iter().filter_map(|(name,m)|textures.get(name).map(|t|(t.id(),crate::depth_preview::MaterialMaps{normal:m.normal.clone(),specular:m.specular.clone()}))).collect()
    }
    fn issue(&mut self,name:&str,e:impl std::fmt::Display){if self.issues.len()<MAX_ISSUES{self.issues.push(format!("{name}: {e}"));}}
    pub(super) fn prepare_one(&mut self,project:&Project,name:&str,overlays:&BTreeMap<String,RgbaImage>,metadata:&BTreeMap<String,Value>,cancel:&AtomicBool){
        if cancel.load(Ordering::Relaxed)||self.items.contains_key(name){return;}
        let (Ok(n),Ok(s))=(pbr_companion_name(name,"n"),pbr_companion_name(name,"s"))else{return;};
        let mut candidates=vec![];
        for (kind,path) in [(true,n),(false,s)]{
            match project.pbr_resource_exists(&path){
                Ok(true)=>candidates.push((kind,path)),
                Ok(false)=>{},
                Err(e)=>self.issue(&path,e),
            }
        }
        if candidates.is_empty(){return;}
        let dims=(||->Result<(u32,u32)>{
            if has_meta(project,name,metadata)?{bail!("Animated/metadata-bearing source material deferred");}
            if let Some(im)=overlays.get(name){return Ok(im.dimensions());}
            let p=project.local(name).context("Source not local")?;
            Ok(image::ImageReader::open(p)?.into_dimensions()?)
        })();
        let dims=match dims{Ok(d)=>d,Err(e)=>{self.issue(name,e);return;}};
        let mut material=Material::default();
        for (normal,path) in candidates{
            if cancel.load(Ordering::Relaxed){return;}
            let result=(||->Result<RgbaImage>{
                // Open companion tabs expose composited color, not trustworthy raw data.
                if overlays.contains_key(&path){bail!("Close companion edit tab to inspect saved raw material");}
                if has_meta(project,&path,metadata)?{bail!("Animated/metadata-bearing companion deferred");}
                let bytes=(dims.0 as u64).saturating_mul(dims.1 as u64).saturating_mul(4);
                if self.count>=MAX_MAPS||bytes>MAX_BYTES.saturating_sub(self.bytes)as u64{bail!("Material preview budget reached");}
                let p=project.local(&path).context("Companion not local")?;
                decode(&p,dims)
            })();
            match result{
                Ok(im)=>{
                    self.bytes+=im.as_raw().len();self.count+=1;
                    if normal{material.normal=Some(Arc::new(im));}else{material.specular=Some(Arc::new(im));}
                },
                Err(e)=>self.issue(&path,e),
            }
        }
        if material.normal.is_some()||material.specular.is_some(){self.items.insert(name.into(),material);}
    }
}
#[derive(Default)]
pub(super) struct Inspector{selected:Option<String>,specular:bool,channel:usize,key:Option<(String,bool,usize)>,texture:Option<TextureHandle>}
impl Inspector{
    pub(super) fn show(&mut self,ui:&mut Ui,p:&Prepared,stale:bool){
        if p.items.is_empty()&&p.issues.is_empty(){return;}
        egui::CollapsingHeader::new(format!("PBR 연결 재질 · {}개",p.items.len())).default_open(false).show(ui,|ui|{
            ui.weak("저장된 원시 채널 확인 · GPU PBR 조명은 별도 옵션으로 활성화합니다.");
            if stale{ui.colored_label(Color32::YELLOW,"이전 미리보기 스냅샷");}
            if !self.selected.as_ref().is_some_and(|n|p.items.contains_key(n)){self.selected=p.items.keys().next().cloned();}
            egui::ComboBox::from_id_salt("viewport-pbr-material").selected_text(self.selected.as_deref().unwrap_or("재질 없음")).show_ui(ui,|ui|{
                for name in p.items.keys(){ui.selectable_value(&mut self.selected,Some(name.clone()),name);}
            });
            if let Some((name,m))=self.selected.as_ref().and_then(|n|p.items.get_key_value(n)){
                if m.normal.is_none(){self.specular=true;}else if m.specular.is_none(){self.specular=false;}
                ui.horizontal_wrapped(|ui|{
                    ui.add_enabled_ui(m.normal.is_some(),|ui|{ui.selectable_value(&mut self.specular,false,"노멀 (_n)");});
                    ui.add_enabled_ui(m.specular.is_some(),|ui|{ui.selectable_value(&mut self.specular,true,"스페큘러 (_s)");});
                    for (i,l) in ["R","G","B","A","RGB"].iter().enumerate(){ui.selectable_value(&mut self.channel,i,*l);}
                });
                let im=if self.specular{m.specular.as_ref()}else{m.normal.as_ref()};
                if let Some(im)=im{
                    let key=(name.clone(),self.specular,self.channel);
                    if self.key.as_ref()!=Some(&key){
                        let image=channel_image(im,self.channel);
                        if let Some(t)=&mut self.texture{t.set(image,TextureOptions::NEAREST);}else{self.texture=Some(ui.ctx().load_texture("viewport/pbr-inspection",image,TextureOptions::NEAREST));}
                        self.key=Some(key);
                    }
                    ui.weak(format!("{} × {} · A는 재질 데이터",im.width(),im.height()));
                    if let Some(t)=&self.texture{let size=t.size_vec2();ui.image((t.id(),size*(128./size.x.max(size.y))));}
                }
            }
            if !p.issues.is_empty(){ui.collapsing(format!("재질 안내 {}건",p.issues.len()),|ui|{
                egui::ScrollArea::vertical().max_height(100.).show(ui,|ui|{for e in &p.issues{ui.colored_label(Color32::YELLOW,e);}});
            });}
        });
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    use image::Rgba;
    fn project(t:&tempfile::TempDir)->Project{
        let v=crate::core::Vanilla::open(&t.path().join("cache"),"1.20.1").unwrap();
        Project::create(t.path().join("project"),"test".into(),v,(15,0)).unwrap()
    }
    const NAME:&str="assets/test/textures/block/a.png";
    fn save(p:&Project,n:&str,im:&RgbaImage){
        let mut b=Cursor::new(vec![]);image::DynamicImage::ImageRgba8(im.clone()).write_to(&mut b,image::ImageFormat::Png).unwrap();p.save(n,&b.into_inner()).unwrap();
    }
    #[test]fn raw_material_alpha_is_not_opacity(){
        let t=tempfile::tempdir().unwrap();let p=project(&t);
        let base=RgbaImage::from_pixel(2,2,Rgba([10,20,30,255]));save(&p,NAME,&base);
        let n=pbr_companion_name(NAME,"n").unwrap();let packed=RgbaImage::from_pixel(2,2,Rgba([128,128,7,0]));save(&p,&n,&packed);
        let mut m=Prepared::default();m.prepare_one(&p,NAME,&BTreeMap::new(),&BTreeMap::new(),&AtomicBool::new(false));
        assert_eq!(m.items[NAME].normal.as_deref().unwrap(),&packed);assert!(m.items[NAME].specular.is_none());
        assert_eq!(channel_image(&packed,2).pixels[0],Color32::from_gray(7));assert_eq!(channel_image(&packed,3).pixels[0],Color32::BLACK);
        assert_eq!(channel_image(&packed,4).pixels[0],Color32::from_rgb(128,128,7));
    }
    #[test]fn bad_size_does_not_remove_valid_other_channel(){
        let t=tempfile::tempdir().unwrap();let p=project(&t);let base=RgbaImage::new(2,2);save(&p,NAME,&base);
        save(&p,&pbr_companion_name(NAME,"n").unwrap(),&RgbaImage::new(1,1));save(&p,&pbr_companion_name(NAME,"s").unwrap(),&base);
        let mut m=Prepared::default();m.prepare_one(&p,NAME,&BTreeMap::new(),&BTreeMap::new(),&AtomicBool::new(false));
        assert!(m.items[NAME].normal.is_none());assert!(m.items[NAME].specular.is_some());assert_eq!(m.issues.len(),1);
    }
    #[test]fn animated_and_open_companion_are_deferred(){
        let t=tempfile::tempdir().unwrap();let p=project(&t);let base=RgbaImage::new(2,2);save(&p,NAME,&base);
        let n=pbr_companion_name(NAME,"n").unwrap();save(&p,&n,&base);
        let mut m=Prepared::default();let mut overlays=BTreeMap::new();overlays.insert(n,base);
        m.prepare_one(&p,NAME,&overlays,&BTreeMap::new(),&AtomicBool::new(false));assert!(m.items.is_empty());
        p.save(&format!("{NAME}.mcmeta"),br#"{"animation":{}}"#).unwrap();
        m.prepare_one(&p,NAME,&BTreeMap::new(),&BTreeMap::new(),&AtomicBool::new(false));assert!(m.items.is_empty());assert_eq!(m.issues.len(),2);
    }
    #[test]fn budget_and_cancellation_leave_inputs_unmodified(){
        let t=tempfile::tempdir().unwrap();let p=project(&t);let base=RgbaImage::new(2,2);save(&p,NAME,&base);save(&p,&pbr_companion_name(NAME,"s").unwrap(),&base);
        let mut m=Prepared{bytes:MAX_BYTES,..Default::default()};
        m.prepare_one(&p,NAME,&BTreeMap::new(),&BTreeMap::new(),&AtomicBool::new(false));assert!(m.items.is_empty());assert_eq!(m.count,0);
        m.prepare_one(&p,NAME,&BTreeMap::new(),&BTreeMap::new(),&AtomicBool::new(true));assert_eq!(m.issues.len(),1);
    }
}
