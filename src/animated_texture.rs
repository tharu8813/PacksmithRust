//! Animated preview textures, independent of mesh geometry.
use crate::{animation::{self,Animation,Sample},core::Project,item_tint};
use anyhow::{Context,Result};
use image::RgbaImage;
use serde_json::Value;
use std::{collections::BTreeMap,sync::atomic::AtomicBool,time::Instant};

/// Synthetic tinted keys retain their original source and RGB. Generated sprites
/// have different geometry and cannot safely reuse the cuboid animation path.
fn source(name:&str)->Option<(&str,Option<[u8;3]>)>{
    if let Some(t)=name.strip_prefix("tint-preview:"){
        let (rgb,path)=t.split_once(':')?;
        if !path.starts_with("assets/")||!path.ends_with(".png"){return None;}
        Some((path,Some(item_tint::hex(rgb)?)))
    }else if name.starts_with("assets/")&&name.ends_with(".png"){Some((name,None))}else{None}
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
struct Signature{index:u32,next:u32,elapsed:u32,duration:u32}
fn signature(a:&Animation,s:Sample)->Signature{
    if a.interpolate&&s.index!=s.next&&s.elapsed>0{
        Signature{index:s.index,next:s.next,elapsed:s.elapsed,duration:s.duration}
    }else{Signature{index:s.index,next:s.index,elapsed:0,duration:1}}
}
pub struct Sprite{
    sheet:RgbaImage,animation:Animation,tint:Option<[u8;3]>,last:Option<Signature>,disabled:bool,
}
impl Sprite{
    pub fn bytes(&self)->usize{self.sheet.as_raw().len()}
    pub(crate) fn animation(&self)->&Animation{&self.animation}
    pub fn disable(&mut self){self.disabled=true;}
    pub fn frame(&mut self,tick:u64,cancel:&AtomicBool)->Result<Option<RgbaImage>>{
        if self.disabled{return Ok(None);}
        let sample=self.animation.sample(tick);
        let sig=signature(&self.animation,sample);
        if self.last==Some(sig){return Ok(None);}
        let mut frame=self.animation.frame_image(&self.sheet,sample)?;
        if let Some(rgb)=self.tint{item_tint::multiply(&mut frame,rgb,cancel)?;}
        self.last=Some(sig);Ok(Some(frame))
    }
}
pub fn prepare(project:&Project,name:&str,overlays:&BTreeMap<String,RgbaImage>,metadata:&BTreeMap<String,Value>,cancel:&AtomicBool)->Result<Option<Sprite>>{
    let Some((path,tint))=source(name)else{return Ok(None);};
    let sidecar=format!("{path}.mcmeta");
    let owned;
    let meta=if let Some(v)=metadata.get(&sidecar){v}else{
        owned=animation::load(project,&sidecar)?;
        let Some(v)=owned.as_ref()else{return Ok(None);};v
    };
    if meta.get("animation").is_none()&&meta.is_object(){return Ok(None);}
    if cancel.load(std::sync::atomic::Ordering::Relaxed){anyhow::bail!("Cancelled");}
    let sheet=if let Some(image)=overlays.get(path){image.clone()}else{
        let path=project.local(path).context("Animated source texture unavailable locally")?;
        crate::generated_item::read_png(&path)?
    };
    let Some(animation)=Animation::parse(meta,sheet.width(),sheet.height())?else{return Ok(None);};
    Ok(Some(Sprite{sheet,animation,tint,last:None,disabled:false}))
}
pub struct Clock{playing:bool,base:u64,start:Option<Instant>}
impl Default for Clock{fn default()->Self{Self{playing:true,base:0,start:None}}}
impl Clock{
    pub fn playing(&self)->bool{self.playing}
    pub fn tick(&mut self)->u64{
        if self.playing{
            let start=*self.start.get_or_insert_with(Instant::now);
            self.base.saturating_add((start.elapsed().as_millis()/50).min(u64::MAX as u128)as u64)
        }else{self.base}
    }
    pub fn toggle(&mut self){
        self.base=self.tick();self.playing=!self.playing;
        self.start=if self.playing{Some(Instant::now())}else{None};
    }
    pub fn reset(&mut self){self.base=0;self.start=None;}
    pub fn step(&mut self){if !self.playing{self.base=self.base.saturating_add(1);}}
}
#[cfg(test)]
mod tests{
    use super::*;use serde_json::json;use image::Rgba;
    fn sprite(interpolate:bool,tint:Option<[u8;3]>)->Sprite{
        let sheet=RgbaImage::from_fn(1,2,|_,y|if y==0{Rgba([200,100,50,255])}else{Rgba([0,200,100,127])});
        let animation=Animation::parse(&json!({"animation":{"frametime":2,"interpolate":interpolate}}),1,2).unwrap().unwrap();
        Sprite{sheet,animation,tint,last:None,disabled:false}
    }
    #[test]fn static_intervals_do_not_reupload(){
        let mut s=sprite(false,None);let c=AtomicBool::new(false);
        assert!(s.frame(0,&c).unwrap().is_some());assert!(s.frame(1,&c).unwrap().is_none());
        assert_eq!(s.frame(2,&c).unwrap().unwrap().get_pixel(0,0).0,[0,200,100,127]);
        assert!(s.frame(3,&c).unwrap().is_none());assert!(s.frame(4,&c).unwrap().is_some());
    }
    #[test]fn interpolation_and_tint_preserve_alpha(){
        let mut s=sprite(true,Some([128,255,0]));let c=AtomicBool::new(false);
        assert_eq!(s.frame(0,&c).unwrap().unwrap().get_pixel(0,0).0,[100,100,0,255]);
        assert_eq!(s.frame(1,&c).unwrap().unwrap().get_pixel(0,0).0,[50,150,0,191]);
        assert!(s.frame(1,&c).unwrap().is_none());
        assert_eq!(s.sheet.get_pixel(0,0).0,[200,100,50,255]);
    }
    #[test]fn tinted_keys_resolve_original_and_generated_excluded(){
        assert_eq!(source("assets/minecraft/textures/block/water.png"),Some(("assets/minecraft/textures/block/water.png",None)));
        assert_eq!(source("tint-preview:FF0080:assets/minecraft/textures/block/water.png"),Some(("assets/minecraft/textures/block/water.png",Some([255,0,128]))));
        assert!(source("generated-preview:assets/minecraft/models/item/a.json").is_none());
        assert!(source("tint-preview:wrong:assets/a.png").is_none());
    }
    #[test]fn signature_distinguishes_different_frame_durations(){
        let s=sprite(true,None);
        let a=Sample{step:0,index:0,next:1,elapsed:1,duration:2};
        let b=Sample{duration:3,..a};
        assert_ne!(signature(&s.animation,a),signature(&s.animation,b));
    }
    #[test]fn paused_clock_steps_and_resets(){
        let mut c=Clock{playing:false,base:0,start:None};c.step();assert_eq!(c.tick(),1);c.step();assert_eq!(c.tick(),2);c.reset();assert_eq!(c.tick(),0);
    }
}
