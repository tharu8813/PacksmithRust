//! Bounded immutable open-document overlays for GUI scene workers.
use crate::{Doc,Content,core::Project,hud_preview};
use anyhow::{bail,Result};
use image::RgbaImage;
use std::{cell::{Cell,RefCell},collections::{BTreeMap,BTreeSet},io::{self,Write},sync::{Arc,atomic::{AtomicBool,AtomicU64,Ordering}}};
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
    // Busy is transient: never acknowledge an unstarted revision.
    pub(crate) fn ready(&self,key:&Key,pending:bool,worker_busy:bool)->bool{self.stale(key)&&!pending&&!worker_busy}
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
// Retain only successful decoded resources from the previous accepted scene.
// Revisions are None for saved resources; explicit reload/catalog refresh clears them.
#[derive(Clone)]
enum CachedData{Image(Arc<RgbaImage>),Meta(Arc<Vec<u8>>)}
impl CachedData{fn len(&self)->usize{match self{Self::Image(im)=>im.as_raw().len(),Self::Meta(b)=>b.len()}}}
#[derive(Clone)]
struct Cached{revision:Option<u64>,data:CachedData}
#[derive(Clone,Default)]
pub(crate) struct Cache{items:BTreeMap<String,Cached>,bytes:usize}
impl Cache{
    fn prune(&mut self,key:&Key,snapshot:&Snapshot){
        self.items.retain(|name,e|key.needed.contains(name)&&e.revision==key.stamp(name)&&!matches!(snapshot.data.get(name),Some(Data::Rejected(_))));
        self.bytes=self.items.values().map(|e|e.data.len()).sum();
    }
    fn insert(&mut self,name:&str,revision:Option<u64>,data:CachedData){
        if let Some(old)=self.items.remove(name){self.bytes-=old.data.len();}
        let n=data.len();
        if n<=MAX_BYTES.saturating_sub(self.bytes){self.bytes+=n;self.items.insert(name.to_owned(),Cached{revision,data});}
    }
}
impl Key{
    fn stamp(&self,name:&str)->Option<u64>{self.open.iter().find(|(n,_)|n==name).map(|(_,r)|*r)}
}
#[derive(Clone,Copy,Default)]
pub(crate) struct Stats{pub(crate) hits:usize,pub(crate) reads:usize}
pub(crate) struct Reader<'a>{
    cache:RefCell<Cache>,key:&'a Key,snapshot:&'a Snapshot,project:&'a Project,cancel:&'a AtomicBool,
    hits:Cell<usize>,reads:Cell<usize>,
}
impl<'a> Reader<'a>{
    pub(crate) fn new(mut cache:Cache,key:&'a Key,snapshot:&'a Snapshot,project:&'a Project,cancel:&'a AtomicBool)->Self{
        cache.prune(key,snapshot);Self{cache:RefCell::new(cache),key,snapshot,project,cancel,hits:Cell::new(0),reads:Cell::new(0)}
    }
    pub(crate) fn png(&self,name:&str,limit:u64)->Result<RgbaImage>{
        if self.cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        if let Some(Cached{data:CachedData::Image(im),..})=self.cache.borrow().items.get(name){
            self.hits.set(self.hits.get()+1);return Ok((**im).clone());
        }
        self.reads.set(self.reads.get()+1);
        let im=self.snapshot.png(self.project,name,limit,self.cancel)?;
        if self.key.needed.contains(name){self.cache.borrow_mut().insert(name,self.key.stamp(name),CachedData::Image(Arc::new(im.clone())));}
        Ok(im)
    }
    pub(crate) fn meta(&self,name:&str,limit:u64)->Result<Vec<u8>>{
        if self.cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        if let Some(Cached{data:CachedData::Meta(b),..})=self.cache.borrow().items.get(name){
            if b.len()as u64<=limit{self.hits.set(self.hits.get()+1);return Ok((**b).clone());}
            bail!("Cached metadata exceeds limit");
        }
        self.reads.set(self.reads.get()+1);
        let b=self.snapshot.meta(self.project,name,limit,self.cancel)?;
        if self.key.needed.contains(name){self.cache.borrow_mut().insert(name,self.key.stamp(name),CachedData::Meta(Arc::new(b.clone())));}
        Ok(b)
    }
    pub(crate) fn finish(self)->(Cache,Stats){(self.cache.into_inner(),Stats{hits:self.hits.get(),reads:self.reads.get()})}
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
    #[test]fn busy_worker_does_not_consume_refresh(){
        let key=Key::new(BTreeSet::new(),&[]);let mut refresh=Refresh::default();
        refresh.mark(key.clone());refresh.invalidate();
        assert!(!refresh.ready(&key,false,true));assert!(!refresh.ready(&key,true,false));
        assert!(refresh.stale(&key));assert!(refresh.ready(&key,false,false));
        refresh.mark(key.clone());assert!(!refresh.ready(&key,false,false));
    }
    #[test]fn cache_keeps_only_matching_revisions_and_dependencies(){
        let a="a.png";let b="b.png";let c="c.png";
        let mut cache=Cache::default();
        cache.insert(a,Some(1),CachedData::Image(Arc::new(RgbaImage::new(2,2))));
        cache.insert(b,None,CachedData::Meta(Arc::new(vec![1,2])));
        cache.insert(c,None,CachedData::Meta(Arc::new(vec![3])));
        let key=Key{needed:BTreeSet::from([a.into(),b.into()]),open:vec![(a.into(),2)]};
        cache.prune(&key,&Snapshot::default());
        assert_eq!(cache.items.len(),1);assert!(cache.items.contains_key(b));assert_eq!(cache.bytes,2);
        let mut snapshot=Snapshot::default();snapshot.data.insert(b.into(),Data::Rejected("limit".into()));
        cache.prune(&key,&snapshot);assert!(cache.items.is_empty());assert_eq!(cache.bytes,0);
    }
    #[test]fn cache_budget_and_replace(){
        let mut cache=Cache::default();
        cache.insert("a",None,CachedData::Image(Arc::new(RgbaImage::new(2048,2048))));
        cache.insert("b",None,CachedData::Meta(Arc::new(vec![1])));assert_eq!(cache.bytes,MAX_BYTES);assert!(!cache.items.contains_key("b"));
        cache.insert("a",None,CachedData::Meta(Arc::new(vec![1,2])));
        cache.insert("b",None,CachedData::Meta(Arc::new(vec![3])));assert_eq!(cache.bytes,3);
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
