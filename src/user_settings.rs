//! Small, local application preferences, separate from project data.
use anyhow::{bail,Context,Result};
use serde::{Deserialize,Serialize};
use std::{fs,io::Read,path::{Path,PathBuf},time::{Duration,Instant}};
const MAX_BYTES:u64=128*1024;
const MAX_RECENT:usize=12;
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(default)]
pub(crate) struct Preferences{
    pub schema_version:u32,
    pub window_size:[f32;2],
    pub maximized:bool,
    pub grid:bool,
    pub group_mode:bool,
    pub full_assets:bool,
    pub show_snapshots:bool,
    pub auto_check_updates:bool,
    pub recent_projects:Vec<PathBuf>,
}
impl Default for Preferences{
    fn default()->Self{Self{schema_version:1,window_size:[1440.,900.],maximized:false,grid:true,group_mode:true,full_assets:false,show_snapshots:false,auto_check_updates:false,recent_projects:vec![]}}
}
impl Preferences{
    fn normalize(&mut self){
        let w=self.window_size[0];self.window_size[0]=if w.is_finite(){w.clamp(960.,7680.)}else{1440.};
        let h=self.window_size[1];self.window_size[1]=if h.is_finite(){h.clamp(640.,4320.)}else{900.};
        let mut unique=std::collections::BTreeSet::new();
        self.recent_projects.retain(|p|p.is_absolute()&&p.to_str().is_some_and(|s|s.len()<=4096)&&unique.insert(p.clone()));
        self.recent_projects.truncate(MAX_RECENT);
    }
    pub(crate) fn remember(&mut self,path:&Path){
        if let Ok(path)=path.canonicalize(){
            if path.to_str().is_some_and(|s|s.len()<=4096){
                self.recent_projects.retain(|p|p!=&path);
                self.recent_projects.insert(0,path);self.recent_projects.truncate(MAX_RECENT);
            }
        }
    }
    pub(crate) fn observe_window(&mut self,ctx:&eframe::egui::Context){
        ctx.input(|i|{
            let v=i.viewport();
            if v.minimized==Some(true)||v.fullscreen==Some(true){return;}
            if let Some(m)=v.maximized{self.maximized=m;}
            if !self.maximized{
                if let Some(rect)=v.inner_rect{
                    let s=rect.size();
                    if s.x.is_finite()&&s.y.is_finite()&&s.x>=960.&&s.y>=640.{
                        self.window_size=[s.x.round().min(7680.),s.y.round().min(4320.)];
                    }
                }
            }
        });
    }
}
fn read(path:&Path)->Result<Option<Preferences>>{
    let meta=match fs::symlink_metadata(path){Ok(m)=>m,Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),Err(e)=>return Err(e.into())};
    if !meta.is_file()||crate::core::link_like(&meta)||meta.len()>MAX_BYTES{bail!("Invalid or oversized settings file");}
    let mut bytes=Vec::new();fs::File::open(path)?.take(MAX_BYTES+1).read_to_end(&mut bytes)?;
    if bytes.len()as u64>MAX_BYTES{bail!("Settings file too large");}
    let value:serde_json::Value=serde_json::from_slice(&bytes)?;
    if value.get("schema_version").and_then(|v|v.as_u64())!=Some(1){bail!("Unsupported settings schema");}
    let mut prefs:Preferences=serde_json::from_value(value)?;
    prefs.normalize();Ok(Some(prefs))
}
pub(crate) struct Store{
    path:PathBuf,pub prefs:Preferences,saved:Preferences,pending_since:Option<Instant>,
    read_only:bool,pub warning:Option<String>,
}
impl Store{
    pub(crate) fn load(root:&Path)->Self{
        let path=root.join("settings.json");
        let (prefs,read_only,warning)=match read(&path){
            Ok(Some(p))=>(p,false,None),Ok(None)=>(Preferences::default(),false,None),
            Err(e)=>(Preferences::default(),true,Some(format!("설정 읽기 실패 · 기존 파일 보존, 이번 실행 저장 비활성화: {e:#}"))),
        };
        Self{path,saved:prefs.clone(),prefs,pending_since:None,read_only,warning}
    }
    pub(crate) fn tick(&mut self,ctx:&eframe::egui::Context){
        if self.read_only{return;}
        if self.saved==self.prefs{self.pending_since=None;return;}
        let since=*self.pending_since.get_or_insert_with(Instant::now);
        if since.elapsed()>=Duration::from_secs(2){
            self.flush();self.pending_since=None;
        }
        if self.saved!=self.prefs{ctx.request_repaint_after(Duration::from_secs(2));}
    }
    pub(crate) fn flush(&mut self){
        if self.read_only||self.saved==self.prefs{return;}
        match self.write(){
            Ok(())=>{self.saved=self.prefs.clone();self.warning=None;}
            Err(e)=>{self.warning=Some(format!("설정 저장 실패: {e:#}"));}
        }
    }
    fn write(&self)->Result<()>{
        if let Ok(m)=fs::symlink_metadata(&self.path){
            if !m.is_file()||crate::core::link_like(&m){bail!("Settings path is not a regular file");}
        }
        let bytes=serde_json::to_vec_pretty(&self.prefs).context("Encode preferences")?;
        if bytes.len()as u64>MAX_BYTES{bail!("Settings size limit");}
        crate::core::atomic(&self.path,&bytes)
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn round_trip_and_recent_order(){
        let t=tempfile::tempdir().unwrap();let a=t.path().join("a");let b=t.path().join("b");
        fs::create_dir(&a).unwrap();fs::create_dir(&b).unwrap();
        let mut s=Store::load(t.path());s.prefs.grid=false;s.prefs.auto_check_updates=true;s.prefs.window_size=[1200.,800.];s.prefs.maximized=true;
        s.prefs.remember(&a);s.prefs.remember(&b);s.prefs.remember(&a);s.flush();
        assert!(s.warning.is_none());let next=Store::load(t.path());
        assert_eq!(next.prefs,s.prefs);assert_eq!(next.prefs.recent_projects,vec![a.canonicalize().unwrap(),b.canonicalize().unwrap()]);
    }
    #[test]fn corrupt_and_future_settings_remain_untouched(){
        let t=tempfile::tempdir().unwrap();let path=t.path().join("settings.json");
        for bytes in [b"bad".as_slice(),br#"{"schema_version":2,"grid":false}"#.as_slice()]{
            fs::write(&path,bytes).unwrap();let mut s=Store::load(t.path());
            assert!(s.warning.is_some());assert!(s.prefs.grid);s.prefs.grid=false;s.flush();assert_eq!(fs::read(&path).unwrap(),bytes);
        }
    }
    #[test]fn bounds_and_missing_fields(){
        let t=tempfile::tempdir().unwrap();let path=t.path().join("settings.json");
        fs::write(&path,br#"{"schema_version":1,"window_size":[1,99999],"recent_projects":["relative"]}"#).unwrap();
        let s=Store::load(t.path());assert_eq!(s.prefs.window_size,[960.,4320.]);assert!(s.prefs.grid);assert!(!s.prefs.auto_check_updates);assert!(s.prefs.recent_projects.is_empty());
        fs::File::create(&path).unwrap().set_len(MAX_BYTES+1).unwrap();assert!(Store::load(t.path()).read_only);
    }
}
