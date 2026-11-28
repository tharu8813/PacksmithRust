//! Pixel-aligned shape rasterization. Scanline spans bound preview and edit work.
use super::{Pixel,Tool,pixel_selection::Region};
use eframe::egui::{self,Color32,Rect,Response,Ui,Vec2};
use image::Rgba;
type Point=(u32,u32);
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Kind{Line,Rectangle,RectangleFilled,Ellipse,EllipseFilled}
fn kind(tool:Tool)->Option<Kind>{Some(match tool{
    Tool::Line=>Kind::Line,Tool::Rectangle=>Kind::Rectangle,Tool::RectangleFilled=>Kind::RectangleFilled,
    Tool::Ellipse=>Kind::Ellipse,Tool::EllipseFilled=>Kind::EllipseFilled,_=>return None
})}
pub(super) fn is_shape(tool:Tool)->bool{kind(tool).is_some()}
/// Inclusive pixel run in a single row.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Span{y:u32,x0:u32,x1:u32}
#[derive(Clone,Copy,PartialEq,Eq)]
pub(super) struct Gesture{kind:Kind,start:Point,end:Point,active:usize,revision:u64,color:[u8;4],clip:Option<Region>,width:u32}
fn bounds(a:Point,b:Point)->(u32,u32,u32,u32){(a.0.min(b.0),a.1.min(b.1),a.0.max(b.0),a.1.max(b.1))}
fn emit(out:&mut Vec<Span>,y:u32,x0:u32,x1:u32,dims:Point,clip:Option<Region>){
    if dims.0==0||y>=dims.1||x0>x1||x0>=dims.0{return;}
    let(mut l,mut r)=(x0,x1.min(dims.0-1));
    if let Some(q)=clip{
        if q.w==0||q.h==0||y<q.y||y-q.y>=q.h{return;}
        l=l.max(q.x);r=r.min(q.x.saturating_add(q.w-1));
    }
    if l<=r{out.push(Span{y,x0:l,x1:r});}
}
// A digital ellipse defined by pixel centers in its inclusive bounding box.
// Find each row's symmetric interval by binary search rather than scanning
// every pixel. i64 arithmetic is safe for the editor's 4096px dimensions.
fn ellipse_row(w:u32,h:u32,y:u32)->Option<(u32,u32)>{
    if w==0||h==0||y>=h{return None;}
    if w==1||h==1{return Some((0,w-1));}
    let(wi,hi)=(w as i64,h as i64);
    let dy=2*y as i64+1-hi;
    let inside=|x:u32|{let dx=2*x as i64+1-wi;dx*dx*hi*hi+dy*dy*wi*wi<=wi*wi*hi*hi};
    let mut l=0;let mut r=(w-1)/2;
    if !inside(r){return None;}
    while l<r{let mid=l+(r-l)/2;if inside(mid){r=mid;}else{l=mid+1;}}
    Some((l,w-1-l))
}
fn raster(k:Kind,a:Point,b:Point,dims:Point,clip:Option<Region>)->Vec<Span>{
    let mut out=Vec::new();
    if dims.0==0||dims.1==0||dims.0>4096||dims.1>4096||a.0>=dims.0||a.1>=dims.1||b.0>=dims.0||b.1>=dims.1{return out;}
    if k==Kind::Line{
        // Normalize direction for identical pixels if endpoints are reversed.
        let(a,b)=if a<=b{(a,b)}else{(b,a)};
        let(mut x,mut y)=(a.0 as i32,a.1 as i32);let(tx,ty)=(b.0 as i32,b.1 as i32);
        let dx=(tx-x).abs();let sx=if x<tx{1}else{-1};let dy=-(ty-y).abs();let sy=if y<ty{1}else{-1};let mut err=dx+dy;
        loop{
            emit(&mut out,y as u32,x as u32,x as u32,dims,clip);
            if(x,y)==(tx,ty){break;}let e=2*err;
            if e>=dy{err+=dy;x+=sx;}if e<=dx{err+=dx;y+=sy;}
        }
        return out;
    }
    let(x0,y0,x1,y1)=bounds(a,b);let(w,h)=(x1-x0+1,y1-y0+1);
    for y in 0..h{
        let row=y+y0;
        match k{
            Kind::RectangleFilled=>emit(&mut out,row,x0,x1,dims,clip),
            Kind::Rectangle=>{
                if y==0||y+1==h{emit(&mut out,row,x0,x1,dims,clip);}
                else{emit(&mut out,row,x0,x0,dims,clip);if w>1{emit(&mut out,row,x1,x1,dims,clip);}}
            },
            Kind::EllipseFilled|Kind::Ellipse=>{
                let Some((l,r))=ellipse_row(w,h,y)else{continue;};
                if k==Kind::EllipseFilled{emit(&mut out,row,x0+l,x0+r,dims,clip);continue;}
                // Boundary pixels are those with a missing four-connected
                // neighbor. Subtract the interval with all four neighbors.
                let prev=y.checked_sub(1).and_then(|n|ellipse_row(w,h,n));
                let next=ellipse_row(w,h,y+1);
                let interior=prev.zip(next).and_then(|((pl,pr),(nl,nr))|{
                    let a=(l+1).max(pl).max(nl);
                    let b=r.checked_sub(1)?.min(pr).min(nr);
                    (a<=b).then_some((a,b))
                });
                if let Some((il,ir))=interior{
                    emit(&mut out,row,x0+l,x0+il-1,dims,clip);
                    emit(&mut out,row,x0+ir+1,x0+r,dims,clip);
                }else{emit(&mut out,row,x0+l,x0+r,dims,clip);}
            },
            Kind::Line=>unreachable!()
        }
    }
    out
}
// Square pixel brush dilation for outline tools. Union overlapping spans
// before preview/commit so each covered pixel is written/painted only once.
fn thick_raster(k:Kind,a:Point,b:Point,dims:Point,clip:Option<Region>,width:u32)->Vec<Span>{
    let width=width.clamp(1,16);
    if width==1||matches!(k,Kind::RectangleFilled|Kind::EllipseFilled){return raster(k,a,b,dims,clip);}
    let raw=raster(k,a,b,dims,None);
    let lo=(width as i64-1)/2;let hi=width as i64-1-lo;
    let mut out=Vec::new();
    for s in raw{
        let y0=(s.y as i64-lo).max(0)as u32;
        let y1=(s.y as i64+hi).min(dims.1.saturating_sub(1)as i64)as u32;
        let x0=(s.x0 as i64-lo).max(0)as u32;
        let x1=(s.x1 as i64+hi).min(dims.0.saturating_sub(1)as i64)as u32;
        for y in y0..=y1{emit(&mut out,y,x0,x1,dims,clip);}
    }
    out.sort_unstable_by_key(|s|(s.y,s.x0,s.x1));
    let mut merged:Vec<Span>=Vec::new();
    for s in out{
        if let Some(last)=merged.last_mut(){
            if last.y==s.y&&s.x0<=last.x1+1{last.x1=last.x1.max(s.x1);continue;}
        }
        merged.push(s);
    }
    merged
}
fn constrained(k:Kind,a:Point,b:Point,d:Point)->Point{
    let dx=b.0 as i64-a.0 as i64;let dy=b.1 as i64-a.1 as i64;
    let (x,y)=(dx.abs(),dy.abs());
    if k==Kind::Line{
        if y*1000<=x*414{return (b.0,a.1);}
        if x*1000<=y*414{return (a.0,b.1);}
    }
    let sx=if dx<0||dx==0&&a.0+1==d.0{-1}else{1};
    let sy=if dy<0||dy==0&&a.1+1==d.1{-1}else{1};
    let room_x=if sx<0{a.0}else{d.0-1-a.0}as i64;
    let room_y=if sy<0{a.1}else{d.1-1-a.1}as i64;
    let n=x.max(y).min(room_x).min(room_y);
    ((a.0 as i64+sx*n)as u32,(a.1 as i64+sy*n)as u32)
}
impl Pixel{
    pub(super) fn shape_toolbar(&mut self,ui:&mut Ui){
        ui.horizontal_wrapped(|ui|{
            for (tool,label) in [(Tool::Line,"직선"),(Tool::Rectangle,"사각형"),(Tool::RectangleFilled,"채운 사각형"),(Tool::Ellipse,"타원"),(Tool::EllipseFilled,"채운 타원")]{
                if ui.selectable_value(&mut self.tool,tool,label).changed(){
                    self.shape=None;self.last=None;self.selection.cancel_gesture();
                }
            }
            if is_shape(self.tool){
                if matches!(self.tool,Tool::Line|Tool::Rectangle|Tool::Ellipse){
                    ui.add(egui::Slider::new(&mut self.outline_width,1..=16).text("윤곽 두께"));
                }
                ui.weak("Shift 비율/각도 고정 · 드래그 후 적용 · Esc 취소");
            }
        });
    }
    fn shape_commit(&mut self,g:Gesture)->bool{
        if !self.stack.editable()||g.active!=self.stack.active||g.revision!=self.stack.revision||g.clip!=self.selection.region{return false;}
        let spans=thick_raster(g.kind,g.start,g.end,self.stack.dims(),g.clip,g.width);
        let color=Rgba(g.color);
        let image=&self.stack.layers[self.stack.active].pixels;
        if !spans.iter().any(|s|(s.x0..=s.x1).any(|x|*image.get_pixel(x,s.y)!=color)){return false;}
        self.snapshot();
        let image=self.stack.active_mut();
        for s in spans{for x in s.x0..=s.x1{image.put_pixel(x,s.y,color);}}
        true
    }
    pub(super) fn shape_canvas(&mut self,ui:&Ui,rect:Rect,r:&Response)->bool{
        let Some(k)=kind(self.tool)else{self.shape=None;return false;};
        if !self.stack.editable()||ui.input(|i|i.key_pressed(egui::Key::Escape)){self.shape=None;return false;}
        let dims=self.stack.dims();
        let pointer=r.interact_pointer_pos().or_else(||ui.input(|i|i.pointer.interact_pos()));
        let point=pointer.map(|p|(((p.x-rect.left())/self.zoom).floor().clamp(0.,(dims.0-1)as f32)as u32,
            ((p.y-rect.top())/self.zoom).floor().clamp(0.,(dims.1-1)as f32)as u32));
        if self.shape.is_none()&&(r.drag_started_by(egui::PointerButton::Primary)||r.clicked_by(egui::PointerButton::Primary)||r.is_pointer_button_down_on()&&ui.input(|i|i.pointer.primary_pressed())){
            if let Some(p)=pointer.filter(|p|rect.contains(*p)).and(point){
                // On a delayed drag-start use the actual press origin when available.
                let start=ui.input(|i|i.pointer.press_origin()).filter(|p|rect.contains(*p)).map(|p|(
                    ((p.x-rect.left())/self.zoom).floor().clamp(0.,(dims.0-1)as f32)as u32,
                    ((p.y-rect.top())/self.zoom).floor().clamp(0.,(dims.1-1)as f32)as u32)).unwrap_or(p);
                self.shape=Some(Gesture{kind:k,start,end:p,active:self.stack.active,revision:self.stack.revision,color:self.color,clip:self.selection.region,width:self.outline_width});
            }
        }
        let Some(mut g)=self.shape else{return false;};
        if g.kind!=k||g.active!=self.stack.active||g.revision!=self.stack.revision||g.clip!=self.selection.region{
            self.shape=None;return false;
        }
        if let Some(p)=point{g.end=if ui.input(|i|i.modifiers.shift){constrained(k,g.start,p,dims)}else{p};}
        if r.drag_stopped_by(egui::PointerButton::Primary)||r.clicked_by(egui::PointerButton::Primary){
            self.shape=None;return self.shape_commit(g);
        }
        if !ui.input(|i|i.pointer.primary_down()){self.shape=None;return false;}
        self.shape=Some(g);
        // Same raster as commit. A tinted overlay is a geometry preview,
        // not an exact composite of all other layers and opacity settings.
        let painter=ui.painter_at(rect);let color=Color32::from_rgba_unmultiplied(g.color[0],g.color[1],g.color[2],g.color[3].max(72).min(200));
        for s in thick_raster(g.kind,g.start,g.end,dims,g.clip,g.width){
            let run=Rect::from_min_size(rect.min+Vec2::new(s.x0 as f32,s.y as f32)*self.zoom,Vec2::new((s.x1-s.x0+1)as f32,1.)*self.zoom);
            if run.intersects(ui.clip_rect()){painter.rect_filled(run,0.,color);}
        }
        false
    }
}
#[cfg(test)]
mod tests{
    use super::*;use image::RgbaImage;use std::collections::BTreeSet;
    fn pixels(k:Kind,a:Point,b:Point,d:Point,c:Option<Region>)->BTreeSet<Point>{
        raster(k,a,b,d,c).into_iter().flat_map(|s|(s.x0..=s.x1).map(move|x|(x,s.y))).collect()
    }
    #[test]fn line_octants_endpoints_and_reverse(){
        for b in [(7,4),(7,7),(4,7),(1,7),(1,4),(1,1),(4,1),(7,1),(4,4)]{
            let a=(4,4);let p=pixels(Kind::Line,a,b,(9,9),None);
            assert_eq!(p.len(),a.0.abs_diff(b.0).max(a.1.abs_diff(b.1))as usize+1);
            assert!(p.contains(&a)&&p.contains(&b));assert_eq!(p,pixels(Kind::Line,b,a,(9,9),None));
        }
    }
    #[test]fn rectangle_outline_fill_and_degenerate(){
        assert_eq!(pixels(Kind::Rectangle,(1,1),(4,3),(8,8),None).len(),10);
        assert_eq!(pixels(Kind::RectangleFilled,(4,3),(1,1),(8,8),None).len(),12);
        assert_eq!(pixels(Kind::Rectangle,(2,0),(2,4),(8,8),None).len(),5);
    }
    #[test]fn ellipse_symmetry_and_boundary(){
        for w in 1..=20{for h in 1..=20{
            let fill=pixels(Kind::EllipseFilled,(0,0),(w-1,h-1),(w,h),None);
            let edge=pixels(Kind::Ellipse,(0,0),(w-1,h-1),(w,h),None);
            assert!(!fill.is_empty());assert!(edge.is_subset(&fill));
            for &(x,y) in &fill{
                assert!(fill.contains(&(w-1-x,y))&&fill.contains(&(x,h-1-y)));
                let border=[(x.wrapping_sub(1),y),(x+1,y),(x,y.wrapping_sub(1)),(x,y+1)].iter().any(|p|!fill.contains(p));
                assert_eq!(edge.contains(&(x,y)),border);
            }
        }}
    }
    #[test]fn selection_clip_and_large_span_budget(){
        let q=Region{x:2,y:3,w:2,h:2};
        assert_eq!(pixels(Kind::RectangleFilled,(0,0),(7,7),(8,8),Some(q)),BTreeSet::from([(2,3),(3,3),(2,4),(3,4)]));
        let s=raster(Kind::Ellipse,(0,0),(4095,4095),(4096,4096),None);assert!(s.len()<=8192);
        assert!(raster(Kind::Line,(0,0),(5000,1),(4096,4096),None).is_empty());
    }
    fn gesture(p:&Pixel)->Gesture{Gesture{kind:Kind::RectangleFilled,start:(0,0),end:(1,1),active:p.stack.active,revision:p.stack.revision,color:[255,0,0,128],clip:p.selection.region,width:1}}
    #[test]fn commit_once_undo_and_noop(){
        let mut p=Pixel::new(RgbaImage::new(4,4));let g=gesture(&p);
        assert!(p.shape_commit(g));p.changed();assert_eq!(p.undo.len(),1);assert_eq!(p.image.get_pixel(1,1).0,[255,0,0,128]);
        assert!(!p.shape_commit(g));let g=gesture(&p);assert!(!p.shape_commit(g));assert_eq!(p.undo.len(),1);
        assert!(p.restore(false));assert_eq!(p.image,RgbaImage::new(4,4));
    }
    #[test]fn locked_and_changed_selection_reject_stale_commit(){
        let mut p=Pixel::new(RgbaImage::new(4,4));let g=gesture(&p);
        p.stack.layers[0].locked=true;assert!(!p.shape_commit(g));p.stack.layers[0].locked=false;
        p.selection.region=Some(Region{x:0,y:0,w:1,h:1});assert!(!p.shape_commit(g));let g=gesture(&p);assert!(p.shape_commit(g));p.changed();
        assert_eq!(p.image.get_pixel(0,0).0,[255,0,0,128]);assert_eq!(p.image.get_pixel(1,1).0,[0;4]);
    }

    #[test]fn constrained_squares_and_line_angles(){
        assert_eq!(constrained(Kind::Rectangle,(2,2),(6,3),(10,10)),(6,6));
        assert_eq!(constrained(Kind::Ellipse,(8,8),(3,9),(10,10)),(7,9));
        assert_eq!(constrained(Kind::Line,(2,2),(8,3),(10,10)),(8,2));
        assert_eq!(constrained(Kind::Line,(2,2),(3,8),(10,10)),(2,8));
        assert_eq!(constrained(Kind::Line,(2,2),(5,6),(10,10)),(6,6));
        assert_eq!(constrained(Kind::Rectangle,(9,9),(9,5),(10,10)),(5,5));
    }
    #[test]fn thick_spans_are_clipped_and_nonoverlapping(){
        let q=Region{x:1,y:1,w:3,h:3};
        let s=thick_raster(Kind::Line,(0,0),(4,4),(5,5),Some(q),3);
        let count:usize=s.iter().map(|s|(s.x1-s.x0+1)as usize).sum();
        let unique:BTreeSet<_>=s.iter().flat_map(|s|(s.x0..=s.x1).map(move|x|(x,s.y))).collect();
        assert_eq!(count,unique.len());assert!(unique.iter().all(|&(x,y)|q.contains(x,y)));
        assert_eq!(thick_raster(Kind::RectangleFilled,(0,0),(4,4),(5,5),None,16),raster(Kind::RectangleFilled,(0,0),(4,4),(5,5),None));
        assert_eq!(thick_raster(Kind::Line,(2,2),(2,2),(5,5),None,3).iter().map(|s|s.x1-s.x0+1).sum::<u32>(),9);
    }
}
