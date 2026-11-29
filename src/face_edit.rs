//! Atomic operations on a chosen subset of conventional cuboid faces.
use anyhow::{bail,Result};
use serde_json::{Value,json};
use eframe::egui;
use crate::{element_edit::{Command,valid_texture},uv_edit::DIRECTIONS};
#[derive(Clone,Debug)]
pub enum Op{AddMissing(String),Delete,Texture(String),AutoUv,FullUv,Rotation(u64)}
pub fn edit(index:usize,element:&Value,mask:u8,op:&Op)->Result<Command>{
    if mask==0||mask&!0x3f!=0{bail!("Select one or more valid faces");}
    if !element.is_object(){bail!("Invalid element");}
    if let Op::AddMissing(id)|Op::Texture(id)=op{
        if !valid_texture(id){bail!("Invalid texture reference");}
    }
    if let Op::Rotation(angle)=op{if ![0,90,180,270].contains(angle){bail!("Invalid UV rotation");}}
    let mut replacement=element.clone();
    if replacement.get("faces").is_none(){
        if matches!(op,Op::AddMissing(_)){replacement["faces"]=json!({});}
        else{return Ok(Command{index,expected:element.clone(),replacement});}
    }
    let faces=replacement["faces"].as_object_mut().ok_or_else(||anyhow::anyhow!("Invalid faces object"))?;
    for (i,key) in DIRECTIONS.into_iter().enumerate(){
        if mask&(1<<i)==0{continue;}
        match op{
            Op::AddMissing(id)=>{if !faces.contains_key(key){faces.insert(key.into(),json!({"texture":id}));}},
            Op::Delete=>{faces.remove(key);},
            _=>{
                let Some(face)=faces.get_mut(key)else{continue;};
                let face=face.as_object_mut().ok_or_else(||anyhow::anyhow!("Invalid selected face: {key}"))?;
                match op{
                    Op::Texture(id)=>{face.insert("texture".into(),json!(id));},
                    Op::AutoUv=>{face.remove("uv");},
                    Op::FullUv=>{face.insert("uv".into(),json!([0,0,16,16]));},
                    Op::Rotation(0)=>{face.remove("rotation");},
                    Op::Rotation(angle)=>{face.insert("rotation".into(),json!(angle));},
                    _=>unreachable!(),
                }
            }
        }
    }
    Ok(Command{index,expected:element.clone(),replacement})
}
fn present_mask(element:&Value)->u8{
    DIRECTIONS.into_iter().enumerate().fold(0,|mask,(i,key)|{
        if element.get("faces").and_then(|v|v.get(key)).is_some(){mask|(1<<i)}else{mask}
    })
}
#[derive(Default)]
pub struct Panel{
    index:Option<usize>,
    mask:u8,
    texture:String,
    rotation:u64,
    confirm:Option<(Value,u8)>,
    error:Option<String>,
    browser:crate::texture_browser::Browser,
}
impl Panel{
    pub fn show(&mut self,ui:&mut egui::Ui,index:usize,element:&Value,enabled:bool,command:&mut Option<Command>,source:&mut crate::texture_browser::Source<'_>){
        let present=present_mask(element);
        if self.index!=Some(index){
            *self=Self{index:Some(index),mask:present,texture:"#all".into(),..Default::default()};
        }
        if self.confirm.as_ref().is_some_and(|(e,mask)|e!=element||*mask!=self.mask){self.confirm=None;}
        if !enabled{self.confirm=None;}
        crate::ui_kit::section(ui,"면 관리 / 일괄 편집","□","면 관리 / 일괄 편집",false,|ui|{
            if !enabled{ui.weak("미리보기 갱신 또는 다른 편집 초안을 완료한 후 사용하세요.");}
            ui.add_enabled_ui(enabled,|ui|{
                ui.horizontal_wrapped(|ui|{
                    if ui.button("전체 선택").clicked(){self.mask=0x3f;}
                    if ui.button("기존 면").clicked(){self.mask=present;}
                    if ui.button("없는 면").clicked(){self.mask=!present&0x3f;}
                    if ui.button("선택 해제").clicked(){self.mask=0;}
                });
                let old=self.mask;
                egui::Grid::new("face_management_directions").num_columns(3).show(ui,|ui|{
                    for (i,key) in DIRECTIONS.into_iter().enumerate(){
                        let mut checked=self.mask&(1<<i)!=0;
                        let exists=present&(1<<i)!=0;
                        if ui.checkbox(&mut checked,format!("{} · {}",key,if exists{"있음"}else{"없음"})).changed(){
                            if checked{self.mask|=1<<i;}else{self.mask&=!(1<<i);}
                        }
                        if i%3==2{ui.end_row();}
                    }
                });
                if old!=self.mask||self.confirm.as_ref().is_some_and(|(_,mask)|*mask!=self.mask){self.confirm=None;}
                ui.label(format!("선택 {}개 · 기존 {}개 · 없는 {}개",self.mask.count_ones(),(self.mask&present).count_ones(),(self.mask&!present).count_ones()));
                let existing=self.mask&present!=0;
                let missing=self.mask&!present!=0;
                let mut op=None;
                ui.horizontal_wrapped(|ui|{
                    ui.label("텍스처");
                    ui.add(egui::TextEdit::singleline(&mut self.texture).desired_width(140.).char_limit(512));
                    self.browser.show(ui,&mut self.texture,source);
                    let valid=valid_texture(self.texture.trim());
                    if ui.add_enabled(missing&&valid,egui::Button::new("없는 면 추가")).clicked(){op=Some(Op::AddMissing(self.texture.trim().into()));}
                    if ui.add_enabled(existing&&valid,egui::Button::new("기존 면 텍스처 변경")).clicked(){op=Some(Op::Texture(self.texture.trim().into()));}
                });
                ui.add_enabled_ui(existing,|ui|{
                    ui.horizontal_wrapped(|ui|{
                        if ui.button("자동 UV").clicked(){op=Some(Op::AutoUv);}
                        if ui.button("전체 UV").clicked(){op=Some(Op::FullUv);}
                        egui::ComboBox::from_id_salt("batch_face_rotation").selected_text(format!("{}°",self.rotation)).show_ui(ui,|ui|{
                            for angle in [0,90,180,270]{ui.selectable_value(&mut self.rotation,angle,format!("{angle}°"));}
                        });
                        if ui.button("회전 적용").clicked(){op=Some(Op::Rotation(self.rotation));}
                        if ui.button("선택 면 삭제").clicked(){self.confirm=Some((element.clone(),self.mask));}
                    });
                });
                if self.confirm.as_ref().is_some_and(|(e,mask)|e==element&&*mask==self.mask){
                    ui.horizontal_wrapped(|ui|{
                        ui.colored_label(egui::Color32::YELLOW,format!("기존 면 {}개 삭제?",(self.mask&present).count_ones()));
                        if ui.button("삭제 확인").clicked(){op=Some(Op::Delete);}
                        if ui.button("취소").clicked(){self.confirm=None;}
                    });
                }
                if let Some(op)=op{
                    self.confirm=None;self.error=None;
                    match edit(index,element,self.mask,&op){
                        Ok(c) if c.expected!=c.replacement=>*command=Some(c),
                        Ok(_)=>self.error=Some("변경 사항 없음".into()),
                        Err(e)=>self.error=Some(e.to_string()),
                    }
                }
                if let Some(e)=&self.error{ui.colored_label(egui::Color32::YELLOW,e);}
                ui.weak("기존 면의 다른 속성은 유지됩니다. 작업마다 실행 취소 1회 / 저장 Ctrl+S.");
            });
        });
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn fixture()->Value{json!({"from":[0,0,0],"to":[16,16,16],"faces":{"down":{"texture":"#a","uv":[1,2,3,4],"rotation":90,"tintindex":1,"custom":true},"up":{"texture":"#b","cullface":"up"},"custom":{"keep":true}},"extra":123})}
    #[test]fn add_only_missing_preserves_existing_and_unknown(){
        let e=fixture();let c=edit(0,&e,0b111,&Op::AddMissing("#new".into())).unwrap();
        assert_eq!(c.replacement["faces"]["down"],e["faces"]["down"]);
        assert_eq!(c.replacement["faces"]["north"],json!({"texture":"#new"}));
        assert_eq!(c.replacement["faces"]["custom"],e["faces"]["custom"]);
        assert_eq!(c.replacement["extra"],123);
    }
    #[test]fn texture_and_uv_are_independent(){
        let e=fixture();let c=edit(0,&e,3,&Op::Texture("block/stone".into())).unwrap();
        assert_eq!(c.replacement["faces"]["down"]["uv"],e["faces"]["down"]["uv"]);
        assert_eq!(c.replacement["faces"]["up"]["cullface"],"up");
        let c=edit(0,&c.replacement,1,&Op::AutoUv).unwrap();
        assert!(c.replacement["faces"]["down"].get("uv").is_none());
        assert_eq!(c.replacement["faces"]["down"]["rotation"],90);
        assert_eq!(c.replacement["faces"]["down"]["custom"],true);
    }
    #[test]fn full_uv_rotation_and_delete_do_not_touch_unselected(){
        let e=fixture();let c=edit(0,&e,2,&Op::FullUv).unwrap();
        assert_eq!(c.replacement["faces"]["up"]["uv"],json!([0,0,16,16]));
        let c=edit(0,&c.replacement,1,&Op::Rotation(0)).unwrap();
        assert!(c.replacement["faces"]["down"].get("rotation").is_none());
        let c=edit(0,&c.replacement,2,&Op::Delete).unwrap();
        assert!(c.replacement["faces"].get("up").is_none());
        assert_eq!(c.replacement["faces"]["custom"],e["faces"]["custom"]);
    }
    #[test]fn empty_faces_can_be_created_and_recovered(){
        let e=json!({"from":[0,0,0],"to":[16,16,16]});
        let c=edit(0,&e,63,&Op::AddMissing("#all".into())).unwrap();
        assert_eq!(present_mask(&c.replacement),63);
        let c=edit(0,&c.replacement,63,&Op::Delete).unwrap();assert_eq!(present_mask(&c.replacement),0);
        assert_eq!(c.replacement["faces"],json!({}));
    }
    #[test]fn invalid_input_and_stale_command_are_rejected(){
        let e=fixture();
        assert!(edit(0,&e,0,&Op::Delete).is_err());
        assert!(edit(0,&e,128,&Op::Delete).is_err());
        assert!(edit(0,&e,1,&Op::Texture("../bad".into())).is_err());
        assert!(edit(0,&e,1,&Op::Rotation(15)).is_err());
        let c=edit(0,&e,1,&Op::Delete).unwrap();
        let mut root=json!({"elements":[{}]});assert!(crate::element_edit::apply(&mut root,&c).is_err());
        assert_eq!(root,json!({"elements":[{}]}));
        let mut bad=e;bad["faces"]["up"]=json!(true);
        assert!(edit(0,&bad,3,&Op::FullUv).is_err());
    }
}
