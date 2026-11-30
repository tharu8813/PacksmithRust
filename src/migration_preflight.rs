//! Read-only, conservative combined preflight. A plan is not authorization to write.
use crate::{atlas_migration,json_migration,item_schema_migration,pack_format_migration};
use anyhow::{bail,Result,Context};
use serde::{Deserialize,Serialize};
use sha1::{Digest,Sha1};
use std::{io::{Read,Write},path::Path};
use eframe::egui::{self,Ui,Color32};
use std::{collections::{BTreeMap,BTreeSet},sync::atomic::{AtomicBool,Ordering}};
const MAX_PATHS:usize=200_000;
const MAX_ISSUES:usize=512;
const PAGE:usize=64;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Status{Keep,Proposed,Review,Blocked}
impl Status{
    const ALL:[Self;4]=[Self::Keep,Self::Proposed,Self::Review,Self::Blocked];
    fn label(self)->&'static str{match self{Self::Keep=>"유지 후보",Self::Proposed=>"변환안",Self::Review=>"수동 검토",Self::Blocked=>"충돌/차단"}}
    fn index(self)->usize{match self{Self::Keep=>0,Self::Proposed=>1,Self::Review=>2,Self::Blocked=>3}}
}
#[derive(Clone,Debug)]
struct Output{path:String,source:String,kind:&'static str}
struct Row{path:String,status:Status,detail:String}
struct Group{source:String,label:&'static str,outputs:Vec<Output>,required:bool}
struct Inputs{overrides:BTreeSet<String>,source:BTreeSet<String>,target:BTreeSet<String>,changed:BTreeSet<String>,unknown:BTreeSet<String>,groups:Vec<Group>,metadata_ok:bool}
#[derive(Default)]
pub(crate) struct Plan{rows:Vec<Row>,counts:[usize;4],issues:Vec<String>,omitted:usize,outputs:usize,metadata_ok:bool,inputs:Option<Inputs>,snapshot:Option<String>,source_stamp:Option<String>}
fn note(p:&mut Plan,s:String){if p.issues.len()<MAX_ISSUES{p.issues.push(s.chars().take(1024).collect());}else{p.omitted+=1;}}
fn add(p:&mut Plan,path:String,status:Status,detail:impl Into<String>){
    p.counts[status.index()]+=1;p.rows.push(Row{path,status,detail:detail.into()});
}
fn ancestor_conflict(paths:&BTreeMap<String,BTreeSet<String>>,name:&str)->bool{
    let mut cursor=name;
    while let Some((parent,_))=cursor.rsplit_once('/'){
        if paths.contains_key(parent){return true;}cursor=parent;
    }
    let child=format!("{name}/");
    paths.range(child.clone()..).next().is_some_and(|(n,_)|n.starts_with(&child))
}
fn build(overrides:&BTreeSet<String>,source:&BTreeSet<String>,target:&BTreeSet<String>,changed:&BTreeSet<String>,unknown:&BTreeSet<String>,outputs:&[Output],metadata_ok:bool,cancel:&AtomicBool)->Result<Plan>{
    if overrides.len()>MAX_PATHS||outputs.len()>MAX_PATHS{bail!("Preflight path limit exceeded");}
    let mut p=Plan{outputs:outputs.len(),metadata_ok,..Default::default()};
    let mut paths:BTreeMap<String,BTreeSet<String>>=BTreeMap::new();
    let mut by_output:BTreeMap<String,Vec<&Output>>=BTreeMap::new();
    let mut by_source:BTreeMap<&str,Vec<&Output>>=BTreeMap::new();
    for n in overrides{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        crate::core::safe_path(n)?;paths.entry(n.to_ascii_lowercase()).or_default().insert(n.clone());
    }
    for o in outputs{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        crate::core::safe_path(&o.path)?;
        paths.entry(o.path.to_ascii_lowercase()).or_default().insert(o.path.clone());
        by_output.entry(o.path.to_ascii_lowercase()).or_default().push(o);
        by_source.entry(o.source.as_str()).or_default().push(o);
    }
    let conflicts:BTreeSet<_>=paths.iter().filter(|(name,variants)|variants.len()>1||ancestor_conflict(&paths,name)||by_output.get(*name).is_some_and(|v|v.len()>1||v.iter().any(|o|overrides.contains(&o.path)&&o.path!=o.source))).map(|(n,_)|n.clone()).collect();
    for n in &conflicts{
        note(&mut p,format!("{n}: 대소문자/상하위 경로 또는 여러 변환안 출력 충돌"));
    }
    for n in overrides{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        let key=n.to_ascii_lowercase();
        let proposals=by_source.get(n.as_str());
        let conflict=conflicts.contains(&key)||proposals.is_some_and(|v|v.iter().any(|o|conflicts.contains(&o.path.to_ascii_lowercase())));
        let (status,detail)=if conflict{(Status::Blocked,"경로 또는 변환안 충돌")}
        else if n=="pack.mcmeta"{if metadata_ok{(Status::Proposed,"대상 단일 포맷 변환안")}else{(Status::Blocked,"메타데이터 변환 불가")}}
        else if !n.starts_with("assets/"){(Status::Review,"팩 루트/별도 데이터: 의미 검토 필요")}
        else if !n.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b"_./-".contains(&b)){(Status::Blocked,"유효하지 않은 리소스 ID")}
        else if source.contains(n)&&!target.contains(n){
            // Even if some atlas crops are available, never infer the entire source can be removed.
            (Status::Review,if proposals.is_some(){"대상 경로 없음 · 일부 변환안 존재, 원본 처리 검토"}else{"대상 경로 없음 · 이동/제거 검토"})
        }else if proposals.is_some(){(Status::Proposed,"개별 변환안 존재 · 선택 및 의존성 검토 필요")}
        else if unknown.contains(n){(Status::Review,"바닐라 내용 비교 불가")}
        else if changed.contains(n){(Status::Review,"대상 바닐라 내용 변경 · 수정본 호환성 검토")}
        else if !target.contains(n){(Status::Review,"사용자 정의 리소스 · 참조/동작 검토")}
        else{(Status::Keep,"대상 경로 존재 · 그대로 유지 후보, 의미 검증 아님")};
        add(&mut p,n.clone(),status,detail);
    }
    for o in outputs{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        if overrides.contains(&o.path){
            // A replacement of its own source is intended; replacing some other override is not.
            if o.path!=o.source{add(&mut p,o.path.clone(),Status::Blocked,format!("{}: 다른 원본의 기존 수정본과 충돌 ({})",o.kind,o.source));}
            continue;
        }
        let status=if conflicts.contains(&o.path.to_ascii_lowercase())||by_source.get(o.source.as_str()).is_some_and(|v|v.iter().any(|x|conflicts.contains(&x.path.to_ascii_lowercase()))){Status::Blocked}else{Status::Proposed};
        add(&mut p,o.path.clone(),status,format!("{} · 원본 {}",o.kind,o.source));
    }
    if !overrides.contains("pack.mcmeta"){add(&mut p,"pack.mcmeta".into(),Status::Blocked,"원본 메타데이터 없음");}
    if !metadata_ok{note(&mut p,"유효한 대상 pack.mcmeta 변환안이 없습니다.".into());}
    p.rows.sort_by(|a,b|a.path.cmp(&b.path).then(a.status.index().cmp(&b.status.index())));
    Ok(p)
}
fn groups(outputs:&[Output])->Vec<Group>{
    // Item model and definition are indivisible; individual GUI crops are independent.
    let mut result:Vec<Group>=vec![];
    let mut pairs:BTreeMap<String,usize>=BTreeMap::new();
    for o in outputs{
        let pair=matches!(o.kind,"아이템 모델"|"아이템 정의");
        if pair{
            if let Some(&i)=pairs.get(&o.source){result[i].outputs.push(o.clone());continue;}
            pairs.insert(o.source.clone(),result.len());
        }
        result.push(Group{source:o.source.clone(),label:if pair{"아이템 모델/정의 쌍"}else{o.kind},outputs:vec![o.clone()],required:o.path=="pack.mcmeta"});
    }
    result
}
const MAX_MAPS:usize=256;
const PLAN_LIMIT:u64=256*1024;
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Mapping{source:String,target:String}
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved{version:u32,snapshot:String,excluded:BTreeSet<usize>,mappings:Vec<Mapping>}
fn asset_identity(n:&str)->Option<(&str,&str,&str)>{
    crate::core::safe_path(n).ok()?;
    if !n.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b"_./-".contains(&b)){return None;}
    let (ns,rest)=n.strip_prefix("assets/")?.split_once('/')?;
    let (kind,tail)=rest.split_once('/')?;
    let ext=if kind=="textures"&&tail.ends_with(".png"){"png"}else if kind=="sounds"&&tail.ends_with(".ogg"){"ogg"}else{return None;};
    Some((ns,kind,ext))
}
fn validate_maps(input:&Inputs,maps:&[Mapping])->Result<Vec<Output>>{
    if maps.len()>MAX_MAPS{bail!("Mapping limit exceeded");}
    let mut seen=BTreeSet::new();let mut targets=BTreeSet::new();let mut out=vec![];
    for m in maps{
        let a=asset_identity(&m.source).context("Source must be a valid PNG/OGG asset path")?;
        let b=asset_identity(&m.target).context("Target must be a valid PNG/OGG asset path")?;
        if a!=b||m.source==m.target||!input.overrides.contains(&m.source)||!input.target.contains(&m.target)||input.overrides.contains(&m.target){
            bail!("Mapping requires a saved source, same namespace/type, and unoccupied target vanilla path");
        }
        if input.overrides.contains(&format!("{}.mcmeta",m.source))||input.overrides.contains(&format!("{}.mcmeta",m.target))||input.source.contains(&format!("{}.mcmeta",m.source))||input.target.contains(&format!("{}.mcmeta",m.target)){
            bail!("Metadata sidecar requires manual conversion");
        }
        if !seen.insert(&m.source)||!targets.insert(&m.target){bail!("Duplicate source or destination");}
        out.push(Output{path:m.target.clone(),source:m.source.clone(),kind:"직접 복사 매핑"});
    }
    Ok(out)
}
impl Plan{
    // Candidate discovery is a hint, never permission to write or skip validation.
    pub(crate) fn can_offer_candidate(&self,source:&str,target:&str)->bool{
        self.inputs.as_ref().is_some_and(|input|
            input.source.contains(source)&&!input.target.contains(source)&&!input.source.contains(target)
            &&validate_maps(input,&[Mapping{source:source.into(),target:target.into()}]).is_ok())
    }
    pub(crate) fn bind_snapshot(&mut self,source:&str,target:&str,stamp:Option<&str>){
        let (Some(stamp),Some(input))=(stamp,self.inputs.as_ref())else{return;};
        let mut h=Sha1::new();
        let mut put=|s:&str|{h.update((s.len()as u64).to_le_bytes());h.update(s.as_bytes());};
        put("packsmith-migration-plan-v1");put(source);put(target);put(stamp);
        for n in &input.target{put("target");put(n);}
        for g in &input.groups{put("group");put(&g.source);put(g.label);for o in &g.outputs{put(&o.path);put(o.kind);}}
        self.snapshot=Some(format!("{:x}",h.finalize()));self.source_stamp=Some(stamp.into());
    }
}
fn save_plan(path:&Path,snapshot:&str,excluded:&BTreeSet<usize>,mappings:&[Mapping])->Result<()>{
    let b=serde_json::to_vec_pretty(&Saved{version:1,snapshot:snapshot.into(),excluded:excluded.clone(),mappings:mappings.to_vec()})?;
    if b.len()as u64>PLAN_LIMIT{bail!("Plan size limit");}
    let parent=path.parent().filter(|p|!p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut tmp=tempfile::NamedTempFile::new_in(parent)?;tmp.write_all(&b)?;tmp.as_file().sync_all()?;tmp.persist_noclobber(path)?;Ok(())
}
fn load_plan(path:&Path,snapshot:&str,input:&Inputs)->Result<(Saved,Plan)>{
    let f=std::fs::File::open(path)?;let meta=f.metadata()?;
    if !meta.is_file()||meta.len()>PLAN_LIMIT{bail!("Plan size limit");}
    let mut b=vec![];f.take(PLAN_LIMIT+1).read_to_end(&mut b)?;
    if b.len()as u64>PLAN_LIMIT{bail!("Plan size limit");}
    let saved:Saved=serde_json::from_slice(&b)?;
    if saved.version!=1||saved.snapshot!=snapshot{bail!("Plan snapshot differs; run comparison and review again");}
    let p=evaluate_maps(input,&saved.excluded,&saved.mappings)?;Ok((saved,p))
}
fn evaluate_maps(input:&Inputs,excluded:&BTreeSet<usize>,mappings:&[Mapping])->Result<Plan>{
    if excluded.iter().any(|&i|i>=input.groups.len()||input.groups[i].required){bail!("Invalid exclusion");}
    let mut outputs:Vec<_>=input.groups.iter().enumerate().filter(|(i,_)|!excluded.contains(i)).flat_map(|(_,g)|g.outputs.iter().cloned()).collect();
    outputs.extend(validate_maps(input,mappings)?);
    build(&input.overrides,&input.source,&input.target,&input.changed,&input.unknown,&outputs,input.metadata_ok,&AtomicBool::new(false))
}
#[derive(Serialize)]
struct ReviewRow{path:String,detail:String}
pub(crate) struct ExportRequest{names:BTreeSet<String>,outputs:Vec<Output>,stamp:String,target:BTreeSet<String>,review_count:usize,review_rows:Vec<ReviewRow>}
fn export_request(p:&Plan,excluded:&BTreeSet<usize>,mappings:&[Mapping])->Result<ExportRequest>{
    let input=p.inputs.as_ref().context("Missing comparison inputs")?;
    let stamp=p.source_stamp.clone().context("Run a fresh comparison with a valid saved-pack fingerprint")?;
    let checked=evaluate_maps(input,excluded,mappings)?;
    if !checked.metadata_ok||checked.counts[Status::Blocked.index()]>0{bail!("Resolve blocked migration rows first");}
    let mut outputs:Vec<_>=input.groups.iter().enumerate().filter(|(i,_)|!excluded.contains(i)).flat_map(|(_,g)|g.outputs.iter().cloned()).collect();
    outputs.extend(validate_maps(input,mappings)?);
    if !outputs.iter().any(|o|o.path=="pack.mcmeta"&&o.source=="pack.mcmeta"&&o.kind=="팩 메타데이터"){bail!("Missing mandatory metadata output");}
    if outputs.iter().any(|o|!input.overrides.contains(&o.source)){bail!("Missing saved output source");}
    if input.overrides.len().saturating_add(outputs.len())>MAX_PATHS{bail!("Combined export path limit");}
    let review_count=checked.counts[Status::Review.index()];
    let review_rows=checked.rows.iter().filter(|r|r.status==Status::Review).take(MAX_ISSUES).map(|r|ReviewRow{path:r.path.clone(),detail:r.detail.clone()}).collect();
    Ok(ExportRequest{names:input.overrides.clone(),outputs,stamp,target:input.target.clone(),review_count,review_rows})
}
const EXPORT_FILE_LIMIT:u64=64*1024*1024;
const EXPORT_TOTAL_LIMIT:u64=768*1024*1024;
fn check_entry(name:&str,bytes:&[u8],total:&mut u64)->Result<()>{
    crate::core::safe_path(name)?;
    if bytes.len()as u64>EXPORT_FILE_LIMIT{bail!("Combined export file limit: {name}");}
    *total=total.checked_add(bytes.len()as u64).context("Export size overflow")?;
    if *total>EXPORT_TOTAL_LIMIT{bail!("Combined export size limit");}
    Ok(())
}
fn write_entry<W:Write+std::io::Seek>(zip:&mut zip::ZipWriter<W>,name:&str,bytes:&[u8],total:&mut u64)->Result<()>{
    check_entry(name,bytes,total)?;
    zip.start_file(name,zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored))?;
    zip.write_all(bytes)?;Ok(())
}
#[derive(Clone)]
pub(crate) enum Destination{
    Zip(std::path::PathBuf),
    Project{parent:std::path::PathBuf,name:String},
    GameTest{parent:std::path::PathBuf,name:String},
    GameRefresh{previous:std::sync::Arc<ExportSummary>},
}
impl Destination{
    pub(crate) fn is_project(&self)->bool{matches!(self,Self::Project{..})}
    pub(crate) fn is_game_test(&self)->bool{matches!(self,Self::GameTest{..}|Self::GameRefresh{..})}
    pub(crate) fn valid_name(name:&str)->bool{
        !name.is_empty()&&name.trim()==name&&name.len()<=120&&!name.contains('/')&&crate::core::safe_path(name).is_ok()
    }
    fn path(&self)->Result<std::path::PathBuf>{
        match self{
            Self::Zip(path)=>Ok(path.clone()),
            Self::GameRefresh{previous}=>Ok(previous.path.clone()),
            Self::Project{parent,name}|Self::GameTest{parent,name}=>{
                if !Self::valid_name(name){bail!("Invalid new project folder name");}
                Ok(parent.join(name))
            }
        }
    }
}
enum Stage{Zip(tempfile::NamedTempFile),Project(tempfile::TempDir)}
enum Sink<'a>{Zip(zip::ZipWriter<&'a mut std::fs::File>),Project(&'a Path)}
fn write_project_entry(root:&Path,name:&str,bytes:&[u8],total:&mut u64)->Result<()>{
    check_entry(name,bytes,total)?;
    let path=root.join(crate::core::safe_path(name)?);
    std::fs::create_dir_all(path.parent().context("Missing resource parent")?)?;
    let mut file=std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;Ok(())
}
impl Stage{
    fn new(parent:&Path,project:bool)->Result<Self>{
        if project{
            let dir=tempfile::Builder::new().prefix(".packsmith-migration-").tempdir_in(parent)?;
            std::fs::create_dir(dir.path().join("pack"))?;
            Ok(Self::Project(dir))
        }else{Ok(Self::Zip(tempfile::NamedTempFile::new_in(parent)?))}
    }
    fn sink(&mut self)->Sink<'_>{
        match self{
            Self::Zip(file)=>Sink::Zip(zip::ZipWriter::new(file.as_file_mut())),
            Self::Project(dir)=>Sink::Project(dir.path()),
        }
    }
    fn verify(&self,diff:&crate::migration_output_diff::Diff,cancel:&AtomicBool)->Result<Option<crate::migration_output_diff::ArchiveStamp>>{
        match self{
            Self::Zip(file)=>{diff.verify_staged_zip(file.reopen()?,cancel)?;Ok(Some(crate::migration_output_diff::ArchiveStamp::read(file.path(),cancel)?))}
            Self::Project(dir)=>{diff.verify_tree(&dir.path().join("pack"),cancel)?;Ok(None)}
        }
    }
    fn publish(self,destination:&Path,target:&str,name:Option<&str>,cancel:&AtomicBool)->Result<()>{
        match self{
            Self::Zip(file)=>{
                file.as_file().sync_all()?;
                if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
                file.persist_noclobber(destination)?;Ok(())
            }
            Self::Project(dir)=>publish_project(&dir,destination,target,name.context("Missing project name")?,cancel),
        }
    }
}
impl Sink<'_>{
    fn write(&mut self,name:&str,bytes:&[u8],total:&mut u64)->Result<()>{
        match self{
            Self::Zip(zip)=>write_entry(zip,name,bytes,total),
            Self::Project(dir)=>write_project_entry(&dir.join("pack"),name,bytes,total),
        }
    }
    fn finish(self)->Result<()>{
        if let Self::Zip(mut zip)=self{zip.finish()?;}
        Ok(())
    }
}
// Reserve the final name with create_dir (never replace an existing directory).
// Only then move the fully staged pack and publish the project manifest last.
// A publication I/O failure may leave an incomplete folder for manual recovery;
// never recursively delete a public destination or another process's files.
fn publish_project(stage:&tempfile::TempDir,destination:&Path,target:&str,name:&str,cancel:&AtomicBool)->Result<()>{
    let meta=crate::core::ProjectMeta{name:name.into(),version:target.into()};
    let mut manifest=tempfile::NamedTempFile::new_in(stage.path())?;
    manifest.write_all(&serde_json::to_vec_pretty(&meta)?)?;
    manifest.as_file().sync_all()?;
    if !stage.path().join("pack/pack.mcmeta").is_file(){bail!("Missing staged pack metadata");}
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    std::fs::create_dir(destination).context("New project folder already exists or cannot be reserved")?;
    if let Err(e)=std::fs::rename(stage.path().join("pack"),destination.join("pack")){
        let _=std::fs::remove_dir(destination);
        return Err(e).context("Could not publish staged pack");
    }
    manifest.persist_noclobber(destination.join(".packsmith.json")).with_context(||format!("Pack retained in incomplete project at {}; project manifest could not be published",destination.display()))?;
    Ok(())
}
const AUDIT_DOC_LIMIT:usize=20_000;
const AUDIT_FILE_LIMIT:usize=2*1024*1024;
const AUDIT_BYTE_LIMIT:usize=64*1024*1024;
const AUDIT_EDGE_LIMIT:usize=200_000;
const AUDIT_ISSUE_LIMIT:usize=256;
const ALIAS_FIELD_LIMIT:usize=100_000;
const ALIAS_WORK_LIMIT:usize=1_000_000;
const ALIAS_DEPTH:usize=128;
#[derive(Default)]
struct AliasModel{
    parent:Option<String>,textures:BTreeMap<String,String>,faces:Option<BTreeSet<String>>,incomplete:bool,
}
fn model_path(name:&str)->bool{
    name.strip_prefix("assets/").and_then(|n|n.split_once('/')).is_some_and(|(_,tail)|tail.starts_with("models/")&&tail.ends_with(".json"))
}
fn alias_field_budget(fields:&mut usize,key:&str,value:&str)->bool{
    if *fields>=ALIAS_FIELD_LIMIT||key.len()>1024||value.len()>1024{return false;}
    *fields+=1;true
}
fn alias_model(value:&serde_json::Value,fields:&mut usize)->AliasModel{
    let mut m=AliasModel::default();
    if let Some(parent)=value.get("parent"){
        match parent.as_str(){
            Some(id) if id=="builtin/generated"||id=="builtin/entity"||id=="minecraft:builtin/generated"||id=="minecraft:builtin/entity"=>{},
            Some(id)=>{m.parent=crate::references::target(id,"models","json");if m.parent.is_none(){m.incomplete=true;}},
            None=>m.incomplete=true,
        }
    }
    if let Some(textures)=value.get("textures"){
        if let Some(map)=textures.as_object(){
            for (key,v) in map{
                let Some(s)=v.as_str()else{m.incomplete=true;continue;};
                if !alias_field_budget(fields,key,s){m.incomplete=true;break;}
                m.textures.insert(key.clone(),s.into());
            }
        }else{m.incomplete=true;}
    }
    if let Some(elements)=value.get("elements"){
        if let Some(elements)=elements.as_array(){
            if !elements.is_empty(){
                let mut aliases=BTreeSet::new();
                'faces: for e in elements{
                    let Some(faces)=e["faces"].as_object()else{m.incomplete=true;continue;};
                    for face in faces.values(){
                        let Some(s)=face["texture"].as_str()else{m.incomplete=true;continue;};
                        if let Some(key)=s.strip_prefix('#'){
                            if !alias_field_budget(fields,key,""){m.incomplete=true;break 'faces;}
                            aliases.insert(key.into());
                        }
                    }
                }
                m.faces=Some(aliases);
            }
        }else{m.incomplete=true;}
    }
    m
}
#[derive(Default)]
pub(crate) struct ReferenceAudit{
    pub checked:usize,pub edges:usize,pub missing:usize,pub invalid:usize,
    pub skipped:usize,pub truncated:usize,pub omitted:usize,pub issues:Vec<String>,
    pub vanilla_checked:usize,pub vanilla_unreadable:usize,pub deferred:usize,pub parent_cycles:usize,
    pub alias_contexts:usize,pub alias_missing:usize,pub alias_cycles:usize,pub alias_incomplete:usize,
    read:usize,pending:BTreeSet<String>,parents:BTreeMap<String,String>,
    alias_models:BTreeMap<String,AliasModel>,alias_roots:BTreeSet<String>,alias_fields:usize,
}
impl ReferenceAudit{
    fn note(&mut self,msg:String){
        if self.issues.len()<AUDIT_ISSUE_LIMIT{self.issues.push(msg.chars().take(2048).collect());}else{self.omitted+=1;}
    }
    fn inspect(&mut self,name:&str,bytes:&[u8],known:&BTreeSet<String>,cancel:&AtomicBool)->Result<()>{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        if !crate::references::supported(name){return Ok(());}
        if self.checked>=AUDIT_DOC_LIMIT||bytes.len()>AUDIT_FILE_LIMIT||self.read.saturating_add(bytes.len())>AUDIT_BYTE_LIMIT||self.edges>=AUDIT_EDGE_LIMIT{
            self.skipped+=1;self.note(format!("{name}: 참조 검사 한도 초과"));return Ok(());
        }
        self.checked+=1;self.read+=bytes.len();
        let value=match serde_json::from_slice::<serde_json::Value>(bytes.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(bytes)){
            Ok(v) if v.is_object()=>v,
            _=>{self.invalid+=1;self.note(format!("{name}: JSON 객체 읽기 실패"));return Ok(());}
        };
        if model_path(name){self.alias_models.insert(name.into(),alias_model(&value,&mut self.alias_fields));}
        let links=crate::references::direct(name,&value);
        for link in links{
            if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
            if self.edges>=AUDIT_EDGE_LIMIT{
                self.truncated+=1;self.note(format!("{name}: 일부 참조 검사 생략"));break;
            }
            self.edges+=1;
            if link.role=="부모 모델"{self.parents.insert(name.into(),link.target.clone());}
            else if model_path(&link.target)&&known.contains(&link.target)&&!self.alias_roots.contains(&link.target){
                if self.alias_roots.len()<AUDIT_DOC_LIMIT{self.alias_roots.insert(link.target.clone());}
                else{self.alias_incomplete+=1;self.note("텍스처 별칭 참조 대상 한도 초과".into());}
            }
            if !known.contains(&link.target){
                self.missing+=1;self.note(format!("{name}: {} → {} · 최종 팩/대상 바닐라에 경로 없음",link.role,link.target));
            }else if crate::references::supported(&link.target)&&!self.pending.contains(&link.target){
                if self.pending.len()<AUDIT_DOC_LIMIT{self.pending.insert(link.target);}
                else{self.deferred+=1;}
            }
        }
        Ok(())
    }
    // Pack JSON has already been inspected from its exact final bytes. Never fall
    // back to vanilla when an override was invalid or skipped.
    fn follow_vanilla(&mut self,pack:&BTreeSet<String>,known:&BTreeSet<String>,cancel:&AtomicBool,mut load:impl FnMut(&str,usize)->Result<Vec<u8>>)->Result<()>{
        let mut seen=BTreeSet::new();
        while let Some(name)=self.pending.pop_first(){
            if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
            if pack.contains(&name)||seen.contains(&name){continue;}
            if seen.len()>=AUDIT_DOC_LIMIT||self.checked>=AUDIT_DOC_LIMIT||self.edges>=AUDIT_EDGE_LIMIT||self.read>=AUDIT_BYTE_LIMIT{
                self.deferred+=1+self.pending.iter().filter(|n|!pack.contains(*n)&&!seen.contains(*n)).count();
                self.pending.clear();break;
            }
            seen.insert(name.clone());
            let limit=AUDIT_FILE_LIMIT.min(AUDIT_BYTE_LIMIT-self.read);
            match load(&name,limit){
                Ok(bytes)=>{self.vanilla_checked+=1;self.inspect(&name,&bytes,known,cancel)?;}
                Err(e)=>{self.vanilla_unreadable+=1;self.note(format!("{name}: 대상 바닐라 로컬 JSON 읽기 실패 · {e:#}"));}
            }
        }
        if self.deferred>0{self.note("간접 참조 검사 한도로 일부 경로가 생략됨".into());}
        Ok(())
    }
    // Evaluate aliases in each effective child context. Parent templates can
    // intentionally omit keys supplied by children, so unbound keys are review hints.
    fn check_aliases(&mut self,pack:&BTreeSet<String>,cancel:&AtomicBool)->Result<()>{
        let models=std::mem::take(&mut self.alias_models);
        let mut roots=std::mem::take(&mut self.alias_roots);
        roots.extend(pack.iter().filter(|n|model_path(n)).cloned());
        let mut work=0usize;
        for (i,root) in roots.iter().enumerate(){
            if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
            if work>=ALIAS_WORK_LIMIT||i>=AUDIT_DOC_LIMIT{
                self.alias_incomplete+=roots.len()-i;self.note("텍스처 별칭 검사 작업 한도 초과".into());break;
            }
            self.alias_contexts+=1;
            let mut current=root.as_str();let mut chain=BTreeSet::new();let mut effective=BTreeMap::<&str,&str>::new();let mut faces=None;
            let mut complete=true;
            loop{
                if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
                if chain.len()>=ALIAS_DEPTH||work>=ALIAS_WORK_LIMIT||!chain.insert(current){complete=false;break;}
                work+=1;
                let Some(m)=models.get(current)else{complete=false;break;};
                if m.incomplete{complete=false;break;}
                if faces.is_none(){faces=m.faces.as_ref();}
                for (k,v) in &m.textures{
                    if work>=ALIAS_WORK_LIMIT{complete=false;break;}
                    work+=1;effective.entry(k.as_str()).or_insert(v.as_str());
                }
                if !complete{break;}
                let Some(parent)=&m.parent else{break;};current=parent;
            }
            if !complete{
                self.alias_incomplete+=1;self.note(format!("{root}: 부모/텍스처 정보 불완전 · 별칭 검사 생략"));continue;
            }
            let mut starts=BTreeSet::<&str>::new();
            for (k,v) in &effective{if v.starts_with('#'){starts.insert(*k);}}
            if let Some(faces)=faces{starts.extend(faces.iter().map(String::as_str));}
            let mut done=BTreeSet::<&str>::new();
            let mut missing=BTreeSet::<&str>::new();
            let mut exhausted=false;
            for start in starts{
                let mut key=start;let mut seen=BTreeSet::<&str>::new();
                loop{
                    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
                    if work>=ALIAS_WORK_LIMIT{exhausted=true;break;}
                    work+=1;
                    if done.contains(key){break;}
                    if !seen.insert(key){
                        self.alias_cycles+=1;self.note(format!("{root}: 텍스처 별칭 순환 · #{key}"));break;
                    }
                    let Some(value)=effective.get(key)else{
                        if missing.insert(key){self.alias_missing+=1;self.note(format!("{root}: #{key} 미정의 · 부모 템플릿은 자식에서 제공할 수 있음"));}
                        break;
                    };
                    if let Some(next)=value.strip_prefix('#'){key=next;}else{break;}
                }
                done.extend(seen);
                if exhausted{break;}
            }
            if exhausted{self.alias_incomplete+=1;self.note(format!("{root}: 별칭 해석 작업 한도 초과"));}
        }
        Ok(())
    }
    // Minecraft model inheritance has at most one parent per model. Use an
    // iterative walk, not recursion, and do not flag legacy override self-links.
    fn check_parent_cycles(&mut self,cancel:&AtomicBool)->Result<()>{
        let parents=std::mem::take(&mut self.parents);
        let mut done=BTreeSet::<&str>::new();
        for root in parents.keys(){
            if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
            let mut positions=BTreeMap::<&str,usize>::new();let mut chain=Vec::<&str>::new();let mut current=root.as_str();
            loop{
                if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
                if done.contains(current){break;}
                if let Some(&start)=positions.get(current){
                    self.parent_cycles+=1;
                    let cycle=&chain[start..];let mut sample=cycle.iter().take(4).copied().collect::<Vec<_>>().join(" → ");
                    if cycle.len()>4{sample.push_str(" → …");}
                    self.note(format!("부모 모델 순환 참조 ({}개 모델): {sample} → {current}",cycle.len()));
                    break;
                }
                let Some(next)=parents.get(current)else{break;};
                positions.insert(current,chain.len());chain.push(current);current=next.as_str();
            }
            done.extend(chain);
        }
        Ok(())
    }
}
pub(crate) struct ExportSummary{
    pub backup:Option<std::path::PathBuf>,
    pub files:usize,pub path:std::path::PathBuf,pub project:bool,pub game_test:bool,pub audit:ReferenceAudit,pub sound:crate::migration_sound_audit::Audit,pub shader:crate::migration_shader_audit::Audit,
    pub diff:crate::migration_output_diff::Diff,archive_stamp:Option<crate::migration_output_diff::ArchiveStamp>,pub review_count:usize,review_rows:Vec<ReviewRow>,source_version:String,pub target_version:String,source_stamp:String,
}
impl ExportSummary{
    pub(crate) fn verify_disk(&self,cancel:&AtomicBool)->Result<()>{
        if let Some(stamp)=self.archive_stamp{return stamp.verify(&self.path,cancel);}
        let pack=if self.game_test{
            crate::core::joined(&self.path,&format!("resourcepacks/{}",crate::migration_game_test::PACK_NAME))?
        }else{crate::core::joined(&self.path,"pack")?};
        self.diff.verify_tree(&pack,cancel)
    }
    pub(crate) fn save_report(&self,p:&crate::core::Project,path:&Path)->Result<()>{
        let parent=path.parent().filter(|p|!p.as_os_str().is_empty()).unwrap_or(Path::new(".")).canonicalize()?;
        if parent.starts_with(p.dir.canonicalize()?){bail!("Choose a report outside the original project");}
        if (self.project||self.game_test)&&parent.starts_with(&self.path){bail!("Choose a report outside the generated project");}
        let destination=parent.join(path.file_name().context("Missing report filename")?);
        let a=&self.audit;let s=&self.sound;let sh=&self.shader;
        let sample=self.diff.sample();
        let report=serde_json::json!({
            "schema_version":1,"scope":"creation_snapshot_of_saved_pack_output_bytes_not_live_or_game_validation",
            "source_version":self.source_version,"target_version":self.target_version,"source_fingerprint_sha1":self.source_stamp,
            "output_kind":if self.game_test{"game_test"}else if self.project{"project"}else{"zip"},"output_name":self.path.file_name().map(|x|x.to_string_lossy()),
            "counts":{"added":self.diff.counts[0],"changed":self.diff.counts[1],"unchanged":self.diff.counts[2],"removed":0},
            "before_bytes":self.diff.before_bytes,"after_bytes":self.diff.after_bytes,
            "rows":sample,"omitted_rows":self.diff.len().saturating_sub(sample.len()),
            "staged_readback_verified":true,"archive_stamp":self.archive_stamp,
            "manual_review":{"count":self.review_count,"rows":self.review_rows,"omitted":self.review_count.saturating_sub(self.review_rows.len())},
            "references":{"checked":a.checked,"edges":a.edges,"missing":a.missing,"invalid":a.invalid,"skipped":a.skipped,"truncated":a.truncated,"vanilla_read":a.vanilla_checked,"vanilla_unreadable":a.vanilla_unreadable,"deferred":a.deferred,"parent_cycles":a.parent_cycles,"alias_contexts":a.alias_contexts,"alias_missing":a.alias_missing,"alias_cycles":a.alias_cycles,"alias_incomplete":a.alias_incomplete,"issues":a.issues,"omitted":a.omitted},
            "sound":{"documents":s.documents,"events":s.events,"files":s.files,"event_links":s.event_links,"missing":s.missing,"invalid":s.invalid,"cycles":s.cycles,"incomplete":s.incomplete,"issues":s.issues,"omitted":s.omitted},
            "shader":{"documents":sh.documents,"vanilla":sh.vanilla,"imports":sh.imports,"stages":sh.stages,"missing":sh.missing,"invalid":sh.invalid,"cycles":sh.cycles,"incomplete":sh.incomplete,"version_review":sh.version_review,"issues":sh.issues,"omitted":sh.omitted}
        });
        let mut tmp=tempfile::NamedTempFile::new_in(&parent)?;
        serde_json::to_writer_pretty(&mut tmp,&report)?;tmp.as_file().sync_all()?;
        tmp.persist_noclobber(&destination)?;Ok(())
    }
}
// A directory rename is not a reliable test of every descendant's sharing
// mode. Probe DELETE access without deleting or writing anything on Windows.
// Handles are released immediately; this is a conservative preflight, not
// a lock held across publication or protection against concurrent changes.
#[cfg(windows)]
fn check_game_pack_delete_access(root:&Path,cancel:&AtomicBool)->Result<()>{
    use std::os::windows::fs::OpenOptionsExt;
    const DELETE:u32=0x00010000;
    const SHARE_ALL:u32=0x00000007;
    const FILE_FLAG_BACKUP_SEMANTICS:u32=0x02000000;
    const FILE_FLAG_OPEN_REPARSE_POINT:u32=0x00200000;
    for (i,entry) in walkdir::WalkDir::new(root).follow_links(false).into_iter().enumerate(){
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        if i>=400_000{bail!("Test pack lock inspection traversal limit");}
        let entry=entry?;
        let m=std::fs::symlink_metadata(entry.path())?;
        if crate::core::link_like(&m)||(!m.is_file()&&!m.is_dir()){bail!("Unexpected test pack entry");}
        let relative=entry.path().strip_prefix(root)?;
        let _handle=std::fs::OpenOptions::new()
            .access_mode(DELETE).share_mode(SHARE_ALL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS|FILE_FLAG_OPEN_REPARSE_POINT)
            .open(entry.path())
            .with_context(||format!("Test pack entry cannot be renamed or deleted; close Minecraft and other programs, check permissions, then retry: {}",if relative.as_os_str().is_empty(){"pack root".into()}else{relative.display().to_string()}))?;
    }
    Ok(())
}
// Swap only the owned test pack. Keep the verified previous pack outside
// resourcepacks in a unique backup directory, even on successful refresh.
fn refresh_game_pack(stage:&tempfile::TempDir,root:&Path,previous:&ExportSummary,cancel:&AtomicBool)->Result<std::path::PathBuf>{
    use std::fs;
    if !previous.game_test||previous.path!=root||root.canonicalize()?!=root{bail!("Unexpected test game destination");}
    let pack=crate::core::joined(root,&format!("resourcepacks/{}",crate::migration_game_test::PACK_NAME))?;
    let staged=stage.path().join("pack");
    if !staged.join("pack.mcmeta").is_file(){bail!("Missing staged pack metadata");}
    let backup=tempfile::Builder::new().prefix(".packsmith-review-backup-").tempdir_in(root)?;
    previous.verify_disk(cancel).context("Existing test pack differs from its previous export; refresh refused")?;
    #[cfg(windows)]
    check_game_pack_delete_access(&pack,cancel)?;
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    // From this point onward finish the swap or attempt rollback, regardless
    // of cancellation. Keep the old pack outside auto-deleting TempDir.
    let backup=backup.keep();
    swap_game_pack(&pack,&staged,&backup,|from,to|fs::rename(from,to))?;
    Ok(backup)
}
// Check immediately before each rename, including rollback. This prevents
// replacing a known occupied path, but is not an atomic no-replace primitive:
// callers must close Minecraft and avoid concurrent external modifications.
fn rename_to_vacant(from:&Path,to:&Path,rename:&mut impl FnMut(&Path,&Path)->std::io::Result<()>)->std::io::Result<()>{
    match std::fs::symlink_metadata(to){
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>rename(from,to),
        Err(e)=>Err(e),
        Ok(_)=>Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists,"Destination already occupied")),
    }
}
fn swap_game_pack(pack:&Path,staged:&Path,backup:&Path,mut rename:impl FnMut(&Path,&Path)->std::io::Result<()>)->Result<()>{
    use std::fs;
    let old=backup.join("pack");
    if let Err(e)=rename_to_vacant(pack,&old,&mut rename){
        let _=fs::remove_dir(backup);
        return Err(e).context("Could not back up existing test pack");
    }
    if let Err(publish_error)=rename_to_vacant(staged,pack,&mut rename){
        match rename_to_vacant(&old,pack,&mut rename){
            Ok(())=>{
                let _=fs::remove_dir(backup);
                return Err(publish_error).context("Test pack replacement failed; previous pack restored");
            }
            Err(restore_error)=>bail!("Test pack replacement failed: {publish_error}; rollback failed: {restore_error}; previous pack retained at {}",old.display()),
        }
    }
    Ok(())
}
pub(crate) fn export_combined(p:&crate::core::Project,target_version:&str,request:ExportRequest,atlas:&atlas_migration::Draft,json:&json_migration::Draft,items:&item_schema_migration::Draft,metadata:&pack_format_migration::Draft,output:Destination,cancel:&AtomicBool)->Result<ExportSummary>{
    let path=output.path()?;
    let project_output=output.is_project();let game_test=output.is_game_test();
    let parent=path.parent().filter(|p|!p.as_os_str().is_empty()).unwrap_or(Path::new(".")).canonicalize()?;
    let project=p.dir.canonicalize()?;
    if parent.starts_with(&project){bail!("Choose a destination outside the original project");}
    let destination=parent.join(path.file_name().context("Missing output name")?);
    if let Destination::GameRefresh{previous}=&output{
        if !previous.game_test||previous.path!=destination||previous.target_version!=target_version||previous.source_version!=p.meta.version{
            bail!("Refresh requires the same source and target version and previous game-test destination");
        }
        previous.verify_disk(cancel).context("Existing test pack differs from its previous export; refresh refused")?;
    }else if std::fs::symlink_metadata(&destination).is_ok(){bail!("Destination already exists");}
    if p.migration_export_names(cancel)?!=request.names||p.migration_stamp(&request.names,cancel)?!=request.stamp{bail!("Saved pack changed; compare again");}
    let vanilla=crate::core::Vanilla::open(&p.vanilla.cache,target_version)?;
    if vanilla.ready.files!=request.target{bail!("Target vanilla catalog changed; compare again");}
    {
        // ZIP, project and game test must all use the still-current target format.
        let format=vanilla.ready.format.context("Target resource pack format unavailable")?;
        let meta:serde_json::Value=serde_json::from_slice(metadata.combined_bytes()?)?;
        let expected=crate::core::metadata(format,"");
        for key in ["pack_format","supported_formats","min_format","max_format"]{
            if meta["pack"].get(key)!=expected["pack"].get(key){bail!("Target pack format changed; compare again");}
        }
    }
    let mut pack_paths=request.names.clone();pack_paths.extend(request.outputs.iter().map(|o|o.path.clone()));
    let mut known=request.target;
    known.extend(pack_paths.iter().cloned());
    let mut diff=crate::migration_output_diff::Diff::default();
    let mut audit=ReferenceAudit::default();
    let mut sound=crate::migration_sound_audit::Audit::default();
    let mut shader=crate::migration_shader_audit::Audit::default();
    let mut by_source:BTreeMap<&str,Vec<&Output>>=BTreeMap::new();
    for o in &request.outputs{by_source.entry(o.source.as_str()).or_default().push(o);}
    let mut stage=Stage::new(&parent,project_output||game_test)?;
    let mut hash=Sha1::new();let mut total=0u64;let mut read=0u64;let mut count=0usize;
    {
        let mut sink=stage.sink();
        for name in &request.names{
            if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
            let bytes=p.read_override_bounded(name,EXPORT_FILE_LIMIT,cancel)?;
            read=read.checked_add(bytes.len()as u64).context("Source size overflow")?;
            if read>512*1024*1024{bail!("Saved pack fingerprint byte limit");}
            hash.update((name.len()as u64).to_le_bytes());hash.update(name.as_bytes());hash.update((bytes.len()as u64).to_le_bytes());hash.update(&bytes);
            let proposals=by_source.get(name.as_str());
            if !proposals.is_some_and(|v|v.iter().any(|o|o.path==*name)){
                audit.inspect(name,&bytes,&known,cancel)?;
                sound.observe(name,&bytes,cancel)?;
                shader.observe(name,&bytes,cancel)?;
                sink.write(name,&bytes,&mut total)?;diff.record(name,name,None,&bytes,&bytes)?;count+=1;
            }
            if let Some(proposals)=proposals{
                for o in proposals{
                    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
                    let converted=match o.kind{
                        "직접 복사 매핑"=>std::borrow::Cow::Borrowed(bytes.as_slice()),
                        "GUI PNG"=>std::borrow::Cow::Owned(atlas.combined_bytes(&o.source,&o.path)?),
                        "JSON 참조"=>std::borrow::Cow::Borrowed(json.combined_bytes(&o.path)?),
                        "아이템 모델"|"아이템 정의"=>std::borrow::Cow::Borrowed(items.combined_bytes(&o.source,&o.path)?),
                        "팩 메타데이터"=>std::borrow::Cow::Borrowed(metadata.combined_bytes()?),
                        _=>bail!("Unsupported converter output"),
                    };
                    audit.inspect(&o.path,converted.as_ref(),&known,cancel)?;
                    sound.observe(&o.path,converted.as_ref(),cancel)?;
                    shader.observe(&o.path,converted.as_ref(),cancel)?;
                    sink.write(&o.path,converted.as_ref(),&mut total)?;diff.record(&o.path,name,Some(o.kind),&bytes,converted.as_ref())?;count+=1;
                }
            }
        }
        sink.finish()?;
    }
    diff.verify(&request.names,&pack_paths,read,total,cancel)?;
    audit.follow_vanilla(&pack_paths,&known,cancel,|name,limit|{
        let path=vanilla.local(name).context("Offline target resource unavailable")?;
        let file=std::fs::File::open(path)?;
        let meta=file.metadata()?;
        if !meta.is_file()||meta.len()>limit as u64{bail!("Target JSON file limit");}
        let mut bytes=Vec::new();file.take(limit as u64+1).read_to_end(&mut bytes)?;
        if bytes.len()>limit{bail!("Target JSON read limit");}
        Ok(bytes)
    })?;
    audit.check_parent_cycles(cancel)?;
    audit.check_aliases(&pack_paths,cancel)?;
    sound.finish(&pack_paths,&known,&vanilla.ready.files,cancel,|name,limit|{
        let path=vanilla.local(name).context("Offline target sound document unavailable")?;
        let file=std::fs::File::open(path)?;let meta=file.metadata()?;
        if !meta.is_file()||meta.len()>limit as u64{bail!("Target sound document limit");}
        let mut bytes=Vec::new();file.take(limit as u64+1).read_to_end(&mut bytes)?;
        if bytes.len()>limit{bail!("Target sound document read limit");}Ok(bytes)
    })?;
    shader.finish(&pack_paths,&known,&vanilla.ready.files,cancel,|name,limit|{
        let path=vanilla.local(name).context("Offline target shader unavailable")?;
        let file=std::fs::File::open(path)?;let meta=file.metadata()?;
        if !meta.is_file()||meta.len()>limit as u64{bail!("Target shader file limit");}
        let mut bytes=Vec::new();file.take(limit as u64+1).read_to_end(&mut bytes)?;
        if bytes.len()>limit{bail!("Target shader read limit");}Ok(bytes)
    })?;
    let archive_stamp=stage.verify(&diff,cancel)?;
    let latest=crate::core::Vanilla::open(&p.vanilla.cache,target_version)?;
    if latest.ready.files!=vanilla.ready.files||latest.ready.format!=vanilla.ready.format{bail!("Target catalog or format changed during export; compare again");}
    if format!("{:x}",hash.finalize())!=request.stamp||p.migration_export_names(cancel)?!=request.names||p.migration_stamp(&request.names,cancel)?!=request.stamp{
        bail!("Saved pack changed during export; compare again");
    }
    let name=match &output{Destination::Project{name,..}=>Some(name.as_str()),_=>None};
    let mut backup=None;
    if game_test{
        match stage{
            Stage::Project(dir)=>{
                if let Destination::GameRefresh{previous}=&output{
                    backup=Some(refresh_game_pack(&dir,&destination,previous,cancel)?);
                }else{crate::migration_game_test::publish(&dir,&destination,target_version,cancel)?;}
            }
            Stage::Zip(_)=>bail!("Expected staged game test pack"),
        }
    }else{stage.publish(&destination,target_version,name,cancel)?;}
    Ok(ExportSummary{backup,files:count,path:destination,project:project_output,game_test,audit,sound,shader,diff,archive_stamp,review_count:request.review_count,review_rows:request.review_rows,source_version:p.meta.version.clone(),target_version:target_version.into(),source_stamp:request.stamp})
}
#[cfg(test)]
fn evaluate(input:&Inputs,excluded:&BTreeSet<usize>)->Result<Plan>{evaluate_maps(input,excluded,&[])}
pub(crate) fn run(overrides:&BTreeSet<String>,source:&BTreeSet<String>,target:&BTreeSet<String>,changed:&BTreeSet<String>,unknown:&BTreeSet<String>,atlas:&atlas_migration::Draft,json:&json_migration::Draft,items:&item_schema_migration::Draft,metadata:&pack_format_migration::Draft,cancel:&AtomicBool)->Result<Plan>{
    let mut outputs=vec![];
    for (old,new) in atlas.planned(){outputs.push(Output{path:new.into(),source:old.into(),kind:"GUI PNG"});}
    for n in json.planned(){outputs.push(Output{path:n.into(),source:n.into(),kind:"JSON 참조"});}
    for (model,def) in items.planned(){
        outputs.push(Output{path:model.into(),source:model.into(),kind:"아이템 모델"});
        outputs.push(Output{path:def.into(),source:model.into(),kind:"아이템 정의"});
    }
    if metadata.available(){outputs.push(Output{path:"pack.mcmeta".into(),source:"pack.mcmeta".into(),kind:"팩 메타데이터"});}
    let mut p=build(overrides,source,target,changed,unknown,&outputs,metadata.available(),cancel)?;
    for (kind,msg) in atlas.diagnostics().map(|s|("GUI",s)).chain(json.diagnostics().map(|s|("JSON",s))).chain(items.diagnostics().map(|s|("아이템",s))).chain(metadata.notes().map(|s|("메타데이터",s))).chain(metadata.blocked().into_iter().map(|s|("메타데이터",s))){
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        note(&mut p,format!("{kind}: {msg}"));
    }
    p.omitted=p.omitted.saturating_add(json.omitted()).saturating_add(items.omitted());
    // Full baseline membership supports explicit target mapping and sidecar guards.
    p.inputs=Some(Inputs{overrides:overrides.clone(),source:source.clone(),target:target.clone(),changed:changed.clone(),unknown:unknown.clone(),groups:groups(&outputs),metadata_ok:metadata.available()});
    Ok(p)
}
#[derive(Default)]
pub(crate) struct View{filter:Option<Status>,search:String,page:usize,excluded:BTreeSet<usize>,evaluated:Option<Plan>,dirty:bool,decision_search:String,decision_page:usize,error:Option<String>,mappings:Vec<Mapping>,map_source:String,map_target:String,notice:Option<String>,candidate_notice:Option<String>}
impl View{
    fn add_mapping(&mut self,input:&Inputs,source:String,target:String)->Result<()>{
        let mut next=self.mappings.clone();next.push(Mapping{source,target});
        validate_maps(input,&next)?;
        self.mappings=next;self.dirty=true;self.error=None;Ok(())
    }
    pub(crate) fn select_candidate(&mut self,p:&Plan,source:&str,target:&str){
        let result=(||{
            if !p.can_offer_candidate(source,target){bail!("Candidate no longer eligible");}
            let input=p.inputs.as_ref().context("Missing comparison inputs")?;
            self.add_mapping(input,source.into(),target.into())
        })();
        self.candidate_notice=Some(match result{
            Ok(())=>format!("복사 매핑 추가: {source} → {target} · 통합 사전 검사에서 선택 기준 재검사 필요"),
            Err(e)=>format!("복사 매핑 추가 실패: {e:#}"),
        });
    }
    pub(crate) fn candidate_notice(&self)->Option<&str>{self.candidate_notice.as_deref()}
    pub(crate) fn export_ready(&self,p:&Plan)->bool{
        let checked=self.evaluated.as_ref().unwrap_or(p);
        !self.dirty&&p.source_stamp.is_some()&&checked.metadata_ok&&checked.counts[Status::Blocked.index()]==0
    }
    pub(crate) fn export_request(&self,p:&Plan)->Result<ExportRequest>{
        if self.dirty{bail!("Recheck selection first");}
        export_request(p,&self.excluded,&self.mappings)
    }
    pub(crate) fn show(&mut self,ui:&mut Ui,p:&Plan)->Option<String>{
        let mut open=None;
        ui.weak("저장된 전체 팩 목록 기준 · 선택 계획은 이 화면에서만 관리 · 개별 조각 ZIP 선택과 독립");
        if let Some(input)=&p.inputs{
            crate::ui_kit::section(ui,"직접 리소스 복사 매핑","▷","직접 리소스 복사 매핑",false,|ui|{
                ui.weak("저장 PNG/OGG → 같은 네임스페이스/유형의 대상 바닐라 경로. 원본 유지, 참조 변경 없음. 메타데이터가 있으면 제외.");
                ui.label("원본 경로");ui.text_edit_singleline(&mut self.map_source);
                ui.label("대상 경로");ui.text_edit_singleline(&mut self.map_target);
                if ui.button("복사 매핑 추가").clicked(){
                    let source=self.map_source.trim().to_owned();let target=self.map_target.trim().to_owned();
                    match self.add_mapping(input,source,target){
                        Ok(())=>{self.map_source.clear();self.map_target.clear();},
                        Err(e)=>self.error=Some(format!("{e:#}")),
                    }
                }
                let mut remove=None;
                egui::ScrollArea::vertical().id_salt("manual-mappings").max_height(200.).show(ui,|ui|{
                    for(i,m)in self.mappings.iter().enumerate(){ui.horizontal_wrapped(|ui|{ui.label(format!("{} → {}",m.source,m.target));if ui.small_button("제외").clicked(){remove=Some(i);}});}
                });
                if let Some(i)=remove{self.mappings.remove(i);self.dirty=true;}
                if let Some(e)=&self.error{ui.colored_label(Color32::LIGHT_RED,e);}
            });
            crate::ui_kit::section(ui,"변환안 선택 및 충돌 해결","▷","변환안 선택 및 충돌 해결",false,|ui|{
                ui.weak("제외하면 원본 유지 후보로 돌아갑니다. 원본 삭제/경로 변경은 하지 않습니다. 아이템 모델과 정의는 한 묶음입니다.");
                ui.horizontal_wrapped(|ui|{
                    if ui.button("모든 변환안 선택").clicked(){self.excluded.clear();self.dirty=true;}
                    if ui.button("선택적 변환안 제외").clicked(){self.excluded=input.groups.iter().enumerate().filter_map(|(i,g)|(!g.required).then_some(i)).collect();self.dirty=true;}
                    ui.label(format!("선택 {} / {}개 묶음",input.groups.len()-self.excluded.len(),input.groups.len()));
                });
                if ui.add(egui::TextEdit::singleline(&mut self.decision_search).hint_text("변환안 경로 검색")).changed(){self.decision_page=0;}
                let q=self.decision_search.to_ascii_lowercase();
                let found:Vec<_>=input.groups.iter().enumerate().filter(|(_,g)|g.source.to_ascii_lowercase().contains(&q)||g.outputs.iter().any(|o|o.path.to_ascii_lowercase().contains(&q))).collect();
                let max=found.len().saturating_sub(1)/PAGE;self.decision_page=self.decision_page.min(max);
                ui.horizontal(|ui|{
                    if ui.add_enabled(self.decision_page>0,egui::Button::new("이전")).clicked(){self.decision_page-=1;}
                    ui.label(format!("{} / {}",self.decision_page+1,max+1));
                    if ui.add_enabled(self.decision_page<max,egui::Button::new("다음")).clicked(){self.decision_page+=1;}
                });
                egui::ScrollArea::vertical().id_salt("migration-decisions").max_height(300.).show(ui,|ui|{
                    for (i,g) in found.into_iter().skip(self.decision_page*PAGE).take(PAGE){
                        let mut selected=!self.excluded.contains(&i);
                        ui.push_id(i,|ui|{
                            if ui.add_enabled(!g.required,egui::Checkbox::new(&mut selected,g.label)).changed(){
                                if selected{self.excluded.remove(&i);}else{self.excluded.insert(i);}self.dirty=true;
                            }
                            ui.weak(&g.source);
                            for o in &g.outputs{ui.label(format!("→ {}",o.path));}
                        });
                    }
                });
                if ui.add_enabled(self.dirty,egui::Button::new("선택 기준 재검사")).clicked(){
                    match evaluate_maps(input,&self.excluded,&self.mappings){
                        Ok(plan)=>{self.evaluated=Some(plan);self.dirty=false;self.page=0;self.error=None;},
                        Err(e)=>{self.error=Some(format!("{e:#}"));}
                    }
                }
                if let Some(e)=&self.error{ui.colored_label(Color32::LIGHT_RED,e);}
            });
            ui.horizontal_wrapped(|ui|{
                if let Some(snapshot)=p.snapshot.as_deref(){
                    if ui.add_enabled(!self.dirty,egui::Button::new("선택 계획 새 파일 저장")).clicked(){
                        if let Some(path)=rfd::FileDialog::new().set_file_name("migration-plan.json").add_filter("JSON",&["json"]).save_file(){
                            self.notice=Some(match save_plan(&path,snapshot,&self.excluded,&self.mappings){Ok(())=>"계획 저장 완료".into(),Err(e)=>format!("저장 실패: {e:#}")});
                        }
                    }
                    if ui.button("계획 불러오기").clicked(){
                        if let Some(path)=rfd::FileDialog::new().add_filter("JSON",&["json"]).pick_file(){
                            match load_plan(&path,snapshot,input){
                                Ok((saved,plan))=>{self.excluded=saved.excluded;self.mappings=saved.mappings;self.evaluated=Some(plan);self.dirty=false;self.error=None;self.page=0;self.notice=Some("현재 비교 스냅샷과 일치하는 계획 불러옴".into());},
                                Err(e)=>self.notice=Some(format!("불러오기 실패: {e:#}")),
                            }
                        }
                    }
                }else{ui.weak("원본 해시 검사 실패/한도 초과/변경 감지 · 계획 파일 저장 및 불러오기 비활성");}
            });
            ui.weak("계획은 현재 비교 스냅샷에 묶입니다. 디스크 변경 후 새 비교를 실행하세요.");
            if let Some(n)=&self.notice{ui.label(n);}
        }
        if self.dirty{ui.colored_label(Color32::YELLOW,"선택 변경됨 · 재검사 필요 · 아래는 마지막 검사 결과");}
        let original=p;
        let p=self.evaluated.as_ref().unwrap_or(original);
        if self.evaluated.is_some(){ui.weak("선택된 변환안 기준 재검사 결과");}else{ui.weak("전체 변환안 기준 초기 검사 결과");}
        ui.label(format!("계획 행 {}개 · 출력 제안 {}개 · 진단 {}개 (생략 {})",p.rows.len(),p.outputs,p.issues.len(),p.omitted));
        ui.horizontal_wrapped(|ui|{for s in Status::ALL{ui.label(format!("{} {}",s.label(),p.counts[s.index()]));}});
        if !p.metadata_ok||p.counts[Status::Blocked.index()]>0{ui.colored_label(Color32::LIGHT_RED,"차단 항목 존재 · 전체 변환 실행 금지");}
        else{ui.colored_label(Color32::YELLOW,"사전 검토용 계획 · 게임 호환성 또는 실행 준비 완료를 보장하지 않음");}
        crate::ui_kit::section(ui,"현재 계획 진단 및 충돌","▷","현재 계획 진단 및 충돌",false,|ui|{
            egui::ScrollArea::vertical().id_salt("preflight-issues").max_height(220.).show(ui,|ui|{for n in &p.issues{ui.weak(n);}});
        });
        if self.evaluated.is_some(){
            crate::ui_kit::section(ui,"초기 변환기 진단 (제외한 후보 포함)","▷","초기 변환기 진단 (제외한 후보 포함)",false,|ui|{
                egui::ScrollArea::vertical().id_salt("preflight-original-issues").max_height(200.).show(ui,|ui|{
                    for n in &original.issues{ui.weak(n);}
                    if original.omitted>0{ui.weak(format!("생략된 초기 진단 {}개",original.omitted));}
                });
            });
        }
        ui.horizontal_wrapped(|ui|{
            let mut changed=ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("경로 검색")).changed();
            egui::ComboBox::from_id_salt("preflight-status").selected_text(self.filter.map(Status::label).unwrap_or("전체 상태")).show_ui(ui,|ui|{
                changed|=ui.selectable_value(&mut self.filter,None,"전체 상태").changed();
                for s in Status::ALL{changed|=ui.selectable_value(&mut self.filter,Some(s),s.label()).changed();}
            });
            if changed{self.page=0;}
        });
        let q=self.search.to_ascii_lowercase();
        let rows:Vec<_>=p.rows.iter().filter(|r|self.filter.is_none_or(|s|s==r.status)&&r.path.to_ascii_lowercase().contains(&q)).collect();
        let max=rows.len().saturating_sub(1)/PAGE;self.page=self.page.min(max);
        ui.horizontal(|ui|{
            if ui.add_enabled(self.page>0,egui::Button::new("이전")).clicked(){self.page-=1;}
            ui.label(format!("{} / {} 페이지 · {}개",self.page+1,max+1,rows.len()));
            if ui.add_enabled(self.page<max,egui::Button::new("다음")).clicked(){self.page+=1;}
        });
        egui::ScrollArea::vertical().id_salt("preflight-rows").max_height(340.).show(ui,|ui|{
            for r in rows.into_iter().skip(self.page*PAGE).take(PAGE){
                ui.horizontal_wrapped(|ui|{
                    let color=match r.status{Status::Blocked=>Color32::LIGHT_RED,Status::Review=>Color32::YELLOW,_=>Color32::LIGHT_BLUE};
                    ui.colored_label(color,r.status.label());ui.label(&r.path);
                    if ui.small_button("경로 검색").clicked(){open=Some(r.path.clone());}
                });ui.weak(&r.detail);
            }
        });
        open
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn set(names:&[&str])->BTreeSet<String>{names.iter().map(|s|s.to_string()).collect()}
    fn output(path:&str,source:&str,kind:&'static str)->Output{Output{path:path.into(),source:source.into(),kind}}
    #[test]fn same_path_replacement_and_cross_converter_conflict(){
        let n="assets/minecraft/models/item/a.json";let d="assets/minecraft/items/a.json";
        let o=set(&["pack.mcmeta",n]);let base=set(&[n]);let target=set(&[n,d]);let empty=BTreeSet::new();
        let flag=AtomicBool::new(false);
        let p=build(&o,&base,&target,&empty,&empty,&[output(n,n,"JSON")],true,&flag).unwrap();
        assert_eq!(p.counts[Status::Blocked.index()],0);
        let p=build(&o,&base,&target,&empty,&empty,&[output(n,n,"JSON"),output(n,n,"item"),output(d,n,"definition")],true,&flag).unwrap();
        assert!(p.rows.iter().any(|r|r.path==n&&r.status==Status::Blocked));
    }
    #[test]fn selection_resolves_duplicate_and_preserves_item_pair(){
        let n="assets/minecraft/models/item/a.json";let d="assets/minecraft/items/a.json";
        let outputs=[output(n,n,"JSON 참조"),output(n,n,"아이템 모델"),output(d,n,"아이템 정의"),output("pack.mcmeta","pack.mcmeta","팩 메타데이터")];
        let input=Inputs{overrides:set(&["pack.mcmeta",n]),source:set(&[n]),target:set(&[n]),changed:set(&[n]),unknown:BTreeSet::new(),groups:groups(&outputs),metadata_ok:true};
        assert_eq!(input.groups.len(),3);assert_eq!(input.groups[1].outputs.len(),2);
        assert!(evaluate(&input,&BTreeSet::new()).unwrap().counts[Status::Blocked.index()]>0);
        let p=evaluate(&input,&BTreeSet::from([0])).unwrap();assert_eq!(p.counts[Status::Blocked.index()],0);
        assert!(p.rows.iter().any(|r|r.path==d&&r.status==Status::Proposed));
        let p=evaluate(&input,&BTreeSet::from([1])).unwrap();assert!(!p.rows.iter().any(|r|r.path==d));
        let p=evaluate(&input,&BTreeSet::from([0,1])).unwrap();assert!(p.rows.iter().any(|r|r.path==n&&r.status==Status::Review));
        assert!(evaluate(&input,&BTreeSet::from([2])).is_err());
        assert!(evaluate(&input,&BTreeSet::from([99])).is_err());
    }
    #[test]fn direct_mapping_and_saved_snapshot(){
        let old="assets/minecraft/textures/blocks/a.png";let new="assets/minecraft/textures/block/a.png";
        let input=Inputs{overrides:set(&["pack.mcmeta",old]),source:set(&[old]),target:set(&[new]),changed:BTreeSet::new(),unknown:BTreeSet::new(),groups:vec![],metadata_ok:true};
        let maps=vec![Mapping{source:old.into(),target:new.into()}];
        let p=evaluate_maps(&input,&BTreeSet::new(),&maps).unwrap();
        assert!(p.rows.iter().any(|r|r.path==old&&r.status==Status::Review));
        assert!(p.rows.iter().any(|r|r.path==new&&r.status==Status::Proposed));
        let mut bad=maps.clone();bad.push(maps[0].clone());assert!(validate_maps(&input,&bad).is_err());
        bad[0].target="../bad.png".into();assert!(validate_maps(&input,&bad).is_err());
        let tmp=tempfile::tempdir().unwrap();let path=tmp.path().join("plan.json");
        save_plan(&path,"stamp",&BTreeSet::new(),&maps).unwrap();
        assert!(save_plan(&path,"stamp",&BTreeSet::new(),&maps).is_err());
        assert!(load_plan(&path,"other",&input).is_err());
        let (saved,_)=load_plan(&path,"stamp",&input).unwrap();assert_eq!(saved.mappings,maps);
    }
    #[test]fn combined_request_blocks_stale_and_conflicting_plans(){
        let old="assets/minecraft/textures/blocks/a.png";let new="assets/minecraft/textures/block/a.png";
        let mut plan=Plan{inputs:Some(Inputs{overrides:set(&["pack.mcmeta",old]),source:set(&[old]),target:set(&[new]),changed:BTreeSet::new(),unknown:BTreeSet::new(),groups:groups(&[output("pack.mcmeta","pack.mcmeta","팩 메타데이터")]),metadata_ok:true}),..Default::default()};
        let maps=vec![Mapping{source:old.into(),target:new.into()}];
        assert!(export_request(&plan,&BTreeSet::new(),&maps).is_err());
        plan.bind_snapshot("old","new",Some("stamp"));
        let request=export_request(&plan,&BTreeSet::new(),&maps).unwrap();
        assert_eq!(request.outputs.len(),2);assert!(request.names.contains(old));
        assert!(export_request(&plan,&BTreeSet::from([0]),&maps).is_err());
        let mut view=View::default();view.dirty=true;assert!(view.export_request(&plan).is_err());
        plan.inputs.as_mut().unwrap().overrides.insert(new.into());
        assert!(export_request(&plan,&BTreeSet::new(),&maps).is_err());
    }
    #[test]fn reference_audit_uses_final_paths_and_bytes(){
        let mut audit=ReferenceAudit::default();let cancel=AtomicBool::new(false);
        let name="assets/minecraft/models/block/a.json";
        let known=set(&["assets/minecraft/models/block/base.json","assets/minecraft/textures/block/new.png"]);
        audit.inspect(name,br##"{"parent":"block/base","textures":{"a":"block/new","b":"#a","c":"block/missing"}}"##,&known,&cancel).unwrap();
        assert_eq!(audit.checked,1);assert_eq!(audit.edges,3);assert_eq!(audit.missing,1);
        assert!(audit.issues[0].contains("block/missing.png"));
        audit.inspect("assets/minecraft/items/a.json",b"[]",&known,&cancel).unwrap();
        assert_eq!(audit.invalid,1);
        audit.inspect("assets/minecraft/sounds.json",b"not json",&known,&cancel).unwrap();
        assert_eq!(audit.checked,2);
        cancel.store(true,Ordering::Relaxed);assert!(audit.inspect(name,b"{}",&known,&cancel).is_err());
    }
    #[test]fn texture_alias_inherits_faces_and_child_bindings(){
        let a="assets/minecraft/models/block/a.json";let b="assets/minecraft/models/block/b.json";
        let known=set(&[a,b]);let cancel=AtomicBool::new(false);let mut audit=ReferenceAudit::default();
        audit.inspect(a,br#"{"parent":"block/b","textures":{"side":"block/stone"}}"#,&known,&cancel).unwrap();
        audit.inspect(b,br##"{"textures":{"all":"#side"},"elements":[{"faces":{"north":{"texture":"#all"}}}]}"##,&known,&cancel).unwrap();
        audit.check_aliases(&set(&[a]),&cancel).unwrap();
        assert_eq!(audit.alias_contexts,1);assert_eq!(audit.alias_missing,0);assert_eq!(audit.alias_cycles,0);
    }
    #[test]fn texture_alias_reports_cycle_and_missing_once_per_context(){
        let a="assets/minecraft/models/block/a.json";let known=set(&[a]);let cancel=AtomicBool::new(false);let mut audit=ReferenceAudit::default();
        audit.inspect(a,br##"{"textures":{"a":"#b","b":"#a","c":"#missing","d":"#missing"},"elements":[{"faces":{"north":{"texture":"#missing"}}}]}"##,&known,&cancel).unwrap();
        audit.check_aliases(&known,&cancel).unwrap();assert_eq!(audit.alias_cycles,1);assert_eq!(audit.alias_missing,1);assert_eq!(audit.alias_incomplete,0);
    }
    #[test]fn texture_alias_incomplete_parent_is_not_missing(){
        let a="assets/minecraft/models/block/a.json";let b="assets/minecraft/models/block/b.json";
        let known=set(&[a,b]);let cancel=AtomicBool::new(false);let mut audit=ReferenceAudit::default();
        audit.inspect(a,br##"{"parent":"block/b","textures":{"a":"#unknown"}}"##,&known,&cancel).unwrap();
        audit.check_aliases(&set(&[a]),&cancel).unwrap();assert_eq!(audit.alias_missing,0);assert_eq!(audit.alias_incomplete,1);
    }
    #[test]fn texture_alias_field_budget_and_builtin_parent(){
        let mut fields=ALIAS_FIELD_LIMIT;
        let m=alias_model(&serde_json::json!({"textures":{"a":"block/a"}}),&mut fields);assert!(m.incomplete);
        let m=alias_model(&serde_json::json!({"parent":"minecraft:builtin/generated"}),&mut fields);assert!(!m.incomplete);assert!(m.parent.is_none());
    }
    #[test]fn transitive_audit_respects_override_and_finds_parent_cycles(){
        let a="assets/minecraft/models/block/a.json";let b="assets/minecraft/models/block/b.json";let c="assets/minecraft/models/block/c.json";
        let pack=set(&[a,c]);let known=set(&[a,b,c]);let flag=AtomicBool::new(false);let mut audit=ReferenceAudit::default();
        audit.inspect(a,br#"{"parent":"block/b"}"#,&known,&flag).unwrap();
        audit.inspect(c,br#"{"overrides":[{"model":"block/c"}]}"#,&known,&flag).unwrap();
        audit.follow_vanilla(&pack,&known,&flag,|name,limit|{
            assert_eq!(limit,AUDIT_FILE_LIMIT);
            assert_eq!(name,b);
            Ok(br#"{"parent":"block/a","textures":{"a":"block/missing"}}"#.to_vec())
        }).unwrap();
        audit.check_parent_cycles(&flag).unwrap();
        assert_eq!(audit.vanilla_checked,1);assert_eq!(audit.missing,1);assert_eq!(audit.parent_cycles,1);
    }
    #[test]fn parent_cycle_count_is_unique_and_handles_self_parent(){
        let a="assets/minecraft/models/block/a.json";let b="assets/minecraft/models/block/b.json";let c="assets/minecraft/models/block/c.json";let d="assets/minecraft/models/block/d.json";
        let known=set(&[a,b,c,d]);let flag=AtomicBool::new(false);let mut audit=ReferenceAudit::default();
        for (name,bytes) in [(a,br#"{"parent":"block/b"}"#),(b,br#"{"parent":"block/a"}"#),(c,br#"{"parent":"block/a"}"#),(d,br#"{"parent":"block/d"}"#)]{
            audit.inspect(name,bytes,&known,&flag).unwrap();
        }
        audit.check_parent_cycles(&flag).unwrap();assert_eq!(audit.parent_cycles,2);
    }
    #[test]fn transitive_audit_reports_uncached_and_cancel(){
        let a="assets/minecraft/models/block/a.json";let b="assets/minecraft/models/block/b.json";
        let flag=AtomicBool::new(false);let known=set(&[a,b]);let mut audit=ReferenceAudit::default();
        audit.inspect(a,br#"{"parent":"block/b"}"#,&known,&flag).unwrap();
        audit.follow_vanilla(&set(&[a]),&known,&flag,|_,_|bail!("not cached")).unwrap();
        assert_eq!(audit.vanilla_unreadable,1);
        flag.store(true,Ordering::Relaxed);assert!(audit.check_parent_cycles(&flag).is_err());
    }
    #[test]fn reference_audit_limits_are_visible(){
        let mut audit=ReferenceAudit{edges:AUDIT_EDGE_LIMIT-1,..Default::default()};
        let cancel=AtomicBool::new(false);let known=BTreeSet::new();let name="assets/minecraft/models/block/a.json";
        audit.inspect(name,br#"{"textures":{"a":"block/a","b":"block/b"}}"#,&known,&cancel).unwrap();
        assert_eq!(audit.edges,AUDIT_EDGE_LIMIT);assert_eq!(audit.truncated,1);
        audit.inspect(name,b"{}",&known,&cancel).unwrap();assert_eq!(audit.skipped,1);
        for _ in 0..AUDIT_ISSUE_LIMIT{audit.note("extra".into());}
        assert_eq!(audit.issues.len(),AUDIT_ISSUE_LIMIT);assert!(audit.omitted>0);
    }
    #[test]fn stale_target_format_or_source_never_publishes_zip(){
        let t=tempfile::tempdir().unwrap();let cache=t.path().join("cache");
        let p=crate::core::Project::create(t.path().join("source"),"Source".into(),crate::core::Vanilla::open(&cache,"1.20.1").unwrap(),(15,0)).unwrap();
        let target="1.21.1";let folder=cache.join("versions").join(target);std::fs::create_dir_all(&folder).unwrap();
        let mut ready=crate::core::Ready::default();ready.format=Some((35,0));
        let ready_path=folder.join("ready.json");std::fs::write(&ready_path,serde_json::to_vec(&ready).unwrap()).unwrap();
        let flag=AtomicBool::new(false);let names=p.migration_export_names(&flag).unwrap();let stamp=p.migration_stamp(&names,&flag).unwrap();
        let metadata=pack_format_migration::run(&p,Some((34,0)),&flag).unwrap();
        let request=||ExportRequest{names:names.clone(),outputs:vec![output("pack.mcmeta","pack.mcmeta","팩 메타데이터")],stamp:stamp.clone(),target:ready.files.clone(),review_count:0,review_rows:vec![]};
        let dest=t.path().join("stale.zip");
        let run=|req|export_combined(&p,target,req,&Default::default(),&Default::default(),&Default::default(),&metadata,Destination::Zip(dest.clone()),&flag);
        assert!(run(request()).err().unwrap().to_string().contains("Target pack format changed"));assert!(!dest.exists());
        let mut updated=ready.clone();updated.format=Some((34,0));std::fs::write(&ready_path,serde_json::to_vec(&updated).unwrap()).unwrap();
        p.save("pack.mcmeta",b"{}").unwrap();
        assert!(run(request()).err().unwrap().to_string().contains("Saved pack changed"));assert!(!dest.exists());
    }
    #[test]fn combined_export_records_actual_diff_and_report(){
        let t=tempfile::tempdir().unwrap();let cache=t.path().join("cache");
        let p=crate::core::Project::create(t.path().join("source"),"Source".into(),crate::core::Vanilla::open(&cache,"1.20.1").unwrap(),(15,0)).unwrap();
        let old="assets/test/textures/old.png";let new="assets/test/textures/new.png";
        p.save(old,b"exact copied bytes").unwrap();
        let target="1.21.1";let folder=cache.join("versions").join(target);std::fs::create_dir_all(&folder).unwrap();
        let mut ready=crate::core::Ready::default();ready.format=Some((34,0));ready.files.insert(new.into());
        std::fs::write(folder.join("ready.json"),serde_json::to_vec(&ready).unwrap()).unwrap();
        let flag=AtomicBool::new(false);let names=p.migration_export_names(&flag).unwrap();let stamp=p.migration_stamp(&names,&flag).unwrap();
        let metadata=pack_format_migration::run(&p,Some((34,0)),&flag).unwrap();
        for kind in 0..3{
            let project=kind==1;let game=kind==2;
            let request=ExportRequest{names:names.clone(),outputs:vec![output("pack.mcmeta","pack.mcmeta","팩 메타데이터"),output(new,old,"직접 복사 매핑")],stamp:stamp.clone(),target:ready.files.clone(),review_count:1,review_rows:vec![ReviewRow{path:old.into(),detail:"review".into()}]};
            let destination=if game{Destination::GameTest{parent:t.path().to_owned(),name:"game-test".into()}}else if project{Destination::Project{parent:t.path().to_owned(),name:"converted".into()}}else{Destination::Zip(t.path().join("converted.zip"))};
            let summary=export_combined(&p,target,request,&Default::default(),&Default::default(),&Default::default(),&metadata,destination,&flag).unwrap();
            assert_eq!(summary.diff.counts,[1,1,1]);assert_eq!(summary.files,3);
            summary.verify_disk(&flag).unwrap();
            if game{assert!(summary.game_test);assert_eq!(std::fs::read(summary.path.join("resourcepacks").join(crate::migration_game_test::PACK_NAME).join(new)).unwrap(),b"exact copied bytes");}
            else if project{assert_eq!(std::fs::read(summary.path.join("pack").join(new)).unwrap(),b"exact copied bytes");}
            else{
                let mut z=zip::ZipArchive::new(std::fs::File::open(&summary.path).unwrap()).unwrap();let mut bytes=Vec::new();
                z.by_name(new).unwrap().read_to_end(&mut bytes).unwrap();assert_eq!(bytes,b"exact copied bytes");
            }
            let report=t.path().join(if game{"game.json"}else if project{"project.json"}else{"zip.json"});
            summary.save_report(&p,&report).unwrap();assert!(summary.save_report(&p,&report).is_err());
            let data:serde_json::Value=serde_json::from_slice(&std::fs::read(report).unwrap()).unwrap();
            assert_eq!(data["counts"]["added"],1);assert_eq!(data["manual_review"]["count"],1);assert_eq!(data["target_version"],target);
            assert!(summary.save_report(&p,&p.dir.join("report.json")).is_err());
            let changed=if game{summary.path.join("resourcepacks").join(crate::migration_game_test::PACK_NAME).join(new)}else if project{summary.path.join("pack").join(new)}else{summary.path.clone()};
            std::fs::write(changed,b"changed").unwrap();assert!(summary.verify_disk(&flag).is_err());
        }
        assert_eq!(p.migration_stamp(&names,&flag).unwrap(),stamp);
    }
    #[test]fn refresh_game_pack_preserves_other_files_and_refuses_modified_pack(){
        let t=tempfile::tempdir().unwrap();let cache=t.path().join("cache");
        let p=crate::core::Project::create(t.path().join("source"),"Source".into(),crate::core::Vanilla::open(&cache,"1.20.1").unwrap(),(15,0)).unwrap();
        let target="1.21.1";let folder=cache.join("versions").join(target);std::fs::create_dir_all(&folder).unwrap();
        let mut ready=crate::core::Ready::default();ready.format=Some((34,0));let asset="assets/test/models/a.json";ready.files.insert(asset.into());
        std::fs::write(folder.join("ready.json"),serde_json::to_vec(&ready).unwrap()).unwrap();
        let flag=AtomicBool::new(false);
        let run=|destination|{
            let names=p.migration_export_names(&flag).unwrap();let stamp=p.migration_stamp(&names,&flag).unwrap();
            let metadata=pack_format_migration::run(&p,Some((34,0)),&flag).unwrap();
            let request=ExportRequest{names,outputs:vec![output("pack.mcmeta","pack.mcmeta","팩 메타데이터")],stamp,target:ready.files.clone(),review_count:0,review_rows:vec![]};
            export_combined(&p,target,request,&Default::default(),&Default::default(),&Default::default(),&metadata,destination,&flag)
        };
        p.save(asset,b"{}").unwrap();
        let old=std::sync::Arc::new(run(Destination::GameTest{parent:t.path().to_owned(),name:"game".into()}).unwrap());
        let root=&old.path;let pack=root.join("resourcepacks").join(crate::migration_game_test::PACK_NAME);
        for name in ["options.txt","saves/world/level.dat","logs/latest.log","resourcepacks/other.zip"]{
            let path=root.join(name);std::fs::create_dir_all(path.parent().unwrap()).unwrap();std::fs::write(path,b"keep").unwrap();
        }
        p.save(asset,br#"{"changed":true}"#).unwrap();
        let cancelled_stage=tempfile::tempdir_in(t.path()).unwrap();
        std::fs::create_dir(cancelled_stage.path().join("pack")).unwrap();
        std::fs::write(cancelled_stage.path().join("pack/pack.mcmeta"),b"{}").unwrap();
        flag.store(true,Ordering::Relaxed);
        assert!(refresh_game_pack(&cancelled_stage,root,&old,&flag).is_err());
        flag.store(false,Ordering::Relaxed);
        old.verify_disk(&flag).unwrap();
        assert!(!std::fs::read_dir(root).unwrap().any(|e|e.unwrap().file_name().to_string_lossy().starts_with(".packsmith-review-backup-")));
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // Actual Windows handle: allow reads/writes by other handles,
            // deny FILE_SHARE_DELETE. Byte verification must still succeed.
            let locked=std::fs::OpenOptions::new().read(true).share_mode(3).open(pack.join(asset)).unwrap();
            old.verify_disk(&flag).unwrap();
            let err=run(Destination::GameRefresh{previous:old.clone()}).err().expect("locked pack refresh must fail");
            assert!(format!("{err:#}").contains("Test pack entry cannot be renamed or deleted"),"{err:#}");
            assert_eq!(std::fs::read(pack.join(asset)).unwrap(),b"{}");
            assert!(!std::fs::read_dir(root).unwrap().any(|e|e.unwrap().file_name().to_string_lossy().starts_with(".packsmith-review-backup-")));
            drop(locked);
        }
        let updated=std::sync::Arc::new(run(Destination::GameRefresh{previous:old.clone()}).unwrap());
        assert_eq!(updated.path,*root);updated.verify_disk(&flag).unwrap();
        assert_eq!(std::fs::read(pack.join(asset)).unwrap(),br#"{"changed":true}"#);
        assert_eq!(std::fs::read(updated.backup.as_ref().unwrap().join("pack").join(asset)).unwrap(),b"{}");
        for name in ["options.txt","saves/world/level.dat","logs/latest.log","resourcepacks/other.zip"]{assert_eq!(std::fs::read(root.join(name)).unwrap(),b"keep");}
        std::fs::write(pack.join(asset),b"external").unwrap();
        assert!(run(Destination::GameRefresh{previous:updated}).is_err());
        assert_eq!(std::fs::read(pack.join(asset)).unwrap(),b"external");
    }
    // Real temporary directories, with failures injected at the rename
    // boundary. No platform-specific file locking or permission assumptions.
    fn swap_fixture(root:&Path)->(std::path::PathBuf,std::path::PathBuf,std::path::PathBuf){
        let pack=root.join("resourcepacks/packsmith-review");
        let staged=root.join("staged");
        let backup=root.join("backup");
        for dir in [&pack,&staged,&backup]{std::fs::create_dir_all(dir).unwrap();}
        std::fs::write(pack.join("pack.mcmeta"),b"old").unwrap();
        std::fs::write(pack.join("old-only"),b"old resource").unwrap();
        std::fs::write(staged.join("pack.mcmeta"),b"new").unwrap();
        std::fs::write(root.join("options.txt"),b"keep").unwrap();
        (pack,staged,backup)
    }
    fn injected_failure()->std::io::Error{std::io::Error::new(std::io::ErrorKind::PermissionDenied,"injected rename failure")}
    #[cfg(windows)]
    #[test]fn game_pack_real_windows_directory_lock_and_retry(){
        use std::os::windows::fs::OpenOptionsExt;
        let t=tempfile::tempdir().unwrap();let (pack,staged,backup)=swap_fixture(t.path());
        // A directory handle that denies delete sharing blocks the real
        // OS rename. Unlike injected tests, the rename below is unmodified.
        let locked=std::fs::OpenOptions::new().read(true).share_mode(3)
            .custom_flags(0x02000000).open(&pack).unwrap();
        let error=swap_game_pack(&pack,&staged,&backup,|from,to|std::fs::rename(from,to)).unwrap_err();
        assert!(format!("{error:#}").contains("Could not back up existing test pack"));
        assert_eq!(std::fs::read(pack.join("old-only")).unwrap(),b"old resource");
        assert_eq!(std::fs::read(staged.join("pack.mcmeta")).unwrap(),b"new");
        assert!(!backup.exists());
        drop(locked);
        std::fs::create_dir(&backup).unwrap();
        swap_game_pack(&pack,&staged,&backup,|from,to|std::fs::rename(from,to)).unwrap();
        assert_eq!(std::fs::read(pack.join("pack.mcmeta")).unwrap(),b"new");
        assert_eq!(std::fs::read(backup.join("pack/old-only")).unwrap(),b"old resource");
        assert_eq!(std::fs::read(t.path().join("options.txt")).unwrap(),b"keep");
    }
    #[test]fn game_pack_backup_failure_keeps_original(){
        let t=tempfile::tempdir().unwrap();let (pack,staged,backup)=swap_fixture(t.path());
        let mut calls=0;
        let result=swap_game_pack(&pack,&staged,&backup,|_,_|{calls+=1;Err(injected_failure())});
        assert!(result.unwrap_err().to_string().contains("Could not back up"));assert_eq!(calls,1);
        assert_eq!(std::fs::read(pack.join("old-only")).unwrap(),b"old resource");
        assert_eq!(std::fs::read(staged.join("pack.mcmeta")).unwrap(),b"new");
        assert!(!backup.exists());assert_eq!(std::fs::read(t.path().join("options.txt")).unwrap(),b"keep");
    }
    #[test]fn game_pack_publish_failure_restores_exact_old_pack(){
        let t=tempfile::tempdir().unwrap();let (pack,staged,backup)=swap_fixture(t.path());
        let mut calls=0;
        let result=swap_game_pack(&pack,&staged,&backup,|from,to|{
            calls+=1;if calls==2{Err(injected_failure())}else{std::fs::rename(from,to)}
        });
        assert!(result.unwrap_err().to_string().contains("previous pack restored"));assert_eq!(calls,3);
        assert_eq!(std::fs::read(pack.join("pack.mcmeta")).unwrap(),b"old");
        assert_eq!(std::fs::read(pack.join("old-only")).unwrap(),b"old resource");
        assert_eq!(std::fs::read(staged.join("pack.mcmeta")).unwrap(),b"new");
        assert!(!backup.exists());assert_eq!(std::fs::read(t.path().join("options.txt")).unwrap(),b"keep");
    }
    #[test]fn game_pack_rollback_failure_keeps_backup_and_reports_path(){
        let t=tempfile::tempdir().unwrap();let (pack,staged,backup)=swap_fixture(t.path());
        let mut calls=0;
        let result=swap_game_pack(&pack,&staged,&backup,|from,to|{
            calls+=1;if calls>=2{Err(injected_failure())}else{std::fs::rename(from,to)}
        });
        let error=result.unwrap_err().to_string();
        assert!(error.contains("rollback failed"));assert!(error.contains(&backup.join("pack").display().to_string()));assert_eq!(calls,3);
        assert!(!pack.exists());
        assert_eq!(std::fs::read(backup.join("pack/pack.mcmeta")).unwrap(),b"old");
        assert_eq!(std::fs::read(backup.join("pack/old-only")).unwrap(),b"old resource");
        assert_eq!(std::fs::read(t.path().join("options.txt")).unwrap(),b"keep");
    }
    #[test]fn game_pack_occupied_destination_never_replaces_known_path(){
        let t=tempfile::tempdir().unwrap();let (pack,staged,backup)=swap_fixture(t.path());
        let mut calls=0;
        let result=swap_game_pack(&pack,&staged,&backup,|from,to|{
            calls+=1;std::fs::rename(from,to)?;
            if calls==1{std::fs::create_dir(&pack)?;}
            Ok(())
        });
        assert!(result.unwrap_err().to_string().contains("rollback failed"));assert_eq!(calls,1);
        assert!(pack.is_dir());assert_eq!(std::fs::read_dir(&pack).unwrap().count(),0);
        assert_eq!(std::fs::read(backup.join("pack/old-only")).unwrap(),b"old resource");
        assert_eq!(std::fs::read(staged.join("pack.mcmeta")).unwrap(),b"new");
    }
    #[test]fn new_project_stage_opens_with_target_and_exact_bytes(){
        let dir=tempfile::tempdir().unwrap();let dest=dir.path().join("converted");let flag=AtomicBool::new(false);
        let mut stage=Stage::new(dir.path(),true).unwrap();let mut total=0;
        let metadata=br#"{"pack":{"pack_format":15,"description":"original"}}"#;
        let resource="assets/test/models/a.json";
        {
            let mut sink=stage.sink();
            sink.write("pack.mcmeta",metadata,&mut total).unwrap();
            sink.write(resource,b"{}",&mut total).unwrap();
            assert!(sink.write(resource,b"bad",&mut total).is_err());
            sink.finish().unwrap();
        }
        assert!(!dest.exists());
        stage.publish(&dest,"1.20.1",Some("converted"),&flag).unwrap();
        let project=crate::core::Project::open(dest.clone(),&dir.path().join("cache")).unwrap();
        assert_eq!(project.meta.version,"1.20.1");assert_eq!(project.meta.name,"converted");
        assert_eq!(std::fs::read(project.pack().join("pack.mcmeta")).unwrap(),metadata);
        assert_eq!(std::fs::read(project.pack().join(resource)).unwrap(),b"{}");
    }
    #[test]fn new_project_publication_never_replaces_existing_or_cancelled(){
        let dir=tempfile::tempdir().unwrap();let dest=dir.path().join("existing");let flag=AtomicBool::new(false);
        std::fs::create_dir(&dest).unwrap();std::fs::write(dest.join("keep"),b"original").unwrap();
        for cancel in [false,true]{
            let mut stage=Stage::new(dir.path(),true).unwrap();let mut total=0;
            {let mut sink=stage.sink();sink.write("pack.mcmeta",b"{}",&mut total).unwrap();sink.finish().unwrap();}
            flag.store(cancel,Ordering::Relaxed);
            let path=if cancel{dir.path().join("cancelled")}else{dest.clone()};
            assert!(stage.publish(&path,"1.20.1",Some("copy"),&flag).is_err());
        }
        assert_eq!(std::fs::read(dest.join("keep")).unwrap(),b"original");
        assert!(!dest.join(".packsmith.json").exists());assert!(!dir.path().join("cancelled").exists());
    }
    #[test]fn new_project_name_validation(){
        for name in [""," ","a/b","../a","CON","a.","a\\b","a:","a "]{assert!(!Destination::valid_name(name));}
        assert!(Destination::valid_name("My converted pack"));
    }
    #[test]fn combined_zip_entry_bounds_and_paths(){
        let mut zip=zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));let mut total=0;
        assert!(write_entry(&mut zip,"../bad",b"x",&mut total).is_err());
        write_entry(&mut zip,"pack.mcmeta",b"{}",&mut total).unwrap();assert_eq!(total,2);
        let cursor=zip.finish().unwrap();
        let mut archive=zip::ZipArchive::new(cursor).unwrap();
        let mut text=String::new();archive.by_name("pack.mcmeta").unwrap().read_to_string(&mut text).unwrap();assert_eq!(text,"{}");
    }
    #[test]fn candidate_selection_uses_validated_draft(){
        let old="assets/minecraft/textures/blocks/a.png";let new="assets/minecraft/textures/block/a.png";
        let mut plan=Plan{inputs:Some(Inputs{overrides:set(&["pack.mcmeta",old]),source:set(&[old]),target:set(&[new]),changed:BTreeSet::new(),unknown:BTreeSet::new(),groups:vec![],metadata_ok:true}),..Default::default()};
        let mut view=View::default();
        assert!(plan.can_offer_candidate(old,new));
        view.select_candidate(&plan,old,new);
        assert!(view.dirty);assert_eq!(view.mappings.len(),1);
        view.dirty=false;view.select_candidate(&plan,old,new);
        assert!(!view.dirty);assert_eq!(view.mappings.len(),1);
        plan.inputs.as_mut().unwrap().overrides.insert(format!("{old}.mcmeta"));
        assert!(!plan.can_offer_candidate(old,new));
        let mut fresh=View::default();fresh.select_candidate(&plan,old,new);
        assert!(!fresh.dirty);assert!(fresh.mappings.is_empty());
        plan.inputs.as_mut().unwrap().overrides.remove(&format!("{old}.mcmeta"));
        plan.inputs.as_mut().unwrap().overrides.insert(new.into());
        assert!(!plan.can_offer_candidate(old,new));
    }
    #[test]fn foreign_override_conflict_blocks_source_and_destination(){
        let n="assets/minecraft/textures/a.png";let d="assets/minecraft/textures/b.png";
        let o=set(&["pack.mcmeta",n,d]);let base=set(&[n,d]);let e=BTreeSet::new();
        let p=build(&o,&base,&base,&e,&e,&[output(d,n,"GUI")],true,&AtomicBool::new(false)).unwrap();
        assert!(p.rows.iter().any(|r|r.path==n&&r.status==Status::Blocked));
        assert!(p.rows.iter().any(|r|r.path==d&&r.status==Status::Blocked));
    }
    #[test]fn removed_atlas_with_partial_outputs_still_review(){
        let old="assets/minecraft/textures/gui/icons.png";let new="assets/minecraft/textures/gui/sprites/hud/heart/full.png";
        let o=set(&["pack.mcmeta",old]);let a=set(&[old]);let b=set(&[new]);let e=BTreeSet::new();
        let p=build(&o,&a,&b,&e,&e,&[output(new,old,"GUI")],true,&AtomicBool::new(false)).unwrap();
        assert!(p.rows.iter().any(|r|r.path==old&&r.status==Status::Review));
        assert!(p.rows.iter().any(|r|r.path==new&&r.status==Status::Proposed));
    }
    #[test]fn blocks_case_and_ancestor_collisions_missing_metadata_and_cancel(){
        let n="assets/minecraft/textures/a.png";let o=set(&[n,"assets/minecraft/textures/A.png"]);let a=set(&[n]);let e=BTreeSet::new();
        let p=build(&o,&a,&a,&e,&e,&[output(&format!("{n}/child"),n,"test")],false,&AtomicBool::new(false)).unwrap();
        assert!(p.counts[Status::Blocked.index()]>=3);
        assert!(p.rows.iter().any(|r|r.path=="pack.mcmeta"&&r.status==Status::Blocked));
        assert!(build(&o,&a,&a,&e,&e,&[],true,&AtomicBool::new(true)).is_err());
    }
}
