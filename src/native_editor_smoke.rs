//! Drive real App commands across native update passes using generated assets.
//! This is command-level GUI integration, not mouse/keyboard automation.
use super::{App,Content};
use crate::core::{Project,Vanilla};
use anyhow::{ensure,Context,Result};
use eframe::egui;
use serde_json::{json,Value};
use std::sync::atomic::AtomicBool;
const LANG:&str="assets/smoke/lang/en_us.json";
const SHADER:&str="assets/smoke/shaders/core/test.fsh";
const ORIGINAL:&[u8]=br#"{"block.smoke.test":"Original"}"#;
const EDITED:&str="Saved by native workflow";
pub(crate) const STEPS:u32=10;
#[derive(Default)]
pub(crate) struct Workflow{stage:u32}
impl Workflow{
    pub(crate) fn completed(&self)->u32{self.stage}
    pub(crate) fn drive(&mut self,app:&mut App,ctx:&egui::Context)->Result<()>{
        if self.stage==STEPS{return Ok(());}
        // Stage 4 deliberately opens the unsaved-change dialogs. All other
        // unexpected application errors fail the test.
        if self.stage!=4{ensure!(app.error.is_none(),"Editor reported an unexpected error: {:?}",app.error);}
        if app.pending.is_some(){return Ok(());}
        match self.stage{
            0=>{
                // Keep the initial landing screen for one complete update pass.
                ensure!(app.project.is_none(),"Expected empty landing screen");
            }
            1=>{
                let dir=app.cache.join("native-smoke-project");
                let v=Vanilla::open(&app.cache,"1.20.1")?;
                let p=Project::create(dir.clone(),"Native smoke".into(),v,(15,0))?;
                p.save(LANG,ORIGINAL)?;
                p.save(SHADER,b"#version 150\nvoid main(){}\n")?;
                app.set_project(Project::open(dir,&app.cache)?)?;
                ensure!(app.docs.is_empty()&&app.active.is_none(),"Initial tabs not empty");
                ensure!(app.entries.iter().any(|e|e.name==LANG)&&app.entries.iter().any(|e|e.name==SHADER),"Fixture catalog entries missing");
            }
            2=>app.open_resource(LANG.into(),ctx),
            3=>{
                ensure!(app.docs.len()==1&&app.active==Some(0),"JSON open worker did not activate tab");
                let d=&mut app.docs[0];ensure!(d.name==LANG&&!d.dirty(),"Incorrect initial document");
                let Content::Json{value,..}=&mut d.content else{anyhow::bail!("Expected JSON editor");};
                value["block.smoke.test"]=json!(EDITED);
                ensure!(app.any_dirty(),"Dirty edit not detected");
                ensure!(!app.project_switch_ok()&&app.error.is_some(),"Dirty project switch not blocked");
                app.error=None;
                app.request_close(0);
                ensure!(app.confirm_close==Some(0)&&app.docs.len()==1,"Dirty tab close was not deferred");
            }
            4=>{
                ensure!(app.confirm_close==Some(0)&&app.any_dirty(),"Dirty close confirmation lost");
                app.confirm_close=None; // Cancel close; keep edit.
                app.save(0)?;
                ensure!(!app.any_dirty()&&app.project_switch_ok(),"Save did not clear dirty guard");
                let p=app.project.as_ref().context("Missing fixture project")?;
                let value:Value=serde_json::from_slice(&p.read(LANG,&AtomicBool::new(false))?)?;
                ensure!(value["block.smoke.test"]==json!(EDITED),"Saved JSON did not reach disk");
                ensure!(app.entries.iter().any(|e|e.name==LANG&&e.modified),"Saved catalog entry missing");
            }
            5=>app.open_resource(SHADER.into(),ctx),
            6=>{
                ensure!(app.docs.len()==2&&app.active==Some(1)&&app.docs[1].name==SHADER,"Shader tab not active");
                ensure!(matches!(&app.docs[1].content,Content::Shader{..}),"Expected shader editor");
            }
            7=>{
                app.open_resource(LANG.into(),ctx);
                ensure!(app.docs.len()==2&&app.active==Some(0)&&app.pending.is_none(),"Existing tab selection duplicated or reloaded document");
                app.request_close(1);
                ensure!(app.docs.len()==1&&app.active==Some(0)&&app.confirm_close.is_none(),"Clean tab close failed");
            }
            8=>{
                let dir=app.project.as_ref().context("Missing fixture project")?.dir.clone();
                ensure!(app.project_switch_ok(),"Clean project switch blocked");
                app.set_project(Project::open(dir,&app.cache)?)?;
                ensure!(app.docs.is_empty()&&app.active.is_none(),"Reopen retained stale tabs");
                app.open_resource(LANG.into(),ctx);
            }
            9=>{
                ensure!(app.docs.len()==1&&app.active==Some(0),"Saved resource reopen failed");
                let d=&app.docs[0];
                let Content::Json{value,..}=&d.content else{anyhow::bail!("Reopened document not JSON");};
                ensure!(value["block.smoke.test"]==json!(EDITED)&&!d.dirty(),"Reopened edit missing or dirty");
            }
            _=>unreachable!(),
        }
        self.stage+=1;Ok(())
    }
}
