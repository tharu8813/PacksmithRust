//! Exact-pixel GUI texture reuse with bounded scene-owned storage.
//! No GL calls here: egui queues full or partial texture deltas.
use eframe::egui::{self,ColorImage,TextureHandle,TextureOptions};
use image::RgbaImage;
use std::collections::BTreeMap;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Delta{Keep,Replace,Patch{x:u32,y:u32,w:u32,h:u32}}
fn delta(old:&RgbaImage,new:&RgbaImage)->Delta{
    if old.dimensions()!=new.dimensions(){return Delta::Replace;}
    if old.as_raw()==new.as_raw(){return Delta::Keep;}
    let (w,h)=new.dimensions();
    let(mut left,mut top,mut right,mut bottom)=(w,h,0,0);
    for (i,(a,b)) in old.as_raw().chunks_exact(4).zip(new.as_raw().chunks_exact(4)).enumerate(){
        if a!=b{
            let x=i as u32%w;let y=i as u32/w;
            left=left.min(x);top=top.min(y);right=right.max(x+1);bottom=bottom.max(y+1);
        }
    }
    if right<=left||bottom<=top{Delta::Keep}else{Delta::Patch{x:left,y:top,w:right-left,h:bottom-top}}
}
#[derive(Default,Clone,Copy)]
pub(crate) struct UploadStats{pub(crate) reused:usize,pub(crate) patched:usize,pub(crate) allocated:usize,pub(crate) bytes:u64}
impl UploadStats{
    pub(crate) fn summary(self)->String{format!("텍스처 재사용 {} · 부분 갱신 {} · 신규 {} · 전송 요청 {} KiB",self.reused,self.patched,self.allocated,self.bytes.div_ceil(1024))}
}
struct Slot{pixels:RgbaImage,handle:TextureHandle}
pub(crate) struct Pool<K>{slots:BTreeMap<K,Slot>,stats:UploadStats}
impl<K> Default for Pool<K>{fn default()->Self{Self{slots:BTreeMap::new(),stats:UploadStats::default()}}}
fn color(im:&RgbaImage)->ColorImage{ColorImage::from_rgba_unmultiplied([im.width()as usize,im.height()as usize],im.as_raw())}
impl<K:Ord> Pool<K>{
    pub(crate) fn retain(&mut self,mut keep:impl FnMut(&K)->bool){self.slots.retain(|k,_|keep(k));}
    pub(crate) fn reset_stats(&mut self){self.stats=UploadStats::default();}
    pub(crate) fn stats(&self)->UploadStats{self.stats}
    pub(crate) fn put(&mut self,ctx:&egui::Context,key:K,label:&str,im:RgbaImage)->TextureHandle{
        if let Some(slot)=self.slots.get_mut(&key){
            match delta(&slot.pixels,&im){
                Delta::Keep=>{self.stats.reused+=1;return slot.handle.clone();},
                Delta::Patch{x,y,w,h}=>{
                    let patch=image::imageops::crop_imm(&im,x,y,w,h).to_image();
                    slot.handle.set_partial([x as usize,y as usize],color(&patch),TextureOptions::NEAREST);
                    slot.pixels=im;self.stats.patched+=1;self.stats.bytes+=w as u64*h as u64*4;
                    return slot.handle.clone();
                },
                Delta::Replace=>{},
            }
        }
        let handle=ctx.load_texture(label,color(&im),TextureOptions::NEAREST);
        self.stats.allocated+=1;self.stats.bytes+=im.as_raw().len()as u64;
        self.slots.insert(key,Slot{pixels:im,handle:handle.clone()});handle
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn exact_pixel_delta_bounds_and_alpha(){
        let a=RgbaImage::new(8,8);let mut b=a.clone();
        assert_eq!(delta(&a,&b),Delta::Keep);
        b.put_pixel(2,3,image::Rgba([0,0,0,1]));b.put_pixel(5,6,image::Rgba([9,0,0,0]));
        assert_eq!(delta(&a,&b),Delta::Patch{x:2,y:3,w:4,h:4});
        assert_eq!(delta(&a,&RgbaImage::new(4,4)),Delta::Replace);
    }
    #[test]fn egui_texture_ids_and_transfer_counts(){
        let ctx=egui::Context::default();let mut p=Pool::<u32>::default();
        let im=RgbaImage::new(8,8);let a=p.put(&ctx,1,"a",im.clone());
        let same=p.put(&ctx,1,"a",im.clone());assert_eq!(a.id(),same.id());assert_eq!(p.stats().reused,1);
        let mut edit=im;edit.put_pixel(2,3,image::Rgba([1,2,3,255]));
        let changed=p.put(&ctx,1,"a",edit);assert_eq!(a.id(),changed.id());assert_eq!(p.stats().patched,1);assert_eq!(p.stats().bytes,8*8*4+4);
        let resized=p.put(&ctx,1,"a",RgbaImage::new(4,4));assert_ne!(a.id(),resized.id());assert_eq!(p.stats().allocated,2);
        p.retain(|_|false);assert!(p.slots.is_empty());p.reset_stats();assert_eq!(p.stats().bytes,0);
    }
}
