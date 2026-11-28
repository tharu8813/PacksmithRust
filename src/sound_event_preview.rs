//! Bounded effective-document event resolver and explicit sound audition.
//! No writes to pack files, no spatial audio or layered-pack simulation.
use anyhow::{bail,Context,Result};
use crate::{core::Project,sound_events::{id_parts,namespace,sound_path},sound_preview::{Lease,decode_for_event}};
use eframe::egui::{self,Ui,Color32};
use rodio::{OutputStream,Sink,buffer::SamplesBuffer};
use serde_json::Value;
use std::{collections::{BTreeMap,BTreeSet},hash::{BuildHasher,RandomState},sync::{Arc,mpsc,atomic::{AtomicBool,Ordering}},time::Duration};
const DOC_LIMIT:u64=4*1024*1024;
const SOUND_LIMIT:u64=32*1024*1024;
const MAX_DOCS:usize=8;
const MAX_DEPTH:usize=16;
const MAX_NODES:usize=4096;
#[derive(Clone,Debug)]
struct Leaf{path:String,weight:u64,volume:f64,pitch:f64}
fn factor(v:&Value,k:&str)->Result<f64>{
    match v.get(k){None=>Ok(1.),Some(x)=>x.as_f64().filter(|x|x.is_finite()&&*x>0.).with_context(||format!("Invalid {k}"))}
}
fn weight(v:&Value)->Result<u64>{
    match v.get("weight"){None=>Ok(1),Some(x)=>x.as_u64().filter(|x|*x>0&&*x<=i32::MAX as u64).context("Invalid sound weight")}
}
fn json_size_ok(v:&Value)->Result<()>{
    struct Count(u64);
    impl std::io::Write for Count{
        fn write(&mut self,b:&[u8])->std::io::Result<usize>{
            self.0=self.0.saturating_add(b.len()as u64);
            if self.0>DOC_LIMIT{Err(std::io::Error::other("sounds.json exceeds 4 MiB"))}else{Ok(b.len())}
        }
        fn flush(&mut self)->std::io::Result<()>{Ok(())}
    }
    serde_json::to_writer(Count(0),v)?;Ok(())
}
struct Resolver<F>{
    docs:BTreeMap<String,Value>,load:F,stack:BTreeSet<String>,nodes:usize,leaves:Vec<Leaf>,
}
impl<F:FnMut(&str)->Result<Value>> Resolver<F>{
    fn visit(&mut self,id:&str,volume:f64,pitch:f64,depth:usize,cancel:&AtomicBool)->Result<()>{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        if depth>=MAX_DEPTH{bail!("Sound event nesting limit exceeded");}
        let (ns,key)=id_parts(id).with_context(||format!("Invalid event ID {id}"))?;
        let canonical=format!("{ns}:{key}");
        if !self.stack.insert(canonical.clone()){bail!("Circular sound event reference: {canonical}");}
        if !self.docs.contains_key(ns){
            if self.docs.len()>=MAX_DOCS{bail!("Too many referenced sound documents");}
            let value=(self.load)(ns)?;json_size_ok(&value)?;self.docs.insert(ns.to_owned(),value);
        }
        // Clone only the immediate bounded list to permit recursion into the cache.
        let list=self.docs.get(ns).and_then(|v|v.get(key)).and_then(|v|v.get("sounds")).and_then(Value::as_array)
            .with_context(||format!("Missing event or sounds array: {canonical}"))?;
        if list.is_empty(){bail!("Empty sound event: {canonical}");}
        if list.len()>MAX_NODES.saturating_sub(self.nodes){bail!("Sound event expansion limit exceeded");}
        let list=list.clone();
        for v in &list{
            if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
            self.nodes+=1;if self.nodes>MAX_NODES{bail!("Sound event expansion limit exceeded");}
            let name=v.as_str().or_else(||v.get("name").and_then(Value::as_str)).context("Invalid sound entry")?;
            let ty=match v.get("type"){None=>"file",Some(t)=>t.as_str().context("Invalid sound type")?};
            let vol=volume*factor(v,"volume")?;let speed=pitch*factor(v,"pitch")?;
            if !vol.is_finite()||!speed.is_finite()||vol<=0.||speed<=0.{bail!("Sound multiplier overflow");}
            match ty{
                "file"=>self.leaves.push(Leaf{path:sound_path(name).context("Invalid sound file ID")?,weight:weight(v)?,volume:vol,pitch:speed}),
                // Referenced event contributes its own leaf weights, rather than
                // choosing a referenced branch with an arbitrary independent weight.
                "event"=>{weight(v)?;self.visit(name,vol,speed,depth+1,cancel)?;},
                _=>bail!("Unsupported sound type: {ty}"),
            }
        }
        self.stack.remove(&canonical);Ok(())
    }
}
fn resolve<F:FnMut(&str)->Result<Value>>(ns:&str,key:&str,current:Value,load:F,cancel:&AtomicBool)->Result<Vec<Leaf>>{
    json_size_ok(&current)?;
    let mut r=Resolver{docs:BTreeMap::from([(ns.to_owned(),current)]),load,stack:BTreeSet::new(),nodes:0,leaves:vec![]};
    r.visit(&format!("{ns}:{key}"),1.,1.,0,cancel)?;
    if r.leaves.is_empty(){bail!("No playable sound entries");}Ok(r.leaves)
}
fn choose(leaves:&[Leaf],random:u64)->Result<&Leaf>{
    let total=leaves.iter().try_fold(0u64,|n,l|n.checked_add(l.weight)).context("Weight overflow")?;
    if total==0{bail!("No positive sound weights");}
    // Multiply-high maps a uniform 64-bit integer to a bounded draw.
    let mut n=((random as u128*total as u128)>>64)as u64;
    for leaf in leaves{if n<leaf.weight{return Ok(leaf);}n-=leaf.weight;}
    bail!("Invalid weighted draw")
}
struct Prepared{leaf:Leaf,count:usize,channels:u16,rate:u32,pcm:Vec<i16>}
fn prepare(project:&Project,ns:&str,key:&str,current:Value,random:u64,cancel:&AtomicBool)->Result<Prepared>{
    let leaves=resolve(ns,key,current,|other|{
        let name=format!("assets/{other}/sounds.json");
        let b=project.read_bounded(&name,DOC_LIMIT,cancel).with_context(||format!("Cannot load {name}"))?;
        Ok(serde_json::from_slice(b.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&b))?)
    },cancel)?;
    // Diagnose missing files for all candidates instead of silently biasing the draw.
    let mut seen=BTreeSet::new();
    for leaf in &leaves{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        if seen.insert(&leaf.path)&&!project.pbr_resource_exists(&leaf.path)?{bail!("Missing sound resource: {}",leaf.path);}
    }
    let leaf=choose(&leaves,random)?.clone();
    let bytes=project.read_bounded(&leaf.path,SOUND_LIMIT,cancel)?;
    let (channels,rate,pcm)=decode_for_event(bytes,cancel)?;
    Ok(Prepared{leaf,count:leaves.len(),channels,rate,pcm})
}
struct Pending{rx:mpsc::Receiver<Result<Prepared>>,cancel:Arc<AtomicBool>}
struct Active{sink:Sink,_stream:OutputStream}
impl Drop for Active{fn drop(&mut self){self.sink.stop();}}
#[derive(Default)]
pub struct Player{
    owner:Option<(String,String)>,pending:Option<Pending>,active:Option<Active>,notice:Option<String>,error:bool,
}
impl Drop for Player{fn drop(&mut self){self.stop();}}
impl Player{
    pub fn owns(&self,file:&str)->bool{self.owner.as_ref().is_some_and(|(f,_)|f==file)}
    pub fn stop(&mut self){
        if let Some(p)=self.pending.take(){p.cancel.store(true,Ordering::Relaxed);}
        self.active=None;self.notice=None;self.owner=None;self.error=false;
    }
    fn start(&mut self,ui:&Ui,project:&Project,file:&str,key:&str,current:&Value)->Result<()>{
        json_size_ok(current)?;
        let ns=namespace(file).context("Invalid sound document")?.to_owned();
        let key=key.to_owned();let current=current.clone();let project=project.clone();
        let lease=Lease::acquire().context("다른 오디오 작업이 진행 중입니다.")?;
        self.active=None;
        let random=RandomState::new().hash_one((&ns,&key));
        let (tx,rx)=mpsc::channel();let flag=Arc::new(AtomicBool::new(false));let cancel=flag.clone();let ctx=ui.ctx().clone();
        std::thread::Builder::new().name("sound-event-preview".into()).spawn(move||{
            let result=prepare(&project,&ns,&key,current,random,&cancel);drop(lease);let _=tx.send(result);ctx.request_repaint();
        })?;
        self.pending=Some(Pending{rx,cancel:flag});self.error=false;self.notice=None;Ok(())
    }
    fn poll(&mut self){
        let Some(p)=&self.pending else{return;};
        let result=match p.rx.try_recv(){Ok(r)=>r,Err(mpsc::TryRecvError::Empty)=>return,Err(mpsc::TryRecvError::Disconnected)=>Err(anyhow::anyhow!("Sound preview worker stopped"))};
        let cancelled=p.cancel.load(Ordering::Relaxed);self.pending=None;
        if cancelled{return;}
        let result=(||->Result<(Active,String)>{
            let p=result?;
            let (stream,handle)=OutputStream::try_default().context("No default audio output device")?;
            let sink=Sink::try_new(&handle)?;
            let speed=p.leaf.pitch.clamp(0.5,2.)as f32;
            // Fixed audition headroom, not the in-game category volume.
            let gain=(p.leaf.volume.clamp(0.,1.)*0.5)as f32;
            sink.pause();sink.set_volume(gain);sink.set_speed(speed);
            sink.append(SamplesBuffer::new(p.channels,p.rate,p.pcm));sink.play();
            let notice=format!("{} · 후보 {}개 · 가중치 {} · 볼륨 {:.3} · 피치 {:.3}",p.leaf.path,p.count,p.leaf.weight,p.leaf.volume,p.leaf.pitch);
            Ok((Active{sink,_stream:stream},notice))
        })();
        match result{Ok((active,notice))=>{self.active=Some(active);self.notice=Some(notice);self.error=false;},Err(e)=>{self.notice=Some(format!("{e:#}"));self.error=true;}}
    }
    pub fn show(&mut self,ui:&mut Ui,project:&Project,file:&str,key:&str,current:&Value){
        if !self.owner.as_ref().is_some_and(|(f,k)|f==file&&k==key){
            self.stop();self.owner=Some((file.to_owned(),key.to_owned()));
        }
        self.poll();
        if self.active.as_ref().is_some_and(|a|a.sink.empty()){self.active=None;}
        ui.separator();ui.strong("이벤트 미리 듣기");
        ui.weak("현재 이벤트 문서 + 디스크에 저장된 참조 문서/OGG 기준 · 실제 게임의 팩 병합/공간 음향은 적용하지 않음");
        ui.horizontal_wrapped(|ui|{
            if ui.add_enabled(self.pending.is_none(),egui::Button::new("가중치 랜덤 재생")).clicked(){
                if let Err(e)=self.start(ui,project,file,key,current){self.notice=Some(format!("{e:#}"));self.error=true;}
            }
            if ui.add_enabled(self.pending.is_some()||self.active.is_some(),egui::Button::new("정지 / 취소")).clicked(){
                self.stop();self.owner=Some((file.to_owned(),key.to_owned()));
            }
            if self.pending.is_some(){ui.spinner();}
            if self.active.is_some(){ui.label("재생 중");}
        });
        if self.pending.is_some()||self.active.is_some(){ui.ctx().request_repaint_after(Duration::from_millis(100));}
        if let Some(n)=&self.notice{if self.error{ui.colored_label(Color32::YELLOW,n);}else{ui.label(n);}}
    }
}
#[cfg(test)]
mod tests{
    use super::*;use serde_json::json;
    #[test]fn nested_weights_and_factors(){
        let current=json!({"root":{"sounds":[{"name":"a","weight":2},{"name":"mod:child","type":"event","volume":0.5,"pitch":1.5}]}});
        let leaves=resolve("minecraft","root",current,|ns|{assert_eq!(ns,"mod");Ok(json!({"child":{"sounds":[{"name":"mod:b","weight":3,"volume":0.8,"pitch":0.5}]}}))},&AtomicBool::new(false)).unwrap();
        assert_eq!(leaves.len(),2);assert_eq!(leaves[1].path,"assets/mod/sounds/b.ogg");assert_eq!(leaves[1].weight,3);
        assert!((leaves[1].volume-0.4).abs()<1e-10);assert_eq!(leaves[1].pitch,0.75);
        assert_eq!(choose(&leaves,0).unwrap().path,leaves[0].path);assert_eq!(choose(&leaves,u64::MAX).unwrap().path,leaves[1].path);
    }
    #[test]fn cycles_and_missing_are_errors(){
        let c=AtomicBool::new(false);
        let cyclic=json!({"a":{"sounds":[{"type":"event","name":"b"}]},"b":{"sounds":[{"type":"event","name":"a"}]}});
        assert!(resolve("minecraft","a",cyclic,|_|bail!("unexpected load"),&c).unwrap_err().to_string().contains("Circular"));
        assert!(resolve("minecraft","a",json!({"a":{"sounds":[{"type":"event","name":"missing"}]}}),|_|bail!("unexpected load"),&c).is_err());
    }
    #[test]fn bounds_and_malformed_entries(){
        let c=AtomicBool::new(false);
        for v in [json!({"name":"a","weight":0}),json!({"name":"a","pitch":0}),json!({"name":"../a"}),json!({"name":"a","type":"unknown"})]{
            assert!(resolve("minecraft","a",json!({"a":{"sounds":[v]}}),|_|bail!("unexpected load"),&c).is_err());
        }
        assert!(resolve("minecraft","a",json!({"a":{"sounds":vec!["a";MAX_NODES+1]}}),|_|bail!("unexpected load"),&c).is_err());
        assert!(resolve("minecraft","a",json!({"a":{"sounds":["a"]}}),|_|bail!("unexpected load"),&AtomicBool::new(true)).is_err());
    }
}
