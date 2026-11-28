//! Item tint preview: RGB multiplication of straight-alpha texels.
use crate::{core::Project,mesh::Mesh,item_definition::Inputs,generated_item};
use anyhow::{bail,Context,Result};
use eframe::egui::{self,Color32};
use image::RgbaImage;
use serde_json::Value;
use std::{collections::{BTreeMap,BTreeSet},sync::atomic::{AtomicBool,Ordering}};
pub type Colors=Vec<Option<[u8;3]>>;
const MAX_TINTS:usize=64;
const MAX_VARIANTS:usize=64;
fn rgb(v:&Value)->Option<[u8;3]>{
    if let Some(n)=v.as_i64().and_then(|n|i32::try_from(n).ok()){
        let n=n as u32;return Some([(n>>16)as u8,(n>>8)as u8,n as u8]);
    }
    let a=v.as_array()?;if a.len()!=3{return None;}
    let mut out=[0;3];
    for (i,v) in a.iter().enumerate(){let x=v.as_f64()?;if !(0.0..=1.0).contains(&x){return None;}out[i]=(x*255.).round()as u8;}
    Some(out)
}
fn kind(v:&Value)->&str{let s=v["type"].as_str().unwrap_or("");s.strip_prefix("minecraft:").unwrap_or(s)}
fn dynamic(t:&str)->bool{matches!(t,"dye"|"firework"|"grass"|"map_color"|"potion"|"team"|"custom_model_data")}
fn key(path:&str,i:usize)->String{format!("{path}/tint/{i}")}
pub(crate) fn hex(value:&str)->Option<[u8;3]>{
    if value.len()!=6||!value.bytes().all(|b|b.is_ascii_hexdigit()){return None;}
    let n=u32::from_str_radix(value,16).ok()?;Some([(n>>16)as u8,(n>>8)as u8,n as u8])
}
fn hex_string(rgb:[u8;3])->String{format!("{:02X}{:02X}{:02X}",rgb[0],rgb[1],rgb[2])}
pub fn resolve(path:&str,value:Option<&Value>,inputs:&Inputs,issues:&mut Vec<String>)->Colors{
    let Some(value)=value else{return vec![];};
    let Some(arr)=value.as_array()else{issues.push(format!("{path}: tints must be an array"));return vec![];};
    if arr.len()>MAX_TINTS{issues.push(format!("{path}: tint count exceeds 64"));}
    arr.iter().take(MAX_TINTS).enumerate().map(|(i,v)|{
        let t=kind(v);
        let result=if t=="constant"{rgb(&v["value"])}
        else if dynamic(t){
            if let Some(s)=inputs.get(&key(path,i)){hex(s)}
            else{
                issues.push(format!("{path}: tint {i} ({t}) uses preview default, not game state"));
                rgb(&v["default"])
            }
        }else{None};
        if result.is_none(){issues.push(format!("{path}: tint {i} ({t}) unresolved; uncolored"));}
        result
    }).collect()
}
pub fn controls(ui:&mut egui::Ui,path:&str,value:&Value,inputs:&mut Inputs){
    let Some(a)=value.as_array()else{ui.colored_label(Color32::YELLOW,"tints 배열 오류");return;};
    ui.collapsing(format!("색상 Tint {}개",a.len()),|ui|{
        for (i,v) in a.iter().take(MAX_TINTS).enumerate(){
            ui.push_id(i,|ui|{
                let t=kind(v);let key=key(path,i);
                ui.horizontal_wrapped(|ui|{
                    ui.label(format!("#{i} · {t}"));
                    if t=="constant"{
                        if let Some(rgb)=rgb(&v["value"]){ui.colored_label(Color32::from_rgb(rgb[0],rgb[1],rgb[2]),format!("#{}",hex_string(rgb)));}
                        else{ui.colored_label(Color32::YELLOW,"잘못된 RGB");}
                    }else if dynamic(t){
                        let mut manual=inputs.contains_key(&key);
                        let mut color=inputs.get(&key).and_then(|v|hex(v)).or_else(||rgb(&v["default"])).unwrap_or([255;3]);
                        if ui.checkbox(&mut manual,"수동 색상").changed(){
                            if manual{inputs.insert(key.clone(),hex_string(color));}else{inputs.remove(&key);}
                        }
                        if manual{
                            if ui.color_edit_button_srgb(&mut color).changed(){inputs.insert(key.clone(),hex_string(color));}
                            ui.weak(format!("#{}",hex_string(color)));
                        }else{ui.weak("기본값 / 미해결 · 게임 상태 미계산");}
                    }else{ui.colored_label(Color32::YELLOW,"미지원 tint 유형");}
                });
            });
        }
    });
}
pub fn multiply(image:&mut RgbaImage,rgb:[u8;3],cancel:&AtomicBool)->Result<()>{
    for row in image.rows_mut(){
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        for p in row{for i in 0..3{p[i]=((p[i]as u16*rgb[i]as u16+127)/255)as u8;}}
    }
    Ok(())
}
fn variant_key(path:&str,rgb:[u8;3])->String{format!("tint-preview:{}:{path}",hex_string(rgb))}
pub fn apply_faces(project:&Project,mesh:&mut Mesh,overlays:&mut BTreeMap<String,RgbaImage>,colors:&[Option<[u8;3]>],cancel:&AtomicBool)->Result<()>{
    let mut issues=BTreeSet::new();
    let mut variants=overlays.keys().filter(|k|k.starts_with("tint-preview:")).count();
    for s in &mut mesh.surfaces{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        let Some(index)=s.tint_index else{continue;};
        let Some(Some(rgb))=colors.get(index as usize)else{continue;};
        if *rgb==[255;3]{continue;}
        let Some(path)=s.texture.as_ref()else{continue;};
        let key=variant_key(path,*rgb);
        if !overlays.contains_key(&key){
            if variants>=MAX_VARIANTS{issues.insert("Tint texture variant limit reached (64)".to_string());continue;}
            let result=if let Some(image)=overlays.get(path){generated_item::bounded(image)}else{
                project.local(path).context("Tint texture unavailable locally").and_then(|p|generated_item::read_png(&p)).and_then(|image|generated_item::bounded(&image))
            };
            let(mut image,scaled)=match result{Ok(x)=>x,Err(e)=>{issues.insert(format!("{path}: {e:#}"));continue;}};
            if scaled{issues.insert(format!("{path}: tint texture downsampled to 512px"));}
            multiply(&mut image,*rgb,cancel)?;
            overlays.insert(key.clone(),image);variants+=1;
        }
        s.texture=Some(key);
    }
    for issue in issues.into_iter().take(128){mesh.issue(issue);}
    Ok(())
}
#[cfg(test)]
mod tests{
    use super::*;use serde_json::json;use image::Rgba;
    #[test]fn packed_signed_and_normalized_rgb(){
        assert_eq!(rgb(&json!(-1)),Some([255;3]));assert_eq!(rgb(&json!(0x123456)),Some([18,52,86]));
        assert_eq!(rgb(&json!([0.5,0.,1.])),Some([128,0,255]));assert!(rgb(&json!([1.1,0,0])).is_none());assert!(rgb(&json!(4294967296i64)).is_none());
    }
    #[test]fn constant_and_dynamic_keep_index_order(){
        let v=json!([{"type":"minecraft:constant","value":0x123456},{"type":"minecraft:dye","default":-1},{"type":"unknown"},{"type":"minecraft:grass"}]);
        let mut issues=vec![];let inputs=Inputs::from([("model/tint/1".into(),"00FF00".into()),("model/tint/3".into(),"AB1234".into())]);
        assert_eq!(resolve("model",Some(&v),&inputs,&mut issues),vec![Some([18,52,86]),Some([0,255,0]),None,Some([171,18,52])]);assert_eq!(issues.len(),1);
    }
    #[test]fn defaults_flag_approximation_and_invalid_override(){
        let v=json!([{"type":"potion","default":[0.,0.5,1.]}]);let mut issues=vec![];
        assert_eq!(resolve("p",Some(&v),&Inputs::new(),&mut issues),vec![Some([0,128,255])]);assert!(!issues.is_empty());
        assert_eq!(resolve("p",Some(&v),&Inputs::from([("p/tint/0".into(),"not-rgb".into())]),&mut vec![]),vec![None]);
    }
    #[test]fn multiply_preserves_alpha_and_white_identity(){
        let mut img=RgbaImage::from_pixel(2,1,Rgba([200,100,50,127]));
        multiply(&mut img,[255;3],&AtomicBool::new(false)).unwrap();assert_eq!(img.get_pixel(0,0).0,[200,100,50,127]);
        multiply(&mut img,[128,0,255],&AtomicBool::new(false)).unwrap();assert_eq!(img.get_pixel(0,0).0,[100,0,50,127]);
        assert!(multiply(&mut img,[0;3],&AtomicBool::new(true)).is_err());
    }
    #[test]fn variants_separate_source_and_color(){
        assert_ne!(variant_key("a",[0;3]),variant_key("a",[255;3]));assert_ne!(variant_key("a",[0;3]),variant_key("b",[0;3]));
    }
}
