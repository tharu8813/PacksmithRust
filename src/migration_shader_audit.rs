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
#[derive(Clone,Debug,PartialEq,Eq)]
struct Version{number:u32,profile:Option<String>}
#[derive(Default)]
struct Doc{links:Vec<Link>,version:Option<Version>}
#[derive(Default)]
pub(crate) struct Audit{
    pub documents:usize,pub vanilla:usize,pub imports:usize,pub stages:usize,
    pub missing:usize,pub invalid:usize,pub cycles:usize,pub incomplete:usize,pub version_review:usize,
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
fn version_directive(line:&str)->Option<&str>{
    let rest=line.trim_start().strip_prefix('#')?.trim_start();
    let split=rest.find(|c:char|!c.is_ascii_alphanumeric()&&c!='_').unwrap_or(rest.len());
    (&rest[..split]=="version").then_some(rest[split..].trim())
}
fn declared_version(src:&str,cancel:&AtomicBool)->Result<Option<Version>>{
    let mut block=false;let mut version=None;
    for (i,line) in src.lines().enumerate(){
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        let line=clean_line(line,&mut block);
        let Some(rest)=version_directive(&line)else{continue;};
        if version.is_some(){bail!("Line {}: multiple #version declarations",i+1);}
        let mut fields=rest.split_whitespace();
        let number=fields.next().filter(|s|!s.is_empty()&&s.bytes().all(|b|b.is_ascii_digit()))
            .and_then(|s|s.parse::<u32>().ok()).filter(|&n|n>0);
        let profile=fields.next();
        if number.is_none()||profile.is_some_and(|p|!matches!(p,"core"|"compatibility"|"es"))||fields.next().is_some(){
            bail!("Line {}: malformed #version declaration",i+1);
        }
        version=Some(Version{number:number.unwrap(),profile:profile.map(str::to_owned)});
    }
    Ok(version)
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
            match declared_version(src,cancel){
                Ok(version)=>doc.version=version,
                Err(e)=>{
                    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
                    self.invalid+=1;self.note(format!("{path}: GLSL 버전 선언 검토 · {e:#}"));
                }
            }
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
            match (obj.contains_key("vertex"),obj.contains_key("fragment")){
                (false,false)=>{self.incomplete+=1;self.note(format!("{path}: 지원하지 않는 셰이더 정의 형식"));}
                (true,false)|(false,true)=>{self.invalid+=1;self.note(format!("{path}: vertex/fragment 단계 선언 중 하나 누락"));}
                _=>{}
            }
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
    pub(crate) fn finish(&mut self,pack:&BTreeSet<String>,known:&BTreeSet<String>,target:&BTreeSet<String>,cancel:&AtomicBool,mut load:impl FnMut(&str,usize)->Result<Vec<u8>>)->Result<()>{
        let result=self.walk(pack,known,cancel,&mut load).and_then(|_|self.compare_versions(pack,target,cancel,&mut load));
        self.docs.clear();result
    }
    // Compare only final pack stage files with explicit versions and an exact
    // target vanilla counterpart. A declaration difference is advisory, not
    // a compiler result. Share the existing document/byte budget.
    fn compare_versions(&mut self,pack:&BTreeSet<String>,target:&BTreeSet<String>,cancel:&AtomicBool,load:&mut impl FnMut(&str,usize)->Result<Vec<u8>>)->Result<()>{
        let candidates:Vec<_>=self.docs.iter().filter_map(|(path,doc)|{
            (pack.contains(path)&&target.contains(path)&&[".vsh",".fsh",".vert",".frag"].iter().any(|ext|path.ends_with(ext)))
                .then(||doc.version.clone().map(|version|(path.clone(),version))).flatten()
        }).collect();
        for (path,version) in candidates{
            if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
            if self.attempted>=MAX_DOCS||self.bytes>=MAX_BYTES{
                self.incomplete+=1;self.note("대상 GLSL 버전 비교 한도 초과 · 나머지 미검사".into());break;
            }
            let limit=MAX_FILE.min(MAX_BYTES-self.bytes);
            self.attempted+=1;
            let result=(||->Result<Option<Version>>{
                let bytes=load(&path,limit)?;
                if bytes.len()>limit{bail!("Target shader byte limit");}
                self.bytes+=bytes.len();
                let src=std::str::from_utf8(bytes.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&bytes))?;
                declared_version(src,cancel)
            })();
            match result{
                Ok(Some(base)) if base!=version=>{
                    self.version_review+=1;
                    self.note(format!("{path}: GLSL 선언 차이 · 팩 {} {} / 대상 {} {} · 컴파일 수동 검토",version.number,version.profile.as_deref().unwrap_or(""),base.number,base.profile.as_deref().unwrap_or("")));
                }
                Ok(Some(_))=>{}
                Ok(None)=>{self.incomplete+=1;self.note(format!("{path}: 대상 GLSL 버전 선언 없음 · 비교 불가"));}
                Err(e)=>{
                    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
                    self.incomplete+=1;self.note(format!("{path}: 대상 GLSL 버전 비교 불완전 · {e:#}"));
                }
            }
        }
        Ok(())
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
        a.finish(&pack,&pack,&BTreeSet::new(),&flag,|_,_|unreachable!()).unwrap();
        assert_eq!(a.imports,1);assert_eq!(a.missing,1);assert_eq!(a.invalid,1);
    }
    #[test]fn target_import_cycle_and_override_precedence(){
        let root="assets/minecraft/shaders/core/a.fsh";let target="assets/minecraft/shaders/include/b.glsl";
        let flag=AtomicBool::new(false);let pack=set(&[root]);let known=set(&[root,target]);let mut a=Audit::default();
        a.observe(root,b"#moj_import <b.glsl>",&flag).unwrap();
        a.finish(&pack,&known,&BTreeSet::new(),&flag,|name,_|{assert_eq!(name,target);Ok(b"#moj_import <b.glsl>".to_vec())}).unwrap();
        assert_eq!(a.vanilla,1);assert_eq!(a.cycles,1);assert_eq!(a.missing,0);
        assert!(a.docs.is_empty());
    }
    #[test]fn stage_descriptor_follows_vanilla_sources(){
        let root="assets/minecraft/shaders/core/a.json";let v="assets/minecraft/shaders/core/v.vsh";
        let flag=AtomicBool::new(false);let pack=set(&[root]);let known=set(&[root,v]);let mut a=Audit::default();
        a.observe(root,br#"{"vertex":"minecraft:core/v","fragment":"f"}"#,&flag).unwrap();
        a.finish(&pack,&known,&BTreeSet::new(),&flag,|name,_|{assert_eq!(name,v);Ok(b"void main(){}".to_vec())}).unwrap();
        assert_eq!(a.stages,2);assert_eq!(a.vanilla,1);assert_eq!(a.missing,1);
    }
    #[test]fn version_directives_ignore_comments_and_diagnose_invalid_declarations(){
        let flag=AtomicBool::new(false);
        assert_eq!(declared_version("// #version 150\n/* #version 120 */\n# version 330 core // comment\n",&flag).unwrap(),Some(Version{number:330,profile:Some("core".into())}));
        for src in ["#version", "#version -1", "#version 0", "#version 330 unknown", "#version 330 core extra", "#version 150\n#version 330"]{
            assert!(declared_version(src,&flag).is_err(),"{src}");
        }
        assert_eq!(declared_version("void main(){}",&flag).unwrap(),None);
        let root="assets/minecraft/shaders/core/a.fsh";let pack=set(&[root]);let mut a=Audit::default();
        a.observe(root,b"#version invalid\n#moj_import <missing.glsl>",&flag).unwrap();
        a.finish(&pack,&pack,&BTreeSet::new(),&flag,|_,_|unreachable!()).unwrap();
        assert_eq!(a.invalid,1);assert_eq!(a.missing,1);
    }
    #[test]fn target_version_differences_are_advisory_and_exact_path_only(){
        let root="assets/minecraft/shaders/core/a.fsh";let custom="assets/example/shaders/core/b.fsh";let flag=AtomicBool::new(false);
        let pack=set(&[root,custom]);let target=set(&[root]);let mut a=Audit::default();
        a.observe(root,b"#version 150\nvoid main(){}",&flag).unwrap();
        a.observe(custom,b"#version 330 core\nvoid main(){}",&flag).unwrap();
        a.finish(&pack,&pack,&target,&flag,|name,_|{assert_eq!(name,root);Ok(b"#version 330 core\nvoid main(){}".to_vec())}).unwrap();
        assert_eq!(a.version_review,1);assert_eq!(a.invalid,0);assert_eq!(a.incomplete,0);
        assert!(a.issues.iter().any(|s|s.contains("150")&&s.contains("330")));
        let mut a=Audit::default();a.observe(root,b"#version 150",&flag).unwrap();
        a.finish(&pack,&pack,&target,&flag,|_,_|Ok(b"#version 150".to_vec())).unwrap();
        assert_eq!(a.version_review,0);assert_eq!(a.incomplete,0);
    }
    #[test]fn single_missing_shader_stage_is_diagnosed(){
        let root="assets/minecraft/shaders/core/a.json";let stage="assets/minecraft/shaders/core/v.vsh";
        let flag=AtomicBool::new(false);let pack=set(&[root,stage]);let mut a=Audit::default();
        a.observe(root,br#"{"vertex":"core/v"}"#,&flag).unwrap();
        a.observe(stage,b"#version 150\nvoid main(){}",&flag).unwrap();
        a.finish(&pack,&pack,&BTreeSet::new(),&flag,|_,_|unreachable!()).unwrap();
        assert_eq!(a.invalid,1);assert_eq!(a.stages,1);assert_eq!(a.missing,0);
    }
    #[test]fn unreadable_pack_override_never_falls_back(){
        let root="assets/minecraft/shaders/core/a.fsh";let target="assets/minecraft/shaders/include/b.glsl";
        let flag=AtomicBool::new(false);let pack=set(&[root,target]);let mut a=Audit::default();
        a.observe(root,b"#include <b.glsl>",&flag).unwrap();a.observe(target,b"\xff",&flag).unwrap();
        a.finish(&pack,&pack,&BTreeSet::new(),&flag,|_,_|unreachable!()).unwrap();assert!(a.incomplete>0);assert_eq!(a.missing,0);
        flag.store(true,Ordering::Relaxed);assert!(a.observe(root,b"",&flag).is_err());
    }
}
