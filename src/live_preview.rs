//! One cancellable preview worker, debounce, and latest-generation result gating.
use crate::{core::Project,mesh,model_resolver,viewport};
use eframe::egui;
use serde_json::Value;
use std::{collections::BTreeMap,sync::{Arc,atomic::{AtomicBool,Ordering},mpsc},time::{Duration,Instant}};
const DEBOUNCE:Duration=Duration::from_millis(350);
const MAX_MODELS:usize=64;
const MAX_MODEL_BYTES:usize=16*1024*1024;
const MAX_ROOT_BYTES:usize=2*1024*1024;
// Only the visible document may start a new preview. A cancelled worker
// occupies the shared slot until its result is drained; cancellation alone
// does not imply that its allocations have been released.
pub(crate) fn can_start(active:Option<&str>,source:Option<&str>,open:bool,any_running:bool)->bool{
    open&&!any_running&&active.is_some()&&active==source
}
pub(crate) fn root_allowed(value:&Value)->bool{
    serde_json::to_vec(value).is_ok_and(|b|b.len()<=MAX_ROOT_BYTES)
}
const MAX_TEXTURES:usize=64;
const MAX_TEXTURE_BYTES:usize=64*1024*1024;
#[derive(Default)]
pub struct Inputs{
    pub(crate) models:BTreeMap<String,Value>,
    pub(crate) textures:BTreeMap<String,image::RgbaImage>,
    model_bytes:usize,
    texture_bytes:usize,
    pub(crate) omitted:usize,
}
impl Inputs{
    pub fn add_model(&mut self,name:&str,value:&Value){
        let len=serde_json::to_vec(value).map(|b|b.len()).unwrap_or(usize::MAX);
        if self.models.len()>=MAX_MODELS||len>2*1024*1024||len>MAX_MODEL_BYTES.saturating_sub(self.model_bytes){self.omitted+=1;return;}
        self.model_bytes+=len;self.models.insert(name.into(),value.clone());
    }
    pub fn add_texture(&mut self,name:&str,image:&image::RgbaImage){
        let len=image.as_raw().len();
        if self.textures.len()>=MAX_TEXTURES||len>MAX_TEXTURE_BYTES.saturating_sub(self.texture_bytes)||image.width()==0||image.height()==0{self.omitted+=1;return;}
        self.texture_bytes+=len;self.textures.insert(name.into(),image.clone());
    }
}
pub struct Output{
    pub name:String,pub model:model_resolver::Resolved,pub mesh:mesh::Mesh,pub prepared:viewport::Prepared,
}
struct Running{
    generation:u64,cancel:Arc<AtomicBool>,rx:mpsc::Receiver<Result<Output,String>>,
}
#[derive(Default)]
pub struct Live{
    pub root:Option<String>,
    pub error:Option<String>,
    generation:u64,
    due:Option<Instant>,
    running:Option<Running>,
}
impl Live{
    fn schedule(&mut self,delay:Duration){
        self.generation=self.generation.wrapping_add(1);
        if let Some(r)=&self.running{r.cancel.store(true,Ordering::Relaxed);}
        self.error=None;self.due=Some(Instant::now()+delay);
    }
    pub fn select(&mut self,root:String){self.root=Some(root);self.schedule(Duration::ZERO);}
    pub fn invalidate(&mut self){if self.root.is_some(){self.schedule(DEBOUNCE);}}
    pub fn clear(&mut self){
        self.generation=self.generation.wrapping_add(1);self.root=None;self.due=None;self.error=None;
        if let Some(r)=&self.running{r.cancel.store(true,Ordering::Relaxed);}
    }
    pub fn fail(&mut self,error:String){self.due=None;self.error=Some(error);}
    pub fn status(&self)->Option<&str>{
        if let Some(e)=&self.error{return Some(e);}
        if self.due.is_some()||self.running.is_some(){return Some("미리보기 갱신 중 · 이전 화면일 수 있음");}
        None
    }
    pub fn is_running(&self)->bool{self.running.is_some()}
    pub fn ready(&self,ctx:&egui::Context)->bool{
        if self.running.is_some(){return false;}
        if let Some(due)=self.due{
            let remaining=due.saturating_duration_since(Instant::now());
            if remaining.is_zero(){return true;}
            ctx.request_repaint_after(remaining);
        }
        false
    }
    pub fn start(&mut self,ctx:&egui::Context,project:Project,root:String,value:Value,mut inputs:Inputs){
        if self.running.is_some(){return;}
        self.due=None;
        let generation=self.generation;
        let cancel=Arc::new(AtomicBool::new(false));let flag=cancel.clone();
        let (tx,rx)=mpsc::channel();
        let ctx=ctx.clone();
        std::thread::spawn(move||{
            let result=(||->anyhow::Result<Output>{
                if flag.load(Ordering::Relaxed){anyhow::bail!("Cancelled");}
                let model=model_resolver::resolve_with_overlays(&project,&root,&value,&inputs.models,&flag)?;
                let mesh=crate::generated_item::bake_preview(&project,&root,&model,&mut inputs.textures,&flag)?;
                let mut prepared=viewport::prepare_animated(&project,&mesh,&inputs.textures,&inputs.models,&flag)?;
                if inputs.omitted>0{prepared.add_issue(format!("{} open edits exceeded snapshot limits; their saved versions may be shown",inputs.omitted));}
                Ok(Output{name:root,model,mesh,prepared})
            })().map_err(|e|format!("{e:#}"));
            let _=tx.send(result);ctx.request_repaint();
        });
        self.running=Some(Running{generation,cancel,rx});
    }
    pub fn poll(&mut self)->Option<Result<Output,String>>{
        let r=self.running.as_ref()?;
        let result=match r.rx.try_recv(){
            Ok(x)=>x,Err(mpsc::TryRecvError::Empty)=>return None,
            Err(mpsc::TryRecvError::Disconnected)=>Err("Preview worker stopped".into()),
        };
        let generation=r.generation;self.running=None;
        if generation==self.generation&&self.root.is_some(){Some(result)}else{None}
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn invalidate_cancels_and_rejects_old_worker(){
        let mut live=Live::default();live.select("a".into());
        let (tx,rx)=mpsc::channel();let cancel=Arc::new(AtomicBool::new(false));
        live.running=Some(Running{generation:live.generation,cancel:cancel.clone(),rx});
        live.invalidate();assert!(cancel.load(Ordering::Relaxed));
        tx.send(Err("old".into())).unwrap();assert!(live.poll().is_none());assert!(live.due.is_some());
    }
    #[test]fn clear_does_not_accept_previous_project(){
        let mut live=Live::default();live.select("a".into());
        let (tx,rx)=mpsc::channel();live.running=Some(Running{generation:live.generation,cancel:Arc::new(AtomicBool::new(false)),rx});
        live.clear();live.select("a".into());tx.send(Err("old".into())).unwrap();assert!(live.poll().is_none());
    }
    #[test]fn current_worker_error_is_delivered(){
        let mut live=Live::default();live.select("a".into());
        let (tx,rx)=mpsc::channel();live.running=Some(Running{generation:live.generation,cancel:Arc::new(AtomicBool::new(false)),rx});
        tx.send(Err("current".into())).unwrap();assert!(matches!(live.poll(),Some(Err(s)) if s=="current"));
    }
    #[test]fn only_visible_preview_can_acquire_shared_slot(){
        for source in ["model","blockstate","item"]{
            assert!(can_start(Some(source),Some(source),true,false));
            assert!(!can_start(Some(source),Some(source),true,true));
            assert!(!can_start(Some(source),Some(source),false,false));
            assert!(!can_start(Some("other"),Some(source),true,false));
            assert!(!can_start(None,Some(source),true,false));
        }
        assert!(!can_start(None,None,true,false));
    }
    #[test]fn cancelled_worker_keeps_slot_until_drained(){
        let mut live=Live::default();live.select("model".into());
        let(tx,rx)=mpsc::channel();let cancel=Arc::new(AtomicBool::new(false));
        live.running=Some(Running{generation:live.generation,cancel:cancel.clone(),rx});
        live.clear();assert!(cancel.load(Ordering::Relaxed));assert!(live.is_running());
        assert!(!can_start(Some("item"),Some("item"),true,live.is_running()));
        tx.send(Err("cancelled".into())).unwrap();
        assert!(live.poll().is_none());assert!(!live.is_running());
        assert!(can_start(Some("item"),Some("item"),true,live.is_running()));
    }
    #[test]fn root_size_limit_counts_serialized_bytes(){
        assert!(root_allowed(&serde_json::json!({"parent":"block/cube"})));
        assert!(root_allowed(&Value::String("x".repeat(MAX_ROOT_BYTES-2))));
        assert!(!root_allowed(&Value::String("x".repeat(MAX_ROOT_BYTES-1))));
        assert!(root_allowed(&Value::String("돌".repeat(MAX_ROOT_BYTES/3))));
        assert!(!root_allowed(&Value::String("돌".repeat(MAX_ROOT_BYTES/3+1))));
    }
    #[test]fn snapshot_budgets_are_enforced(){
        let mut inputs=Inputs::default();
        for i in 0..MAX_MODELS+1{inputs.add_model(&format!("m{i}"),&serde_json::json!({}));}
        assert_eq!(inputs.models.len(),MAX_MODELS);assert_eq!(inputs.omitted,1);
        inputs.texture_bytes=MAX_TEXTURE_BYTES;
        inputs.add_texture("a",&image::RgbaImage::new(1,1));assert_eq!(inputs.omitted,2);
    }
}
