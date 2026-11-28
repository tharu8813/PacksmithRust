//! Transactional mcmeta timeline, using the original sprite sheet as a thumbnail atlas.
use crate::{animation::Animation,core::Project,generated_item};
use anyhow::{bail,Context,Result};
use eframe::egui::{self,Color32,Pos2,Rect,TextureHandle,TextureOptions,Vec2};
use image::RgbaImage;
use serde_json::{json,Value};
use std::{path::PathBuf,sync::Arc};
const PAGE:usize=24;
const MAX_FRAMES:usize=4096;
const MAX_BYTES:usize=1024*1024;
#[derive(Clone)]
struct Draft{
    original:Arc<Value>,value:Value,selected:usize,page:usize,drag:Option<usize>,
}
impl Draft{
    fn new(root:&Value)->Result<Self>{
        if !root.is_object(){bail!("Metadata must be an object");}
        if serde_json::to_vec(root)?.len()>MAX_BYTES{bail!("Metadata exceeds 1 MiB");}
        let mut value=root.clone();
        if value.get("animation").is_none(){value["animation"]=json!({});}
        if !value["animation"].is_object(){bail!("animation must be an object; repair in full JSON");}
        Ok(Self{original:Arc::new(root.clone()),value,selected:0,page:0,drag:None})
    }
    fn parsed(&self,dims:(u32,u32))->Result<Animation>{
        Animation::parse(&self.value,dims.0,dims.1)?.context("Missing animation section")
    }
    fn materialize(&mut self,a:&Animation)->Result<&mut Vec<Value>>{
        if self.value["animation"].get("frames").is_none()||self.value["animation"]["frames"].as_array().is_some_and(Vec::is_empty){
            self.value["animation"]["frames"]=json!(a.frames.iter().map(|f|f.index).collect::<Vec<_>>());
        }
        self.value["animation"]["frames"].as_array_mut().context("Invalid frame array")
    }
    fn move_frame(&mut self,a:&Animation,from:usize,to:usize)->Result<()>{
        let frames=self.materialize(a)?;
        if from>=frames.len()||to>=frames.len(){bail!("Frame position out of bounds");}
        let item=frames.remove(from);frames.insert(to,item);
        self.selected=to;self.page=to/PAGE;Ok(())
    }
    fn apply(&self,root:&mut Value,dims:(u32,u32))->Result<()>{
        if root!=self.original.as_ref(){bail!("Metadata changed; reopen the draft");}
        if serde_json::to_vec(&self.value)?.len()>MAX_BYTES{bail!("Metadata exceeds 1 MiB");}
        self.parsed(dims)?;
        *root=self.value.clone();Ok(())
    }
}
fn set_index(frame:&mut Value,index:u32){
    if frame.is_object(){frame["index"]=json!(index);}else{*frame=json!(index);}
}
fn set_time(frame:&mut Value,index:u32,time:Option<u32>){
    if let Some(t)=time{
        if frame.is_object(){frame["time"]=json!(t);}else{*frame=json!({"index":index,"time":t});}
    }else if let Some(o)=frame.as_object_mut(){o.remove("time");}
}
#[derive(Default)]
pub struct Timeline{
    key:Option<(PathBuf,String,bool)>,
    source:Option<Result<((u32,u32),TextureHandle),String>>,
}
impl Timeline{
    pub fn clear(&mut self){*self=Self::default();}
    fn texture(ui:&egui::Ui,image:&RgbaImage)->Result<((u32,u32),TextureHandle)>{
        let dims=image.dimensions();
        if dims.0==0||dims.1==0||dims.0>4096||dims.1>4096{bail!("Invalid texture dimensions");}
        // A single atlas, not thousands of individual texture allocations.
        let scale=(1024.0/dims.0.max(dims.1)as f32).min(1.);
        let resized=if scale<1.{Some(image::imageops::resize(image,((dims.0 as f32*scale).round()as u32).max(1),((dims.1 as f32*scale).round()as u32).max(1),image::imageops::FilterType::Nearest))}else{None};
        let image=resized.as_ref().unwrap_or(image);
        let ci=egui::ColorImage::from_rgba_unmultiplied([image.width()as usize,image.height()as usize],image.as_raw());
        Ok((dims,ui.ctx().load_texture("animation-timeline-atlas",ci,TextureOptions::NEAREST)))
    }
    pub fn show(&mut self,ui:&mut egui::Ui,project:&Project,name:&str,root:&mut Value,open:Option<&RgbaImage>){
        egui::CollapsingHeader::new("애니메이션 타임라인 편집기").default_open(true).show(ui,|ui|{
            let Some(png)=name.strip_suffix(".mcmeta")else{return;};
            let key=(project.dir.clone(),name.to_owned(),open.is_some());
            if self.key.as_ref()!=Some(&key){self.clear();self.key=Some(key);}
            if ui.small_button("원본 PNG 다시 읽기").clicked(){self.source=None;}
            if self.source.is_none(){
                let loaded=if let Some(im)=open{Self::texture(ui,im)}else{
                    project.local(png).context("PNG unavailable locally; open texture first").and_then(|p|generated_item::read_png(&p)).and_then(|im|Self::texture(ui,&im))
                };
                self.source=Some(loaded.map_err(|e|format!("{e:#}")));
            }
            let (dims,texture)=match self.source.as_ref().unwrap(){Ok((d,t))=>(*d,t),Err(e)=>{ui.colored_label(Color32::YELLOW,e);return;}};
            ui.weak(format!("원본 {} × {} px · {}",dims.0,dims.1,if open.is_some(){"열린 PNG 수정본"}else{"로컬 PNG"}));
            let id=ui.id().with((&project.dir,name,"timeline_draft"));
            let mut draft=ui.ctx().data_mut(|d|d.get_temp::<Draft>(id));
            if draft.is_none()&&ui.button("타임라인 편집 시작").clicked(){
                match Draft::new(root){Ok(d)=>draft=Some(d),Err(e)=>{ui.colored_label(Color32::YELLOW,e.to_string());}}
            }
            let mut finish=false;
            if let Some(d)=&mut draft{
                ui.weak("초안 · 적용 후 Ctrl+S로 저장 · 원본 PNG 변경 없음");
                if ui.button("초안 버리기 / 닫기").clicked(){finish=true;}
                if root!=d.original.as_ref(){ui.colored_label(Color32::YELLOW,"원본 메타데이터가 변경되었습니다. 초안을 다시 여세요.");}
                else if !finish{
                    settings(ui,&mut d.value["animation"],dims);
                    match d.parsed(dims){
                        Ok(a)=>timeline(ui,d,&a,texture),
                        Err(e)=>{ui.colored_label(Color32::YELLOW,format!("구조 검사: {e:#}"));ui.weak("크기/설정을 수정하거나 전체 JSON 편집기를 사용하세요.");if ui.button("재생 순서를 기본값으로 초기화").clicked(){d.value["animation"].as_object_mut().unwrap().remove("frames");d.selected=0;d.page=0;d.drag=None;}}
                    }
                    let valid=d.parsed(dims).is_ok()&&serde_json::to_vec(&d.value).is_ok_and(|b|b.len()<=MAX_BYTES);
                    if ui.add_enabled(valid,egui::Button::new("타임라인 적용")).clicked(){match d.apply(root,dims){Ok(())=>finish=true,Err(e)=>{ui.colored_label(Color32::YELLOW,e.to_string());}}}
                }
            }
            if finish{draft=None;}
            ui.ctx().data_mut(|data|{if let Some(d)=draft{data.insert_temp(id,d);}else{data.remove::<Draft>(id);}});
        });
    }
}
fn settings(ui:&mut egui::Ui,a:&mut Value,dims:(u32,u32)){
    ui.horizontal_wrapped(|ui|{
        for (key,label,limit) in [("width","너비",dims.0),("height","높이",dims.1)]{
            let mut explicit=a.get(key).is_some();
            let mut number=a[key].as_u64().and_then(|n|u32::try_from(n).ok()).unwrap_or(dims.0.min(dims.1));
            if ui.checkbox(&mut explicit,label).changed(){
                if explicit{a[key]=json!(number);}else{a.as_object_mut().unwrap().remove(key);}
            }
            if explicit&&ui.add(egui::DragValue::new(&mut number).range(1..=limit).clamp_existing_to_range(false)).changed(){a[key]=json!(number);}
        }
    });
    ui.horizontal_wrapped(|ui|{
        let mut ticks=a["frametime"].as_u64().unwrap_or(1).min(u32::MAX as u64)as u32;
        ui.label("기본 재생 시간 (tick)");
        if ui.add(egui::DragValue::new(&mut ticks).range(1..=i32::MAX as u32).clamp_existing_to_range(false)).changed(){a["frametime"]=json!(ticks);}
        let mut interpolate=a["interpolate"].as_bool().unwrap_or(false);
        if ui.checkbox(&mut interpolate,"보간").changed(){a["interpolate"]=json!(interpolate);}
    });
}
fn draw_thumb(ui:&egui::Ui,rect:Rect,texture:&TextureHandle,a:&Animation,index:u32){
    let x=(index%a.columns)as f32/a.columns as f32;let y=(index/a.columns)as f32/a.rows as f32;
    let uv=Rect::from_min_max(Pos2::new(x,y),Pos2::new(x+1./a.columns as f32,y+1./a.rows as f32));
    let size=Vec2::new(a.width as f32,a.height as f32);let scale=(rect.width()/size.x).min(rect.height()/size.y);
    let target=Rect::from_center_size(rect.center(),size*scale);
    let painter=ui.painter_at(rect);
    painter.rect_filled(rect,2.,Color32::from_gray(70));
    painter.image(texture.id(),target,uv,Color32::WHITE);
}
fn timeline(ui:&mut egui::Ui,d:&mut Draft,a:&Animation,texture:&TextureHandle){
    let len=a.frames.len();let pages=len.div_ceil(PAGE);
    d.selected=d.selected.min(len-1);d.page=d.page.min(pages-1);
    ui.strong(format!("재생 순서 · {len}개 구간 / {:.2}초",a.total as f64/20.));
    ui.horizontal(|ui|{
        if ui.add_enabled(d.page>0,egui::Button::new("◀")).clicked(){d.page-=1;d.drag=None;}
        ui.label(format!("페이지 {} / {}",d.page+1,pages));
        if ui.add_enabled(d.page+1<pages,egui::Button::new("▶")).clicked(){d.page+=1;d.drag=None;}
    });
    let start=d.page*PAGE;let end=(start+PAGE).min(len);let mut drop_target=None;
    egui::ScrollArea::horizontal().id_salt("timeline_cards").max_height(112.).show(ui,|ui|{
        ui.horizontal(|ui|{
            for pos in start..end{
                let f=a.frames[pos];
                ui.push_id(pos,|ui|{
                    let (rect,response)=ui.allocate_exact_size(Vec2::new(78.,98.),egui::Sense::click_and_drag());
                    let painter=ui.painter_at(rect);
                    painter.rect_filled(rect,4.,if d.selected==pos{Color32::from_rgb(46,79,111)}else{Color32::from_gray(38)});
                    let thumb=Rect::from_min_size(rect.min+Vec2::new(10.,5.),Vec2::splat(58.));
                    draw_thumb(ui,thumb,texture,a,f.index);
                    painter.text(rect.center_top()+Vec2::new(0.,68.),egui::Align2::CENTER_TOP,format!("#{} → {}",pos+1,f.index),egui::FontId::proportional(11.),Color32::WHITE);
                    painter.text(rect.center_top()+Vec2::new(0.,83.),egui::Align2::CENTER_TOP,format!("{} tick",f.ticks),egui::FontId::proportional(11.),Color32::LIGHT_GRAY);
                    if response.clicked(){d.selected=pos;}
                    if response.drag_started(){d.selected=pos;d.drag=Some(pos);}
                    if d.drag.is_some()&&ui.input(|i|i.pointer.interact_pos().is_some_and(|p|rect.contains(p))){drop_target=Some(pos);}
                });
            }
        });
    });
    if let Some(from)=d.drag{
        if !ui.input(|i|i.pointer.primary_down()){
            if let Some(to)=drop_target{let _=d.move_frame(a,from,to);}
            d.drag=None;
            return;
        }
    }
    ui.weak("카드를 드래그해 현재 페이지 내 순서 변경 · 버튼으로 페이지 경계 이동");
    let selected=d.selected;let f=a.frames[selected];
    let mut index=f.index;let mut custom=d.value["animation"]["frames"].as_array().and_then(|v|v.get(selected)).and_then(|v|v.get("time")).is_some();
    let mut ticks=f.ticks;let mut edit=false;
    ui.horizontal_wrapped(|ui|{
        ui.label(format!("구간 {}",selected+1));ui.label("원본 프레임");
        edit|=ui.add(egui::DragValue::new(&mut index).range(0..=a.columns*a.rows-1)).changed();
        edit|=ui.checkbox(&mut custom,"개별 시간").changed();
        if custom{edit|=ui.add(egui::DragValue::new(&mut ticks).range(1..=i32::MAX as u32)).changed();}
    });
    if edit{if let Ok(frames)=d.materialize(a){if let Some(v)=frames.get_mut(selected){set_index(v,index);set_time(v,index,custom.then_some(ticks));}}}
    let mut op=None;
    ui.horizontal_wrapped(|ui|{
        if ui.add_enabled(selected>0,egui::Button::new("← 이동")).clicked(){op=Some(0);}
        if ui.add_enabled(selected+1<len,egui::Button::new("이동 →")).clicked(){op=Some(1);}
        if ui.add_enabled(len<MAX_FRAMES,egui::Button::new("복제")).clicked(){op=Some(2);}
        if ui.add_enabled(len<MAX_FRAMES,egui::Button::new("+ 구간")).clicked(){op=Some(3);}
        if ui.add_enabled(len>1,egui::Button::new("삭제")).clicked(){op=Some(4);}
        if ui.button("기본 순서").clicked(){op=Some(5);}
    });
    match op{
        Some(0)=>{let _=d.move_frame(a,selected,selected-1);},
        Some(1)=>{let _=d.move_frame(a,selected,selected+1);},
        Some(2)|Some(3)=>{if let Ok(frames)=d.materialize(a){
            let next=if op==Some(2){frames[selected].clone()}else{json!(0)};
            frames.insert(selected+1,next);d.selected=selected+1;d.page=d.selected/PAGE;
        }},
        Some(4)=>{if let Ok(frames)=d.materialize(a){frames.remove(selected);d.selected=selected.min(frames.len()-1);d.page=d.selected/PAGE;}},
        Some(5)=>{d.value["animation"].as_object_mut().unwrap().remove("frames");d.selected=0;d.page=0;},
        _=>{}
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn implicit_order_materializes_and_reorders(){
        let mut d=Draft::new(&json!({"animation":{"frametime":3}})).unwrap();
        let a=d.parsed((16,48)).unwrap();d.move_frame(&a,0,2).unwrap();
        assert_eq!(d.value["animation"]["frames"],json!([1,2,0]));assert_eq!(d.parsed((16,48)).unwrap().total,9);
    }
    #[test]fn frame_object_metadata_preserved(){
        let mut v=json!({"index":1,"time":3,"custom":true});
        set_index(&mut v,2);set_time(&mut v,2,None);assert_eq!(v,json!({"index":2,"custom":true}));
        set_time(&mut v,2,Some(5));assert_eq!(v["custom"],true);assert_eq!(v["time"],5);
        let mut v=json!(0);set_time(&mut v,0,Some(2));assert_eq!(v,json!({"index":0,"time":2}));
    }
    #[test]fn apply_is_atomic_and_preserves_unrelated_sections(){
        let mut root=json!({"texture":{"blur":true},"animation":{"frametime":2,"extension":7}});
        let mut d=Draft::new(&root).unwrap();d.value["animation"]["frametime"]=json!(4);
        d.apply(&mut root,(16,32)).unwrap();assert_eq!(root["texture"]["blur"],true);assert_eq!(root["animation"]["extension"],7);
        let mut d=Draft::new(&root).unwrap();d.value["animation"]["width"]=json!(3);let before=root.clone();assert!(d.apply(&mut root,(16,32)).is_err());assert_eq!(root,before);
    }
    #[test]fn stale_root_rejected(){
        let mut root=json!({"animation":{}});let d=Draft::new(&root).unwrap();root["animation"]["frametime"]=json!(2);assert!(d.apply(&mut root,(16,32)).is_err());
    }
    #[test]fn missing_animation_initializes_without_dropping_texture_section(){
        let mut root=json!({"texture":{"clamp":true}});let d=Draft::new(&root).unwrap();d.apply(&mut root,(8,16)).unwrap();assert_eq!(root["texture"]["clamp"],true);assert_eq!(root["animation"],json!({}));
    }
    #[test]fn repeated_frame_moves_preserve_distinct_times(){
        let mut d=Draft::new(&json!({"animation":{"frames":[{"index":0,"time":3},{"index":0,"time":5},1]}})).unwrap();
        let a=d.parsed((16,32)).unwrap();d.move_frame(&a,0,1).unwrap();
        assert_eq!(d.parsed((16,32)).unwrap().frames.iter().map(|f|f.ticks).collect::<Vec<_>>(),vec![5,3,1]);
    }
}
