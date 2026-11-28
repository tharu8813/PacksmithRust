//! Project-local RGBA swatches and bounded color extraction/replacement.
use super::{Pixel,pixel_selection::Region};
use crate::core::{self,Project};
use anyhow::{bail,Result};
use eframe::egui::{self,Color32,Ui,Vec2};
use image::{Rgba,RgbaImage};
use serde::{Deserialize,Serialize};
use std::{collections::BTreeMap,fs,io::{self,Read},path::{Path,PathBuf}};
type Color=[u8;4];
const MAX_SWATCHES:usize=128;
const MAX_RECENT:usize=24;
const MAX_SAMPLES:usize=262144;
const MAX_EXTRACTED:usize=32;
const MAX_FILE:u64=32*1024;
#[derive(Clone,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct File{version:u32,colors:Vec<Color>}
fn validate(file:File)->Result<Vec<Color>>{
    if file.version!=1||file.colors.len()>MAX_SWATCHES{bail!("Unsupported palette format or color limit");}
    let mut seen=std::collections::BTreeSet::new();
    if file.colors.iter().any(|c|!seen.insert(*c)){bail!("Duplicate palette colors");}
    Ok(file.colors)
}
fn read_palette(path:&Path)->Result<Vec<Color>>{
    let meta=match fs::symlink_metadata(path){Ok(m)=>m,Err(e) if e.kind()==io::ErrorKind::NotFound=>return Ok(vec![]),Err(e)=>return Err(e.into())};
    if !meta.is_file()||meta.len()>MAX_FILE{bail!("Invalid palette file type or size");}
    let mut bytes=Vec::new();fs::File::open(path)?.take(MAX_FILE+1).read_to_end(&mut bytes)?;
    if bytes.len()as u64>MAX_FILE{bail!("Palette exceeds file size limit");}
    validate(serde_json::from_slice(&bytes)?)
}
fn write_palette(path:&Path,colors:&[Color])->Result<()>{
    let file=File{version:1,colors:colors.to_vec()};validate(file.clone())?;
    core::atomic(path,&serde_json::to_vec_pretty(&file)?)
}
fn format_hex(c:Color)->String{format!("#{:02X}{:02X}{:02X}{:02X}",c[0],c[1],c[2],c[3])}
fn parse_hex(s:&str)->Option<Color>{
    let s=s.trim();let s=s.strip_prefix('#').unwrap_or(s);
    if !matches!(s.len(),6|8)||!s.bytes().all(|b|b.is_ascii_hexdigit()){return None;}
    let v=u32::from_str_radix(s,16).ok()?;
    let v=if s.len()==6{(v<<8)|255}else{v};
    Some([(v>>24)as u8,(v>>16)as u8,(v>>8)as u8,v as u8])
}
fn insert_color(colors:&mut Vec<Color>,c:Color)->bool{
    if colors.len()>=MAX_SWATCHES||colors.contains(&c){return false;}
    colors.push(c);true
}
fn recent(colors:&mut Vec<Color>,c:Color){
    colors.retain(|v|*v!=c);colors.insert(0,c);colors.truncate(MAX_RECENT);
}
fn extract(image:&RgbaImage)->Vec<Color>{
    let n=image.width()as usize*image.height()as usize;
    if n==0{return vec![];}
    let step=n.div_ceil(MAX_SAMPLES).max(1);
    let mut counts=BTreeMap::<Color,u32>::new();
    // Midpoint sampling in each block; exact histogram for small textures.
    for i in (0..n).step_by(step){
        let pos=i+(n-i).min(step)/2;
        let pos=pos.min(n-1);
        let c=image.get_pixel((pos%image.width()as usize)as u32,(pos/image.width()as usize)as u32).0;
        if c[3]!=0{*counts.entry(c).or_default()+=1;}
    }
    let mut ranked:Vec<_>=counts.into_iter().collect();
    ranked.sort_unstable_by(|a,b|b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    ranked.into_iter().take(MAX_EXTRACTED).map(|(c,_)|c).collect()
}
#[derive(Default)]
pub struct Palette{
    project:Option<PathBuf>,colors:Vec<Color>,recent:Vec<Color>,load_error:Option<String>,save_error:Option<String>,
}
impl Palette{
    pub fn clear(&mut self){*self=Self::default();}
    fn ensure(&mut self,project:&Project){
        if self.project.as_ref()==Some(&project.dir){return;}
        self.clear();self.project=Some(project.dir.clone());self.reload(project);
    }
    fn reload(&mut self,project:&Project){
        match project.palette_path().and_then(|p|read_palette(&p)){
            Ok(colors)=>{self.colors=colors;self.load_error=None;self.save_error=None;},
            Err(e)=>{self.load_error=Some(format!("{e:#}"));}
        }
    }
    fn commit(&mut self,project:&Project,next:Vec<Color>){
        if self.load_error.is_some()||next==self.colors{return;}
        match project.palette_path().and_then(|p|write_palette(&p,&next)){
            Ok(())=>{self.colors=next;self.save_error=None;},
            Err(e)=>self.save_error=Some(format!("{e:#}")),
        }
    }
    pub(super) fn colors(&self)->&[[u8;4]]{&self.colors}
    pub(super) fn record(&mut self,c:Color){recent(&mut self.recent,c);}
}
pub(super) struct ColorEdit{
    hex:String,synced:Option<Color>,source:Color,match_alpha:bool,extracted:Vec<Color>,delete_mode:bool,
}
impl Default for ColorEdit{
    fn default()->Self{Self{hex:String::new(),synced:None,source:[255;4],match_alpha:true,extracted:vec![],delete_mode:false}}
}
fn swatch(ui:&mut Ui,c:Color,selected:bool)->egui::Response{
    let(rect,r)=ui.allocate_exact_size(Vec2::splat(25.),egui::Sense::click());
    let painter=ui.painter_at(rect);
    painter.rect_filled(rect,3.,Color32::from_gray(95));
    painter.rect_filled(egui::Rect::from_min_size(rect.min,rect.size()*0.5),0.,Color32::from_gray(170));
    painter.rect_filled(egui::Rect::from_min_size(rect.center(),rect.size()*0.5),0.,Color32::from_gray(170));
    painter.rect_filled(rect,3.,Color32::from_rgba_unmultiplied(c[0],c[1],c[2],c[3]));
    painter.rect_stroke(rect,3.,egui::Stroke::new(if selected{2f32}else{1f32},if selected{Color32::WHITE}else{Color32::GRAY}),egui::StrokeKind::Inside);
    r.on_hover_text(format_hex(c))
}
fn replacement(old:Color,source:Color,target:Color,match_alpha:bool)->Option<Color>{
    if match_alpha{(old==source).then_some(target)}
    else if old[..3]==source[..3]{Some([target[0],target[1],target[2],old[3]])}
    else{None}
}
fn in_region(region:Option<Region>,x:u32,y:u32)->bool{region.is_none_or(|q|q.contains(x,y))}
impl Pixel{
    fn replace_color(&mut self,source:Color,target:Color,match_alpha:bool)->bool{
        if !self.stack.editable(){return false;}
        let clip=self.selection.region;
        let image=&self.stack.layers[self.stack.active].pixels;
        let any=image.enumerate_pixels().any(|(x,y,p)|in_region(clip,x,y)&&replacement(p.0,source,target,match_alpha).is_some_and(|c|c!=p.0));
        if !any{return false;}
        self.snapshot();let image=self.stack.active_mut();
        for (x,y,p) in image.enumerate_pixels_mut(){
            if in_region(clip,x,y){if let Some(c)=replacement(p.0,source,target,match_alpha){*p=Rgba(c);}}
        }
        self.last=None;self.selection.cancel_gesture();true
    }
    pub(super) fn palette_ui(&mut self,ui:&mut Ui,palette:&mut Palette,project:&Project)->bool{
        palette.ensure(project);
        let mut changed=false;
        egui::CollapsingHeader::new("색상 팔레트").default_open(false).show(ui,|ui|{
            if self.color_edit.synced!=Some(self.color){
                self.color_edit.hex=format_hex(self.color);self.color_edit.synced=Some(self.color);
            }
            ui.horizontal_wrapped(|ui|{
                ui.label("HEX");
                let field=ui.add(egui::TextEdit::singleline(&mut self.color_edit.hex).desired_width(92.).char_limit(12));
                let apply=ui.button("적용").clicked()||(field.lost_focus()&&ui.input(|i|i.key_pressed(egui::Key::Enter)));
                if apply{if let Some(c)=parse_hex(&self.color_edit.hex){self.color=c;self.color_edit.synced=Some(c);self.color_edit.hex=format_hex(c);}}
                if parse_hex(&self.color_edit.hex).is_none(){ui.colored_label(Color32::YELLOW,"RRGGBB 또는 RRGGBBAA");}
                for (i,label) in ["R","G","B","A"].iter().enumerate(){
                    ui.label(*label);ui.add(egui::DragValue::new(&mut self.color[i]).range(0..=255));
                }
            });
            let mut next=palette.colors.clone();
            ui.horizontal_wrapped(|ui|{
                if ui.add_enabled(palette.load_error.is_none()&&next.len()<MAX_SWATCHES&&!next.contains(&self.color),egui::Button::new("+ 현재 색상")).clicked(){insert_color(&mut next,self.color);}
                ui.checkbox(&mut self.color_edit.delete_mode,"삭제 모드");
                if ui.small_button("팔레트 다시 읽기").clicked(){palette.reload(project);next=palette.colors.clone();}
                ui.weak(format!("{} / {}",next.len(),MAX_SWATCHES));
            });
            if let Some(e)=&palette.load_error{ui.colored_label(Color32::YELLOW,format!("팔레트 읽기 실패 · 덮어쓰기 차단: {e}"));}
            if let Some(e)=&palette.save_error{ui.colored_label(Color32::YELLOW,format!("팔레트 저장 실패: {e}"));}
            let mut remove=None;
            egui::ScrollArea::vertical().id_salt("saved_swatches").max_height(120.).show(ui,|ui|{
                ui.horizontal_wrapped(|ui|{
                    for(i,&c)in next.iter().enumerate(){
                        ui.push_id(i,|ui|{
                            if swatch(ui,c,self.color==c).clicked(){
                                if self.color_edit.delete_mode&&palette.load_error.is_none(){remove=Some(i);}
                                else{self.color=c;}
                            }
                        });
                    }
                });
            });
            if let Some(i)=remove{next.remove(i);}
            if !palette.recent.is_empty(){
                ui.weak("최근 그린 색상 · 현재 프로젝트 세션");
                ui.horizontal_wrapped(|ui|{for &c in &palette.recent{if swatch(ui,c,self.color==c).clicked(){self.color=c;}}});
            }
            ui.horizontal_wrapped(|ui|{
                if ui.button("합성 텍스처에서 색상 추출").clicked(){self.color_edit.extracted=extract(&self.image);}
                if ui.button("활성 레이어에서 추출").clicked(){self.color_edit.extracted=extract(&self.stack.layers[self.stack.active].pixels);}
                if ui.add_enabled(palette.load_error.is_none()&&!self.color_edit.extracted.is_empty()&&next.len()<MAX_SWATCHES,egui::Button::new("추출 색상 추가")).clicked(){
                    for &c in &self.color_edit.extracted{insert_color(&mut next,c);}
                }
            });
            if !self.color_edit.extracted.is_empty(){
                ui.weak("상위 32색 · 큰 이미지에서는 표본 추출 · 투명 픽셀 제외");
                ui.horizontal_wrapped(|ui|{for &c in &self.color_edit.extracted{if swatch(ui,c,self.color==c).clicked(){self.color=c;}}});
            }
            palette.commit(project,next);
            ui.separator();
            ui.strong("색상 일괄 교체");
            ui.horizontal_wrapped(|ui|{
                ui.label("찾을 색상");ui.color_edit_button_srgba_unmultiplied(&mut self.color_edit.source);
                if ui.small_button("현재 색상 사용").clicked(){self.color_edit.source=self.color;}
                ui.label("→");swatch(ui,self.color,false);
                ui.checkbox(&mut self.color_edit.match_alpha,"RGBA 완전 일치");
            });
            ui.weak(if self.color_edit.match_alpha{"RGBA가 일치하는 픽셀을 현재 색상으로 교체"}else{"RGB 일치 픽셀의 RGB만 교체 · 알파 유지"});
            ui.weak("활성 레이어 / 선택 영역 기준 · 한 번의 실행 취소");
            if ui.add_enabled(self.stack.editable(),egui::Button::new("일괄 교체 적용")).clicked(){
                let source=self.color_edit.source;let target=self.color;let mode=self.color_edit.match_alpha;
                if self.replace_color(source,target,mode){changed=true;palette.record(target);}
            }
        });changed
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn rgba_hex_and_invalid_input(){
        assert_eq!(parse_hex("#123456"),Some([18,52,86,255]));assert_eq!(parse_hex("12345680"),Some([18,52,86,128]));
        assert_eq!(format_hex([18,52,86,128]),"#12345680");for s in ["#123","GG123456","한글12","123456789"]{assert!(parse_hex(s).is_none());}
    }
    #[test]fn swatch_limit_dedup_and_recent_order(){
        let mut c=vec![];assert!(insert_color(&mut c,[1;4]));assert!(!insert_color(&mut c,[1;4]));
        for i in 2..=128{assert!(insert_color(&mut c,[i;4]));}assert!(!insert_color(&mut c,[200;4]));
        let mut r=vec![];for i in 0..30{recent(&mut r,[i;4]);}recent(&mut r,[10;4]);assert_eq!(r[0],[10;4]);assert_eq!(r.len(),24);assert_eq!(r.iter().filter(|c|**c==[10;4]).count(),1);
    }
    #[test]fn exact_histogram_alpha_and_tie_order(){
        let im=RgbaImage::from_fn(5,1,|x,_|Rgba(match x{0|1=>[9,1,1,255],2=>[1,2,3,128],3=>[0,0,0,255],_=>[1,2,3,0]}));
        assert_eq!(extract(&im),vec![[9,1,1,255],[0,0,0,255],[1,2,3,128]]);
        assert!(extract(&RgbaImage::new(2,2)).is_empty());
    }
    #[test]fn file_roundtrip_and_reject_corruption(){
        let dir=tempfile::tempdir().unwrap();let path=dir.path().join("palette.json");
        assert!(read_palette(&path).unwrap().is_empty());write_palette(&path,&[[1,2,3,4],[5;4]]).unwrap();assert_eq!(read_palette(&path).unwrap(),vec![[1,2,3,4],[5;4]]);
        assert!(write_palette(&path,&[[1;4],[1;4]]).is_err());assert_eq!(read_palette(&path).unwrap().len(),2);
        fs::write(&path,b"{broken").unwrap();assert!(read_palette(&path).is_err());
    }
    #[test]fn replace_rgb_preserves_alpha_and_exact_replaces_all(){
        assert_eq!(replacement([1,2,3,70],[1,2,3,255],[9,8,7,10],false),Some([9,8,7,70]));
        assert_eq!(replacement([1,2,3,70],[1,2,3,255],[9,8,7,10],true),None);
        assert_eq!(replacement([1,2,3,70],[1,2,3,70],[9,8,7,10],true),Some([9,8,7,10]));
    }
    #[test]fn replacement_selection_undo_and_lock(){
        let mut p=Pixel::new(RgbaImage::from_pixel(3,2,Rgba([1,2,3,70])));
        p.selection.region=Some(Region{x:1,y:0,w:1,h:2});
        assert!(p.replace_color([1,2,3,0],[9,8,7,255],false));p.changed();assert_eq!(p.image.get_pixel(1,1).0,[9,8,7,70]);assert_eq!(p.image.get_pixel(0,1).0,[1,2,3,70]);
        assert!(!p.replace_color([1,2,3,0],[9,8,7,255],false));assert_eq!(p.undo.len(),1);
        assert!(p.restore(false));assert_eq!(p.image.get_pixel(1,1).0,[1,2,3,70]);
        p.stack.layers[0].locked=true;assert!(!p.replace_color([1,2,3,70],[0;4],true));
    }
}
