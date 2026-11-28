//! Conventional Java container mockups from effective saved PNG resources.
//! Geometry and sample stacks are preview-only, not persisted as game data.
use crate::{catalog::Entry,core::Project,hud_preview};
use anyhow::{bail,Context,Result};
use eframe::egui::{self,Ui,Color32,Rect,Vec2,TextureHandle,TextureOptions,Stroke,StrokeKind};
use image::RgbaImage;
use std::{collections::BTreeSet,sync::{Arc,mpsc,atomic::{AtomicBool,Ordering}},time::Duration};
const LIMIT:u64=16*1024*1024;
static WORKER:AtomicBool=AtomicBool::new(false);
struct Lease;
impl Lease{fn acquire()->Option<Self>{WORKER.compare_exchange(false,true,Ordering::AcqRel,Ordering::Relaxed).ok().map(|_|Self)}}
impl Drop for Lease{fn drop(&mut self){WORKER.store(false,Ordering::Release);}}
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
enum Kind{#[default] Inventory,Chest,DoubleChest,Crafting,Furnace,Hopper}
impl Kind{
    const ALL:[Self;6]=[Self::Inventory,Self::Chest,Self::DoubleChest,Self::Crafting,Self::Furnace,Self::Hopper];
    fn label(self)->&'static str{match self{Self::Inventory=>"인벤토리",Self::Chest=>"상자",Self::DoubleChest=>"큰 상자",Self::Crafting=>"제작대",Self::Furnace=>"화로",Self::Hopper=>"호퍼"}}
    fn file(self)->&'static str{match self{Self::Inventory=>"inventory",Self::Chest|Self::DoubleChest=>"generic_54",Self::Crafting=>"crafting_table",Self::Furnace=>"furnace",Self::Hopper=>"hopper"}}
    fn height(self)->u32{match self{Self::Chest=>168,Self::DoubleChest=>222,Self::Hopper=>133,_=>166}}
    fn path(self)->String{format!("assets/minecraft/textures/gui/container/{}.png",self.file())}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Slot{x:u32,y:u32,group:&'static str}
fn slots(kind:Kind)->Vec<Slot>{
    let mut out=vec![];
    let mut grid=|x:u32,y:u32,cols:u32,rows:u32,group:&'static str|{
        for row in 0..rows{for col in 0..cols{out.push(Slot{x:x+18*col,y:y+18*row,group});}}
    };
    match kind{
        Kind::Inventory=>{grid(8,8,1,4,"장비");grid(98,18,2,2,"제작");grid(154,28,1,1,"결과");grid(77,62,1,1,"보조 손");},
        Kind::Chest=>grid(8,18,9,3,"상자"),
        Kind::DoubleChest=>grid(8,18,9,6,"상자"),
        Kind::Crafting=>{grid(30,17,3,3,"제작");grid(124,35,1,1,"결과");},
        Kind::Furnace=>{grid(56,17,1,1,"입력");grid(56,53,1,1,"연료");grid(116,35,1,1,"결과");},
        Kind::Hopper=>grid(44,20,5,1,"호퍼"),
    }
    let h=kind.height();grid(8,h-84,9,3,"보관함");grid(8,h-26,9,1,"핫바");
    out
}
fn panel(im:&RgbaImage,kind:Kind)->Result<RgbaImage>{
    let (w,h)=im.dimensions();if w==0||w%256!=0||w!=h{bail!("Container atlas must be square 256x256 or integer HD multiple");}
    let k=w/256;let height=kind.height();
    if kind==Kind::Chest{
        // generic_54 contains the maximum six-row top and the player area.
        // For three rows the bottom is copied from the fixed source Y=126.
        let top=17+3*18;let mut result=RgbaImage::new(176*k,height*k);
        let upper=image::imageops::crop_imm(im,0,0,176*k,top*k).to_image();
        let lower=image::imageops::crop_imm(im,0,126*k,176*k,(height-top)*k).to_image();
        image::imageops::replace(&mut result,&upper,0,0);
        image::imageops::replace(&mut result,&lower,0,(top*k)as i64);
        Ok(result)
    }else{Ok(image::imageops::crop_imm(im,0,0,176*k,height*k).to_image())}
}
const ITEMS:[(&str,&str,u32);5]=[("diamond","다이아몬드",16),("apple","사과",5),("iron_ingot","철 주괴",32),("coal","석탄",8),("stick","막대기",12)];
fn item_path(names:&BTreeSet<String>,id:&str)->Option<String>{
    ["item","items"].iter().map(|dir|format!("assets/minecraft/textures/{dir}/{id}.png")).find(|n|names.contains(n))
}
struct Prepared{kind:Kind,path:String,bg:RgbaImage,items:Vec<(String,&'static str,u32,RgbaImage)>,issues:Vec<String>}
fn prepare<F:FnMut(&str)->Result<RgbaImage>>(kind:Kind,names:&BTreeSet<String>,mut load:F,cancel:&AtomicBool)->Result<Prepared>{
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    let path=kind.path();if !names.contains(&path){bail!("Missing container texture: {path}");}
    let bg=panel(&load(&path)?,kind)?;
    let mut bytes=bg.as_raw().len()as u64;let mut items=vec![];let mut issues=vec![];
    for (id,label,count) in ITEMS{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        let Some(name)=item_path(names,id)else{issues.push(format!("예시 아이템 텍스처 없음: {id}"));continue;};
        match load(&name){
            Ok(im) if im.width()==im.height()&&im.width()>0=>{
                // Preview-only 64px cap; preserve transparency and use nearest scaling.
                let im=if im.width()>64{image::imageops::resize(&im,64,64,image::imageops::FilterType::Nearest)}else{im};
                let n=im.as_raw().len()as u64;if bytes+n>LIMIT{issues.push(format!("Texture budget exceeded: {name}"));continue;}
                bytes+=n;items.push((name,label,count,im));
            },
            Ok(_)=>issues.push(format!("비정사각/애니메이션 아이템 미지원: {name}")),
            Err(e)=>issues.push(format!("{name}: {e:#}")),
        }
    }
    Ok(Prepared{kind,path,bg,items,issues})
}
struct Pending{rx:mpsc::Receiver<Result<Prepared>>,cancel:Arc<AtomicBool>}
struct Scene{kind:Kind,path:String,bg:TextureHandle,items:Vec<(String,&'static str,u32,TextureHandle)>,issues:Vec<String>}
#[derive(Default)]
pub struct Preview{kind:Kind,scene:Option<Scene>,pending:Option<Pending>,error:Option<String>,sample:bool,show_slots:bool,selected:Option<usize>}
impl Drop for Preview{fn drop(&mut self){self.clear();}}
fn upload(ui:&Ui,label:&str,im:RgbaImage)->TextureHandle{
    let color=egui::ColorImage::from_rgba_unmultiplied([im.width()as usize,im.height()as usize],im.as_raw());
    ui.ctx().load_texture(label,color,TextureOptions::NEAREST)
}
impl Preview{
    pub fn clear(&mut self){if let Some(p)=self.pending.take(){p.cancel.store(true,Ordering::Relaxed);}self.scene=None;self.error=None;self.selected=None;}
    fn start(&mut self,ui:&Ui,project:&Project,entries:&[Entry])->Result<()>{
        if self.pending.is_some(){bail!("Container preview busy");}
        let lease=Lease::acquire().context("Previous container worker is still stopping")?;
        let kind=self.kind;
        let names=entries.iter().filter(|e|e.kind=="PNG"&&(e.name.starts_with("assets/minecraft/textures/gui/container/")||e.name.starts_with("assets/minecraft/textures/item/")||e.name.starts_with("assets/minecraft/textures/items/"))).map(|e|e.name.clone()).collect();
        let project=project.clone();let ctx=ui.ctx().clone();let (tx,rx)=mpsc::channel();let flag=Arc::new(AtomicBool::new(false));let cancel=flag.clone();
        std::thread::Builder::new().name("container-preview".into()).spawn(move||{
            let result=prepare(kind,&names,|name|{let b=project.read_bounded(name,LIMIT,&cancel)?;hud_preview::decode(&b)},&cancel);
            drop(lease);let _=tx.send(result);ctx.request_repaint();
        })?;
        self.pending=Some(Pending{rx,cancel:flag});self.scene=None;self.error=None;self.selected=None;Ok(())
    }
    fn poll(&mut self,ui:&Ui){
        let Some(p)=&self.pending else{return;};
        let result=match p.rx.try_recv(){Ok(r)=>r,Err(mpsc::TryRecvError::Empty)=>return,Err(mpsc::TryRecvError::Disconnected)=>Err(anyhow::anyhow!("Container worker stopped"))};
        let cancelled=p.cancel.load(Ordering::Relaxed);self.pending=None;if cancelled{return;}
        match result{
            Ok(p) if p.kind==self.kind=>{
                let bg=upload(ui,"container-background",p.bg);
                let items=p.items.into_iter().map(|(path,label,count,im)|{let tex=upload(ui,&path,im);(path,label,count,tex)}).collect();
                self.scene=Some(Scene{kind:p.kind,path:p.path,bg,items,issues:p.issues});
            },
            Ok(_)=>{},Err(e)=>self.error=Some(format!("{e:#}")),
        }
    }
    pub fn show(&mut self,ui:&mut Ui,project:&Project,entries:&[Entry])->Option<String>{
        self.poll(ui);let old=self.kind;let mut open=None;
        ui.weak("저장된 컨테이너 배경 + 예시 아이템 · 실제 게임 상태/모델 렌더링 아님");
        ui.horizontal_wrapped(|ui|{
            for kind in Kind::ALL{ui.selectable_value(&mut self.kind,kind,kind.label());}
        });
        if self.kind!=old{self.clear();}
        ui.horizontal_wrapped(|ui|{
            if ui.add_enabled(self.pending.is_none(),egui::Button::new("화면 로드 / 갱신")).clicked(){if let Err(e)=self.start(ui,project,entries){self.error=Some(format!("{e:#}"));}}
            if let Some(p)=&self.pending{ui.spinner();if ui.button("취소").clicked(){p.cancel.store(true,Ordering::Relaxed);}}
            ui.checkbox(&mut self.sample,"예시 아이템");ui.checkbox(&mut self.show_slots,"슬롯 경계");
        });
        if self.pending.is_some(){ui.ctx().request_repaint_after(Duration::from_millis(100));}
        if let Some(e)=&self.error{ui.colored_label(Color32::YELLOW,e);}
        let Some(scene)=&self.scene else{return None;};
        let geometry=slots(scene.kind);
        let k=(ui.available_width().max(1.)/176.).min(3.);
        let (rect,response)=ui.allocate_exact_size(Vec2::new(176.,scene.kind.height()as f32)*k,egui::Sense::click());
        let painter=ui.painter_at(rect);painter.rect_filled(rect,0.,Color32::from_gray(48));
        let uv=Rect::from_min_max(egui::Pos2::ZERO,egui::pos2(1.,1.));
        painter.image(scene.bg.id(),rect,uv,Color32::WHITE);
        let pointer=response.interact_pointer_pos();
        for (i,s) in geometry.iter().enumerate(){
            let target=Rect::from_min_size(rect.min+Vec2::new(s.x as f32,s.y as f32)*k,Vec2::splat(16.*k));
            if response.clicked()&&pointer.is_some_and(|p|target.contains(p)){self.selected=Some(i);}
            if self.show_slots||self.selected==Some(i){painter.rect_stroke(target,0.,Stroke::new(1f32,if self.selected==Some(i){Color32::LIGHT_BLUE}else{Color32::from_white_alpha(130)}),StrokeKind::Inside);}
            if self.sample&&s.group=="보관함"{
                let first=geometry.iter().position(|s|s.group=="보관함").unwrap_or(i);
                if let Some((_,_,count,tex))=scene.items.get(i-first){
                    painter.image(tex.id(),target,uv,Color32::WHITE);
                    painter.text(target.right_bottom(),egui::Align2::RIGHT_BOTTOM,count.to_string(),egui::FontId::monospace(7.*k),Color32::WHITE);
                }
            }
        }
        ui.horizontal_wrapped(|ui|{
            if ui.button("배경 PNG 열기").clicked(){open=Some(scene.path.clone());}
            if let Some(i)=self.selected{if let Some(s)=geometry.get(i){
                ui.label(format!("{} 슬롯 {} · ({}, {})",s.group,i+1,s.x,s.y));
                if self.sample&&s.group=="보관함"{
                    let first=geometry.iter().position(|s|s.group=="보관함").unwrap_or(i);
                    if let Some((path,label,_,_))=scene.items.get(i-first){if ui.small_button(format!("{label} PNG 열기")).clicked(){open=Some(path.clone());}}
                }
            }}
        });
        if !scene.issues.is_empty(){ui.collapsing(format!("리소스 진단 {}개",scene.issues.len()),|ui|{for e in &scene.issues{ui.colored_label(Color32::YELLOW,e);}});}
        open
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn slots_counts_and_bounds(){
        for (kind,count) in [(Kind::Inventory,46),(Kind::Chest,63),(Kind::DoubleChest,90),(Kind::Crafting,46),(Kind::Furnace,39),(Kind::Hopper,41)]{
            let s=slots(kind);assert_eq!(s.len(),count);
            assert!(s.iter().all(|p|p.x+16<=176&&p.y+16<=kind.height()));
        }
    }
    #[test]fn chest_crops_split_background_and_scales(){
        let mut im=RgbaImage::new(256,256);
        for (x,y,p) in im.enumerate_pixels_mut(){*p=image::Rgba([x as u8,y as u8,0,255]);}
        let small=panel(&im,Kind::Chest).unwrap();assert_eq!(small.dimensions(),(176,168));
        assert_eq!(small.get_pixel(0,70).0[1],70);assert_eq!(small.get_pixel(0,71).0[1],126);
        assert_eq!(panel(&im,Kind::DoubleChest).unwrap().dimensions(),(176,222));
        assert_eq!(panel(&RgbaImage::new(512,512),Kind::Hopper).unwrap().dimensions(),(352,266));
        assert!(panel(&RgbaImage::new(256,128),Kind::Chest).is_err());
    }
    #[test]fn sample_item_fallback_and_missing_guard(){
        let names=BTreeSet::from([Kind::Furnace.path(),"assets/minecraft/textures/items/apple.png".to_owned()]);
        let p=prepare(Kind::Furnace,&names,|n|Ok(if n.contains("container"){RgbaImage::new(256,256)}else{RgbaImage::new(128,128)}),&AtomicBool::new(false)).unwrap();
        assert_eq!(p.items.len(),1);assert_eq!(p.items[0].3.dimensions(),(64,64));assert_eq!(p.issues.len(),4);
        assert!(prepare(Kind::Hopper,&names,|_|bail!("unexpected"),&AtomicBool::new(false)).is_err());
    }
}
