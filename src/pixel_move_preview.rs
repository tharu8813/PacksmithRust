//! Non-mutating, exact layer composition for bounded selection moves.
use super::{Pixel,Stack,Tool,pixel_selection::{Gesture,Region,Selection}};
use eframe::egui::{ColorImage,TextureHandle,TextureOptions,Ui};
use image::RgbaImage;
const MAX_PIXELS:u64=1024*1024;
const MAX_LAYER_PIXELS:u64=4*1024*1024;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Key{active:usize,revision:u64,original:Region,target:Region}
#[derive(Default)]
pub(super) struct MovePreview{
    key:Option<Key>,texture:Option<TextureHandle>,limited:bool,
}
impl MovePreview{
    pub(super) fn clear(&mut self){*self=Self::default();}
}
impl Selection{
    pub(super) fn move_texture(&self)->Option<&TextureHandle>{self.move_preview.texture.as_ref().filter(|_|!self.move_preview.limited)}
    pub(super) fn preview_limited(&self)->bool{self.move_preview.limited}
}
fn within_budget(stack:&Stack)->bool{
    let(w,h)=stack.dims();let pixels=w as u64*h as u64;
    pixels>0&&pixels<=MAX_PIXELS&&pixels.saturating_mul(stack.layers.len()as u64)<=MAX_LAYER_PIXELS
}
fn preview(stack:&Stack,key:Key)->Option<RgbaImage>{
    if !within_budget(stack)||!stack.editable()||stack.active!=key.active||stack.revision!=key.revision{return None;}
    let dims=stack.dims();
    if !key.original.fits(dims)||!key.target.fits(dims)||(key.original.w,key.original.h)!=(key.target.w,key.target.h){return None;}
    if key.original==key.target{return Some(stack.composite());}
    // Shared Arc snapshots: only the selected layer is copied on mutation.
    // Identical erase/replace rules and compositing as the actual move.
    let pixels=key.original.crop(&stack.layers[key.active].pixels)?;
    let mut draft=stack.clone();let image=draft.active_mut();
    key.original.erase(image);
    if !key.target.write(image,&pixels){return None;}
    Some(draft.composite())
}
impl Pixel{
    pub(super) fn update_move_preview(&mut self,ui:&Ui){
        let key=match (self.tool,self.selection.gesture,self.selection.preview){
            (Tool::Move,Some(Gesture::Move{original,active,revision,..}),Some(target))
                if original!=target&&self.selection.region==Some(original)&&self.stack.editable()&&self.stack.active==active&&self.stack.revision==revision
                =>Some(Key{active,revision,original,target}),
            _=>None
        };
        let Some(key)=key else{self.selection.move_preview.clear();return;};
        let state=&mut self.selection.move_preview;
        if state.key==Some(key){return;}
        state.key=Some(key);
        if let Some(image)=preview(&self.stack,key){
            let ci=ColorImage::from_rgba_unmultiplied([image.width()as usize,image.height()as usize],image.as_raw());
            if let Some(t)=&mut state.texture{t.set(ci,TextureOptions::NEAREST);}
            else{state.texture=Some(ui.ctx().load_texture("pixel-move-preview",ci,TextureOptions::NEAREST));}
            state.limited=false;
        }else{
            state.texture=None;state.limited=true;
        }
    }
}
#[cfg(test)]
mod tests{
    use super::*;use crate::pixel::Layer;use image::Rgba;
    fn fixture()->Pixel{
        let mut p=Pixel::new(RgbaImage::from_pixel(5,3,Rgba([90,110,130,255])));
        let mut layer=Layer::new("active".into(),RgbaImage::from_fn(5,3,|x,y|Rgba([x as u8*40,y as u8*60,240,if x==1{0}else{128}])));
        layer.opacity=170;p.stack.layers.push(layer);p.stack.active=1;
        p.stack.layers.push(Layer::new("upper".into(),RgbaImage::from_fn(5,3,|x,_|Rgba([255,0,0,if x==3{130}else{0}]))));
        p.changed();p
    }
    fn key(p:&Pixel,original:Region,target:Region)->Key{Key{active:p.stack.active,revision:p.stack.revision,original,target}}
    #[test]fn preview_matches_committed_overlap_and_alpha(){
        let mut p=fixture();let original=Region{x:0,y:0,w:3,h:2};let target=Region{x:1,y:1,..original};
        let k=key(&p,original,target);
        let before=p.image.clone();let raw=p.stack.layers[1].pixels.clone();
        let shown=preview(&p.stack,k).unwrap();
        assert_eq!(p.image,before);assert_eq!(p.stack.layers[1].pixels,raw);assert!(p.undo.is_empty());assert!(!p.layer_dirty());
        p.selection.region=Some(original);assert!(p.selection_move(target));p.changed();assert_eq!(shown,p.image);
        assert!(p.restore(false));assert_eq!(p.image,before);
    }
    #[test]fn revealed_lower_layer_and_transparent_destination(){
        let mut p=Pixel::new(RgbaImage::from_pixel(4,1,Rgba([7,8,9,255])));
        p.stack.layers.push(Layer::new("top".into(),RgbaImage::from_fn(4,1,|x,_|if x==0{Rgba([255,0,0,255])}else if x==1{Rgba([23,24,25,0])}else{Rgba([0,0,255,255])})));
        p.stack.active=1;
        let q=Region{x:0,y:0,w:2,h:1};let dest=Region{x:2,..q};
        let im=preview(&p.stack,key(&p,q,dest)).unwrap();
        assert_eq!(im.get_pixel(0,0).0,[7,8,9,255]);assert_eq!(im.get_pixel(2,0).0,[255,0,0,255]);assert_eq!(im.get_pixel(3,0).0,[7,8,9,255]);
    }
    #[test]fn invalid_or_stale_preview_rejected(){
        let mut p=fixture();let q=Region{x:0,y:0,w:2,h:1};let k=key(&p,q,Region{x:1,..q});
        assert!(preview(&p.stack,Key{target:Region{x:5,..q},..k}).is_none());
        assert!(preview(&p.stack,Key{target:Region{w:1,..q},..k}).is_none());
        p.stack.layers[1].locked=true;assert!(preview(&p.stack,k).is_none());p.stack.layers[1].locked=false;
        p.snapshot();assert!(preview(&p.stack,k).is_none());
    }
    #[test]fn budget_falls_back_without_allocating_preview(){
        let mut s=Stack::new(RgbaImage::new(1024,1024));
        assert!(within_budget(&s));
        for _ in 0..4{s.layers.push(s.layers[0].clone());}
        assert!(!within_budget(&s));
        let q=Region{x:0,y:0,w:1,h:1};
        assert!(preview(&s,Key{active:0,revision:0,original:q,target:Region{x:1,..q}}).is_none());
        assert!(!within_budget(&Stack::new(RgbaImage::new(1025,1024))));
    }
    #[test]fn cancel_clears_cached_preview_without_edit(){
        let mut p=fixture();let q=Region{x:0,y:0,w:1,h:1};
        p.selection.region=Some(q);p.selection.gesture=Some(Gesture::Move{start:(0,0),original:q,active:1,revision:0});
        p.selection.preview=Some(Region{x:1,..q});p.selection.move_preview.limited=true;
        let before=p.image.clone();p.selection.cancel_gesture();
        assert!(p.selection.gesture.is_none()&&p.selection.preview.is_none()&&!p.selection.preview_limited());
        assert_eq!(p.selection.region,Some(q));assert_eq!(p.image,before);assert!(!p.layer_dirty());
    }
}
