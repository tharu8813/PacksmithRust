//! Conventional Java container mockups from effective saved PNG resources.
//! Geometry and sample stacks are preview-only, not persisted as game data.
use crate::{Doc,catalog::Entry,core::Project,hud_preview,gui_scaling::{self,Scaling},gui_live::{self,Key,Refresh,Snapshot,Cache,Reader,Stats},gui_texture_pool::Pool};
use anyhow::{bail,Context,Result};
use eframe::egui::{self,Ui,Color32,Rect,Vec2,TextureHandle,Stroke,StrokeKind};
use image::RgbaImage;
use std::{collections::BTreeSet,sync::{Arc,mpsc,atomic::{AtomicBool,Ordering}},time::Duration};
const LIMIT:u64=16*1024*1024;
static WORKER:AtomicBool=AtomicBool::new(false);
struct Lease;
impl Lease{fn acquire()->Option<Self>{WORKER.compare_exchange(false,true,Ordering::AcqRel,Ordering::Relaxed).ok().map(|_|Self)}}
impl Drop for Lease{fn drop(&mut self){WORKER.store(false,Ordering::Release);}}
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
enum Kind{#[default] Inventory,Chest,DoubleChest,Crafting,Furnace,BlastFurnace,Smoker,Hopper}
impl Kind{
    const ALL:[Self;8]=[Self::Inventory,Self::Chest,Self::DoubleChest,Self::Crafting,Self::Furnace,Self::BlastFurnace,Self::Smoker,Self::Hopper];
    fn furnace(self)->bool{matches!(self,Self::Furnace|Self::BlastFurnace|Self::Smoker)}
    fn label(self)->&'static str{match self{Self::Inventory=>"인벤토리",Self::Chest=>"상자",Self::DoubleChest=>"큰 상자",Self::Crafting=>"제작대",Self::Furnace=>"화로",Self::BlastFurnace=>"용광로",Self::Smoker=>"훈연기",Self::Hopper=>"호퍼"}}
    fn file(self)->&'static str{match self{Self::Inventory=>"inventory",Self::Chest|Self::DoubleChest=>"generic_54",Self::Crafting=>"crafting_table",Self::Furnace=>"furnace",Self::BlastFurnace=>"blast_furnace",Self::Smoker=>"smoker",Self::Hopper=>"hopper"}}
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
        Kind::Furnace|Kind::BlastFurnace|Kind::Smoker=>{grid(56,17,1,1,"입력");grid(56,53,1,1,"연료");grid(116,35,1,1,"결과");},
        Kind::Hopper=>grid(44,20,5,1,"호퍼"),
    }
    // Conventional Java menu slot coordinates (item origin, not outer border).
    let (inventory,hotbar)=match kind{
        Kind::Chest=>(85,143),Kind::DoubleChest=>(139,197),Kind::Hopper=>(51,109),_=>(84,142),
    };
    grid(8,inventory,9,3,"보관함");grid(8,hotbar,9,1,"핫바");
    out
}
fn panel(im:&RgbaImage,kind:Kind)->Result<RgbaImage>{
    let (w,h)=im.dimensions();if w==0||w%256!=0||w!=h{bail!("Container atlas must be square 256x256 or integer HD multiple");}
    let k=w/256;let height=kind.height();
    if matches!(kind,Kind::Chest|Kind::DoubleChest){
        // Java chest screens draw a 17+18*rows top and fixed 96px player panel.
        // The logical screen is one pixel taller than the drawn background.
        let rows=if kind==Kind::Chest{3}else{6};
        let top=17+rows*18;let mut result=RgbaImage::new(176*k,height*k);
        let upper=image::imageops::crop_imm(im,0,0,176*k,top*k).to_image();
        let lower=image::imageops::crop_imm(im,0,126*k,176*k,96*k).to_image();
        image::imageops::replace(&mut result,&upper,0,0);
        image::imageops::replace(&mut result,&lower,0,(top*k)as i64);
        Ok(result)
    }else{Ok(image::imageops::crop_imm(im,0,0,176*k,height*k).to_image())}
}
const ITEMS:[(&str,&str,u32);5]=[("diamond","다이아몬드",16),("apple","사과",5),("iron_ingot","철 주괴",32),("coal","석탄",8),("stick","막대기",12)];
fn item_path(names:&BTreeSet<String>,id:&str)->Option<String>{
    ["item","items"].iter().map(|dir|format!("assets/minecraft/textures/{dir}/{id}.png")).find(|n|names.contains(n))
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Overlay{Flame,Arrow}
impl Overlay{
    const ALL:[Self;2]=[Self::Flame,Self::Arrow];
    fn file(self)->&'static str{match self{Self::Flame=>"lit_progress",Self::Arrow=>"burn_progress"}}
    fn size(self)->(u32,u32){match self{Self::Flame=>(14,14),Self::Arrow=>(24,16)}}
    fn label(self)->&'static str{match self{Self::Flame=>"불꽃",Self::Arrow=>"진행 화살표"}}
    fn modern_path(self,kind:Kind)->String{format!("assets/minecraft/textures/gui/sprites/container/{}/{}.png",kind.file(),self.file())}
    fn legacy_region(self)->(u32,u32,u32,u32){
        let (y,w,h)=match self{Self::Flame=>(0,14,14),Self::Arrow=>(14,24,16)};(176,y,w,h)
    }
    fn legacy_crop(self,im:&RgbaImage)->Result<RgbaImage>{
        let (w,h)=im.dimensions();
        if w==0||w!=h||w%256!=0{bail!("Invalid legacy furnace atlas");}
        let k=w/256;let (x,y,a,b)=self.legacy_region();
        Ok(image::imageops::crop_imm(im,x*k,y*k,a*k,b*k).to_image())
    }
    // Quantize in logical pixels; source UV crops instead of stretching.
    fn crop(self,percent:u32)->Option<(Rect,Rect)>{
        let p=percent.min(100);
        let full=Rect::from_min_max(egui::Pos2::ZERO,egui::pos2(1.,1.));
        match self{
            Self::Flame=>{
                let h=14*p/100;if h==0{return None;}
                let skip=14-h;
                Some((Rect::from_min_size(egui::pos2(56.,36.+skip as f32),Vec2::new(14.,h as f32)),
                      Rect::from_min_max(egui::pos2(0.,skip as f32/14.),full.max)))
            },
            Self::Arrow=>{
                let w=24*p/100;if w==0{return None;}
                Some((Rect::from_min_size(egui::pos2(79.,34.),Vec2::new(w as f32,16.)),
                      Rect::from_min_max(full.min,egui::pos2(w as f32/24.,1.))))
            }
        }
    }
}
pub(crate) fn migration_regions()->Vec<(String,String,(u32,u32,u32,u32))>{
    let mut out=vec![];
    for kind in [Kind::Furnace,Kind::BlastFurnace,Kind::Smoker]{
        for overlay in Overlay::ALL{out.push((kind.path(),overlay.modern_path(kind),overlay.legacy_region()));}
    }out
}
fn modern_overlays(kind:Kind,names:&BTreeSet<String>)->bool{
    // Do not fall back to legacy UVs for missing modern sprites.
    names.contains("assets/minecraft/textures/gui/sprites/hud/hotbar.png")
        ||Overlay::ALL.iter().any(|o|names.contains(&o.modern_path(kind)))
}
struct Prepared{kind:Kind,path:String,bg:RgbaImage,items:Vec<(String,&'static str,u32,RgbaImage)>,overlays:Vec<(Overlay,String,RgbaImage)>,issues:Vec<String>}
fn prepare<F:FnMut(&str)->Result<RgbaImage>,M:FnMut(&str)->Result<Scaling>>(kind:Kind,names:&BTreeSet<String>,mut load:F,mut metadata:M,cancel:&AtomicBool)->Result<Prepared>{
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    let path=kind.path();if !names.contains(&path){bail!("Missing container texture: {path}");}
    let atlas=load(&path)?;let bg=panel(&atlas,kind)?;
    let mut bytes=bg.as_raw().len()as u64;let mut items=vec![];let mut issues=vec![];let mut overlays=vec![];
    if kind.furnace(){
        let modern=modern_overlays(kind,names);
        for part in Overlay::ALL{
            if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
            let source=if modern{part.modern_path(kind)}else{path.clone()};
            let result=if modern{
                if !names.contains(&source){Err(anyhow::anyhow!("Missing progress sprite"))}
                else{let (w,h)=part.size();metadata(&source).and_then(|s|load(&source).and_then(|im|gui_scaling::scene_sprite(im,s,w,h)))}
            }else{part.legacy_crop(&atlas)};
            match result{
                Ok(im) if im.width()>0&&im.height()>0=>{
                    let n=im.as_raw().len()as u64;
                    if bytes.saturating_add(n)>LIMIT{issues.push(format!("Texture budget exceeded: {source}"));continue;}
                    bytes+=n;overlays.push((part,source,im));
                },
                Ok(_)=>issues.push(format!("Empty progress sprite: {source}")),
                Err(e)=>issues.push(format!("{source}: {e:#}")),
            }
        }
    }
    drop(atlas);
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
    Ok(Prepared{kind,path,bg,items,overlays,issues})
}
struct Pending{rx:mpsc::Receiver<Result<(Prepared,Cache,Stats)>>,cancel:Arc<AtomicBool>}
struct Scene{kind:Kind,path:String,bg:TextureHandle,items:Vec<(String,&'static str,u32,TextureHandle)>,overlays:Vec<(Overlay,String,TextureHandle)>,issues:Vec<String>}
pub struct Preview{kind:Kind,scene:Option<Scene>,pending:Option<Pending>,error:Option<String>,sample:bool,show_slots:bool,selected:Option<usize>,fuel:u32,progress:u32,animate:bool,animation_start:Option<f64>,live:Refresh,cache:Cache,stats:Stats,gpu:Pool<String>}
impl Default for Preview{fn default()->Self{Self{kind:Kind::default(),scene:None,pending:None,error:None,sample:false,show_slots:false,selected:None,fuel:100,progress:50,animate:false,animation_start:None,live:Refresh::default(),cache:Cache::default(),stats:Stats::default(),gpu:Pool::default()}}}
impl Drop for Preview{fn drop(&mut self){self.clear();}}
impl Preview{
    pub fn clear(&mut self){if let Some(p)=self.pending.take(){p.cancel.store(true,Ordering::Relaxed);}self.scene=None;self.error=None;self.selected=None;self.animate=false;self.animation_start=None;self.live.invalidate();self.cache=Cache::default();self.stats=Stats::default();self.gpu=Pool::default();}
    fn start(&mut self,ui:&Ui,project:&Project,entries:&[Entry],key:Key,docs:&[Doc],force:bool)->Result<()>{
        if self.pending.is_some(){bail!("Container preview busy");}
        let lease=Lease::acquire().context("Previous container worker is still stopping")?;
        let kind=self.kind;
        let mut names:BTreeSet<_>=entries.iter().filter(|e|(e.kind=="PNG"||gui_scaling::supported(&e.name))&&(e.name.starts_with("assets/minecraft/textures/gui/container/")||e.name.starts_with("assets/minecraft/textures/gui/sprites/container/")||e.name=="assets/minecraft/textures/gui/sprites/hud/hotbar.png"||e.name.starts_with("assets/minecraft/textures/item/")||e.name.starts_with("assets/minecraft/textures/items/"))).map(|e|e.name.clone()).collect();
        let snapshot=Snapshot::capture(&key,docs);snapshot.extend_names(&mut names);
        let cache=if force{Cache::default()}else{self.cache.clone()};let worker_key=key.clone();
        let project=project.clone();let ctx=ui.ctx().clone();let (tx,rx)=mpsc::channel();let flag=Arc::new(AtomicBool::new(false));let cancel=flag.clone();
        std::thread::Builder::new().name("container-preview".into()).spawn(move||{
            let reader=Reader::new(cache,&worker_key,&snapshot,&project,&cancel);
            let result=prepare(kind,&names,|name|reader.png(name,LIMIT),|name|gui_scaling::read_scaling(name,&names,|n,limit|reader.meta(n,limit)),&cancel).map(|prepared|{let (cache,stats)=reader.finish();(prepared,cache,stats)});
            drop(lease);let _=tx.send(result);ctx.request_repaint();
        })?;
        self.pending=Some(Pending{rx,cancel:flag});self.scene=None;self.error=None;self.selected=None;if force{self.cache=Cache::default();}self.live.mark(key);Ok(())
    }
    fn poll(&mut self,ui:&Ui){
        let Some(p)=&self.pending else{return;};
        let result=match p.rx.try_recv(){Ok(r)=>r,Err(mpsc::TryRecvError::Empty)=>return,Err(mpsc::TryRecvError::Disconnected)=>Err(anyhow::anyhow!("Container worker stopped"))};
        let cancelled=p.cancel.load(Ordering::Relaxed);self.pending=None;if cancelled{self.error=Some("미리보기 로드 취소됨".into());return;}
        match result{
            Ok((p,cache,stats)) if p.kind==self.kind=>{
                self.cache=cache;self.stats=stats;
                // Roles distinguish legacy overlays sharing the same atlas path.
                let mut keys=BTreeSet::from(["background".to_owned()]);
                keys.extend(p.items.iter().map(|(path,_,_,_)|format!("item:{path}")));
                keys.extend(p.overlays.iter().map(|(part,_,_)|format!("overlay:{part:?}")));
                self.gpu.retain(|key|keys.contains(key));self.gpu.reset_stats();
                let bg=self.gpu.put(ui.ctx(),"background".into(),"container-background",p.bg);
                let items=p.items.into_iter().map(|(path,label,count,im)|{let tex=self.gpu.put(ui.ctx(),format!("item:{path}"),&path,im);(path,label,count,tex)}).collect();
                let overlays=p.overlays.into_iter().map(|(part,path,im)|{let tex=self.gpu.put(ui.ctx(),format!("overlay:{part:?}"),&path,im);(part,path,tex)}).collect();
                self.scene=Some(Scene{kind:p.kind,path:p.path,bg,items,overlays,issues:p.issues});
            },
            Ok(_)=>{},Err(e)=>self.error=Some(format!("{e:#}")),
        }
    }
    pub fn show(&mut self,ui:&mut Ui,project:&Project,entries:&[Entry],docs:&[Doc])->Option<String>{
        let old=self.kind;let mut open=None;
        ui.weak("열린 편집 탭 우선 · 최초 로드 후 자동 갱신 · 모의 컨테이너 화면");
        ui.horizontal_wrapped(|ui|{
            for kind in Kind::ALL{ui.selectable_value(&mut self.kind,kind,kind.label());}
        });
        if self.kind!=old{self.clear();}
        let mut needed=vec![self.kind.path()];
        if self.kind.furnace(){needed.extend(Overlay::ALL.map(|o|o.modern_path(self.kind)));needed.push("assets/minecraft/textures/gui/sprites/hud/hotbar.png".into());}
        for (id,_,_) in ITEMS{for dir in ["item","items"]{needed.push(format!("assets/minecraft/textures/{dir}/{id}.png"));}}
        let key=Key::new(gui_live::with_meta(needed),docs);
        if self.live.stale(&key){if let Some(p)=&self.pending{p.cancel.store(true,Ordering::Relaxed);}self.scene=None;}
        self.poll(ui);
        if self.live.ready(&key,self.pending.is_some(),WORKER.load(Ordering::Acquire)){if let Err(e)=self.start(ui,project,entries,key.clone(),docs,false){self.live.mark(key.clone());self.error=Some(format!("{e:#}"));}}
        ui.horizontal_wrapped(|ui|{
            if ui.add_enabled(self.pending.is_none()&&!WORKER.load(Ordering::Acquire),egui::Button::new("화면 로드 / 갱신")).clicked(){if let Err(e)=self.start(ui,project,entries,key.clone(),docs,true){self.error=Some(format!("{e:#}"));}}
            if let Some(p)=&self.pending{ui.spinner();if ui.button("취소").clicked(){p.cancel.store(true,Ordering::Relaxed);}}
            ui.checkbox(&mut self.sample,"예시 아이템");ui.checkbox(&mut self.show_slots,"슬롯 경계");
        });
        if self.pending.is_some()||(self.live.stale(&key)&&WORKER.load(Ordering::Acquire)){ui.ctx().request_repaint_after(Duration::from_millis(100));}
        if self.pending.is_none()&&WORKER.load(Ordering::Acquire){ui.weak("이전 작업 종료 중");ui.ctx().request_repaint_after(Duration::from_millis(100));}
        if let Some(e)=&self.error{ui.colored_label(Color32::YELLOW,e);}
        let Some(scene)=&self.scene else{return None;};
        ui.weak(format!("리소스 캐시 재사용 {} · 신규 읽기/복사 {}",self.stats.hits,self.stats.reads));ui.weak(self.gpu.stats().summary());
        if scene.kind.furnace(){
            ui.horizontal_wrapped(|ui|{
                if ui.checkbox(&mut self.animate,"진행 애니메이션 반복").changed(){self.animation_start=None;}
                ui.add_enabled_ui(!self.animate,|ui|{
                    ui.add(egui::Slider::new(&mut self.fuel,0..=100).text("연료 %"));
                    ui.add(egui::Slider::new(&mut self.progress,0..=100).text("제련 %"));
                });
            });
            if self.animate{
                let now=ui.input(|i|i.time);let start=*self.animation_start.get_or_insert(now);
                let elapsed=(now-start).max(0.);self.fuel=100-((elapsed%12.)/12.*100.)as u32;self.progress=((elapsed%4.)/4.*100.)as u32;
                ui.ctx().request_repaint_after(Duration::from_millis(50));
            }
            ui.weak(format!("연료 {}% · 제련 {}% · 모의 상태, 게임 시간과 무관",self.fuel,self.progress));
        }
        let geometry=slots(scene.kind);
        let k=(ui.available_width().max(1.)/176.).min(3.);
        let (rect,response)=ui.allocate_exact_size(Vec2::new(176.,scene.kind.height()as f32)*k,egui::Sense::click());
        let painter=ui.painter_at(rect);painter.rect_filled(rect,0.,Color32::from_gray(48));
        let uv=Rect::from_min_max(egui::Pos2::ZERO,egui::pos2(1.,1.));
        painter.image(scene.bg.id(),rect,uv,Color32::WHITE);
        let pointer=response.interact_pointer_pos();
        for (part,path,tex) in &scene.overlays{
            let percent=match part{Overlay::Flame=>self.fuel,Overlay::Arrow=>self.progress};
            if let Some((logical,uv))=part.crop(percent){
                let target=Rect::from_min_size(rect.min+logical.min.to_vec2()*k,logical.size()*k);
                painter.image(tex.id(),target,uv,Color32::WHITE);
                if response.clicked()&&pointer.is_some_and(|p|target.contains(p)){open=Some(path.clone());}
            }
        }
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
            for (part,path,_) in &scene.overlays{if ui.small_button(format!("{} PNG 열기",part.label())).clicked(){open=Some(path.clone());}}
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
        for (kind,count) in [(Kind::Inventory,46),(Kind::Chest,63),(Kind::DoubleChest,90),(Kind::Crafting,46),(Kind::Furnace,39),(Kind::BlastFurnace,39),(Kind::Smoker,39),(Kind::Hopper,41)]{
            let s=slots(kind);assert_eq!(s.len(),count);
            assert!(s.iter().all(|p|p.x+16<=176&&p.y+16<=kind.height()));
        }
    }
    #[test]fn conventional_player_slot_origins(){
        for (kind,main,hotbar) in [(Kind::Inventory,84,142),(Kind::Chest,85,143),(Kind::DoubleChest,139,197),(Kind::Crafting,84,142),(Kind::Furnace,84,142),(Kind::BlastFurnace,84,142),(Kind::Smoker,84,142),(Kind::Hopper,51,109)]{
            let s=slots(kind);
            let a=s.iter().find(|s|s.group=="보관함").unwrap();let b=s.iter().find(|s|s.group=="핫바").unwrap();
            assert_eq!((a.x,a.y,b.x,b.y),(8,main,8,hotbar));
        }
    }
    #[test]fn chest_crops_split_background_and_scales(){
        let mut im=RgbaImage::new(256,256);
        for (x,y,p) in im.enumerate_pixels_mut(){*p=image::Rgba([x as u8,y as u8,0,255]);}
        let small=panel(&im,Kind::Chest).unwrap();assert_eq!(small.dimensions(),(176,168));
        assert_eq!(small.get_pixel(0,70).0[1],70);assert_eq!(small.get_pixel(0,71).0[1],126);
        assert_eq!(small.get_pixel(0,166).0[1],221);assert_eq!(small.get_pixel(0,167).0,[0;4]);
        let large=panel(&im,Kind::DoubleChest).unwrap();assert_eq!(large.dimensions(),(176,222));
        assert_eq!(large.get_pixel(0,124).0[1],124);assert_eq!(large.get_pixel(0,125).0[1],126);
        assert_eq!(large.get_pixel(0,220).0[1],221);assert_eq!(large.get_pixel(0,221).0,[0;4]);
        assert_eq!(panel(&RgbaImage::new(512,512),Kind::Hopper).unwrap().dimensions(),(352,266));
        assert!(panel(&RgbaImage::new(256,128),Kind::Chest).is_err());
    }
    #[test]fn progress_crop_anchors_and_clamps(){
        assert!(Overlay::Flame.crop(0).is_none());assert!(Overlay::Arrow.crop(0).is_none());
        let (r,uv)=Overlay::Flame.crop(50).unwrap();assert_eq!(r.min,egui::pos2(56.,43.));assert_eq!(r.bottom(),50.);assert_eq!(uv.min.y,0.5);
        let (r,uv)=Overlay::Arrow.crop(50).unwrap();assert_eq!(r.min,egui::pos2(79.,34.));assert_eq!(r.width(),12.);assert_eq!(uv.max.x,0.5);
        assert_eq!(Overlay::Arrow.crop(100),Overlay::Arrow.crop(u32::MAX));
    }
    #[test]fn modern_missing_part_never_falls_back_and_legacy_hd_crop(){
        let kind=Kind::Smoker;let flame=Overlay::Flame.modern_path(kind);
        let names=BTreeSet::from([kind.path(),flame.clone()]);
        let p=prepare(kind,&names,|n|Ok(if n==flame{RgbaImage::new(14,14)}else{RgbaImage::new(256,256)}),|_|Ok(Scaling::default()),&AtomicBool::new(false)).unwrap();
        assert_eq!(p.overlays.len(),1);assert_eq!(p.overlays[0].1,flame);assert!(p.issues.iter().any(|s|s.contains("burn_progress")));
        let mut im=RgbaImage::new(512,512);im.put_pixel(352,28,image::Rgba([1,2,3,4]));
        let crop=Overlay::Arrow.legacy_crop(&im).unwrap();assert_eq!(crop.dimensions(),(48,32));assert_eq!(crop.get_pixel(0,0).0,[1,2,3,4]);
        assert_eq!(Overlay::Flame.legacy_crop(&im).unwrap().dimensions(),(28,28));
    }
    #[test]fn modern_progress_scaled_before_crop(){
        let kind=Kind::Furnace;let arrow=Overlay::Arrow.modern_path(kind);
        let names=BTreeSet::from([kind.path(),arrow.clone()]);
        let v=serde_json::json!({"gui":{"scaling":{"type":"tile","width":2,"height":2}}});
        let p=prepare(kind,&names,|n|Ok(if n==arrow{RgbaImage::new(2,2)}else{RgbaImage::new(256,256)}),|_|gui_scaling::parse(&v),&AtomicBool::new(false)).unwrap();
        assert_eq!(p.overlays.len(),1);assert_eq!(p.overlays[0].2.dimensions(),(24,16));
        let (r,uv)=Overlay::Arrow.crop(50).unwrap();assert_eq!(r.width(),12.);assert_eq!(uv.max.x,0.5);
    }
    #[test]fn sample_item_fallback_and_missing_guard(){
        let names=BTreeSet::from([Kind::Furnace.path(),"assets/minecraft/textures/items/apple.png".to_owned()]);
        let p=prepare(Kind::Furnace,&names,|n|Ok(if n.contains("container"){RgbaImage::new(256,256)}else{RgbaImage::new(128,128)}),|_|bail!("unexpected legacy metadata"),&AtomicBool::new(false)).unwrap();
        assert_eq!(p.items.len(),1);assert_eq!(p.items[0].3.dimensions(),(64,64));assert_eq!(p.issues.len(),4);
        assert!(prepare(Kind::Hopper,&names,|_|bail!("unexpected"),|_|bail!("unexpected metadata"),&AtomicBool::new(false)).is_err());
    }
}
