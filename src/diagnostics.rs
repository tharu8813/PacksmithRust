//! Local, bounded diagnostics. No telemetry, network, or project content capture.
//! Panic hooks are best effort: native crashes, OOM, aborts and power loss may bypass them.
use anyhow::{bail,Context,Result};
use serde::{Serialize,Deserialize};
use std::{collections::VecDeque,fs,io::Read,path::{Path,PathBuf},sync::{Mutex,OnceLock,atomic::{AtomicBool,Ordering}},time::{SystemTime,UNIX_EPOCH}};
const MAX_EVENTS:usize=128;
const MAX_FILE:u64=256*1024;
const MAX_REPORTS:usize=24;
const MAX_SCAN:usize=1024;
static SESSION:OnceLock<Session>=OnceLock::new();
static HOOK_ACTIVE:AtomicBool=AtomicBool::new(false);
#[derive(Clone,Serialize,Deserialize)]
struct Event{unix_seconds:u64,kind:String,detail:String}
#[derive(Serialize,Deserialize)]
struct Report{schema_version:u32,app_version:String,os:String,arch:String,started:u64,created:u64,reason:String,events:Vec<Event>}
struct Session{root:PathBuf,started:u64,events:Mutex<VecDeque<Event>>,notice:Mutex<Option<String>>,writing:Mutex<()>,error_seen:AtomicBool}
fn now()->u64{SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()}
fn bounded(s:&str,max:usize)->String{s.chars().take(max).map(|c|if c.is_control(){' '}else{c}).collect()}
impl Session{
    fn new(root:PathBuf)->Self{Self{root,started:now(),events:Mutex::new(VecDeque::new()),notice:Mutex::new(None),writing:Mutex::new(()),error_seen:AtomicBool::new(false)}}
    fn add(&self,kind:&str,detail:&str){
        if kind=="error"{self.error_seen.store(true,Ordering::Relaxed);}
        // Call sites use fixed event labels, not raw error messages or project paths.
        if let Ok(mut events)=self.events.try_lock(){
            if events.len()>=MAX_EVENTS{events.pop_front();}
            events.push_back(Event{unix_seconds:now(),kind:bounded(kind,48),detail:bounded(detail,160)});
        }
    }
    fn snapshot(&self,reason:&str)->Report{
        let events=self.events.try_lock().map(|e|e.iter().cloned().collect()).unwrap_or_default();
        Report{schema_version:1,app_version:env!("CARGO_PKG_VERSION").into(),os:std::env::consts::OS.into(),arch:std::env::consts::ARCH.into(),started:self.started,created:now(),reason:bounded(reason,96),events}
    }
    fn write(&self,reason:&str)->Result<PathBuf>{
        let _guard=self.writing.try_lock().map_err(|_|anyhow::anyhow!("Diagnostic writer busy"))?;
        ensure_root(&self.root)?;
        let entries=list(&self.root)?;
        if entries.len()>=MAX_REPORTS{bail!("Diagnostic report limit reached; remove old reports manually");}
        let bytes=serde_json::to_vec_pretty(&self.snapshot(reason))?;
        if bytes.len()as u64>MAX_FILE{bail!("Diagnostic report size limit");}
        use std::io::Write;
        let mut tmp=tempfile::Builder::new().prefix("pending-").tempfile_in(&self.root)?;
        let name=tmp.path().file_name().context("Missing report name")?.to_string_lossy();
        let path=self.root.join(format!("report-{name}.json"));
        tmp.write_all(&bytes)?;tmp.as_file().sync_all()?;
        tmp.persist_noclobber(&path)?;Ok(path)
    }
    fn note(&self,msg:String){if let Ok(mut n)=self.notice.try_lock(){*n=Some(msg);}}
}
fn ensure_root(root:&Path)->Result<()>{
    fs::create_dir_all(root)?;
    let m=fs::symlink_metadata(root)?;
    if !m.is_dir()||crate::core::link_like(&m){bail!("Diagnostic directory is not a regular directory");}
    Ok(())
}
fn report_name(path:&Path)->bool{
    path.file_name().and_then(|n|n.to_str()).is_some_and(|n|n.starts_with("report-")&&n.ends_with(".json")&&n.len()<128)
}
fn list(root:&Path)->Result<Vec<PathBuf>>{
    ensure_root(root)?;
    let mut out=vec![];
    for (i,e) in fs::read_dir(root)?.enumerate(){
        if i>=MAX_SCAN{bail!("Diagnostic directory scan limit");}
        let path=e?.path();
        if report_name(&path){
            let m=fs::symlink_metadata(&path)?;
            if m.is_file()&&!crate::core::link_like(&m){out.push(path);}
        }
    }
    out.sort_by_key(|p|std::cmp::Reverse(fs::metadata(p).and_then(|m|m.modified()).ok()));
    Ok(out)
}
fn read(root:&Path,path:&Path)->Result<Report>{
    ensure_root(root)?;
    if path.parent()!=Some(root)||!report_name(path){bail!("Unexpected diagnostic path");}
    let m=fs::symlink_metadata(path)?;
    if !m.is_file()||crate::core::link_like(&m)||m.len()>MAX_FILE{bail!("Invalid diagnostic report");}
    let mut bytes=vec![];fs::File::open(path)?.take(MAX_FILE+1).read_to_end(&mut bytes)?;
    if bytes.len()as u64>MAX_FILE{bail!("Diagnostic size limit");}
    let r:Report=serde_json::from_slice(&bytes)?;
    if r.schema_version!=1||r.events.len()>MAX_EVENTS{bail!("Unsupported diagnostic report");}
    Ok(r)
}
pub(crate) fn init(root:&Path){
    if SESSION.set(Session::new(root.join("diagnostics"))).is_err(){return;}
    event("session","startup");
    let previous=std::panic::take_hook();
    std::panic::set_hook(Box::new(move|info|{
        if !HOOK_ACTIVE.swap(true,Ordering::AcqRel){
            if let Some(s)=SESSION.get(){
                // Do not capture panic payload: it can contain resource paths or user data.
                let location=info.location().map(|l|{
                    let file=l.file().rsplit(['/', '\\']).next().unwrap_or("unknown");
                    format!("{}:{}:{}",bounded(file,80),l.line(),l.column())
                }).unwrap_or_else(||"unknown source".into());
                s.add("panic",&location);
                if s.write("rust_panic").is_err(){s.note("크래시 진단 기록 저장 실패".into());}
            }
            HOOK_ACTIVE.store(false,Ordering::Release);
        }
        previous(info);
    }));
}
pub(crate) fn event(kind:&str,detail:&str){if let Some(s)=SESSION.get(){s.add(kind,detail);}}
pub(crate) fn startup_failed(){event("error","native_startup_failed");if let Some(s)=SESSION.get(){let _=s.write("native_startup_error");}}
pub(crate) fn finish(){event("session","clean_exit");if let Some(s)=SESSION.get(){if s.error_seen.load(Ordering::Relaxed){let _=s.write("session_errors");}}}
#[derive(Default)]
pub(crate) struct View{loaded:bool,paths:Vec<PathBuf>,selected:Option<Report>,notice:Option<String>,confirm_delete:Option<PathBuf>}
impl View{
    pub(crate) fn show(&mut self,ui:&mut eframe::egui::Ui){
        let Some(s)=SESSION.get()else{ui.weak("진단 시스템 초기화되지 않음");return;};
        if !self.loaded{self.loaded=true;self.refresh(&s.root);}
        ui.weak("로컬 진단 · 자동 전송 없음 · 프로젝트 경로/내용, 오류 원문, 패닉 메시지 미수집");
        ui.label(format!("저장 위치: {}",s.root.display()));
        if let Ok(n)=s.notice.try_lock(){if let Some(n)=&*n{ui.weak(n);}}
        ui.horizontal_wrapped(|ui|{
            if ui.button("현재 진단 보고서 생성").clicked(){
                self.notice=Some(match s.write("manual_snapshot"){Ok(_)=>"현재 진단 보고서 저장 완료".into(),Err(e)=>format!("저장 실패: {e:#}")});
                self.refresh(&s.root);
            }
            if ui.button("보고서 목록 새로고침").clicked(){self.refresh(&s.root);}
        });
        if let Some(n)=&self.notice{ui.label(n);}
        eframe::egui::ScrollArea::vertical().id_salt("diagnostic-reports").max_height(160.).show(ui,|ui|{
            for path in &self.paths{
                ui.horizontal(|ui|{
                    if ui.button(path.file_name().unwrap_or_default().to_string_lossy().into_owned()).clicked(){
                        self.selected=None;
                        match read(&s.root,path){Ok(r)=>self.selected=Some(r),Err(e)=>self.notice=Some(format!("읽기 실패: {e:#}"))}
                    }
                    if ui.small_button("삭제").clicked(){self.confirm_delete=Some(path.clone());}
                });
            }
        });
        if let Some(path)=self.confirm_delete.clone(){
            ui.label("선택한 진단 보고서만 삭제할까요?");
            ui.horizontal(|ui|{
                if ui.button("보고서 삭제 확인").clicked(){
                    let result=(||->Result<()>{
                        ensure_root(&s.root)?;
                        if path.parent()!=Some(s.root.as_path())||!report_name(&path){bail!("Unexpected report path");}
                        let m=fs::symlink_metadata(&path)?;
                        if !m.is_file()||crate::core::link_like(&m){bail!("Invalid diagnostic path");}
                        fs::remove_file(&path).context("Remove report")?;Ok(())
                    })();
                    self.notice=Some(match result{Ok(())=>"보고서 삭제 완료".into(),Err(e)=>format!("삭제 실패: {e:#}")});
                    self.confirm_delete=None;self.selected=None;self.refresh(&s.root);
                }
                if ui.button("취소").clicked(){self.confirm_delete=None;}
            });
        }
        if let Some(r)=&self.selected{
            ui.separator();ui.label(format!("v{} · {} / {} · {}",r.app_version,r.os,r.arch,r.reason));
            ui.weak(format!("Unix 시간: {} · 이벤트 {}개",r.created,r.events.len()));
            eframe::egui::ScrollArea::vertical().id_salt("diagnostic-events").max_height(220.).show(ui,|ui|{
                for e in &r.events{ui.label(format!("{} · {} · {}",e.unix_seconds,e.kind,e.detail));}
            });
        }
        ui.weak("Rust 패닉, 일부 시작 오류 및 일반 오류가 있었던 정상 종료 세션을 자동 기록합니다. 네이티브 크래시, 강제 종료, OOM은 기록되지 않을 수 있습니다. 공유 전 내용을 확인하세요.");
    }
    fn refresh(&mut self,root:&Path){match list(root){Ok(p)=>self.paths=p,Err(e)=>{self.paths.clear();self.notice=Some(format!("목록 조회 실패: {e:#}"));}}}
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn bounded_events_and_report_roundtrip(){
        let t=tempfile::tempdir().unwrap();let s=Session::new(t.path().join("diagnostics"));
        for _ in 0..MAX_EVENTS+10{s.add("operation","fixed_label");}
        let path=s.write("manual_snapshot").unwrap();let r=read(&s.root,&path).unwrap();
        assert_eq!(r.events.len(),MAX_EVENTS);assert_eq!(r.reason,"manual_snapshot");assert_eq!(list(&s.root).unwrap(),vec![path]);
    }
    #[test]fn event_labels_are_bounded_and_control_characters_removed(){
        let t=tempfile::tempdir().unwrap();let s=Session::new(t.path().join("diagnostics"));
        s.add("error",&format!("line\n{}","x".repeat(200)));
        let r=s.snapshot("manual_snapshot");assert_eq!(r.events[0].detail.chars().count(),160);assert!(!r.events[0].detail.contains('\n'));assert!(s.error_seen.load(Ordering::Relaxed));
    }
    #[test]fn cap_preserves_existing_reports(){
        let t=tempfile::tempdir().unwrap();let s=Session::new(t.path().join("diagnostics"));
        for _ in 0..MAX_REPORTS{s.write("manual_snapshot").unwrap();}
        assert!(s.write("rust_panic").is_err());assert_eq!(list(&s.root).unwrap().len(),MAX_REPORTS);
    }
    #[test]fn rejects_outside_and_oversized_reports(){
        let t=tempfile::tempdir().unwrap();let root=t.path().join("diagnostics");ensure_root(&root).unwrap();
        let outside=t.path().join("report-outside.json");fs::write(&outside,b"{}").unwrap();assert!(read(&root,&outside).is_err());
        let path=root.join("report-large.json");fs::File::create(&path).unwrap().set_len(MAX_FILE+1).unwrap();assert!(read(&root,&path).is_err());
    }
}
