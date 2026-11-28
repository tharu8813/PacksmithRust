//! Read-only, conservative combined preflight. A plan is not authorization to write.
use crate::{atlas_migration,json_migration,item_schema_migration,pack_format_migration};
use anyhow::{bail,Result};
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
#[derive(Debug)]
struct Output{path:String,source:String,kind:&'static str}
struct Row{path:String,status:Status,detail:String}
#[derive(Default)]
pub(crate) struct Plan{rows:Vec<Row>,counts:[usize;4],issues:Vec<String>,omitted:usize,outputs:usize,metadata_ok:bool}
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
    let conflicts:BTreeSet<_>=paths.iter().filter(|(name,variants)|variants.len()>1||ancestor_conflict(&paths,name)||by_output.get(*name).is_some_and(|v|v.len()>1)).map(|(n,_)|n.clone()).collect();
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
        let status=if conflicts.contains(&o.path.to_ascii_lowercase()){Status::Blocked}else{Status::Proposed};
        add(&mut p,o.path.clone(),status,format!("{} · 원본 {}",o.kind,o.source));
    }
    if !overrides.contains("pack.mcmeta"){add(&mut p,"pack.mcmeta".into(),Status::Blocked,"원본 메타데이터 없음");}
    if !metadata_ok{note(&mut p,"유효한 대상 pack.mcmeta 변환안이 없습니다.".into());}
    p.rows.sort_by(|a,b|a.path.cmp(&b.path).then(a.status.index().cmp(&b.status.index())));
    Ok(p)
}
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
    Ok(p)
}
#[derive(Default)]
pub(crate) struct View{filter:Option<Status>,search:String,page:usize}
impl View{
    pub(crate) fn show(&mut self,ui:&mut Ui,p:&Plan)->Option<String>{
        let mut open=None;
        ui.weak("저장된 전체 팩 목록과 모든 생성 후보 기준 · 읽기 전용 사전 검사 · 개별 선택 상태와 무관");
        ui.label(format!("계획 행 {}개 · 출력 제안 {}개 · 진단 {}개 (생략 {})",p.rows.len(),p.outputs,p.issues.len(),p.omitted));
        ui.horizontal_wrapped(|ui|{for s in Status::ALL{ui.label(format!("{} {}",s.label(),p.counts[s.index()]));}});
        if !p.metadata_ok||p.counts[Status::Blocked.index()]>0{ui.colored_label(Color32::LIGHT_RED,"차단 항목 존재 · 전체 변환 실행 금지");}
        else{ui.colored_label(Color32::YELLOW,"사전 검토용 계획 · 게임 호환성 또는 실행 준비 완료를 보장하지 않음");}
        ui.collapsing("변환기 진단 및 충돌",|ui|{
            egui::ScrollArea::vertical().id_salt("preflight-issues").max_height(220.).show(ui,|ui|{for n in &p.issues{ui.weak(n);}});
        });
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
