//! Target-only pack metadata draft. Does not change project version or assets.
use crate::core::{self,Project};
use anyhow::{bail,Context,Result};
use eframe::egui::{self,Ui,Color32};
use serde_json::Value;
use std::{io::Write,path::Path,sync::atomic::{AtomicBool,Ordering}};
const LIMIT:u64=256*1024;
const VERSION_FIELDS:[&str;4]=["pack_format","supported_formats","min_format","max_format"];
pub(crate) struct Draft{before:Option<String>,after:Option<Vec<u8>>,notes:Vec<String>,blocked:Option<String>}
impl Draft{
    pub(crate) fn combined_bytes(&self)->Result<&[u8]>{self.after.as_deref().context("Missing selected pack metadata")}
    pub(crate) fn available(&self)->bool{self.after.is_some()}
    pub(crate) fn blocked(&self)->Option<&str>{self.blocked.as_deref()}
    pub(crate) fn notes(&self)->impl Iterator<Item=&str>{self.notes.iter().map(String::as_str)}
}
pub(crate) fn support_notice(value:&Value,target:Option<(u32,u32)>)->(String,Color32){
    use core::DeclaredSupport::*;
    let format=target.map(|(major,minor)|format!("{major}.{minor}")).unwrap_or_else(||"알 수 없음".into());
    let (message,color)=match core::declared_pack_support(value,target){
        Ok(Included)=>("선언 범위에 포함 · 실제 게임 호환성 미검증".to_owned(),crate::ui_kit::ACCENT),
        Ok(Outside)=>("선언 범위 밖 · 버전 불일치".into(),Color32::YELLOW),
        Ok(MissingDeclaration)=>("대상 세대의 포맷 선언 없음 · 수동 검토 필요".into(),Color32::YELLOW),
        Ok(UnknownTarget)=>("대상 포맷을 확인할 수 없음".into(),Color32::YELLOW),
        Err(e)=>(format!("메타데이터 구조 오류: {e:#}"),Color32::YELLOW),
    };
    (format!("대상 포맷 {format} · {message}"),color)
}
fn convert(value:&Value,target:Option<(u32,u32)>)->Result<(Value,Vec<String>)>{
    let f=target.context("대상 바닐라의 리소스팩 포맷을 알 수 없음")?;
    if f.0==0||(f.0<65&&f.1!=0){bail!("지원하지 않는 대상 포맷");}
    let root=value.as_object().context("pack.mcmeta 루트는 객체여야 합니다")?;
    let p=root.get("pack").and_then(Value::as_object).context("pack 객체 누락")?;
    if p.get("description").is_none_or(Value::is_null){bail!("pack.description 누락");}
    // Overlay version ranges have their own schema and cannot be safely reset.
    if root.contains_key("overlays"){bail!("overlays 섹션이 존재합니다. 오버레이별 범위 수동 검토 필요");}
    let mut result=value.clone();let out=result.get_mut("pack").and_then(Value::as_object_mut).unwrap();
    let mut notes=vec!["대상 포맷 하나만 선언합니다. 기존 다중 버전 지원 범위는 유지하지 않습니다.".into()];
    if p.contains_key("supported_formats")||p.contains_key("min_format")||p.contains_key("max_format"){
        notes.push("기존 지원 범위를 대상 단일 포맷 선언으로 교체합니다.".into());
    }
    let mut old_fields=serde_json::Map::new();
    for key in VERSION_FIELDS{if let Some(v)=out.remove(key){old_fields.insert(key.into(),v);}}
    let target_fields=core::metadata(f,"");
    for key in VERSION_FIELDS{
        if let Some(v)=target_fields["pack"].get(key){out.insert(key.into(),v.clone());}
    }
    if old_fields.is_empty(){notes.push("기존 포맷 필드가 없어 새로 생성합니다.".into());}
    if root.contains_key("filter"){notes.push("filter 섹션은 그대로 유지됩니다. 대상 버전의 필터 동작은 별도 검토하세요.".into());}
    if root.keys().any(|k|!matches!(k.as_str(),"pack"|"filter"))||p.keys().any(|k|k!="description"&&!VERSION_FIELDS.contains(&k.as_str())){
        notes.push("사용자 정의 속성은 보존하지만 대상 버전에서의 의미나 지원 여부는 확인하지 않습니다.".into());
    }
    Ok((result,notes))
}
fn build(bytes:&[u8],target:Option<(u32,u32)>)->Draft{
    let mut d=Draft{before:None,after:None,notes:vec![],blocked:None};
    let result=(||->Result<()>{
        if bytes.len()as u64>LIMIT{bail!("pack.mcmeta 크기 한도 초과");}
        let raw=bytes.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(bytes);
        let value:Value=serde_json::from_slice(raw)?;
        d.before=Some(serde_json::to_string_pretty(&value)?);
        d.notes.push(format!("변환 전: {}",support_notice(&value,target).0));
        let (after,notes)=convert(&value,target)?;
        core::validate_pack_metadata(&after)?;
        d.notes.push(format!("변환 후: {}",support_notice(&after,target).0));
        let output=serde_json::to_vec_pretty(&after)?;
        if output.len()as u64>LIMIT{bail!("변환 메타데이터 크기 한도 초과");}
        d.notes.extend(notes);d.after=Some(output);Ok(())
    })();
    if let Err(e)=result{d.blocked=Some(format!("{e:#}"));}d
}
pub(crate) fn run(p:&Project,target:Option<(u32,u32)>,cancel:&AtomicBool)->Result<Draft>{
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    let d=match p.read_override_bounded("pack.mcmeta",LIMIT,cancel){
        Ok(b)=>build(&b,target),
        Err(e)=>Draft{before:None,after:None,notes:vec![],blocked:Some(format!("저장된 pack.mcmeta 읽기 실패: {e:#}"))},
    };
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}Ok(d)
}
fn export(d:&Draft,path:&Path)->Result<()>{
    let bytes=d.after.as_ref().context("변환 가능한 메타데이터 없음")?;
    let parent=path.parent().filter(|p|!p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut temp=tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;temp.as_file().sync_all()?;temp.persist_noclobber(path)?;Ok(())
}
#[derive(Default)]
pub(crate) struct View{confirmed:bool,notice:Option<String>,after:bool}
impl View{
    pub(crate) fn show(&mut self,ui:&mut Ui,d:&Draft){
        ui.weak("저장된 pack.mcmeta 스냅샷 · 대상 단일 포맷 · 프로젝트 버전/리소스는 변경하지 않음");
        if let Some(e)=&d.blocked{ui.colored_label(Color32::YELLOW,e);}
        for n in &d.notes{ui.weak(n);}
        ui.horizontal(|ui|{
            ui.selectable_value(&mut self.after,false,"변환 전");
            ui.selectable_value(&mut self.after,true,"변환 후");
        });
        let preview=if self.after{d.after.as_ref().and_then(|b|std::str::from_utf8(b).ok())}else{d.before.as_deref()};
        if let Some(p)=preview{egui::ScrollArea::both().id_salt("metadata-migration-preview").max_height(260.).show(ui,|ui|{ui.monospace(p);});}
        if d.after.is_none(){return;}
        ui.checkbox(&mut self.confirmed,"기존 지원 범위를 대상 단일 포맷으로 교체 · 호환성 보증 아님");
        if ui.add_enabled(self.confirmed,egui::Button::new("변환 pack.mcmeta 새 파일 저장")).clicked(){
            if let Some(path)=rfd::FileDialog::new().set_file_name("pack.mcmeta").add_filter("Pack metadata",&["mcmeta"]).save_file(){
                self.notice=Some(match export(d,&path){Ok(())=>"변환 메타데이터 저장 완료".into(),Err(e)=>format!("저장 실패: {e:#}")});self.confirmed=false;
            }
        }
        if let Some(n)=&self.notice{ui.label(n);}
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    #[test]fn legacy_modern_boundary_preserves_description_and_custom(){
        let v=json!({"pack":{"description":{"text":"Test","color":"gold"},"pack_format":64,"supported_formats":[46,64],"custom":true},"filter":{"block":[]},"custom_root":42});
        let (a,notes)=convert(&v,Some((65,1))).unwrap();
        assert_eq!(a["pack"]["min_format"],json!([65,1]));assert_eq!(a["pack"]["max_format"],json!([65,1]));
        assert!(a["pack"].get("pack_format").is_none());assert!(a["pack"].get("supported_formats").is_none());
        assert_eq!(a["pack"]["description"],v["pack"]["description"]);assert_eq!(a["pack"]["custom"],true);assert_eq!(a["custom_root"],42);assert_eq!(a["filter"],v["filter"]);assert!(!notes.is_empty());
        let (b,_)=convert(&a,Some((64,0))).unwrap();
        assert_eq!(b["pack"]["pack_format"],64);assert!(b["pack"].get("min_format").is_none());assert!(b["pack"].get("max_format").is_none());
        assert_eq!(b["pack"]["description"],v["pack"]["description"]);
    }
    #[test]fn unsupported_metadata_and_unknown_target_block(){
        let v=json!({"pack":{"description":"x","pack_format":64}});
        assert!(convert(&v,None).is_err());assert!(convert(&v,Some((0,0))).is_err());assert!(convert(&v,Some((64,1))).is_err());
        assert!(convert(&json!({"pack":{"pack_format":64}}),Some((69,0))).is_err());
        assert!(convert(&json!({"pack":{"description":"x"},"overlays":{"entries":[]}}),Some((69,0))).is_err());
        assert!(build(b"not JSON",Some((69,0))).after.is_none());
    }
    #[test]fn draft_reports_support_before_and_after_even_when_blocked(){
        let d=build(br#"{"pack":{"description":"x","pack_format":46}}"#,Some((97,1)));
        assert!(d.available());
        assert!(d.notes().any(|s|s.contains("변환 전:")&&s.contains("선언 없음")));
        assert!(d.notes().any(|s|s.contains("변환 후:")&&s.contains("선언 범위에 포함")));
        let d=build(br#"{"pack":{"description":"x","pack_format":46},"overlays":{"entries":[]}}"#,Some((97,1)));
        assert!(!d.available());
        assert!(d.notes().any(|s|s.contains("변환 전:")));
    }
    #[test]fn bounded_export_is_no_clobber(){
        let d=build(br#"{"pack":{"description":"x","pack_format":15}}"#,Some((69,2)));
        assert!(d.after.is_some());let dir=tempfile::tempdir().unwrap();let p=dir.path().join("pack.mcmeta");
        export(&d,&p).unwrap();let before=std::fs::read(&p).unwrap();assert!(export(&d,&p).is_err());assert_eq!(std::fs::read(&p).unwrap(),before);
        assert!(build(&vec![b' ';LIMIT as usize+1],Some((69,0))).after.is_none());
    }
}
