//! Saved legacy HUD/container overrides -> separate target-validated PNG fragment.
use crate::{core::{Project,Vanilla},hud_preview,container_preview};
use anyhow::{bail,Result,Context};
use eframe::egui::{self,Ui,TextureHandle,TextureOptions,Vec2};
use image::RgbaImage;
use std::{collections::BTreeSet,io::{Cursor,Read,Write},path::Path,sync::atomic::{AtomicBool,Ordering}};
use zip::{ZipWriter,write::SimpleFileOptions};
const LIMIT:u64=16*1024*1024;
struct Sprite{source:String,target:String,pixels:RgbaImage,reference:RgbaImage}
#[derive(Default)]
pub(crate) struct Draft{sprites:Vec<Sprite>,issues:Vec<String>,unchanged:usize}
impl Draft{
    pub(crate) fn combined_bytes(&self,source:&str,target:&str)->Result<Vec<u8>>{
        let s=self.sprites.iter().find(|s|s.source==source&&s.target==target).context("Missing selected atlas output")?;
        let mut b=Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(s.pixels.clone()).write_to(&mut b,image::ImageFormat::Png)?;
        Ok(b.into_inner())
    }
    pub(crate) fn planned(&self)->impl Iterator<Item=(&str,&str)>{
        self.sprites.iter().map(|s|(s.source.as_str(),s.target.as_str()))
    }
    pub(crate) fn diagnostics(&self)->impl Iterator<Item=&str>{self.issues.iter().map(String::as_str)}
}
fn split(im:&RgbaImage,r:(u32,u32,u32,u32))->Result<RgbaImage>{
    let(w,h)=im.dimensions();if w<256||w!=h||w%256!=0||w as u64*h as u64>4*1024*1024{bail!("Expected bounded square 256px atlas or integer HD multiple");}
    let(x,y,a,b)=r;
    if a==0||b==0||x.checked_add(a).is_none_or(|v|v>256)||y.checked_add(b).is_none_or(|v|v>256){bail!("Atlas region outside bounds");}
    let k=w/256;Ok(image::imageops::crop_imm(im,x*k,y*k,a*k,b*k).to_image())
}
fn regions()->Vec<(String,String,(u32,u32,u32,u32))>{
    let mut out=hud_preview::migration_regions();out.extend(container_preview::migration_regions());out.sort_by(|a,b|a.0.cmp(&b.0).then(a.1.cmp(&b.1)));out
}
fn collision(paths:&BTreeSet<String>,name:&str)->bool{
    let n=name.to_ascii_lowercase();let mut prefix=n.as_str();
    loop{
        if paths.contains(prefix){return true;}
        let Some((parent,_))=prefix.rsplit_once('/')else{break;};prefix=parent;
    }
    let child=format!("{n}/");paths.range(child.clone()..).next().is_some_and(|p|p.starts_with(&child))
}
fn prepare<F,G,H>(source:&BTreeSet<String>,target:&BTreeSet<String>,overrides:&BTreeSet<String>,mut read:F,mut source_reference:G,mut reference:H,cancel:&AtomicBool)->Result<Draft>
where F:FnMut(&str)->Result<RgbaImage>,G:FnMut(&str)->Result<RgbaImage>,H:FnMut(&str)->Result<RgbaImage>{
    let mut out=Draft::default();let mut atlas:Option<(String,Result<(RgbaImage,RgbaImage),String>)>=None;let mut bytes=0u64;
    let occupied:BTreeSet<_>=overrides.iter().map(|n|n.to_ascii_lowercase()).collect();
    for (old,new,region) in regions(){
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        if !overrides.contains(&old){continue;}
        let reason=if !source.contains(&old){Some("Source vanilla atlas absent")}
        else if source.contains(&new){Some("Source already has modern sprite")}
        else if !target.contains(&new){Some("Target sprite absent")}
        else if collision(&occupied,&new)||collision(&occupied,&format!("{new}.mcmeta")){Some("Destination override/sidecar or path conflict")}
        else if source.contains(&format!("{old}.mcmeta"))||collision(&occupied,&format!("{old}.mcmeta")){Some("Source atlas metadata requires manual conversion")}
        else if target.contains(&format!("{new}.mcmeta")){Some("Target sprite metadata requires manual review")}
        else{None};
        if let Some(reason)=reason{out.issues.push(format!("{new}: {reason}"));continue;}
        let result=(||->Result<Option<(RgbaImage,RgbaImage)>>{
            if atlas.as_ref().is_none_or(|(name,_)|name!=&old){
                atlas=None; // Drop previous atlas pair before decoding another.
                let pair=(||->Result<(RgbaImage,RgbaImage)>{
                    let saved=read(&old)?;
                    split(&saved,(0,0,1,1)).context("Saved atlas dimensions")?;
                    let base=source_reference(&old).context("Source vanilla atlas unavailable; manual review")?;
                    split(&base,(0,0,1,1)).context("Source vanilla atlas dimensions")?;
                    Ok((saved,base))
                })();
                atlas=Some((old.clone(),pair.map_err(|e|format!("{e:#}"))));
            }
            let (im,base)=atlas.as_ref().unwrap().1.as_ref().map_err(|e|anyhow::anyhow!("{e}"))?;
            let crop=split(im,region)?;
            let original=split(base,region)?;
            // Only byte-exact RGBA at the same dimensions is safe to omit.
            // HD rescaling, alpha differences and hidden RGB changes may be intentional.
            if crop.dimensions()==original.dimensions()&&crop.as_raw()==original.as_raw(){
                return Ok(None);
            }
            let vanilla=reference(&new)?;
            if vanilla.dimensions()!=(region.2,region.3){bail!("Target vanilla dimensions differ; manual conversion required");}
            let n=(crop.as_raw().len()+vanilla.as_raw().len())as u64;
            if n>LIMIT.saturating_sub(bytes){bail!("Output/reference pixel budget exceeded");}
            Ok(Some((crop,vanilla)))
        })();
        match result{
            Ok(Some((pixels,reference)))=>{bytes+=(pixels.as_raw().len()+reference.as_raw().len())as u64;out.sprites.push(Sprite{source:old,target:new,pixels,reference});}
            Ok(None)=>{out.unchanged+=1;out.issues.push(format!("{new}: 원본 바닐라와 동일한 영역 · 대상 기본 스프라이트 유지"));}
            Err(e)=>out.issues.push(format!("{new}: {e:#}")),
        }
    }
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}Ok(out)
}
fn local_png(v:&Vanilla,name:&str,cancel:&AtomicBool)->Result<RgbaImage>{
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    let path=v.local(name).context("Vanilla PNG not locally available")?;
    let f=std::fs::File::open(path)?;let m=f.metadata()?;
    if !m.is_file()||m.len()>LIMIT{bail!("Vanilla PNG exceeds limit");}
    let mut b=vec![];f.take(LIMIT+1).read_to_end(&mut b)?;
    if b.len()as u64>LIMIT{bail!("Vanilla PNG exceeds limit");}
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    hud_preview::decode(&b)
}
pub(crate) fn run(p:&Project,target:&Vanilla,overrides:&BTreeSet<String>,cancel:&AtomicBool)->Result<Draft>{
    prepare(&p.vanilla.ready.files,&target.ready.files,overrides,
        |name|hud_preview::decode(&p.read_override_bounded(name,LIMIT,cancel)?),
        |name|local_png(&p.vanilla,name,cancel),
        |name|local_png(target,name,cancel),cancel)
}
fn export(d:&Draft,selected:&BTreeSet<usize>,path:&Path)->Result<()>{
    if selected.is_empty()||selected.iter().any(|&i|i>=d.sprites.len()){bail!("No valid selected sprites");}
    let parent=path.parent().filter(|p|!p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut temp=tempfile::NamedTempFile::new_in(parent)?;
    {
        let mut zip=ZipWriter::new(temp.as_file_mut());let mut seen=BTreeSet::new();
        for &i in selected{let s=&d.sprites[i];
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
pub(crate) struct View{selected:usize,texture:Option<(usize,TextureHandle,TextureHandle)>,included:BTreeSet<usize>,confirmed:bool,notice:Option<String>}
impl View{
    pub(crate) fn show(&mut self,ui:&mut Ui,d:&Draft){
        ui.weak("저장된 레거시 HUD/화로 수정본 분할 스냅샷 · 배경/원본 유지 · 전체 팩이 아닌 PNG 조각 ZIP");
        ui.label(format!("변환 가능 {}개 · 원본과 동일 {}개 · 제외/진단 {}개 (동일 영역 포함)",d.sprites.len(),d.unchanged,d.issues.len()));
        if !d.issues.is_empty(){crate::ui_kit::section(ui,"변환 제외 사유","▷","변환 제외 사유",false,|ui|{for issue in &d.issues{ui.weak(issue);}});}
        if d.sprites.is_empty(){return;}
        self.included.retain(|&i|i<d.sprites.len());
        ui.horizontal_wrapped(|ui|{
            if ui.button("전체 선택").clicked(){self.included=(0..d.sprites.len()).collect();self.confirmed=false;}
            if ui.button("선택 해제").clicked(){self.included.clear();self.confirmed=false;}
            ui.label(format!("내보낼 PNG {}개",self.included.len()));
        });
        crate::ui_kit::section(ui,"내보낼 리소스 선택","▷","내보낼 리소스 선택",false,|ui|{
            for (i,s) in d.sprites.iter().enumerate(){
                let mut yes=self.included.contains(&i);
                if ui.checkbox(&mut yes,&s.target).changed(){if yes{self.included.insert(i);}else{self.included.remove(&i);}self.confirmed=false;}
            }
        });
        self.selected=self.selected.min(d.sprites.len()-1);
        egui::ComboBox::from_id_salt("atlas-migration-sprite").selected_text(&d.sprites[self.selected].target).show_ui(ui,|ui|{
            for (i,s) in d.sprites.iter().enumerate(){ui.selectable_value(&mut self.selected,i,&s.target);}
        });
        let s=&d.sprites[self.selected];let(w,h)=s.pixels.dimensions();
        ui.weak(format!("{} → {} · {}×{}",s.source,s.target,w,h));
        if self.texture.as_ref().is_none_or(|(i,_,_)|*i!=self.selected){
            let color=egui::ColorImage::from_rgba_unmultiplied([w as usize,h as usize],s.pixels.as_raw());
            let (rw,rh)=s.reference.dimensions();
            let reference=egui::ColorImage::from_rgba_unmultiplied([rw as usize,rh as usize],s.reference.as_raw());
            self.texture=Some((self.selected,ui.ctx().load_texture("migration-sprite",color,TextureOptions::NEAREST),ui.ctx().load_texture("migration-reference",reference,TextureOptions::NEAREST)));
        }
        if let Some((_,tex,reference))=&self.texture{
            let (rw,rh)=s.reference.dimensions();let k=((ui.available_width()-16.).max(1.)/2./rw as f32).min(150./rh as f32).min(4.);
            let size=Vec2::new(rw as f32*k,rh as f32*k);
            ui.horizontal(|ui|{
                ui.vertical(|ui|{ui.weak("대상 바닐라");ui.image((reference.id(),size));});
                ui.vertical(|ui|{ui.weak("변환된 수정본");ui.image((tex.id(),size));});
            });
        }
        ui.checkbox(&mut self.confirmed,"PNG 조각만 내보냄 (pack.mcmeta 없음, 원본 유지)");
        if ui.add_enabled(self.confirmed&&!self.included.is_empty(),egui::Button::new("선택 PNG ZIP 저장 (새 파일)")).clicked(){
            if let Some(path)=rfd::FileDialog::new().set_file_name("converted-gui-fragment.zip").add_filter("ZIP",&["zip"]).save_file(){
                self.notice=Some(match export(d,&self.included,&path){Ok(())=>"변환 조각 저장 완료".into(),Err(e)=>format!("저장 실패: {e:#}")});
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
    #[test]fn furnace_mappings_selection_and_collision(){
        let regions=container_preview::migration_regions();assert_eq!(regions.len(),6);
        let source:BTreeSet<_>=regions.iter().map(|(old,_,_)|old.clone()).collect();
        let target:BTreeSet<_>=regions.iter().map(|(_,new,_)|new.clone()).collect();
        let mut reads=0;let cancel=AtomicBool::new(false);
        let d=prepare(&source,&target,&source,|_|{reads+=1;Ok(RgbaImage::from_pixel(512,512,image::Rgba([1,2,3,4])))},|_|Ok(RgbaImage::new(256,256)),|n|{
            let r=regions.iter().find(|(_,new,_)|new==n).unwrap().2;
            Ok(RgbaImage::new(r.2,r.3))
        },&cancel).unwrap();
        assert_eq!(reads,3);assert_eq!(d.sprites.len(),6);
        assert!(d.sprites.iter().all(|s|s.pixels.get_pixel(0,0).0==[1,2,3,4]));
        let dir=tempfile::tempdir().unwrap();let path=dir.path().join("selected.zip");
        assert!(export(&d,&BTreeSet::new(),&path).is_err());
        assert!(export(&d,&BTreeSet::from([99]),&path).is_err());
        export(&d,&BTreeSet::from([2,4]),&path).unwrap();
        let mut zip=zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
        assert_eq!(zip.len(),2);assert_eq!(zip.by_index(0).unwrap().name(),d.sprites[2].target.as_str());
        let n=&regions[0].1;assert!(collision(&BTreeSet::from([n.to_ascii_uppercase().to_ascii_lowercase()]),n));
        assert!(collision(&BTreeSet::from([format!("{n}/child")]),n));
        assert!(collision(&BTreeSet::from([n.rsplit_once('/').unwrap().0.to_owned()]),n));
    }
    #[test]fn unchanged_crop_omits_output_but_exact_rgba_changes_and_hd_are_preserved(){
        let(old,new,r)=hud_preview::migration_regions().remove(0);
        let source=BTreeSet::from([old.clone()]);let target=BTreeSet::from([new.clone()]);
        let flag=AtomicBool::new(false);
        let base=RgbaImage::from_pixel(256,256,image::Rgba([1,2,3,0]));
        let d=prepare(&source,&target,&source,|_|Ok(base.clone()),|_|Ok(base.clone()),|_|bail!("Unchanged crop must not load target"),&flag).unwrap();
        assert_eq!(d.unchanged,1);assert!(d.sprites.is_empty());
        let mut changed=base.clone();
        changed.put_pixel(r.0,r.1,image::Rgba([4,2,3,0]));
        let d=prepare(&source,&target,&source,|_|Ok(changed.clone()),|_|Ok(base.clone()),|_|Ok(RgbaImage::new(r.2,r.3)),&flag).unwrap();
        assert_eq!(d.unchanged,0);assert_eq!(d.sprites.len(),1);assert_eq!(d.sprites[0].pixels.get_pixel(0,0).0,[4,2,3,0]);
        let hd=RgbaImage::from_pixel(512,512,image::Rgba([1,2,3,0]));
        let d=prepare(&source,&target,&source,|_|Ok(hd.clone()),|_|Ok(base.clone()),|_|Ok(RgbaImage::new(r.2,r.3)),&flag).unwrap();
        assert_eq!(d.unchanged,0);assert_eq!(d.sprites.len(),1);assert_eq!(d.sprites[0].pixels.dimensions(),(r.2*2,r.3*2));
    }
    #[test]fn unavailable_or_invalid_source_baseline_blocks_without_target_read(){
        let(old,new,_)=hud_preview::migration_regions().remove(0);
        let source=BTreeSet::from([old]);let target=BTreeSet::from([new]);
        let flag=AtomicBool::new(false);
        let d=prepare(&source,&target,&source,|_|Ok(RgbaImage::new(256,256)),|_|bail!("missing"),|_|bail!("unexpected target read"),&flag).unwrap();
        assert!(d.sprites.is_empty());assert_eq!(d.unchanged,0);assert!(d.issues.iter().any(|s|s.contains("Source vanilla atlas unavailable")));
        let d=prepare(&source,&target,&source,|_|Ok(RgbaImage::new(256,256)),|_|Ok(RgbaImage::new(256,128)),|_|bail!("unexpected target read"),&flag).unwrap();
        assert!(d.sprites.is_empty());assert!(d.issues.iter().any(|s|s.contains("Source vanilla atlas dimensions")));
    }
    #[test]fn target_check_collision_and_no_clobber(){
        let(old,new,r)=hud_preview::migration_regions().remove(0);
        let source=BTreeSet::from([old.clone()]);let target=BTreeSet::from([new.clone()]);
        let overrides=source.clone();let flag=AtomicBool::new(false);
        let d=prepare(&source,&target,&overrides,|_|Ok(RgbaImage::new(256,256)),|_|Ok(RgbaImage::from_pixel(256,256,image::Rgba([1,2,3,4]))),|_|Ok(RgbaImage::new(r.2,r.3)),&flag).unwrap();
        assert_eq!(d.sprites.len(),1);
        let dir=tempfile::tempdir().unwrap();let path=dir.path().join("fragment.zip");export(&d,&BTreeSet::from([0]),&path).unwrap();
        let before=std::fs::read(&path).unwrap();assert!(export(&d,&BTreeSet::from([0]),&path).is_err());assert_eq!(std::fs::read(&path).unwrap(),before);
        let mut archive=zip::ZipArchive::new(Cursor::new(before)).unwrap();assert_eq!(archive.len(),1);assert_eq!(archive.by_index(0).unwrap().name(),new.as_str());
        let bad=prepare(&source,&target,&overrides,|_|Ok(RgbaImage::new(256,256)),|_|Ok(RgbaImage::from_pixel(256,256,image::Rgba([1,2,3,4]))),|_|Ok(RgbaImage::new(1,1)),&flag).unwrap();assert!(bad.sprites.is_empty());
        let mut occupied=overrides;occupied.insert(new);
        let d=prepare(&source,&target,&occupied,|_|bail!("unexpected read"),|_|bail!("unexpected source"),|_|bail!("unexpected dimensions"),&flag).unwrap();assert!(d.sprites.is_empty());
    }
}
