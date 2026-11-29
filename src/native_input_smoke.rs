//! Native CI input handshake. Publishes known widget centers and text focus
//! acknowledgments; external drivers send real OS input on disposable desktops.
use crate::{App,Content};
use anyhow::{ensure,Context,Result};
use eframe::egui;
use serde::Serialize;
use std::{io::Write,path::PathBuf};
pub(crate) const STEPS:u32=8;
const SHADER:&str="assets/smoke/shaders/core/test.fsh";
const MARKER:&str="// input smoke";
#[derive(Serialize)]
struct Command{step:u32,action:&'static str,x:i32,y:i32}
pub(crate) struct Input{dir:PathBuf,stage:u32,issued:bool,last_center:Option<(i32,i32)>,focused:bool,search_len:usize,search_prefix:bool,pointer_ready:bool,observations:u32,last_observation:Option<String>}
impl Input{
    pub(crate) fn from_env()->Result<Option<Self>>{
        let Some(dir)=std::env::var_os("PACKSMITH_NATIVE_INPUT_DIR")else{return Ok(None);};
        let dir=PathBuf::from(dir);
        ensure!(dir.is_absolute()&&dir.is_dir(),"Expected existing absolute smoke input directory");
        ensure!(std::fs::read_dir(&dir)?.next().is_none(),"Smoke input directory must be empty");
        Ok(Some(Self{dir,stage:0,issued:false,last_center:None,focused:false,search_len:0,search_prefix:true,pointer_ready:false,observations:0,last_observation:None}))
    }
    pub(crate) fn completed(&self)->u32{self.stage}
    pub(crate) fn active(&self)->bool{self.stage<STEPS}
    pub(crate) fn diagnostic(&self)->String{format!("issued={}, pointer_ready={}, text_focus={}, search_len={}, expected_prefix={}",self.issued,self.pointer_ready,self.focused,self.search_len,self.search_prefix)}
    pub(crate) fn capture(&mut self,target:&str,response:&egui::Response)->Result<()>{
        if !response.enabled(){return Ok(());}
        let (expected,action)=match self.stage{
            0=>("library","click"),1=>("search","search"),2=>("shader-resource","click"),
            3=>("shader-text","edit"),4=>("close","click"),5=>("cancel","click"),
            6=>("close","save"),7=>("close","click"),_=>return Ok(()),
        };
        if target!=expected{return Ok(());}
        if self.issued{
            // Windows waits for actual egui hit-testing before pressing the
            // mouse. OS cursor positioning alone is not a frame acknowledgment.
            // This observes real events; it never sets focus or alters input.
            #[cfg(windows)]
            if self.stage!=6{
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
    pub(crate) fn drive(&mut self,app:&App)->Result<()>{
        self.search_len=app.search.chars().count();self.search_prefix="test.fsh".starts_with(&app.search);
        ensure!(app.error.is_none(),"Unexpected input workflow error: {:?}",app.error);
        if !self.issued||app.pending.is_some()||!self.active(){return Ok(());}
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
            7=>app.docs.len()==1&&app.confirm_close.is_none()&&!app.any_dirty()&&app.docs.iter().all(|d|d.name!=SHADER),
            _=>false,
        };
        if advance{self.stage+=1;self.issued=false;self.last_center=None;self.focused=false;self.pointer_ready=false;self.observations=0;self.last_observation=None;}
        Ok(())
    }
}
