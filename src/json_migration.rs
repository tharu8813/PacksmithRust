//! Typed, read-only reference rewrite drafts. No blanket string replacement.
use crate::{core::Project,references};
use anyhow::{bail,Result};
use eframe::egui::{self,Ui,Color32};
use serde_json::Value;
use std::{collections::{BTreeMap,BTreeSet},io::Write,path::Path,sync::atomic::{AtomicBool,Ordering}};
use zip::{ZipWriter,write::SimpleFileOptions};
const FILE_LIMIT:u64=2*1024*1024;
const READ_LIMIT:u64=32*1024*1024;
const OUTPUT_LIMIT:usize=8*1024*1024;
const MAX_FILES:usize=1024;
const MAX_CHANGES:usize=2048;
#[derive(Debug)]
struct Edit{field:String,old:String,new:String}
struct File{path:String,bytes:Vec<u8>,edits:Vec<Edit>}
#[derive(Default)]
pub(crate) struct Draft{files:Vec<File>,issues:Vec<String>,checked:usize,omitted:usize}
impl Draft{
    pub(crate) fn combined_bytes(&self,path:&str)->Result<&[u8]>{
        self.files.iter().find(|f|f.path==path).map(|f|f.bytes.as_slice()).ok_or_else(||anyhow::anyhow!("Missing selected JSON output"))
    }
    pub(crate) fn planned(&self)->impl Iterator<Item=&str>{self.files.iter().map(|f|f.path.as_str())}
    pub(crate) fn diagnostics(&self)->impl Iterator<Item=&str>{self.issues.iter().map(String::as_str)}
    pub(crate) fn omitted(&self)->usize{self.omitted}
}
fn note(d:&mut Draft,msg:String){if d.issues.len()<256{d.issues.push(msg);}else{d.omitted+=1;}}
struct Rewrite<'a>{map:&'a BTreeMap<String,String>,source:&'a BTreeSet<String>,target:&'a BTreeSet<String>,overrides:&'a BTreeSet<String>,edits:Vec<Edit>,issues:Vec<String>,overflow:bool}
impl Rewrite<'_>{
    fn issue(&mut self,msg:String){if self.issues.len()<64{self.issues.push(msg);}else{self.overflow=true;}}
    fn field(&mut self,v:&mut Value,folder:&str,ext:&str,field:String){
        let Some(id)=v.as_str()else{self.issue(format!("{field}: 리소스 ID는 문자열이어야 합니다"));return;};
        // Texture aliases and built-in model IDs are not ordinary file references.
        if folder=="textures"&&id.starts_with('#'){return;}
        if folder=="models"&&matches!(id.strip_prefix("minecraft:").unwrap_or(id),"builtin/generated"|"builtin/entity"){return;}
        let Some(old)=references::target(id,folder,ext)else{
            self.issue(format!("{field}: 잘못되었거나 지원하지 않는 리소스 ID · {}",id.chars().take(256).collect::<String>()));return;
        };
        // The combined migration retains saved overrides, even if vanilla
        // removed that path. Never redirect a reference away from such a file.
        if self.target.contains(&old)||self.overrides.contains(&old){return;}
        let Some(new)=self.map.get(&old)else{
            let detail=if self.source.contains(&old){"대상 바닐라에서 제거됨 · 이동 후보 수동 확인 필요"}else{"원본/대상 바닐라 및 저장된 수정본에 없음 · 참조 누락 후보"};
            self.issue(format!("{field}: {} · {detail}",id.chars().take(256).collect::<String>()));
            return;
        };
        let candidate=(||{
            let (ns,tail)=new.strip_prefix("assets/")?.split_once('/')?;
            let path=tail.strip_prefix(&format!("{folder}/"))?.strip_suffix(&format!(".{ext}"))?;
            let next=if ns=="minecraft"&&!id.contains(':'){path.to_owned()}else{format!("{ns}:{path}")};
            (references::target(&next,folder,ext).as_deref()==Some(new.as_str())&&self.target.contains(new)&&!self.overrides.contains(new)).then_some(next)
        })();
        let Some(next)=candidate else{
            self.issue(format!("{field}: 변환 후보 경로 또는 충돌 검증 실패 · {}",id.chars().take(256).collect::<String>()));return;
        };
        if self.edits.len()>=MAX_CHANGES{self.overflow=true;return;}
        self.edits.push(Edit{field,old:id.to_owned(),new:next.clone()});*v=Value::String(next);
    }
    fn model_choice(&mut self,v:&mut Value,p:&str){
        match v{
            Value::Object(o)=>if let Some(m)=o.get_mut("model"){self.field(m,"models","json",format!("{p}/model"));},
            Value::Array(a)=>for (i,x) in a.iter_mut().enumerate(){if let Some(m)=x.get_mut("model"){self.field(m,"models","json",format!("{p}/{i}/model"));}},
            _=>{}
        }
    }
    fn item(&mut self,v:&mut Value,p:&str,depth:usize){
        if depth>=24{self.issue(format!("{p}: item tree depth limit"));return;}
        let ty=v.get("type").and_then(Value::as_str).unwrap_or("").to_owned();
        let ty=ty.strip_prefix("minecraft:").unwrap_or(&ty);
        match ty{
            "model"|"special"=>{let key=if ty=="model"{"model"}else{"base"};if let Some(x)=v.get_mut(key){self.field(x,"models","json",format!("{p}/{key}"));}},
            "empty"=>{},
            "composite"=>if let Some(a)=v.get_mut("models").and_then(Value::as_array_mut){for(i,x)in a.iter_mut().enumerate(){self.item(x,&format!("{p}/models/{i}"),depth+1);}},
            "condition"=>for k in ["on_true","on_false"]{if let Some(x)=v.get_mut(k){self.item(x,&format!("{p}/{k}"),depth+1);}},
            "select"|"range_dispatch"=>{
                let key=if ty=="select"{"cases"}else{"entries"};
                if let Some(a)=v.get_mut(key).and_then(Value::as_array_mut){for(i,x)in a.iter_mut().enumerate(){if let Some(m)=x.get_mut("model"){self.item(m,&format!("{p}/{key}/{i}/model"),depth+1);}}}
                if let Some(f)=v.get_mut("fallback"){self.item(f,&format!("{p}/fallback"),depth+1);}
            },
            _=>self.issue(format!("{p}: unsupported item node {ty}")),
        }
    }
    fn document(&mut self,name:&str,v:&mut Value){
        match name.split('/').nth(2){
            Some("models")=>{
                if let Some(x)=v.get_mut("parent"){self.field(x,"models","json","/parent".into());}
                if let Some(o)=v.get_mut("textures").and_then(Value::as_object_mut){for(k,x)in o{self.field(x,"textures","png",format!("/textures/{k}"));}}
                if let Some(a)=v.get_mut("elements").and_then(Value::as_array_mut){for(i,e)in a.iter_mut().enumerate(){
                    if let Some(o)=e.get_mut("faces").and_then(Value::as_object_mut){for(k,f)in o{if let Some(x)=f.get_mut("texture"){self.field(x,"textures","png",format!("/elements/{i}/faces/{k}/texture"));}}}
                }}
                if let Some(a)=v.get_mut("overrides").and_then(Value::as_array_mut){for(i,e)in a.iter_mut().enumerate(){if let Some(x)=e.get_mut("model"){self.field(x,"models","json",format!("/overrides/{i}/model"));}}}
            },
            Some("blockstates")=>{
                if let Some(o)=v.get_mut("variants").and_then(Value::as_object_mut){for(k,x)in o{self.model_choice(x,&format!("/variants/{k}"));}}
                if let Some(a)=v.get_mut("multipart").and_then(Value::as_array_mut){for(i,e)in a.iter_mut().enumerate(){if let Some(x)=e.get_mut("apply"){self.model_choice(x,&format!("/multipart/{i}/apply"));}}}
            },
            Some("items")=>if let Some(x)=v.get_mut("model"){self.item(x,"/model",0);},
            _=>{},
        }
    }
}
fn prepare<F:FnMut(&str,u64)->Result<Vec<u8>>>(source:&BTreeSet<String>,target:&BTreeSet<String>,overrides:&BTreeSet<String>,map:&BTreeMap<String,String>,mut read:F,cancel:&AtomicBool)->Result<Draft>{
    let mut d=Draft::default();let mut read_left=READ_LIMIT;let mut output=0usize;let mut edits=0usize;
    for name in overrides.iter().filter(|n|references::supported(n)){
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        if d.checked>=MAX_FILES||read_left==0{note(&mut d,"검사 파일/읽기 한도 도달; 나머지는 미검사".into());break;}
        d.checked+=1;
        if source.contains(name)&&!target.contains(name){note(&mut d,format!("{name}: JSON 자체 경로 이동 필요; 변환 제외"));continue;}
        let result=(||->Result<(Vec<u8>,Rewrite<'_>)>{
            let limit=FILE_LIMIT.min(read_left);
            let b=read(name,limit)?;
            if b.len()as u64>limit{bail!("JSON read limit");}
            read_left-=b.len()as u64;
            let mut v:Value=serde_json::from_slice(b.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&b))?;
            if !v.is_object(){bail!("JSON root must be an object");}
            let mut rw=Rewrite{map,source,target,overrides,edits:vec![],issues:vec![],overflow:false};
            rw.document(name,&mut v);
            let bytes=if rw.edits.is_empty(){vec![]}else{serde_json::to_vec_pretty(&v)?};
            Ok((bytes,rw))
        })();
        match result{
            Err(e)=>note(&mut d,format!("{name}: {e:#}")),
            Ok((bytes,rw))=>{
                let blocked=rw.overflow||!rw.issues.is_empty();
                for issue in rw.issues{note(&mut d,format!("{name}: {issue}"));}
                if rw.overflow{note(&mut d,format!("{name}: reference limit"));} 
                if blocked||rw.edits.is_empty(){continue;}
                if bytes.len()>OUTPUT_LIMIT.saturating_sub(output)||rw.edits.len()>MAX_CHANGES.saturating_sub(edits){
                    note(&mut d,format!("{name}: 변환 결과 한도 초과"));continue;
                }
                output+=bytes.len();edits+=rw.edits.len();
                d.files.push(File{path:name.clone(),bytes,edits:rw.edits});
            }
        }
    }
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}Ok(d)
}
pub(crate) fn run(p:&Project,target:&BTreeSet<String>,overrides:&BTreeSet<String>,map:&BTreeMap<String,String>,cancel:&AtomicBool)->Result<Draft>{
    prepare(&p.vanilla.ready.files,target,overrides,map,|n,limit|p.read_override_bounded(n,limit,cancel),cancel)
}
fn export(d:&Draft,selected:&BTreeSet<usize>,path:&Path)->Result<()>{
    if selected.is_empty()||selected.iter().any(|&i|i>=d.files.len()){bail!("No valid selection");}
    let parent=path.parent().filter(|p|!p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut tmp=tempfile::NamedTempFile::new_in(parent)?;
    {
        let mut zip=ZipWriter::new(tmp.as_file_mut());
        for &i in selected{
            let f=&d.files[i];crate::core::safe_path(&f.path)?;
            zip.start_file(f.path.as_str(),SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored))?;
            zip.write_all(&f.bytes)?;
        }zip.finish()?;
    }
    tmp.as_file().sync_all()?;tmp.persist_noclobber(path)?;Ok(())
}
#[derive(Default)]
pub(crate) struct View{selected:BTreeSet<usize>,index:usize,confirmed:bool,notice:Option<String>}
impl View{
    pub(crate) fn show(&mut self,ui:&mut Ui,d:&Draft){
        ui.weak("저장된 JSON 기준 · 대상 바닐라 + 저장된 수정본 경로 검사 · 유일 해시 후보만 변환 제안 · 파일 이동/오버레이 적용/게임 규격 검증 아님");
        ui.label(format!("검사 {}개 · 변환안 {}개 · 진단 {}개 (생략 {})",d.checked,d.files.len(),d.issues.len(),d.omitted));
        if !d.issues.is_empty(){crate::ui_kit::section(ui,"수동 검토 필요","▷","수동 검토 필요",false,|ui|{egui::ScrollArea::vertical().id_salt("json-migration-issues").max_height(220.).show(ui,|ui|{for s in &d.issues{ui.colored_label(Color32::YELLOW,s);}});});}
        if d.files.is_empty(){return;}
        self.index=self.index.min(d.files.len()-1);
        ui.horizontal_wrapped(|ui|{
            if ui.button("전체 선택").clicked(){self.selected=(0..d.files.len()).collect();self.confirmed=false;}
            if ui.button("선택 해제").clicked(){self.selected.clear();self.confirmed=false;}
            ui.label(format!("선택 {}개",self.selected.len()));
        });
        egui::ScrollArea::vertical().id_salt("json-migration-files").max_height(180.).show(ui,|ui|{
            for(i,f)in d.files.iter().enumerate(){ui.horizontal_wrapped(|ui|{
                let mut yes=self.selected.contains(&i);
                if ui.checkbox(&mut yes,"").changed(){if yes{self.selected.insert(i);}else{self.selected.remove(&i);}self.confirmed=false;}
                ui.selectable_value(&mut self.index,i,&f.path);ui.weak(format!("{}개 참조",f.edits.len()));
            });}
        });
        let f=&d.files[self.index];
        ui.label(&f.path);
        egui::ScrollArea::vertical().id_salt("json-migration-edits").max_height(220.).show(ui,|ui|{
            for e in &f.edits{ui.weak(&e.field);ui.label(format!("{} → {}",e.old,e.new));}
        });
        ui.checkbox(&mut self.confirmed,"참조 변경을 검토했고 JSON 조각 ZIP만 저장 (원본 유지)");
        if ui.add_enabled(self.confirmed&&!self.selected.is_empty(),egui::Button::new("선택 JSON ZIP 저장 (새 파일)")).clicked(){
            if let Some(path)=rfd::FileDialog::new().set_file_name("converted-json-fragment.zip").add_filter("ZIP",&["zip"]).save_file(){
                self.notice=Some(match export(d,&self.selected,&path){Ok(())=>"변환 조각 저장 완료".into(),Err(e)=>format!("저장 실패: {e:#}")});self.confirmed=false;
            }
        }
        if let Some(n)=&self.notice{ui.label(n);}
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    fn path(folder:&str,n:&str,ext:&str)->String{format!("assets/minecraft/{folder}/{n}.{ext}")}
    #[test]fn typed_fields_preserve_aliases_and_custom_values(){
        let old=path("textures","blocks/a","png");let new=path("textures","block/a","png");
        let source=BTreeSet::from([old.clone()]);let target=BTreeSet::from([new.clone()]);let map=BTreeMap::from([(old,new)]);
        let mut v=json!({"parent":"builtin/generated","textures":{"a":"blocks/a","b":"#a"},"elements":[{"faces":{"north":{"texture":"minecraft:blocks/a","uv":[0,0,16,16]}}}],"custom":"blocks/a"});
        let overrides=BTreeSet::new();
        let mut rw=Rewrite{map:&map,source:&source,target:&target,overrides:&overrides,edits:vec![],issues:vec![],overflow:false};
        rw.document("assets/minecraft/models/block/a.json",&mut v);
        assert_eq!(rw.edits.len(),2);assert_eq!(v["textures"]["a"],"block/a");assert_eq!(v["textures"]["b"],"#a");assert_eq!(v["elements"][0]["faces"]["north"]["texture"],"minecraft:block/a");assert_eq!(v["custom"],"blocks/a");assert_eq!(v["parent"],"builtin/generated");
    }
    #[test]fn blockstate_and_typed_item_nodes(){
        let old=path("models","item/old","json");let new=path("models","item/new","json");
        let source=BTreeSet::from([old.clone()]);let target=BTreeSet::from([new.clone()]);let map=BTreeMap::from([(old,new)]);
        let overrides=BTreeSet::new();
        let mut rw=Rewrite{map:&map,source:&source,target:&target,overrides:&overrides,edits:vec![],issues:vec![],overflow:false};
        let mut b=json!({"variants":{"":[{"model":"item/old"}]},"multipart":[{"apply":{"model":"item/old"}}]});
        rw.document("assets/minecraft/blockstates/a.json",&mut b);
        let mut i=json!({"model":{"type":"minecraft:condition","on_true":{"type":"minecraft:model","model":"item/old"},"on_false":{"type":"minecraft:special","base":"item/old","model":{"type":"minecraft:shield"}}}});
        rw.document("assets/minecraft/items/a.json",&mut i);
        assert_eq!(rw.edits.len(),4);assert_eq!(i["model"]["on_false"]["base"],"item/new");assert_eq!(i["model"]["on_false"]["model"]["type"],"minecraft:shield");
    }
    #[test]fn missing_custom_reference_blocks_partial_rewrite_but_saved_override_resolves(){
        let old=path("textures","blocks/a","png");let new=path("textures","block/a","png");
        let custom="assets/example/textures/custom.png".to_owned();
        let n=path("models","block/custom","json");
        let source=BTreeSet::from([old.clone()]);let target=BTreeSet::from([new.clone()]);
        let map=BTreeMap::from([(old,new)]);let c=AtomicBool::new(false);
        let raw=br##"{"textures":{"a":"blocks/a","custom":"example:custom","alias":"#a"},"parent":"builtin/generated"}"##;
        let mut overrides=BTreeSet::from([n.clone()]);
        let d=prepare(&source,&target,&overrides,&map,|_,_|Ok(raw.to_vec()),&c).unwrap();
        assert!(d.files.is_empty());assert!(d.diagnostics().any(|x|x.contains("example:custom")&&x.contains("참조 누락")));
        overrides.insert(custom);
        let d=prepare(&source,&target,&overrides,&map,|_,_|Ok(raw.to_vec()),&c).unwrap();
        assert!(d.issues.is_empty());assert_eq!(d.files.len(),1);
        let v:Value=serde_json::from_slice(&d.files[0].bytes).unwrap();
        assert_eq!(v["textures"]["a"],"block/a");assert_eq!(v["textures"]["custom"],"example:custom");
        assert_eq!(v["textures"]["alias"],"#a");assert_eq!(v["parent"],"builtin/generated");
    }
    #[test]fn saved_source_override_never_redirected_and_bad_candidate_is_diagnostic(){
        let old=path("textures","blocks/a","png");let new=path("textures","block/a","png");
        let n=path("models","block/custom","json");
        let source=BTreeSet::from([old.clone()]);let target=BTreeSet::from([new.clone()]);
        let map=BTreeMap::from([(old.clone(),new.clone())]);let c=AtomicBool::new(false);
        let raw=br#"{"textures":{"a":"blocks/a"}}"#;
        let overrides=BTreeSet::from([n.clone(),old.clone()]);
        let d=prepare(&source,&target,&overrides,&map,|_,_|Ok(raw.to_vec()),&c).unwrap();
        assert!(d.files.is_empty()&&d.issues.is_empty());
        let overrides=BTreeSet::from([n.clone(),new]);
        let d=prepare(&source,&target,&overrides,&map,|_,_|Ok(raw.to_vec()),&c).unwrap();
        assert!(d.files.is_empty());assert!(d.diagnostics().any(|x|x.contains("충돌 검증 실패")));
        let invalid=br##"{"textures":{"a":"Example:bad","b":42},"parent":"#invalid"}"##;
        let d=prepare(&source,&target,&BTreeSet::from([n]),&map,|_,_|Ok(invalid.to_vec()),&c).unwrap();
        assert!(d.files.is_empty());assert_eq!(d.issues.len(),3);
    }
    #[test]fn unresolved_blocks_partial_output_and_zip_no_clobber(){
        let old=path("textures","blocks/a","png");let new=path("textures","block/a","png");let missing=path("textures","blocks/b","png");
        let source=BTreeSet::from([old.clone(),missing]);let target=BTreeSet::from([new.clone()]);let map=BTreeMap::from([(old,new)]);
        let n=path("models","block/custom","json");let overrides=BTreeSet::from([n.clone()]);let c=AtomicBool::new(false);
        let d=prepare(&source,&target,&overrides,&map,|_,_|Ok(br#"{"textures":{"a":"blocks/a","b":"blocks/b"}}"#.to_vec()),&c).unwrap();
        assert!(d.files.is_empty());assert!(!d.issues.is_empty());
        let d=prepare(&source,&target,&overrides,&map,|_,_|Ok(br#"{"textures":{"a":"blocks/a"}}"#.to_vec()),&c).unwrap();
        let dir=tempfile::tempdir().unwrap();let p=dir.path().join("fragment.zip");
        export(&d,&BTreeSet::from([0]),&p).unwrap();assert!(export(&d,&BTreeSet::from([0]),&p).is_err());
        let mut zip=zip::ZipArchive::new(std::fs::File::open(p).unwrap()).unwrap();assert_eq!(zip.by_index(0).unwrap().name(),n.as_str());
        assert!(prepare(&source,&target,&overrides,&map,|_,_|bail!("unexpected"),&AtomicBool::new(true)).is_err());
    }
}
