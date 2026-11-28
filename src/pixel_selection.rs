//! Bounded rectangle selections and project-session clipboard.
use super::{Pixel,Tool,pixel_move_preview::MovePreview};
use eframe::egui::{self,Color32,Rect,Response,Stroke,StrokeKind,Ui,Vec2};
use image::{Rgba,RgbaImage};
const MAX_CLIP_BYTES:usize=16*1024*1024;
type Point=(u32,u32);
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(super) struct Region{pub x:u32,pub y:u32,pub w:u32,pub h:u32}
impl Region{
    fn between(a:Point,b:Point)->Self{Self{x:a.0.min(b.0),y:a.1.min(b.1),w:a.0.abs_diff(b.0)+1,h:a.1.abs_diff(b.1)+1}}
    pub(super) fn fits(self,d:(u32,u32))->bool{self.w>0&&self.h>0&&self.x.checked_add(self.w).is_some_and(|n|n<=d.0)&&self.y.checked_add(self.h).is_some_and(|n|n<=d.1)}
    pub(super) fn contains(self,x:u32,y:u32)->bool{x>=self.x&&y>=self.y&&x-self.x<self.w&&y-self.y<self.h}
    fn bounded_move(self,dx:i64,dy:i64,d:(u32,u32))->Self{
        Self{x:(self.x as i64+dx).clamp(0,d.0.saturating_sub(self.w)as i64)as u32,
             y:(self.y as i64+dy).clamp(0,d.1.saturating_sub(self.h)as i64)as u32,..self}
    }
    fn buffered(self)->bool{self.w as u64*self.h as u64*4<=MAX_CLIP_BYTES as u64}
    pub(super) fn crop(self,image:&RgbaImage)->Option<RgbaImage>{
        if !self.fits(image.dimensions())||!self.buffered(){return None;}
        Some(image::imageops::crop_imm(image,self.x,self.y,self.w,self.h).to_image())
    }
    pub(super) fn erase(self,image:&mut RgbaImage){
        if !self.fits(image.dimensions()){return;}
        for y in self.y..self.y+self.h{for x in self.x..self.x+self.w{image.put_pixel(x,y,Rgba([0;4]));}}
    }
    pub(super) fn write(self,image:&mut RgbaImage,source:&RgbaImage)->bool{
        if !self.fits(image.dimensions())||source.dimensions()!=(self.w,self.h){return false;}
        for (x,y,p) in source.enumerate_pixels(){image.put_pixel(self.x+x,self.y+y,*p);}
        true
    }
}
#[derive(Default)]
pub struct Clipboard{image:Option<RgbaImage>}
impl Clipboard{pub fn clear(&mut self){self.image=None;}}
#[derive(Clone,Copy)]
pub(super) enum Gesture{Select{start:Point},Move{start:Point,original:Region,active:usize,revision:u64}}
#[derive(Default)]
pub(super) struct Selection{
    pub(super) region:Option<Region>,pub(super) gesture:Option<Gesture>,pub(super) preview:Option<Region>,dx:i32,dy:i32,pub(super) move_preview:MovePreview,
}
impl Selection{
    pub(super) fn clear(&mut self){*self=Self::default();}
    pub(super) fn cancel_gesture(&mut self){self.gesture=None;self.preview=None;self.move_preview.clear();}
    pub(super) fn paint(&self,ui:&Ui,canvas:Rect,zoom:f32){
        let Some(q)=self.preview.or(self.region)else{return;};
        let rect=Rect::from_min_size(canvas.min+Vec2::new(q.x as f32,q.y as f32)*zoom,Vec2::new(q.w as f32,q.h as f32)*zoom);
        let painter=ui.painter_at(canvas);
        if self.move_texture().is_none(){painter.rect_filled(rect,0.,Color32::from_rgba_unmultiplied(72,163,255,30));}
        painter.rect_stroke(rect,0.,Stroke::new(2f32,Color32::from_rgb(100,190,255)),StrokeKind::Inside);
    }
}
impl Pixel{
    pub(super) fn selection_copy(&self,clipboard:&mut Clipboard)->bool{
        let Some(q)=self.selection.region else{return false;};
        let Some(image)=q.crop(&self.stack.layers[self.stack.active].pixels)else{return false;};
        clipboard.image=Some(image);true
    }
    pub(super) fn selection_erase(&mut self)->bool{
        if !self.stack.editable(){return false;}
        let Some(q)=self.selection.region.filter(|q|q.fits(self.stack.dims()))else{return false;};
        self.snapshot();q.erase(self.stack.active_mut());self.last=None;true
    }
    pub(super) fn selection_paste(&mut self,clipboard:&Clipboard)->bool{
        if !self.stack.editable(){return false;}
        let Some(image)=clipboard.image.as_ref()else{return false;};
        let (w,h)=image.dimensions();let dims=self.stack.dims();
        if w>dims.0||h>dims.1{return false;}
        let (x,y)=self.selection.region.map_or((0,0),|q|(q.x,q.y));
        let q=Region{x:x.min(dims.0-w),y:y.min(dims.1-h),w,h};
        self.snapshot();q.write(self.stack.active_mut(),image);self.selection.region=Some(q);self.last=None;true
    }
    pub(super) fn selection_move(&mut self,target:Region)->bool{
        if !self.stack.editable(){return false;}
        let Some(q)=self.selection.region else{return false;};
        if q==target||!target.fits(self.stack.dims())||(q.w,q.h)!=(target.w,target.h){return false;}
        let Some(image)=q.crop(&self.stack.layers[self.stack.active].pixels)else{return false;};
        self.snapshot();let active=self.stack.active_mut();q.erase(active);target.write(active,&image);
        self.selection.region=Some(target);self.last=None;true
    }
    fn selection_transform(&mut self,op:u8)->bool{
        if !self.stack.editable(){return false;}
        let Some(q)=self.selection.region else{return false;};
        let Some(image)=q.crop(&self.stack.layers[self.stack.active].pixels)else{return false;};
        let image=match op{0=>image::imageops::flip_horizontal(&image),1=>image::imageops::flip_vertical(&image),_=>image::imageops::rotate90(&image)};
        let target=Region{w:image.width(),h:image.height(),..q};
        if !target.fits(self.stack.dims()){return false;}
        self.snapshot();let active=self.stack.active_mut();q.erase(active);target.write(active,&image);
        self.selection.region=Some(target);self.last=None;true
    }
    pub(super) fn selection_ui(&mut self,ui:&mut Ui,clipboard:&mut Clipboard)->bool{
        let dims=self.stack.dims();
        if self.selection.region.is_some_and(|q|!q.fits(dims)){self.selection.clear();}
        let mut op=0;
        let q=self.selection.region;
        let editable=self.stack.editable();
        let buffered=q.is_some_and(Region::buffered);
        ui.horizontal_wrapped(|ui|{
            if ui.button("전체 선택").clicked(){self.selection.region=Some(Region{x:0,y:0,w:dims.0,h:dims.1});self.selection.cancel_gesture();}
            if ui.add_enabled(q.is_some(),egui::Button::new("선택 해제")).clicked(){self.selection.clear();}
            if ui.add_enabled(buffered,egui::Button::new("복사")).clicked(){op=1;}
            if ui.add_enabled(buffered&&editable,egui::Button::new("잘라내기")).clicked(){op=2;}
            let can_paste=clipboard.image.as_ref().is_some_and(|i|i.width()<=dims.0&&i.height()<=dims.1);
            if ui.add_enabled(can_paste&&editable,egui::Button::new("붙여넣기")).clicked(){op=3;}
            if ui.add_enabled(q.is_some()&&editable,egui::Button::new("영역 지우기")).clicked(){op=4;}
        });
        if let Some(q)=q{
            ui.weak(format!("선택: X {} Y {} · {} × {} px",q.x,q.y,q.w,q.h));
            ui.horizontal_wrapped(|ui|{
                for (id,label) in [(5,"좌우 반전"),(6,"상하 반전"),(7,"90° 회전")]{
                    let fits=id!=7||Region{w:q.h,h:q.w,..q}.fits(dims);
                    if ui.add_enabled(buffered&&editable&&fits,egui::Button::new(label)).clicked(){op=id;}
                }
                ui.label("이동량 X/Y");
                ui.add(egui::DragValue::new(&mut self.selection.dx).range(-4096..=4096));
                ui.add(egui::DragValue::new(&mut self.selection.dy).range(-4096..=4096));
                if ui.add_enabled(buffered&&editable,egui::Button::new("이동 적용")).clicked(){op=8;}
            });
            if !buffered{ui.weak("복사/이동/변형은 16 MiB 이내 영역만 지원합니다.");}
        }
        if self.tool==Tool::Move&&q.is_some(){ui.weak("드래그 중 합성 결과 미리보기 · 놓으면 적용 · Esc 취소");}
        if q.is_some()||clipboard.image.is_some(){ui.weak("활성 레이어 기준 · 붙여넣기/이동은 투명 픽셀까지 대상 영역을 교체합니다.");}
        if op!=0{self.selection.cancel_gesture();}
        match op{
            1=>{self.selection_copy(clipboard);false},
            2=>self.selection_copy(clipboard)&&self.selection_erase(),
            3=>self.selection_paste(clipboard),
            4=>self.selection_erase(),
            5..=7=>self.selection_transform((op-5)as u8),
            8=>{let Some(q)=self.selection.region else{return false;};let dest=q.bounded_move(self.selection.dx as i64,self.selection.dy as i64,dims);self.selection_move(dest)},
            _=>false
        }
    }
    pub(super) fn selection_canvas(&mut self,ui:&Ui,rect:Rect,r:&Response)->bool{
        let dims=self.stack.dims();
        let pos=r.interact_pointer_pos().or_else(||ui.input(|i|i.pointer.interact_pos()));
        let point=pos.map(|p|(((p.x-rect.left())/self.zoom).floor().clamp(0.,(dims.0-1)as f32)as u32,
                               ((p.y-rect.top())/self.zoom).floor().clamp(0.,(dims.1-1)as f32)as u32));
        let down=r.is_pointer_button_down_on()&&ui.input(|i|i.pointer.primary_down());
        if !ui.is_enabled()||ui.input(|i|i.key_pressed(egui::Key::Escape)){self.selection.cancel_gesture();return false;}
        if self.selection.gesture.is_none()&&(r.drag_started_by(egui::PointerButton::Primary)||r.clicked_by(egui::PointerButton::Primary)||down&&ui.input(|i|i.pointer.primary_pressed())){
            if let Some(p)=pos.filter(|p|rect.contains(*p)).and(point){
                let p=ui.input(|i|i.pointer.press_origin()).filter(|p|rect.contains(*p)).map(|p|(((p.x-rect.left())/self.zoom).floor().clamp(0.,(dims.0-1)as f32)as u32,((p.y-rect.top())/self.zoom).floor().clamp(0.,(dims.1-1)as f32)as u32)).unwrap_or(p);
                match self.tool{
                    Tool::Select=>{self.selection.gesture=Some(Gesture::Select{start:p});self.selection.preview=Some(Region::between(p,p));},
                    Tool::Move if self.stack.editable()=>{
                        if let Some(q)=self.selection.region.filter(|q|q.contains(p.0,p.1)&&q.buffered()){
                            self.selection.gesture=Some(Gesture::Move{start:p,original:q,active:self.stack.active,revision:self.stack.revision});self.selection.preview=Some(q);
                        }
                    },
                    _=>{}
                }
            }
        }
        let Some(gesture)=self.selection.gesture else{return false;};
        if let Gesture::Move{original,active,revision,..}=gesture{
            if !self.stack.editable()||self.selection.region!=Some(original)||self.stack.active!=active||self.stack.revision!=revision{self.selection.cancel_gesture();return false;}
        }
        if let Some(p)=point{
            self.selection.preview=Some(match gesture{
                Gesture::Select{start}=>Region::between(start,p),
                Gesture::Move{start,original,..}=>original.bounded_move(p.0 as i64-start.0 as i64,p.1 as i64-start.1 as i64,dims),
            });
        }
        if r.drag_stopped_by(egui::PointerButton::Primary)||r.clicked_by(egui::PointerButton::Primary){
            let target=self.selection.preview;self.selection.cancel_gesture();
            if let Some(target)=target{
                return match gesture{Gesture::Select{..}=>{self.selection.region=Some(target);false},Gesture::Move{..}=>self.selection_move(target)};
            }
        }else if !down&&!ui.input(|i|i.pointer.primary_down()){
            // If the tab was hidden or pointer capture lost, do not commit a stale gesture.
            self.selection.cancel_gesture();
        }
        false
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn fixture()->Pixel{Pixel::new(RgbaImage::from_fn(4,3,|x,y|Rgba([x as u8,y as u8,100,255])))}
    #[test]fn reversed_rectangle_and_bounded_move(){
        let q=Region::between((3,2),(1,0));assert_eq!(q,Region{x:1,y:0,w:3,h:3});
        assert!(q.contains(3,2));assert!(!q.contains(0,1));
        assert_eq!(q.bounded_move(-100,100,(4,3)),Region{x:0,y:0,..q});
        assert!(!Region{x:u32::MAX,y:0,w:2,h:1}.fits((4,3)));
    }
    #[test]fn overlapping_move_uses_original_pixels_and_undo(){
        let mut p=fixture();let old=p.image.clone();
        let q=Region::between((0,0),(1,0));p.selection.region=Some(q);
        assert!(p.selection_move(Region{x:1,..q}));p.changed();
        assert_eq!(p.image.get_pixel(0,0).0,[0;4]);assert_eq!(p.image.get_pixel(1,0),old.get_pixel(0,0));assert_eq!(p.image.get_pixel(2,0),old.get_pixel(1,0));
        assert!(p.restore(false));assert_eq!(p.image,old);assert!(p.selection.region.is_none());
    }
    #[test]fn clipboard_cross_document_and_transparent_replacement(){
        let mut p=fixture();p.stack.active_mut().put_pixel(1,0,Rgba([9,8,7,0]));
        p.selection.region=Some(Region::between((0,0),(1,0)));let mut c=Clipboard::default();assert!(p.selection_copy(&mut c));
        let mut dest=fixture();dest.selection.region=Some(Region::between((3,2),(3,2)));assert!(dest.selection_paste(&c));dest.changed();
        assert_eq!(dest.selection.region,Some(Region{x:2,y:2,w:2,h:1}));assert_eq!(dest.image.get_pixel(3,2).0,[9,8,7,0]);
        c.clear();assert!(!dest.selection_paste(&c));
    }
    #[test]fn locked_hidden_and_oversize_operations_are_safe(){
        let mut p=fixture();p.selection.region=Some(Region::between((0,0),(1,0)));
        p.stack.layers[0].locked=true;let mut c=Clipboard::default();assert!(p.selection_copy(&mut c));assert!(!p.selection_erase());assert!(!p.selection_paste(&c));assert!(!p.selection_transform(0));
        p.stack.layers[0].locked=false;p.stack.layers[0].visible=false;assert!(!p.selection_erase());
        assert!(!Region{x:0,y:0,w:4096,h:4096}.buffered());
    }
    #[test]fn rotation_and_out_of_bounds_rejection(){
        let mut p=fixture();let q=Region::between((0,0),(1,0));p.selection.region=Some(q);assert!(p.selection_transform(2));p.changed();
        assert_eq!(p.selection.region,Some(Region{x:0,y:0,w:1,h:2}));assert_eq!(p.image.get_pixel(0,1).0,[1,0,100,255]);assert_eq!(p.image.get_pixel(1,0).0,[0;4]);
        p.selection.region=Some(Region::between((2,2),(3,2)));let old=p.stack.active_mut().clone();assert!(!p.selection_transform(2));assert_eq!(*p.stack.active_mut(),old);
    }
    #[test]fn brush_and_fill_are_clipped_to_selection(){
        let mut p=Pixel::new(RgbaImage::from_pixel(4,4,Rgba([0,0,0,255])));p.color=[255,0,0,255];p.brush=3;
        p.selection.region=Some(Region{x:1,y:1,w:2,h:2});p.mark(1,1);p.changed();
        assert_eq!(p.image.get_pixel(0,0).0,[0,0,0,255]);assert_eq!(p.image.get_pixel(1,1).0,[255,0,0,255]);
        p.color=[0,255,0,255];p.fill(2,2);p.changed();assert_eq!(p.image.get_pixel(3,3).0,[0,0,0,255]);assert_eq!(p.image.get_pixel(2,2).0,[0,255,0,255]);
    }
}
