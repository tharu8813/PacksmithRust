//! Read-only, target-catalog-based GUI compatibility audit.
use crate::{catalog::Entry,core::Project,gui_scaling,hud_preview};
use anyhow::{bail,Context,Result};
use eframe::egui::{self,Color32,Ui};
use serde_json::Value;
use std::{collections::BTreeSet,sync::{Arc,mpsc,atomic::{AtomicBool,Ordering}},time::Duration};
const PAGE:usize=64;
const PNG_LIMIT:u64=16*1024*1024;
const META_LIMIT:u64=64*1024;
static BUSY:AtomicBool=AtomicBool::new(false);
struct Lease;
impl Lease{fn acquire()->Option<Self>{BUSY.compare_exchange(false,true,Ordering::AcqRel,Ordering::Relaxed).ok().map(|_|Self)}}
impl Drop for Lease{fn drop(&mut self){BUSY.store(false,Ordering::Release);}}
fn tail(name:&str)->Option<(&str,&str)>{
    let (ns,p)=name.strip_prefix("assets/")?.split_once('/')?;
    if ns.is_empty()||!(p.ends_with(".png")||p.ends_with(".png.mcmeta")){return None;}
    Some((ns,p.strip_prefix("textures/gui/")?))
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Era{Unknown,Legacy,Modern,Mixed}
impl Era{
    fn label(self)->&'static str{match self{Self::Unknown=>"판정 불가",Self::Legacy=>"레거시 아틀라스",Self::Modern=>"개별 스프라이트",Self::Mixed=>"혼합 구조"}}
}
fn era(base:&BTreeSet<String>)->Era{
    let modern=base.iter().any(|n|tail(n).is_some_and(|(ns,p)|ns=="minecraft"&&p.starts_with("sprites/")&&p.ends_with(".png")));
    let legacy=base.contains("assets/minecraft/textures/gui/icons.png")||base.contains("assets/minecraft/textures/gui/widgets.png");
    match(modern,legacy){(true,true)=>Era::Mixed,(true,false)=>Era::Modern,(false,true)=>Era::Legacy,_=>Era::Unknown}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Level{Error,Warning,Info}
struct Issue{level:Level,path:String,message:String}
fn issue(out:&mut Vec<Issue>,level:Level,path:&str,message:impl Into<String>){out.push(Issue{level,path:path.into(),message:message.into()});}
fn atlas(p:&str)->bool{
    matches!(p,"icons.png"|"widgets.png"|"container/inventory.png"|"container/generic_54.png"|"container/crafting_table.png"|"container/furnace.png"|"container/blast_furnace.png"|"container/smoker.png"|"container/hopper.png")
}
fn inspect<F:FnMut(&str,u64)->Result<Vec<u8>>>(name:&str,modified:bool,base:&BTreeSet<String>,available:&BTreeSet<String>,e:Era,mut read:F,out:&mut Vec<Issue>){
    let Some((ns,p))=tail(name)else{return;};
    if modified&&ns=="minecraft"&&!base.is_empty()&&!base.contains(name){
        let msg=if e==Era::Legacy&&p.starts_with("sprites/"){"대상 버전은 레거시 구조: 개별 스프라이트 경로가 바닐라에 없음"}
        else if e==Era::Modern&&matches!(p,"icons.png"|"widgets.png"|"icons.png.mcmeta"|"widgets.png.mcmeta"){"대상 버전은 개별 스프라이트 구조: 이전 아틀라스 경로가 바닐라에 없음"}
        else{"대상 바닐라에 없는 경로: 사용자 정의 리소스 또는 버전 차이일 수 있음"};
        issue(out,Level::Warning,name,msg);
    }
    if let Some(png)=name.strip_suffix(".mcmeta"){
        if !available.contains(png){issue(out,Level::Error,name,"대응 PNG가 카탈로그에 없음");}
        let result=(||->Result<Value>{
            let b=read(name,META_LIMIT)?;if b.len()as u64>META_LIMIT{bail!("Metadata size limit");}
            let v:Value=serde_json::from_slice(b.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&b))?;
            if !v.is_object(){bail!("Metadata root must be an object");}Ok(v)
        })();
        match result{
            Err(err)=>issue(out,Level::Error,name,format!("메타데이터 검사 실패: {err:#}")),
            Ok(v)=>{
                if v.get("gui").is_some(){
                    if !gui_scaling::supported(name){issue(out,Level::Warning,name,"개별 GUI 스프라이트가 아닌 경로의 gui 속성");}
                    if e==Era::Legacy&&ns=="minecraft"{issue(out,Level::Warning,name,"레거시 바닐라 구조에서는 GUI 스케일링 지원을 확인할 수 없음");}
                    if let Err(err)=gui_scaling::parse(&v){issue(out,Level::Error,name,format!("편집기 스케일링 규격 검사 실패: {err:#}"));}
                }
                if v.get("animation").is_some()&&gui_scaling::supported(name){issue(out,Level::Info,name,"애니메이션 스프라이트: 현재 정적 GUI 미리보기 미지원");}
            }
        }
    }else{
        match read(name,PNG_LIMIT).and_then(|b|hud_preview::decode(&b)){
            Err(err)=>issue(out,Level::Error,name,format!("PNG 디코딩/편집기 한도 검사 실패: {err:#}")),
            Ok(im)=>{
                let (w,h)=im.dimensions();
                if ns=="minecraft"&&atlas(p)&&(w!=h||w<256||w%256!=0){
                    issue(out,Level::Warning,name,format!("{w}×{h}: 현재 아틀라스 미리보기는 정사각형 256의 정수배 필요"));
                }
            }
        }
    }
}
struct Report{version:String,era:Era,total:usize,checked:usize,page:usize,issues:Vec<Issue>,missing:Vec<String>,baseline:bool}
fn run<F:FnMut(&str,u64)->Result<Vec<u8>>>(version:String,base:&BTreeSet<String>,entries:&[(String,bool)],modified_only:bool,page:usize,mut read:F,cancel:&AtomicBool)->Result<Report>{
    let e=era(base);let available:BTreeSet<_>=entries.iter().map(|(n,_)|n.clone()).collect();
    let chosen:Vec<_>=entries.iter().filter(|(n,m)|tail(n).is_some()&&(!modified_only||*m)).collect();
    let total=chosen.len();let page=page.min(total.saturating_sub(1)/PAGE);
    let mut out=vec![];let mut checked=0;
    for (name,modified) in chosen.into_iter().skip(page*PAGE).take(PAGE){
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        inspect(name,*modified,base,&available,e,&mut read,&mut out);checked+=1;
    }
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    // Missing here means a preview dependency absent from the effective catalog,
    // not a required game asset. Do not infer requirements for unknown/mixed eras.
    let missing=match e{
        Era::Modern|Era::Legacy=>hud_preview::expected_paths(e==Era::Modern).difference(&available).cloned().collect(),
        _=>vec![],
    };
    Ok(Report{version,era:e,total,checked,page,issues:out,missing,baseline:!base.is_empty()})
}
struct Pending{rx:mpsc::Receiver<Result<Report>>,cancel:Arc<AtomicBool>}
pub struct Audit{modified_only:bool,page:usize,report:Option<Report>,pending:Option<Pending>,error:Option<String>}
impl Default for Audit{fn default()->Self{Self{modified_only:true,page:0,report:None,pending:None,error:None}}}
impl Drop for Audit{fn drop(&mut self){self.clear();}}
impl Audit{
    pub fn clear(&mut self){if let Some(p)=self.pending.take(){p.cancel.store(true,Ordering::Relaxed);}self.report=None;self.error=None;self.page=0;}
    fn start(&mut self,ui:&Ui,p:&Project,entries:&[Entry])->Result<()>{
        if self.pending.is_some(){bail!("Audit active");}
        let lease=Lease::acquire().context("Previous audit worker stopping")?;
        let mut names:Vec<_>=entries.iter().filter(|e|tail(&e.name).is_some()).map(|e|(e.name.clone(),e.modified)).collect();
        names.sort_by(|a,b|a.0.cmp(&b.0));
        let p=p.clone();let modified=self.modified_only;let page=self.page;
        let ctx=ui.ctx().clone();let (tx,rx)=mpsc::channel();let flag=Arc::new(AtomicBool::new(false));let cancel=flag.clone();
        std::thread::Builder::new().name("gui-compat-audit".into()).spawn(move||{
            let result=run(p.meta.version.clone(),&p.vanilla.ready.files,&names,modified,page,|name,limit|p.read_bounded(name,limit,&cancel),&cancel);
            drop(lease);let _=tx.send(result);ctx.request_repaint();
        })?;
        self.report=None;self.error=None;self.pending=Some(Pending{rx,cancel:flag});Ok(())
    }
    fn poll(&mut self){
        let Some(p)=&self.pending else{return;};
        let r=match p.rx.try_recv(){Ok(r)=>r,Err(mpsc::TryRecvError::Empty)=>return,Err(mpsc::TryRecvError::Disconnected)=>Err(anyhow::anyhow!("Audit worker stopped"))};
        let cancelled=p.cancel.load(Ordering::Relaxed);self.pending=None;if cancelled{return;}
        match r{Ok(r)=>{self.page=r.page;self.report=Some(r);},Err(e)=>self.error=Some(format!("{e:#}"))}
    }
    pub fn show(&mut self,ui:&mut Ui,p:&Project,entries:&[Entry])->Option<String>{
        self.poll();let mut open=None;
        ui.weak(format!("대상 {} · 저장된 리소스 및 바닐라 카탈로그 비교 · 게임 호환성 보증 아님",p.meta.version));
        let total=entries.iter().filter(|e|tail(&e.name).is_some()&&(!self.modified_only||e.modified)).count();
        ui.horizontal_wrapped(|ui|{
            ui.add_enabled_ui(self.pending.is_none(),|ui|{
                if ui.checkbox(&mut self.modified_only,"수정된 파일만").changed(){self.report=None;self.page=0;}
                let max=entries.iter().filter(|e|tail(&e.name).is_some()&&(!self.modified_only||e.modified)).count().saturating_sub(1)/PAGE;
                let old=self.page;self.page=self.page.min(max);
                ui.add(egui::DragValue::new(&mut self.page).range(0..=max).prefix("페이지 (0부터) "));
                if self.page!=old{self.report=None;}
            });
            if ui.add_enabled(self.pending.is_none(),egui::Button::new("검사 / 다시 검사")).clicked(){if let Err(e)=self.start(ui,p,entries){self.error=Some(format!("{e:#}"));}}
            if let Some(p)=&self.pending{ui.spinner();if ui.button("취소").clicked(){p.cancel.store(true,Ordering::Relaxed);}}
        });
        ui.weak(format!("선택 범위 {total}개 · 1회 최대 {PAGE}개 · 미저장 편집은 제외"));
        if self.pending.is_some(){ui.ctx().request_repaint_after(Duration::from_millis(100));}
        if let Some(e)=&self.error{ui.colored_label(Color32::YELLOW,e);}
        if let Some(r)=&self.report{
            ui.label(format!("{} · {} · 페이지 {} · 검사 {}/{}개",r.version,r.era.label(),r.page,r.checked,r.total));
            if !r.baseline{ui.colored_label(Color32::YELLOW,"바닐라 카탈로그가 준비되지 않아 버전 경로 비교를 생략했습니다.");}
            let errors=r.issues.iter().filter(|i|i.level==Level::Error).count();let warnings=r.issues.iter().filter(|i|i.level==Level::Warning).count();
            ui.label(format!("현재 페이지: 오류 {errors} · 경고 {warnings} · 안내 {}",r.issues.len()-errors-warnings));
            egui::ScrollArea::vertical().id_salt("gui-compat-issues").max_height(300.).show(ui,|ui|{
                for i in &r.issues{
                    ui.horizontal_wrapped(|ui|{
                        let (label,color)=match i.level{Level::Error=>("오류",Color32::LIGHT_RED),Level::Warning=>("경고",Color32::YELLOW),Level::Info=>("안내",Color32::LIGHT_BLUE)};
                        ui.colored_label(color,label);ui.label(&i.message);
                        if ui.small_button("파일 열기").on_hover_text(&i.path).clicked(){open=Some(i.path.clone());}
                    });ui.weak(&i.path);
                }
            });
            if !r.missing.is_empty(){ui.collapsing(format!("미리보기 구성 요소 누락 {}개 (게임 필수 파일 판정 아님)",r.missing.len()),|ui|{for n in &r.missing{ui.weak(n);}});}
        }
        open
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn target_era_and_unknown_custom_paths(){
        let old="assets/minecraft/textures/gui/icons.png".to_owned();let modern="assets/minecraft/textures/gui/sprites/hud/hotbar.png".to_owned();
        assert_eq!(era(&BTreeSet::new()),Era::Unknown);
        assert_eq!(era(&BTreeSet::from([old.clone()])),Era::Legacy);
        assert_eq!(era(&BTreeSet::from([modern.clone()])),Era::Modern);
        assert_eq!(era(&BTreeSet::from([old.clone(),modern])),Era::Mixed);
        let mut out=vec![];let n="assets/mod/textures/gui/sprites/button.png.mcmeta";
        inspect(n,true,&BTreeSet::from([old]),&BTreeSet::from([n.trim_end_matches(".mcmeta").to_owned()]),Era::Legacy,|_,_|Ok(b"{}".to_vec()),&mut out);
        assert!(out.is_empty());
    }
    #[test]fn orphan_and_malformed_metadata(){
        let n="assets/minecraft/textures/gui/sprites/widget/button.png.mcmeta";let mut out=vec![];
        inspect(n,true,&BTreeSet::new(),&BTreeSet::new(),Era::Unknown,|_,_|Ok(br#"{"gui":{"scaling":{"type":"tile","width":0,"height":8}}}"#.to_vec()),&mut out);
        assert_eq!(out.iter().filter(|i|i.level==Level::Error).count(),2);
    }
    #[test]fn bounded_pages_and_cancel(){
        let entries:Vec<_>=(0..70).map(|i|(format!("assets/mod/textures/gui/sprites/{i}.png.mcmeta"),true)).collect();
        let mut reads=0;let r=run("test".into(),&BTreeSet::new(),&entries,true,99,|_,_|{reads+=1;Ok(b"{}".to_vec())},&AtomicBool::new(false)).unwrap();
        assert_eq!((r.page,r.checked,reads),(1,6,6));
        assert!(run("test".into(),&BTreeSet::new(),&entries,true,0,|_,_|bail!("unexpected"),&AtomicBool::new(true)).is_err());
    }
}
