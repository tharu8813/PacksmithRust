//! Bounded Java texture animation metadata and standalone sprite player.
use crate::core::Project;
use anyhow::{bail,Context,Result};
use eframe::egui::{self,Color32,ColorImage,TextureHandle,TextureOptions,Vec2};
use image::RgbaImage;
use serde_json::Value;
use std::{io::Read,path::PathBuf,time::{Duration,Instant}};
const MAX_FRAMES:usize=4096;
const MAX_TICKS:u32=i32::MAX as u32;
const MAX_META:u64=1024*1024;
const PREVIEW_SIDE:u32=512;
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct Frame{pub index:u32,pub ticks:u32}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct Animation{
    pub width:u32,pub height:u32,pub columns:u32,pub rows:u32,pub interpolate:bool,pub frames:Vec<Frame>,pub total:u64,
    ends:Vec<u64>,
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct Sample{pub step:usize,pub index:u32,pub next:u32,pub elapsed:u32,pub duration:u32}
fn positive(v:&Value,label:&str)->Result<u32>{
    v.as_u64().and_then(|n|u32::try_from(n).ok()).filter(|n|*n>0&&*n<=MAX_TICKS).with_context(||format!("{label} must be a positive integer"))
}
fn optional(v:&Value,key:&str)->Result<Option<u32>>{v.get(key).map(|v|positive(v,key)).transpose()}
impl Animation{
    pub fn parse(root:&Value,w:u32,h:u32)->Result<Option<Self>>{
        if !root.is_object(){bail!("Metadata must be an object");}
        let Some(a)=root.get("animation")else{return Ok(None);};
        if !a.is_object(){bail!("animation must be an object");}
        if w==0||h==0||w>4096||h>4096{bail!("Invalid texture dimensions");}
        let (width,height)=match(optional(a,"width")?,optional(a,"height")?){
            (Some(x),Some(y))=>(x,y),
            (Some(x),None)=>(x,h),
            (None,Some(y))=>(w,y),
            (None,None)=>(w.min(h),w.min(h)),
        };
        if w%width!=0||h%height!=0{bail!("Texture dimensions must divide exactly by frame width/height");}
        let columns=w/width;let rows=h/height;
        let count=columns.checked_mul(rows).context("Frame count overflow")?;
        if count==0||count as usize>MAX_FRAMES{bail!("Frame grid exceeds 4096 cells");}
        let default=optional(a,"frametime")?.unwrap_or(1);
        let interpolate=match a.get("interpolate"){None=>false,Some(v)=>v.as_bool().context("interpolate must be boolean")?};
        let mut frames=Vec::new();
        if let Some(v)=a.get("frames"){
            let arr=v.as_array().context("frames must be an array")?;
            if arr.len()>MAX_FRAMES{bail!("Frame sequence exceeds 4096 entries");}
            for entry in arr{
                let (index,ticks)=if entry.is_object(){(&entry["index"],optional(entry,"time")?.unwrap_or(default))}else{(entry,default)};
                let index=index.as_u64().filter(|n|*n<count as u64).context("Frame index outside grid")? as u32;
                frames.push(Frame{index,ticks});
            }
        }
        // Omitted or empty frame list uses the default row-major order.
        if frames.is_empty(){frames=(0..count).map(|index|Frame{index,ticks:default}).collect();}
        let mut total=0u64;let mut ends=Vec::with_capacity(frames.len());
        for f in &frames{total=total.checked_add(f.ticks as u64).context("Animation duration overflow")?;ends.push(total);}
        Ok(Some(Self{width,height,columns,rows,interpolate,frames,total,ends}))
    }
    pub fn sample(&self,tick:u64)->Sample{
        let tick=tick%self.total;let step=self.ends.partition_point(|end|*end<=tick);
        let start=if step==0{0}else{self.ends[step-1]};
        let f=self.frames[step];let next=self.frames[(step+1)%self.frames.len()].index;
        Sample{step,index:f.index,next,elapsed:(tick-start)as u32,duration:f.ticks}
    }
    fn start(&self,step:usize)->u64{if step==0{0}else{self.ends[step-1]}}
    fn origin(&self,index:u32)->(u32,u32){((index%self.columns)*self.width,(index/self.columns)*self.height)}
    pub fn frame_image(&self,image:&RgbaImage,sample:Sample)->Result<RgbaImage>{
        self.frame_image_channels(image,sample,[true;4])
    }
    pub(crate) fn frame_image_channels(&self,image:&RgbaImage,sample:Sample,channels:[bool;4])->Result<RgbaImage>{
        if image.dimensions()!=(self.width*self.columns,self.height*self.rows){bail!("Texture dimensions changed");}
        if sample.index>=self.columns*self.rows||sample.next>=self.columns*self.rows||sample.duration==0||sample.elapsed>=sample.duration{bail!("Invalid sample");}
        let scale=(PREVIEW_SIDE as f64/self.width.max(self.height)as f64).min(1.);
        let w=((self.width as f64*scale).round()as u32).max(1);
        let h=((self.height as f64*scale).round()as u32).max(1);
        let (x0,y0)=self.origin(sample.index);let (x1,y1)=self.origin(sample.next);
        let mix=self.interpolate&&sample.index!=sample.next&&sample.elapsed>0;
        // Nearest pixel sampling. Interpolation is preview-only straight RGBA blending.
        Ok(RgbaImage::from_fn(w,h,|x,y|{
            let sx=(x as u64*self.width as u64/w as u64)as u32;
            let sy=(y as u64*self.height as u64/h as u64)as u32;
            let mut p=*image.get_pixel(x0+sx,y0+sy);
            if mix{let q=image.get_pixel(x1+sx,y1+sy);let a=sample.elapsed as u64;let d=sample.duration as u64;
                for i in 0..4{if channels[i]{p[i]=((p[i]as u64*(d-a)+q[i]as u64*a+d/2)/d)as u8;}}
            }p
        }))
    }
}
pub(crate) fn load(project:&Project,name:&str)->Result<Option<Value>>{
    let Some(path)=project.local(name)else{return Ok(None);};
    let mut bytes=Vec::new();std::fs::File::open(path)?.take(MAX_META+1).read_to_end(&mut bytes)?;
    if bytes.len()as u64>MAX_META{bail!("Animation metadata exceeds 1 MiB");}
    Ok(Some(serde_json::from_slice(bytes.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&bytes))?))
}
#[derive(Default)]
pub struct Player{
    source:Option<(PathBuf,String)>,
    local:Option<Result<Option<Value>,String>>,
    metadata:Option<Value>,dimensions:(u32,u32),
    parsed:Option<Result<Option<Animation>,String>>,
    texture:Option<TextureHandle>,last:Option<(u32,u32,u32)>,
    playing:bool,started:Option<Instant>,tick:u64,
}
impl Player{
    pub fn clear(&mut self){*self=Self::default();}
    pub fn invalidate_image(&mut self){self.last=None;}
    fn current_tick(&self,a:&Animation)->u64{
        let elapsed=self.started.map_or(0,|t|t.elapsed().as_millis()/50);
        ((self.tick as u128+elapsed)%a.total as u128)as u64
    }
    fn pause(&mut self,a:&Animation){self.tick=self.current_tick(a);self.started=None;self.playing=false;}
    fn seek(&mut self,a:&Animation,tick:u64){self.tick=tick%a.total;self.started=if self.playing{Some(Instant::now())}else{None};}
    pub fn show(&mut self,ui:&mut egui::Ui,project:&Project,name:&str,image:&RgbaImage,open:Option<&Value>){
        let source=(project.dir.clone(),name.to_owned());
        if self.source.as_ref()!=Some(&source){self.clear();self.source=Some(source);}
        let response=egui::CollapsingHeader::new("애니메이션 재생 미리보기").default_open(false).show(ui,|ui|{
            if ui.small_button("저장된 메타데이터 다시 읽기").clicked(){self.local=None;self.parsed=None;}
            let meta=if let Some(v)=open{Ok(Some(v.clone()))}else{
                if self.local.is_none(){self.local=Some(load(project,&format!("{name}.mcmeta")).map_err(|e|format!("{e:#}")));}
                self.local.as_ref().unwrap().clone()
            };
            let meta=match meta{Ok(Some(v))=>v,Ok(None)=>{ui.weak("로컬 애니메이션 설정 파일 없음 · 먼저 설정 파일을 여세요.");self.playing=false;self.started=None;return;},Err(e)=>{ui.colored_label(Color32::YELLOW,e);self.playing=false;self.started=None;return;}};
            if self.metadata.as_ref()!=Some(&meta)||self.dimensions!=image.dimensions()||self.parsed.is_none(){
                self.parsed=Some(Animation::parse(&meta,image.width(),image.height()).map_err(|e|format!("{e:#}")));
                self.metadata=Some(meta);self.dimensions=image.dimensions();self.tick=0;self.started=None;self.playing=false;self.last=None;
            }
            // Clone only the bounded sequence, not the source image.
            let a=match self.parsed.as_ref().unwrap(){Ok(Some(a))=>a.clone(),Ok(None)=>{ui.weak("animation 섹션 없음");return;},Err(e)=>{ui.colored_label(Color32::YELLOW,e);return;}};
            ui.weak(format!("{} × {} px · {} × {} 셀 · {}개 재생 구간 · {:.2}초 / 20 TPS",a.width,a.height,a.columns,a.rows,a.frames.len(),a.total as f64/20.));
            ui.weak(if open.is_some(){"열린 메타데이터 수정본 기준"}else{"로컬 저장본 기준"});
            let sample=a.sample(self.current_tick(&a));
            ui.horizontal_wrapped(|ui|{
                if ui.button(if self.playing{"정지"}else{"재생"}).clicked(){
                    if self.playing{self.pause(&a);}else{self.playing=true;self.started=Some(Instant::now());}
                }
                if ui.button("처음").clicked(){self.seek(&a,0);}
                if ui.button("이전").clicked(){self.seek(&a,a.start((sample.step+a.frames.len()-1)%a.frames.len()));}
                if ui.button("다음").clicked(){self.seek(&a,a.start((sample.step+1)%a.frames.len()));}
            });
            let mut step=sample.step;
            if ui.add(egui::Slider::new(&mut step,0..=a.frames.len()-1).text("재생 순서")).changed(){self.seek(&a,a.start(step));}
            let tick=self.current_tick(&a);let sample=a.sample(tick);
            ui.label(format!("구간 {}/{} · 원본 프레임 {} · {} / {} tick",sample.step+1,a.frames.len(),sample.index,sample.elapsed+1,sample.duration));
            ui.add(egui::ProgressBar::new((tick as f64/a.total as f64)as f32));
            let signature=(sample.index,if a.interpolate{sample.next}else{sample.index},if a.interpolate{sample.elapsed}else{0});
            if self.last!=Some(signature)||self.texture.is_none(){
                match a.frame_image(image,sample){
                    Ok(frame)=>{
                        let ci=ColorImage::from_rgba_unmultiplied([frame.width()as usize,frame.height()as usize],frame.as_raw());
                        if let Some(t)=&mut self.texture{t.set(ci,TextureOptions::NEAREST);}else{self.texture=Some(ui.ctx().load_texture("animation-frame-preview",ci,TextureOptions::NEAREST));}
                        self.last=Some(signature);
                    },
                    Err(e)=>{ui.colored_label(Color32::YELLOW,e.to_string());return;}
                }
            }
            if let Some(t)=&self.texture{
                let scale=140./t.size_vec2().max_elem();
                let size=t.size_vec2()*scale;let (rect,_)=ui.allocate_exact_size(size,egui::Sense::hover());
                let painter=ui.painter_at(rect);
                for y in 0..(size.y/8.).ceil()as usize{for x in 0..(size.x/8.).ceil()as usize{
                    painter.rect_filled(egui::Rect::from_min_size(rect.min+Vec2::new(x as f32*8.,y as f32*8.),Vec2::splat(8.)).intersect(rect),0.,Color32::from_gray(if (x+y)%2==0{85}else{130}));
                }}
                painter.image(t.id(),rect,egui::Rect::from_min_max(egui::Pos2::ZERO,egui::pos2(1.,1.)),Color32::WHITE);
            }
            if a.interpolate{ui.weak("보간 사용 · 미리보기 RGBA 선형 혼합");}
            if self.playing{ui.ctx().request_repaint_after(Duration::from_millis(50));}
        });
        if response.body_returned.is_none(){if self.playing{if let Some(Ok(Some(a)))=self.parsed.clone(){self.pause(&a);}else{self.playing=false;self.started=None;}}}
    }
}
#[cfg(test)]
mod tests{
    use super::*;use serde_json::json;use image::Rgba;
    fn parse(v:Value,w:u32,h:u32)->Animation{Animation::parse(&v,w,h).unwrap().unwrap()}
    #[test]fn default_and_explicit_dimensions(){
        let a=parse(json!({"animation":{}}),16,64);assert_eq!((a.width,a.height,a.columns,a.rows,a.frames.len()),(16,16,1,4,4));
        let a=parse(json!({"animation":{"width":8}}),32,16);assert_eq!((a.width,a.height,a.columns,a.rows),(8,16,4,1));
        let a=parse(json!({"animation":{"height":8}}),32,16);assert_eq!((a.width,a.height,a.columns,a.rows),(32,8,1,2));
        assert!(Animation::parse(&json!({"texture":{}}),16,16).unwrap().is_none());
    }
    #[test]fn repeated_reordered_frames_and_exact_tick_boundaries(){
        let a=parse(json!({"animation":{"frametime":2,"frames":[2,{"index":0,"time":3},2]}}),16,48);
        assert_eq!(a.total,7);assert_eq!(a.sample(0).index,2);assert_eq!(a.sample(2).index,0);assert_eq!(a.sample(4).elapsed,2);assert_eq!(a.sample(5).step,2);assert_eq!(a.sample(7),a.sample(0));
        assert_eq!(parse(json!({"animation":{"frames":[]}}),16,32).frames.len(),2);
    }
    #[test]fn row_major_rectangular_crop(){
        let a=parse(json!({"animation":{"width":2,"height":1,"frames":[3]}}),4,2);
        let image=RgbaImage::from_fn(4,2,|x,y|Rgba([x as u8,y as u8,0,255]));
        let crop=a.frame_image(&image,a.sample(0)).unwrap();assert_eq!(crop.dimensions(),(2,1));assert_eq!(crop.get_pixel(0,0).0,[2,1,0,255]);assert_eq!(crop.get_pixel(1,0).0,[3,1,0,255]);
    }
    #[test]fn interpolation_and_loop(){
        let a=parse(json!({"animation":{"frametime":2,"interpolate":true}}),1,2);
        let image=RgbaImage::from_fn(1,2,|_,y|if y==0{Rgba([0,100,0,255])}else{Rgba([200,0,0,127])});
        assert_eq!(a.frame_image(&image,a.sample(1)).unwrap().get_pixel(0,0).0,[100,50,0,191]);
        assert_eq!(a.frame_image(&image,a.sample(3)).unwrap().get_pixel(0,0).0,[100,50,0,191]);
    }
    #[test]fn invalid_dimensions_indices_and_duration(){
        for v in [json!({"width":0}),json!({"width":3}),json!({"frametime":0}),json!({"frames":[-1]}),json!({"frames":[4]}),json!({"frames":[{"index":0,"time":0}]}),json!({"interpolate":"true"})]{
            assert!(Animation::parse(&json!({"animation":v}),16,64).is_err());
        }
        assert!(Animation::parse(&json!({"animation":{"width":1,"height":1}}),128,128).is_err());
    }
    #[test]fn large_frame_is_bounded_and_mismatched_image_rejected(){
        let a=parse(json!({"animation":{"width":1024,"height":256}}),1024,256);
        assert_eq!(a.frame_image(&RgbaImage::new(1024,256),a.sample(0)).unwrap().dimensions(),(512,128));
        assert!(a.frame_image(&RgbaImage::new(1,1),a.sample(0)).is_err());
    }
}
