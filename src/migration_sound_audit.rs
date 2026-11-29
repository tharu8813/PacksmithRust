//! Bounded review of sound-event dependencies in the final pack plus target vanilla.
use anyhow::{bail,Result};
use serde_json::Value;
use std::{collections::{BTreeMap,BTreeSet},sync::atomic::{AtomicBool,Ordering}};
use crate::sound_events::{id_parts,namespace,sound_path};

const MAX_DOCS:usize=128;
const MAX_FILE:usize=4*1024*1024;
const MAX_BYTES:usize=32*1024*1024;
const MAX_EVENTS:usize=40_000;
const MAX_ENTRIES:usize=100_000;
const MAX_ISSUES:usize=256;
#[derive(Clone)]
enum Link{File(String),Event(String)}
#[derive(Default)]
struct Event{replace:bool,links:Vec<Link>,invalid:usize}
type Document=BTreeMap<String,Event>;
#[derive(Default)]
pub(crate) struct Audit{
    pub documents:usize,pub events:usize,pub files:usize,pub event_links:usize,
    pub missing:usize,pub invalid:usize,pub cycles:usize,pub incomplete:usize,
    pub issues:Vec<String>,pub omitted:usize,
    pack:BTreeMap<String,Option<Document>>,base:BTreeMap<String,Option<Document>>,
    bytes:usize,parsed_events:usize,parsed_entries:usize,attempted:usize,
}
impl Audit{
    fn note(&mut self,s:String){
        if self.issues.len()<MAX_ISSUES{self.issues.push(s.chars().take(2048).collect());}else{self.omitted+=1;}
    }
    fn parse(&mut self,ns:&str,bytes:&[u8],cancel:&AtomicBool)->Result<Document>{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        if self.attempted>=MAX_DOCS||bytes.len()>MAX_FILE||bytes.len()>MAX_BYTES.saturating_sub(self.bytes){bail!("Sound audit document/byte limit");}
        self.attempted+=1;self.bytes+=bytes.len();
        let value:Value=serde_json::from_slice(bytes.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(bytes))?;
        let Some(root)=value.as_object()else{bail!("Expected sounds.json object");};
        let mut out=Document::new();
        for(key,v)in root{
            if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
            if self.parsed_events>=MAX_EVENTS{bail!("Sound event limit");}
            self.parsed_events+=1;
            let id=format!("{ns}:{key}");
            if id.len()>1024||id_parts(&id).is_none(){self.invalid+=1;self.note(format!("{ns}: 잘못된 이벤트 키"));continue;}
            let mut event=Event::default();
            if let Some(obj)=v.as_object(){
                if let Some(replace)=obj.get("replace"){
                    if let Some(b)=replace.as_bool(){event.replace=b;}else{event.invalid+=1;}
                }
                if let Some(list)=obj.get("sounds").and_then(Value::as_array){
                    for entry in list{
                        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
                        if self.parsed_entries>=MAX_ENTRIES{bail!("Sound entry limit");}
                        self.parsed_entries+=1;
                        let name=entry.as_str().or_else(||entry.get("name").and_then(Value::as_str));
                        let ty=match entry.get("type"){None=>Some("file"),Some(t)=>t.as_str()};
                        let link=name.filter(|s|s.len()<=1024).and_then(|s|match ty{
                            Some("file")=>sound_path(s).filter(|p|crate::core::safe_path(p).is_ok()).map(Link::File),
                            Some("event")=>id_parts(s).map(|(n,k)|Link::Event(format!("{n}:{k}"))),
                            _=>None,
                        });
                        match link{Some(l)=>event.links.push(l),None=>event.invalid+=1}
                    }
                }else if obj.contains_key("sounds"){event.invalid+=1;}
            }else{event.invalid+=1;}
            out.insert(id,event);
        }
        self.documents+=1;Ok(out)
    }
    pub(crate) fn observe(&mut self,path:&str,bytes:&[u8],cancel:&AtomicBool)->Result<()>{
        let Some(ns)=namespace(path)else{return Ok(());};
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        if self.pack.len()>=MAX_DOCS&&!self.pack.contains_key(ns){
            self.incomplete+=1;self.note("팩 사운드 문서 수 한도 초과".into());return Ok(());
        }
        let doc=match self.parse(ns,bytes,cancel){
            Ok(d)=>Some(d),Err(e)=>{
                if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
                self.incomplete+=1;self.note(format!("{path}: 팩 사운드 검사 불완전 · {e:#}"));None
            }
        };
        self.pack.insert(ns.into(),doc);Ok(())
    }
    fn ensure_base(&mut self,ns:&str,vanilla:&BTreeSet<String>,cancel:&AtomicBool,load:&mut impl FnMut(&str,usize)->Result<Vec<u8>>)->Result<()>{
        if self.base.contains_key(ns){return Ok(());}
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        let path=format!("assets/{ns}/sounds.json");
        if self.base.len()>=MAX_DOCS{self.incomplete+=1;return Ok(());}
        let doc=if !vanilla.contains(&path){Some(Document::new())}
        else if self.attempted>=MAX_DOCS||self.bytes>=MAX_BYTES{
            self.incomplete+=1;self.note(format!("{path}: 대상 사운드 검사 한도 초과"));None
        }else{
            let limit=MAX_FILE.min(MAX_BYTES-self.bytes);
            match load(&path,limit).and_then(|b|self.parse(ns,&b,cancel)){
                Ok(d)=>Some(d),Err(e)=>{
                    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
                    self.incomplete+=1;self.note(format!("{path}: 대상 바닐라 사운드 읽기 불완전 · {e:#}"));None
                }
            }
        };
        self.base.insert(ns.into(),doc);Ok(())
    }
    // Only a valid explicit replace discards lower-layer links. A missing/invalid
    // lower document makes non-replacing events incomplete, not definitively missing.
    fn effective(&self,id:&str,pack_paths:&BTreeSet<String>)->(Vec<Link>,usize,bool,bool){
        let Some((ns,_))=id_parts(id)else{return(vec![],1,false,false);};
        let upper=self.pack.get(ns);
        let u=upper.and_then(Option::as_ref).and_then(|d|d.get(id));
        let bdoc=self.base.get(ns).and_then(Option::as_ref);
        let b=bdoc.and_then(|d|d.get(id));
        let upper_unknown=pack_paths.contains(&format!("assets/{ns}/sounds.json"))&&upper.and_then(Option::as_ref).is_none();
        if upper_unknown{return(vec![],0,false,true);}
        let replace=u.is_some_and(|e|e.replace);
        let incomplete=!replace&&bdoc.is_none();
        let mut links=Vec::new();let mut invalid=0;
        if !replace{if let Some(e)=b{links.extend(e.links.iter().cloned());invalid+=e.invalid;}}
        if let Some(e)=u{links.extend(e.links.iter().cloned());invalid+=e.invalid;}
        (links,invalid,u.is_some()||b.is_some(),incomplete)
    }
    pub(crate) fn finish(&mut self,pack_paths:&BTreeSet<String>,known:&BTreeSet<String>,vanilla:&BTreeSet<String>,cancel:&AtomicBool,load:impl FnMut(&str,usize)->Result<Vec<u8>>)->Result<()>{
        let result=self.traverse(pack_paths,known,vanilla,cancel,load);
        self.pack.clear();self.base.clear();result
    }
    fn traverse(&mut self,pack_paths:&BTreeSet<String>,known:&BTreeSet<String>,vanilla:&BTreeSet<String>,cancel:&AtomicBool,mut load:impl FnMut(&str,usize)->Result<Vec<u8>>)->Result<()>{
        // Root only events defined by the final pack. Follow reachable vanilla
        // events, rather than reporting unrelated vanilla defects.
        let roots:Vec<String>=self.pack.values().filter_map(Option::as_ref).flat_map(|d|d.keys().cloned()).collect();
        let mut state=BTreeMap::<String,u8>::new();
        let mut work=0usize;
        for root in roots{
            let mut stack=vec![(root,false)];
            while let Some((id,exit))=stack.pop(){
                if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
                if exit{state.insert(id,2);continue;}
                match state.get(&id){
                    Some(1)=>{self.cycles+=1;self.note(format!("{id}: 사운드 이벤트 순환 참조"));continue;}
                    Some(2)=>continue,_=>{}
                }
                if state.len()>=MAX_EVENTS||work>=MAX_ENTRIES{
                    self.incomplete+=1;self.note("사운드 이벤트 탐색 한도 초과".into());return Ok(());
                }
                let Some((ns,_))=id_parts(&id)else{continue;};
                let ns=ns.to_owned();
                self.ensure_base(&ns,vanilla,cancel,&mut load)?;
                // An omitted/invalid upper document must never expose guessed lower links.
                let (links,invalid,found,incomplete)=self.effective(&id,pack_paths);
                if incomplete{
                    self.incomplete+=1;self.note(format!("{id}: 이벤트 병합/참조 확인 불완전"));
                }
                if !found{
                    if !incomplete{self.missing+=1;self.note(format!("{id}: 대상 사운드 이벤트 없음"));}
                    state.insert(id,2);continue;
                }
                self.events+=1;self.invalid+=invalid;
                if invalid>0{self.note(format!("{id}: 잘못된 이벤트 속성/참조 {invalid}개"));}
                if links.len()>MAX_ENTRIES.saturating_sub(work){self.incomplete+=1;self.note("사운드 참조 탐색 한도 초과".into());return Ok(());}
                work+=links.len();
                state.insert(id.clone(),1);stack.push((id.clone(),true));
                for link in links.into_iter().rev(){
                    match link{
                        Link::File(path)=>{
                            self.files+=1;
                            if !known.contains(&path){self.missing+=1;self.note(format!("{id}: OGG 경로 없음 · {path}"));}
                        }
                        Link::Event(next)=>{self.event_links+=1;stack.push((next,false));}
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn set(paths:&[&str])->BTreeSet<String>{paths.iter().map(|s|s.to_string()).collect()}
    #[test]fn vanilla_merge_and_replace(){
        let doc="assets/minecraft/sounds.json";let pack=set(&[doc]);let vanilla=set(&[doc,"assets/minecraft/sounds/ok.ogg"]);
        let mut known=vanilla.clone();known.extend(pack.iter().cloned());
        let flag=AtomicBool::new(false);let mut a=Audit::default();
        a.observe(doc,br#"{"a":{"sounds":["ok"]},"b":{"replace":true,"sounds":["ok"]}}"#,&flag).unwrap();
        a.finish(&pack,&known,&vanilla,&flag,|_,_|Ok(br#"{"a":{"sounds":["missing"]},"b":{"sounds":["ignored"]}}"#.to_vec())).unwrap();
        assert_eq!(a.events,2);assert_eq!(a.files,3);assert_eq!(a.missing,1);
    }
    #[test]fn cross_namespace_cycle_and_missing(){
        let a_doc="assets/custom/sounds.json";let b_doc="assets/minecraft/sounds.json";
        let pack=set(&[a_doc]);let vanilla=set(&[b_doc]);let mut known=vanilla.clone();known.extend(pack.iter().cloned());
        let flag=AtomicBool::new(false);let mut a=Audit::default();
        a.observe(a_doc,br#"{"a":{"sounds":[{"type":"event","name":"b"},{"type":"event","name":"missing"}]}}"#,&flag).unwrap();
        a.finish(&pack,&known,&vanilla,&flag,|_,_|Ok(br#"{"b":{"sounds":[{"type":"event","name":"custom:a"}]}}"#.to_vec())).unwrap();
        assert_eq!(a.events,2);assert_eq!(a.cycles,1);assert_eq!(a.missing,1);
    }
    #[test]fn unavailable_lower_document_is_not_missing(){
        let doc="assets/minecraft/sounds.json";let pack=set(&[doc]);let vanilla=pack.clone();
        let flag=AtomicBool::new(false);let mut a=Audit::default();
        a.observe(doc,br#"{"a":{"sounds":[{"type":"event","name":"unknown"}]}}"#,&flag).unwrap();
        a.finish(&pack,&pack,&vanilla,&flag,|_,_|bail!("uncached")).unwrap();
        assert_eq!(a.missing,0);assert!(a.incomplete>0);
    }
    #[test]fn unknown_upper_layer_does_not_expose_lower_links(){
        let doc="assets/custom/sounds.json";let upper="assets/minecraft/sounds.json";
        let pack=set(&[doc,upper]);let vanilla=set(&[upper]);let known=pack.clone();
        let flag=AtomicBool::new(false);let mut a=Audit::default();
        a.observe(doc,br#"{"a":{"sounds":[{"name":"b","type":"event"}]}}"#,&flag).unwrap();
        a.observe(upper,b"invalid",&flag).unwrap();
        a.finish(&pack,&known,&vanilla,&flag,|_,_|Ok(br#"{"b":{"sounds":["absent"]}}"#.to_vec())).unwrap();
        assert_eq!(a.missing,0);assert_eq!(a.events,1);assert!(a.incomplete>0);
        assert!(a.pack.is_empty()&&a.base.is_empty());
    }
    #[test]fn malformed_entry_and_cancel(){
        let doc="assets/minecraft/sounds.json";let pack=set(&[doc]);let flag=AtomicBool::new(false);let mut a=Audit::default();
        a.observe(doc,br#"{"a":{"sounds":[{"name":"../bad"},{"name":"x","type":"weird"}]}}"#,&flag).unwrap();
        a.finish(&pack,&pack,&BTreeSet::new(),&flag,|_,_|unreachable!()).unwrap();assert_eq!(a.invalid,2);
        flag.store(true,Ordering::Relaxed);assert!(a.observe(doc,b"{}",&flag).is_err());
    }
}
