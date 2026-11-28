//! Bounded immutable open-document overlays for GUI scene workers.
use crate::{Doc,Content,core::Project,hud_preview};
use anyhow::{bail,Result};
use image::RgbaImage;
use std::{collections::{BTreeMap,BTreeSet},io::{self,Write},sync::{Arc,atomic::{AtomicBool,AtomicU64,Ordering}}};
const MAX_BYTES:usize=16*1024*1024;
const MAX_META:usize=64*1024;
static NEXT:AtomicU64=AtomicU64::new(1);
pub(crate) fn revision()->u64{NEXT.fetch_add(1,Ordering::Relaxed)}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct Key{needed:BTreeSet<String>,open:Vec<(String,u64)>}
impl Key{
    pub(crate) fn new(needed:BTreeSet<String>,docs:&[Doc])->Self{
        let mut open:Vec<_>=docs.iter().filter(|d|needed.contains(&d.name)).map(|d|(d.name.clone(),d.revision)).collect();
        open.sort();Self{needed,open}
    }
}
#[derive(Default)]
pub(crate) struct Refresh{pub(crate) enabled:bool,last:Option<Key>}
impl Refresh{
    pub(crate) fn stale(&self,key:&Key)->bool{self.enabled&&self.last.as_ref()!=Some(key)}
    pub(crate) fn mark(&mut self,key:Key){self.enabled=true;self.last=Some(key);}
    pub(crate) fn invalidate(&mut self){self.last=None;}
}
pub(crate) fn with_meta(names:impl IntoIterator<Item=String>)->BTreeSet<String>{
    let mut out=BTreeSet::new();for n in names{let meta=format!("{n}.mcmeta");if crate::gui_scaling::supported(&meta){out.insert(meta);}out.insert(n);}out
}
enum Data{Image(Arc<RgbaImage>),Meta(Vec<u8>),Rejected(String)}
#[derive(Default)]
pub(crate) struct Snapshot{data:BTreeMap<String,Data>}
struct Limited(Vec<u8>);
impl Write for Limited{
    fn write(&mut self,b:&[u8])->io::Result<usize>{
        if b.len()>MAX_META.saturating_sub(self.0.len()){return Err(io::Error::other("Metadata exceeds preview limit"));}
        self.0.extend_from_slice(b);Ok(b.len())
    }
    fn flush(&mut self)->io::Result<()>{Ok(())}
}
impl Snapshot{
    pub(crate) fn capture(key:&Key,docs:&[Doc])->Self{
        let mut out=Self::default();let mut used=0usize;
        for d in docs.iter().filter(|d|key.needed.contains(&d.name)){
            let data=match &d.content{
                Content::Pixel(p)=>{
                    let n=p.image.as_raw().len();
                    if n>MAX_BYTES.saturating_sub(used){Data::Rejected("Open PNG exceeds overlay budget".into())}
                    else{used+=n;Data::Image(Arc::new(p.image.clone()))}
                },
                Content::Json{value,..}=>{
                    let mut writer=Limited(vec![]);
                    match serde_json::to_writer(&mut writer,value){
                        Ok(()) if writer.0.len()<=MAX_BYTES.saturating_sub(used)=>{used+=writer.0.len();Data::Meta(writer.0)},
                        _=>Data::Rejected("Open metadata exceeds overlay budget".into()),
                    }
                },
                _=>Data::Rejected("Unsupported open document".into()),
            };
            out.data.insert(d.name.clone(),data);
        }out
    }
    pub(crate) fn extend_names(&self,names:&mut BTreeSet<String>){names.extend(self.data.keys().cloned());}
    pub(crate) fn png(&self,p:&Project,name:&str,limit:u64,cancel:&AtomicBool)->Result<RgbaImage>{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        match self.data.get(name){
            Some(Data::Image(im))=>Ok((**im).clone()),
            Some(Data::Rejected(e))=>bail!("{e}"),
            Some(_)=>bail!("Open document is not a PNG"),
            None=>hud_preview::decode(&p.read_bounded(name,limit,cancel)?),
        }
    }
    pub(crate) fn meta(&self,p:&Project,name:&str,limit:u64,cancel:&AtomicBool)->Result<Vec<u8>>{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        match self.data.get(name){
            Some(Data::Meta(b)) if b.len()as u64<=limit=>Ok(b.clone()),
            Some(Data::Rejected(e))=>bail!("{e}"),
            Some(_)=>bail!("Invalid open metadata"),
            None=>p.read_bounded(name,limit,cancel),
        }
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn dependency_revision_and_close_invalidate_only_relevant_scene(){
        let name="assets/minecraft/textures/gui/sprites/widget/button.png.mcmeta";
        let mut docs=vec![Doc::new(name.into(),br#"{"gui":{"scaling":{"type":"stretch"}}}"#.to_vec()).unwrap(),
            Doc::new("assets/minecraft/models/item/test.json".into(),b"{}".to_vec()).unwrap()];
        let needed=BTreeSet::from([name.to_owned()]);
        let key=Key::new(needed.clone(),&docs);let mut r=Refresh::default();assert!(!r.stale(&key));r.mark(key.clone());
        docs[1].revision=revision();assert!(!r.stale(&Key::new(needed.clone(),&docs)));
        docs[0].revision=revision();assert!(r.stale(&Key::new(needed.clone(),&docs)));
        assert!(r.stale(&Key::new(needed,&[])));
    }
    #[test]fn new_sidecar_and_budget_are_explicit(){
        let name="assets/mod/textures/gui/sprites/button.png.mcmeta";
        let mut d=Doc::new(name.into(),b"{}".to_vec()).unwrap();
        if let Content::Json{value,..}=&mut d.content{*value=serde_json::json!({"huge":"x".repeat(MAX_META)});}
        let docs=vec![d];let key=Key::new(BTreeSet::from([name.to_owned()]),&docs);
        let snapshot=Snapshot::capture(&key,&docs);
        let mut names=BTreeSet::new();snapshot.extend_names(&mut names);assert!(names.contains(name));
        assert!(matches!(snapshot.data.get(name),Some(Data::Rejected(_))));
    }
}
