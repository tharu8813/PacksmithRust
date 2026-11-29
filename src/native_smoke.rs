//! Explicit native smoke mode, isolated from user data. Uses egui's actual
//! framebuffer readback, not a synthetic screenshot. Opens only a generated fixture.
use anyhow::{bail,Context,Result};
use eframe::egui;
use serde::Serialize;
use std::{io::Write,path::{Path,PathBuf},sync::{Arc,Mutex},time::{Duration,Instant}};
const IDLE_SETTLE:Duration=Duration::from_secs(3);
const IDLE_SAMPLE:Duration=Duration::from_secs(2);
const IDLE_MAX_FRAMES:u32=20;
#[derive(Clone,Copy,Debug,Serialize)]
struct IdleReport{elapsed_ms:u64,updates:u32}
impl IdleReport{
    fn valid(&self)->bool{(2000..=5000).contains(&self.elapsed_ms)&&self.updates<=IDLE_MAX_FRAMES}
}
#[derive(Default)]
struct IdleProbe{settle_start:Option<Instant>,sample_start:Option<Instant>,updates:u32}
enum IdleTick{Wait(Duration),Complete(IdleReport)}
impl IdleProbe{
    fn observe(&mut self,now:Instant)->IdleTick{
        let settle=*self.settle_start.get_or_insert(now);
        if let Some(start)=self.sample_start{
            let elapsed=now.saturating_duration_since(start);
            if elapsed>=IDLE_SAMPLE{
                return IdleTick::Complete(IdleReport{elapsed_ms:elapsed.as_millis().min(u64::MAX as u128)as u64,updates:self.updates});
            }
            self.updates=self.updates.saturating_add(1);
            IdleTick::Wait((IDLE_SAMPLE-elapsed).max(Duration::from_millis(16)))
        }else if now.saturating_duration_since(settle)>=IDLE_SETTLE{
            self.sample_start=Some(now);
            IdleTick::Wait(IDLE_SAMPLE)
        }else{
            IdleTick::Wait((IDLE_SETTLE-now.saturating_duration_since(settle)).max(Duration::from_millis(16)))
        }
    }
}
#[derive(Debug,Serialize)]
pub(crate) struct Report{
    schema_version:u32,app_version:&'static str,frames:u32,width:usize,height:usize,
    sampled_distinct_colors:usize,editor_steps:u32,input_steps:u32,clean_exit:bool,idle:Option<IdleReport>,
}
#[derive(Default)]
pub(crate) struct Evidence{report:Option<Report>,failure:Option<String>,trace:Option<std::fs::File>,expected_input_steps:u32}
pub(crate) type Shared=Arc<Mutex<Evidence>>;
pub(crate) fn start_trace(shared:&Shared,path:&Path)->Result<()>{
    let file=std::fs::OpenOptions::new().write(true).create_new(true).open(path.with_extension("trace.txt"))?;
    shared.lock().map_err(|_|anyhow::anyhow!("Smoke trace lock poisoned"))?.trace=Some(file);
    stage(shared,"smoke_arguments_validated");
    Ok(())
}
// Fixed labels only, no user data. Flush each stage so native termination
// can be diagnosed even if the final report never appears.
pub(crate) fn stage(shared:&Shared,label:&'static str){
    if let Ok(mut e)=shared.lock(){if let Some(file)=&mut e.trace{let _=writeln!(file,"{label}");let _=file.sync_data();}}
}
pub(crate) fn graphics_info(shared:&Shared,renderer:&str,version:&str){
    let bounded=|s:&str|s.chars().take(256).map(|c|if c.is_control(){' '}else{c}).collect::<String>();
    if let Ok(mut e)=shared.lock(){if let Some(file)=&mut e.trace{
        let _=writeln!(file,"gl_renderer={}\ngl_version={}",bounded(renderer),bounded(version));
        let _=file.sync_data();
    }}
}
pub(crate) struct Smoke{
    started:Instant,frames:u32,requested:bool,shared:Shared,workflow:crate::native_editor_smoke::Workflow,input:Option<crate::native_input_smoke::Input>,capture_error:Option<String>,failed:bool,idle_probe:IdleProbe,idle:Option<IdleReport>,
}
impl Smoke{
    pub(crate) fn new(shared:Shared,input:Option<crate::native_input_smoke::Input>)->Self{
        // Bind report validation to the requested mode, not the observed count.
        if let Ok(mut evidence)=shared.lock(){evidence.expected_input_steps=if input.is_some(){crate::native_input_smoke::STEPS}else{0};}
        Self{started:Instant::now(),frames:0,requested:false,shared,workflow:Default::default(),input,capture_error:None,failed:false,idle_probe:Default::default(),idle:None}
    }
    pub(crate) fn idle_active(&self)->bool{!self.failed&&self.input.is_some()&&self.idle.is_none()}
    pub(crate) fn input_active(&self)->bool{!self.failed&&self.workflow.completed()==crate::native_editor_smoke::STEPS&&self.input.as_ref().is_some_and(|i|i.active())}
    fn input_steps(&self)->u32{self.input.as_ref().map_or(0,|i|i.completed())}
    pub(crate) fn capture(&mut self,target:&str,response:&egui::Response){
        if !self.input_active(){return;}
        if let Some(input)=&mut self.input{if let Err(e)=input.capture(target,response){self.capture_error=Some(format!("{e:#}"));}}
    }
    pub(crate) fn exited(&self){if let Ok(mut r)=self.shared.lock(){if let Some(r)=r.report.as_mut(){r.clean_exit=true;}}}
    pub(crate) fn drive(&mut self,app:&mut crate::App,ctx:&egui::Context){
        if self.failed{return;}
        let result=if self.idle_active(){
            if app.project.is_none()&&app.pending.is_none()&&app.error.is_none()&&!app.show_new&&!app.show_add&&!app.any_dirty(){return;}
            Err(anyhow::anyhow!("Unexpected state during isolated welcome idle probe"))
        }else if let Some(error)=self.capture_error.take(){Err(anyhow::anyhow!("Input target: {error}"))}else if self.workflow.completed()<crate::native_editor_smoke::STEPS{self.workflow.drive(app,ctx)}else if let Some(input)=&mut self.input{input.drive(app,ctx)}else{Ok(())};
        if let Err(e)=result{
            self.failed=true;
            if let Ok(mut evidence)=self.shared.lock(){evidence.failure=Some(format!("Editor workflow step {}, input step {}: {e:#}",self.workflow.completed(),self.input_steps()));}
            // Fixture only: allow close without leaving a dirty-test window behind.
            app.confirm_close=None;app.error=None;app.docs.clear();app.active=None;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
    pub(crate) fn tick(&mut self,ctx:&egui::Context){
        if self.failed{return;}
        self.frames=self.frames.saturating_add(1);
        if self.frames==1{stage(&self.shared,"first_ui_frame");}
        if self.started.elapsed()>Duration::from_secs(if self.input.is_some(){40}else{30}){
            self.failed=true;
            let detail=self.input.as_ref().map(|i|i.diagnostic()).unwrap_or_default();
            if let Ok(mut evidence)=self.shared.lock(){evidence.failure=Some(format!("Native smoke timed out at editor step {}, input step {} ({detail})",self.workflow.completed(),self.input_steps()));}
            // The outer runner also enforces a hard process timeout if a dirty guard blocks close.
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);return;
        }
        if self.idle_active(){
            // No smoke heartbeat while sampling. Only a deadline wake-up;
            // other updates come from the application's normal repaint path
            // or native window events. The two boundary frames are excluded.
            match self.idle_probe.observe(Instant::now()){
                IdleTick::Wait(delay)=>ctx.request_repaint_after(delay),
                IdleTick::Complete(report)=>{
                    if !report.valid(){
                        self.failed=true;
                        if let Ok(mut evidence)=self.shared.lock(){evidence.failure=Some(format!("Welcome idle repaint budget exceeded or invalid duration: {report:?}"));}
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }else{
                        self.idle=Some(report);
                        stage(&self.shared,"welcome_idle_budget_passed");
                        ctx.request_repaint();
                    }
                }
            }
            return;
        }
        if self.requested{
            let screenshot=ctx.input(|i|i.events.iter().find_map(|e|match e{
                egui::Event::Screenshot{viewport_id,image,..} if *viewport_id==egui::ViewportId::ROOT=>Some(image.clone()),
                _=>None,
            }));
            if let Some(image)=screenshot{
                stage(&self.shared,"framebuffer_received");
                match inspect(&image){
                    Ok((width,height,colors))=>{
                        if let Ok(mut report)=self.shared.lock(){
                            report.report=Some(Report{schema_version:1,app_version:env!("CARGO_PKG_VERSION"),frames:self.frames,width,height,sampled_distinct_colors:colors,editor_steps:self.workflow.completed(),input_steps:self.input_steps(),clean_exit:false,idle:self.idle});
                        }
                        stage(&self.shared,"framebuffer_validated");
                    }
                    Err(e)=>{if let Ok(mut report)=self.shared.lock(){report.failure=Some(format!("Framebuffer validation: {e:#}"));}}
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);return;
            }
        }else if self.frames>=3&&self.workflow.completed()==crate::native_editor_smoke::STEPS&&!self.input_active(){
            stage(&self.shared,"editor_workflow_completed");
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
    if report.input_steps!=evidence.expected_input_steps{bail!("Native input workflow mismatch: expected {}, observed {}",evidence.expected_input_steps,report.input_steps);}
    if !report.clean_exit{bail!("Native exit callback not observed");}
    match (evidence.expected_input_steps>0,report.idle){
        (true,Some(idle)) if idle.valid()=>{},
        (false,None)=>{},
        _=>bail!("Missing or invalid welcome idle evidence"),
    }
    let mut tmp=tempfile::NamedTempFile::new_in(path.parent().context("Missing report directory")?)?;
    tmp.write_all(&serde_json::to_vec_pretty(report)?)?;tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)?;Ok(())
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn idle_probe_excludes_settle_and_boundary_frames(){
        let t=Instant::now();
        let mut probe=IdleProbe::default();
        assert!(matches!(probe.observe(t),IdleTick::Wait(d) if d==IDLE_SETTLE));
        for ms in [16,33,1000,2999]{
            assert!(matches!(probe.observe(t+Duration::from_millis(ms)),IdleTick::Wait(_)));
        }
        assert!(matches!(probe.observe(t+IDLE_SETTLE),IdleTick::Wait(d) if d==IDLE_SAMPLE));
        for ms in [3100,3500,4900]{
            assert!(matches!(probe.observe(t+Duration::from_millis(ms)),IdleTick::Wait(_)));
        }
        assert!(matches!(probe.observe(t+IDLE_SETTLE+IDLE_SAMPLE),IdleTick::Complete(r) if r.updates==3&&r.elapsed_ms==2000&&r.valid()));
        assert!(!IdleReport{elapsed_ms:1999,updates:0}.valid());
        assert!(!IdleReport{elapsed_ms:5001,updates:0}.valid());
        assert!(!IdleReport{elapsed_ms:2000,updates:IDLE_MAX_FRAMES+1}.valid());
    }
    #[test]fn rejects_blank_and_small_framebuffers(){
        let blank=egui::ColorImage::new([320,240],egui::Color32::BLACK);
        assert!(inspect(&blank).is_err());
        let mut colorful=blank;
        for (i,p) in colorful.pixels.iter_mut().enumerate(){*p=egui::Color32::from_rgb((i%251)as u8,10,20);}
        assert!(inspect(&colorful).is_ok());
        assert!(inspect(&egui::ColorImage::new([1,1],egui::Color32::WHITE)).is_err());
    }
    #[test]fn smoke_trace_is_explicit_and_no_clobber(){
        let t=tempfile::tempdir().unwrap();let path=t.path().join("report.json");let shared=Shared::default();
        stage(&shared,"not_written");assert!(!path.with_extension("trace.txt").exists());
        start_trace(&shared,&path).unwrap();stage(&shared,"first_ui_frame");
        assert!(start_trace(&Shared::default(),&path).is_err());
        assert_eq!(std::fs::read_to_string(path.with_extension("trace.txt")).unwrap(),"smoke_arguments_validated\nfirst_ui_frame\n");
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
    #[test]fn report_requires_exact_requested_input_count(){
        let t=tempfile::tempdir().unwrap();
        let steps=crate::native_input_smoke::STEPS;
        for expected in [0,steps]{
            for observed in [0,1,steps-1,steps,steps+1]{
                let path=t.path().join(format!("report-{expected}-{observed}.json"));
                let shared=Shared::default();
                {
                    let mut evidence=shared.lock().unwrap();
                    evidence.expected_input_steps=expected;
                    evidence.report=Some(Report{schema_version:1,app_version:"test",frames:12,width:960,height:640,sampled_distinct_colors:20,editor_steps:crate::native_editor_smoke::STEPS,input_steps:observed,clean_exit:true,idle:(expected>0).then_some(IdleReport{elapsed_ms:2000,updates:0})});
                }
                let result=finish(&shared,&path);
                assert_eq!(result.is_ok(),expected==observed);
                assert_eq!(path.exists(),expected==observed);
            }
        }
    }
    #[test]fn no_report_without_readback_and_no_overwrite(){
        let t=tempfile::tempdir().unwrap();let path=t.path().join("report.json");let shared=Shared::default();
        assert!(finish(&shared,&path).is_err());assert!(!path.exists());
        shared.lock().unwrap().report=Some(Report{schema_version:1,app_version:"test",frames:12,width:960,height:640,sampled_distinct_colors:20,editor_steps:crate::native_editor_smoke::STEPS,input_steps:0,clean_exit:true,idle:None});
        finish(&shared,&path).unwrap();
        let bytes=std::fs::read(&path).unwrap();assert!(finish(&shared,&path).is_err());assert_eq!(std::fs::read(path).unwrap(),bytes);
    }
}
