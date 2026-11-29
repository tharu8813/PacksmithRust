//! Actual output-byte comparison against the saved source snapshot.
use anyhow::{bail,Context,Result};
use sha1::{Digest,Sha1};
use std::{fs,io::Read,path::Path,sync::{Arc,mpsc},time::Duration};
use serde::Serialize;
use std::{collections::{BTreeMap,BTreeSet},sync::atomic::{AtomicBool,Ordering}};
use eframe::egui::{self,Ui};
const PAGE:usize=64;
pub(crate) const SAVED_ROWS:usize=4096;
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="snake_case")]
pub(crate) enum Change{Added,Changed,Unchanged}
impl Change{
    fn index(self)->usize{match self{Self::Added=>0,Self::Changed=>1,Self::Unchanged=>2}}
    fn label(self)->&'static str{match self{Self::Added=>"추가",Self::Changed=>"변경",Self::Unchanged=>"유지"}}
}
#[derive(Serialize)]
pub(crate) struct Row{
    path:String,source:Option<String>,converter:Option<&'static str>,change:Change,before_bytes:Option<usize>,after_bytes:usize,sha1:[u8;20],
}
#[derive(Default)]
pub(crate) struct Diff{
    rows:BTreeMap<String,Row>,pub counts:[usize;3],pub before_bytes:u64,pub after_bytes:u64,
}
impl Diff{
    pub(crate) fn record(&mut self,path:&str,source:&str,converter:Option<&'static str>,before:&[u8],after:&[u8])->Result<()>{
        let change=if path!=source{Change::Added}else if before==after{Change::Unchanged}else{Change::Changed};
        if self.rows.contains_key(path){bail!("Duplicate actual migration output: {path}");}
        self.counts[change.index()]+=1;
        let same=path==source;
        if same{self.before_bytes+=before.len()as u64;}
        self.after_bytes+=after.len()as u64;
        self.rows.insert(path.into(),Row{path:path.into(),source:converter.map(|_|source.into()),converter,change,before_bytes:same.then_some(before.len()),after_bytes:after.len(),sha1:Sha1::digest(after).into()});
        Ok(())
    }
    pub(crate) fn verify(&self,source:&BTreeSet<String>,output:&BTreeSet<String>,read:u64,written:u64,cancel:&AtomicBool)->Result<()>{
        if self.rows.len()!=output.len()||self.before_bytes!=read||self.after_bytes!=written||self.counts[1]+self.counts[2]!=source.len(){bail!("Actual migration output summary mismatch");}
        for (path,row) in &self.rows{
            if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
            if !output.contains(path)||source.contains(path)!=(row.change!=Change::Added){bail!("Unexpected migration output: {path}");}
        }
        Ok(())
    }
    // Read back staged output bytes, not merely the bytes passed to the writer.
    pub(crate) fn verify_tree(&self,root:&Path,cancel:&AtomicBool)->Result<()>{
        let meta=fs::symlink_metadata(root)?;
        if !meta.is_dir()||crate::core::link_like(&meta){bail!("Output pack root is not a regular directory");}
        let mut seen=BTreeSet::new();
        for (i,entry) in walkdir::WalkDir::new(root).follow_links(false).into_iter().enumerate(){
            if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
            if i>=400_000{bail!("Output directory traversal limit");}
            let entry=entry?;let m=fs::symlink_metadata(entry.path())?;
            if crate::core::link_like(&m){bail!("Linked output entry: {}",entry.path().display());}
            if m.is_dir(){continue;}
            if !m.is_file(){bail!("Non-regular output entry");}
            let relative=entry.path().strip_prefix(root)?.to_str().context("Non-UTF8 output path")?;
            #[cfg(not(windows))]
            if relative.contains('\\'){bail!("Backslash in output path");}
            let path=relative.replace('\\',"/");crate::core::safe_path(&path)?;
            let row=self.rows.get(&path).with_context(||format!("Unexpected output file: {path}"))?;
            if !seen.insert(path.clone()){bail!("Duplicate output path: {path}");}
            if m.len()!=row.after_bytes as u64||read_digest(fs::File::open(entry.path())?,row.after_bytes as u64,cancel)?!=row.sha1{bail!("Output bytes changed: {path}");}
        }
        if seen.len()!=self.rows.len(){
            let missing=self.rows.keys().find(|p|!seen.contains(*p)).context("Output count mismatch")?;
            bail!("Missing output file: {missing}");
        }
        Ok(())
    }
    // Only called on our own staged ZIP; later disk checks compare the full
    // archive digest without parsing arbitrary externally modified ZIP files.
    pub(crate) fn verify_staged_zip(&self,file:fs::File,cancel:&AtomicBool)->Result<()>{
        let mut archive=zip::ZipArchive::new(file)?;
        if archive.len()!=self.rows.len(){bail!("ZIP output entry count mismatch");}
        let mut seen=BTreeSet::new();
        for i in 0..archive.len(){
            if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
            let entry=archive.by_index(i)?;
            let path=entry.name().to_owned();crate::core::safe_path(&path)?;
            let row=self.rows.get(&path).with_context(||format!("Unexpected ZIP entry: {path}"))?;
            if entry.is_dir()||!seen.insert(path.clone())||entry.size()!=row.after_bytes as u64{bail!("Invalid ZIP entry: {path}");}
            if read_digest(entry,row.after_bytes as u64,cancel)?!=row.sha1{bail!("ZIP entry bytes changed: {path}");}
        }
        Ok(())
    }
    // Bound external report size, prioritize changed and added rows. The UI
    // retains all rows; this exported sample explicitly states the omitted count.
    pub(crate) fn sample(&self)->Vec<&Row>{
        [Change::Changed,Change::Added,Change::Unchanged].into_iter()
            .flat_map(|c|self.rows.values().filter(move|r|r.change==c)).take(SAVED_ROWS).collect()
    }
    pub(crate) fn len(&self)->usize{self.rows.len()}
}
fn read_digest(mut input:impl Read,expected:u64,cancel:&AtomicBool)->Result<[u8;20]>{
    let mut hash=Sha1::new();let mut remaining=expected;let mut block=[0u8;64*1024];
    while remaining>0{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        let cap=remaining.min(block.len()as u64)as usize;
        let n=input.read(&mut block[..cap])?;if n==0{bail!("Output truncated");}
        hash.update(&block[..n]);remaining-=n as u64;
    }
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    if input.read(&mut block[..1])?!=0{bail!("Output grew during verification");}
    Ok(hash.finalize().into())
}
#[derive(Clone,Copy,Serialize)]
pub(crate) struct ArchiveStamp{bytes:u64,sha1:[u8;20]}
impl ArchiveStamp{
    pub(crate) fn read(path:&Path,cancel:&AtomicBool)->Result<Self>{
        let meta=fs::symlink_metadata(path)?;
        if !meta.is_file()||crate::core::link_like(&meta)||meta.len()>1024*1024*1024{bail!("Invalid or oversized output ZIP");}
        Ok(Self{bytes:meta.len(),sha1:read_digest(fs::File::open(path)?,meta.len(),cancel)?})
    }
    pub(crate) fn verify(self,path:&Path,cancel:&AtomicBool)->Result<()>{
        let meta=fs::symlink_metadata(path)?;
        if meta.len()!=self.bytes{bail!("ZIP size changed");}
        let actual=Self::read(path,cancel)?;
        if actual.bytes!=self.bytes||actual.sha1!=self.sha1{bail!("ZIP bytes changed");}
        Ok(())
    }
}
struct Pending{rx:mpsc::Receiver<Result<()>>,cancel:Arc<AtomicBool>}
#[derive(Default)]
pub(crate) struct IntegrityView{pending:Option<Pending>,notice:Option<(bool,String)>}
impl Drop for IntegrityView{
    fn drop(&mut self){if let Some(p)=self.pending.take(){p.cancel.store(true,Ordering::Relaxed);}}
}
impl IntegrityView{
    pub(crate) fn show(&mut self,ui:&mut Ui,summary:&Arc<crate::migration_preflight::ExportSummary>){
        ui.weak("생성 직전 출력물 읽기 검증 완료 · 다시 검사하면 현재 파일과 생성 당시 해시를 비교합니다.");
        if let Some(p)=&self.pending{
            let result=match p.rx.try_recv(){
                Ok(r)=>Some(r),Err(mpsc::TryRecvError::Empty)=>None,Err(mpsc::TryRecvError::Disconnected)=>Some(Err(anyhow::anyhow!("Verification worker stopped"))),
            };
            if let Some(result)=result{
                self.pending=None;
                self.notice=Some(match result{Ok(())=>(true,"검사 시점 출력 파일 일치".into()),Err(e)=>(false,format!("검사 실패 / 불일치: {e:#}"))});
            }
        }
        if ui.add_enabled(self.pending.is_none(),egui::Button::new("현재 출력 파일 다시 검사")).clicked(){
            self.notice=None;
            let s=summary.clone();let flag=Arc::new(AtomicBool::new(false));let cancel=flag.clone();
            let (tx,rx)=mpsc::channel();let ctx=ui.ctx().clone();
            match std::thread::Builder::new().name("migration-integrity".into()).spawn(move||{
                let result=s.verify_disk(&cancel);let _=tx.send(result);ctx.request_repaint();
            }){
                Ok(_)=>self.pending=Some(Pending{rx,cancel:flag}),
                Err(e)=>self.notice=Some((false,format!("검사 시작 실패: {e}"))),
            }
        }
        if let Some(p)=&self.pending{
            ui.horizontal(|ui|{ui.spinner();if ui.button("검사 취소").clicked(){p.cancel.store(true,Ordering::Relaxed);}});
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        if let Some((ok,msg))=&self.notice{ui.colored_label(if *ok{egui::Color32::GREEN}else{egui::Color32::YELLOW},msg);}
        ui.weak("ZIP 전체 / 프로젝트의 pack / 테스트 환경의 지정 리소스팩만 검사 · 동시 변경 및 게임 호환성 보장 아님");
    }
}
#[derive(Default)]
pub(crate) struct View{filter:Option<Change>,query:String,page:usize}
impl View{
    pub(crate) fn show(&mut self,ui:&mut Ui,d:&Diff){
        ui.label(format!("추가 {}개 · 변경 {}개 · 유지 {}개 · 제거 0개",d.counts[0],d.counts[1],d.counts[2]));
        ui.label(format!("저장된 원본 {} bytes → 출력 {} bytes (압축 전)",d.before_bytes,d.after_bytes));
        ui.weak("생성 시점 바이트 비교 · 새 경로는 복사/변환 원본과 같아도 추가로 분류 · 원본 자동 제거 없음");
        let old=self.filter;
        ui.horizontal_wrapped(|ui|{
            ui.selectable_value(&mut self.filter,None,"전체");
            for c in [Change::Added,Change::Changed,Change::Unchanged]{ui.selectable_value(&mut self.filter,Some(c),c.label());}
        });
        if ui.add(egui::TextEdit::singleline(&mut self.query).hint_text("출력/원본 경로 검색")).changed()||old!=self.filter{self.page=0;}
        let q=self.query.trim().to_lowercase();
        let matches=|r:&&Row|self.filter.is_none_or(|c|c==r.change)&&(q.is_empty()||r.path.to_lowercase().contains(&q)||r.source.as_ref().is_some_and(|s|s.to_lowercase().contains(&q)));
        let total=d.rows.values().filter(matches).count();
        let last=total.saturating_sub(1)/PAGE;self.page=self.page.min(last);
        ui.horizontal(|ui|{
            if ui.add_enabled(self.page>0,egui::Button::new("이전")).clicked(){self.page-=1;}
            ui.label(format!("{} / {} 페이지 · {}개",self.page+1,last+1,total));
            if ui.add_enabled(self.page<last,egui::Button::new("다음")).clicked(){self.page+=1;}
        });
        let q=self.query.trim().to_lowercase();let filter=self.filter;
        egui::ScrollArea::vertical().id_salt("migration-output-diff").max_height(280.).show(ui,|ui|{
            for r in d.rows.values().filter(|r|filter.is_none_or(|c|c==r.change)&&(q.is_empty()||r.path.to_lowercase().contains(&q)||r.source.as_ref().is_some_and(|s|s.to_lowercase().contains(&q)))).skip(self.page*PAGE).take(PAGE){
                ui.label(format!("{} · {}",r.change.label(),r.path));
                ui.weak(format!("{} → {} bytes · {}",r.before_bytes.map(|n|n.to_string()).unwrap_or_else(||"새 경로".into()),r.after_bytes,r.converter.unwrap_or("원본 그대로")));
                if let Some(s)=&r.source{if s!=&r.path{ui.weak(format!("원본: {s}"));}}
                ui.separator();
            }
        });
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn set(s:&[&str])->BTreeSet<String>{s.iter().map(|s|s.to_string()).collect()}
    #[test]fn directory_readback_detects_changed_missing_extra_and_cancel(){
        let t=tempfile::tempdir().unwrap();let p=t.path().join("a");let flag=AtomicBool::new(false);
        let mut d=Diff::default();d.record("a","a",None,b"old",b"new").unwrap();
        fs::write(&p,b"new").unwrap();d.verify_tree(t.path(),&flag).unwrap();
        fs::write(&p,b"bad").unwrap();assert!(d.verify_tree(t.path(),&flag).is_err());
        fs::write(&p,b"new").unwrap();fs::write(t.path().join("extra"),b"").unwrap();assert!(d.verify_tree(t.path(),&flag).is_err());
        fs::remove_file(t.path().join("extra")).unwrap();fs::remove_file(&p).unwrap();assert!(d.verify_tree(t.path(),&flag).is_err());
        fs::write(&p,b"new").unwrap();flag.store(true,Ordering::Relaxed);assert!(d.verify_tree(t.path(),&flag).is_err());
    }
    #[test]fn archive_stamp_detects_same_size_changes(){
        let t=tempfile::tempdir().unwrap();let path=t.path().join("a.zip");let flag=AtomicBool::new(false);
        fs::write(&path,b"one").unwrap();let s=ArchiveStamp::read(&path,&flag).unwrap();s.verify(&path,&flag).unwrap();
        fs::write(&path,b"two").unwrap();assert!(s.verify(&path,&flag).is_err());
    }
    #[test]fn exact_bytes_and_new_path_classification(){
        let mut d=Diff::default();
        d.record("a","a",Some("rewrite"),b"a",b"b").unwrap();
        d.record("b","b",Some("rewrite"),b"same",b"same").unwrap();
        d.record("c","b",Some("copy"),b"same",b"same").unwrap();
        assert_eq!(d.counts,[1,1,1]);
        d.verify(&set(&["a","b"]),&set(&["a","b","c"]),5,9,&AtomicBool::new(false)).unwrap();
        assert!(d.record("a","a",None,b"a",b"a").is_err());
        assert!(d.verify(&set(&["a","b"]),&set(&["a","b","d"]),5,9,&AtomicBool::new(false)).is_err());
        assert_eq!(d.sample()[0].change,Change::Changed);
    }
}
