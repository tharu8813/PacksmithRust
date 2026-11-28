//! Explicit multipart rule drafts and nested condition forms.
use anyhow::{bail,Result,Context};
use eframe::egui::{self,Color32};
use serde_json::{Value,Map,json};
use crate::catalog::Entry;
use std::{path::Path,sync::Arc};
const MAX_RULES:usize=512;
const MAX_CHOICES:usize=128;
const MAX_ROWS:usize=64;
const MAX_NODES:usize=256;
const MAX_DEPTH:usize=16;
const MAX_BYTES:usize=2*1024*1024;

#[derive(Clone,Debug,PartialEq,Eq)]
enum Node{Properties(Vec<(String,String)>),Group{any:bool,children:Vec<Node>}}
impl Node{
    fn blank()->Self{Self::Properties(vec![(String::new(),String::new())])}
    fn parse(value:&Value,depth:usize,budget:&mut usize)->Result<Self>{
        if depth>=MAX_DEPTH||*budget==0{bail!("Condition editor limit reached");}
        *budget-=1;
        let o=value.as_object().context("Condition must be an object")?;
        if o.contains_key("AND")||o.contains_key("OR"){
            if o.len()!=1{bail!("Unsupported mixed condition object");}
            let any=o.contains_key("OR");let key=if any{"OR"}else{"AND"};
            let a=o[key].as_array().context("Group must be an array")?;
            if a.len()>MAX_ROWS{bail!("Too many group children");}
            let mut children=Vec::new();
            for child in a{children.push(Self::parse(child,depth+1,budget)?);}
            Ok(Self::Group{any,children})
        }else{
            if o.len()>MAX_ROWS{bail!("Too many properties");}
            let mut rows=Vec::new();
            for (k,v) in o{
                rows.push((k.clone(),v.as_str().context("Use full JSON editor for non-string conditions")?.into()));
            }
            Ok(Self::Properties(rows))
        }
    }
    fn count(&self)->usize{match self{Self::Properties(_)=>1,Self::Group{children,..}=>1+children.iter().map(Self::count).sum::<usize>()}}
    fn height(&self)->usize{match self{Self::Properties(_)=>1,Self::Group{children,..}=>1+children.iter().map(Self::height).max().unwrap_or(0)}}
    fn encode(&self,depth:usize,budget:&mut usize)->Result<Value>{
        if depth>=MAX_DEPTH||*budget==0{bail!("Condition editor limit reached");}
        *budget-=1;
        match self{
            Self::Properties(rows)=>{
                if rows.is_empty()||rows.len()>MAX_ROWS{bail!("Property group must contain 1–64 rows");}
                let mut o=Map::new();
                for (k,v) in rows{
                    if k.is_empty()||k.len()>128||k=="AND"||k=="OR"||!k.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b==b'_'){bail!("Invalid property name: {k}");}
                    if v.len()>512||v.is_empty(){bail!("Invalid property value");}
                    if o.insert(k.clone(),json!(v)).is_some(){bail!("Duplicate property: {k}");}
                }
                Ok(Value::Object(o))
            },
            Self::Group{any,children}=>{
                if children.is_empty()||children.len()>MAX_ROWS{bail!("AND/OR group must contain 1–64 conditions");}
                let mut a=Vec::new();
                for child in children{a.push(child.encode(depth+1,budget)?);}
                let mut o=Map::new();o.insert(if *any{"OR".into()}else{"AND".into()},Value::Array(a));Ok(Value::Object(o))
            }
        }
    }
    fn output(&self)->Result<Value>{
        let mut budget=MAX_NODES;
        let value=self.encode(0,&mut budget)?;
        if !crate::blockstate::valid_multipart_condition(&value){bail!("Invalid/unsupported multipart condition");}
        Ok(value)
    }
}
fn parts(root:&Value)->Result<Option<&Vec<Value>>>{
    if !root.is_object()||root.get("variants").is_some(){bail!("Multipart editor requires a non-variant object");}
    match root.get("multipart"){None=>Ok(None),Some(v)=>Ok(Some(v.as_array().context("multipart must be an array")?))}
}
#[derive(Clone,Debug)]
struct Draft{
    expected:Arc<Option<Value>>,
    index:Option<usize>,
    rule:Value,
    when:Option<Node>,
    choices:Vec<Value>,
    array:bool,
    selected:usize,
    search:String,
    confirm_delete:bool,
    error:Option<String>,
}
impl Draft{
    fn load(root:&Value,index:Option<usize>)->Result<Self>{
        let a=parts(root)?;
        if a.is_some_and(|p|p.len()>MAX_RULES){bail!("Too many rules; use full JSON properties");}
        let expected=root.get("multipart").cloned();
        if serde_json::to_vec(&expected)?.len()>MAX_BYTES{bail!("Multipart draft exceeds 2 MiB");}
        let rule=match index{Some(i)=>a.and_then(|a|a.get(i)).context("Missing rule")?.clone(),None=>json!({"apply":{"model":"minecraft:block/stone"}})};
        if !rule.is_object(){bail!("Rule must be an object");}
        let when=match rule.get("when"){None=>None,Some(v)=>{let mut budget=MAX_NODES;Some(Node::parse(v,0,&mut budget)?)}};
        let array=rule["apply"].is_array();
        let choices=rule["apply"].as_array().cloned().unwrap_or_else(||vec![rule["apply"].clone()]);
        if choices.len()>MAX_CHOICES||choices.iter().any(|c|!c.is_object()){bail!("Unsupported candidates; use full JSON properties");}
        Ok(Self{expected:Arc::new(expected),index,rule,when,choices,array,selected:0,search:String::new(),confirm_delete:false,error:None})
    }
    fn duplicate(&mut self){self.index=None;self.confirm_delete=false;self.error=None;}
    fn output(&self)->Result<Value>{
        let mut result=self.rule.clone();
        if let Some(when)=&self.when{result["when"]=when.output()?;}else{result.as_object_mut().context("Invalid rule")?.remove("when");}
        if self.choices.is_empty()||self.choices.len()>MAX_CHOICES||self.choices.iter().any(|c|!crate::blockstate::valid_model_choice(c)){bail!("Every candidate must have valid model/rotation/weight/UV lock");}
        result["apply"]=if self.array||self.choices.len()>1{Value::Array(self.choices.clone())}else{self.choices[0].clone()};
        Ok(result)
    }
    fn check(&self,root:&Value)->Result<()>{
        parts(root)?;
        if root.get("multipart")!=self.expected.as_ref().as_ref(){bail!("Multipart rules changed; close and reopen the draft");}
        Ok(())
    }
}
fn commit(root:&mut Value,d:&Draft)->Result<usize>{
    d.check(root)?;
    let output=d.output()?;
    let mut rules=parts(root)?.cloned().unwrap_or_default();
    let i=match d.index{
        Some(i)=>{*rules.get_mut(i).context("Missing rule")?=output;i},
        None=>{if rules.len()>=MAX_RULES{bail!("Rule limit reached");}rules.push(output);rules.len()-1}
    };
    if serde_json::to_vec(&rules)?.len()>MAX_BYTES{bail!("Multipart exceeds 2 MiB");}
    root["multipart"]=Value::Array(rules);Ok(i)
}
fn delete(root:&mut Value,d:&Draft)->Result<()>{
    d.check(root)?;let i=d.index.context("No existing rule")?;
    let rules=root.get_mut("multipart").and_then(Value::as_array_mut).context("Missing rules")?;
    if rules.len()<=1{bail!("Cannot delete the last rule; replace it instead");}
    if i>=rules.len(){bail!("Missing rule");}rules.remove(i);Ok(())
}
fn move_rule(root:&mut Value,d:&Draft,to:usize)->Result<()>{
    d.check(root)?;let i=d.index.context("No existing rule")?;
    // Reordering a rule must never implicitly commit the draft.
    if d.output()?!=d.rule{bail!("Apply or discard the draft before reordering");}
    let rules=root.get_mut("multipart").and_then(Value::as_array_mut).context("Missing rules")?;
    if i>=rules.len()||to>=rules.len(){bail!("Invalid rule index");}
    if i!=to{let value=rules.remove(i);rules.insert(to,value);}Ok(())
}
fn node_ui(ui:&mut egui::Ui,node:&mut Node,depth:usize,remaining:&mut usize){
    let can_wrap=depth+node.height()<MAX_DEPTH&&*remaining>0;
    let mut wrap=None;
    ui.group(|ui|{
        match node{
            Node::Properties(rows)=>{
                ui.horizontal_wrapped(|ui|{ui.strong("속성 조건 (모두 일치)");if ui.add_enabled(rows.len()<MAX_ROWS,egui::Button::new("+ 속성")).clicked(){rows.push((String::new(),String::new()));}});
                let mut remove=None;
                for (i,(k,v)) in rows.iter_mut().enumerate(){
                    ui.push_id(i,|ui|{ui.horizontal_wrapped(|ui|{
                        ui.add(egui::TextEdit::singleline(k).desired_width(110.).hint_text("north").char_limit(128));
                        ui.label("=");
                        ui.add(egui::TextEdit::singleline(v).desired_width(150.).hint_text("true | north|south | !true").char_limit(512));
                        if ui.small_button("삭제").clicked(){remove=Some(i);}
                    });});
                }
                if let Some(i)=remove{rows.remove(i);}
            },
            Node::Group{any,children}=>{
                ui.horizontal_wrapped(|ui|{
                    ui.selectable_value(any,false,"AND (모두)");
                    ui.selectable_value(any,true,"OR (하나 이상)");
                    if ui.add_enabled(depth+1<MAX_DEPTH&&children.len()<MAX_ROWS&&*remaining>0,egui::Button::new("+ 하위 조건")).clicked(){children.push(Node::blank());*remaining-=1;}
                });
                let mut remove=None;
                for (i,child) in children.iter_mut().enumerate(){
                    ui.push_id(i,|ui|{
                        ui.horizontal(|ui|{ui.weak(format!("조건 {}",i+1));if ui.small_button("삭제").clicked(){remove=Some(i);}});
                        node_ui(ui,child,depth+1,remaining);
                    });
                }
                if let Some(i)=remove{*remaining+=children[i].count();children.remove(i);}
            }
        }
        ui.horizontal_wrapped(|ui|{
            if ui.add_enabled(can_wrap&&*remaining>0,egui::Button::new("AND로 감싸기")).clicked(){wrap=Some(false);}
            if ui.add_enabled(can_wrap&&*remaining>0,egui::Button::new("OR로 감싸기")).clicked(){wrap=Some(true);}
        });
    });
    if let Some(any)=wrap{
        if depth+node.height()<MAX_DEPTH&&*remaining>0{
            let old=std::mem::replace(node,Node::Properties(Vec::new()));
            *node=Node::Group{any,children:vec![old]};*remaining-=1;
        }
    }
}
pub fn show(ui:&mut egui::Ui,project:&Path,name:&str,root:&mut Value,entries:&[Entry]){
    if root.get("variants").is_some(){return;}
    egui::CollapsingHeader::new("Multipart 조건 편집기").default_open(root.get("multipart").is_some()).show(ui,|ui|{
        let rules=match parts(root){Ok(a)=>a,Err(e)=>{ui.colored_label(Color32::YELLOW,e.to_string());return;}};
        let count=rules.map_or(0,|a|a.len());
        let id=ui.id().with((project,name,"multipart_draft"));
        let mut draft=ui.ctx().data_mut(|d|d.get_temp::<Draft>(id));
        let mut load=None;let mut error=None;
        ui.horizontal_wrapped(|ui|{
            ui.label(format!("적용 규칙 {count}개"));
            if ui.add_enabled(draft.is_none()&&count<MAX_RULES,egui::Button::new("+ 새 규칙")).clicked(){match Draft::load(root,None){Ok(d)=>load=Some(d),Err(e)=>error=Some(e.to_string())}}
            if draft.is_some()&&ui.button("초안 닫기 / 버리기").clicked(){draft=None;}
        });
        ui.weak("일치하는 규칙은 모두 합성됩니다. 편집 중인 초안을 먼저 적용하거나 닫으세요.");
        if let Some(rules)=rules{
            egui::ScrollArea::vertical().id_salt((name,"multipart_rules")).max_height(130.).show(ui,|ui|{
                for (i,rule) in rules.iter().enumerate().take(MAX_RULES){
                    let label=format!("{} · {} · {}",i+1,if rule.get("when").is_none(){"항상"}else{"조건부"},rule["apply"].as_array().map_or(1,|a|a.len()));
                    if ui.add_enabled(draft.is_none(),egui::SelectableLabel::new(draft.as_ref().and_then(|d|d.index)==Some(i),label)).clicked(){
                        match Draft::load(root,Some(i)){Ok(d)=>load=Some(d),Err(e)=>error=Some(e.to_string())}
                    }
                }
            });
        }
        if let Some(d)=load{draft=Some(d);}
        if let Some(e)=error{ui.colored_label(Color32::YELLOW,e);}
        let mut finished=false;
        if let Some(d)=&mut draft{
            let stale=d.check(root).is_err();
            if stale{ui.colored_label(Color32::YELLOW,"원본 규칙이 변경되었습니다. 초안을 닫고 다시 여세요.");}
            ui.add_enabled_ui(!stale,|ui|{
                ui.separator();
                ui.strong(d.index.map_or("새 적용 규칙".into(),|i|format!("규칙 {} 편집",i+1)));
                let mut conditional=d.when.is_some();
                if ui.checkbox(&mut conditional,"조건부 적용 (when)").changed(){d.when=if conditional{Some(Node::blank())}else{None};}
                if let Some(node)=&mut d.when{
                    let mut remaining=MAX_NODES.saturating_sub(node.count());
                    node_ui(ui,node,0,&mut remaining);
                    if let Err(e)=node.output(){ui.colored_label(Color32::YELLOW,e.to_string());}
                    ui.weak("값을 | 로 구분하면 OR, 앞의 ! 는 부정 조건입니다.");
                }else{ui.weak("모든 상태에서 적용되는 모델입니다.");}
                ui.separator();
                ui.horizontal_wrapped(|ui|{
                    ui.strong(format!("모델 후보 {}",d.choices.len()));
                    if ui.add_enabled(d.choices.len()<MAX_CHOICES,egui::Button::new("+ 후보")).clicked(){d.choices.push(json!({"model":"minecraft:block/stone"}));d.selected=d.choices.len()-1;}
                    if ui.add_enabled(d.choices.len()>1,egui::Button::new("후보 삭제")).clicked(){d.choices.remove(d.selected.min(d.choices.len()-1));d.selected=d.selected.min(d.choices.len()-1);}
                    if d.choices.len()<=1{ui.checkbox(&mut d.array,"배열 형식 유지");}
                });
                if !d.choices.is_empty(){
                    d.selected=d.selected.min(d.choices.len()-1);
                    egui::ComboBox::from_id_salt((name,"multipart_choice")).selected_text(format!("후보 {}",d.selected+1)).show_ui(ui,|ui|{
                        for i in 0..d.choices.len(){ui.selectable_value(&mut d.selected,i,format!("{} · {}",i+1,d.choices[i]["model"].as_str().unwrap_or("?")));}
                    });
                    crate::variants_edit::choice_ui(ui,&mut d.choices[d.selected],&mut d.search,entries);
                }
                ui.horizontal_wrapped(|ui|{
                    if ui.button("규칙 적용").clicked(){match commit(root,d){Ok(_)=>finished=true,Err(e)=>d.error=Some(e.to_string())}}
                    if let Some(i)=d.index{
                        if ui.add_enabled(count<MAX_RULES,egui::Button::new("복제 초안")).clicked(){d.duplicate();}
                        if ui.add_enabled(i>0,egui::Button::new("위로")).clicked(){match move_rule(root,d,i-1){Ok(())=>finished=true,Err(e)=>d.error=Some(e.to_string())}}
                        if ui.add_enabled(i+1<count,egui::Button::new("아래로")).clicked(){match move_rule(root,d,i+1){Ok(())=>finished=true,Err(e)=>d.error=Some(e.to_string())}}
                        if ui.add_enabled(count>1,egui::Button::new("삭제")).clicked(){d.confirm_delete=true;}
                    }
                    if d.confirm_delete{
                        ui.colored_label(Color32::YELLOW,"규칙 삭제?");
                        if ui.button("삭제 확인").clicked(){match delete(root,d){Ok(())=>finished=true,Err(e)=>d.error=Some(e.to_string())}}
                        if ui.button("취소").clicked(){d.confirm_delete=false;}
                    }
                });
                if let Some(e)=&d.error{ui.colored_label(Color32::YELLOW,e);}
            });
        }
        if finished{draft=None;}
        ui.ctx().data_mut(|data|{if let Some(d)=draft{data.insert_temp(id,d);}else{data.remove::<Draft>(id);}});
    });
}
#[cfg(test)]
mod tests{
    use super::*;
    fn fixture()->Value{json!({"multipart":[{"apply":{"model":"block/base"}},{"when":{"AND":[{"OR":[{"north":"true"},{"south":"true"}]},{"waterlogged":"!true"}]},"apply":[{"model":"block/side","y":90,"weight":2,"custom":true}],"extension":7}],"extra":42})}
    #[test]fn nested_condition_roundtrip_preserves_metadata(){
        let mut root=fixture();let old=root.clone();let d=Draft::load(&root,Some(1)).unwrap();
        assert_eq!(d.output().unwrap(),root["multipart"][1]);
        commit(&mut root,&d).unwrap();assert_eq!(root,old);
    }
    #[test]fn unconditional_creation_and_nested_edit(){
        let mut root=json!({"extra":1});let d=Draft::load(&root,None).unwrap();commit(&mut root,&d).unwrap();
        assert!(root["multipart"][0].get("when").is_none());
        let mut d=Draft::load(&root,Some(0)).unwrap();d.when=Some(Node::Group{any:true,children:vec![Node::Properties(vec![("north".into(),"true".into())]),Node::Properties(vec![("south".into(),"!false".into())])]});
        commit(&mut root,&d).unwrap();assert_eq!(root["multipart"][0]["when"]["OR"][1]["south"],"!false");assert_eq!(root["extra"],1);
    }
    #[test]fn duplicate_reorder_and_delete_are_explicit(){
        let mut root=fixture();let original=root["multipart"][1].clone();let mut d=Draft::load(&root,Some(1)).unwrap();d.duplicate();
        assert_eq!(commit(&mut root,&d).unwrap(),2);assert_eq!(root["multipart"][2],original);
        let d=Draft::load(&root,Some(2)).unwrap();move_rule(&mut root,&d,0).unwrap();assert_eq!(root["multipart"][0],original);
        let d=Draft::load(&root,Some(0)).unwrap();delete(&mut root,&d).unwrap();assert_eq!(root["multipart"].as_array().unwrap().len(),2);
    }
    #[test]fn stale_array_even_if_original_index_unchanged_is_rejected(){
        let mut root=fixture();let d=Draft::load(&root,Some(1)).unwrap();
        root["multipart"][0]["apply"]["model"]=json!("block/changed");let old=root.clone();
        assert!(commit(&mut root,&d).is_err());assert!(delete(&mut root,&d).is_err());assert!(move_rule(&mut root,&d,0).is_err());assert_eq!(root,old);
    }
    #[test]fn malformed_conditions_and_choices_do_not_modify_root(){
        let mut root=fixture();let old=root.clone();let mut d=Draft::load(&root,Some(1)).unwrap();
        d.when=Some(Node::Group{any:true,children:vec![]});assert!(commit(&mut root,&d).is_err());
        d.when=Some(Node::Properties(vec![("a".into(),"true".into()),("a".into(),"false".into())]));assert!(commit(&mut root,&d).is_err());
        d.when=None;d.choices[0]["weight"]=json!(0);assert!(commit(&mut root,&d).is_err());assert_eq!(root,old);
    }
    #[test]fn depth_last_rule_and_dirty_reorder_are_protected(){
        let mut node=Node::blank();for _ in 0..MAX_DEPTH{node=Node::Group{any:false,children:vec![node]};}assert!(node.output().is_err());
        let mut root=fixture();let mut d=Draft::load(&root,Some(1)).unwrap();d.choices[0]["y"]=json!(180);assert!(move_rule(&mut root,&d,0).is_err());
        let mut root=json!({"multipart":[{"apply":{"model":"block/a"}}]});let d=Draft::load(&root,Some(0)).unwrap();assert!(delete(&mut root,&d).is_err());
        assert!(Draft::load(&json!({"variants":{}}),None).is_err());
    }
}
