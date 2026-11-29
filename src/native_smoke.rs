//! Explicit native smoke mode, isolated from user data. Uses egui's actual
//! framebuffer readback, not a synthetic screenshot. Opens only a generated fixture.
use anyhow::{bail,Context,Result};
use eframe::egui;
use serde::Serialize;
use std::{io::Write,path::{Path,PathBuf},sync::{Arc,Mutex},time::{Duration,Instant}};
#[derive(Debug,Serialize)]
pub(crate) struct Report{
    schema_version:u32,app_version:&'static str,frames:u32,width:usize,height:usize,
    sampled_distinct_colors:usize,editor_steps:u32,clean_exit:bool,
}
#[derive(Default)]
pub(crate) struct Evidence{report:Option<Report>,failure:Option<String>}
pub(crate) type Shared=Arc<Mutex<Evidence>>;
pub(crate) struct Smoke{
    started:Instant,frames:u32,requested:bool,shared:Shared,workflow:crate::native_editor_smoke::Workflow,failed:bool,
}
impl Smoke{
    pub(crate) fn new(shared:Shared)->Self{Self{started:Instant::now(),frames:0,requested:false,shared,workflow:Default::default(),failed:false}}
    pub(crate) fn exited(&self){if let Ok(mut r)=self.shared.lock(){if let Some(r)=r.report.as_mut(){r.clean_exit=true;}}}
    pub(crate) fn drive(&mut self,app:&mut crate::App,ctx:&egui::Context){
        if self.failed{return;}
        if let Err(e)=self.workflow.drive(app,ctx){
            self.failed=true;
            if let Ok(mut evidence)=self.shared.lock(){evidence.failure=Some(format!("Editor workflow step {}: {e:#}",self.workflow.completed()));}
            // Fixture only: allow close without leaving a dirty-test window behind.
            app.confirm_close=None;app.error=None;app.docs.clear();app.active=None;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
    pub(crate) fn tick(&mut self,ctx:&egui::Context){
        if self.failed{return;}
        self.frames=self.frames.saturating_add(1);
        if self.started.elapsed()>Duration::from_secs(30){
            self.failed=true;
            if let Ok(mut evidence)=self.shared.lock(){evidence.failure=Some(format!("Native smoke timed out at editor step {}",self.workflow.completed()));}
            // The outer runner also enforces a hard process timeout if a dirty guard blocks close.
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);return;
        }
        if self.requested{
            let screenshot=ctx.input(|i|i.events.iter().find_map(|e|match e{
                egui::Event::Screenshot{viewport_id,image,..} if *viewport_id==egui::ViewportId::ROOT=>Some(image.clone()),
                _=>None,
            }));
            if let Some(image)=screenshot{
                if let Ok((width,height,colors))=inspect(&image){
                    if let Ok(mut report)=self.shared.lock(){
                        report.report=Some(Report{schema_version:1,app_version:env!("CARGO_PKG_VERSION"),frames:self.frames,width,height,sampled_distinct_colors:colors,editor_steps:self.workflow.completed(),clean_exit:false});
                    }
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);return;
            }
        }else if self.frames>=3&&self.workflow.completed()==crate::native_editor_smoke::STEPS{
            self.requested=true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}
fn inspect(image:&egui::ColorImage)->Result<(usize,usize,usize)>{
    let [w,h]=image.size;
    if w<320||h<240||w.checked_mul(h)!=Some(image.pixels.len())||image.pixels.len()>32*1024*1024{bail!("Invalid framebuffer size");}
    let step=(image.pixels.len()/8192).max(1);
    let colors:std::collections::BTreeSet<_>=image.pixels.iter().step_by(step).map(|p|p.to_array()).collect();
    if colors.len()<8{bail!("Framebuffer appears blank or uniform");}
    Ok((w,h,colors.len()))
}
pub(crate) fn report_path()->Result<Option<PathBuf>>{
    let mut args=std::env::args_os().skip(1);
    let Some(first)=args.next()else{return Ok(None);};
    if first!="--native-smoke"{return Ok(None);}
    let path=PathBuf::from(args.next().context("Missing native smoke report path")?);
    if args.next().is_some(){bail!("Unexpected native smoke arguments");}
    if !path.is_absolute()||path.extension().and_then(|s|s.to_str())!=Some("json"){bail!("Expected absolute JSON report path");}
    if std::fs::symlink_metadata(&path).is_ok(){bail!("Smoke report already exists");}
    Ok(Some(path))
}
// Only explicit smoke mode writes raw startup errors to its selected output directory.
// Never include these errors in normal user's automatic diagnostic reports.
pub(crate) fn write_failure(path:&Path,error:&anyhow::Error)->Result<()>{
    let dest=path.with_extension("error.txt");
    let mut tmp=tempfile::NamedTempFile::new_in(path.parent().context("Missing failure directory")?)?;
    let message=format!("{error:#}");
    let bounded:String=message.chars().take(4096).collect();
    tmp.write_all(bounded.as_bytes())?;tmp.as_file().sync_all()?;
    tmp.persist_noclobber(&dest)?;Ok(())
}
pub(crate) fn finish(shared:&Shared,path:&Path)->Result<()>{
    let evidence=shared.lock().map_err(|_|anyhow::anyhow!("Smoke report lock poisoned"))?;
    if let Some(error)=&evidence.failure{bail!("{error}");}
    let report=evidence.report.as_ref().context("No valid native framebuffer readback")?;
    if report.editor_steps!=crate::native_editor_smoke::STEPS{bail!("Incomplete native editor workflow");}
    if !report.clean_exit{bail!("Native exit callback not observed");}
    let mut tmp=tempfile::NamedTempFile::new_in(path.parent().context("Missing report directory")?)?;
    tmp.write_all(&serde_json::to_vec_pretty(report)?)?;tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)?;Ok(())
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn rejects_blank_and_small_framebuffers(){
        let blank=egui::ColorImage::new([320,240],egui::Color32::BLACK);
        assert!(inspect(&blank).is_err());
        let mut colorful=blank;
        for (i,p) in colorful.pixels.iter_mut().enumerate(){*p=egui::Color32::from_rgb((i%251)as u8,10,20);}
        assert!(inspect(&colorful).is_ok());
        assert!(inspect(&egui::ColorImage::new([1,1],egui::Color32::WHITE)).is_err());
    }
    #[test]fn failure_detail_is_bounded_and_never_overwritten(){
        let t=tempfile::tempdir().unwrap();let path=t.path().join("report.json");
        let error=anyhow::anyhow!("native startup: {}", "x".repeat(5000));
        write_failure(&path,&error).unwrap();
        let dest=path.with_extension("error.txt");
        let bytes=std::fs::read(&dest).unwrap();
        assert_eq!(bytes.len(),4096);assert!(bytes.starts_with(b"native startup:"));
        assert!(write_failure(&path,&anyhow::anyhow!("new error")).is_err());
        assert_eq!(std::fs::read(dest).unwrap(),bytes);assert!(!path.exists());
    }
    #[test]fn no_report_without_readback_and_no_overwrite(){
        let t=tempfile::tempdir().unwrap();let path=t.path().join("report.json");let shared=Shared::default();
        assert!(finish(&shared,&path).is_err());assert!(!path.exists());
        shared.lock().unwrap().report=Some(Report{schema_version:1,app_version:"test",frames:12,width:960,height:640,sampled_distinct_colors:20,editor_steps:crate::native_editor_smoke::STEPS,clean_exit:true});
        finish(&shared,&path).unwrap();
        let bytes=std::fs::read(&path).unwrap();assert!(finish(&shared,&path).is_err());assert_eq!(std::fs::read(path).unwrap(),bytes);
    }
}
