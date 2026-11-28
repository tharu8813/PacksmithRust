//! Blockstate rule inspector and bounded composite preview planning.
use crate::catalog::Entry;
use eframe::egui::{self,Color32};
use serde_json::Value;
use std::collections::{BTreeMap,BTreeSet};
const MAX_RULES:usize=512;
const MAX_CHOICES:usize=1024;
const MAX_CONDITION_NODES:usize=1024;
const MAX_DEPTH:usize=16;
type State=BTreeMap<String,String>;
type Domains=BTreeMap<String,BTreeSet<String>>;
#[derive(Clone,Debug,PartialEq,Eq)]
enum Condition{Always,Property(String,Vec<String>,bool),All(Vec<Condition>),Any(Vec<Condition>),Invalid}
impl Condition{
    fn matches(&self,state:&State)->Option<bool>{
        match self{
            Self::Always=>Some(true),Self::Invalid=>None,
            Self::Property(key,values,negated)=>state.get(key).map(|v|values.contains(v)!=*negated),
            Self::All(children)=>{
                let mut unknown=false;
                for c in children{match c.matches(state){Some(false)=>return Some(false),None=>unknown=true,_=>{}}}
                if unknown{None}else{Some(true)}
            },
            Self::Any(children)=>{
                let mut unknown=false;
                for c in children{match c.matches(state){Some(true)=>return Some(true),None=>unknown=true,_=>{}}}
                if unknown{None}else{Some(false)}
            }
        }
    }
    fn domains(&self,out:&mut Domains){
        match self{
            Self::Property(k,values,_)=>out.entry(k.clone()).or_default().extend(values.iter().cloned()),
            Self::All(children)|Self::Any(children)=>for c in children{c.domains(out);},
            _=>{}
        }
    }
}
fn prop(key:&str,raw:&str,negation:bool)->Condition{
    let (negated,raw)=if negation{raw.strip_prefix('!').map_or((false,raw),|s|(true,s))}else{(false,raw)};
    let values:Vec<_>=raw.split('|').map(str::to_owned).collect();
    if key.is_empty()||key.len()>128||raw.len()>512||values.len()>64||values.iter().any(|v|v.is_empty()||v.chars().any(|c|c.is_whitespace()||c=='!'||c=='='||c==',')){return Condition::Invalid;}
    Condition::Property(key.into(),values,negated)
}
fn variant(key:&str)->Condition{
    if key.is_empty(){return Condition::Always;}
    if key.len()>4096{return Condition::Invalid;}
    let mut children=Vec::new();let mut keys=BTreeSet::new();
    for term in key.split(','){
        let Some((k,v))=term.split_once('=')else{return Condition::Invalid;};
        if !keys.insert(k)||children.len()>=64||v.contains('|'){return Condition::Invalid;}
        children.push(prop(k,v,false));
    }
    Condition::All(children)
}
fn multipart(value:&Value,depth:usize,budget:&mut usize)->Condition{
    if depth>=MAX_DEPTH||*budget==0{return Condition::Invalid;}
    *budget-=1;
    let Some(o)=value.as_object()else{return Condition::Invalid;};
    if o.is_empty(){return Condition::Invalid;}
    if o.contains_key("OR")||o.contains_key("AND"){
        if o.len()!=1{return Condition::Invalid;}
        let is_or=o.contains_key("OR");let key=if is_or{"OR"}else{"AND"};
        let Some(children)=o[key].as_array().filter(|a|!a.is_empty()&&a.len()<=MAX_CONDITION_NODES)else{return Condition::Invalid;};
        let children=children.iter().map(|v|multipart(v,depth+1,budget)).collect();
        if is_or{Condition::Any(children)}else{Condition::All(children)}
    }else{
        if o.len()>64{return Condition::Invalid;}
        Condition::All(o.iter().map(|(k,v)|{
            if *budget==0{return Condition::Invalid;}*budget-=1;
            match v.as_str(){Some(v)=>prop(k,v,true),None=>Condition::Invalid}
        }).collect())
    }
}
fn valid_condition(c:&Condition)->bool{
    match c{Condition::Invalid=>false,Condition::All(v)|Condition::Any(v)=>v.iter().all(valid_condition),_=>true}
}
#[derive(Clone,Debug)]
struct Choice{model:String,target:Option<String>,x:u64,y:u64,uvlock:bool,weight:u64,valid:bool}
fn choice(v:&Value)->Choice{
    let model=v["model"].as_str().unwrap_or("").to_owned();
    let target=crate::references::target(&model,"models","json");
    let angle=|key:&str|match v.get(key){None=>Some(0),Some(n)=>n.as_u64().filter(|n|[0,90,180,270].contains(n))};
    let x=angle("x");let y=angle("y");
    let uvlock=match v.get("uvlock"){None=>Some(false),Some(v)=>v.as_bool()};
    let weight=match v.get("weight"){None=>Some(1),Some(v)=>v.as_u64().filter(|n|*n>0&&*n<=i32::MAX as u64)};
    let valid=v.is_object()&&target.is_some()&&x.is_some()&&y.is_some()&&uvlock.is_some()&&weight.is_some();
    Choice{model,target,x:x.unwrap_or(0),y:y.unwrap_or(0),uvlock:uvlock.unwrap_or(false),weight:weight.unwrap_or(0),valid}
}
pub(crate) fn valid_variant_key(key:&str)->bool{valid_condition(&variant(key))}
pub(crate) fn valid_multipart_condition(value:&Value)->bool{let mut budget=MAX_CONDITION_NODES;valid_condition(&multipart(value,0,&mut budget))}
pub(crate) fn valid_model_choice(value:&Value)->bool{choice(value).valid}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Kind{Variant,Multipart}
struct Rule{kind:Kind,label:String,condition:Condition,choices:Vec<Choice>}
#[derive(Default)]
struct Analysis{rules:Vec<Rule>,domains:Domains,issues:Vec<String>,truncated:bool}
impl Analysis{
    fn push(&mut self,kind:Kind,label:String,condition:Condition,value:&Value,remaining:&mut usize){
        if self.rules.len()>=MAX_RULES{self.truncated=true;return;}
        let mut choices=Vec::new();
        if let Some(a)=value.as_array(){
            for v in a.iter().take(*remaining){choices.push(choice(v));}
            if a.len()>*remaining{self.truncated=true;}
            *remaining=remaining.saturating_sub(choices.len());
        }else if *remaining>0{choices.push(choice(value));*remaining-=1;}else{self.truncated=true;}
        if !valid_condition(&condition){self.issues.push(format!("{label}: invalid/unsupported condition"));}
        if choices.is_empty()||choices.iter().any(|c|!c.valid){self.issues.push(format!("{label}: invalid/empty model choice"));}
        if valid_condition(&condition){condition.domains(&mut self.domains);}
        self.rules.push(Rule{kind,label,condition,choices});
    }
}
fn analyze(root:&Value)->Analysis{
    let mut a=Analysis::default();let mut remaining=MAX_CHOICES;let mut budget=MAX_CONDITION_NODES;
    if !root.is_object(){a.issues.push("Root must be an object".into());return a;}
    if root.get("variants").is_some()&&root.get("multipart").is_some(){a.issues.push("Both variants and multipart present; inspect independently".into());}
    if let Some(v)=root.get("variants"){
        if let Some(o)=v.as_object(){
            if o.len()>MAX_RULES{a.truncated=true;}
            for (k,v) in o.iter().take(MAX_RULES){a.push(Kind::Variant,if k.is_empty(){"기본 상태".into()}else{k.chars().take(160).collect()},variant(k),v,&mut remaining);}
        }else{a.issues.push("variants must be an object".into());}
    }
    if let Some(v)=root.get("multipart"){
        if let Some(parts)=v.as_array(){
            let limit=MAX_RULES.saturating_sub(a.rules.len());
            if parts.len()>limit{a.truncated=true;}
            for (i,p) in parts.iter().take(limit).enumerate(){
                let c=if !p.is_object(){Condition::Invalid}else{p.get("when").map_or(Condition::Always,|v|multipart(v,0,&mut budget))};
                a.push(Kind::Multipart,format!("Multipart {}",i+1),c,&p["apply"],&mut remaining);
            }
        }else{a.issues.push("multipart must be an array".into());}
    }
    if root.get("variants").is_none()&&root.get("multipart").is_none(){a.issues.push("No variants or multipart".into());}
    a
}
pub fn supported(name:&str)->bool{
    let mut p=name.splitn(3,'/');
    p.next()==Some("assets")&&p.next().is_some()&&p.next().is_some_and(|s|s.starts_with("blockstates/")&&s.ends_with(".json"))
}
fn describe(c:&Condition)->String{
    match c{
        Condition::Always=>"항상".into(),Condition::Invalid=>"잘못된 조건".into(),
        Condition::Property(k,v,neg)=>format!("{k}={}{}",if *neg{"!"}else{""},v.join("|")),
        Condition::All(v)|Condition::Any(v)=>{
            let separator=if matches!(c,Condition::All(_)){" AND "}else{" OR "};
            format!("({})",v.iter().map(describe).collect::<Vec<_>>().join(separator))
        }
    }
}
#[derive(Clone,Debug)]
pub struct Part{pub path:String,pub x:u64,pub y:u64,pub uvlock:bool}
#[derive(Clone,Debug)]
pub struct Plan{pub source:String,pub state:State,pub seed:u64,pub parts:Vec<Part>}
const MAX_PARTS:usize=32;
fn sample(seed:u64,rule:usize)->u64{
    // Stable preview-specific SplitMix64, not Minecraft position-seeded random.
    let mut x=seed.wrapping_add((rule as u64).wrapping_mul(0x9e3779b97f4a7c15)).wrapping_add(0x9e3779b97f4a7c15);
    x=(x^(x>>30)).wrapping_mul(0xbf58476d1ce4e5b9);
    x=(x^(x>>27)).wrapping_mul(0x94d049bb133111eb);
    x^(x>>31)
}
fn plan(name:&str,a:&Analysis,state:&State,seed:u64)->anyhow::Result<Plan>{
    use anyhow::bail;
    if a.truncated||!a.issues.is_empty(){bail!("Resolve invalid/truncated blockstate rules first");}
    let mut parts=Vec::new();let mut variants=0;
    for (i,r) in a.rules.iter().enumerate(){
        match r.condition.matches(state){
            None=>bail!("Set all required state properties before preview"),
            Some(false)=>continue,
            Some(true)=>{}
        }
        if r.kind==Kind::Variant{variants+=1;if variants>1{bail!("Multiple variants match");}}
        if parts.len()>=MAX_PARTS{bail!("Preview supports at most 32 matched parts");}
        let total=r.choices.iter().map(|c|c.weight).sum::<u64>();
        if total==0{bail!("No weighted model choice");}
        let mut ticket=sample(seed,i)%total;
        let c=r.choices.iter().find(|c|{if ticket<c.weight{true}else{ticket-=c.weight;false}}).ok_or_else(||anyhow::anyhow!("Invalid weight"))?;
        parts.push(Part{path:c.target.clone().ok_or_else(||anyhow::anyhow!("Invalid model target"))?,x:c.x,y:c.y,uvlock:c.uvlock});
    }
    if a.rules.iter().any(|r|r.kind==Kind::Variant)&&variants!=1{bail!("No variant matches");}
    if parts.is_empty(){bail!("No matching model parts");}
    Ok(Plan{source:name.into(),state:state.clone(),seed,parts})
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Selection{pub source:String,pub state:State,pub seed:u64}
pub struct Request{pub selection:Selection,pub open:bool}
pub fn resolve_selection(root:&Value,selection:&Selection)->anyhow::Result<Plan>{
    plan(&selection.source,&analyze(root),&selection.state,selection.seed)
}
pub fn show(ui:&mut egui::Ui,project:&std::path::Path,name:&str,root:&Value,entries:&[Entry],go:&mut Option<String>,preview:&mut Option<String>,composite:&mut Option<Request>){
    egui::CollapsingHeader::new("블록 상태 분석").default_open(true).show(ui,|ui|{
        let a=analyze(root);
        ui.weak("현재 JSON 기준 · 게임 레지스트리가 아닌 파일에서 추론한 상태입니다.");
        let id=ui.id().with((project,name,"state_filters"));
        let mut state=ui.ctx().data_mut(|d|d.get_temp::<State>(id)).unwrap_or_default();
        state.retain(|k,_|a.domains.contains_key(k));
        ui.horizontal_wrapped(|ui|{
            if ui.button("상태 초기화").clicked(){state.clear();}
            ui.label(format!("규칙 {}개 · 속성 {}개",a.rules.len(),a.domains.len()));
        });
        // Unknown/unset properties stay unknown, never silently select a default.
        egui::ScrollArea::vertical().id_salt((name,"state_values")).max_height(125.).show(ui,|ui|{
            for (k,values) in &a.domains{
                ui.horizontal_wrapped(|ui|{
                    ui.label(k);
                    let mut value=state.get(k).cloned().unwrap_or_default();
                    egui::ComboBox::from_id_salt((name,k)).selected_text(if value.is_empty(){"미지정"}else{&value}).show_ui(ui,|ui|{
                        ui.selectable_value(&mut value,String::new(),"미지정");
                        for v in values{ui.selectable_value(&mut value,v.clone(),v);}
                    });
                    ui.add(egui::TextEdit::singleline(&mut value).desired_width(85.).char_limit(128).hint_text("직접 입력"));
                    if value.is_empty(){state.remove(k);}else{state.insert(k.clone(),value);}
                });
            }
        });
        ui.ctx().data_mut(|d|d.insert_temp(id,state.clone()));
        let mut matched=0;let mut uncertain=0;let mut variants=0;
        for r in &a.rules{
            match if valid_condition(&r.condition){r.condition.matches(&state)}else{None}{
                Some(true)=>{matched+=1;if r.kind==Kind::Variant{variants+=1;}},
                None=>uncertain+=1,_=>{}
            }
        }
        ui.label(format!("조건 일치 {matched}개 · 미확정 {uncertain}개"));
        if variants>1{ui.colored_label(Color32::YELLOW,"여러 variant 일치 · 상태 정의를 확인하세요.");}
        if a.truncated{ui.colored_label(Color32::YELLOW,"분석 한도 도달 · 결과는 일부만 표시됩니다.");}
        let seed_id=ui.id().with((project,name,"preview_seed"));
        let mut seed=ui.ctx().data_mut(|d|d.get_temp::<u64>(seed_id)).unwrap_or(0);
        ui.horizontal_wrapped(|ui|{
            ui.label("미리보기 시드");ui.add(egui::DragValue::new(&mut seed).speed(1.));
            if ui.button("다른 후보").clicked(){seed=seed.wrapping_add(1);}
        });
        ui.ctx().data_mut(|d|d.insert_temp(seed_id,seed));
        let planned=plan(name,&a,&state,seed);
        if let Err(e)=&planned{ui.weak(e.to_string());}
        if let Ok(p)=&planned{
            ui.label(format!("합성 대상 {}개",p.parts.len()));
            if p.parts.iter().any(|p|p.uvlock){ui.weak("UV Lock 보정 사용 · 실제 게임과의 일치 여부는 검증 필요");}
        }
        let open=ui.button("블록 상태 3D 미리보기 열기 / 갱신").clicked();
        *composite=Some(Request{selection:Selection{source:name.into(),state:state.clone(),seed},open});
        let filter_id=ui.id().with((project,name,"matched_only"));
        let mut only=ui.ctx().data_mut(|d|d.get_temp::<bool>(filter_id)).unwrap_or(false);
        ui.checkbox(&mut only,"불일치 규칙 숨기기");
        ui.ctx().data_mut(|d|d.insert_temp(filter_id,only));
        let known:BTreeSet<_>=entries.iter().map(|e|e.name.as_str()).collect();
        egui::ScrollArea::vertical().id_salt((name,"state_rules")).max_height(300.).show(ui,|ui|{
            for (i,r) in a.rules.iter().enumerate(){
                let result=if valid_condition(&r.condition){r.condition.matches(&state)}else{None};
                if only&&result==Some(false){continue;}
                ui.push_id(i,|ui|{
                    ui.group(|ui|{
                        ui.horizontal_wrapped(|ui|{
                            ui.strong(&r.label);
                            ui.weak(match r.kind{Kind::Variant=>"Variant",Kind::Multipart=>"Multipart"});
                            match result{Some(true)=>{ui.colored_label(Color32::LIGHT_GREEN,"일치");},Some(false)=>{ui.weak("불일치");},None=>{ui.colored_label(Color32::YELLOW,"미확정");}}
                        });
                        if r.kind==Kind::Multipart{ui.label(describe(&r.condition).chars().take(500).collect::<String>());}
                        let total=r.choices.iter().filter(|c|c.valid).map(|c|c.weight).sum::<u64>();
                        for c in &r.choices{
                            ui.horizontal_wrapped(|ui|{
                                ui.label(&c.model);
                                if c.valid{
                                    ui.weak(format!("X {}° · Y {}° · UV lock {} · 가중치 {}",c.x,c.y,c.uvlock,c.weight));
                                    if total>0&&r.choices.iter().all(|c|c.valid)&&r.choices.len()>1{ui.weak(format!("표시 후보 비율 {:.1}%",100.*c.weight as f64/total as f64));}
                                }else{ui.colored_label(Color32::YELLOW,"잘못된 모델 설정");}
                                if let Some(path)=&c.target{
                                    let exists=known.contains(path.as_str());
                                    if ui.add_enabled(exists,egui::Button::new("모델 열기")).clicked(){*go=Some(path.clone());}
                                    if ui.add_enabled(exists,egui::Button::new("3D 작업 공간")).clicked(){*preview=Some(path.clone());}
                                    if !exists{ui.colored_label(Color32::YELLOW,"카탈로그에 없음");}
                                }
                            });
                        }
                    });
                });
            }
        });
        if !a.issues.is_empty(){ui.collapsing(format!("진단 {}건",a.issues.len()),|ui|{
            egui::ScrollArea::vertical().id_salt((name,"state_issues")).max_height(90.).show(ui,|ui|{for issue in &a.issues{ui.colored_label(Color32::YELLOW,issue);}});
        });}
        ui.weak("3D 작업 공간은 원본 모델을 엽니다. 블록 상태 미리보기는 읽기 전용이며 열린 창에서 자동 갱신됩니다.");
    });
}
#[cfg(test)]
mod tests{
    use super::*;use serde_json::json;
    fn state(items:&[(&str,&str)])->State{items.iter().map(|(k,v)|(k.to_string(),v.to_string())).collect()}
    #[test]fn variants_default_partial_and_overlap(){
        let a=analyze(&json!({"variants":{"":{"model":"block/default"},"facing=north,lit=true":{"model":"custom:block/lit","y":90,"uvlock":true}}}));
        assert_eq!(a.rules.len(),2);assert_eq!(a.rules[0].condition.matches(&State::new()),Some(true));
        assert_eq!(a.rules[1].condition.matches(&state(&[("facing","north")])),None);
        assert_eq!(a.rules[1].condition.matches(&state(&[("facing","north"),("lit","true")])),Some(true));
        assert_eq!(a.rules[1].choices[0].target.as_deref(),Some("assets/custom/models/block/lit.json"));
    }
    #[test]fn nested_multipart_and_or_negation(){
        let a=analyze(&json!({"multipart":[{"when":{"AND":[{"OR":[{"north":"true"},{"south":"true"}]},{"waterlogged":"!true"}]},"apply":{"model":"block/side"}},{"apply":{"model":"block/base"}}]}));
        let c=&a.rules[0].condition;
        assert_eq!(c.matches(&state(&[("north","true"),("waterlogged","false")])),Some(true));
        assert_eq!(c.matches(&state(&[("north","true"),("waterlogged","true")])),Some(false));
        assert_eq!(c.matches(&state(&[("north","false"),("waterlogged","false")])),None);
        assert_eq!(a.rules[1].condition.matches(&State::new()),Some(true));
    }
    #[test]fn weighted_choices_and_invalid_diagnostics(){
        let a=analyze(&json!({"variants":{"":[{"model":"block/a","weight":3},{"model":"block/b","weight":1},{"model":"../bad","x":45,"weight":0}]}}));
        assert!(a.rules[0].choices[0].valid);assert_eq!(a.rules[0].choices[0].weight,3);
        assert!(!a.rules[0].choices[2].valid);assert!(!a.issues.is_empty());
    }
    #[test]fn pipe_values_and_bad_conditions(){
        let a=analyze(&json!({"multipart":[{"when":{"facing":"north|south"},"apply":{"model":"block/a"}},{"when":{"OR":[],"lit":"true"},"apply":{"model":"block/b"}}]}));
        assert_eq!(a.rules[0].condition.matches(&state(&[("facing","south")])),Some(true));
        assert!(!valid_condition(&a.rules[1].condition));
        assert!(!valid_condition(&variant("a=b,a=c")));
    }
    #[test]fn bounded_rules_choices_and_condition_depth(){
        let a=analyze(&json!({"multipart":vec![json!({"apply":{"model":"block/a"}});MAX_RULES+1]}));
        assert!(a.truncated);assert_eq!(a.rules.len(),MAX_RULES);
        let a=analyze(&json!({"variants":{"":vec![json!({"model":"block/a"});MAX_CHOICES+1]}}));
        assert!(a.truncated);assert_eq!(a.rules[0].choices.len(),MAX_CHOICES);
        let mut deep=json!({"a":"b"});for _ in 0..MAX_DEPTH{deep=json!({"AND":[deep]});}
        let mut budget=MAX_CONDITION_NODES;assert!(!valid_condition(&multipart(&deep,0,&mut budget)));
    }

    #[test]fn composite_plan_is_seeded_and_combines_matching_parts(){
        let a=analyze(&json!({"multipart":[{"apply":[{"model":"block/a","weight":3},{"model":"block/b"}]},{"when":{"north":"true"},"apply":{"model":"block/side","y":90,"uvlock":true}}]}));
        let s=state(&[("north","true")]);
        let p=plan("test",&a,&s,7).unwrap();let q=plan("test",&a,&s,7).unwrap();
        assert_eq!(p.parts.len(),2);assert_eq!(p.parts[0].path,q.parts[0].path);
        assert_eq!(p.parts[1].y,90);assert!(p.parts[1].uvlock);
        assert!(plan("test",&a,&State::new(),0).is_err());
        let mut counts=[0;2];for seed in 0..1000{
            let p=plan("test",&a,&s,seed).unwrap();counts[if p.parts[0].path.ends_with("/a.json"){0}else{1}]+=1;
        }
        assert!(counts[0]>650&&counts[0]<850);
    }
    #[test]fn rejects_ambiguous_and_incomplete_variants(){
        let a=analyze(&json!({"variants":{"":{"model":"block/a"},"facing=north":{"model":"block/b"}}}));
        assert!(plan("test",&a,&state(&[("facing","north")]),0).is_err());
        assert!(plan("test",&a,&State::new(),0).is_err());
    }
}
