//! Transactional form editor for conventional blockstate variants.
use anyhow::{bail,Result};
use eframe::egui::{self,Color32};
use serde_json::{Value,Map,json};
use crate::catalog::Entry;
use std::collections::BTreeMap;
const MAX_ROWS:usize=64;
const MAX_CHOICES:usize=128;
const MAX_RULES:usize=512;
#[derive(Clone,Debug)]
struct Draft{
    original:Option<(String,Value)>,
    props:Vec<(String,String)>,
    choices:Vec<Value>,
    array:bool,
    selected:usize,
    search:String,
    error:Option<String>,
    confirm_delete:bool,
}
fn key_rows(key:&str)->Vec<(String,String)>{
    if key.is_empty(){return vec![];}
    key.split(',').map(|p|p.split_once('=').map(|(k,v)|(k.into(),v.into())).unwrap_or_else(||(p.into(),String::new()))).collect()
}
fn key_of(rows:&[(String,String)])->Result<String>{
    if rows.len()>MAX_ROWS{bail!("Too many properties");}
    let mut names=BTreeMap::new();
    for (k,v) in rows{
        let k=k.trim();let v=v.trim();
        if k.is_empty()||v.is_empty()||k.len()>128||v.len()>512||!k.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b==b'_')||!v.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b==b'_'||b==b'-'){bail!("Invalid property name/value");}
        if names.insert(k,v).is_some(){bail!("Duplicate property name");}
    }
    let key=names.iter().map(|(k,v)|format!("{k}={v}")).collect::<Vec<_>>().join(",");
    if !crate::blockstate::valid_variant_key(&key){bail!("Invalid variant key");}
    Ok(key)
}
fn overlap(a:&str,b:&str)->bool{
    if !crate::blockstate::valid_variant_key(a)||!crate::blockstate::valid_variant_key(b){return false;}
    let a:BTreeMap<_,_>=key_rows(a).into_iter().collect();
    let b:BTreeMap<_,_>=key_rows(b).into_iter().collect();
    a.iter().all(|(k,v)|b.get(k).is_none_or(|other|other==v))
}
impl Draft{
    fn new()->Self{Self{original:None,props:vec![],choices:vec![json!({"model":"minecraft:block/stone"})],array:false,selected:0,search:String::new(),error:None,confirm_delete:false}}
    fn from(key:&str,value:&Value)->Result<Self>{
        if key.len()>4096{bail!("Variant key exceeds editor limit");}
        let array=value.is_array();
        let choices=if let Some(a)=value.as_array(){a.clone()}else{vec![value.clone()]};
        if choices.len()>MAX_CHOICES||choices.iter().any(|c|!c.is_object()){bail!("Use full JSON property editor for unsupported choices");}
        Ok(Self{original:Some((key.into(),value.clone())),props:key_rows(key),choices,array,selected:0,search:String::new(),error:None,confirm_delete:false})
    }
    fn output(&self)->Result<Value>{
        if self.choices.is_empty()||self.choices.len()>MAX_CHOICES||self.choices.iter().any(|v|!crate::blockstate::valid_model_choice(v)){bail!("Every candidate needs a valid model, rotation, weight and UV lock");}
        Ok(if self.array||self.choices.len()>1{Value::Array(self.choices.clone())}else{self.choices[0].clone()})
    }
    fn original_key(&self)->Option<&str>{self.original.as_ref().map(|(k,_)|k.as_str())}
}
fn variants(root:&Value)->Result<Option<&Map<String,Value>>>{
    if !root.is_object()||root.get("multipart").is_some(){bail!("Variants editor requires a non-multipart object");}
    match root.get("variants"){None=>Ok(None),Some(v)=>Ok(Some(v.as_object().ok_or_else(||anyhow::anyhow!("variants must be an object"))?))}
}
fn check_original(map:Option<&Map<String,Value>>,draft:&Draft)->Result<()>{
    if let Some((key,expected))=&draft.original{if map.and_then(|m|m.get(key))!=Some(expected){bail!("Variant changed elsewhere; reopen the draft");}}
    Ok(())
}
fn apply(root:&mut Value,draft:&Draft)->Result<String>{
    let map=variants(root)?;
    check_original(map,draft)?;
    let key=key_of(&draft.props)?;
    let output=draft.output()?;
    if let Some(map)=map{
        if map.len()>=MAX_RULES&&draft.original.is_none(){bail!("Variant rule limit reached");}
        for other in map.keys(){
            if Some(other.as_str())==draft.original_key(){continue;}
            if other==&key||overlap(other,&key){bail!("Conflicting variant: {other}");}
        }
    }
    if root.get("variants").is_none(){root["variants"]=json!({});}
    let map=root["variants"].as_object_mut().unwrap();
    // Preserve key order on no-op or same-key edits.
    if let Some(old)=draft.original_key(){if old!=key{map.remove(old);}}
    map.insert(key.clone(),output);
    Ok(key)
}
fn delete(root:&mut Value,draft:&Draft)->Result<()>{
    let map=variants(root)?;
    check_original(map,draft)?;
    let key=draft.original_key().ok_or_else(||anyhow::anyhow!("No existing variant"))?;
    if map.is_some_and(|m|m.len()<=1){bail!("Cannot delete the last variant; replace it instead");}
    root["variants"].as_object_mut().unwrap().remove(key);
    Ok(())
}
fn model_id(name:&str)->Option<String>{
    let mut p=name.splitn(3,'/');
    if p.next()? != "assets"{return None;}
    let ns=p.next()?;
    let tail=p.next()?.strip_prefix("models/")?.strip_suffix(".json")?;
    let id=format!("{ns}:{tail}");
    (crate::references::target(&id,"models","json").as_deref()==Some(name)).then_some(id)
}
fn set_number(choice:&mut Value,key:&str,value:u64,default:u64){
    if value==default{choice.as_object_mut().unwrap().remove(key);}else{choice[key]=json!(value);}
}
pub(crate) fn model_picker(ui:&mut egui::Ui,model:&mut String,search:&mut String,entries:&[Entry]){
    ui.horizontal_wrapped(|ui|{
        ui.label("모델 ID");
        ui.add(egui::TextEdit::singleline(model).desired_width(200.).char_limit(512));
        ui.menu_button("모델 선택",|ui|{
            ui.add(egui::TextEdit::singleline(search).hint_text("모델 경로 / 이름 검색").char_limit(128));
            let query=search.to_lowercase();
            let mut selected=None;
            egui::ScrollArea::vertical().max_height(230.).show(ui,|ui|{
                for (e,id) in entries.iter().filter_map(|e|model_id(&e.name).map(|id|(e,id))).filter(|(e,id)|id.contains(&query)||e.title.to_lowercase().contains(&query)).take(100){
                    if ui.selectable_label(*model==id,&id).on_hover_text(&e.title).clicked(){selected=Some(id);}
                }
            });
            if let Some(id)=selected{*model=id;ui.close_menu();}
            ui.weak("최대 100개 결과 · 검색으로 좁히세요.");
        });
    });
}
pub(crate) fn choice_ui(ui:&mut egui::Ui,c:&mut Value,search:&mut String,entries:&[Entry]){
    let mut model=c["model"].as_str().unwrap_or("").to_owned();model_picker(ui,&mut model,search,entries);
    if c["model"].as_str()!=Some(model.as_str()){c["model"]=json!(model);}
    ui.horizontal_wrapped(|ui|{
        for key in ["x","y"]{
            let mut val=c[key].as_u64().unwrap_or(0);
            let before=val;
            ui.label(key.to_uppercase());
            for angle in [0,90,180,270]{ui.selectable_value(&mut val,angle,format!("{angle}°"));}
            if val!=before||c.get(key).is_some_and(|v|v.as_u64()!=Some(val)){set_number(c,key,val,0);}
        }
    });
    ui.horizontal_wrapped(|ui|{
        let mut weight=c["weight"].as_u64().unwrap_or(1);
        ui.label("가중치");
        if ui.add(egui::DragValue::new(&mut weight).range(1..=i32::MAX as u64)).changed(){set_number(c,"weight",weight,1);}
        let mut uv=c["uvlock"].as_bool().unwrap_or(false);
        if ui.checkbox(&mut uv,"UV Lock").changed(){if uv{c["uvlock"]=json!(true);}else{c.as_object_mut().unwrap().remove("uvlock");}}
    });
    if !crate::blockstate::valid_model_choice(c){ui.colored_label(Color32::YELLOW,"모델 후보 설정을 확인하세요.");}
}
pub fn show(ui:&mut egui::Ui,name:&str,root:&mut Value,entries:&[Entry]){
    if root.get("multipart").is_some(){ui.weak("Multipart 전용 편집기는 개발 예정입니다.");return;}
    egui::CollapsingHeader::new("Variants 상태 편집기").default_open(true).show(ui,|ui|{
        let map=match variants(root){Ok(m)=>m,Err(e)=>{ui.colored_label(Color32::YELLOW,e.to_string());return;}};
        let id=ui.id().with((name,"variant_draft"));
        let mut draft=ui.ctx().data_mut(|d|d.get_temp::<Draft>(id));
        let mut error=None;let mut load=None;
        ui.horizontal_wrapped(|ui|{
            ui.label(format!("상태 {}개",map.map_or(0,|m|m.len())));
            if ui.button("새 상태").clicked(){load=Some(Draft::new());}
            if draft.is_some()&&ui.button("초안 닫기 / 버리기").clicked(){draft=None;}
        });
        if let Some(map)=map{
            egui::ScrollArea::vertical().id_salt((name,"variants_list")).max_height(130.).show(ui,|ui|{
                for (k,v) in map.iter().take(MAX_RULES){
                    if ui.selectable_label(draft.as_ref().and_then(Draft::original_key)==Some(k.as_str()),if k.is_empty(){"기본 상태"}else{k}).clicked(){
                        match Draft::from(k,v){Ok(d)=>load=Some(d),Err(e)=>error=Some(e.to_string())}
                    }
                }
            });
        }
        if let Some(d)=load{draft=Some(d);}
        if let Some(e)=error{ui.colored_label(Color32::YELLOW,e);}
        let mut finish=false;
        if let Some(d)=&mut draft{
            ui.separator();
            ui.weak("조건 행이 없으면 기본 상태 · 조건과 후보를 적용하기 전까지 원본은 변경되지 않습니다.");
            let mut remove=None;
            for (i,(k,v)) in d.props.iter_mut().enumerate(){
                ui.push_id(i,|ui|{
                    ui.horizontal_wrapped(|ui|{
                        ui.add(egui::TextEdit::singleline(k).hint_text("속성 (facing)").desired_width(110.).char_limit(128));
                        ui.label("=");
                        ui.add(egui::TextEdit::singleline(v).hint_text("값 (north)").desired_width(110.).char_limit(512));
                        if ui.small_button("삭제").clicked(){remove=Some(i);}
                    });
                });
            }
            if let Some(i)=remove{d.props.remove(i);}
            if ui.add_enabled(d.props.len()<MAX_ROWS,egui::Button::new("+ 조건")).clicked(){d.props.push((String::new(),String::new()));}
            match key_of(&d.props){Ok(k)=>{ui.weak(if k.is_empty(){"기본 상태".into()}else{k});},Err(e)=>{ui.colored_label(Color32::YELLOW,e.to_string());}}
            ui.separator();
            ui.horizontal_wrapped(|ui|{
                ui.strong(format!("모델 후보 {}",d.choices.len()));
                if ui.add_enabled(d.choices.len()<MAX_CHOICES,egui::Button::new("+ 후보")).clicked(){d.choices.push(json!({"model":"minecraft:block/stone"}));d.selected=d.choices.len()-1;}
                if ui.add_enabled(d.choices.len()>1,egui::Button::new("후보 삭제")).clicked(){d.choices.remove(d.selected.min(d.choices.len()-1));d.selected=d.selected.min(d.choices.len()-1);}
                if d.choices.len()<=1{ui.checkbox(&mut d.array,"배열 형식 유지");}
            });
            if !d.choices.is_empty(){
                d.selected=d.selected.min(d.choices.len()-1);
                egui::ComboBox::from_id_salt((name,"variant_choice")).selected_text(format!("후보 {}",d.selected+1)).show_ui(ui,|ui|{
                    for i in 0..d.choices.len(){ui.selectable_value(&mut d.selected,i,format!("{} · {}",i+1,d.choices[i]["model"].as_str().unwrap_or("?")));}
                });
                choice_ui(ui,&mut d.choices[d.selected],&mut d.search,entries);
            }
            ui.horizontal_wrapped(|ui|{
                if ui.button("상태 적용").clicked(){
                    match apply(root,d){Ok(_)=>finish=true,Err(e)=>d.error=Some(e.to_string())}
                }
                if d.original.is_some()&&ui.button("상태 삭제").clicked(){d.confirm_delete=true;}
                if d.confirm_delete{
                    ui.colored_label(Color32::YELLOW,"삭제할까요?");
                    if ui.button("삭제 확인").clicked(){match delete(root,d){Ok(())=>finish=true,Err(e)=>d.error=Some(e.to_string())}}
                    if ui.button("취소").clicked(){d.confirm_delete=false;}
                }
            });
            if let Some(e)=&d.error{ui.colored_label(Color32::YELLOW,e);}
        }
        if finish{draft=None;}
        ui.ctx().data_mut(|data|{if let Some(d)=draft{data.insert_temp(id,d);}else{data.remove::<Draft>(id);}});
    });
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn conditions_normalize_and_reject_duplicates(){
        assert_eq!(key_of(&[("lit".into(),"true".into()),("facing".into(),"north".into())]).unwrap(),"facing=north,lit=true");
        assert!(key_of(&[("a".into(),"b".into()),("a".into(),"c".into())]).is_err());
        assert!(key_of(&[("a".into(),"x,y".into())]).is_err());
    }
    #[test]fn create_and_preserve_other_root_properties(){
        let mut root=json!({"custom":42});let mut d=Draft::new();d.props=vec![("facing".into(),"north".into())];
        assert_eq!(apply(&mut root,&d).unwrap(),"facing=north");
        assert_eq!(root["custom"],42);assert_eq!(root["variants"]["facing=north"]["model"],"minecraft:block/stone");
    }
    #[test]fn overlap_is_rejected_but_disjoint_allowed(){
        let mut root=json!({"variants":{"facing=north":{"model":"block/a"}}});
        let mut d=Draft::new();d.props=vec![("lit".into(),"true".into())];let before=root.clone();
        assert!(apply(&mut root,&d).is_err());assert_eq!(root,before);
        d.props=vec![("facing".into(),"south".into())];assert!(apply(&mut root,&d).is_ok());
    }
    #[test]fn rename_keeps_extra_model_properties_and_array(){
        let mut root=json!({"variants":{"facing=north":[{"model":"block/a","custom":{"x":1}}]}});
        let mut d=Draft::from("facing=north",&root["variants"]["facing=north"]).unwrap();d.props[0].1="south".into();
        apply(&mut root,&d).unwrap();assert!(root["variants"].get("facing=north").is_none());
        assert_eq!(root["variants"]["facing=south"][0]["custom"]["x"],1);
        assert!(root["variants"]["facing=south"].is_array());
    }
    #[test]fn stale_invalid_last_and_multipart_are_protected(){
        let mut root=json!({"variants":{"":{"model":"block/a"}}});let d=Draft::from("",&root["variants"][""]).unwrap();
        assert!(delete(&mut root,&d).is_err());
        root["variants"][""]["model"]=json!("block/b");assert!(apply(&mut root,&d).is_err());
        let mut root=json!({"multipart":[]});assert!(apply(&mut root,&Draft::new()).is_err());
        let mut root=json!({});let mut d=Draft::new();d.choices[0]["weight"]=json!(0);assert!(apply(&mut root,&d).is_err());
        assert_eq!(root,json!({}));
    }
}
