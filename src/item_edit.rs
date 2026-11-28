//! Transactional modern item model authoring; unknown nodes/fields stay opaque.
use anyhow::{bail,Context,Result};
use eframe::egui::{self,Color32};
use serde_json::{json,Value};
use crate::catalog::Entry;
use std::{path::Path,sync::Arc};
const MAX_NODES:usize=256;
const MAX_DEPTH:usize=24;
const MAX_CHILDREN:usize=128;
const MAX_BYTES:usize=2*1024*1024;
const TYPES:[&str;6]=["model","empty","composite","condition","select","range_dispatch"];
fn ty(v:&Value)->&str{let s=v["type"].as_str().unwrap_or("?");s.strip_prefix("minecraft:").unwrap_or(s)}
fn empty()->Value{json!({"type":"minecraft:empty"})}
fn template(t:&str)->Value{
    match t{
        "model"=>json!({"type":"minecraft:model","model":"minecraft:item/apple"}),
        "composite"=>json!({"type":"minecraft:composite","models":[empty()]}),
        "condition"=>json!({"type":"minecraft:condition","property":"minecraft:using_item","on_true":empty(),"on_false":empty()}),
        "select"=>json!({"type":"minecraft:select","property":"minecraft:display_context","cases":[{"when":"gui","model":empty()}],"fallback":empty()}),
        "range_dispatch"=>json!({"type":"minecraft:range_dispatch","property":"minecraft:damage","entries":[{"threshold":0,"model":empty()}],"fallback":empty()}),
        _=>empty()
    }
}
fn wrapped(old:Value,t:&str)->Result<Value>{
    let mut node=template(t);
    match t{
        "composite"=>node["models"][0]=old,
        "condition"=>node["on_true"]=old,
        "select"|"range_dispatch"=>node["fallback"]=old,
        _=>bail!("Not a container type")
    }
    Ok(node)
}
#[derive(Clone,Debug)]
struct Row{path:String,depth:usize,label:String}
fn rows(v:&Value,path:&str,depth:usize,out:&mut Vec<Row>,overflow:&mut bool){
    if depth>=MAX_DEPTH||out.len()>=MAX_NODES{*overflow=true;return;}
    out.push(Row{path:path.into(),depth,label:ty(v).chars().take(80).collect()});
    let mut child=|suffix:&str,n:&Value|rows(n,&format!("{path}/{suffix}"),depth+1,out,overflow);
    match ty(v){
        "condition"=>{for k in ["on_true","on_false"]{if let Some(n)=v.get(k){child(k,n);}}},
        "composite"=>if let Some(a)=v["models"].as_array(){for (i,n) in a.iter().take(MAX_CHILDREN+1).enumerate(){child(&format!("models/{i}"),n);}},
        "select"|"range_dispatch"=>{
            let k=if ty(v)=="select"{"cases"}else{"entries"};
            if let Some(a)=v[k].as_array(){for (i,c) in a.iter().take(MAX_CHILDREN+1).enumerate(){if let Some(n)=c.get("model"){child(&format!("{k}/{i}/model"),n);}}}
            if let Some(n)=v.get("fallback"){child("fallback",n);}
        },
        _=>{}
    }
}
fn tree(v:&Value)->(Vec<Row>,bool){let mut out=Vec::new();let mut over=false;rows(v,"",0,&mut out,&mut over);(out,over)}
#[derive(Clone)]
struct Draft{
    expected:Arc<Option<Value>>,model:Value,selected:String,search:String,replace:Option<String>,error:Option<String>,
}
impl Draft{
    fn load(root:&Value)->Result<Self>{
        if !root.is_object(){bail!("Item definition must be an object");}
        if serde_json::to_vec(root)?.len()>MAX_BYTES{bail!("Definition exceeds 2 MiB");}
        let expected=root.get("model").cloned();
        let model=expected.clone().unwrap_or_else(||template("model"));
        if tree(&model).1{bail!("Model tree exceeds editor limits");}
        Ok(Self{expected:Arc::new(expected),model,selected:String::new(),search:String::new(),replace:None,error:None})
    }
    fn check(&self,root:&Value)->Result<()>{
        if !root.is_object()||root.get("model")!=self.expected.as_ref().as_ref(){bail!("Original model changed; reopen the draft");}Ok(())
    }
    fn apply(&self,root:&mut Value)->Result<()>{
        self.check(root)?;
        let mut next=root.clone();next["model"]=self.model.clone();
        crate::item_definition::validate(&next)?;
        *root=next;Ok(())
    }
    fn change(&mut self,f:impl FnOnce(&mut Value)->Result<()>)->Result<()>{
        let mut next=self.model.clone();
        let node=next.pointer_mut(&self.selected).context("Selected node missing")?;
        f(node)?;
        if tree(&next).1||serde_json::to_vec(&next)?.len()>MAX_BYTES{bail!("Item editor size/depth limit reached");}
        self.model=next;Ok(())
    }
}
fn text_field(ui:&mut egui::Ui,node:&mut Value,key:&str,label:&str,max:usize){
    let mut s=node[key].as_str().unwrap_or("").to_owned();
    ui.horizontal_wrapped(|ui|{
        ui.label(label);
        if ui.add(egui::TextEdit::singleline(&mut s).char_limit(max).desired_width(210.)).changed(){node[key]=json!(s);}
    });
}
fn number_field(ui:&mut egui::Ui,node:&mut Value,key:&str,label:&str,default:f64){
    let mut n=node[key].as_f64().unwrap_or(default);
    ui.horizontal(|ui|{
        ui.label(label);
        if ui.add(egui::DragValue::new(&mut n).speed(0.05).range(-1e9..=1e9).clamp_existing_to_range(false)).changed()&&n.is_finite(){node[key]=json!(n);}
    });
}
fn when_ui(ui:&mut egui::Ui,v:&mut Value){
    if let Some(s)=v.as_str(){
        let mut text=s.to_owned();let mut array=false;
        ui.horizontal_wrapped(|ui|{ui.label("when");ui.add(egui::TextEdit::singleline(&mut text).char_limit(256));array=ui.small_button("복수 값").clicked();});
        if array{*v=json!([text]);}else if text.as_str()!=s{*v=json!(text);}
    }else if let Some(a)=v.as_array_mut(){
        if a.iter().any(|x|!x.is_string())||a.len()>MAX_CHILDREN{ui.weak("구조화된 조건 값은 전체 JSON에서 편집하세요.");return;}
        let mut del=None;
        for (i,val) in a.iter_mut().enumerate(){
            ui.push_id(i,|ui|{
                let mut text=val.as_str().unwrap_or("").to_owned();
                ui.horizontal(|ui|{if ui.add(egui::TextEdit::singleline(&mut text).char_limit(256)).changed(){*val=json!(text);}if ui.small_button("삭제").clicked(){del=Some(i);}});
            });
        }
        if let Some(i)=del{if a.len()>1{a.remove(i);}}
        if ui.add_enabled(a.len()<MAX_CHILDREN,egui::Button::new("+ 값")).clicked(){a.push(json!(""));}
    }else{ui.weak("문자열 조건만 전용 폼에서 편집할 수 있습니다.");}
}
fn list_ui(ui:&mut egui::Ui,node:&mut Value,k:&str,selected:&str,jump:&mut Option<String>){
    let Some(a)=node.get_mut(k).and_then(Value::as_array_mut)else{ui.weak("배열 구조를 전체 JSON에서 수정하세요.");return;};
    if a.len()>MAX_CHILDREN{ui.weak("목록 편집 한도 초과");return;}
    let mut op=None;let count=a.len();
    for (i,v) in a.iter_mut().enumerate(){
        ui.push_id(i,|ui|{
            ui.group(|ui|{
                ui.horizontal_wrapped(|ui|{
                    let child=if k=="models"{&*v}else{&v["model"]};
                    if ui.button(format!("{} · {} 편집",i+1,ty(child))).clicked(){*jump=Some(format!("{selected}/{k}/{i}{}",if k=="models"{""}else{"/model"}));}
                    if ui.add_enabled(i>0,egui::Button::new("↑")).clicked(){op=Some((i,0));}
                    if ui.add_enabled(i+1<count,egui::Button::new("↓")).clicked(){op=Some((i,1));}
                    if ui.small_button("복제").clicked(){op=Some((i,2));}
                    if ui.small_button("삭제").clicked(){op=Some((i,3));}
                });
                if v.is_object()&&k=="cases"{when_ui(ui,&mut v["when"]);}
                if v.is_object()&&k=="entries"{number_field(ui,v,"threshold","임계값",0.);}
            });
        });
    }
    if let Some((i,op))=op{match op{
        0 if i>0=>a.swap(i,i-1),
        1 if i+1<a.len()=>a.swap(i,i+1),
        2 if a.len()<MAX_CHILDREN=>{let copy=a[i].clone();a.insert(i+1,copy);},
        3=>{a.remove(i);},
        _=>{}
    }}
    if ui.add_enabled(a.len()<MAX_CHILDREN,egui::Button::new("+ 하위 모델")).clicked(){
        a.push(match k{"models"=>empty(),"cases"=>json!({"when":"","model":empty()}),_=>json!({"threshold":0,"model":empty()})});
    }
}
fn node_ui(ui:&mut egui::Ui,node:&mut Value,selected:&str,search:&mut String,entries:&[Entry],jump:&mut Option<String>){
    let t=ty(node).to_owned();
    if !node.is_object(){ui.weak("잘못된 노드 · 명시적 타입 교체 또는 전체 JSON으로 수정하세요.");return;}
    match t.as_str(){
        "model"=>{
            let mut model=node["model"].as_str().unwrap_or("").to_owned();let before=model.clone();
            crate::variants_edit::model_picker(ui,&mut model,search,entries);
            if model!=before{node["model"]=json!(model);}
        },
        "empty"=>{ui.weak("표시 없음");},
        "composite"=>list_ui(ui,node,"models",selected,jump),
        "condition"=>{
            text_field(ui,node,"property","조건 속성",256);
            for k in ["on_true","on_false"]{
                if node.get(k).is_none(){if ui.button(format!("{k} 생성")).clicked(){node[k]=empty();}}
                else if ui.button(format!("{k} · {} 편집",ty(&node[k]))).clicked(){*jump=Some(format!("{selected}/{k}"));}
            }
        },
        "select"|"range_dispatch"=>{
            text_field(ui,node,"property","조건 속성",256);
            if t=="range_dispatch"{number_field(ui,node,"scale","배율",1.);}
            list_ui(ui,node,if t=="select"{"cases"}else{"entries"},selected,jump);
            ui.horizontal(|ui|{
                if node.get("fallback").is_some(){
                    if ui.button("Fallback 편집").clicked(){*jump=Some(format!("{selected}/fallback"));}
                    if ui.button("Fallback 제거").clicked(){node.as_object_mut().unwrap().remove("fallback");}
                }else if ui.button("+ Fallback").clicked(){node["fallback"]=empty();}
            });
        },
        _=>{ui.weak("특수/미지원 노드는 원본 그대로 보존합니다. 상세 수정은 전체 JSON을 사용하세요.");}
    }
    if node.get("tints").is_some()||node.get("transformation").is_some(){ui.weak("추가 색상/변환 속성은 유지됩니다.");}
}
pub fn show(ui:&mut egui::Ui,project:&Path,name:&str,root:&mut Value,entries:&[Entry]){
    egui::CollapsingHeader::new("아이템 모델 구조 편집기").default_open(true).show(ui,|ui|{
        let id=ui.id().with((project,name,"item_draft"));
        let mut draft=ui.ctx().data_mut(|d|d.get_temp::<Draft>(id));
        let mut load_error=None;
        if draft.is_none()&&ui.button("모델 편집 시작").clicked(){match Draft::load(root){Ok(d)=>draft=Some(d),Err(e)=>load_error=Some(e.to_string())}}
        if let Some(e)=load_error{ui.colored_label(Color32::YELLOW,e);}
        let mut finish=false;
        if let Some(d)=&mut draft{
            ui.weak("초안 편집 · 적용 전에는 원본 JSON과 분석 결과가 변경되지 않습니다.");
            if ui.button("초안 버리기 / 닫기").clicked(){finish=true;}
            let stale=d.check(root).is_err();
            if stale{ui.colored_label(Color32::YELLOW,"원본이 변경되었습니다. 초안을 다시 여세요.");}
            ui.add_enabled_ui(!stale&&!finish,|ui|{
                let (rows,_)=tree(&d.model);
                egui::ScrollArea::vertical().id_salt((name,"item_edit_tree")).max_height(180.).show(ui,|ui|{
                    for row in rows{
                        ui.horizontal(|ui|{
                            ui.add_space((row.depth.min(8)*12)as f32);
                            let label=format!("{} · {}",if row.path.is_empty(){"model"}else{row.path.rsplit('/').next().unwrap_or("")},row.label);
                            if ui.selectable_label(d.selected==row.path,label).on_hover_text(&row.path).clicked(){d.selected=row.path;d.replace=None;}
                        });
                    }
                });
                ui.weak(format!("model{}",d.selected));
                if d.model.pointer(&d.selected).is_none(){d.selected.clear();}
                let mut replacement=None;let mut wrap=None;
                ui.horizontal_wrapped(|ui|{
                    ui.menu_button("타입 교체",|ui|{for t in TYPES{if ui.button(t).clicked(){replacement=Some(t.to_string());ui.close_menu();}}});
                    ui.menu_button("기존 노드 감싸기",|ui|{for t in ["composite","condition","select","range_dispatch"]{if ui.button(t).clicked(){wrap=Some(t);ui.close_menu();}}});
                });
                if let Some(t)=replacement{d.replace=Some(t);}
                if let Some(t)=wrap{match d.change(|node|{*node=wrapped(node.clone(),t)?;Ok(())}){Ok(())=>d.replace=None,Err(e)=>d.error=Some(e.to_string())}}
                if let Some(t)=d.replace.clone(){
                    ui.horizontal_wrapped(|ui|{
                        ui.colored_label(Color32::YELLOW,format!("{t}로 교체하면 선택 노드의 기존 내용이 제거됩니다."));
                        if ui.button("교체 확인").clicked(){match d.change(|node|{*node=template(&t);Ok(())}){Ok(())=>d.replace=None,Err(e)=>d.error=Some(e.to_string())}}
                        if ui.button("취소").clicked(){d.replace=None;}
                    });
                }
                // Edit a node copy and enforce global limits before adopting it.
                let mut jump=None;
                if let Some(current)=d.model.pointer(&d.selected){
                    let mut edited=current.clone();
                    node_ui(ui,&mut edited,&d.selected,&mut d.search,entries,&mut jump);
                    if edited!=*current{
                        if let Err(e)=d.change(|node|{*node=edited;Ok(())}){d.error=Some(e.to_string());jump=None;}
                    }
                }
                if let Some(p)=jump{if d.model.pointer(&p).is_some(){d.selected=p;d.replace=None;}}
                let mut candidate=root.clone();candidate["model"]=d.model.clone();
                let validation=crate::item_definition::validate(&candidate);
                if let Err(e)=&validation{ui.colored_label(Color32::YELLOW,format!("구조 검사: {e:#}"));}
                if ui.add_enabled(validation.is_ok()&&d.replace.is_none(),egui::Button::new("모델 구조 적용")).clicked(){
                    match d.apply(root){Ok(())=>finish=true,Err(e)=>d.error=Some(e.to_string())}
                }
                if let Some(e)=&d.error{ui.colored_label(Color32::YELLOW,e);}
            });
        }
        if finish{draft=None;}
        ui.ctx().data_mut(|data|{if let Some(d)=draft{data.insert_temp(id,d);}else{data.remove::<Draft>(id);}});
    });
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn templates_validate(){for t in TYPES{assert!(crate::item_definition::validate(&json!({"model":template(t)})).is_ok(),"{t}");}}
    #[test]fn wrapping_preserves_unknown_fields(){
        let old=json!({"type":"minecraft:special","base":"item/a","model":{"type":"shield"},"custom":42});
        for t in ["composite","condition","select","range_dispatch"]{
            let n=wrapped(old.clone(),t).unwrap();let p=match t{"composite"=>"/models/0","condition"=>"/on_true",_=>"/fallback"};
            assert_eq!(n.pointer(p),Some(&old));assert!(crate::item_definition::validate(&json!({"model":n})).is_ok());
        }
    }
    #[test]fn commit_is_atomic_and_preserves_root(){
        let mut root=json!({"model":template("model"),"hand_animation_on_swap":false});
        let mut d=Draft::load(&root).unwrap();d.change(|n|{n["model"]=json!("item/b");Ok(())}).unwrap();
        assert_eq!(root["model"]["model"],"minecraft:item/apple");d.apply(&mut root).unwrap();
        assert_eq!(root["model"]["model"],"item/b");assert_eq!(root["hand_animation_on_swap"],false);
        let mut d=Draft::load(&root).unwrap();d.model["model"]=json!("../invalid");let old=root.clone();assert!(d.apply(&mut root).is_err());assert_eq!(root,old);
    }
    #[test]fn stale_original_rejected(){
        let mut root=json!({"model":template("model")});let d=Draft::load(&root).unwrap();root["model"]=empty();assert!(d.apply(&mut root).is_err());
    }
    #[test]fn depth_budget_prevents_mutation(){
        let mut d=Draft::load(&json!({"model":empty()})).unwrap();
        for _ in 0..MAX_DEPTH-1{d.change(|n|{*n=wrapped(n.clone(),"composite")?;Ok(())}).unwrap();}
        let old=d.model.clone();assert!(d.change(|n|{*n=wrapped(n.clone(),"composite")?;Ok(())}).is_err());assert_eq!(d.model,old);
    }
    #[test]fn duplicate_threshold_and_case_rejected(){
        let mut root=json!({"model":template("range_dispatch")});let mut d=Draft::load(&root).unwrap();
        let first=d.model["entries"][0].clone();d.model["entries"].as_array_mut().unwrap().push(first);
        assert!(d.apply(&mut root).is_err());
        let mut root=json!({"model":template("select")});let mut d=Draft::load(&root).unwrap();
        let first=d.model["cases"][0].clone();d.model["cases"].as_array_mut().unwrap().push(first);
        assert!(d.apply(&mut root).is_err());
    }
}
