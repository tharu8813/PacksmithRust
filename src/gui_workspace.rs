//! Project-local, preview-only GUI composition workspace.
use crate::{Doc,catalog::Entry,core::{self,Project},gui_scaling::{self,Scaling},gui_live::{self,Key,Refresh,Snapshot,Cache,Reader,Stats},gui_texture_pool::Pool};
use anyhow::{bail,Context,Result};
use eframe::egui::{self,Ui,Color32,Pos2,Rect,Vec2,Stroke,StrokeKind,TextureHandle};
use image::RgbaImage;
use serde::{Serialize,Deserialize};
use std::{collections::{BTreeMap,BTreeSet},io::{Read,Write},path::Path,sync::{Arc,mpsc,atomic::{AtomicBool,Ordering}},time::Duration};
const MAX_LAYERS:usize=16;
const HISTORY_LIMIT:usize=32;
const MAX_SIDE:u32=512;
const MAX_FILE:u64=64*1024;
const MAX_ASSETS:u64=16*1024*1024;
static WORKER:AtomicBool=AtomicBool::new(false);
struct Lease;
impl Lease{fn acquire()->Option<Self>{WORKER.compare_exchange(false,true,Ordering::AcqRel,Ordering::Relaxed).ok().map(|_|Self)}}
impl Drop for Lease{fn drop(&mut self){WORKER.store(false,Ordering::Release);}}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Layer{name:String,x:u32,y:u32,w:u32,h:u32}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Layout{version:u32,w:u32,h:u32,layers:Vec<Layer>}
impl Default for Layout{fn default()->Self{Self{version:1,w:320,h:180,layers:vec![]}}}
fn sprite(name:&str)->bool{
    name.ends_with(".png")&&name.len()<=1024&&gui_scaling::supported(&format!("{name}.mcmeta"))&&core::safe_path(name).is_ok()
}
fn clamp(layer:&mut Layer,w:u32,h:u32){
    layer.w=layer.w.clamp(1,w);layer.h=layer.h.clamp(1,h);
    layer.x=layer.x.min(w-layer.w);layer.y=layer.y.min(h-layer.h);
}
impl Layout{
    fn validate(&self)->Result<()>{
        if self.version!=1||!(1..=MAX_SIDE).contains(&self.w)||!(1..=MAX_SIDE).contains(&self.h)||self.layers.len()>MAX_LAYERS{bail!("Unsupported workspace version or dimensions/layer count");}
        for l in &self.layers{
            if !sprite(&l.name)||l.w==0||l.h==0||l.x.checked_add(l.w).is_none_or(|x|x>self.w)||l.y.checked_add(l.h).is_none_or(|y|y>self.h){bail!("Invalid sprite path or layer geometry");}
        }Ok(())
    }
    fn add(&mut self,name:String)->Result<usize>{
        if self.layers.len()>=MAX_LAYERS||!sprite(&name){bail!("Layer limit or invalid sprite path");}
        let w=self.w.min(80);let h=self.h.min(32);
        self.layers.push(Layer{name,x:(self.w-w)/2,y:(self.h-h)/2,w,h});Ok(self.layers.len()-1)
    }
    fn resize(&mut self,w:u32,h:u32){
        self.w=w.clamp(1,MAX_SIDE);self.h=h.clamp(1,MAX_SIDE);
        for l in &mut self.layers{clamp(l,self.w,self.h);}
    }
}
#[derive(Clone,Copy,Debug)]
enum Align{Left,CenterX,Right,Top,CenterY,Bottom}
fn align(l:&mut Layer,w:u32,h:u32,a:Align){
    match a{Align::Left=>l.x=0,Align::CenterX=>l.x=(w-l.w)/2,Align::Right=>l.x=w-l.w,
        Align::Top=>l.y=0,Align::CenterY=>l.y=(h-l.h)/2,Align::Bottom=>l.y=h-l.h}
}
fn snapped(value:f32,max:u32,step:u32)->u32{
    let v=value.round().clamp(0.,max as f32)as u32;
    // A boundary may be off-grid; exact edges remain reachable.
    if v==max||step<=1{return v;}
    ((v+step/2)/step*step).min(max)
}
impl Layout{
    fn duplicate(&mut self,i:usize)->Result<usize>{
        if self.layers.len()>=MAX_LAYERS{bail!("Layer limit");}
        let mut l=self.layers.get(i).context("Invalid layer")?.clone();
        l.x=l.x.saturating_add(8).min(self.w-l.w);l.y=l.y.saturating_add(8).min(self.h-l.h);
        self.layers.insert(i+1,l);Ok(i+1)
    }
}
#[derive(Default)]
struct History{undo:Vec<Layout>,redo:Vec<Layout>}
impl History{
    fn push(stack:&mut Vec<Layout>,l:Layout){stack.push(l);if stack.len()>HISTORY_LIMIT{stack.remove(0);}}
    fn record(&mut self,before:Layout,after:&Layout){
        if before!=*after{Self::push(&mut self.undo,before);self.redo.clear();}
    }
    fn undo(&mut self,l:&mut Layout)->bool{
        if let Some(old)=self.undo.pop(){Self::push(&mut self.redo,std::mem::replace(l,old));true}else{false}
    }
    fn redo(&mut self,l:&mut Layout)->bool{
        if let Some(next)=self.redo.pop(){Self::push(&mut self.undo,std::mem::replace(l,next));true}else{false}
    }
}
fn load_layout(path:&Path)->Result<Layout>{
    let f=std::fs::File::open(path)?;
    let m=f.metadata()?;if !m.is_file()||m.len()>MAX_FILE{bail!("Workspace file exceeds size limit");}
    let mut bytes=vec![];f.take(MAX_FILE+1).read_to_end(&mut bytes)?;
    if bytes.len()as u64>MAX_FILE{bail!("Workspace file exceeds size limit");}
    let l:Layout=serde_json::from_slice(&bytes)?;l.validate()?;Ok(l)
}
fn save_layout(path:&Path,l:&Layout,overwrite:bool)->Result<()>{
    l.validate()?;let bytes=serde_json::to_vec_pretty(l)?;
    if bytes.len()as u64>MAX_FILE{bail!("Workspace file exceeds size limit");}
    if overwrite{return core::atomic(path,&bytes);}
    let parent=path.parent().context("Missing workspace parent")?;
    let mut f=tempfile::NamedTempFile::new_in(parent)?;
    f.write_all(&bytes)?;f.as_file().sync_all()?;f.persist_noclobber(path)?;Ok(())
}
struct Asset{image:RgbaImage,scaling:Scaling}
struct Assets{items:BTreeMap<String,Asset>,issues:Vec<String>}
fn prepare<F:FnMut(&str,u64)->Result<Vec<u8>>,P:FnMut(&str)->Result<RgbaImage>>(names:&BTreeSet<String>,available:&BTreeSet<String>,mut read:F,mut png:P,cancel:&AtomicBool)->Result<Assets>{
    if names.len()>MAX_LAYERS{bail!("Too many sprites");}
    let mut items=BTreeMap::new();let mut issues=vec![];let mut used=0u64;
    for name in names{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        let result=(||->Result<Asset>{
            if !sprite(name)||!available.contains(name){bail!("Missing or invalid sprite");}
            let scaling=gui_scaling::read_scaling(name,available,&mut read)?;
            let image=png(name)?;
            let n=image.as_raw().len()as u64;if used.saturating_add(n)>MAX_ASSETS{bail!("Workspace source texture budget exceeded");}
            used+=n;Ok(Asset{image,scaling})
        })();
        match result{Ok(a)=>{items.insert(name.clone(),a);},Err(e)=>issues.push(format!("{name}: {e:#}"))}
    }
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    Ok(Assets{items,issues})
}
struct Pending{rx:mpsc::Receiver<Result<(Assets,Cache,Stats)>>,cancel:Arc<AtomicBool>}
struct Rendered{name:String,w:u32,h:u32,texture:TextureHandle}
#[derive(Default)]
pub struct Workspace{
    layout:Layout,saved:Layout,selected:Option<usize>,filter:String,assets:Option<Assets>,pending:Option<Pending>,
    rendered:BTreeMap<usize,Rendered>,drag:Option<(usize,u32,u32,Pos2)>,notice:Option<String>,confirm_replace:bool,confirm_load:bool,
    history:History,gesture_before:Option<Layout>,grid:bool,snap:bool,grid_step:u32,live:Refresh,cache:Cache,stats:Stats,gpu:Pool<(String,u32,u32)>,
}
impl Drop for Workspace{fn drop(&mut self){self.invalidate();}}
impl Workspace{
    pub fn dirty(&self)->bool{self.layout!=self.saved}
    pub fn invalidate(&mut self){self.cache=Cache::default();self.stats=Stats::default();self.gpu=Pool::default();self.invalidate_layout();}
    fn invalidate_layout(&mut self){
        if let Some(p)=self.pending.take(){p.cancel.store(true,Ordering::Relaxed);}
        self.finish_gesture();self.assets=None;self.rendered.clear();self.drag=None;self.live.invalidate();
    }
    fn finish_gesture(&mut self){
        if let Some(before)=self.gesture_before.take(){self.history.record(before,&self.layout);}
        self.drag=None;
    }
    fn restore_history(&mut self,redo:bool){
        self.finish_gesture();
        let changed=if redo{self.history.redo(&mut self.layout)}else{self.history.undo(&mut self.layout)};
        if changed{
            // A restored layout may reference assets absent from the previous cache.
            self.invalidate_layout();self.selected=None;
            self.notice=Some("배치 기록 복원 · 필요 시 텍스처 다시 로드".into());
        }
    }
    fn start(&mut self,ui:&Ui,p:&Project,entries:&[Entry],key:Key,docs:&[Doc],force:bool)->Result<()>{
        if self.pending.is_some(){bail!("Workspace load active");}
        let lease=Lease::acquire().context("Previous workspace worker stopping")?;
        let names:BTreeSet<_>=self.layout.layers.iter().map(|l|l.name.clone()).collect();
        let mut available:BTreeSet<_>=entries.iter().filter(|e|sprite(&e.name)||gui_scaling::supported(&e.name)).map(|e|e.name.clone()).collect();
        let snapshot=Snapshot::capture(&key,docs);snapshot.extend_names(&mut available);
        let cache=if force{Cache::default()}else{self.cache.clone()};let worker_key=key.clone();
        let p=p.clone();let ctx=ui.ctx().clone();let (tx,rx)=mpsc::channel();let flag=Arc::new(AtomicBool::new(false));let cancel=flag.clone();
        std::thread::Builder::new().name("gui-workspace-load".into()).spawn(move||{
            let reader=Reader::new(cache,&worker_key,&snapshot,&p,&cancel);
            let result=prepare(&names,&available,|name,limit|reader.meta(name,limit),|name|reader.png(name,MAX_ASSETS),&cancel).map(|prepared|{let (cache,stats)=reader.finish();(prepared,cache,stats)});
            drop(lease);let _=tx.send(result);ctx.request_repaint();
        })?;
        self.assets=None;self.rendered.clear();self.pending=Some(Pending{rx,cancel:flag});self.notice=None;if force{self.cache=Cache::default();}self.live.mark(key);Ok(())
    }
    fn poll(&mut self){
        let Some(p)=&self.pending else{return;};
        let result=match p.rx.try_recv(){Ok(r)=>r,Err(mpsc::TryRecvError::Empty)=>return,Err(mpsc::TryRecvError::Disconnected)=>Err(anyhow::anyhow!("Workspace worker stopped"))};
        let cancelled=p.cancel.load(Ordering::Relaxed);self.pending=None;
        if cancelled{self.notice=Some("텍스처 로드 취소됨".into());return;}
        match result{Ok((a,cache,stats))=>{self.cache=cache;self.stats=stats;self.assets=Some(a);self.rendered.clear();self.gpu.reset_stats();},Err(e)=>self.notice=Some(format!("{e:#}"))}
    }
    fn texture(&mut self,ui:&Ui,i:usize)->Option<egui::TextureId>{
        let l=self.layout.layers.get(i)?;
        if !self.rendered.get(&i).is_some_and(|t|t.name==l.name&&t.w==l.w&&t.h==l.h){
            self.rendered.remove(&i);
            let a=self.assets.as_ref()?.items.get(&l.name)?;
            let im=gui_scaling::render(&a.image,a.scaling,l.w,l.h).ok()?;
            let texture=self.gpu.put(ui.ctx(),(l.name.clone(),l.w,l.h),"gui-workspace-layer",im);
            self.rendered.insert(i,Rendered{name:l.name.clone(),w:l.w,h:l.h,texture});
        }
        self.rendered.get(&i).map(|r|r.texture.id())
    }
    fn layer_rect(l:&Layer,canvas:Rect,k:f32)->Rect{
        Rect::from_min_size(canvas.min+Vec2::new(l.x as f32,l.y as f32)*k,Vec2::new(l.w as f32,l.h as f32)*k)
    }
    fn storage(&mut self,ui:&mut Ui,p:&Project){
        let dirty=self.dirty();
        ui.horizontal_wrapped(|ui|{
            ui.label(if dirty{"● 저장되지 않은 배치"}else{"배치 변경 없음"});
            ui.checkbox(&mut self.confirm_replace,"기존 저장본 교체 허용");
            if ui.button("배치 저장").clicked(){
                let result=p.gui_workspace_path().and_then(|path|save_layout(&path,&self.layout,self.confirm_replace));
                match result{Ok(())=>{self.finish_gesture();self.saved=self.layout.clone();self.notice=Some("프로젝트 전용 배치 저장 완료".into());self.confirm_replace=false;},Err(e)=>self.notice=Some(format!("{e:#}"))}
            }
        });
        ui.horizontal_wrapped(|ui|{
            ui.checkbox(&mut self.confirm_load,"미저장 배치 버리기 확인");
            if ui.add_enabled(!dirty||self.confirm_load,egui::Button::new("저장본 불러오기")).clicked(){
                match p.gui_workspace_path().and_then(|path|load_layout(&path)){
                    Ok(l)=>{self.invalidate_layout();self.layout=l.clone();self.saved=l;self.history=Default::default();self.selected=None;self.notice=Some("배치 불러오기 완료 · 텍스처를 로드하세요".into());self.confirm_load=false;},
                    Err(e)=>self.notice=Some(format!("{e:#}")),
                }
            }
            if ui.add_enabled(dirty&&self.confirm_load,egui::Button::new("변경 취소")).clicked(){
                self.invalidate_layout();self.layout=self.saved.clone();self.history=Default::default();self.selected=None;self.confirm_load=false;
            }
        });
    }
    pub fn show(&mut self,ui:&mut Ui,p:&Project,entries:&[Entry],docs:&[Doc])->Option<String>{
        let key=Key::new(gui_live::with_meta(self.layout.layers.iter().map(|l|l.name.clone())),docs);
        if self.live.stale(&key){if let Some(p)=&self.pending{p.cancel.store(true,Ordering::Relaxed);}self.assets=None;self.rendered.clear();}
        self.poll();let mut open=None;
        ui.weak("편집용 화면 배치 · 열린 편집 탭 우선 · 최초 로드 후 자동 갱신 · 게임 UI 위치 변경 없음");
        // Finalize an interrupted drag (tab change, collapsed panel or pointer release).
        if self.gesture_before.is_some()&&!ui.input(|i|i.pointer.primary_down()){self.finish_gesture();}
        self.storage(ui,p);
        let mut undo=false;let mut redo=false;
        ui.horizontal_wrapped(|ui|{
            undo=ui.add_enabled(!self.history.undo.is_empty(),egui::Button::new("실행 취소")).clicked();
            redo=ui.add_enabled(!self.history.redo.is_empty(),egui::Button::new("다시 실행")).clicked();
            ui.label(format!("기록 {} / {}",self.history.undo.len(),HISTORY_LIMIT));
            ui.checkbox(&mut self.grid,"격자");ui.checkbox(&mut self.snap,"격자 스냅");
            self.grid_step=self.grid_step.clamp(2,64);
            ui.add(egui::DragValue::new(&mut self.grid_step).range(2..=64).suffix(" px"));
        });
        if undo{self.restore_history(false);}else if redo{self.restore_history(true);}
        let before_resize=self.layout.clone();
        let mut w=self.layout.w;let mut h=self.layout.h;
        ui.horizontal_wrapped(|ui|{
            ui.label("화면 크기");ui.add(egui::DragValue::new(&mut w).range(1..=MAX_SIDE).prefix("W "));
            ui.add(egui::DragValue::new(&mut h).range(1..=MAX_SIDE).prefix("H "));
        });
        if (w,h)!=(self.layout.w,self.layout.h){self.finish_gesture();self.layout.resize(w,h);self.history.record(before_resize,&self.layout);}
        ui.horizontal_wrapped(|ui|{
            ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("스프라이트 검색"));
            ui.label(format!("{} / {MAX_LAYERS} 레이어",self.layout.layers.len()));
            let filter=self.filter.to_lowercase();
            let mut add=None;
            ui.add_enabled_ui(self.layout.layers.len()<MAX_LAYERS,|ui|{
                egui::ComboBox::from_id_salt("workspace-sprite").selected_text("스프라이트 추가").show_ui(ui,|ui|{
                    for e in entries.iter().filter(|e|sprite(&e.name)&&e.name.to_lowercase().contains(&filter)).take(100){
                        if ui.selectable_label(false,&e.name).clicked(){add=Some(e.name.clone());}
                    }
                    ui.weak("검색 결과 최대 100개");
                });
            });
            if let Some(name)=add{self.finish_gesture();let before=self.layout.clone();match self.layout.add(name){Ok(i)=>{self.invalidate_layout();self.history.record(before,&self.layout);self.selected=Some(i);},Err(e)=>self.notice=Some(format!("{e:#}"))}}
            let key=Key::new(gui_live::with_meta(self.layout.layers.iter().map(|l|l.name.clone())),docs);
            let requested=ui.add_enabled(self.pending.is_none()&&!WORKER.load(Ordering::Acquire)&&!self.layout.layers.is_empty(),egui::Button::new("텍스처 로드 / 갱신")).clicked();
            if !self.layout.layers.is_empty()&&(requested||self.live.ready(&key,self.pending.is_some(),WORKER.load(Ordering::Acquire))){if let Err(e)=self.start(ui,p,entries,key.clone(),docs,requested){self.live.mark(key);self.notice=Some(format!("{e:#}"));}}
            if let Some(p)=&self.pending{ui.spinner();if ui.button("취소").clicked(){p.cancel.store(true,Ordering::Relaxed);}}
        });
        if self.pending.is_some()||WORKER.load(Ordering::Acquire){ui.ctx().request_repaint_after(Duration::from_millis(100));}
        if self.pending.is_none()&&WORKER.load(Ordering::Acquire){ui.weak("이전 작업 종료 중");}
        if self.layout.layers.is_empty(){self.cache=Cache::default();self.assets=None;self.rendered.clear();self.gpu=Pool::default();self.stats=Stats::default();}
        let width=ui.available_width().clamp(1.,640.);let k=(width/self.layout.w as f32).min(420./self.layout.h as f32);
        let (canvas,response)=ui.allocate_exact_size(Vec2::new(self.layout.w as f32,self.layout.h as f32)*k,egui::Sense::click_and_drag());
        let painter=ui.painter_at(canvas);painter.rect_filled(canvas,0.,Color32::from_rgb(38,49,60));
        if self.grid{let step=self.grid_step.max(2);for x in (0..=self.layout.w).step_by(step as usize){let x=canvas.left()+x as f32*k;painter.line_segment([egui::pos2(x,canvas.top()),egui::pos2(x,canvas.bottom())],Stroke::new(0.5f32,Color32::from_white_alpha(35)));}for y in (0..=self.layout.h).step_by(step as usize){let y=canvas.top()+y as f32*k;painter.line_segment([egui::pos2(canvas.left(),y),egui::pos2(canvas.right(),y)],Stroke::new(0.5f32,Color32::from_white_alpha(35)));}}
        let hit=|pos:Pos2,layout:&Layout|layout.layers.iter().rposition(|l|Self::layer_rect(l,canvas,k).contains(pos));
        if response.clicked(){self.selected=response.interact_pointer_pos().and_then(|pos|hit(pos,&self.layout));}
        if response.drag_started(){
            if let Some(pos)=ui.input(|i|i.pointer.press_origin()).or(response.interact_pointer_pos()){
                self.finish_gesture();self.selected=hit(pos,&self.layout);
                self.drag=self.selected.map(|i|(i,self.layout.layers[i].x,self.layout.layers[i].y,pos));
                if self.drag.is_some(){self.gesture_before=Some(self.layout.clone());}
            }
        }
        if response.dragged()||response.drag_stopped(){
            if let (Some((i,x,y,start)),Some(pos))=(self.drag,response.interact_pointer_pos()){
                if let Some(l)=self.layout.layers.get_mut(i){
                    let delta=(pos-start)/k;
                    let step=if self.snap{self.grid_step}else{1};
                    l.x=snapped(x as f32+delta.x,self.layout.w-l.w,step);
                    l.y=snapped(y as f32+delta.y,self.layout.h-l.h,step);
                }
            }
        }
        if response.drag_stopped(){self.finish_gesture();}
        let keys:BTreeSet<_>=self.layout.layers.iter().map(|l|(l.name.clone(),l.w,l.h)).collect();
        self.gpu.retain(|key|keys.contains(key));
        if let Some(assets)=&self.assets{self.gpu.retain(|(name,_,_)|assets.items.contains_key(name));}
        for i in 0..self.layout.layers.len(){
            let rect=Self::layer_rect(&self.layout.layers[i],canvas,k);
            if let Some(t)=self.texture(ui,i){painter.image(t,rect,Rect::from_min_max(Pos2::ZERO,egui::pos2(1.,1.)),Color32::WHITE);}
            else{painter.rect_filled(rect,0.,Color32::from_rgba_unmultiplied(220,175,60,55));painter.rect_stroke(rect,0.,Stroke::new(1f32,Color32::YELLOW),StrokeKind::Inside);}
        }
        if let Some(l)=self.selected.and_then(|i|self.layout.layers.get(i)){painter.rect_stroke(Self::layer_rect(l,canvas,k),0.,Stroke::new(2f32,Color32::LIGHT_BLUE),StrokeKind::Inside);}
        ui.weak("드래그 이동 · 목록에서 겹친 레이어 선택 · 크기 및 위치는 아래 숫자 속성으로 조절");
        egui::ScrollArea::vertical().id_salt("workspace-layer-list").max_height(140.).show(ui,|ui|{
            for (i,l) in self.layout.layers.iter().enumerate().rev(){
                if ui.selectable_label(self.selected==Some(i),format!("{} · {}",i+1,l.name)).clicked(){self.selected=Some(i);}
            }
        });
        if let Some(i)=self.selected.filter(|i|*i<self.layout.layers.len()){
            let before=self.layout.clone();let mut action=0;let mut alignment=None;let n=self.layout.layers.len();let cw=self.layout.w;let ch=self.layout.h;
            let l=&mut self.layout.layers[i];
            ui.horizontal_wrapped(|ui|{
                ui.add(egui::DragValue::new(&mut l.w).range(1..=cw).prefix("W "));
                ui.add(egui::DragValue::new(&mut l.h).range(1..=ch).prefix("H "));
                clamp(l,cw,ch);
                ui.add(egui::DragValue::new(&mut l.x).range(0..=cw-l.w).prefix("X "));
                ui.add(egui::DragValue::new(&mut l.y).range(0..=ch-l.h).prefix("Y "));
                if ui.button("PNG 열기").clicked(){open=Some(l.name.clone());}
                if ui.add_enabled(i+1<n,egui::Button::new("앞으로")).clicked(){action=1;}
                if ui.add_enabled(i>0,egui::Button::new("뒤로")).clicked(){action=-1;}
                if ui.add_enabled(n<MAX_LAYERS,egui::Button::new("레이어 복제")).clicked(){action=3;}
                if ui.button("레이어 제거").clicked(){action=2;}
            });
            ui.horizontal_wrapped(|ui|{
                ui.label("캔버스 정렬");
                for (a,label) in [(Align::Left,"왼쪽"),(Align::CenterX,"가로 중앙"),(Align::Right,"오른쪽"),(Align::Top,"위"),(Align::CenterY,"세로 중앙"),(Align::Bottom,"아래")]{
                    if ui.small_button(label).clicked(){alignment=Some(a);}
                }
            });
            clamp(l,cw,ch);
            if let Some(a)=alignment{align(l,cw,ch,a);}
            if action!=0{self.finish_gesture();self.rendered.clear();match action{
                1=>{self.layout.layers.swap(i,i+1);self.selected=Some(i+1);},
                -1=>{self.layout.layers.swap(i,i-1);self.selected=Some(i-1);},
                3=>{match self.layout.duplicate(i){Ok(j)=>self.selected=Some(j),Err(e)=>self.notice=Some(format!("{e:#}"))}},
                _=>{self.layout.layers.remove(i);self.selected=None;if self.layout.layers.is_empty(){self.invalidate();}},
            }}
            if self.gesture_before.is_none(){self.history.record(before,&self.layout);}
        }
        if let Some(a)=&self.assets{
            if !a.issues.is_empty(){ui.collapsing(format!("텍스처 진단 {}개",a.issues.len()),|ui|{for e in &a.issues{ui.colored_label(Color32::YELLOW,e);}});}
        }else if !self.layout.layers.is_empty()&&self.pending.is_none(){ui.weak("텍스처 로드가 필요합니다. 노란 영역은 자리 표시자입니다.");}
        if self.assets.is_some(){ui.weak(format!("리소스 캐시 재사용 {} · 신규 읽기/복사 {}",self.stats.hits,self.stats.reads));ui.weak(self.gpu.stats().summary());}
        if let Some(n)=&self.notice{ui.label(n);}
        open
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn history_bounded_noop_and_redo_invalidation(){
        let mut l=Layout::default();let mut h=History::default();
        h.record(l.clone(),&l);assert!(h.undo.is_empty());
        for n in 1..=40{let before=l.clone();l.resize(n,180);h.record(before,&l);}
        assert_eq!(h.undo.len(),HISTORY_LIMIT);
        assert!(h.undo(&mut l));assert_eq!(l.w,39);assert!(h.redo(&mut l));assert_eq!(l.w,40);
        assert!(h.undo(&mut l));let old=l.clone();l.resize(90,90);h.record(old,&l);assert!(!h.redo(&mut l));
    }
    #[test]fn duplicate_alignment_and_grid_bounds(){
        let mut l=Layout::default();let i=l.add("assets/mod/textures/gui/sprites/button.png".into()).unwrap();
        let j=l.duplicate(i).unwrap();assert_eq!(j,1);assert_eq!(l.layers[j].name,l.layers[i].name);
        align(&mut l.layers[j],l.w,l.h,Align::Right);align(&mut l.layers[j],l.w,l.h,Align::Bottom);
        assert_eq!(l.layers[j].x+l.layers[j].w,l.w);assert_eq!(l.layers[j].y+l.layers[j].h,l.h);
        assert_eq!(snapped(13.,100,8),16);assert_eq!(snapped(97.,99,8),96);assert_eq!(snapped(999.,99,8),99);
        assert_eq!(snapped(-20.,99,8),0);assert!(l.validate().is_ok());
    }
    #[test]fn geometry_and_path_validation(){
        let mut l=Layout::default();let name="assets/minecraft/textures/gui/sprites/widget/button.png";
        for _ in 0..MAX_LAYERS{l.add(name.into()).unwrap();}
        assert!(l.add(name.into()).is_err());l.resize(12,5);assert!(l.validate().is_ok());
        l.layers[0].x=u32::MAX;assert!(l.validate().is_err());
        l.layers[0].x=0;l.layers[0].name="assets/minecraft/textures/gui/sprites/../bad.png".into();assert!(l.validate().is_err());
    }
    #[test]fn explicit_storage_round_trip_and_no_clobber(){
        let dir=tempfile::tempdir().unwrap();let path=dir.path().join("layout.json");
        let mut l=Layout::default();l.add("assets/mod/textures/gui/sprites/button.png".into()).unwrap();
        save_layout(&path,&l,false).unwrap();assert_eq!(load_layout(&path).unwrap(),l);
        assert!(save_layout(&path,&l,false).is_err());l.resize(40,30);save_layout(&path,&l,true).unwrap();assert_eq!(load_layout(&path).unwrap(),l);
        std::fs::write(&path,b"{\"version\":99}").unwrap();assert!(load_layout(&path).is_err());
    }
    #[test]fn asset_resolution_and_metadata_fail_closed(){
        let n="assets/mod/textures/gui/sprites/button.png".to_owned();let m=format!("{n}.mcmeta");
        let names=BTreeSet::from([n.clone()]);let available=BTreeSet::from([n.clone(),m.clone()]);
        let p=prepare(&names,&available,|path,_|{assert_eq!(path,m);Ok(br#"{"animation":{}}"#.to_vec())},|_|bail!("unexpected PNG"),&AtomicBool::new(false)).unwrap();
        assert!(p.items.is_empty());assert_eq!(p.issues.len(),1);
        assert!(prepare(&names,&available,|_,_|bail!("unexpected"),|_|bail!("unexpected PNG"),&AtomicBool::new(true)).is_err());
    }
}
