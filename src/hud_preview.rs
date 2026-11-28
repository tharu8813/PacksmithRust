//! Explicit saved-resource HUD scene. No in-game rendering or pack-stack simulation.
use crate::{Doc,catalog::Entry,core::Project,gui_scaling::{self,Scaling},gui_live::{self,Key,Refresh,Snapshot,Cache,Reader,Stats},gui_texture_pool::Pool};
use anyhow::{bail,Context,Result};
use eframe::egui::{self,Ui,Color32,Pos2,Rect,Vec2,TextureHandle};
use image::RgbaImage;
use std::{collections::{BTreeMap,BTreeSet},io::Cursor,sync::{Arc,mpsc,atomic::{AtomicBool,Ordering}},time::Duration};
const LIMIT:u64=16*1024*1024;
const MAX_PIXELS:u64=4*1024*1024;
static WORKER:AtomicBool=AtomicBool::new(false);
struct Lease;
impl Lease{fn acquire()->Option<Self>{WORKER.compare_exchange(false,true,Ordering::AcqRel,Ordering::Relaxed).ok().map(|_|Self)}}
impl Drop for Lease{fn drop(&mut self){WORKER.store(false,Ordering::Release);}}
#[derive(Clone,Copy,Debug,PartialEq,Eq,PartialOrd,Ord)]
enum Part{Hotbar,Selection,HeartEmpty,HeartFull,HeartHalf,FoodEmpty,FoodFull,FoodHalf,ArmorEmpty,ArmorFull,ArmorHalf,XpEmpty,XpFull,Crosshair}
#[derive(Clone,Copy,Debug)]
struct Spec{part:Part,modern:&'static str,atlas:&'static str,region:(u32,u32,u32,u32)}
const SPECS:[Spec;14]=[
    Spec{part:Part::Hotbar,modern:"hud/hotbar",atlas:"widgets",region:(0,0,182,22)},
    Spec{part:Part::Selection,modern:"hud/hotbar_selection",atlas:"widgets",region:(0,22,24,24)},
    Spec{part:Part::HeartEmpty,modern:"hud/heart/container",atlas:"icons",region:(16,0,9,9)},
    Spec{part:Part::HeartFull,modern:"hud/heart/full",atlas:"icons",region:(52,0,9,9)},
    Spec{part:Part::HeartHalf,modern:"hud/heart/half",atlas:"icons",region:(61,0,9,9)},
    Spec{part:Part::FoodEmpty,modern:"hud/food_empty",atlas:"icons",region:(16,27,9,9)},
    Spec{part:Part::FoodFull,modern:"hud/food_full",atlas:"icons",region:(52,27,9,9)},
    Spec{part:Part::FoodHalf,modern:"hud/food_half",atlas:"icons",region:(61,27,9,9)},
    Spec{part:Part::ArmorEmpty,modern:"hud/armor_empty",atlas:"icons",region:(16,9,9,9)},
    Spec{part:Part::ArmorFull,modern:"hud/armor_full",atlas:"icons",region:(34,9,9,9)},
    Spec{part:Part::ArmorHalf,modern:"hud/armor_half",atlas:"icons",region:(25,9,9,9)},
    Spec{part:Part::XpEmpty,modern:"hud/experience_bar_background",atlas:"icons",region:(0,64,182,5)},
    Spec{part:Part::XpFull,modern:"hud/experience_bar_progress",atlas:"icons",region:(0,69,182,5)},
    Spec{part:Part::Crosshair,modern:"hud/crosshair",atlas:"icons",region:(0,0,15,15)},
];
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Layout{Modern,Legacy}
fn modern_path(spec:Spec)->String{format!("assets/minecraft/textures/gui/sprites/{}.png",spec.modern)}
fn legacy_path(spec:Spec)->String{format!("assets/minecraft/textures/gui/{}.png",spec.atlas)}
fn layout(names:&BTreeSet<String>)->Layout{
    if names.contains(&modern_path(SPECS[0]))||names.contains(&modern_path(SPECS[2])){Layout::Modern}else{Layout::Legacy}
}
pub(crate) fn expected_paths(modern:bool)->BTreeSet<String>{
    SPECS.iter().map(|s|if modern{modern_path(*s)}else{legacy_path(*s)}).collect()
}
pub(crate) fn migration_regions()->Vec<(String,String,(u32,u32,u32,u32))>{
    SPECS.iter().map(|s|(legacy_path(*s),modern_path(*s),s.region)).collect()
}
fn crop_legacy(im:&RgbaImage,s:Spec)->Result<RgbaImage>{
    let (w,h)=im.dimensions();if w!=h||w<256||w%256!=0{bail!("Legacy atlas must be square 256x256 or integer HD multiple");}
    let k=w/256;let (x,y,a,b)=s.region;Ok(image::imageops::crop_imm(im,x*k,y*k,a*k,b*k).to_image())
}
pub(crate) fn decode(b:&[u8])->Result<RgbaImage>{
    let (w,h)=image::ImageReader::with_format(Cursor::new(b),image::ImageFormat::Png).into_dimensions()?;
    if w==0||h==0||w as u64*h as u64>MAX_PIXELS{bail!("HUD PNG pixel limit exceeded");}
    Ok(image::load_from_memory_with_format(b,image::ImageFormat::Png)?.to_rgba8())
}
struct Prepared{layout:Layout,images:BTreeMap<Part,(String,RgbaImage)>,issues:Vec<String>}
fn prepare<F:FnMut(&str)->Result<RgbaImage>,M:FnMut(&str)->Result<Scaling>>(names:&BTreeSet<String>,mut load:F,mut metadata:M,cancel:&AtomicBool)->Result<Prepared>{
    let layout=layout(names);let mut images=BTreeMap::new();let mut issues=vec![];
    let mut atlas_cache:BTreeMap<String,Result<RgbaImage,String>>=BTreeMap::new();
    let mut retained=0u64;
    for s in SPECS{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        let path=match layout{Layout::Modern=>modern_path(s),Layout::Legacy=>legacy_path(s)};
        if !names.contains(&path){issues.push(format!("누락: {path}"));continue;}
        let result=match layout{
            Layout::Modern=>metadata(&path).and_then(|scl|load(&path).and_then(|im|gui_scaling::scene_sprite(im,scl,s.region.2,s.region.3))),
            Layout::Legacy=>match atlas_cache.entry(path.clone()).or_insert_with(||load(&path).map_err(|e|format!("{e:#}"))){
                Ok(im)=>crop_legacy(im,s),Err(e)=>Err(anyhow::anyhow!("{}",e)),
            }
        };
        match result{
            Ok(im)=>{
                let bytes=im.as_raw().len()as u64;
                if retained.saturating_add(bytes)>LIMIT{issues.push(format!("HUD texture budget exceeded: {path}"));continue;}
                retained+=bytes;images.insert(s.part,(path,im));
            },
            Err(e)=>issues.push(format!("{path}: {e:#}")),
        }
    }
    Ok(Prepared{layout,images,issues})
}
#[derive(Clone,Copy,Debug)]
struct State{health:u32,food:u32,armor:u32,xp:u32,level:u32,slot:u32,crosshair:bool}
impl Default for State{fn default()->Self{Self{health:20,food:20,armor:0,xp:60,level:12,slot:0,crosshair:true}}}
#[derive(Clone,Copy,Debug,PartialEq)]
struct Draw{part:Part,x:f32,y:f32,w:f32,h:f32,fraction:f32}
fn draws(s:State)->Vec<Draw>{
    let mut out=vec![];
    let mut add=|part,x,y,w,h,fraction|out.push(Draw{part,x,y,w,h,fraction});
    add(Part::Hotbar,69.,158.,182.,22.,1.);
    add(Part::Selection,68.+20.*s.slot.min(8)as f32,157.,24.,24.,1.);
    for i in 0..10{
        let x=69.+8.*i as f32;let f=242.-8.*i as f32;
        let n=s.health.saturating_sub(i*2).min(2);add(Part::HeartEmpty,x,141.,9.,9.,1.);
        if n>0{add(if n==2{Part::HeartFull}else{Part::HeartHalf},x,141.,9.,9.,1.);}
        let n=s.food.saturating_sub(i*2).min(2);add(Part::FoodEmpty,f,141.,9.,9.,1.);
        if n>0{add(if n==2{Part::FoodFull}else{Part::FoodHalf},f,141.,9.,9.,1.);}
        if s.armor>0{
            let n=s.armor.saturating_sub(i*2).min(2);
            add(if n==2{Part::ArmorFull}else if n==1{Part::ArmorHalf}else{Part::ArmorEmpty},x,131.,9.,9.,1.);
        }
    }
    add(Part::XpEmpty,69.,151.,182.,5.,1.);
    if s.xp>0{add(Part::XpFull,69.,151.,182.,5.,s.xp.min(100)as f32/100.);}
    if s.crosshair{add(Part::Crosshair,152.5,82.5,15.,15.,1.);}
    out
}
struct Pending{rx:mpsc::Receiver<Result<(Prepared,Cache,Stats)>>,cancel:Arc<AtomicBool>}
struct Scene{layout:Layout,textures:BTreeMap<Part,(String,TextureHandle)>,issues:Vec<String>}
#[derive(Default)]
pub struct Preview{state:State,scene:Option<Scene>,pending:Option<Pending>,error:Option<String>,live:Refresh,cache:Cache,stats:Stats,gpu:Pool<Part>}
impl Drop for Preview{fn drop(&mut self){self.clear();}}
impl Preview{
    pub fn clear(&mut self){if let Some(p)=self.pending.take(){p.cancel.store(true,Ordering::Relaxed);}self.scene=None;self.error=None;self.live.invalidate();self.cache=Cache::default();self.stats=Stats::default();self.gpu=Pool::default();}
    fn start(&mut self,ui:&Ui,project:&Project,entries:&[Entry],key:Key,docs:&[Doc],force:bool)->Result<()>{
        if self.pending.is_some(){bail!("HUD load already active");}
        let lease=Lease::acquire().context("Previous HUD worker is still stopping")?;
        let mut names:BTreeSet<_>=entries.iter().filter(|e|e.name.starts_with("assets/minecraft/textures/gui/")&&(e.kind=="PNG"||gui_scaling::supported(&e.name))).map(|e|e.name.clone()).collect();
        let snapshot=Snapshot::capture(&key,docs);snapshot.extend_names(&mut names);
        let cache=if force{Cache::default()}else{self.cache.clone()};let worker_key=key.clone();
        let project=project.clone();let ctx=ui.ctx().clone();let (tx,rx)=mpsc::channel();let flag=Arc::new(AtomicBool::new(false));let cancel=flag.clone();
        std::thread::Builder::new().name("hud-preview".into()).spawn(move||{
            let reader=Reader::new(cache,&worker_key,&snapshot,&project,&cancel);
            let result=prepare(&names,|name|reader.png(name,LIMIT),|name|gui_scaling::read_scaling(name,&names,|n,limit|reader.meta(n,limit)),&cancel).map(|prepared|{let (cache,stats)=reader.finish();(prepared,cache,stats)});
            drop(lease);let _=tx.send(result);ctx.request_repaint();
        })?;
        self.pending=Some(Pending{rx,cancel:flag});self.scene=None;self.error=None;if force{self.cache=Cache::default();}self.live.mark(key);Ok(())
    }
    fn poll(&mut self,ui:&Ui){
        let Some(p)=&self.pending else{return;};
        let result=match p.rx.try_recv(){Ok(r)=>r,Err(mpsc::TryRecvError::Empty)=>return,Err(mpsc::TryRecvError::Disconnected)=>Err(anyhow::anyhow!("HUD worker stopped"))};
        let cancelled=p.cancel.load(Ordering::Relaxed);self.pending=None;if cancelled{self.error=Some("미리보기 로드 취소됨".into());return;}
        match result{
            Ok((p,cache,stats))=>{
                self.cache=cache;self.stats=stats;
                self.gpu.retain(|part|p.images.contains_key(part));self.gpu.reset_stats();
                let textures=p.images.into_iter().map(|(part,(path,im))|{
                    let tex=self.gpu.put(ui.ctx(),part,&format!("hud-{part:?}"),im);
                    (part,(path,tex))
                }).collect();
                self.scene=Some(Scene{layout:p.layout,textures,issues:p.issues});
            },
            Err(e)=>self.error=Some(format!("{e:#}")),
        }
    }
    pub fn show(&mut self,ui:&mut Ui,project:&Project,entries:&[Entry],docs:&[Doc])->Option<String>{
        let key=Key::new(gui_live::with_meta(SPECS.iter().flat_map(|s|[modern_path(*s),legacy_path(*s)])),docs);
        if self.live.stale(&key){if let Some(p)=&self.pending{p.cancel.store(true,Ordering::Relaxed);}self.scene=None;}
        self.poll(ui);let mut open=None;
        if self.live.ready(&key,self.pending.is_some(),WORKER.load(Ordering::Acquire)){if let Err(e)=self.start(ui,project,entries,key.clone(),docs,false){self.live.mark(key.clone());self.error=Some(format!("{e:#}"));}}
        ui.weak("열린 편집 탭 우선 · 최초 로드 후 관련 변경 자동 반영 · 모의 HUD 화면");
        ui.horizontal_wrapped(|ui|{
            if ui.add_enabled(self.pending.is_none()&&!WORKER.load(Ordering::Acquire),egui::Button::new("HUD 로드 / 갱신")).clicked(){if let Err(e)=self.start(ui,project,entries,key.clone(),docs,true){self.error=Some(format!("{e:#}"));}}
            if let Some(p)=&self.pending{ui.spinner();if ui.button("취소").clicked(){p.cancel.store(true,Ordering::Relaxed);}}
        });
        if self.pending.is_some()||(self.live.stale(&key)&&WORKER.load(Ordering::Acquire)){ui.ctx().request_repaint_after(Duration::from_millis(100));}
        if self.pending.is_none()&&WORKER.load(Ordering::Acquire){ui.weak("이전 작업 종료 중");ui.ctx().request_repaint_after(Duration::from_millis(100));}
        if let Some(e)=&self.error{ui.colored_label(Color32::YELLOW,e);}
        let Some(scene)=&self.scene else{return None;};
        ui.weak(format!("리소스 캐시 재사용 {} · 신규 읽기/복사 {}",self.stats.hits,self.stats.reads));ui.weak(self.gpu.stats().summary());
        ui.label(format!("{:?} · {} / {} 텍스처",scene.layout,scene.textures.len(),SPECS.len()));
        ui.horizontal_wrapped(|ui|{
            ui.add(egui::Slider::new(&mut self.state.health,0..=20).text("체력"));
            ui.add(egui::Slider::new(&mut self.state.food,0..=20).text("허기"));
            ui.add(egui::Slider::new(&mut self.state.armor,0..=20).text("방어력"));
            ui.add(egui::Slider::new(&mut self.state.xp,0..=100).text("경험치 %"));
            ui.add(egui::Slider::new(&mut self.state.level,0..=999).text("레벨"));
            ui.add(egui::Slider::new(&mut self.state.slot,0..=8).text("핫바 슬롯"));
            ui.checkbox(&mut self.state.crosshair,"조준점");
            if ui.button("상태 초기화").clicked(){self.state=State::default();}
        });
        let width=ui.available_width().clamp(1.,640.);
        let (screen,response)=ui.allocate_exact_size(Vec2::new(width,width*180./320.),egui::Sense::click());
        let painter=ui.painter_at(screen);painter.rect_filled(screen,0.,Color32::from_rgb(46,62,72));
        let k=width/320.;let pointer=response.interact_pointer_pos();
        for d in draws(self.state){
            let target=Rect::from_min_size(screen.min+Vec2::new(d.x,d.y)*k,Vec2::new(d.w*d.fraction,d.h)*k);
            if let Some((path,tex))=scene.textures.get(&d.part){
                painter.image(tex.id(),target,Rect::from_min_max(Pos2::ZERO,egui::pos2(d.fraction,1.)),Color32::WHITE);
                if response.clicked()&&pointer.is_some_and(|p|target.contains(p)){open=Some(path.clone());}
            }
        }
        if self.state.level>0{painter.text(screen.min+Vec2::new(160.,146.)*k,egui::Align2::CENTER_CENTER,self.state.level.to_string(),egui::FontId::monospace(9.*k),Color32::LIGHT_GREEN);}
        ui.weak("HUD 요소 클릭: 해당 텍스처 편집기 열기 · 게임 폰트/아이템/상태 효과 미적용");
        if !scene.issues.is_empty(){ui.collapsing(format!("리소스 진단 {}개",scene.issues.len()),|ui|{for issue in &scene.issues{ui.colored_label(Color32::YELLOW,issue);}});}
        open
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn layouts_do_not_mix_and_legacy_hd_crop(){
        let mut n=BTreeSet::from([legacy_path(SPECS[0])]);assert_eq!(layout(&n),Layout::Legacy);
        let im=RgbaImage::new(512,512);assert_eq!(crop_legacy(&im,SPECS[0]).unwrap().dimensions(),(364,44));
        assert!(crop_legacy(&RgbaImage::new(512,256),SPECS[0]).is_err());
        n.insert(modern_path(SPECS[0]));assert_eq!(layout(&n),Layout::Modern);
        let p=prepare(&n,|_|Ok(RgbaImage::new(182,22)),|_|Ok(Scaling::default()),&AtomicBool::new(false)).unwrap();assert_eq!(p.images.len(),1);assert_eq!(p.issues.len(),13);
    }
    #[test]fn modern_scaling_and_invalid_metadata(){
        let path=modern_path(SPECS[0]);let names=BTreeSet::from([path]);
        let v=serde_json::json!({"gui":{"scaling":{"type":"tile","width":2,"height":2}}});
        let p=prepare(&names,|_|Ok(RgbaImage::new(2,2)),|_|gui_scaling::parse(&v),&AtomicBool::new(false)).unwrap();
        assert_eq!(p.images.get(&Part::Hotbar).unwrap().1.dimensions(),(182,22));
        let p=prepare(&names,|_|bail!("unexpected PNG read"),|_|bail!("invalid scaling"),&AtomicBool::new(false)).unwrap();
        assert!(p.images.is_empty());assert!(p.issues.iter().any(|e|e.contains("invalid scaling")));
    }
    #[test]fn health_hunger_armor_and_xp_geometry(){
        let s=State{health:3,food:1,armor:5,xp:25,slot:8,crosshair:false,..Default::default()};
        let d=draws(s);assert_eq!(d.iter().filter(|p|p.part==Part::HeartFull).count(),1);
        assert_eq!(d.iter().filter(|p|p.part==Part::HeartHalf).count(),1);
        assert_eq!(d.iter().filter(|p|p.part==Part::FoodHalf).count(),1);
        assert_eq!(d.iter().filter(|p|p.part==Part::ArmorFull).count(),2);
        assert_eq!(d.iter().find(|p|p.part==Part::XpFull).unwrap().fraction,0.25);
        assert_eq!(d.iter().find(|p|p.part==Part::Selection).unwrap().x,228.);
        assert!(!d.iter().any(|p|p.part==Part::Crosshair));
    }
    #[test]fn legacy_atlas_loaded_once_and_cancelled(){
        let names=BTreeSet::from([legacy_path(SPECS[0]),legacy_path(SPECS[2])]);let mut reads=0;
        let p=prepare(&names,|_|{reads+=1;Ok(RgbaImage::new(256,256))},|_|bail!("unexpected legacy metadata"),&AtomicBool::new(false)).unwrap();
        assert_eq!(reads,2);assert_eq!(p.images.len(),14);
        assert!(prepare(&names,|_|bail!("unexpected load"),|_|bail!("unexpected metadata"),&AtomicBool::new(true)).is_err());
    }
}
