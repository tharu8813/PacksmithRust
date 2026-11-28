//! Bounded modern item definition inspector; branch inputs are manual, not game state.
use crate::{catalog::Entry,references};
use eframe::egui::{self,Color32};
use serde_json::Value;
use std::{collections::{BTreeMap,BTreeSet},path::Path};
use anyhow::{bail,Context,Result};
const MAX_NODES:usize=256;
const MAX_DEPTH:usize=24;
const MAX_CHILDREN:usize=128;
type Inputs=BTreeMap<String,String>;
#[derive(Debug)]
enum Kind{
    Model(String),Empty,Special(Option<String>),Unsupported(String),
    Composite(Vec<Node>),Condition{property:String,yes:Box<Node>,no:Box<Node>},
    Select{property:String,cases:Vec<(Vec<String>,Node)>,fallback:Option<Box<Node>>},
    Range{property:String,scale:f32,entries:Vec<(f32,Node)>,fallback:Option<Box<Node>>},
}
#[derive(Debug)]
struct Node{path:String,kind:Kind,params:String,transformation:bool,tints:bool}
fn resource_type(v:&Value)->Result<&str>{
    let s=v["type"].as_str().context("Missing node type")?;
    Ok(s.strip_prefix("minecraft:").unwrap_or(s))
}
fn property(v:&Value)->Result<String>{
    let s=v["property"].as_str().filter(|s|!s.is_empty()&&s.len()<=256).context("Missing/invalid property")?;
    Ok(s.into())
}
fn number(v:&Value)->Result<f32>{
    let n=v.as_f64().context("Expected number")? as f32;
    if !n.is_finite(){bail!("Non-finite number");}Ok(n)
}
fn model(v:&Value)->Result<String>{
    v.as_str().and_then(|s|references::target(s,"models","json")).context("Invalid model resource ID")
}
fn parse(v:&Value,path:String,depth:usize,budget:&mut usize)->Result<Node>{
    if depth>=MAX_DEPTH||*budget==0{bail!("Item node depth/count limit reached");}
    *budget-=1;
    let o=v.as_object().context("Item node must be an object")?;
    let ty=resource_type(v)?;
    let mut child=|v:&Value,key:&str|parse(v,format!("{path}/{key}"),depth+1,budget);
    let kind=match ty{
        "model"=>Kind::Model(model(&v["model"])?),
        "empty"=>Kind::Empty,
        "special"=>Kind::Special(v.get("base").map(model).transpose()?),
        "composite"=>{
            let arr=v["models"].as_array().filter(|a|a.len()<=MAX_CHILDREN).context("Invalid composite models")?;
            let mut nodes=Vec::new();for (i,v) in arr.iter().enumerate(){nodes.push(child(v,&format!("models/{i}"))?);}
            Kind::Composite(nodes)
        },
        "condition"=>Kind::Condition{property:property(v)?,yes:Box::new(child(&v["on_true"],"on_true")?),no:Box::new(child(&v["on_false"],"on_false")?)},
        "select"=>{
            let arr=v["cases"].as_array().filter(|a|a.len()<=MAX_CHILDREN).context("Invalid select cases")?;
            let mut seen=BTreeSet::new();let mut cases=Vec::new();
            for (i,c) in arr.iter().enumerate(){
                let values=if let Some(s)=c["when"].as_str(){vec![s.to_owned()]}else{
                    let a=c["when"].as_array().filter(|a|!a.is_empty()&&a.len()<=MAX_CHILDREN).context("Only string/string-array select cases supported")?;
                    a.iter().map(|v|v.as_str().map(str::to_owned).context("Only string select values supported")).collect::<Result<Vec<_>>>()?
                };
                for s in &values{if !seen.insert(s.clone()){bail!("Duplicate select case value");}}
                cases.push((values,child(&c["model"],&format!("cases/{i}"))?));
            }
            let fallback=v.get("fallback").map(|f|child(f,"fallback").map(Box::new)).transpose()?;
            Kind::Select{property:property(v)?,cases,fallback}
        },
        "range_dispatch"=>{
            let scale=v.get("scale").map(number).transpose()?.unwrap_or(1.);
            let arr=v["entries"].as_array().filter(|a|a.len()<=MAX_CHILDREN).context("Invalid range entries")?;
            let mut entries=Vec::new();
            for (i,e) in arr.iter().enumerate(){entries.push((number(&e["threshold"])?,child(&e["model"],&format!("entries/{i}"))?));}
            entries.sort_by(|a,b|a.0.total_cmp(&b.0));
            if entries.windows(2).any(|a|a[0].0==a[1].0){bail!("Duplicate range thresholds");}
            let fallback=v.get("fallback").map(|f|child(f,"fallback").map(Box::new)).transpose()?;
            Kind::Range{property:property(v)?,scale,entries,fallback}
        },
        _=>Kind::Unsupported(ty.into()),
    };
    let params=o.iter().filter(|(k,_)|!matches!(k.as_str(),"type"|"property"|"model"|"models"|"on_true"|"on_false"|"cases"|"entries"|"fallback"|"scale"|"base"|"tints"|"transformation")).map(|(k,v)|format!("{k}={v}")).collect::<Vec<_>>().join(" · ").chars().take(500).collect();
    Ok(Node{path,kind,params,transformation:v.get("transformation").is_some(),tints:v.get("tints").is_some()})
}
fn definition(root:&Value)->Result<Node>{
    if !root.is_object(){bail!("Item definition must be an object");}
    if serde_json::to_vec(root)?.len()>2*1024*1024{bail!("Item definition exceeds 2 MiB");}
    let mut budget=MAX_NODES;parse(&root["model"],"model".into(),0,&mut budget)
}
pub(crate) fn validate(root:&Value)->Result<()>{definition(root).map(|_|())}
#[derive(Debug,PartialEq,Eq)]
enum Leaf{Model(String),Empty,Unknown(String),Missing(String),Special(Option<String>),Unsupported(String)}
fn evaluate(n:&Node,inputs:&Inputs,out:&mut Vec<Leaf>,active:&mut BTreeSet<String>){
    active.insert(n.path.clone());
    let input=inputs.get(&n.path).map(String::as_str);
    match &n.kind{
        Kind::Model(p)=>out.push(Leaf::Model(p.clone())),
        Kind::Empty=>out.push(Leaf::Empty),
        Kind::Special(p)=>out.push(Leaf::Special(p.clone())),
        Kind::Unsupported(t)=>out.push(Leaf::Unsupported(t.clone())),
        Kind::Composite(nodes)=>for child in nodes{evaluate(child,inputs,out,active);},
        Kind::Condition{yes,no,..}=>match input{
            Some("true")=>evaluate(yes,inputs,out,active),
            Some("false")=>evaluate(no,inputs,out,active),
            _=>out.push(Leaf::Unknown(n.path.clone()))
        },
        Kind::Select{cases,fallback,..}=>{
            if let Some(input)=input{
                let matched=cases.iter().find(|(values,_)|values.iter().any(|v|v==input)).map(|(_,node)|node).or(fallback.as_deref());
                if let Some(c)=matched{evaluate(c,inputs,out,active);}else{out.push(Leaf::Missing(n.path.clone()));}
            }else{out.push(Leaf::Unknown(n.path.clone()));}
        },
        Kind::Range{scale,entries,fallback,..}=>{
            if let Some(value)=input.and_then(|s|s.parse::<f32>().ok()).map(|v|v*scale).filter(|v|v.is_finite()){
                let matched=entries.iter().rev().find(|(t,_)|*t<=value).map(|(_,node)|node).or(fallback.as_deref());
                if let Some(c)=matched{evaluate(c,inputs,out,active);}else{out.push(Leaf::Missing(n.path.clone()));}
            }else{out.push(Leaf::Unknown(n.path.clone()));}
        }
    }
}
fn links(ui:&mut egui::Ui,path:&str,known:&BTreeSet<&str>,go:&mut Option<String>,preview:&mut Option<String>){
    ui.horizontal_wrapped(|ui|{
        ui.label(path);
        let exists=known.contains(path);
        if ui.add_enabled(exists,egui::Button::new("모델 열기")).clicked(){*go=Some(path.into());}
        if ui.add_enabled(exists,egui::Button::new("3D 작업 공간")).clicked(){*preview=Some(path.into());}
        if !exists{ui.colored_label(Color32::YELLOW,"카탈로그에 없음");}
    });
}
fn node_ui(ui:&mut egui::Ui,n:&Node,inputs:&mut Inputs,active:&BTreeSet<String>,depth:usize){
    ui.push_id(&n.path,|ui|{
        let label=match &n.kind{Kind::Model(_)=>"Model",Kind::Empty=>"Empty",Kind::Special(_)=>"Special",Kind::Unsupported(_)=>"Unsupported",Kind::Composite(_)=>"Composite",Kind::Condition{..}=>"Condition",Kind::Select{..}=>"Select",Kind::Range{..}=>"Range dispatch"};
        ui.horizontal_wrapped(|ui|{ui.strong(label);ui.weak(&n.path);if active.contains(&n.path){ui.colored_label(Color32::LIGHT_GREEN,"선택 경로");}});
        if !n.params.is_empty(){ui.weak(&n.params);}
        if n.transformation{ui.weak("transformation 있음 · 변환 렌더링 미지원");}
        if n.tints{ui.weak("tints 있음 · 색상 렌더링 미지원");}
        match &n.kind{
            Kind::Model(p)=>{ui.label(p);},
            Kind::Empty=>{ui.weak("표시할 모델 없음");},
            Kind::Special(p)=>{ui.weak(format!("특수 렌더러 미지원 · base: {}",p.as_deref().unwrap_or("없음")));},
            Kind::Unsupported(t)=>{ui.colored_label(Color32::YELLOW,format!("지원하지 않는 타입: {t}"));},
            Kind::Composite(children)=>{
                for child in children{ui.indent(&child.path,|ui|node_ui(ui,child,inputs,active,depth+1));}
            },
            Kind::Condition{property,yes,no}=>{
                ui.label(format!("{property} · 테스트 값"));
                let mut s=inputs.get(&n.path).cloned().unwrap_or_default();
                ui.horizontal_wrapped(|ui|{for (value,label) in [("","미지정"),("true","true"),("false","false")]{ui.selectable_value(&mut s,value.into(),label);}});
                if s.is_empty(){inputs.remove(&n.path);}else{inputs.insert(n.path.clone(),s);}
                for (label,child) in [("true",yes),("false",no)]{ui.indent(&child.path,|ui|{ui.weak(label);node_ui(ui,child,inputs,active,depth+1);});}
            },
            Kind::Select{property,cases,fallback}=>{
                ui.label(format!("{property} · 테스트 문자열"));
                let mut s=inputs.get(&n.path).cloned();
                let mut value=s.clone().unwrap_or_default();
                ui.horizontal_wrapped(|ui|{
                    let changed=ui.add(egui::TextEdit::singleline(&mut value).desired_width(150.).char_limit(256)).changed();
                    let assign=ui.button("값 지정").clicked();
                    if changed||assign{s=Some(value.clone());}
                    if ui.button("미지정").clicked(){s=None;}
                });
                for (values,child) in cases{
                    ui.indent(&child.path,|ui|{
                        ui.horizontal_wrapped(|ui|{for val in values{if ui.small_button(val).clicked(){s=Some(val.clone());}}});
                        node_ui(ui,child,inputs,active,depth+1);
                    });
                }
                if let Some(s)=s{inputs.insert(n.path.clone(),s);}else{inputs.remove(&n.path);}
                if let Some(child)=fallback{ui.indent(&child.path,|ui|{ui.weak("fallback");node_ui(ui,child,inputs,active,depth+1);});}
            },
            Kind::Range{property,scale,entries,fallback}=>{
                ui.label(format!("{property} · 배율 {scale}"));
                let mut s=inputs.get(&n.path).cloned().unwrap_or_default();
                ui.horizontal_wrapped(|ui|{
                    ui.add(egui::TextEdit::singleline(&mut s).hint_text("미지정 / 숫자").desired_width(130.).char_limit(64));
                    if ui.button("초기화").clicked(){s.clear();}
                });
                if s.is_empty(){inputs.remove(&n.path);}else{inputs.insert(n.path.clone(),s);}
                for (threshold,child) in entries{
                    ui.indent(&child.path,|ui|{ui.weak(format!("값 ≥ {threshold}"));node_ui(ui,child,inputs,active,depth+1);});
                }
                if let Some(child)=fallback{ui.indent(&child.path,|ui|{ui.weak("fallback");node_ui(ui,child,inputs,active,depth+1);});}
            }
        }
        if depth==0{ui.separator();}
    });
}
pub fn supported(name:&str)->bool{
    let mut p=name.splitn(3,'/');
    p.next()==Some("assets")&&p.next().is_some()&&p.next().is_some_and(|s|s.starts_with("items/")&&s.ends_with(".json"))
}
pub fn show(ui:&mut egui::Ui,project:&Path,name:&str,root:&Value,entries:&[Entry],go:&mut Option<String>,preview:&mut Option<String>){
    egui::CollapsingHeader::new("아이템 모델 정의 분석").default_open(true).show(ui,|ui|{
        ui.weak("1.21.4+ 기본 분기 형식 · 수동 테스트 값 · 게임 상태 시뮬레이션 아님");
        let node=match definition(root){Ok(n)=>n,Err(e)=>{ui.colored_label(Color32::YELLOW,format!("분석 실패: {e:#}"));return;}};
        let id=ui.id().with((project,name,"item_inputs"));
        // Store definition identity with inputs to avoid reusing values for a changed branch path.
        let mut inputs=ui.ctx().data_mut(|d|d.get_temp::<(Value,Inputs)>(id)).filter(|(v,_)|v==root).map(|(_,i)|i).unwrap_or_default();
        if ui.button("테스트 값 초기화").clicked(){inputs.clear();}
        let mut leaves=Vec::new();let mut active=BTreeSet::new();evaluate(&node,&inputs,&mut leaves,&mut active);
        egui::ScrollArea::vertical().id_salt((name,"item_tree")).max_height(310.).show(ui,|ui|node_ui(ui,&node,&mut inputs,&active,0));
        leaves.clear();active.clear();evaluate(&node,&inputs,&mut leaves,&mut active);
        ui.ctx().data_mut(|d|d.insert_temp(id,(root.clone(),inputs)));
        let known:BTreeSet<_>=entries.iter().map(|e|e.name.as_str()).collect();
        ui.strong("선택된 결과");
        egui::ScrollArea::vertical().id_salt((name,"item_result")).max_height(150.).show(ui,|ui|{
            for leaf in leaves{
                match leaf{
                    Leaf::Model(p)=>links(ui,&p,&known,go,preview),
                    Leaf::Empty=>{ui.weak("Empty · 의도적으로 표시 없음");},
                    Leaf::Unknown(p)=>{ui.colored_label(Color32::YELLOW,format!("미지정 / 잘못된 테스트 값: {p}"));},
                    Leaf::Missing(p)=>{ui.colored_label(Color32::YELLOW,format!("일치 조건 및 fallback 없음: {p}"));},
                    Leaf::Special(p)=>{ui.colored_label(Color32::YELLOW,"특수 모델 미지원 · base만 열 수 있음");if let Some(p)=p{links(ui,&p,&known,go,preview);}},
                    Leaf::Unsupported(t)=>{ui.colored_label(Color32::YELLOW,format!("미지원 모델 타입: {t}"));}
                }
            }
        });
        ui.weak("3D 작업 공간은 개별 원본 모델만 표시합니다. 합성, tint, transformation, generated 및 특수 렌더러는 별도 개발 대상입니다.");
    });
}
#[cfg(test)]
mod tests{
    use super::*;use serde_json::json;
    fn eval(root:Value,values:&[(&str,&str)])->Vec<Leaf>{
        let node=definition(&root).unwrap();let inputs=values.iter().map(|(k,v)|(k.to_string(),v.to_string())).collect();
        let mut out=Vec::new();evaluate(&node,&inputs,&mut out,&mut BTreeSet::new());out
    }
    fn leaf(id:&str)->Leaf{Leaf::Model(format!("assets/minecraft/models/item/{id}.json"))}
    #[test]fn condition_and_unknown(){
        let v=json!({"model":{"type":"minecraft:condition","property":"minecraft:using_item","on_true":{"type":"model","model":"item/on"},"on_false":{"type":"model","model":"item/off"}}});
        assert_eq!(eval(v.clone(),&[]),vec![Leaf::Unknown("model".into())]);
        assert_eq!(eval(v.clone(),&[("model","true")]),vec![leaf("on")]);
        assert_eq!(eval(v,&[("model","false")]),vec![leaf("off")]);
    }
    #[test]fn select_string_array_empty_and_fallback(){
        let v=json!({"model":{"type":"select","property":"custom_model_data","cases":[{"when":["a","b",""],"model":{"type":"model","model":"item/a"}}],"fallback":{"type":"empty"}}});
        assert_eq!(eval(v.clone(),&[("model","b")]),vec![leaf("a")]);
        assert_eq!(eval(v.clone(),&[("model","")]),vec![leaf("a")]);
        assert_eq!(eval(v,&[("model","other")]),vec![Leaf::Empty]);
    }
    #[test]fn scaled_unsorted_range_exact_boundary_and_missing(){
        let v=json!({"model":{"type":"range_dispatch","property":"use_duration","scale":0.5,"entries":[{"threshold":2,"model":{"type":"model","model":"item/b"}},{"threshold":1,"model":{"type":"model","model":"item/a"}}]}});
        assert_eq!(eval(v.clone(),&[("model","4")]),vec![leaf("b")]);
        assert_eq!(eval(v.clone(),&[("model","3")]),vec![leaf("a")]);
        assert_eq!(eval(v.clone(),&[("model","0")]),vec![Leaf::Missing("model".into())]);
        assert_eq!(eval(v,&[("model","NaN")]),vec![Leaf::Unknown("model".into())]);
    }
    #[test]fn composite_and_special_are_distinct(){
        let v=json!({"model":{"type":"composite","models":[{"type":"model","model":"item/a"},{"type":"special","base":"item/b","model":{"type":"shield"}},{"type":"bundle/selected_item"}]}});
        assert_eq!(eval(v,&[]),vec![leaf("a"),Leaf::Special(Some("assets/minecraft/models/item/b.json".into())),Leaf::Unsupported("bundle/selected_item".into())]);
    }
    #[test]fn duplicate_invalid_and_depth_rejected(){
        assert!(definition(&json!({"model":{"type":"model","model":"../bad"}})).is_err());
        assert!(definition(&json!({"model":{"type":"range_dispatch","property":"x","entries":[{"threshold":0,"model":{"type":"empty"}},{"threshold":0,"model":{"type":"empty"}}]}})).is_err());
        assert!(definition(&json!({"model":{"type":"select","property":"x","cases":[{"when":["a","a"],"model":{"type":"empty"}}]}})).is_err());
        let mut n=json!({"type":"empty"});for _ in 0..MAX_DEPTH{n=json!({"type":"composite","models":[n]});}
        assert!(definition(&json!({"model":n})).is_err());
    }
}
