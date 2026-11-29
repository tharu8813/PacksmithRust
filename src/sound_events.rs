//! Structured sound definitions. Edits preserve unrelated fields and use the
//! containing JSON document's existing undo, dirty tracking and save path.
use crate::catalog::Entry;
use eframe::egui::{self,Ui,Color32};
use serde_json::{Value,Map,json};
const PAGE:usize=32;
pub(crate) fn namespace(name:&str)->Option<&str>{
    let rest=name.strip_prefix("assets/")?;
    let (ns,file)=rest.split_once('/')?;
    (file=="sounds.json"&&valid_ns(ns)).then_some(ns)
}
pub fn supported(name:&str)->bool{namespace(name).is_some()}
fn valid_ns(s:&str)->bool{!s.is_empty()&&s.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b"_.-".contains(&b))&&s!="."&&s!=".."}
fn valid_path(s:&str)->bool{
    !s.is_empty()&&s.split('/').all(|part|!part.is_empty()&&part!="."&&part!=".."&&part.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b"_.-".contains(&b)))
}
pub(crate) fn id_parts(s:&str)->Option<(&str,&str)>{
    let (ns,path)=s.split_once(':').unwrap_or(("minecraft",s));
    (valid_ns(ns)&&valid_path(path)).then_some((ns,path))
}
pub(crate) fn sound_path(id:&str)->Option<String>{let (ns,path)=id_parts(id)?;Some(format!("assets/{ns}/sounds/{path}.ogg"))}
fn sound_id(path:&str)->Option<String>{
    let (ns,rest)=path.strip_prefix("assets/")?.split_once('/')?;
    let path=rest.strip_prefix("sounds/")?.strip_suffix(".ogg")?;
    (valid_ns(ns)&&valid_path(path)).then(||format!("{ns}:{path}"))
}
fn create_event(root:&mut Map<String,Value>,key:&str)->bool{
    if !valid_path(key)||root.contains_key(key){return false;}
    root.insert(key.to_owned(),json!({"sounds":[]}));true
}
fn rename_event(root:&mut Map<String,Value>,old:&str,new:&str)->bool{
    if !valid_path(new)||root.contains_key(new)||!root.contains_key(old){return false;}
    if let Some(v)=root.shift_remove(old){root.insert(new.to_owned(),v);true}else{false}
}
fn name_of(v:&Value)->Option<&str>{v.as_str().or_else(||v.get("name").and_then(Value::as_str))}
fn object(v:&mut Value)->Option<&mut Map<String,Value>>{
    if let Some(name)=v.as_str(){*v=json!({"name":name.to_owned()});}
    v.as_object_mut()
}
fn set_name(v:&mut Value,name:&str)->bool{
    if id_parts(name).is_none(){return false;}
    match v{Value::String(s)=>{*s=name.to_owned();true},Value::Object(m)=>{m.insert("name".into(),json!(name));true},_=>false}
}
fn exists(entries:&[Entry],path:&str)->bool{entries.iter().any(|e|e.name==path)}
fn text_temp(ui:&mut Ui,key:&str,initial:&str)->String{
    let id=ui.id().with(key);let mut s=ui.ctx().data_mut(|d|d.get_temp::<String>(id)).unwrap_or_else(||initial.to_owned());
    ui.add(egui::TextEdit::singleline(&mut s).desired_width(240.));
    ui.ctx().data_mut(|d|d.insert_temp(id,s.clone()));s
}
fn set_temp(ui:&Ui,key:&str,s:String){ui.ctx().data_mut(|d|d.insert_temp(ui.id().with(key),s));}
fn page(ui:&mut Ui,key:&str,len:usize)->usize{
    let id=ui.id().with(key);let last=len.saturating_sub(1)/PAGE;
    let mut p=ui.ctx().data_mut(|d|d.get_temp::<usize>(id)).unwrap_or(0).min(last);
    ui.horizontal(|ui|{
        if ui.add_enabled(p>0,egui::Button::new("이전")).clicked(){p-=1;}
        ui.label(format!("{} / {} 페이지 · {}개",p+1,last+1,len));
        if ui.add_enabled(p<last,egui::Button::new("다음")).clicked(){p+=1;}
    });ui.ctx().data_mut(|d|d.insert_temp(id,p));p
}
fn boolean(ui:&mut Ui,m:&mut Map<String,Value>,key:&str,label:&str){
    if m.get(key).is_some_and(|v|!v.is_boolean()){ui.colored_label(Color32::YELLOW,format!("{key}: 잘못된 타입 (전체 JSON에서 수정)"));return;}
    let mut b=m.get(key).and_then(Value::as_bool).unwrap_or(false);
    ui.horizontal(|ui|{
        if ui.checkbox(&mut b,label).changed(){m.insert(key.to_owned(),json!(b));}
        if m.contains_key(key)&&ui.small_button("기본값").clicked(){m.remove(key);}
    });
}
fn decimal(ui:&mut Ui,m:&mut Map<String,Value>,key:&str,label:&str){
    if m.get(key).is_some_and(|v|v.as_f64().is_none_or(|x|!x.is_finite()||x<=0.)){
        ui.colored_label(Color32::YELLOW,format!("{key}: 양수 필요 (전체 JSON에서 수정)"));return;
    }
    let mut x=m.get(key).and_then(Value::as_f64).unwrap_or(1.);
    ui.horizontal(|ui|{
        ui.label(label);
        if ui.add(egui::DragValue::new(&mut x).speed(0.05)).changed()&&x.is_finite()&&x>0.{m.insert(key.to_owned(),json!(x));}
        if m.contains_key(key)&&ui.small_button("기본값").clicked(){m.remove(key);}
    });
}
fn integer(ui:&mut Ui,m:&mut Map<String,Value>,key:&str,label:&str,default:i64){
    if m.get(key).is_some_and(|v|v.as_i64().is_none_or(|x|x<1||x>i32::MAX as i64)){
        ui.colored_label(Color32::YELLOW,format!("{key}: 양의 정수 필요 (전체 JSON에서 수정)"));return;
    }
    let mut x=m.get(key).and_then(Value::as_i64).unwrap_or(default);
    ui.horizontal(|ui|{
        ui.label(label);
        if ui.add(egui::DragValue::new(&mut x).range(1..=i32::MAX as i64)).changed(){m.insert(key.to_owned(),json!(x));}
        if m.contains_key(key)&&ui.small_button("기본값").clicked(){m.remove(key);}
    });
}
fn entry_ui(ui:&mut Ui,v:&mut Value,ns:&str,event_keys:&[String],entries:&[Entry],go:&mut Option<String>){
    if !v.is_string()&&!v.is_object(){ui.colored_label(Color32::YELLOW,"지원하지 않는 항목 형태 · 전체 JSON 속성에서 수정");return;}
    let old=name_of(v).unwrap_or("").to_owned();
    // Include the existing value in the temporary buffer ID so undo/redo cannot reuse stale text.
    let id=ui.id().with(("entry_name",&old));
    let mut name=ui.ctx().data_mut(|d|d.get_temp::<String>(id)).unwrap_or_else(||old.clone());
    ui.horizontal(|ui|{
        ui.add(egui::TextEdit::singleline(&mut name).hint_text("namespace:파일 또는 이벤트"));
        if ui.add_enabled(id_parts(&name).is_some()&&name!=old,egui::Button::new("이름 적용")).clicked(){set_name(v,&name);}
    });ui.ctx().data_mut(|d|d.insert_temp(id,name));
    let name=name_of(v).unwrap_or("").to_owned();
    match v.get("type"){
        None|Some(Value::String(_))=>{
            let ty=v.get("type").and_then(Value::as_str).unwrap_or("file").to_owned();
            let mut next=ty.clone();
            egui::ComboBox::from_id_salt("type").selected_text(&ty).show_ui(ui,|ui|{
                ui.selectable_value(&mut next,"file".into(),"파일 (file)");
                ui.selectable_value(&mut next,"event".into(),"이벤트 (event)");
            });
            if next!=ty{if let Some(m)=object(v){m.insert("type".into(),json!(next));}}
        },
        _=>{ui.colored_label(Color32::YELLOW,"잘못된 type 속성");}
    }
    match v.get("type").and_then(Value::as_str).unwrap_or("file"){
        "file"=>{
            if let Some(path)=sound_path(&name){
                if exists(entries,&path){
                    if ui.small_button("OGG 열기").on_hover_text(&path).clicked(){*go=Some(path);}
                }else{ui.colored_label(Color32::YELLOW,format!("카탈로그에 없음: {path}"));}
            }else{ui.colored_label(Color32::YELLOW,"잘못된 리소스 ID");}
        },
        "event"=>{
            if let Some((target_ns,key))=id_parts(&name){
                if target_ns==ns{
                    if event_keys.iter().any(|x|x==key){ui.weak("현재 sounds.json의 이벤트 참조");}
                    else{ui.colored_label(Color32::YELLOW,"현재 문서에 없는 이벤트 (다른 팩에서 제공될 수 있음)");}
                }else{
                    let path=format!("assets/{target_ns}/sounds.json");
                    if exists(entries,&path){if ui.small_button("참조 이벤트 문서 열기").clicked(){*go=Some(path);}}
                    else{ui.weak("다른 네임스페이스 이벤트 · 미검증");}
                }
            }else{ui.colored_label(Color32::YELLOW,"잘못된 이벤트 ID");}
        },
        _=>{ui.colored_label(Color32::YELLOW,"알 수 없는 type · 원래 값 유지");}
    }
    if v.is_string(){
        if ui.small_button("상세 속성 사용").clicked(){object(v);}
    }
    if let Some(m)=v.as_object_mut(){
        decimal(ui,m,"volume","볼륨");decimal(ui,m,"pitch","피치");
        integer(ui,m,"weight","가중치",1);integer(ui,m,"attenuation_distance","감쇠 거리",16);
        boolean(ui,m,"stream","스트리밍");boolean(ui,m,"preload","미리 로드");
    }
}
pub fn show(ui:&mut Ui,file:&str,value:&mut Value,entries:&[Entry],go:&mut Option<String>,selected_out:&mut Option<String>){
    let Some(ns)=namespace(file)else{return;};
    ui.strong("사운드 이벤트 편집기");
    ui.weak(format!("네임스페이스 {ns} · 리소스 ID의 기본 네임스페이스는 minecraft"));
    let Some(root)=value.as_object_mut()else{ui.colored_label(Color32::YELLOW,"sounds.json의 루트는 객체여야 합니다.");return;};
    let mut create=None;
    ui.horizontal_wrapped(|ui|{
        ui.label("새 이벤트");let key=text_temp(ui,"new_event","");
        if ui.add_enabled(valid_path(&key)&&!root.contains_key(&key),egui::Button::new("추가")).clicked(){create=Some(key);set_temp(ui,"new_event",String::new());}
    });
    let selected_id=ui.id().with("selected_event");
    let mut selected=ui.ctx().data_mut(|d|d.get_temp::<String>(selected_id)).unwrap_or_default();
    if let Some(key)=create{if create_event(root,&key){selected=key;}}
    if !root.contains_key(&selected){selected=root.keys().next().cloned().unwrap_or_default();}
    let filter=ui.horizontal(|ui|{ui.label("이벤트 검색");text_temp(ui,"event_search","")}).inner.to_lowercase();
    let keys:Vec<String>=root.keys().cloned().collect();
    let filtered:Vec<&String>=keys.iter().filter(|k|k.to_lowercase().contains(&filter)).collect();
    let p=page(ui,"event_page",filtered.len());
    ui.horizontal_wrapped(|ui|{for key in filtered.iter().skip(p*PAGE).take(PAGE){
        if ui.selectable_label(selected.as_str()==key.as_str(),key.as_str()).clicked(){selected=(**key).clone();}
    }});
    ui.ctx().data_mut(|d|d.insert_temp(selected_id,selected.clone()));
    if selected.is_empty(){return;}
    let mut rename=None;let mut remove=false;
    ui.push_id(&selected,|ui|{
        ui.separator();ui.heading(format!("{ns}:{selected}"));
        crate::ui_kit::section(ui,"이벤트 이름 변경 / 삭제","▷","이벤트 이름 변경 / 삭제",false,|ui|{
            ui.weak("다른 이벤트나 게임 코드의 참조는 자동 변경하지 않습니다.");
            let name=text_temp(ui,"rename",&selected);
            if ui.add_enabled(valid_path(&name)&&!root.contains_key(&name),egui::Button::new("이름 변경")).clicked(){rename=Some(name);}
            let id=ui.id().with("confirm_delete");
            let mut confirm=ui.ctx().data_mut(|d|d.get_temp::<bool>(id)).unwrap_or(false);
            ui.checkbox(&mut confirm,"이 이벤트 삭제 확인");
            if ui.add_enabled(confirm,egui::Button::new("이벤트 삭제")).clicked(){remove=true;confirm=false;}
            ui.ctx().data_mut(|d|d.insert_temp(id,confirm));
        });
        let Some(event)=root.get_mut(&selected).and_then(Value::as_object_mut)else{ui.colored_label(Color32::YELLOW,"이벤트가 객체가 아닙니다.");return;};
        boolean(ui,event,"replace","기존 이벤트 대체");
        if event.get("subtitle").is_none_or(Value::is_string){
            let mut subtitle=event.get("subtitle").and_then(Value::as_str).unwrap_or("").to_owned();
            ui.horizontal(|ui|{
                ui.label("자막 번역 키");
                if ui.text_edit_singleline(&mut subtitle).changed(){event.insert("subtitle".into(),json!(subtitle));}
                if event.contains_key("subtitle")&&ui.small_button("제거").clicked(){event.remove("subtitle");}
            });
        }else{ui.colored_label(Color32::YELLOW,"subtitle: 문자열 필요");}
        if !event.contains_key("sounds"){
            if ui.button("sounds 배열 생성").clicked(){event.insert("sounds".into(),json!([]));}
        }
        let Some(sounds)=event.get_mut("sounds").and_then(Value::as_array_mut)else{ui.weak("sounds 배열 필요 · 전체 JSON에서 수정");return;};
        let search=ui.horizontal(|ui|{ui.label("OGG 검색");text_temp(ui,"ogg_search","")}).inner.to_lowercase();
        let candidates:Vec<String>=entries.iter().filter(|e|e.kind=="OGG"&&e.name.to_lowercase().contains(&search)).filter_map(|e|sound_id(&e.name)).take(101).collect();
        egui::ComboBox::from_id_salt("add_sound").selected_text("OGG 파일 추가").show_ui(ui,|ui|{
            for id in candidates.iter().take(100){if ui.selectable_label(false,id).clicked(){sounds.push(json!(id));}}
            if candidates.len()>100{ui.weak("검색어로 후보를 좁히세요 (최대 100개)");}
        });
        ui.horizontal_wrapped(|ui|{
            let id=text_temp(ui,"new_sound","");
            if ui.add_enabled(id_parts(&id).is_some(),egui::Button::new("파일 ID 추가")).clicked(){sounds.push(json!(id));set_temp(ui,"new_sound",String::new());}
            if ui.add_enabled(id_parts(&id).is_some(),egui::Button::new("이벤트 ID 추가")).clicked(){sounds.push(json!({"name":id,"type":"event"}));set_temp(ui,"new_sound",String::new());}
        });
        let p=page(ui,"sound_page",sounds.len());let len=sounds.len();let mut action=None;
        for (i,v) in sounds.iter_mut().enumerate().skip(p*PAGE).take(PAGE){
            ui.push_id(i,|ui|{
                ui.horizontal_wrapped(|ui|{
                    ui.strong(format!("사운드 {}",i+1));
                    if ui.add_enabled(i>0,egui::Button::new("↑")).clicked(){action=Some((i,0));}
                    if ui.add_enabled(i+1<len,egui::Button::new("↓")).clicked(){action=Some((i,1));}
                    if ui.small_button("삭제").clicked(){action=Some((i,2));}
                });
                entry_ui(ui,v,ns,&keys,entries,go);
            });ui.separator();
        }
        if let Some((i,op))=action{match op{0=>sounds.swap(i,i-1),1=>sounds.swap(i,i+1),_=>{sounds.remove(i);}}}
        if sounds.is_empty(){ui.weak("사운드 없음");}
    });
    if remove{root.shift_remove(&selected);ui.ctx().data_mut(|d|d.insert_temp(selected_id,String::new()));}
    else if let Some(new)=rename{if rename_event(root,&selected,&new){ui.ctx().data_mut(|d|d.insert_temp(selected_id,new.clone()));*selected_out=Some(new);}else{*selected_out=Some(selected);}}
    else{*selected_out=Some(selected);}
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn identifiers_and_paths(){
        assert!(supported("assets/mod_a/sounds.json"));assert!(!supported("assets/mod_a/sub/sounds.json"));
        assert_eq!(sound_path("block/step"),Some("assets/minecraft/sounds/block/step.ogg".into()));
        assert_eq!(sound_id("assets/mod_a/sounds/test/a.ogg"),Some("mod_a:test/a".into()));
        for bad in ["../a","a//b","A","mod:","mod:../a","mod:a:b","a\\b"]{assert!(sound_path(bad).is_none(),"{bad}");}
    }
    #[test]fn create_rename_preserve_unknown_fields(){
        let mut root=json!({"old":{"subtitle":"subtitle.test","custom":{"x":1},"sounds":["a"]}}).as_object().unwrap().clone();
        assert!(create_event(&mut root,"new.event"));assert!(!create_event(&mut root,"old"));assert!(!create_event(&mut root,"../bad"));
        let old=root["old"].clone();assert!(!rename_event(&mut root,"old","new.event"));assert!(rename_event(&mut root,"old","renamed"));
        assert_eq!(root["renamed"],old);assert!(!root.contains_key("old"));
    }
    #[test]fn entry_conversion_is_explicit_and_preserves_fields(){
        let mut v=json!("example");assert!(set_name(&mut v,"mod:hello"));assert_eq!(v,json!("mod:hello"));
        let m=object(&mut v).unwrap();m.insert("unknown".into(),json!(7));m.insert("volume".into(),json!(0.5));
        assert!(set_name(&mut v,"minecraft:step"));assert_eq!(v,json!({"name":"minecraft:step","unknown":7,"volume":0.5}));
        let before=v.clone();assert!(!set_name(&mut v,"../invalid"));assert_eq!(v,before);
    }
}
