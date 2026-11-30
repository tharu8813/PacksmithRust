//! Native CI input handshake. Publishes known widget centers and text focus
//! acknowledgments; external drivers send real OS input on disposable desktops.
use crate::{App,Content};
use anyhow::{ensure,Context,Result};
use eframe::egui;
use serde::Serialize;
use std::{io::Write,path::PathBuf};
pub(crate) const STEPS:u32=28;
const SHADER:&str="assets/smoke/shaders/core/test.fsh";
const MARKER:&str="// input smoke";
const LANG:&str="assets/smoke/lang/en_us.json";
const BATCH_LANG:&str="Saved by native batch shortcut";
const BATCH_SHADER:&str="// batch shortcut smoke";
const RECOVERY_LANG:&[u8]=br#"{"block.smoke.test":"Recovered fixture"}"#;
const SHORTCUT_LANG:&str="Saved after shortcut close cancellation";
const PANEL_PNG:&str="assets/smoke/textures/block/native_panel.png";
const PANEL_SHADER:&str="assets/smoke/shaders/core/native_panel.fsh";
const PANEL_SOURCE:&str="#version 150\nvoid main(){\n";
const PANEL_COLOR:[u8;4]=[21,72,143,255];
// A Tab attempt is acknowledged only after its release has reached the
// actual UI. Never queue a second Tab based on a wall-clock focus timeout.
#[derive(Default)]
struct TabHandshake{pending:bool,attempts:u32}
impl TabHandshake{
    fn pressed(&mut self){self.pending=true;}
    fn released(&mut self,focused:bool)->Option<(u32,&'static str)>{
        if !self.pending{return None;}
        self.pending=false;self.attempts+=1;
        Some((self.attempts,if focused{"focused"}else{"not-focused"}))
    }
}
#[derive(Serialize)]
struct Command{step:u32,action:&'static str,x:i32,y:i32}
pub(crate) struct Input{dir:PathBuf,stage:u32,issued:bool,last_center:Option<(i32,i32)>,focused:bool,search_len:usize,search_prefix:bool,pointer_ready:bool,observations:u32,last_observation:Option<String>,batch_ready:bool,recovery_dir:Option<PathBuf>,resize_requested:bool,compact_ready:bool,tab_seen:bool,tab_handshake:TabHandshake,tab_focus_now:bool,enter_seen:bool,tab_clicked:bool,viewport_size:egui::Vec2}
impl Input{
    pub(crate) fn from_env()->Result<Option<Self>>{
        let Some(dir)=std::env::var_os("PACKSMITH_NATIVE_INPUT_DIR")else{return Ok(None);};
        let dir=PathBuf::from(dir);
        ensure!(dir.is_absolute()&&dir.is_dir(),"Expected existing absolute smoke input directory");
        ensure!(std::fs::read_dir(&dir)?.next().is_none(),"Smoke input directory must be empty");
        Ok(Some(Self{dir,stage:0,issued:false,last_center:None,focused:false,search_len:0,search_prefix:true,pointer_ready:false,observations:0,last_observation:None,batch_ready:false,recovery_dir:None,resize_requested:false,compact_ready:false,tab_seen:false,tab_handshake:Default::default(),tab_focus_now:false,enter_seen:false,tab_clicked:false,viewport_size:egui::Vec2::ZERO}))
    }
    pub(crate) fn completed(&self)->u32{self.stage}
    pub(crate) fn active(&self)->bool{self.stage<STEPS}
    pub(crate) fn diagnostic(&self)->String{format!("issued={}, pointer_ready={}, widget_focus={}, search_len={}, expected_prefix={}, compact_ready={}, viewport={:?}, tab_seen={}, tab_attempts={}, tab_pending={}, tab_focus_now={}, enter_seen={}, tab_clicked={}",self.issued,self.pointer_ready,self.focused,self.search_len,self.search_prefix,self.compact_ready,self.viewport_size,self.tab_seen,self.tab_handshake.attempts,self.tab_handshake.pending,self.tab_focus_now,self.enter_seen,self.tab_clicked)}
    pub(crate) fn capture(&mut self,target:&str,response:&egui::Response)->Result<()>{
        if !response.enabled(){return Ok(());}
        let (expected,action)=match self.stage{
            0=>("library","click"),1=>("search","search"),2=>("shader-resource","click"),
            3=>("shader-text","edit"),4=>("close","click"),5=>("cancel","click"),
            6=>("close","save"),7=>("close","click"),
            8 if self.batch_ready=>("close","save-all"),9=>("close","click"),
            10=>("import-recovery-cancel","click"),11=>("import-recovery-restore","click"),
            12 if self.compact_ready=>("library","click"),13=>("keyboard-document","keyboard-tab"),
            14=>("close","next-tab"),15=>("library","previous-tab"),
            16|17=>("json-inspector","click"),18=>("close","close-tab"),19=>("cancel","click"),
            20=>("close","save"),21=>("close","close-tab"),
            22|23=>("pixel-inspector","click"),24=>("close","close-tab"),
            25|26=>("shader-diagnostics","click"),27=>("close","close-tab"),_=>return Ok(()),
        };
        if target!=expected{return Ok(());}
        if self.issued{
            // Windows waits for actual egui hit-testing before pressing the
            // mouse. OS cursor positioning alone is not a frame acknowledgment.
            // This observes real events; it never sets focus or alters input.
            #[cfg(windows)]
            if !matches!(self.stage,6|8|13|14|15|18|20|21|24|27){
                let scale=response.ctx.pixels_per_point();
                let pointer=response.ctx.input(|i|i.pointer.hover_pos()).map(|p|((p.x*scale).round()as i32,(p.y*scale).round()as i32));
                let near=pointer.zip(self.last_center).is_some_and(|(p,c)|p.0.abs_diff(c.0)<=4&&p.1.abs_diff(c.1)<=4);
                let hovered=response.hovered();
                let detail=format!("stage={} target={:?} pointer={pointer:?} hovered={hovered} focus={} rect={:?} scale={scale}",self.stage,self.last_center,response.has_focus(),response.interact_rect);
                if self.observations<32&&self.last_observation.as_ref()!=Some(&detail){
                    // Bounded fixture-only observations for failed handshakes.
                    std::fs::write(self.dir.join(format!("pointer-state-{}.txt",self.stage)),detail.as_bytes())?;
                    self.last_observation=Some(detail);self.observations+=1;
                }
                if !self.pointer_ready&&hovered&&near{
                    let mut tmp=tempfile::NamedTempFile::new_in(&self.dir)?;
                    tmp.write_all(b"ready")?;tmp.as_file().sync_all()?;
                    tmp.persist_noclobber(self.dir.join(format!("pointer-{}.txt",self.stage)))?;
                    self.pointer_ready=true;
                }
            }
            if self.stage==13{
                self.tab_focus_now=response.has_focus();
                self.enter_seen|=response.ctx.input(|i|i.key_pressed(egui::Key::Enter));
                self.tab_clicked|=response.clicked();
                if response.ctx.input(|i|i.key_released(egui::Key::Tab)){
                    if let Some((attempt,status))=self.tab_handshake.released(self.tab_focus_now){
                        let mut tmp=tempfile::NamedTempFile::new_in(&self.dir)?;
                        tmp.write_all(status.as_bytes())?;tmp.as_file().sync_all()?;
                        tmp.persist_noclobber(self.dir.join(format!("tab-{}-{attempt}.txt",self.stage)))?;
                        self.focused=self.tab_focus_now;
                    }
                }
            }
            if matches!(self.stage,1|3)&&response.has_focus()&&!self.focused{
                // Acknowledge egui focus, not just foreground OS window.
                // No content is written, and no programmatic focus is requested.
                let mut tmp=tempfile::NamedTempFile::new_in(&self.dir)?;
                tmp.write_all(b"focused")?;tmp.as_file().sync_all()?;
                tmp.persist_noclobber(self.dir.join(format!("focus-{}.txt",self.stage)))?;
                self.focused=true;
            }
            return Ok(());
        }
        let center=response.interact_rect.center()*response.ctx.pixels_per_point();
        ensure!(center.x.is_finite()&&center.y.is_finite()&&center.x>=0.&&center.y>=0.,"Invalid widget center");
        let xy=(center.x.round()as i32,center.y.round()as i32);
        // The modal can reposition after its first layout pass.
        if self.last_center!=Some(xy){self.last_center=Some(xy);return Ok(());}
        let command=Command{step:self.stage,action,x:xy.0,y:xy.1};
        let mut tmp=tempfile::NamedTempFile::new_in(&self.dir)?;
        tmp.write_all(&serde_json::to_vec(&command)?)?;tmp.as_file().sync_all()?;
        tmp.persist_noclobber(self.dir.join(format!("step-{}.json",self.stage)))?;
        self.issued=true;Ok(())
    }
    pub(crate) fn drive(&mut self,app:&mut App,ctx:&egui::Context)->Result<()>{
        self.search_len=app.search.chars().count();self.search_prefix="test.fsh".starts_with(&app.search);
        ensure!(app.error.is_none(),"Unexpected input workflow error: {:?}",app.error);
        if app.pending.is_some()||!self.active(){return Ok(());}
        // Prepare two dirty fixture tabs only after the original eight
        // native input steps. Actual save-all must be triggered by OS input.
        if self.stage==8&&!self.batch_ready{
            if app.docs.len()==1{
                ensure!(app.docs[0].name==LANG&&!app.docs[0].dirty(),"Unexpected batch fixture starting tab");
                app.open_resource(SHADER.into(),ctx);
                return Ok(());
            }
            ensure!(app.docs.len()==2&&app.active==Some(1)&&app.docs[0].name==LANG&&app.docs[1].name==SHADER&&!app.any_dirty(),"Unexpected batch fixture tabs");
            let Content::Json{value,..}=&mut app.docs[0].content else{anyhow::bail!("Expected JSON batch fixture");};
            value["block.smoke.test"]=serde_json::json!(BATCH_LANG);
            let Content::Shader{code,..}=&mut app.docs[1].content else{anyhow::bail!("Expected shader batch fixture");};
            ensure!(code.contains(MARKER)&&!code.contains(BATCH_SHADER),"Unexpected shader fixture content");
            code.push_str("\n");code.push_str(BATCH_SHADER);code.push('\n');
            ensure!(app.docs.iter().all(|d|d.dirty()),"Batch fixture tabs not dirty");
            self.batch_ready=true;
        }
        // A second isolated fixture simulates an interrupted ZIP import.
        // Opening it invokes the normal recovery dialog; only the external
        // driver may click the cancel/restore buttons.
        if self.stage==10&&self.recovery_dir.is_none(){
            ensure!(!app.any_dirty()&&app.import_recovery.is_none(),"Unexpected recovery setup state");
            let dir=app.cache.join("native-recovery-project");
            let vanilla=crate::core::Vanilla::open(&app.cache,"1.20.1")?;
            let p=crate::core::Project::create(dir.clone(),"Native recovery".into(),vanilla,(15,0))?;
            p.save(LANG,RECOVERY_LANG)?;
            std::fs::rename(p.pack(),dir.join(".packsmith-import-backup"))?;
            app.open_project_path(dir.clone())?;
            ensure!(app.import_recovery.as_ref().is_some_and(|(path,state)|path==&dir&&*state==crate::core::ImportRecovery::MissingPack),"Missing recovery confirmation");
            self.recovery_dir=Some(dir);
        }
        if self.stage==11&&!self.issued&&app.import_recovery.is_none(){
            let dir=self.recovery_dir.as_ref().context("Missing recovery fixture")?.clone();
            app.open_project_path(dir.clone())?;
            ensure!(app.import_recovery.as_ref().is_some_and(|(path,state)|path==&dir&&*state==crate::core::ImportRecovery::MissingPack),"Recovery dialog did not reopen");
        }
        // Resize only the isolated fixture window, after the original 12 steps.
        // Wait for the actual logical viewport before issuing any new input.
        if self.stage==12{
            if !self.resize_requested{
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(960.0,640.0)));
                self.resize_requested=true;
                return Ok(());
            }
            self.viewport_size=ctx.screen_rect().size();
            self.compact_ready=(self.viewport_size.x-960.0).abs()<=4.0&&(self.viewport_size.y-640.0).abs()<=4.0;
            if !self.compact_ready{return Ok(());}
            if app.docs.is_empty(){
                app.open_resource(LANG.into(),ctx);
                self.compact_ready=false;
                return Ok(());
            }
            ensure!(app.docs.len()==1&&app.docs[0].name==LANG&&!app.any_dirty(),"Unexpected compact keyboard fixture");
        }
        if self.stage==13{
            self.viewport_size=ctx.screen_rect().size();
            ensure!((self.viewport_size.x-960.0).abs()<=4.0&&(self.viewport_size.y-640.0).abs()<=4.0,"Compact viewport changed during keyboard navigation");
            if self.issued&&ctx.input(|i|i.key_pressed(egui::Key::Tab)){self.tab_seen=true;self.tab_handshake.pressed();}
        }
        if self.stage>=14{
            self.viewport_size=ctx.screen_rect().size();
            ensure!((self.viewport_size.x-960.0).abs()<=4.0&&(self.viewport_size.y-640.0).abs()<=4.0,"Compact viewport changed during shortcut tests");
        }
        if self.stage==16&&!self.issued{
            ensure!(app.inspector_open,"Expected initially open JSON inspector");
        }
        if self.stage==18&&!self.issued{
            ensure!(app.docs.len()==1&&app.active==Some(0)&&app.inspector_open,"Unexpected dirty-close fixture state");
            let Content::Json{value,..}=&mut app.docs[0].content else{anyhow::bail!("Expected JSON shortcut fixture");};
            // Prepare a dirty fixture; only the external driver can close/save it.
            value["block.smoke.test"]=serde_json::json!(SHORTCUT_LANG);
            ensure!(app.docs[0].dirty(),"Shortcut fixture not dirty");
        }
        // Fresh isolated documents, prepared only after the original 22
        // stages. The toggle and close actions must come from OS input.
        if matches!(self.stage,22|25)&&!self.issued&&app.docs.is_empty(){
            let project=app.project.as_ref().context("Missing panel fixture project")?;
            let name=if self.stage==22{
                let mut png=std::io::Cursor::new(Vec::new());
                image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(8,8,image::Rgba(PANEL_COLOR)))
                    .write_to(&mut png,image::ImageFormat::Png)?;
                project.save(PANEL_PNG,&png.into_inner())?;
                PANEL_PNG
            }else{
                project.save(PANEL_SHADER,PANEL_SOURCE.as_bytes())?;
                PANEL_SHADER
            };
            app.refresh()?;
            app.open_resource(name.into(),ctx);
            return Ok(());
        }
        if matches!(self.stage,22|23|24){
            ensure!(app.docs.len()<=1,"Unexpected pixel fixture tabs");
            if let Some(d)=app.docs.first(){
                ensure!(d.name==PANEL_PNG&&!d.dirty(),"Pixel panel changed document state");
                let Content::Pixel(pixel)=&d.content else{anyhow::bail!("Expected pixel fixture");};
                ensure!(pixel.image.dimensions()==(8,8)&&pixel.image.pixels().all(|p|p.0==PANEL_COLOR),"Pixel panel changed image");
            }
        }
        let diagnostic_visible=ctx.data(|data|data.get_temp::<bool>(egui::Id::new((&PANEL_SHADER.to_owned(),"shader_diagnostics_visible")))).unwrap_or(true);
        if matches!(self.stage,25|26|27){
            ensure!(app.docs.len()<=1,"Unexpected shader fixture tabs");
            if let Some(d)=app.docs.first(){
                ensure!(d.name==PANEL_SHADER&&!d.dirty(),"Shader panel changed document state");
                let Content::Shader{code,diagnostics,check_dirty,..}=&d.content else{anyhow::bail!("Expected shader fixture");};
                ensure!(code==PANEL_SOURCE,"Shader panel changed source");
                if !*check_dirty{
                    let expected=crate::shader::basic(PANEL_SHADER,PANEL_SOURCE);
                    ensure!(!expected.is_empty()&&diagnostics.len()==expected.len()&&diagnostics.iter().zip(&expected).all(|(a,b)|a.file==b.file&&a.line==b.line&&a.message==b.message),"Shader diagnostics lost or changed");
                }
            }
        }
        if !self.issued{return Ok(());}
        let doc=app.active.and_then(|i|app.docs.get(i));
        let shader=doc.filter(|d|d.name==SHADER);
        let edited=shader.is_some_and(|d|matches!(&d.content,Content::Shader{code,..} if code.contains(MARKER)));
        let advance=match self.stage{
            0=>app.active.is_none(),
            1=>app.search=="test.fsh",
            2=>shader.is_some()&&app.docs.len()==2,
            3=>edited&&shader.is_some_and(|d|d.dirty()),
            4=>app.confirm_close==app.active&&app.confirm_close.is_some()&&edited,
            5=>app.confirm_close.is_none()&&edited&&shader.is_some_and(|d|d.dirty()),
            6=>{
                if edited&&shader.is_some_and(|d|!d.dirty()){
                    let p=app.project.as_ref().context("Missing fixture project")?;
                    let bytes=std::fs::read(p.pack().join(SHADER))?;
                    ensure!(String::from_utf8(bytes)?.contains(MARKER),"Shortcut did not persist text");
                    true
                }else{false}
            }
            7|9=>app.docs.len()==1&&app.confirm_close.is_none()&&!app.any_dirty()&&app.docs.iter().all(|d|d.name!=SHADER),
            8=>{
                if self.batch_ready&&app.docs.len()==2&&app.docs.iter().all(|d|!d.dirty()){
                    let p=app.project.as_ref().context("Missing batch fixture project")?;
                    let json:serde_json::Value=serde_json::from_slice(&std::fs::read(p.pack().join(LANG))?)?;
                    ensure!(json["block.smoke.test"]==serde_json::json!(BATCH_LANG),"Save-all did not persist inactive JSON tab");
                    let code=std::fs::read_to_string(p.pack().join(SHADER))?;
                    ensure!(code.contains(MARKER)&&code.contains(BATCH_SHADER),"Save-all did not persist active shader tab");
                    true
                }else{false}
            }
            10=>{
                if app.import_recovery.is_none(){
                    let dir=self.recovery_dir.as_ref().context("Missing recovery fixture")?;
                    ensure!(app.project.as_ref().is_some_and(|p|p.dir!=*dir)&&app.docs.len()==1&&!app.any_dirty(),"Cancel replaced current workspace");
                    ensure!(!dir.join("pack").exists(),"Cancel restored without confirmation");
                    ensure!(std::fs::read(dir.join(".packsmith-import-backup").join(LANG))?==RECOVERY_LANG,"Cancel changed backup");
                    true
                }else{false}
            }
            11=>{
                if app.import_recovery.is_none(){
                    let dir=self.recovery_dir.as_ref().context("Missing recovery fixture")?;
                    ensure!(app.project.as_ref().is_some_and(|p|p.dir==*dir),"Restored project not opened");
                    ensure!(!dir.join(".packsmith-import-backup").exists(),"Backup rename incomplete");
                    ensure!(std::fs::read(dir.join("pack").join(LANG))?==RECOVERY_LANG,"Restored bytes differ");
                    ensure!(app.docs.is_empty()&&app.active.is_none()&&!app.any_dirty(),"Restored workspace retained stale tabs");
                    ensure!(app.entries.iter().any(|e|e.name==LANG&&e.modified),"Restored resource missing from catalog");
                    true
                }else{false}
            }
            12=>self.compact_ready&&app.active.is_none(),
            13=>self.tab_seen&&self.focused&&doc.is_some_and(|d|d.name==LANG&&!d.dirty())&&app.docs.len()==1&&!app.any_dirty(),
            14=>app.active.is_none()&&app.docs.len()==1&&!app.any_dirty(),
            15=>doc.is_some_and(|d|d.name==LANG&&!d.dirty())&&app.docs.len()==1,
            16=>!app.inspector_open&&doc.is_some_and(|d|d.name==LANG&&!d.dirty()),
            17=>app.inspector_open&&doc.is_some_and(|d|d.name==LANG&&!d.dirty()),
            18=>app.confirm_close==Some(0)&&doc.is_some_and(|d|d.name==LANG&&d.dirty())&&app.docs.len()==1,
            19=>app.confirm_close.is_none()&&doc.is_some_and(|d|d.name==LANG&&d.dirty())&&app.docs.len()==1,
            20=>{
                if doc.is_some_and(|d|d.name==LANG&&!d.dirty()){
                    let p=app.project.as_ref().context("Missing compact fixture project")?;
                    let json:serde_json::Value=serde_json::from_slice(&std::fs::read(p.pack().join(LANG))?)?;
                    ensure!(json["block.smoke.test"]==serde_json::json!(SHORTCUT_LANG),"Shortcut save lost fixture edit");
                    true
                }else{false}
            }
            21=>app.docs.is_empty()&&app.active.is_none()&&app.confirm_close.is_none()&&!app.any_dirty(),
            22=>!app.pixel_inspector_open&&doc.is_some_and(|d|d.name==PANEL_PNG&&!d.dirty()),
            23=>app.pixel_inspector_open&&doc.is_some_and(|d|d.name==PANEL_PNG&&!d.dirty()),
            24|27=>app.docs.is_empty()&&app.active.is_none()&&app.confirm_close.is_none()&&!app.any_dirty(),
            25|26=>diagnostic_visible==(self.stage==26)&&doc.is_some_and(|d|d.name==PANEL_SHADER&&!d.dirty()&&matches!(&d.content,Content::Shader{check_dirty:false,diagnostics,..} if !diagnostics.is_empty())),
            _=>false,
        };
        if advance{self.stage+=1;self.issued=false;self.last_center=None;self.focused=false;self.pointer_ready=false;self.observations=0;self.last_observation=None;}
        Ok(())
    }
}

#[cfg(test)]
mod tests{
    use super::TabHandshake;
    #[test]fn tab_attempt_acknowledges_release_once_and_current_focus(){
        let mut h=TabHandshake::default();
        assert_eq!(h.released(true),None);
        h.pressed();h.pressed(); // repeated press does not create another attempt
        assert_eq!(h.released(false),Some((1,"not-focused")));
        assert_eq!(h.released(true),None);
        h.pressed();assert_eq!(h.released(true),Some((2,"focused")));
        assert_eq!(h.attempts,2);assert!(!h.pending);
    }
}
