//! Read-only offline comparison of two prepared vanilla resource catalogs.
use crate::{catalog::{self,Entry},core::{Project,Vanilla,Version}};
use anyhow::{bail,Context,Result};
use eframe::egui::{self,Ui,Color32};
use std::{collections::BTreeSet,sync::{Arc,mpsc,atomic::{AtomicBool,AtomicUsize,Ordering}},time::Duration};
const MAX_ENTRIES:usize=200_000;
const BYTE_BUDGET:u64=2*1024*1024*1024;
const PAGE:usize=80;
static WORKER:AtomicBool=AtomicBool::new(false);
struct Lease;
impl Lease{fn acquire()->Option<Self>{WORKER.compare_exchange(false,true,Ordering::AcqRel,Ordering::Relaxed).ok().map(|_|Self)}}
impl Drop for Lease{fn drop(&mut self){WORKER.store(false,Ordering::Release);}}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Change{Added,Removed,Changed,Same,Unknown,Custom}
impl Change{
    const ALL:[Self;6]=[Self::Added,Self::Removed,Self::Changed,Self::Same,Self::Unknown,Self::Custom];
    fn label(self)->&'static str{match self{Self::Added=>"추가",Self::Removed=>"삭제",Self::Changed=>"내용 변경",Self::Same=>"동일",Self::Unknown=>"확인 불가",Self::Custom=>"팩 전용"}}
    fn index(self)->usize{match self{Self::Added=>0,Self::Removed=>1,Self::Changed=>2,Self::Same=>3,Self::Unknown=>4,Self::Custom=>5}}
}
struct Row{name:String,change:Change,modified:bool,source:bool,reason:Option<String>}
struct Report{source:String,target:String,source_format:Option<(u32,u32)>,target_format:Option<(u32,u32)>,rows:Vec<Row>,counts:[usize;6],read:u64}
fn compare<F>(source:&BTreeSet<String>,target:&BTreeSet<String>,overrides:&BTreeSet<String>,mut fingerprint:F,progress:&AtomicUsize,cancel:&AtomicBool)->Result<(Vec<Row>,[usize;6])>
where F:FnMut(bool,&str)->Result<(u64,String)>{
    if source.is_empty()||target.is_empty(){bail!("Both vanilla catalogs must be prepared");}
    let mut names:BTreeSet<&String>=BTreeSet::new();
    for n in source.iter().chain(target.iter()).chain(overrides.iter()){
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        if !n.starts_with("assets/"){continue;}
        crate::core::safe_path(n)?;
        names.insert(n);if names.len()>MAX_ENTRIES{bail!("Comparison entry limit exceeded");}
    }
    let mut rows=Vec::with_capacity(names.len());let mut counts=[0;6];
    for n in names{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        let left=source.contains(n);let right=target.contains(n);let modified=overrides.contains(n);
        let (change,reason)=match(left,right){
            (false,false)=>(Change::Custom,None),
            (false,true)=>(Change::Added,None),
            (true,false)=>(Change::Removed,None),
            (true,true)=>match fingerprint(false,n).and_then(|a|fingerprint(true,n).map(|b|(a,b))){
                Ok((a,b))=>(if a==b{Change::Same}else{Change::Changed},None),
                Err(e)=>(Change::Unknown,Some(format!("{e:#}").chars().take(512).collect())),
            }
        };
        counts[change.index()]+=1;
        rows.push(Row{name:n.clone(),change,modified,source:left||modified,reason});
        progress.store(rows.len(),Ordering::Relaxed);
    }
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}Ok((rows,counts))
}
fn run(p:&Project,target:&str,overrides:&BTreeSet<String>,progress:&AtomicUsize,cancel:&AtomicBool)->Result<Report>{
    if target==p.meta.version{bail!("Choose a different target version");}
    let other=Vanilla::open(&p.vanilla.cache,target)?;
    if other.ready.files.is_empty(){bail!("Target vanilla cache is not prepared. Prepare the selected version in Packsmith first.");}
    let mut budget=BYTE_BUDGET;
    let (rows,counts)=compare(&p.vanilla.ready.files,&other.ready.files,overrides,
        |right,name|if right{other.compare_fingerprint(name,&mut budget,cancel)}else{p.vanilla.compare_fingerprint(name,&mut budget,cancel)},progress,cancel)?;
    Ok(Report{source:p.meta.version.clone(),target:other.version.clone(),source_format:p.vanilla.ready.format,target_format:other.ready.format,rows,counts,read:BYTE_BUDGET-budget})
}
struct Pending{rx:mpsc::Receiver<Result<Report>>,cancel:Arc<AtomicBool>,progress:Arc<AtomicUsize>}
#[derive(Default)]
pub struct Panel{target:String,report:Option<Report>,pending:Option<Pending>,error:Option<String>,search:String,filter:Option<Change>,modified_only:bool,page:usize}
impl Drop for Panel{fn drop(&mut self){self.clear();}}
impl Panel{
    pub fn clear(&mut self){if let Some(p)=self.pending.take(){p.cancel.store(true,Ordering::Relaxed);}self.report=None;self.error=None;self.page=0;}
    fn start(&mut self,ui:&Ui,p:&Project,entries:&[Entry])->Result<()>{
        if self.pending.is_some(){bail!("Comparison running");}
        let lease=Lease::acquire().context("Previous comparison stopping")?;
        let target=self.target.trim().to_owned();if target.is_empty()||target==p.meta.version{bail!("Choose a different target version");}
        let overrides=entries.iter().filter(|e|e.modified).map(|e|e.name.clone()).collect();
        let p=p.clone();let ctx=ui.ctx().clone();let (tx,rx)=mpsc::channel();let flag=Arc::new(AtomicBool::new(false));let cancel=flag.clone();let progress=Arc::new(AtomicUsize::new(0));let worker_progress=progress.clone();
        std::thread::Builder::new().name("version-compare".into()).spawn(move||{
            let result=run(&p,&target,&overrides,&worker_progress,&cancel);
            drop(lease);let _=tx.send(result);ctx.request_repaint();
        })?;
        self.report=None;self.error=None;self.page=0;self.pending=Some(Pending{rx,cancel:flag,progress});Ok(())
    }
    fn poll(&mut self){
        let Some(p)=&self.pending else{return;};
        let result=match p.rx.try_recv(){Ok(r)=>r,Err(mpsc::TryRecvError::Empty)=>return,Err(mpsc::TryRecvError::Disconnected)=>Err(anyhow::anyhow!("Comparison worker stopped"))};
        let cancelled=p.cancel.load(Ordering::Relaxed);self.pending=None;
        if cancelled{self.error=Some("비교 취소됨".into());return;}
        match result{Ok(r)=>self.report=Some(r),Err(e)=>self.error=Some(format!("{e:#}"))}
    }
    pub fn show(&mut self,ui:&mut Ui,p:&Project,entries:&[Entry],versions:&[Version])->Option<String>{
        self.poll();let mut open=None;
        ui.weak("준비된 바닐라 캐시끼리 읽기 전용 비교 · 팩 수정본은 별도 표시 · 미저장 변경 제외");
        ui.horizontal_wrapped(|ui|{
            ui.label(format!("현재 버전: {}",p.meta.version));
            ui.add_enabled_ui(self.pending.is_none(),|ui|{
                let mut changed=ui.add(egui::TextEdit::singleline(&mut self.target).hint_text("대상 버전 ID").desired_width(130.)).changed();
                egui::ComboBox::from_id_salt("compare-target").selected_text("버전 목록").show_ui(ui,|ui|{
                    for v in versions.iter().filter(|v|v.kind=="release"&&v.id!=p.meta.version).take(200){
                        changed|=ui.selectable_value(&mut self.target,v.id.clone(),&v.id).changed();
                    }
                });
                if changed{self.report=None;self.error=None;self.page=0;}
            });
            if ui.add_enabled(self.pending.is_none()&&!WORKER.load(Ordering::Acquire)&&!self.target.trim().is_empty(),egui::Button::new("버전 비교")).clicked(){if let Err(e)=self.start(ui,p,entries){self.error=Some(format!("{e:#}"));}}
            if let Some(p)=&self.pending{ui.spinner();ui.label(format!("{}개 비교",p.progress.load(Ordering::Relaxed)));if ui.button("취소").clicked(){p.cancel.store(true,Ordering::Relaxed);}}
        });
        if self.pending.is_some()||WORKER.load(Ordering::Acquire){ui.ctx().request_repaint_after(Duration::from_millis(100));}
        if let Some(e)=&self.error{ui.colored_label(Color32::YELLOW,e);}
        let Some(r)=&self.report else{return None;};
        ui.label(format!("{} ({:?}) → {} ({:?})",r.source,r.source_format,r.target,r.target_format));
        ui.weak(format!("{}개 경로 · 실제 파일 해시 읽기 {} MiB · 외부 에셋은 인덱스 해시",r.rows.len(),r.read.div_ceil(1024*1024)));
        ui.horizontal_wrapped(|ui|{for c in Change::ALL{ui.label(format!("{} {}",c.label(),r.counts[c.index()]));}});
        ui.horizontal_wrapped(|ui|{
            let mut changed=ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("경로 검색")).changed();
            changed|=ui.checkbox(&mut self.modified_only,"팩 수정본만").changed();
            egui::ComboBox::from_id_salt("compare-kind").selected_text(self.filter.map(Change::label).unwrap_or("전체 상태")).show_ui(ui,|ui|{
                changed|=ui.selectable_value(&mut self.filter,None,"전체 상태").changed();
                for c in Change::ALL{changed|=ui.selectable_value(&mut self.filter,Some(c),c.label()).changed();}
            });
            if changed{self.page=0;}
        });
        let q=self.search.to_lowercase();
        let filtered:Vec<_>=r.rows.iter().filter(|row|(!self.modified_only||row.modified)&&self.filter.is_none_or(|c|row.change==c)&&row.name.to_lowercase().contains(&q)).collect();
        let max=filtered.len().saturating_sub(1)/PAGE;self.page=self.page.min(max);
        ui.horizontal(|ui|{
            if ui.add_enabled(self.page>0,egui::Button::new("이전")).clicked(){self.page-=1;}
            ui.label(format!("{} / {} 페이지 · {}개",self.page+1,max+1,filtered.len()));
            if ui.add_enabled(self.page<max,egui::Button::new("다음")).clicked(){self.page+=1;}
        });
        egui::ScrollArea::vertical().id_salt("version-compare-results").max_height(380.).show(ui,|ui|{
            for row in filtered.into_iter().skip(self.page*PAGE).take(PAGE){
                ui.horizontal_wrapped(|ui|{
                    ui.label(row.change.label());ui.weak(catalog::kind(&row.name));
                    if row.modified{ui.colored_label(Color32::LIGHT_BLUE,"팩 수정");}
                    if row.source&&ui.small_button("현재 파일 열기").clicked(){open=Some(row.name.clone());}
                    ui.label(&row.name);
                });
                if let Some(e)=&row.reason{ui.weak(e);}
            }
        });
        open
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn names(v:&[&str])->BTreeSet<String>{v.iter().map(|n|format!("assets/minecraft/{n}")).collect()}
    #[test]fn classifies_paths_and_marks_overrides(){
        let a=names(&["old","same","changed","unknown"]);let b=names(&["new","same","changed","unknown"]);let o=names(&["custom","old","new"]);
        let (rows,counts)=compare(&a,&b,&o,|right,n|{
            if n.ends_with("unknown"){bail!("missing bytes");}
            Ok((1,if n.ends_with("changed")&&right{"different"}else{"same"}.into()))
        },&AtomicUsize::new(0),&AtomicBool::new(false)).unwrap();
        assert_eq!(counts,[1,1,1,1,1,1]);assert_eq!(rows.iter().filter(|r|r.modified).count(),3);
        assert!(rows.iter().find(|r|r.change==Change::Unknown).unwrap().reason.is_some());
    }
    #[test]fn cancels_and_rejects_unprepared_catalog(){
        let a=names(&["same"]);let empty=BTreeSet::new();
        assert!(compare(&a,&empty,&empty,|_,_|bail!("unexpected"),&AtomicUsize::new(0),&AtomicBool::new(false)).is_err());
        assert!(compare(&a,&a,&empty,|_,_|bail!("unexpected"),&AtomicUsize::new(0),&AtomicBool::new(true)).is_err());
    }
}
