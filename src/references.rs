//! Typed JSON file references for Minecraft models, blockstates and item definitions.
use crate::core::Project;
use anyhow::{bail, Result};
use serde_json::Value;
use std::{collections::{BTreeSet,VecDeque},io::Read,sync::atomic::{AtomicBool,Ordering}};

const MAX_DOCS:usize=128;
const MAX_EDGES:usize=512;
const MAX_JSON:u64=2*1024*1024;

#[derive(Clone,Debug,Eq,PartialEq,Ord,PartialOrd)]
pub struct Link { pub role:&'static str,pub target:String }
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum State { Found,Missing,Uncached,Invalid,Repeated }
impl State {
    pub fn label(self)->&'static str {match self {
        Self::Found=>"확인됨",Self::Missing=>"카탈로그에 없음",Self::Uncached=>"로컬 미준비",
        Self::Invalid=>"JSON 읽기 실패 / 크기 초과",Self::Repeated=>"이미 방문함"
    }}
}
#[derive(Debug)]
pub struct Edge {pub from:String,pub link:Link,pub state:State}
#[derive(Debug,Default)]
pub struct Graph {pub edges:Vec<Edge>,pub truncated:bool}

fn section(name:&str)->Option<&str>{
    let mut p=name.splitn(3,'/');
    if p.next()? != "assets" {return None}
    p.next()?;
    let tail=p.next()?;
    if !tail.ends_with(".json"){return None}
    tail.split('/').next()
}
pub fn supported(name:&str)->bool{matches!(section(name),Some("models"|"blockstates"|"items"))}

pub(crate) fn target(id:&str,folder:&str,ext:&str)->Option<String>{
    if id.starts_with('#'){return None}
    let (ns,path)=id.split_once(':').unwrap_or(("minecraft",id));
    if ns.is_empty()||!ns.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b"_.-".contains(&b)){return None}
    if path.is_empty()||!path.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b"_./-".contains(&b)){return None}
    if folder=="models"&&path.starts_with("builtin/"){return None}
    let result=format!("assets/{ns}/{folder}/{path}.{ext}");
    crate::core::safe_path(&result).ok()?;
    Some(result)
}
fn add(out:&mut BTreeSet<Link>,role:&'static str,value:&Value,folder:&str,ext:&str){
    if let Some(path)=value.as_str().and_then(|s|target(s,folder,ext)){
        out.insert(Link{role,target:path});
    }
}
fn model_choice(v:&Value,out:&mut BTreeSet<Link>){
    match v {
        Value::Array(a)=>for x in a {model_choice(x,out);},
        Value::Object(o)=>if let Some(m)=o.get("model"){add(out,"블록 상태 모델",m,"models","json");},
        _=>{}
    }
}
fn item_models(v:&Value,out:&mut BTreeSet<Link>,depth:usize){
    if depth>=64{return}
    match v {
        Value::Array(a)=>for x in a{item_models(x,out,depth+1);},
        Value::Object(o)=>{
            let ty=o.get("type").and_then(Value::as_str).unwrap_or("");
            let ty=ty.strip_prefix("minecraft:").unwrap_or(ty);
            if ty=="model"{if let Some(m)=o.get("model"){add(out,"아이템 모델",m,"models","json");}}
            if ty=="special"{if let Some(m)=o.get("base"){add(out,"특수 아이템 기본 모델",m,"models","json");}}
            for k in ["model","models","on_true","on_false","fallback","cases","entries"] {
                if let Some(x)=o.get(k){item_models(x,out,depth+1);}
            }
        },
        _=>{}
    }
}
pub fn direct(name:&str,value:&Value)->Vec<Link>{
    let mut out=BTreeSet::new();
    match section(name){
        Some("models")=>{
            add(&mut out,"부모 모델",&value["parent"],"models","json");
            if let Some(textures)=value["textures"].as_object(){
                for v in textures.values(){add(&mut out,"텍스처",v,"textures","png");}
            }
            if let Some(elements)=value["elements"].as_array(){
                for e in elements{
                    if let Some(faces)=e["faces"].as_object(){
                        for f in faces.values(){add(&mut out,"면 텍스처",&f["texture"],"textures","png");}
                    }
                }
            }
            if let Some(overrides)=value["overrides"].as_array(){
                for o in overrides{add(&mut out,"오버라이드 모델",&o["model"],"models","json");}
            }
        },
        Some("blockstates")=>{
            if let Some(v)=value["variants"].as_object(){for x in v.values(){model_choice(x,&mut out);}}
            if let Some(v)=value["multipart"].as_array(){for x in v{model_choice(&x["apply"],&mut out);}}
        },
        Some("items")=>item_models(&value["model"],&mut out,0),
        _=>{}
    }
    out.into_iter().collect()
}
fn traverse(root:&str,value:&Value,known:&BTreeSet<String>,cancel:&AtomicBool,
    mut load:impl FnMut(&str)->std::result::Result<Value,State>)->Result<Graph>{
    let mut graph=Graph::default();
    let mut visited=BTreeSet::from([root.to_owned()]);
    let mut queue=VecDeque::from([(root.to_owned(),direct(root,value))]);
    while let Some((from,links))=queue.pop_front(){
        for link in links{
            if cancel.load(Ordering::Relaxed){bail!("Cancelled")}
            if graph.edges.len()>=MAX_EDGES{graph.truncated=true;return Ok(graph)}
            let state=if !known.contains(&link.target)&&link.target!=root{State::Missing}
            else if !supported(&link.target){State::Found}
            else if visited.contains(&link.target){State::Repeated}
            else if visited.len()>=MAX_DOCS{graph.truncated=true;continue}
            else{
                visited.insert(link.target.clone());
                match load(&link.target){
                    Ok(v)=>{queue.push_back((link.target.clone(),direct(&link.target,&v)));State::Found},
                    Err(state)=>state,
                }
            };
            graph.edges.push(Edge{from:from.clone(),link,state});
        }
    }
    Ok(graph)
}
pub fn scan(p:&Project,root:&str,value:&Value,known:&BTreeSet<String>,cancel:&AtomicBool)->Result<Graph>{
    traverse(root,value,known,cancel,|name|{
        let path=p.local(name).ok_or(State::Uncached)?;
        let file=std::fs::File::open(path).map_err(|_|State::Invalid)?;
        let mut bytes=Vec::new();
        file.take(MAX_JSON+1).read_to_end(&mut bytes).map_err(|_|State::Invalid)?;
        if bytes.len() as u64>MAX_JSON{return Err(State::Invalid)}
        serde_json::from_slice(bytes.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&bytes)).map_err(|_|State::Invalid)
    })
}

#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    #[test]
    fn typed_model_refs_skip_aliases_builtins_and_traversal(){
        let v=json!({"parent":"builtin/generated","textures":{"a":"other:block/shared","b":"#a","c":"../bad"},"overrides":[{"model":"item/alternate"}]});
        let links=direct("assets/custom/models/item/test.json",&v);
        assert_eq!(links.len(),2);
        assert!(links.iter().any(|l|l.target=="assets/other/textures/block/shared.png"));
        assert!(links.iter().any(|l|l.target=="assets/minecraft/models/item/alternate.json"));
    }
    #[test]
    fn variants_and_multipart_are_resolved(){
        let v=json!({"variants":{"":[{"model":"block/a"},{"model":"other:block/b"}]},"multipart":[{"apply":{"model":"block/c"}}]});
        assert_eq!(direct("assets/minecraft/blockstates/test.json",&v).len(),3);
    }
    #[test]
    fn nested_item_model_and_special_base(){
        let v=json!({"model":{"type":"minecraft:select","cases":[{"model":{"type":"minecraft:model","model":"item/one"}}],"fallback":{"type":"minecraft:special","base":"item/two","model":{"type":"minecraft:shield"}}}});
        assert_eq!(direct("assets/minecraft/items/test.json",&v).len(),2);
    }
    #[test]
    fn graph_handles_repeated_missing_and_uncached(){
        let root="assets/minecraft/models/block/a.json";
        let b="assets/minecraft/models/block/b.json";
        let c="assets/minecraft/models/block/c.json";
        let known=BTreeSet::from([root.into(),b.into(),c.into()]);
        let v=json!({"parent":"block/b","overrides":[{"model":"block/c"},{"model":"block/missing"}]});
        let g=traverse(root,&v,&known,&AtomicBool::new(false),|n|if n==b{Ok(json!({"parent":"block/a"}))}else{Err(State::Uncached)}).unwrap();
        assert_eq!(g.edges.len(),4);
        for state in [State::Repeated,State::Missing,State::Uncached,State::Found]{assert!(g.edges.iter().any(|e|e.state==state));}
    }
    #[test]
    fn graph_obeys_cancel_and_edge_limit(){
        let root="assets/minecraft/models/block/a.json";
        let mut textures=serde_json::Map::new();
        for i in 0..600{textures.insert(i.to_string(),json!(format!("block/t{i}")));}
        let v=json!({"textures":textures});
        let known=BTreeSet::new();
        let g=traverse(root,&v,&known,&AtomicBool::new(false),|_|unreachable!()).unwrap();
        assert_eq!(g.edges.len(),MAX_EDGES);assert!(g.truncated);
        assert!(traverse(root,&v,&known,&AtomicBool::new(true),|_|unreachable!()).is_err());
    }
}
