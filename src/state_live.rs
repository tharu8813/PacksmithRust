//! One independent cancellable state preview worker with debounced invalidation.
use crate::{blockstate::{self,Selection},core::Project,live_preview::Inputs,state_preview::{self,Output}};
use eframe::egui;
use serde_json::Value;
use std::{sync::{Arc,atomic::{AtomicBool,Ordering},mpsc},time::{Duration,Instant}};
const DEBOUNCE:Duration=Duration::from_millis(350);
struct Running{generation:u64,cancel:Arc<AtomicBool>,rx:mpsc::Receiver<Result<Output,String>>}
#[derive(Default)]
pub struct Live{
    pub selection:Option<Selection>,
    pub error:Option<String>,
    generation:u64,
    due:Option<Instant>,
    running:Option<Running>,
}
impl Live{
    pub fn source(&self)->Option<&str>{self.selection.as_ref().map(|s|s.source.as_str())}
    fn schedule(&mut self,delay:Duration){
        self.generation=self.generation.wrapping_add(1);
        if let Some(r)=&self.running{r.cancel.store(true,Ordering::Relaxed);}
        self.error=None;self.due=Some(Instant::now()+delay);
    }
    pub fn select(&mut self,selection:Selection){self.selection=Some(selection);self.schedule(Duration::ZERO);}
    pub fn observe(&mut self,selection:Selection){
        if self.source()!=Some(selection.source.as_str())||self.selection.as_ref()==Some(&selection){return;}
        self.selection=Some(selection);self.schedule(DEBOUNCE);
    }
    pub fn invalidate(&mut self){if self.selection.is_some(){self.schedule(DEBOUNCE);}}
    pub fn clear(&mut self){
        self.generation=self.generation.wrapping_add(1);self.selection=None;self.due=None;self.error=None;
        if let Some(r)=&self.running{r.cancel.store(true,Ordering::Relaxed);}
    }
    pub fn fail(&mut self,error:String){self.due=None;self.error=Some(error);}
    pub fn status(&self)->Option<&str>{
        if let Some(e)=&self.error{return Some(e);}
        if self.due.is_some()||self.running.is_some(){return Some("미리보기 자동 갱신 중");}
        None
    }
    pub fn is_running(&self)->bool{self.running.is_some()}
    pub fn ready(&self,ctx:&egui::Context)->bool{
        if self.running.is_some(){return false;}
        if let Some(due)=self.due{
            let left=due.saturating_duration_since(Instant::now());
            if left.is_zero(){return true;}
            ctx.request_repaint_after(left);
        }
        false
    }
    pub fn start(&mut self,ctx:&egui::Context,project:Project,selection:Selection,value:Value,inputs:Inputs){
        if self.running.is_some()||self.selection.as_ref()!=Some(&selection)||self.due.is_none(){return;}
        self.due=None;
        let generation=self.generation;let cancel=Arc::new(AtomicBool::new(false));let flag=cancel.clone();
        let (tx,rx)=mpsc::channel();let ctx=ctx.clone();
        std::thread::spawn(move||{
            let result=(||->anyhow::Result<Output>{
                if flag.load(Ordering::Relaxed){anyhow::bail!("Cancelled");}
                let plan=blockstate::resolve_selection(&value,&selection)?;
                state_preview::build(&project,plan,inputs,&flag)
            })().map_err(|e|format!("{e:#}"));
            let _=tx.send(result);ctx.request_repaint();
        });
        self.running=Some(Running{generation,cancel,rx});
    }
    pub fn poll(&mut self)->Option<Result<Output,String>>{
        let r=self.running.as_ref()?;
        let result=match r.rx.try_recv(){Ok(x)=>x,Err(mpsc::TryRecvError::Empty)=>return None,Err(mpsc::TryRecvError::Disconnected)=>Err("State preview worker stopped".into())};
        let generation=r.generation;self.running=None;
        if generation==self.generation&&self.selection.is_some(){Some(result)}else{None}
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn selection(source:&str,seed:u64)->Selection{Selection{source:source.into(),state:Default::default(),seed}}
    fn running(live:&mut Live)->(mpsc::Sender<Result<Output,String>>,Arc<AtomicBool>){
        let (tx,rx)=mpsc::channel();let cancel=Arc::new(AtomicBool::new(false));
        live.running=Some(Running{generation:live.generation,cancel:cancel.clone(),rx});live.due=None;(tx,cancel)
    }
    #[test]fn observing_same_or_other_source_does_not_reschedule(){
        let mut live=Live::default();live.select(selection("a",1));let generation=live.generation;
        live.observe(selection("a",1));live.observe(selection("b",3));assert_eq!(live.generation,generation);
        live.observe(selection("a",2));assert_ne!(live.generation,generation);assert_eq!(live.selection.unwrap().seed,2);
    }
    #[test]fn changing_selection_cancels_and_rejects_old_results(){
        let mut live=Live::default();live.select(selection("a",1));let(tx,cancel)=running(&mut live);
        live.observe(selection("a",2));assert!(cancel.load(Ordering::Relaxed));
        tx.send(Err("old".into())).unwrap();assert!(live.poll().is_none());assert!(live.due.is_some());
    }
    #[test]fn clear_reopen_same_source_rejects_old_project_result(){
        let mut live=Live::default();live.select(selection("a",1));let(tx,cancel)=running(&mut live);
        live.clear();live.select(selection("a",1));assert!(cancel.load(Ordering::Relaxed));
        tx.send(Err("old".into())).unwrap();assert!(live.poll().is_none());
    }
    #[test]fn current_error_does_not_retry_until_invalidated(){
        let mut live=Live::default();live.select(selection("a",1));let(tx,_)=running(&mut live);
        tx.send(Err("invalid".into())).unwrap();assert!(matches!(live.poll(),Some(Err(s)) if s=="invalid"));
        live.fail("invalid".into());assert_eq!(live.status(),Some("invalid"));assert!(live.due.is_none());
        live.invalidate();assert!(live.error.is_none());assert!(live.due.is_some());
    }
    #[test]fn selection_is_replanned_against_latest_json(){
        let s=selection("a",1);
        let old=serde_json::json!({"variants":{"":{"model":"block/a"}}});
        let new=serde_json::json!({"variants":{"":{"model":"block/b","y":90}}});
        assert!(blockstate::resolve_selection(&old,&s).unwrap().parts[0].path.ends_with("/a.json"));
        let plan=blockstate::resolve_selection(&new,&s).unwrap();assert!(plan.parts[0].path.ends_with("/b.json"));assert_eq!(plan.parts[0].y,90);
        assert!(blockstate::resolve_selection(&serde_json::json!({"variants":{"facing=north":{"model":"block/b"}}}),&s).is_err());
    }
}
