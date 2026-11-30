//! Conservative legacy item-model -> modern item-definition bridge.
//! A selected pair is exported together; no source mutation.
use crate::{core::{Project,Vanilla},references};
use anyhow::{bail,Context,Result};
use eframe::egui::{self,Ui,Color32};
use serde_json::{Value,json};
use std::{collections::BTreeSet,io::{Read,Write},path::Path,sync::atomic::{AtomicBool,Ordering}};
use zip::{ZipWriter,write::SimpleFileOptions};
const FILE_LIMIT:u64=2*1024*1024;
const READ_LIMIT:u64=32*1024*1024;
const OUTPUT_LIMIT:usize=8*1024*1024;
const MAX_ITEMS:usize=512;
const MAX_PARENTS:usize=32;
struct Pair{model:String,definition:String,model_bytes:Vec<u8>,definition_bytes:Vec<u8>}
#[derive(Default)]
pub(crate) struct Draft{pairs:Vec<Pair>,issues:Vec<String>,checked:usize,omitted:usize}
impl Draft{
    pub(crate) fn combined_bytes(&self,source:&str,path:&str)->Result<&[u8]>{
        let p=self.pairs.iter().find(|p|p.model==source).context("Missing selected item pair")?;
        if path==p.model{Ok(&p.model_bytes)}else if path==p.definition{Ok(&p.definition_bytes)}else{bail!("Unknown selected item output")}
    }
    pub(crate) fn planned(&self)->impl Iterator<Item=(&str,&str)>{self.pairs.iter().map(|p|(p.model.as_str(),p.definition.as_str()))}
    pub(crate) fn diagnostics(&self)->impl Iterator<Item=&str>{self.issues.iter().map(String::as_str)}
    pub(crate) fn omitted(&self)->usize{self.omitted}
}
fn note(d:&mut Draft,msg:String){if d.issues.len()<256{d.issues.push(msg);}else{d.omitted+=1;}}
fn definition_path(model:&str)->Option<String>{
    let (ns,tail)=model.strip_prefix("assets/")?.split_once('/')?;
    let item=tail.strip_prefix("models/item/")?.strip_suffix(".json")?;
    let id=format!("{ns}:item/{item}");
    if references::target(&id,"models","json").as_deref()!=Some(model){return None;}
    let name=format!("assets/{ns}/items/{item}.json");crate::core::safe_path(&name).ok()?;Some(name)
}
fn parse(b:&[u8])->Result<Value>{
    let v:Value=serde_json::from_slice(b.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(b))?;
    if !v.is_object(){bail!("Expected JSON object");}Ok(v)
}
fn plain_wrapper(v:&Value,model:&str)->Result<()>{
    let o=v.as_object().context("Item definition is not an object")?;
    let node=o.get("model").and_then(Value::as_object).context("Missing target model node")?;
    if o.len()!=1||node.len()!=2||!matches!(node.get("type").and_then(Value::as_str),Some("minecraft:model"|"model")){
        bail!("Target item definition is not a simple untinted model");
    }
    let id=node.get("model").and_then(Value::as_str).context("Missing target model ID")?;
    if references::target(id,"models","json").as_deref()!=Some(model){bail!("Target definition points to a different model");}
    Ok(())
}
// This is a deliberately limited structural gate for automatic static-model
// conversion, not a complete Minecraft model codec or texture alias resolver.
fn texture_id(value:&Value)->Result<()>{
    let id=value.as_str().context("Texture ID must be a string")?;
    if let Some(alias)=id.strip_prefix('#'){
        if alias.is_empty(){bail!("Empty texture alias");}
    }else if references::target(id,"textures","png").is_none(){
        bail!("Invalid texture resource ID");
    }
    Ok(())
}
fn position(value:&Value)->Result<()>{
    let coords=value.as_array().filter(|a|a.len()==3).context("Expected three model coordinates")?;
    if !coords.iter().all(|v|v.as_f64().is_some_and(f64::is_finite)){bail!("Model coordinates must be finite numbers");}
    Ok(())
}
fn static_model_shape(value:&Value)->Result<()>{
    let o=value.as_object().context("Invalid model object")?;
    if let Some(textures)=o.get("textures"){
        let textures=textures.as_object().context("Model textures must be an object")?;
        for (name,id) in textures{
            texture_id(id).with_context(||format!("textures/{}",name.chars().take(128).collect::<String>()))?;
        }
    }
    if let Some(elements)=o.get("elements"){
        let elements=elements.as_array().context("Model elements must be an array")?;
        for (i,element) in elements.iter().enumerate(){
            let result=(||->Result<()>{
                let e=element.as_object().context("Model element must be an object")?;
                position(e.get("from").context("Missing from")?).context("from")?;
                position(e.get("to").context("Missing to")?).context("to")?;
                let faces=e.get("faces").and_then(Value::as_object).context("Element faces must be an object")?;
                for (face,v) in faces{
                    if !matches!(face.as_str(),"north"|"south"|"east"|"west"|"up"|"down"){bail!("Unknown element face");}
                    let f=v.as_object().context("Model face must be an object")?;
                    texture_id(f.get("texture").context("Missing face texture")?).with_context(||format!("faces/{face}/texture"))?;
                }
                Ok(())
            })();
            result.with_context(||format!("elements/{i}"))?;
        }
    }
    Ok(())
}
// Inspect the effective parent chain, refusing legacy predicates even when inherited.
fn static_chain<F:FnMut(&str)->Result<Value>>(name:&str,root:&Value,known:&BTreeSet<String>,mut load:F,cancel:&AtomicBool)->Result<()>{
    let mut current=root.clone();let mut path=name.to_owned();let mut seen=BTreeSet::new();
    for _ in 0..MAX_PARENTS{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        if !seen.insert(path.clone()){bail!("Model parent cycle");}
        static_model_shape(&current).with_context(||format!("Model structure: {path}"))?;
        if let Some(v)=current.get("overrides"){if !v.as_array().is_some_and(|a|a.is_empty()){bail!("Legacy predicate overrides need manual conversion");}}
        for link in references::direct(&path,&current){
            if !known.contains(&link.target){bail!("Missing dependency: {}",link.target);}
        }
        let Some(parent)=current.get("parent")else{return Ok(());};
        let id=parent.as_str().context("Invalid parent ID")?;
        if matches!(id,"builtin/generated"|"minecraft:builtin/generated"){return Ok(());}
        if id.strip_prefix("minecraft:").unwrap_or(id).starts_with("builtin/"){bail!("Special builtin parent needs manual review");}
        path=references::target(id,"models","json").context("Invalid parent reference")?;
        current=load(&path)?;
    }
    bail!("Parent chain exceeds limit")
}
fn prepare<F,G,H>(source:&BTreeSet<String>,target:&BTreeSet<String>,overrides:&BTreeSet<String>,mut saved:F,mut source_base:G,mut target_base:H,cancel:&AtomicBool)->Result<Draft>
where F:FnMut(&str,u64)->Result<Vec<u8>>,G:FnMut(&str,u64)->Result<Vec<u8>>,H:FnMut(&str,u64)->Result<Vec<u8>>{
    let mut d=Draft::default();let mut read_left=READ_LIMIT;let mut output=0usize;
    let source_known:BTreeSet<_>=source.union(overrides).cloned().collect();
    let target_known:BTreeSet<_>=target.union(overrides).cloned().collect();
    // This is an upgrade bridge, not a downgrade converter. Do not infer
    // support from the presence of a single custom item definition.
    let modern=|paths:&BTreeSet<String>|paths.iter().any(|n|n.starts_with("assets/minecraft/items/")&&n.ends_with(".json"));
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    if modern(source){
        if !modern(target)&&overrides.iter().any(|n|n.strip_prefix("assets/").and_then(|s|s.split_once('/')).is_some_and(|(_,tail)|tail.starts_with("items/")&&tail.ends_with(".json"))){
            note(&mut d,"대상 바닐라에 최신 아이템 정의 경로가 없습니다. 저장된 items/ 정의의 구버전 변환은 지원하지 않으므로 수동 검토가 필요합니다.".into());
        }
        return Ok(d);
    }
    let occupied:BTreeSet<_>=overrides.iter().map(|n|n.to_ascii_lowercase()).collect();
    for model in overrides{
        let Some(def)=definition_path(model)else{continue;};
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        if d.checked>=MAX_ITEMS||read_left==0{note(&mut d,"검사 한도 도달 · 나머지는 미검사".into());break;}
        d.checked+=1;
        if !source.contains(model)||!target.contains(model)||!target.contains(&def){
            note(&mut d,format!("{model}: 대상/원본 바닐라 모델 또는 아이템 정의 불일치"));continue;
        }
        if source.contains(&def)||path_collision(&occupied,&def){
            note(&mut d,format!("{def}: 기존 아이템 정의 또는 경로 충돌"));continue;
        }
        let result=(||->Result<Pair>{
            let model_bytes=limited(&mut saved,model,&mut read_left)?;
            let root=parse(&model_bytes)?;
            let wrapper=parse(&limited(&mut target_base,&def,&mut read_left)?)?;
            plain_wrapper(&wrapper,model)?;
            static_chain(model,&root,&source_known,|n|{
                let b=if overrides.contains(n){limited(&mut saved,n,&mut read_left)?}else{limited(&mut source_base,n,&mut read_left)?};
                parse(&b)
            },cancel)?;
            static_chain(model,&root,&target_known,|n|{
                let b=if overrides.contains(n){limited(&mut saved,n,&mut read_left)?}else{limited(&mut target_base,n,&mut read_left)?};
                parse(&b)
            },cancel)?;
            let id=wrapper["model"]["model"].as_str().context("Missing target model")?;
            let definition_bytes=serde_json::to_vec_pretty(&json!({"model":{"type":"minecraft:model","model":id}}))?;
            Ok(Pair{model:model.clone(),definition:def.clone(),model_bytes,definition_bytes})
        })();
        match result{
            Err(e)=>note(&mut d,format!("{model}: {e:#}")),
            Ok(pair)=>{
                let n=pair.model_bytes.len()+pair.definition_bytes.len();
                if n>OUTPUT_LIMIT.saturating_sub(output){note(&mut d,format!("{model}: 출력 한도 초과"));continue;}
                output+=n;d.pairs.push(pair);
            }
        }
    }
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}Ok(d)
}
fn path_collision(paths:&BTreeSet<String>,name:&str)->bool{
    let n=name.to_ascii_lowercase();let mut p=n.as_str();
    loop{if paths.contains(p){return true;}let Some((parent,_))=p.rsplit_once('/')else{break;};p=parent;}
    let child=format!("{n}/");paths.range(child.clone()..).next().is_some_and(|x|x.starts_with(&child))
}
fn limited<F:FnMut(&str,u64)->Result<Vec<u8>>>(read:&mut F,name:&str,left:&mut u64)->Result<Vec<u8>>{
    let cap=FILE_LIMIT.min(*left);if cap==0{bail!("Read budget exhausted");}
    let b=read(name,cap)?;if b.len()as u64>cap{bail!("Read limit");}*left-=b.len()as u64;Ok(b)
}
fn local(v:&Vanilla,n:&str,limit:u64,cancel:&AtomicBool)->Result<Vec<u8>>{
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    let p=v.local(n).context("Vanilla dependency not locally cached")?;
    let f=std::fs::File::open(p)?;let m=f.metadata()?;
    if !m.is_file()||m.len()>limit{bail!("Vanilla JSON read limit");}
    let mut b=vec![];f.take(limit+1).read_to_end(&mut b)?;
    if b.len()as u64>limit||cancel.load(Ordering::Relaxed){bail!("Read limit or cancellation");}Ok(b)
}
pub(crate) fn run(p:&Project,target:&Vanilla,overrides:&BTreeSet<String>,cancel:&AtomicBool)->Result<Draft>{
    prepare(&p.vanilla.ready.files,&target.ready.files,overrides,
        |n,l|p.read_override_bounded(n,l,cancel),|n,l|local(&p.vanilla,n,l,cancel),|n,l|local(target,n,l,cancel),cancel)
}
fn export(d:&Draft,selected:&BTreeSet<usize>,path:&Path)->Result<()>{
    if selected.is_empty()||selected.iter().any(|&i|i>=d.pairs.len()){bail!("No valid item pairs selected");}
    let parent=path.parent().filter(|p|!p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut tmp=tempfile::NamedTempFile::new_in(parent)?;
    {
        let mut zip=ZipWriter::new(tmp.as_file_mut());let mut seen=BTreeSet::new();
        for &i in selected{
            let p=&d.pairs[i];
            for (name,bytes) in [(&p.model,&p.model_bytes),(&p.definition,&p.definition_bytes)]{
                crate::core::safe_path(name)?;
                if !seen.insert(name.to_ascii_lowercase()){bail!("Duplicate output path");}
                zip.start_file(name.as_str(),SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored))?;
                zip.write_all(bytes)?;
            }
        }zip.finish()?;
    }
    tmp.as_file().sync_all()?;tmp.persist_noclobber(path)?;Ok(())
}
#[derive(Default)]
pub(crate) struct View{selected:BTreeSet<usize>,index:usize,confirmed:bool,notice:Option<String>}
impl View{
    pub(crate) fn show(&mut self,ui:&mut Ui,d:&Draft){
        ui.weak("레거시 정적 아이템 모델 → 최신 단순 아이템 정의 · 원본 모델 바이트 유지 · 전체 팩/의존성 변환 아님");
        ui.label(format!("검사 {}개 · 변환 가능 {}쌍 · 진단 {}개 (생략 {})",d.checked,d.pairs.len(),d.issues.len(),d.omitted));
        if !d.issues.is_empty(){crate::ui_kit::section(ui,"수동 검토","▷","수동 검토",false,|ui|{egui::ScrollArea::vertical().id_salt("schema-issues").max_height(220.).show(ui,|ui|{for s in &d.issues{ui.colored_label(Color32::YELLOW,s);}});});}
        if d.pairs.is_empty(){return;}
        self.index=self.index.min(d.pairs.len()-1);
        ui.horizontal_wrapped(|ui|{
            if ui.button("전체 선택").clicked(){self.selected=(0..d.pairs.len()).collect();self.confirmed=false;}
            if ui.button("선택 해제").clicked(){self.selected.clear();self.confirmed=false;}
            ui.label(format!("선택 {}쌍",self.selected.len()));
        });
        egui::ScrollArea::vertical().id_salt("schema-pairs").max_height(180.).show(ui,|ui|{
            for(i,p)in d.pairs.iter().enumerate(){ui.horizontal_wrapped(|ui|{
                let mut yes=self.selected.contains(&i);
                if ui.checkbox(&mut yes,"").changed(){if yes{self.selected.insert(i);}else{self.selected.remove(&i);}self.confirmed=false;}
                ui.selectable_value(&mut self.index,i,&p.model);
            });}
        });
        let p=&d.pairs[self.index];ui.weak(&p.definition);
        ui.monospace(String::from_utf8_lossy(&p.definition_bytes).as_ref());
        ui.checkbox(&mut self.confirmed,"모델/정의 쌍만 ZIP 저장 (나머지 의존성 별도, 원본 유지)");
        if ui.add_enabled(self.confirmed&&!self.selected.is_empty(),egui::Button::new("선택 아이템 쌍 ZIP 저장")).clicked(){
            if let Some(path)=rfd::FileDialog::new().set_file_name("item-schema-fragment.zip").add_filter("ZIP",&["zip"]).save_file(){
                self.notice=Some(match export(d,&self.selected,&path){Ok(())=>"조각 저장 완료".into(),Err(e)=>format!("저장 실패: {e:#}")});self.confirmed=false;
            }
        }
        if let Some(n)=&self.notice{ui.label(n);}
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    const MODEL:&str="assets/minecraft/models/item/test.json";
    const DEF:&str="assets/minecraft/items/test.json";
    const TEX:&str="assets/minecraft/textures/item/test.png";
    fn catalog()->(BTreeSet<String>,BTreeSet<String>,BTreeSet<String>){
        (BTreeSet::from([MODEL.into(),TEX.into()]),BTreeSet::from([MODEL.into(),TEX.into(),DEF.into()]),BTreeSet::from([MODEL.into()]))
    }
    #[test]fn static_pair_preserves_original_and_no_clobber(){
        let(a,b,o)=catalog();let bytes=br#"{ "parent":"builtin/generated", "textures":{"layer0":"item/test"}, "custom":42 }"#;
        let d=prepare(&a,&b,&o,|_,_|Ok(bytes.to_vec()),|_,_|bail!("unexpected"),|_,_|Ok(br#"{"model":{"type":"minecraft:model","model":"minecraft:item/test"}}"#.to_vec()),&AtomicBool::new(false)).unwrap();
        assert_eq!(d.pairs.len(),1);assert_eq!(d.pairs[0].model_bytes.as_slice(),bytes);
        assert_eq!(parse(&d.pairs[0].definition_bytes).unwrap()["model"]["model"],"minecraft:item/test");
        let tmp=tempfile::tempdir().unwrap();let p=tmp.path().join("fragment.zip");
        export(&d,&BTreeSet::from([0]),&p).unwrap();assert!(export(&d,&BTreeSet::from([0]),&p).is_err());
        let mut zip=zip::ZipArchive::new(std::fs::File::open(p).unwrap()).unwrap();assert_eq!(zip.len(),2);assert!(zip.by_name(DEF).is_ok());assert!(zip.by_name(MODEL).is_ok());
    }
    #[test]fn complex_wrapper_and_inherited_predicates_block(){
        let(a,b,o)=catalog();
        let d=prepare(&a,&b,&o,|_,_|Ok(b"{}".to_vec()),|_,_|bail!("unexpected"),|_,_|Ok(br#"{"model":{"type":"minecraft:special","base":"item/test"}}"#.to_vec()),&AtomicBool::new(false)).unwrap();
        assert!(d.pairs.is_empty());assert!(!d.issues.is_empty());
        let parent="assets/minecraft/models/item/base.json";
        let root=json!({"parent":"item/base"});
        assert!(static_chain(MODEL,&root,&BTreeSet::from([parent.into()]),|_|Ok(json!({"overrides":[{"predicate":{"custom_model_data":1},"model":"item/test"}]})),&AtomicBool::new(false)).is_err());
    }
    #[test]fn malformed_static_model_fields_block_pair_generation(){
        let(a,b,o)=catalog();
        let wrapper=br#"{"model":{"type":"minecraft:model","model":"minecraft:item/test"}}"#;
        for invalid in [
            json!({"textures":[]}),
            json!({"textures":{"layer0":12}}),
            json!({"textures":{"layer0":"Example:invalid"}}),
            json!({"textures":{"layer0":"#"}}),
            json!({"elements":{}}),
            json!({"elements":[null]}),
            json!({"elements":[{"from":[0,0],"to":[16,16,16],"faces":{}}]}),
            json!({"elements":[{"from":[0,0,0],"to":[16,"x",16],"faces":{}}]}),
            json!({"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{"north":{}}}]}),
            json!({"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{"north":{"texture":false}}}]}),
        ]{
            let bytes=serde_json::to_vec(&invalid).unwrap();
            let d=prepare(&a,&b,&o,|_,_|Ok(bytes.clone()),|_,_|bail!("unexpected"),|_,_|Ok(wrapper.to_vec()),&AtomicBool::new(false)).unwrap();
            assert!(d.pairs.is_empty(),"{invalid}");
            assert!(d.diagnostics().any(|s|s.contains("Model structure")),"{invalid}");
        }
        let valid=json!({"parent":"builtin/generated","textures":{"layer0":"item/test","alias":"#layer0"},"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{"north":{"texture":"#layer0"}}}],"custom":42});
        let bytes=serde_json::to_vec(&valid).unwrap();
        let d=prepare(&a,&b,&o,|_,_|Ok(bytes.clone()),|_,_|bail!("unexpected"),|_,_|Ok(wrapper.to_vec()),&AtomicBool::new(false)).unwrap();
        assert_eq!(d.pairs.len(),1);assert_eq!(d.pairs[0].model_bytes,bytes);
    }
    #[test]fn malformed_inherited_model_structure_is_rejected(){
        let parent="assets/minecraft/models/item/base.json";
        let root=json!({"parent":"item/base"});
        let err=static_chain(MODEL,&root,&BTreeSet::from([parent.into()]),|_|Ok(json!({"textures":{"layer0":7}})),&AtomicBool::new(false)).unwrap_err();
        let message=format!("{err:#}");
        assert!(message.contains(parent)&&message.contains("Texture ID must be a string"));
    }
    #[test]fn downgrade_reports_saved_modern_definitions_without_generating_output(){
        let(a,b,_)=catalog();let o=BTreeSet::from(["assets/example/items/custom.json".into()]);
        let d=prepare(&b,&a,&o,|_,_|bail!("unexpected"),|_,_|bail!("unexpected"),|_,_|bail!("unexpected"),&AtomicBool::new(false)).unwrap();
        assert!(d.pairs.is_empty());assert!(d.diagnostics().any(|s|s.contains("구버전 변환")));
        let d=prepare(&b,&b,&o,|_,_|bail!("unexpected"),|_,_|bail!("unexpected"),|_,_|bail!("unexpected"),&AtomicBool::new(false)).unwrap();
        assert!(d.pairs.is_empty()&&d.issues.is_empty());
    }
    #[test]fn occupied_definition_missing_texture_and_cancel(){
        let(a,b,mut o)=catalog();o.insert(DEF.to_ascii_uppercase());
        let d=prepare(&a,&b,&o,|_,_|bail!("unexpected"),|_,_|bail!("unexpected"),|_,_|bail!("unexpected"),&AtomicBool::new(false)).unwrap();assert!(d.pairs.is_empty());
        assert!(static_chain(MODEL,&json!({"textures":{"layer0":"item/missing"}}),&b,|_|bail!("unexpected"),&AtomicBool::new(false)).is_err());
        assert!(prepare(&a,&b,&o,|_,_|bail!("unexpected"),|_,_|bail!("unexpected"),|_,_|bail!("unexpected"),&AtomicBool::new(true)).is_err());
    }
}
