//! Read-only offline comparison of two prepared vanilla resource catalogs.
use crate::{catalog::{self,Entry},core::{Project,Vanilla,Version}};
use anyhow::{bail,Context,Result};
use eframe::egui::{self,Ui,Color32};
use std::{collections::{BTreeSet,BTreeMap},sync::{Arc,mpsc,atomic::{AtomicBool,AtomicUsize,Ordering}},time::Duration};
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
const MAX_CANDIDATES:usize=8;
const RENAME_BUDGET:u64=512*1024*1024;
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
enum Evidence{Exact,DirectoryPattern,Filename}
impl Evidence{fn label(self)->&'static str{match self{Self::Exact=>"해시 동일",Self::DirectoryPattern=>"경로 규칙",Self::Filename=>"파일명 일치"}}}
struct Candidate{path:String,evidence:Evidence,occupied:bool}
struct Suggestion{candidates:Vec<Candidate>,total:usize,unique:bool}
#[derive(Default)]
struct Renames{by_source:BTreeMap<String,Suggestion>,unknown:usize,read:u64}
struct Report{source:String,target:String,source_format:Option<(u32,u32)>,target_format:Option<(u32,u32)>,rows:Vec<Row>,counts:[usize;6],read:u64,renames:Renames,atlas:crate::atlas_migration::Draft,json:crate::json_migration::Draft,item_schema:crate::item_schema_migration::Draft,metadata:crate::pack_format_migration::Draft,preflight:crate::migration_preflight::Plan}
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
// Only removed -> added paths. Namespaces and resource kinds must agree.
fn identity(path:&str)->Option<(&str,&str,&str)>{
    let (ns,rest)=path.strip_prefix("assets/")?.split_once('/')?;
    let (kind,tail)=rest.split_once('/')?;
    if ns.is_empty()||tail.is_empty(){return None;}
    Some((ns,kind,tail))
}
fn suffix(path:&str)->&str{if path.ends_with(".png.mcmeta"){".png.mcmeta"}else{path.rsplit_once('.').map(|(_,e)|e).unwrap_or("")}}
fn pattern(path:&str)->Option<String>{
    let (ns,kind,tail)=identity(path)?;
    let (dir,rest)=tail.split_once('/')?;
    let new=match(kind,dir){("textures","blocks")=>"block",("textures","block")=>"blocks",("textures","items")=>"item",("textures","item")=>"items",_=>return None};
    Some(format!("assets/{ns}/{kind}/{new}/{rest}"))
}
type Fingerprint=(u64,String);
type MatchKey=(String,String,String,Fingerprint);
fn match_key(name:&str,f:Fingerprint)->Option<MatchKey>{
    let (ns,kind,_)=identity(name)?;Some((ns.into(),kind.into(),suffix(name).into(),f))
}
type FilenameKey=(String,String,String);
fn filename_key(name:&str)->Option<FilenameKey>{
    let (ns,kind,tail)=identity(name)?;
    Some((ns.into(),kind.into(),tail.rsplit('/').next()?.into()))
}
#[derive(Default)]
struct Bucket{paths:Vec<String>,total:usize}
impl Bucket{fn add(&mut self,path:&str){self.total+=1;if self.paths.len()<MAX_CANDIDATES{self.paths.push(path.into());}}}
fn infer<F:FnMut(bool,&str)->Result<Fingerprint>>(rows:&[Row],overrides:&BTreeSet<String>,mut fingerprint:F,cancel:&AtomicBool)->Result<Renames>{
    let mut exact:BTreeMap<MatchKey,Bucket>=BTreeMap::new();
    let mut filenames:BTreeMap<FilenameKey,Bucket>=BTreeMap::new();
    let mut added=BTreeSet::new();let mut result=Renames::default();
    for row in rows.iter().filter(|r|r.change==Change::Added){
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        added.insert(row.name.as_str());
        if let Some(key)=filename_key(&row.name){filenames.entry(key).or_default().add(&row.name);}
        match fingerprint(true,&row.name){
            Ok(f)=>{if let Some(k)=match_key(&row.name,f){exact.entry(k).or_default().add(&row.name);}},
            Err(_)=>result.unknown+=1,
        }
    }
    // Count every removed source in each hash bucket, not just edited paths.
    let mut sources:BTreeMap<MatchKey,usize>=BTreeMap::new();let mut removed=Vec::new();
    for row in rows.iter().filter(|r|r.change==Change::Removed){
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        let k=match fingerprint(false,&row.name){Ok(f)=>match_key(&row.name,f),Err(_)=>{result.unknown+=1;None}};
        if let Some(k)=&k{*sources.entry(k.clone()).or_default()+=1;}
        removed.push((row,k));
    }
    for (row,key) in removed{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        let mut candidates=Vec::new();
        let (total,unique)=if let Some((k,b))=key.as_ref().and_then(|k|exact.get(k).map(|b|(k,b))){
            for path in &b.paths{candidates.push(Candidate{path:path.clone(),evidence:Evidence::Exact,occupied:overrides.contains(path)});}
            (b.total,b.total==1&&sources.get(k)==Some(&1)&&result.unknown==0)
        }else if let Some(path)=pattern(&row.name).filter(|p|added.contains(p.as_str())){
            candidates.push(Candidate{occupied:overrides.contains(&path),path,evidence:Evidence::DirectoryPattern});(1,false)
        }else if let Some(b)=filename_key(&row.name).and_then(|k|filenames.get(&k)){
            for path in &b.paths{candidates.push(Candidate{path:path.clone(),evidence:Evidence::Filename,occupied:overrides.contains(path)});}
            (b.total,false)
        }else{(0,false)};
        if total>0{result.by_source.insert(row.name.clone(),Suggestion{candidates,total,unique});}
    }
    Ok(result)
}
fn run(p:&Project,target:&str,overrides:&BTreeSet<String>,progress:&AtomicUsize,cancel:&AtomicBool)->Result<Report>{
    if target==p.meta.version{bail!("Choose a different target version");}
    let other=Vanilla::open(&p.vanilla.cache,target)?;
    if other.ready.files.is_empty(){bail!("Target vanilla cache is not prepared. Prepare the selected version in Packsmith first.");}
    let stamp=p.migration_stamp(overrides,cancel).ok();
    let mut budget=BYTE_BUDGET;
    let (rows,counts)=compare(&p.vanilla.ready.files,&other.ready.files,overrides,
        |right,name|if right{other.compare_fingerprint(name,&mut budget,cancel)}else{p.vanilla.compare_fingerprint(name,&mut budget,cancel)},progress,cancel)?;
    let mut rename_budget=RENAME_BUDGET;
    let mut renames=infer(&rows,overrides,|right,name|if right{other.compare_fingerprint(name,&mut rename_budget,cancel)}else{p.vanilla.compare_fingerprint(name,&mut rename_budget,cancel)},cancel)?;
    renames.read=RENAME_BUDGET-rename_budget;
    let atlas=crate::atlas_migration::run(p,&other,overrides,cancel)?;
    // Do not redirect a reference away from a saved override which has not been migrated.
    let mapping:BTreeMap<_,_>=renames.by_source.iter().filter_map(|(old,s)|{
        if !s.unique||overrides.contains(old)||overrides.contains(&format!("{old}.mcmeta")){return None;}
        let c=s.candidates.first()?;
        if c.occupied||overrides.contains(&format!("{}.mcmeta",c.path))||c.evidence!=Evidence::Exact{return None;}
        Some((old.clone(),c.path.clone()))
    }).collect();
    let json=crate::json_migration::run(p,&other.ready.files,overrides,&mapping,cancel)?;
    let item_schema=crate::item_schema_migration::run(p,&other,overrides,cancel)?;
    let metadata=crate::pack_format_migration::run(p,other.ready.format,cancel)?;
    let changed=rows.iter().filter(|r|r.modified&&r.change==Change::Changed).map(|r|r.name.clone()).collect();
    let unknown=rows.iter().filter(|r|r.modified&&r.change==Change::Unknown).map(|r|r.name.clone()).collect();
    let stamp=stamp.filter(|old|p.migration_stamp(overrides,cancel).is_ok_and(|new|&new==old));
    let mut preflight=crate::migration_preflight::run(overrides,&p.vanilla.ready.files,&other.ready.files,&changed,&unknown,&atlas,&json,&item_schema,&metadata,cancel)?;
    preflight.bind_snapshot(&p.meta.version,&other.version,stamp.as_deref());
    Ok(Report{source:p.meta.version.clone(),target:other.version.clone(),source_format:p.vanilla.ready.format,target_format:other.ready.format,rows,counts,read:BYTE_BUDGET-budget,renames,atlas,json,item_schema,metadata,preflight})
}
struct Pending{rx:mpsc::Receiver<Result<Report>>,cancel:Arc<AtomicBool>,progress:Arc<AtomicUsize>}
struct PendingExport{rx:mpsc::Receiver<Result<crate::migration_preflight::ExportSummary>>,cancel:Arc<AtomicBool>,project:bool,game_test:bool}
// Historical log review is deliberately independent of the migration report.
struct GameReviewSession{
    root:std::path::PathBuf,
    target:String,
    stale:bool,
    previous:Option<Arc<crate::migration_preflight::ExportSummary>>,
    view:crate::migration_game_test::View,
}
impl GameReviewSession{
    fn new(root:std::path::PathBuf,target:String)->Self{
        Self{root,target,stale:false,previous:None,view:Default::default()}
    }
}
#[derive(Default)]
pub struct Panel{target:String,report:Option<Arc<Report>>,pending:Option<Pending>,export:Option<PendingExport>,export_notice:Option<String>,export_summary:Option<Arc<crate::migration_preflight::ExportSummary>>,project_name:String,game_name:String,game_review:Option<GameReviewSession>,refresh_confirmed:bool,integrity_view:crate::migration_output_diff::IntegrityView,diff_view:crate::migration_output_diff::View,report_notice:Option<String>,error:Option<String>,search:String,filter:Option<Change>,modified_only:bool,page:usize,renames_only:bool,atlas_view:crate::atlas_migration::View,json_view:crate::json_migration::View,item_schema_view:crate::item_schema_migration::View,metadata_view:crate::pack_format_migration::View,preflight_view:crate::migration_preflight::View}
impl Drop for Panel{fn drop(&mut self){self.clear();}}
impl Panel{
    pub fn clear(&mut self){if let Some(p)=self.export.take(){p.cancel.store(true,Ordering::Relaxed);}self.export_notice=None;self.export_summary=None;self.integrity_view=Default::default();self.project_name.clear();self.game_name.clear();self.refresh_confirmed=false;if let Some(session)=&mut self.game_review{session.stale=true;}self.diff_view=Default::default();self.report_notice=None;if let Some(p)=self.pending.take(){p.cancel.store(true,Ordering::Relaxed);}self.report=None;self.error=None;self.page=0;self.atlas_view=Default::default();self.json_view=Default::default();self.item_schema_view=Default::default();self.metadata_view=Default::default();self.preflight_view=Default::default();}
    fn start(&mut self,ui:&Ui,p:&Project,entries:&[Entry])->Result<()>{
        if self.pending.is_some(){bail!("Comparison running");}
        let lease=Lease::acquire().context("Previous comparison stopping")?;
        let target=self.target.trim().to_owned();if target.is_empty()||target==p.meta.version{bail!("Choose a different target version");}
        let _=entries; // The worker enumerates saved files directly, including pack-root entries.
        let p=p.clone();let ctx=ui.ctx().clone();let (tx,rx)=mpsc::channel();let flag=Arc::new(AtomicBool::new(false));let cancel=flag.clone();let progress=Arc::new(AtomicUsize::new(0));let worker_progress=progress.clone();
        std::thread::Builder::new().name("version-compare".into()).spawn(move||{
            let result=p.overrides().and_then(|overrides|run(&p,&target,&overrides,&worker_progress,&cancel));
            drop(lease);let _=tx.send(result);ctx.request_repaint();
        })?;
        self.report=None;self.error=None;self.export_notice=None;self.export_summary=None;self.integrity_view=Default::default();self.page=0;self.atlas_view=Default::default();self.json_view=Default::default();self.item_schema_view=Default::default();self.metadata_view=Default::default();self.preflight_view=Default::default();self.pending=Some(Pending{rx,cancel:flag,progress});Ok(())
    }
    fn poll(&mut self){
        let Some(p)=&self.pending else{return;};
        let result=match p.rx.try_recv(){Ok(r)=>r,Err(mpsc::TryRecvError::Empty)=>return,Err(mpsc::TryRecvError::Disconnected)=>Err(anyhow::anyhow!("Comparison worker stopped"))};
        let cancelled=p.cancel.load(Ordering::Relaxed);self.pending=None;
        if cancelled{self.error=Some("비교 취소됨".into());return;}
        match result{Ok(r)=>self.report=Some(Arc::new(r)),Err(e)=>self.error=Some(format!("{e:#}"))}
    }
    fn start_export(&mut self,ui:&Ui,p:&Project,r:Arc<Report>,output:crate::migration_preflight::Destination)->Result<()>{
        let project=output.is_project();let game_test=output.is_game_test();
        let lease=Lease::acquire().context("Previous migration worker stopping")?;
        let request=self.preflight_view.export_request(&r.preflight)?;
        let p=p.clone();let ctx=ui.ctx().clone();let (tx,rx)=mpsc::channel();
        let cancel=Arc::new(AtomicBool::new(false));let flag=cancel.clone();
        std::thread::Builder::new().name("migration-export".into()).spawn(move||{
            let result=crate::migration_preflight::export_combined(&p,&r.target,request,&r.atlas,&r.json,&r.item_schema,&r.metadata,output,&flag);
            drop(lease);let _=tx.send(result);ctx.request_repaint();
        })?;
        self.refresh_confirmed=false;self.export=Some(PendingExport{rx,cancel,project,game_test});self.export_notice=None;self.export_summary=None;self.integrity_view=Default::default();self.diff_view=Default::default();self.report_notice=None;Ok(())
    }
    fn poll_export(&mut self){
        let Some(p)=&self.export else{return;};
        let result=match p.rx.try_recv(){Ok(r)=>r,Err(mpsc::TryRecvError::Empty)=>return,Err(mpsc::TryRecvError::Disconnected)=>Err(anyhow::anyhow!("Export worker stopped"))};
        let project=p.project;let game_test=p.game_test;self.export=None;
        let kind=if game_test{"게임 테스트 환경"}else if project{"새 프로젝트"}else{"검토용 ZIP"};
        match result{
            Ok(summary)=>{
                let summary=Arc::new(summary);
                if summary.game_test{
                    let mut session=GameReviewSession::new(summary.path.clone(),summary.target_version.clone());
                    if summary.backup.is_some(){
                        if let Some(mut previous)=self.game_review.take().filter(|s|s.root==summary.path&&s.target==summary.target_version){
                            previous.view.after_pack_refresh();
                            session.view=previous.view;
                        }
                    }
                    session.previous=Some(summary.clone());
                    self.game_review=Some(session);
                }
                self.export_notice=Some(format!("{kind} 생성 완료 · {}개 파일",summary.files));self.export_summary=Some(summary);
            }
            Err(e)=>{self.export_notice=Some(format!("{kind} 생성 실패: {e:#}"));self.export_summary=None;self.integrity_view=Default::default();}
        }
    }
    pub fn show(&mut self,ui:&mut Ui,p:&Project,entries:&[Entry],versions:&[Version])->Option<String>{
        self.poll();self.poll_export();let mut open=None;
        if let Some(job)=&self.export{
            ui.spinner();ui.label(if job.game_test{"저장된 원본 검사 및 게임 테스트 환경 생성 중"}else if job.project{"저장된 원본 검사 및 새 프로젝트 생성 중"}else{"저장된 원본 검사 및 검토용 ZIP 생성 중"});
            if ui.button("취소").clicked(){job.cancel.store(true,Ordering::Relaxed);}
            ui.ctx().request_repaint_after(Duration::from_millis(100));return None;
        }
        // Always render the historical review, even when the comparison
        // report has been invalidated by an edit. Never reuse stale export data.
        if self.game_review.is_some(){
            let mut forget=false;
            crate::ui_kit::section(ui,"수동 게임 호환성 검토 · 마지막 테스트 환경","▷","수동 게임 호환성 검토 · 마지막 테스트 환경",false,|ui|{
                ui.weak("현재 프로젝트 세션에서 생성한 마지막 테스트 환경입니다. 새 테스트 환경 생성 성공 시 교체됩니다.");
                if let Some(session)=&mut self.game_review{
                    if session.stale{ui.colored_label(Color32::YELLOW,"프로젝트 갱신 이후의 이전 테스트 기록 · 수정 내용은 테스트 팩에 반영되지 않았습니다. 새 비교/테스트가 필요합니다.");}
                    if let Some(backup)=session.previous.as_ref().and_then(|p|p.backup.as_ref()){
                        ui.label(format!("이전 팩 백업: {}",backup.join("pack").display()));
                        ui.colored_label(Color32::YELLOW,"기존 로그는 교체 이전 기록일 수 있습니다. 게임을 다시 실행하고 리로드한 뒤 검사하세요.");
                    }
                    if ui.button("이 테스트 기록 닫기 (파일 유지)").clicked(){forget=true;}
                    if !forget{open=session.view.show(ui,&session.root,&session.target,&p.meta.version,entries);}
                }
            });
            if forget{self.game_review=None;self.refresh_confirmed=false;}
        }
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
                if changed{self.refresh_confirmed=false;self.report=None;self.error=None;self.export_notice=None;self.export_summary=None;self.integrity_view=Default::default();self.page=0;self.atlas_view=Default::default();self.json_view=Default::default();self.item_schema_view=Default::default();self.metadata_view=Default::default();self.preflight_view=Default::default();}
            });
            if ui.add_enabled(self.pending.is_none()&&!WORKER.load(Ordering::Acquire)&&!self.target.trim().is_empty(),egui::Button::new("버전 비교")).clicked(){if let Err(e)=self.start(ui,p,entries){self.error=Some(format!("{e:#}"));}}
            if let Some(p)=&self.pending{ui.spinner();ui.label(format!("{}개 비교",p.progress.load(Ordering::Relaxed)));if ui.button("취소").clicked(){p.cancel.store(true,Ordering::Relaxed);}}
        });
        if self.pending.is_some()||WORKER.load(Ordering::Acquire){ui.ctx().request_repaint_after(Duration::from_millis(100));}
        if let Some(e)=&self.error{ui.colored_label(Color32::YELLOW,e);}
        let Some(r)=self.report.clone() else{return open;};
        if let Some(path)=ui.collapsing("통합 마이그레이션 사전 검사",|ui|self.preflight_view.show(ui,&r.preflight)).body_returned.flatten(){
            self.search=path;self.page=0;self.filter=None;self.renames_only=false;self.modified_only=false;
        }
        crate::ui_kit::section(ui,"통합 변환 결과 내보내기 / 새 프로젝트","▷","통합 변환 결과 내보내기 / 새 프로젝트",false,|ui|{
            ui.weak("선택된 변환안만 적용하고 나머지 저장 파일은 유지합니다. 제거된 경로/수동 검토 항목도 보존합니다. 미저장 탭, 편집기 전용 데이터, 게임 호환성 검증은 포함하지 않습니다.");
            if ui.add_enabled(!WORKER.load(Ordering::Acquire)&&self.preflight_view.export_ready(&r.preflight),egui::Button::new("검토 항목 유지 · 새 ZIP 생성")).clicked(){
                if let Some(path)=rfd::FileDialog::new().set_file_name("migration-review.zip").add_filter("ZIP",&["zip"]).save_file(){
                    if let Err(e)=self.start_export(ui,p,r.clone(),crate::migration_preflight::Destination::Zip(path)){self.export_notice=Some(format!("ZIP 생성 실패: {e:#}"));}
                }
            }
            ui.separator();
            ui.label("대상 버전 새 프로젝트 만들기");
            ui.weak("새 폴더 이름을 입력하고 상위 폴더를 선택하세요. 기존 폴더는 덮어쓰지 않으며 현재 프로젝트는 계속 열려 있습니다.");
            ui.add(egui::TextEdit::singleline(&mut self.project_name).hint_text("새 프로젝트 이름").desired_width(240.));
            let valid_name=crate::migration_preflight::Destination::valid_name(&self.project_name);
            if ui.add_enabled(valid_name&&!WORKER.load(Ordering::Acquire)&&self.preflight_view.export_ready(&r.preflight),egui::Button::new("검토 항목 유지 · 새 프로젝트 생성")).clicked(){
                if let Some(parent)=rfd::FileDialog::new().pick_folder(){
                    let output=crate::migration_preflight::Destination::Project{parent,name:self.project_name.clone()};
                    if let Err(e)=self.start_export(ui,p,r.clone(),output){self.export_notice=Some(format!("새 프로젝트 생성 실패: {e:#}"));}
                }
            }
            ui.separator();
            ui.label("독립 게임 테스트 환경 만들기");
            ui.weak("새 게임 디렉터리에 검토용 팩만 생성합니다. 런처 설정/로그인/게임 설치 및 실행은 직접 진행합니다.");
            ui.add(egui::TextEdit::singleline(&mut self.game_name).hint_text("새 테스트 폴더 이름").desired_width(240.));
            let valid_game=crate::migration_preflight::Destination::valid_name(&self.game_name);
            if ui.add_enabled(valid_game&&!WORKER.load(Ordering::Acquire)&&self.preflight_view.export_ready(&r.preflight),egui::Button::new("독립 게임 테스트 폴더 생성")).clicked(){
                if let Some(parent)=rfd::FileDialog::new().pick_folder(){
                    let output=crate::migration_preflight::Destination::GameTest{parent,name:self.game_name.clone()};
                    if let Err(e)=self.start_export(ui,p,r.clone(),output){self.export_notice=Some(format!("테스트 환경 생성 실패: {e:#}"));}
                }
            }
            if let Some(previous)=self.game_review.as_ref().and_then(|s|s.previous.clone()).filter(|s|s.target_version==r.target){
                ui.separator();
                ui.label("기존 게임 테스트 팩 갱신");
                ui.weak(format!("대상: {} · {} · 이전 팩은 별도 백업으로 유지",previous.path.display(),previous.target_version));
                ui.weak("새 사전 검사와 저장된 수정본만 사용합니다. 기존 팩이 외부에서 수정되었으면 갱신을 거부합니다. 월드, 옵션, 로그, 다른 팩은 변경하지 않습니다.");
                ui.checkbox(&mut self.refresh_confirmed,"Minecraft를 종료했고 기존 테스트 팩 교체에 동의합니다.");
                if ui.add_enabled(self.refresh_confirmed&&!WORKER.load(Ordering::Acquire)&&self.preflight_view.export_ready(&r.preflight),egui::Button::new("기존 테스트 팩 갱신")).clicked(){
                    let output=crate::migration_preflight::Destination::GameRefresh{previous};
                    if let Err(e)=self.start_export(ui,p,r.clone(),output){self.export_notice=Some(format!("테스트 팩 갱신 실패: {e:#}"));}
                }
            }
            if let Some(n)=&self.export_notice{ui.label(n);}
            if let Some(s)=&self.export_summary{
                let a=&s.audit;
                ui.label(format!("마지막 생성 {}: {}",if s.game_test{"게임 테스트 환경"}else if s.project{"프로젝트"}else{"ZIP"},s.path.display()));
                if s.project{ui.weak("프로젝트 열기 메뉴에서 위 폴더를 선택하면 대상 버전으로 편집할 수 있습니다.");}
                if s.game_test{ui.weak("게임 로그는 상단의 마지막 테스트 환경에서 확인하세요.");}
                ui.collapsing("출력 파일 무결성 검사",|ui|self.integrity_view.show(ui,s));
                ui.collapsing("실제 변환 전후 파일 비교",|ui|self.diff_view.show(ui,&s.diff));
                ui.label(format!("생성 시점 수동 검토 행 {}개 · 실제 게임 호환성 보증 아님",s.review_count));
                ui.horizontal_wrapped(|ui|{
                    if ui.button("결과 보고서 JSON 저장").clicked(){
                        if let Some(path)=rfd::FileDialog::new().set_file_name("migration-report.json").add_filter("JSON",&["json"]).save_file(){
                            self.report_notice=Some(match s.save_report(p,&path){Ok(())=>format!("보고서 저장 완료: {}",path.display()),Err(e)=>format!("보고서 저장 실패: {e:#}")});
                        }
                    }
                    ui.weak("최대 4096개 파일 행 (변경/추가 우선) · 전체 개수 및 검사 진단 포함");
                });
                if let Some(notice)=&self.report_notice{ui.weak(notice);}
                ui.weak("최종 출력 JSON 및 로컬 대상 바닐라 간접 참조 검사 · 부모 모델 순환 확인 · 게임 검증 아님 · 결과는 마지막 생성물에만 해당");
                ui.label(format!("JSON {}개 · 참조 {}개 · 누락 {}개 · 읽기 실패 {}개 · 미검사 {}개 · 일부 검사 {}개",a.checked,a.edges,a.missing,a.invalid,a.skipped,a.truncated));
                ui.label(format!("대상 바닐라 읽기 {}개 · 읽기 실패 {}개 · 간접 검사 생략 {}건 · 부모 모델 순환 {}개",a.vanilla_checked,a.vanilla_unreadable,a.deferred,a.parent_cycles));
                ui.label(format!("텍스처 별칭 검사 모델 {}개 · 미정의 {}건 · 순환 {}건 · 불완전 {}개",a.alias_contexts,a.alias_missing,a.alias_cycles,a.alias_incomplete));
                ui.weak("미정의 별칭은 부모 템플릿의 의도된 키일 수 있습니다. 실제 사용 모델에서 확인하세요.");
                if a.missing+a.invalid+a.skipped+a.truncated+a.vanilla_unreadable+a.deferred+a.parent_cycles+a.alias_missing+a.alias_cycles+a.alias_incomplete>0{ui.colored_label(Color32::YELLOW,"수동 검토 또는 검사 한도 확인 필요");}
                crate::ui_kit::section(ui,"마지막 생성물 참조 검사 상세","🔗","마지막 생성물 참조 검사 상세",false,|ui|{
                    egui::ScrollArea::vertical().id_salt("migration-export-audit").max_height(220.).show(ui,|ui|{for issue in &a.issues{ui.weak(issue);}});
                    if a.omitted>0{ui.weak(format!("추가 진단 {}개 생략",a.omitted));}
                });
                let sound=&s.sound;
                ui.label(format!("사운드 문서 {}개 · 이벤트 {}개 · OGG 참조 {}개 · 이벤트 참조 {}개",sound.documents,sound.events,sound.files,sound.event_links));
                ui.label(format!("사운드 누락 {}건 · 잘못된 항목 {}개 · 순환 연결 {}건 · 불완전 {}건",sound.missing,sound.invalid,sound.cycles,sound.incomplete));
                ui.weak("팩 이벤트 및 연결된 대상 바닐라 이벤트 기준 · 다른 팩/게임 재생/OGG 디코딩 미검증");
                if sound.missing+sound.invalid+sound.cycles+sound.incomplete>0{ui.colored_label(Color32::YELLOW,"사운드 수동 검토 필요");}
                crate::ui_kit::section(ui,"마지막 생성물 사운드 검사 상세","🔊","마지막 생성물 사운드 검사 상세",false,|ui|{
                    egui::ScrollArea::vertical().id_salt("migration-sound-audit").max_height(220.).show(ui,|ui|{for issue in &sound.issues{ui.weak(issue);}});
                    if sound.omitted>0{ui.weak(format!("추가 사운드 진단 {}개 생략",sound.omitted));}
                });
                let shader=&s.shader;
                ui.label(format!("셰이더 문서 {}개 (바닐라 {}개) · import {}개 · 단계 참조 {}개",shader.documents,shader.vanilla,shader.imports,shader.stages));
                ui.label(format!("셰이더 누락 {}건 · 선언/참조 오류 {}건 · 순환 연결 {}건 · 불완전 {}건 · GLSL 버전 차이 {}건",shader.missing,shader.invalid,shader.cycles,shader.incomplete,shader.version_review));
                ui.weak("기존 편집기 경로 규칙과 레거시 단계 ID 기준 · 조건부 import/버전별 파이프라인/GLSL 컴파일 미검증");
                if shader.missing+shader.invalid+shader.cycles+shader.incomplete+shader.version_review>0{ui.colored_label(Color32::YELLOW,"셰이더 수동 검토 필요");}
                crate::ui_kit::section(ui,"마지막 생성물 셰이더 검사 상세","✔","마지막 생성물 셰이더 검사 상세",false,|ui|{
                    egui::ScrollArea::vertical().id_salt("migration-shader-audit").max_height(220.).show(ui,|ui|{for issue in &shader.issues{ui.weak(issue);}});
                    if shader.omitted>0{ui.weak(format!("추가 셰이더 진단 {}개 생략",shader.omitted));}
                });
            }
        });
        if self.export.is_some(){return None;}
        ui.collapsing("레거시 GUI 아틀라스 변환",|ui|self.atlas_view.show(ui,&r.atlas));
        ui.collapsing("JSON 참조 경로 변환",|ui|self.json_view.show(ui,&r.json));
        ui.collapsing("레거시 아이템 정의 변환",|ui|self.item_schema_view.show(ui,&r.item_schema));
        ui.collapsing("리소스팩 포맷 변환",|ui|self.metadata_view.show(ui,&r.metadata));
        ui.label(format!("{} ({:?}) → {} ({:?})",r.source,r.source_format,r.target,r.target_format));
        ui.weak(format!("{}개 경로 · 실제 파일 해시 읽기 {} MiB · 외부 에셋은 인덱스 해시",r.rows.len(),r.read.div_ceil(1024*1024)));
        ui.horizontal_wrapped(|ui|{for c in Change::ALL{ui.label(format!("{} {}",c.label(),r.counts[c.index()]));}});
        let unique=r.renames.by_source.values().filter(|s|s.unique).count();
        ui.weak(format!("이동 후보 {}개 경로 · 유일 해시 후보 {} · 해시 확인 실패 {} · 추가 읽기 {} MiB",r.renames.by_source.len(),unique,r.renames.unknown,r.renames.read.div_ceil(1024*1024)));
        ui.weak("후보는 바닐라 기준 추정이며 실제 이름 변경을 보증하지 않습니다. 파일 이동 없음. 복사 매핑 추가 후 통합 사전 검사에서 재검사하세요.");
        if let Some(n)=self.preflight_view.candidate_notice(){ui.label(n);}
        ui.horizontal_wrapped(|ui|{
            let mut changed=ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("경로 검색")).changed();
            changed|=ui.checkbox(&mut self.modified_only,"팩 수정본만").changed();changed|=ui.checkbox(&mut self.renames_only,"이동 후보만").changed();
            egui::ComboBox::from_id_salt("compare-kind").selected_text(self.filter.map(Change::label).unwrap_or("전체 상태")).show_ui(ui,|ui|{
                changed|=ui.selectable_value(&mut self.filter,None,"전체 상태").changed();
                for c in Change::ALL{changed|=ui.selectable_value(&mut self.filter,Some(c),c.label()).changed();}
            });
            if changed{self.page=0;}
        });
        let q=self.search.to_lowercase();
        let filtered:Vec<_>=r.rows.iter().filter(|row|(!self.modified_only||row.modified)&&(!self.renames_only||r.renames.by_source.contains_key(&row.name))&&self.filter.is_none_or(|c|row.change==c)&&row.name.to_lowercase().contains(&q)).collect();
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
                if let Some(s)=r.renames.by_source.get(&row.name){
                    ui.collapsing(format!("이동 후보 {}개{}",s.total,if s.unique{" · 유일 해시 후보"}else{" · 확인 필요"}),|ui|{
                        for c in &s.candidates{
                            ui.horizontal_wrapped(|ui|{
                                ui.label(c.evidence.label());ui.label(&c.path);
                                if c.occupied{ui.colored_label(Color32::YELLOW,"대상 경로에 팩 수정본 존재");}
                                if row.modified&&!c.occupied&&r.preflight.can_offer_candidate(&row.name,&c.path)
                                    &&ui.small_button("복사 매핑 추가").clicked(){
                                    self.preflight_view.select_candidate(&r.preflight,&row.name,&c.path);
                                    ui.ctx().request_repaint();
                                }
                            });
                        }
                        if s.total>s.candidates.len(){ui.weak(format!("외 {}개 후보 생략",s.total-s.candidates.len()));}
                    });
                }
            }
        });
        open
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn names(v:&[&str])->BTreeSet<String>{v.iter().map(|n|format!("assets/minecraft/{n}")).collect()}
    #[test]fn game_review_survives_invalidation_but_not_new_panel(){
        let mut panel=Panel::default();
        let root=std::path::PathBuf::from("isolated-test");
        panel.game_review=Some(GameReviewSession::new(root.clone(),"26.3".into()));
        panel.export_notice=Some("old output".into());
        panel.report_notice=Some("old report".into());
        panel.project_name="old name".into();
        let (_tx,rx)=mpsc::channel();
        let flag=Arc::new(AtomicBool::new(false));
        panel.pending=Some(Pending{rx,cancel:flag.clone(),progress:Arc::new(AtomicUsize::new(0))});
        panel.clear();
        let session=panel.game_review.as_ref().unwrap();
        assert_eq!(session.root,root);assert_eq!(session.target,"26.3");assert!(session.stale);
        assert!(flag.load(Ordering::Relaxed)&&panel.pending.is_none());
        assert!(panel.report.is_none()&&panel.export_summary.is_none()&&panel.export_notice.is_none()&&panel.report_notice.is_none());
        assert!(panel.project_name.is_empty());
        panel.game_review=Some(GameReviewSession::new(root.join("new"),"1.21.9".into()));
        assert!(!panel.game_review.as_ref().unwrap().stale);
        panel=Panel::default();
        assert!(panel.game_review.is_none());
    }
    // Real comparison -> actual converter drafts -> selected plan -> ZIP -> import.
    // All vanilla data is a deterministic local fixture, not a Minecraft install.
    #[test]fn combined_migration_roundtrip_uses_real_converter_drafts(){
        use crate::{core::{self,Ready},migration_preflight::{self,Destination}};
        use image::{Rgba,RgbaImage};
        use serde_json::{json,Value};
        use std::{io::{Cursor,Read},path::Path};
        fn png(im:&RgbaImage)->Vec<u8>{
            let mut out=Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(im.clone()).write_to(&mut out,image::ImageFormat::Png).unwrap();
            out.into_inner()
        }
        fn prepare_cache(cache:&Path,version:&str,format:(u32,u32),assets:&[(&str,Vec<u8>)]){
            let folder=cache.join("versions").join(version);
            let mut ready=Ready{format:Some(format),..Default::default()};
            for (name,bytes) in assets{
                core::atomic(&folder.join("jar_assets").join(name),bytes).unwrap();
                ready.files.insert((*name).to_owned());
            }
            core::atomic(&folder.join("ready.json"),&serde_json::to_vec(&ready).unwrap()).unwrap();
        }
        let t=tempfile::tempdir().unwrap();let cache=t.path().join("cache");
        let source="1.20.1";let target="1.21.9";
        let atlas="assets/minecraft/textures/gui/widgets.png";
        let changed_sprite="assets/minecraft/textures/gui/sprites/hud/hotbar.png";
        let same_sprite="assets/minecraft/textures/gui/sprites/hud/hotbar_selection.png";
        let old_tex="assets/minecraft/textures/block/old_test.png";
        let new_tex="assets/minecraft/textures/block/new_test.png";
        let item_tex="assets/minecraft/textures/item/test.png";
        let item_model="assets/minecraft/models/item/test.json";
        let item_def="assets/minecraft/items/test.json";
        let custom_model="assets/example/models/block/custom.json";
        let shader="assets/minecraft/shaders/core/test.fsh";
        let include="assets/minecraft/shaders/include/test.glsl";
        let baseline=RgbaImage::from_pixel(256,256,Rgba([1,2,3,255]));
        let mut saved=baseline.clone();saved.put_pixel(0,0,Rgba([40,50,60,77]));
        let atlas_bytes=png(&saved);
        let texture=png(&RgbaImage::from_pixel(2,2,Rgba([21,22,23,255])));
        let item_texture=png(&RgbaImage::from_pixel(2,2,Rgba([31,32,33,255])));
        let item_bytes=serde_json::to_vec(&json!({"parent":"builtin/generated","textures":{"layer0":"item/test"},"custom":42})).unwrap();
        let custom_bytes=serde_json::to_vec(&json!({"textures":{"all":"block/old_test","alias":"#all"},"custom":"block/old_test"})).unwrap();
        let shader_bytes=b"#version 150\n#moj_import <test.glsl>\nvoid main(){}\n";
        let target_shader=b"#version 330 core\n#moj_import <test.glsl>\nvoid main(){}\n";
        let include_bytes=b"float testValue(){return 1.0;}\n";
        prepare_cache(&cache,source,(15,0),&[
            (atlas,png(&baseline)),(old_tex,texture.clone()),(item_tex,item_texture.clone()),
            (item_model,item_bytes.clone()),(shader,shader_bytes.to_vec()),(include,include_bytes.to_vec()),
        ]);
        prepare_cache(&cache,target,(69,0),&[
            (changed_sprite,png(&RgbaImage::from_pixel(182,22,Rgba([4,5,6,255])))),
            (same_sprite,png(&RgbaImage::from_pixel(24,24,Rgba([7,8,9,255])))),
            (new_tex,texture),(item_tex,item_texture),(item_model,item_bytes.clone()),
            (item_def,serde_json::to_vec(&json!({"model":{"type":"minecraft:model","model":"minecraft:item/test"}})).unwrap()),
            (shader,target_shader.to_vec()),(include,include_bytes.to_vec()),
        ]);
        let p=Project::create(t.path().join("source"),"Source".into(),Vanilla::open(&cache,source).unwrap(),(15,0)).unwrap();
        for (name,bytes) in [(atlas,atlas_bytes.as_slice()),(item_model,item_bytes.as_slice()),(custom_model,custom_bytes.as_slice()),(shader,shader_bytes.as_slice())]{
            p.save(name,bytes).unwrap();
        }
        let flag=AtomicBool::new(false);
        let saved_names=p.migration_export_names(&flag).unwrap();
        let stamp=p.migration_stamp(&saved_names,&flag).unwrap();
        let report=run(&p,target,&saved_names,&AtomicUsize::new(0),&flag).unwrap();
        assert_eq!(report.atlas.planned().collect::<Vec<_>>(),vec![(atlas,changed_sprite)]);
        assert_eq!(report.json.planned().collect::<Vec<_>>(),vec![custom_model]);
        assert_eq!(report.item_schema.planned().collect::<Vec<_>>(),vec![(item_model,item_def)]);
        let view=migration_preflight::View::default();
        assert!(view.export_ready(&report.preflight));
        let dest=t.path().join("converted.zip");
        let publish=|path:&Path|migration_preflight::export_combined(&p,target,view.export_request(&report.preflight).unwrap(),&report.atlas,&report.json,&report.item_schema,&report.metadata,Destination::Zip(path.to_owned()),&flag);
        let summary=publish(&dest).unwrap();
        assert_eq!(summary.files,saved_names.len()+2);
        assert_eq!(summary.shader.version_review,1);assert_eq!(summary.shader.missing,0);
        assert_eq!(summary.audit.missing,0);
        summary.verify_disk(&flag).unwrap();
        let mut z=zip::ZipArchive::new(std::fs::File::open(&dest).unwrap()).unwrap();
        let mut actual=BTreeMap::new();
        for i in 0..z.len(){
            let mut entry=z.by_index(i).unwrap();let name=entry.name().to_owned();let mut bytes=Vec::new();entry.read_to_end(&mut bytes).unwrap();
            assert!(actual.insert(name,bytes).is_none());
        }
        drop(z);
        let mut expected=saved_names.clone();expected.insert(changed_sprite.into());expected.insert(item_def.into());
        assert_eq!(actual.keys().cloned().collect::<BTreeSet<_>>(),expected);
        assert_eq!(actual[atlas],atlas_bytes);assert_eq!(actual[item_model],item_bytes);assert_eq!(actual[shader],shader_bytes);
        assert!(!actual.contains_key(same_sprite));
        let sprite=crate::hud_preview::decode(&actual[changed_sprite]).unwrap();
        assert_eq!(sprite.dimensions(),(182,22));assert_eq!(sprite.get_pixel(0,0).0,[40,50,60,77]);
        let model:Value=serde_json::from_slice(&actual[custom_model]).unwrap();
        assert_eq!(model["textures"]["all"],"block/new_test");assert_eq!(model["textures"]["alias"],"#all");assert_eq!(model["custom"],"block/old_test");
        let definition:Value=serde_json::from_slice(&actual[item_def]).unwrap();
        assert_eq!(definition["model"]["model"],"minecraft:item/test");
        let metadata:Value=serde_json::from_slice(&actual["pack.mcmeta"]).unwrap();
        assert_eq!(core::declared_pack_support(&metadata,Some((69,0))).unwrap(),core::DeclaredSupport::Included);
        let imported=Project::create(t.path().join("imported"),"Imported".into(),Vanilla::open(&cache,target).unwrap(),(69,0)).unwrap();
        imported.import_zip(&dest).unwrap();
        for (name,bytes) in &actual{assert_eq!(&std::fs::read(imported.pack().join(name)).unwrap(),bytes);}
        let report_path=t.path().join("report.json");summary.save_report(&p,&report_path).unwrap();
        let data:Value=serde_json::from_slice(&std::fs::read(report_path).unwrap()).unwrap();
        assert_eq!(data["shader"]["version_review"],1);
        assert_eq!(p.migration_stamp(&saved_names,&flag).unwrap(),stamp);
        let before=std::fs::read(&dest).unwrap();assert!(publish(&dest).is_err());assert_eq!(std::fs::read(&dest).unwrap(),before);
        p.save(custom_model,b"{}").unwrap();
        let stale=t.path().join("stale.zip");assert!(publish(&stale).is_err());assert!(!stale.exists());
        assert_eq!(std::fs::read(&dest).unwrap(),before);
    }
    #[test]fn classifies_paths_and_marks_overrides(){
        let a=names(&["old","same","changed","unknown"]);let b=names(&["new","same","changed","unknown"]);let o=names(&["custom","old","new"]);
        let (rows,counts)=compare(&a,&b,&o,|right,n|{
            if n.ends_with("unknown"){bail!("missing bytes");}
            Ok((1,if n.ends_with("changed")&&right{"different"}else{"same"}.into()))
        },&AtomicUsize::new(0),&AtomicBool::new(false)).unwrap();
        assert_eq!(counts,[1,1,1,1,1,1]);assert_eq!(rows.iter().filter(|r|r.modified).count(),3);
        assert!(rows.iter().find(|r|r.change==Change::Unknown).unwrap().reason.is_some());
    }
    fn rename_row(path:&str,change:Change)->Row{Row{name:path.into(),change,modified:false,source:change==Change::Removed,reason:None}}
    #[test]fn unique_and_ambiguous_exact_candidates(){
        let a="assets/minecraft/textures/block/old.png";let b="assets/minecraft/textures/block/new.png";let c="assets/minecraft/textures/block/other.png";
        let mut rows=vec![rename_row(a,Change::Removed),rename_row(b,Change::Added)];
        let overrides=BTreeSet::from([b.to_owned()]);
        let r=infer(&rows,&overrides,|_,_|Ok((1,"hash".into())),&AtomicBool::new(false)).unwrap();
        assert!(r.by_source[a].unique);assert!(r.by_source[a].candidates[0].occupied);
        rows.push(rename_row(c,Change::Added));
        let r=infer(&rows,&overrides,|_,_|Ok((1,"hash".into())),&AtomicBool::new(false)).unwrap();
        assert!(!r.by_source[a].unique);assert_eq!(r.by_source[a].total,2);
        rows.pop();rows.push(rename_row(c,Change::Removed));
        let r=infer(&rows,&overrides,|_,_|Ok((1,"hash".into())),&AtomicBool::new(false)).unwrap();
        assert!(!r.by_source[a].unique);
    }
    #[test]fn path_rule_and_unknown_never_confirmed(){
        let a="assets/minecraft/textures/blocks/a.png";let b="assets/minecraft/textures/block/a.png";
        let rows=vec![rename_row(a,Change::Removed),rename_row(b,Change::Added)];
        let r=infer(&rows,&BTreeSet::new(),|_,_|bail!("unavailable"),&AtomicBool::new(false)).unwrap();
        assert_eq!(r.unknown,2);assert!(!r.by_source[a].unique);assert_eq!(r.by_source[a].candidates[0].evidence,Evidence::DirectoryPattern);
        assert!(infer(&rows,&BTreeSet::new(),|_,_|bail!("unexpected"),&AtomicBool::new(true)).is_err());
    }
    #[test]fn candidate_cap_and_namespace_isolation(){
        let a="assets/minecraft/textures/block/old.png";let mut rows=vec![rename_row(a,Change::Removed)];
        for i in 0..12{rows.push(rename_row(&format!("assets/minecraft/textures/block/{i}.png"),Change::Added));}
        rows.push(rename_row("assets/mod/textures/block/old.png",Change::Added));
        let r=infer(&rows,&BTreeSet::new(),|_,_|Ok((1,"hash".into())),&AtomicBool::new(false)).unwrap();
        assert_eq!(r.by_source[a].total,12);assert_eq!(r.by_source[a].candidates.len(),MAX_CANDIDATES);
    }
    #[test]fn cancels_and_rejects_unprepared_catalog(){
        let a=names(&["same"]);let empty=BTreeSet::new();
        assert!(compare(&a,&empty,&empty,|_,_|bail!("unexpected"),&AtomicUsize::new(0),&AtomicBool::new(false)).is_err());
        assert!(compare(&a,&a,&empty,|_,_|bail!("unexpected"),&AtomicUsize::new(0),&AtomicBool::new(true)).is_err());
    }
}
