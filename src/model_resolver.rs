//! Resolve file-based Java model parents and texture aliases without mutating the pack.
use crate::{core::Project,references};
use anyhow::{bail,Result};
use serde_json::{Map,Value};
use std::{collections::{BTreeMap,BTreeSet},io::Read,sync::atomic::{AtomicBool,Ordering}};
const MAX_PARENTS:usize=64;
const MAX_ALIAS:usize=64;
const MAX_JSON:u64=2*1024*1024;
const MAX_FACES:usize=4096;
const MAX_TEXTURES:usize=4096;
pub type Texture=std::result::Result<String,String>;
#[derive(Debug)]
pub struct Face {pub element:usize,pub direction:String,pub source:String,pub texture:Texture}
#[derive(Debug,Default)]
pub struct Resolved {
    pub chain:Vec<String>,
    pub builtin:Option<String>,
    pub complete:bool,
    pub elements:Vec<Value>,
    pub display:Map<String,Value>,
    pub ambient_occlusion:Option<bool>,
    pub gui_light:Option<String>,
    pub textures:BTreeMap<String,Texture>,
    pub faces:Vec<Face>,
    pub issues:Vec<String>,
}
pub fn supported(name:&str)->bool{
    let mut p=name.splitn(3,'/');
    p.next()==Some("assets")&&p.next().is_some()&&p.next().is_some_and(|x|x.starts_with("models/")&&x.ends_with(".json"))
}
fn texture(source:&str,bindings:&BTreeMap<String,String>)->Texture{
    let mut seen=BTreeSet::new();
    let mut cur=source.to_owned();
    for _ in 0..MAX_ALIAS{
        if let Some(key)=cur.strip_prefix('#'){
            if !seen.insert(key.to_owned()){return Err(format!("Texture alias cycle: #{key}"))}
            cur=bindings.get(key).ok_or_else(||format!("Undefined texture alias: #{key}"))?.clone();
        }else{
            return references::target(&cur,"textures","png").ok_or_else(||format!("Invalid texture ID: {cur}"));
        }
    }
    Err("Texture alias depth limit".into())
}
fn resolve(root:&str,value:&Value,cancel:&AtomicBool,mut load:impl FnMut(&str)->std::result::Result<Value,String>)->Result<Resolved>{
    if !supported(root)||!value.is_object(){bail!("Expected a model JSON object");}
    let mut result=Resolved{complete:true,..Default::default()};
    let mut seen=BTreeSet::new();
    let mut name=root.to_owned();
    let mut current=value.clone();
    let mut layers=Vec::new();
    loop{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled")}
        if layers.len()>=MAX_PARENTS||!seen.insert(name.clone()){
            result.complete=false;result.issues.push(format!("Parent cycle or depth limit: {name}"));break;
        }
        if !current.is_object(){
            result.complete=false;result.issues.push(format!("Invalid parent object: {name}"));break;
        }
        result.chain.push(name.clone());
        let parent=current.get("parent").cloned();
        layers.push(current);
        match parent{
            None=>break,
            Some(Value::String(id))=>{
                let builtin=id.strip_prefix("minecraft:").unwrap_or(&id);
                if matches!(builtin,"builtin/generated"|"builtin/entity"|"builtin/missing"){
                    result.builtin=Some(id);break;
                }
                let Some(path)=references::target(&id,"models","json")else{
                    result.complete=false;result.issues.push(format!("Invalid parent ID: {id}"));break;
                };
                if seen.contains(&path)||layers.len()>=MAX_PARENTS{
                    result.complete=false;result.issues.push(format!("Parent cycle or depth limit: {path}"));break;
                }
                match load(&path){
                    Ok(v)=>{current=v;name=path;},
                    Err(msg)=>{result.complete=false;result.issues.push(format!("{path}: {msg}"));break;}
                }
            },
            Some(_)=>{result.complete=false;result.issues.push("Parent must be a string".into());break;}
        }
    }
    let mut bindings=BTreeMap::new();
    // Merge ancestors first; child overrides texture keys and entire display contexts.
    for layer in layers.iter().rev(){
        if cancel.load(Ordering::Relaxed){bail!("Cancelled")}
        if let Some(t)=layer.get("textures"){
            if let Some(o)=t.as_object(){for (k,v) in o {
                if let Some(s)=v.as_str(){
                    if bindings.len()<MAX_TEXTURES||bindings.contains_key(k){bindings.insert(k.clone(),s.to_owned());}
                    else{result.complete=false;}
                }else{bindings.remove(k);result.complete=false;}
            }}else{result.complete=false;}
        }
        if let Some(e)=layer.get("elements"){
            if let Some(a)=e.as_array(){result.elements=a.clone();}else{result.complete=false;result.issues.push("elements must be an array".into());}
        }
        if let Some(d)=layer.get("display"){
            if let Some(o)=d.as_object(){for (k,v) in o{result.display.insert(k.clone(),v.clone());}}
            else{result.complete=false;}
        }
        if let Some(v)=layer.get("ambientocclusion"){result.ambient_occlusion=v.as_bool();if result.ambient_occlusion.is_none(){result.complete=false;}}
        if let Some(v)=layer.get("gui_light"){result.gui_light=v.as_str().map(str::to_owned);if result.gui_light.is_none(){result.complete=false;}}
    }
    for key in bindings.keys(){
        if cancel.load(Ordering::Relaxed){bail!("Cancelled")}
        result.textures.insert(key.clone(),texture(&format!("#{key}"),&bindings));
    }
    'elements: for (index,e) in result.elements.iter().enumerate(){
        if cancel.load(Ordering::Relaxed){bail!("Cancelled")}
        if let Some(faces)=e["faces"].as_object(){for (direction,face) in faces{
            if result.faces.len()>=MAX_FACES{result.complete=false;result.issues.push("Face analysis limit reached".into());break 'elements;}
            let source=face["texture"].as_str().unwrap_or("").to_owned();
            let resolved=texture(&source,&bindings);
            result.faces.push(Face{element:index,direction:direction.clone(),source,texture:resolved});
        }}
    }
    Ok(result)
}
pub fn resolve_project(p:&Project,root:&str,value:&Value,cancel:&AtomicBool)->Result<Resolved>{resolve_with_overlays(p,root,value,&BTreeMap::new(),cancel)}
pub fn resolve_with_overlays(p:&Project,root:&str,value:&Value,overlays:&BTreeMap<String,Value>,cancel:&AtomicBool)->Result<Resolved>{
    resolve(root,value,cancel,|name|{
        if let Some(v)=overlays.get(name){return Ok(v.clone());}
        let path=p.local(name).ok_or_else(||"Parent unavailable locally".to_owned())?;
        let file=std::fs::File::open(path).map_err(|e|e.to_string())?;
        let mut b=Vec::new();
        file.take(MAX_JSON+1).read_to_end(&mut b).map_err(|e|e.to_string())?;
        if b.len() as u64>MAX_JSON{return Err("Parent JSON exceeds 2 MiB".into());}
        serde_json::from_slice(b.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&b)).map_err(|e|e.to_string())
    })
}
#[cfg(test)]
mod tests{
    use super::*;use serde_json::json;
    const ROOT:&str="assets/custom/models/block/child.json";
    #[test]fn inherited_face_uses_child_texture_and_alias(){
        let child=json!({"parent":"block/cube_all","textures":{"all":"custom:block/stone"}});
        let r=resolve(ROOT,&child,&AtomicBool::new(false),|n|{
            assert_eq!(n,"assets/minecraft/models/block/cube_all.json");
            Ok(json!({"textures":{"side":"#all","all":"block/old"},"elements":[{"faces":{"north":{"texture":"#side"}}}]}))
        }).unwrap();
        assert!(r.complete);assert_eq!(r.chain.len(),2);assert_eq!(r.elements.len(),1);
        assert_eq!(r.faces[0].texture.as_deref(),Ok("assets/custom/textures/block/stone.png"));
    }
    #[test]fn child_elements_and_display_context_override(){
        let child=json!({"parent":"custom:block/base","elements":[],"display":{"gui":{"scale":[1,1,1]}},"ambientocclusion":false});
        let r=resolve(ROOT,&child,&AtomicBool::new(false),|_|Ok(json!({"elements":[{}],"display":{"gui":{"rotation":[0,10,0]},"ground":{"scale":[2,2,2]}},"ambientocclusion":true,"gui_light":"front"}))).unwrap();
        assert!(r.elements.is_empty());assert!(r.display["gui"].get("rotation").is_none());assert!(r.display.contains_key("ground"));assert_eq!(r.ambient_occlusion,Some(false));assert_eq!(r.gui_light.as_deref(),Some("front"));
    }
    #[test]fn cyclic_and_missing_aliases_report_errors(){
        let r=resolve(ROOT,&json!({"textures":{"a":"#b","b":"#a","c":"#missing","d":"../bad"}}),&AtomicBool::new(false),|_|unreachable!()).unwrap();
        assert!(r.textures.values().all(|t|t.is_err()));
    }
    #[test]fn parent_cycle_is_partial(){
        let r=resolve(ROOT,&json!({"parent":"custom:block/base"}),&AtomicBool::new(false),|_|Ok(json!({"parent":"custom:block/child"}))).unwrap();
        assert!(!r.complete);assert_eq!(r.chain.len(),2);
    }
    #[test]fn builtin_and_missing_parent_are_distinct(){
        let r=resolve(ROOT,&json!({"parent":"builtin/generated","textures":{"layer0":"item/apple"}}),&AtomicBool::new(false),|_|unreachable!()).unwrap();
        assert!(r.complete);assert_eq!(r.builtin.as_deref(),Some("builtin/generated"));
        let r=resolve(ROOT,&json!({"parent":"custom:block/missing"}),&AtomicBool::new(false),|_|Err("missing".into())).unwrap();
        assert!(!r.complete);assert!(!r.issues.is_empty());
    }
    #[test]fn cancellation_and_invalid_root(){
        assert!(resolve(ROOT,&json!({}),&AtomicBool::new(true),|_|unreachable!()).is_err());
        assert!(resolve(ROOT,&json!([]),&AtomicBool::new(false),|_|unreachable!()).is_err());
    }
}
