//! Saved legacy HUD overrides -> separate target-validated PNG fragment.
use crate::{core::{Project,Vanilla},hud_preview};
use anyhow::{bail,Result,Context};
use eframe::egui::{self,Ui,TextureHandle,TextureOptions,Vec2};
use image::RgbaImage;
use std::{collections::{BTreeMap,BTreeSet},io::{Cursor,Read,Write},path::Path,sync::atomic::{AtomicBool,Ordering}};
use zip::{ZipWriter,write::SimpleFileOptions};
const LIMIT:u64=16*1024*1024;
struct Sprite{source:String,target:String,pixels:RgbaImage}
#[derive(Default)]
pub(crate) struct Draft{sprites:Vec<Sprite>,issues:Vec<String>}
fn split(im:&RgbaImage,r:(u32,u32,u32,u32))->Result<RgbaImage>{
    let(w,h)=im.dimensions();if w<256||w!=h||w%256!=0||w as u64*h as u64>4*1024*1024{bail!("Expected bounded square 256px atlas or integer HD multiple");}
    let(x,y,a,b)=r;
    if a==0||b==0||x.checked_add(a).is_none_or(|v|v>256)||y.checked_add(b).is_none_or(|v|v>256){bail!("Atlas region outside bounds");}
    let k=w/256;Ok(image::imageops::crop_imm(im,x*k,y*k,a*k,b*k).to_image())
}
fn prepare<F,G>(source:&BTreeSet<String>,target:&BTreeSet<String>,overrides:&BTreeSet<String>,mut read:F,mut dimensions:G,cancel:&AtomicBool)->Result<Draft>
where F:FnMut(&str)->Result<RgbaImage>,G:FnMut(&str)->Result<(u32,u32)>{
    let mut out=Draft::default();let mut atlases:BTreeMap<String,Result<RgbaImage,String>>=BTreeMap::new();let mut bytes=0u64;
    for (old,new,region) in hud_preview::migration_regions(){
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        if !overrides.contains(&old){continue;}
        let reason=if !source.contains(&old){Some("Source vanilla atlas absent")}
        else if source.contains(&new){Some("Source already has modern sprite")}
        else if !target.contains(&new){Some("Target sprite absent")}
        else if overrides.contains(&new)||overrides.contains(&format!("{new}.mcmeta")){Some("Destination override/sidecar already exists")}
        else if source.contains(&format!("{old}.mcmeta"))||overrides.contains(&format!("{old}.mcmeta")){Some("Source atlas metadata requires manual conversion")}
        else{None};
        if let Some(reason)=reason{out.issues.push(format!("{new}: {reason}"));continue;}
        let result=(||->Result<RgbaImage>{
            if dimensions(&new)?!=(region.2,region.3){bail!("Target vanilla dimensions differ; manual conversion required");}
            let im=atlases.entry(old.clone()).or_insert_with(||read(&old).map_err(|e|format!("{e:#}")));
            let im=im.as_ref().map_err(|e|anyhow::anyhow!("{e}"))?;
            let crop=split(im,region)?;
            if crop.as_raw().len()as u64>LIMIT.saturating_sub(bytes){bail!("Output pixel budget exceeded");}
            Ok(crop)
        })();
        match result{Ok(pixels)=>{bytes+=pixels.as_raw().len()as u64;out.sprites.push(Sprite{source:old,target:new,pixels});},Err(e)=>out.issues.push(format!("{new}: {e:#}"))}
    }
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}Ok(out)
}
pub(crate) fn run(p:&Project,target:&Vanilla,overrides:&BTreeSet<String>,cancel:&AtomicBool)->Result<Draft>{
    prepare(&p.vanilla.ready.files,&target.ready.files,overrides,
        |name|hud_preview::decode(&p.read_override_bounded(name,LIMIT,cancel)?),
        |name|{
            let path=target.local(name).context("Target vanilla PNG not locally available")?;
            let f=std::fs::File::open(path)?;let m=f.metadata()?;
            if !m.is_file()||m.len()>LIMIT{bail!("Target PNG exceeds limit");}
            let mut b=vec![];f.take(LIMIT+1).read_to_end(&mut b)?;
            if b.len()as u64>LIMIT{bail!("Target PNG exceeds limit");}
            Ok(hud_preview::decode(&b)?.dimensions())
        },cancel)
}
fn export(d:&Draft,path:&Path)->Result<()>{
    if d.sprites.is_empty(){bail!("No converted sprites");}
    let parent=path.parent().filter(|p|!p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut temp=tempfile::NamedTempFile::new_in(parent)?;
    {
        let mut zip=ZipWriter::new(temp.as_file_mut());let mut seen=BTreeSet::new();
        for s in &d.sprites{
            crate::core::safe_path(&s.target)?;
            if !seen.insert(s.target.as_str()){bail!("Duplicate output path");}
            let mut b=Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(s.pixels.clone()).write_to(&mut b,image::ImageFormat::Png)?;
            zip.start_file(s.target.as_str(),SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored))?;
            zip.write_all(b.get_ref())?;
        }
        zip.finish()?;
    }
    temp.as_file().sync_all()?;temp.persist_noclobber(path)?;Ok(())
}
#[derive(Default)]
pub(crate) struct View{selected:usize,texture:Option<(usize,TextureHandle)>,confirmed:bool,notice:Option<String>}
impl View{
    pub(crate) fn show(&mut self,ui:&mut Ui,d:&Draft){
        ui.weak("저장된 레거시 HUD 수정본 분할 스냅샷 · 전체 팩이 아닌 PNG 조각 ZIP");
        ui.label(format!("변환 가능 {}개 · 제외/진단 {}개",d.sprites.len(),d.issues.len()));
        if !d.issues.is_empty(){ui.collapsing("변환 제외 사유",|ui|{for issue in &d.issues{ui.weak(issue);}});}
        if d.sprites.is_empty(){return;}
        self.selected=self.selected.min(d.sprites.len()-1);
        egui::ComboBox::from_id_salt("atlas-migration-sprite").selected_text(&d.sprites[self.selected].target).show_ui(ui,|ui|{
            for (i,s) in d.sprites.iter().enumerate(){ui.selectable_value(&mut self.selected,i,&s.target);}
        });
        let s=&d.sprites[self.selected];let(w,h)=s.pixels.dimensions();
        ui.weak(format!("{} → {} · {}×{}",s.source,s.target,w,h));
        if self.texture.as_ref().is_none_or(|(i,_)|*i!=self.selected){
            let color=egui::ColorImage::from_rgba_unmultiplied([w as usize,h as usize],s.pixels.as_raw());
            self.texture=Some((self.selected,ui.ctx().load_texture("migration-sprite",color,TextureOptions::NEAREST)));
        }
        if let Some((_,tex))=&self.texture{
            let k=(320./w as f32).min(150./h as f32).min(4.);
            ui.image((tex.id(),Vec2::new(w as f32*k,h as f32*k)));
        }
        ui.checkbox(&mut self.confirmed,"PNG 조각만 내보냄 (pack.mcmeta 없음, 원본 유지)");
        if ui.add_enabled(self.confirmed,egui::Button::new("변환 PNG ZIP 저장 (새 파일)")).clicked(){
            if let Some(path)=rfd::FileDialog::new().set_file_name("converted-hud-fragment.zip").add_filter("ZIP",&["zip"]).save_file(){
                self.notice=Some(match export(d,&path){Ok(())=>"변환 조각 저장 완료".into(),Err(e)=>format!("저장 실패: {e:#}")});
                self.confirmed=false;
            }
        }
        if let Some(n)=&self.notice{ui.label(n);}
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn hd_crop_preserves_rgba_and_bounds(){
        let im=RgbaImage::from_fn(512,512,|x,y|image::Rgba([x as u8,y as u8,33,77]));
        let out=split(&im,(16,9,9,9)).unwrap();assert_eq!(out.dimensions(),(18,18));assert_eq!(out.get_pixel(0,0),im.get_pixel(32,18));assert_eq!(out.get_pixel(17,17),im.get_pixel(49,35));
        assert!(split(&im,(250,250,9,9)).is_err());assert!(split(&RgbaImage::new(256,128),(0,0,1,1)).is_err());
    }
    #[test]fn target_check_collision_and_no_clobber(){
        let(old,new,r)=hud_preview::migration_regions().remove(0);
        let source=BTreeSet::from([old.clone()]);let target=BTreeSet::from([new.clone()]);
        let overrides=source.clone();let flag=AtomicBool::new(false);
        let d=prepare(&source,&target,&overrides,|_|Ok(RgbaImage::new(256,256)),|_|Ok((r.2,r.3)),&flag).unwrap();
        assert_eq!(d.sprites.len(),1);
        let dir=tempfile::tempdir().unwrap();let path=dir.path().join("fragment.zip");export(&d,&path).unwrap();
        let before=std::fs::read(&path).unwrap();assert!(export(&d,&path).is_err());assert_eq!(std::fs::read(&path).unwrap(),before);
        let mut archive=zip::ZipArchive::new(Cursor::new(before)).unwrap();assert_eq!(archive.len(),1);assert_eq!(archive.by_index(0).unwrap().name(),new.as_str());
        let bad=prepare(&source,&target,&overrides,|_|Ok(RgbaImage::new(256,256)),|_|Ok((1,1)),&flag).unwrap();assert!(bad.sprites.is_empty());
        let mut occupied=overrides;occupied.insert(new);
        let d=prepare(&source,&target,&occupied,|_|bail!("unexpected read"),|_|bail!("unexpected dimensions"),&flag).unwrap();assert!(d.sprites.is_empty());
    }
}
