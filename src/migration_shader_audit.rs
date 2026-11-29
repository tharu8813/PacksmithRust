//! Bounded, offline shader dependency review of the exact final ZIP bytes.
use anyhow::{bail,Result};
use std::{collections::{BTreeMap,BTreeSet},sync::atomic::{AtomicBool,Ordering}};
const MAX_DOCS:usize=8192;
const MAX_FILE:usize=2*1024*1024;
const MAX_BYTES:usize=32*1024*1024;
const MAX_EDGES:usize=65_536;
const MAX_ISSUES:usize=256;
#[derive(Clone)]
struct Link{line:usize,target:String,import:bool}
#[derive(Default)]
struct Doc{links:Vec<Link>}
#[derive(Default)]
pub(crate) struct Audit{
    pub documents:usize,pub vanilla:usize,pub imports:usize,pub stages:usize,
    pub missing:usize,pub invalid:usize,pub cycles:usize,pub incomplete:usize,
    pub issues:Vec<String>,pub omitted:usize,
    docs:BTreeMap<String,Doc>,attempted:usize,bytes:usize,edges:usize,
}
fn section(path:&str)->Option<(&str,&str)>{
    let (ns,tail)=path.strip_prefix("assets/")?.split_once('/')?;
    Some((ns,tail.strip_prefix("shaders/")?))
}
fn source(path:&str)->bool{
    section(path).is_some()&&[".vsh",".fsh",".glsl",".vert",".frag"].iter().any(|x|path.ends_with(x))
}
fn descriptor(path:&str)->bool{
    section(path).is_some_and(|(_,tail)|tail.ends_with(".json")&&(tail.starts_with("core/")||tail.starts_with("program/")))
}
fn supported(path:&str)->bool{source(path)||descriptor(path)}
// Keep quotes and line positions, remove comments even across line boundaries.
// No macro expansion or conditional preprocessing.
fn clean_line(line:&str,block:&mut bool)->String{
    let mut out=String::new();let mut chars=line.chars().peekable();let mut quoted=false;let mut angle=false;
    while let Some(c)=chars.next(){
        if *block{if c=='*'&&chars.peek()==Some(&'/'){chars.next();*block=false;out.push(' ');}continue;}
        if !quoted&&!angle&&c=='/'{
            match chars.peek(){
                Some('/')=>break,
                Some('*')=>{chars.next();*block=true;out.push(' ');continue;}
                _=>{}
            }
        }
        if c=='"'&&!angle{quoted=!quoted;}
        if !quoted&&c=='<'&&out.trim_start().starts_with('#'){angle=true;}
        if c=='>'&&angle{angle=false;}
        out.push(c);
    }
    out
}
fn stage_path(current:&str,id:&str,extension:&str)->Option<String>{
    let (_,tail)=section(current)?;
    let folder=tail.split('/').next()?;
    let (ns,key)=crate::sound_events::id_parts(id)?;
    let key=if key.starts_with("core/")||key.starts_with("program/"){key.to_owned()}else{format!("{folder}/{key}")};
    let path=format!("assets/{ns}/shaders/{key}.{extension}");
    crate::core::safe_path(&path).ok()?;Some(path)
}
impl Audit{
    fn note(&mut self,s:String){
        if self.issues.len()<MAX_ISSUES{self.issues.push(s.chars().take(2048).collect());}else{self.omitted+=1;}
    }
    fn add(&mut self,doc:&mut Doc,link:Link)->bool{
        if self.edges>=MAX_EDGES{self.incomplete+=1;return false;}
        self.edges+=1;doc.links.push(link);true
    }
    fn parse(&mut self,path:&str,bytes:&[u8],cancel:&AtomicBool)->Result<Doc>{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        if self.attempted>=MAX_DOCS||bytes.len()>MAX_FILE||bytes.len()>MAX_BYTES.saturating_sub(self.bytes){bail!("Shader audit document/byte limit");}
        self.attempted+=1;self.bytes+=bytes.len();
        let src=std::str::from_utf8(bytes.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(bytes))?;
        let mut doc=Doc::default();
        if source(path){
            let mut block=false;
            for(i,line)in src.lines().enumerate(){
                if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
                let line=clean_line(line,&mut block);
                let Some(rest)=line.trim_start().strip_prefix('#')else{continue;};
                let rest=rest.trim_start();
                let split=rest.find(|c:char|!c.is_ascii_alphanumeric()&&c!='_').unwrap_or(rest.len());
                if !matches!(&rest[..split],"moj_import"|"include"){continue;}
                match crate::shader::audit_import(&line,path){
                    Ok(Some(target)) if source(&target)=>{
                        if !self.add(&mut doc,Link{line:i+1,target,import:true}){self.note(format!("{path}: import 검사 한도 초과"));break;}
                    }
                    Ok(Some(target))=>{self.incomplete+=1;self.note(format!("{path}:{} · 지원하지 않는 import 확장자 {target}",i+1));}
                    _=>{self.invalid+=1;self.note(format!("{path}:{} · 잘못된 import 지시문/경로",i+1));}
                }
            }
            if block{self.invalid+=1;self.note(format!("{path}: 닫히지 않은 블록 주석"));}
        }else{
            let v:serde_json::Value=serde_json::from_str(src)?;
            let Some(obj)=v.as_object()else{bail!("Expected shader descriptor object");};
            // Only explicitly declared legacy vertex/fragment strings. Modern
            // post-effect/pipeline schemas and uniforms are not inferred.
            for(field,ext)in [("vertex","vsh"),("fragment","fsh")]{
                if let Some(value)=obj.get(field){
                    match value.as_str().and_then(|id|stage_path(path,id,ext)){
                        Some(target)=>{if !self.add(&mut doc,Link{line:0,target,import:false}){self.note(format!("{path}: 셰이더 단계 검사 한도 초과"));break;}}
                        None=>{self.invalid+=1;self.note(format!("{path}: 잘못된 {field} 단계 ID"));}
                    }
                }
            }
            if !obj.contains_key("vertex")&&!obj.contains_key("fragment"){self.incomplete+=1;self.note(format!("{path}: 지원하지 않는 셰이더 정의 형식"));}
        }
        self.documents+=1;Ok(doc)
    }
    pub(crate) fn observe(&mut self,path:&str,bytes:&[u8],cancel:&AtomicBool)->Result<()>{
        if !supported(path){
            if section(path).is_some()&&path.ends_with(".json"){self.incomplete+=1;self.note(format!("{path}: 셰이더 JSON 형식 수동 검토"));}
            return Ok(());
        }
        match self.parse(path,bytes,cancel){
            Ok(doc)=>{self.docs.insert(path.into(),doc);}
            Err(e)=>{
                if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
                self.incomplete+=1;self.note(format!("{path}: 셰이더 문서 검사 불완전 · {e:#}"));
            }
        }
        Ok(())
    }
    pub(crate) fn finish(&mut self,pack:&BTreeSet<String>,known:&BTreeSet<String>,cancel:&AtomicBool,mut load:impl FnMut(&str,usize)->Result<Vec<u8>>)->Result<()>{
        let result=self.walk(pack,known,cancel,&mut load);
        self.docs.clear();result
    }
    fn walk(&mut self,pack:&BTreeSet<String>,known:&BTreeSet<String>,cancel:&AtomicBool,load:&mut impl FnMut(&str,usize)->Result<Vec<u8>>)->Result<()>{
        let roots:Vec<_>=self.docs.keys().cloned().collect();
        let mut visited=BTreeSet::new();
        let mut queue:BTreeSet<_>=roots.into_iter().collect();
        let mut imports=BTreeMap::<String,Vec<String>>::new();
        while let Some(path)=queue.pop_first(){
            if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
            if !visited.insert(path.clone()){continue;}
            if visited.len()>MAX_DOCS{self.incomplete+=1;self.note("셰이더 의존성 탐색 한도 초과".into());break;}
            if !self.docs.contains_key(&path){
                if pack.contains(&path){
                    self.incomplete+=1;self.note(format!("{path}: 최종 팩 파일 검사 불완전"));continue;
                }
                if self.attempted>=MAX_DOCS||self.bytes>=MAX_BYTES{
                    self.incomplete+=1;self.note(format!("{path}: 대상 셰이더 검사 한도 초과"));continue;
                }
                let limit=MAX_FILE.min(MAX_BYTES-self.bytes);
                match load(&path,limit).and_then(|b|self.parse(&path,&b,cancel)){
                    Ok(doc)=>{self.vanilla+=1;self.docs.insert(path.clone(),doc);}
                    Err(e)=>{
                        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
                        self.incomplete+=1;self.note(format!("{path}: 대상 로컬 셰이더 읽기 불완전 · {e:#}"));continue;
                    }
                }
            }
            let links=self.docs.get(&path).map(|d|d.links.clone()).unwrap_or_default();
            for link in links{
                if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
                if link.import{self.imports+=1;}else{self.stages+=1;}
                if !known.contains(&link.target){
                    self.missing+=1;self.note(format!("{path}:{} · 셰이더 참조 경로 없음 · {}",link.line,link.target));continue;
                }
                if link.import{imports.entry(path.clone()).or_default().push(link.target.clone());}
                if !visited.contains(&link.target){queue.insert(link.target);}
            }
        }
        // Only import edges can recursively include code. Stage edges are not
        // inheritance. Count DFS back edges, not unique strongly connected sets.
        let mut state=BTreeMap::<String,u8>::new();
        for root in imports.keys(){
            let mut stack=vec![(root.as_str(),false)];
            while let Some((path,exit))=stack.pop(){
                if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
                if exit{state.insert(path.into(),2);continue;}
                match state.get(path){
                    Some(1)=>{self.cycles+=1;self.note(format!("{path}: 셰이더 import 순환 연결"));continue;}
                    Some(2)=>continue,_=>{}
                }
                state.insert(path.into(),1);stack.push((path,true));
                if let Some(next)=imports.get(path){for n in next.iter().rev(){stack.push((n.as_str(),false));}}
            }
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn set(paths:&[&str])->BTreeSet<String>{paths.iter().map(|s|s.to_string()).collect()}
    #[test]fn comments_and_missing_imports(){
        let root="assets/minecraft/shaders/core/a.fsh";let flag=AtomicBool::new(false);let pack=set(&[root]);let mut a=Audit::default();
        a.observe(root,b"// #moj_import <ignored.glsl>\n/*\n#moj_import <ignored2.glsl>\n*/ #moj_import <missing.glsl> // comment\n#moj_import <../bad.glsl>\n",&flag).unwrap();
        a.finish(&pack,&pack,&flag,|_,_|unreachable!()).unwrap();
        assert_eq!(a.imports,1);assert_eq!(a.missing,1);assert_eq!(a.invalid,1);
    }
    #[test]fn target_import_cycle_and_override_precedence(){
        let root="assets/minecraft/shaders/core/a.fsh";let target="assets/minecraft/shaders/include/b.glsl";
        let flag=AtomicBool::new(false);let pack=set(&[root]);let known=set(&[root,target]);let mut a=Audit::default();
        a.observe(root,b"#moj_import <b.glsl>",&flag).unwrap();
        a.finish(&pack,&known,&flag,|name,_|{assert_eq!(name,target);Ok(b"#moj_import <b.glsl>".to_vec())}).unwrap();
        assert_eq!(a.vanilla,1);assert_eq!(a.cycles,1);assert_eq!(a.missing,0);
        assert!(a.docs.is_empty());
    }
    #[test]fn stage_descriptor_follows_vanilla_sources(){
        let root="assets/minecraft/shaders/core/a.json";let v="assets/minecraft/shaders/core/v.vsh";
        let flag=AtomicBool::new(false);let pack=set(&[root]);let known=set(&[root,v]);let mut a=Audit::default();
        a.observe(root,br#"{"vertex":"minecraft:core/v","fragment":"f"}"#,&flag).unwrap();
        a.finish(&pack,&known,&flag,|name,_|{assert_eq!(name,v);Ok(b"void main(){}".to_vec())}).unwrap();
        assert_eq!(a.stages,2);assert_eq!(a.vanilla,1);assert_eq!(a.missing,1);
    }
    #[test]fn unreadable_pack_override_never_falls_back(){
        let root="assets/minecraft/shaders/core/a.fsh";let target="assets/minecraft/shaders/include/b.glsl";
        let flag=AtomicBool::new(false);let pack=set(&[root,target]);let mut a=Audit::default();
        a.observe(root,b"#include <b.glsl>",&flag).unwrap();a.observe(target,b"\xff",&flag).unwrap();
        a.finish(&pack,&pack,&flag,|_,_|unreachable!()).unwrap();assert!(a.incomplete>0);assert_eq!(a.missing,0);
        flag.store(true,Ordering::Relaxed);assert!(a.observe(root,b"",&flag).is_err());
    }
}
