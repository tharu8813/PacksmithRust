//! Non-destructive parameter preview and single-commit RGBA adjustments.
use super::{Pixel,pixel_selection::Region};
use eframe::egui::{self,Color32,ColorImage,TextureHandle,TextureOptions,Ui,Vec2};
use image::{Rgba,RgbaImage};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Params{
    brightness:i32,contrast:i32,saturation:i32,hue:i32,alpha:u32,gray:bool,invert:bool,
}
impl Default for Params{
    fn default()->Self{Self{brightness:0,contrast:0,saturation:0,hue:0,alpha:100,gray:false,invert:false}}
}
fn luma(c:[f64;3])->f64{0.2126*c[0]+0.7152*c[1]+0.0722*c[2]}
fn byte(v:f64)->u8{v.round().clamp(0.,255.)as u8}
fn rotate_hue(c:[f64;3],angle:i32)->[f64;3]{
    if angle%360==0{return c;}
    let max=c[0].max(c[1]).max(c[2]);let min=c[0].min(c[1]).min(c[2]);
    let delta=max-min;if delta==0.{return c;}
    let h=if max==c[0]{(c[1]-c[2])/delta}else if max==c[1]{2.+(c[2]-c[0])/delta}else{4.+(c[0]-c[1])/delta};
    let h=(h+angle as f64/60.).rem_euclid(6.);
    let x=delta*(1.-(h.rem_euclid(2.)-1.).abs());
    let rgb=match h.floor()as u32{0=>[delta,x,0.],1=>[x,delta,0.],2=>[0.,delta,x],3=>[0.,x,delta],4=>[x,0.,delta],_=>[delta,0.,x]};
    rgb.map(|v|v+min)
}
impl Params{
    fn pixel(self,p:[u8;4])->[u8;4]{
        // Fully transparent hidden RGB is intentionally preserved.
        if self==Self::default()||p[3]==0{return p;}
        let mut c=[p[0]as f64,p[1]as f64,p[2]as f64];
        let contrast=1.+self.contrast.clamp(-100,100)as f64/100.;
        let brightness=255.*self.brightness.clamp(-100,100)as f64/100.;
        for v in &mut c{*v=((*v-127.5)*contrast+127.5+brightness).clamp(0.,255.);}
        let saturation=1.+self.saturation.clamp(-100,100)as f64/100.;
        if saturation!=1.{let lum=luma(c);for v in &mut c{*v=(lum+(*v-lum)*saturation).clamp(0.,255.);}}
        c=rotate_hue(c,self.hue.clamp(-180,180));
        if self.gray{c=[luma(c);3];}
        if self.invert{c=c.map(|v|255.-v);}
        let a=((p[3]as u32*self.alpha.min(100)+50)/100)as u8;
        [byte(c[0]),byte(c[1]),byte(c[2]),a]
    }
}
fn region(dims:(u32,u32),selection:Option<Region>)->Option<Region>{
    let q=selection.unwrap_or(Region{x:0,y:0,w:dims.0,h:dims.1});
    if q.w==0||q.h==0||q.x.checked_add(q.w).is_none_or(|n|n>dims.0)||q.y.checked_add(q.h).is_none_or(|n|n>dims.1){None}else{Some(q)}
}
const PREVIEW_SIDE:u32=256;
pub(super) fn sample(im:&RgbaImage,q:Region)->RgbaImage{
    let scale=(PREVIEW_SIDE as f64/q.w.max(q.h)as f64).min(1.);
    let w=((q.w as f64*scale).round()as u32).max(1);
    let h=((q.h as f64*scale).round()as u32).max(1);
    RgbaImage::from_fn(w,h,|x,y|{
        let sx=((2*x as u64+1)*q.w as u64/(2*w as u64))as u32;
        let sy=((2*y as u64+1)*q.h as u64/(2*h as u64))as u32;
        *im.get_pixel(q.x+sx.min(q.w-1),q.y+sy.min(q.h-1))
    })
}
fn adjusted(im:&RgbaImage,p:Params)->RgbaImage{
    RgbaImage::from_fn(im.width(),im.height(),|x,y|Rgba(p.pixel(im.get_pixel(x,y).0)))
}
#[derive(Clone,Copy,PartialEq,Eq)]
pub(super) struct Source{pub(super) active:usize,pub(super) revision:u64,pub(super) region:Region}
#[derive(Default)]
pub(super) struct Effects{
    params:Params,key:Option<(Source,Params)>,before:Option<TextureHandle>,after:Option<TextureHandle>,
}
pub(super) fn upload(ui:&Ui,handle:&mut Option<TextureHandle>,label:&str,im:&RgbaImage){
    let ci=ColorImage::from_rgba_unmultiplied([im.width()as usize,im.height()as usize],im.as_raw());
    if let Some(t)=handle{t.set(ci,TextureOptions::NEAREST);}else{*handle=Some(ui.ctx().load_texture(label,ci,TextureOptions::NEAREST));}
}
pub(super) fn show_texture(ui:&mut Ui,t:&TextureHandle,side:f32){
    let scale=side/t.size_vec2().max_elem();let size=t.size_vec2()*scale;
    let(rect,_)=ui.allocate_exact_size(size,egui::Sense::hover());
    let painter=ui.painter_at(rect);
    for y in 0..(size.y/8.).ceil()as usize{for x in 0..(size.x/8.).ceil()as usize{
        painter.rect_filled(egui::Rect::from_min_size(rect.min+Vec2::new(x as f32*8.,y as f32*8.),Vec2::splat(8.)).intersect(rect),0.,Color32::from_gray(if(x+y)%2==0{85}else{140}));
    }}
    painter.image(t.id(),rect,egui::Rect::from_min_max(egui::Pos2::ZERO,egui::pos2(1.,1.)),Color32::WHITE);
}
impl Pixel{
    pub(super) fn effect_source(&self)->Option<Source>{
        Some(Source{active:self.stack.active,revision:self.stack.revision,region:region(self.stack.dims(),self.selection.region)?})
    }
    fn apply_effect(&mut self,source:Source,p:Params)->bool{
        if !self.stack.editable()||self.effect_source()!=Some(source)||p==Params::default(){return false;}
        let q=source.region;let im=&self.stack.layers[source.active].pixels;
        let any=(q.y..q.y+q.h).any(|y|(q.x..q.x+q.w).any(|x|{let c=im.get_pixel(x,y).0;p.pixel(c)!=c}));
        if !any{return false;}
        self.snapshot();let im=self.stack.active_mut();
        for y in q.y..q.y+q.h{for x in q.x..q.x+q.w{
            let c=im.get_pixel_mut(x,y);*c=Rgba(p.pixel(c.0));
        }}
        self.last=None;self.selection.cancel_gesture();true
    }
    pub(super) fn effects_ui(&mut self,ui:&mut Ui)->bool{
        let mut state=std::mem::take(&mut self.effects);
        let mut changed=false;
        egui::CollapsingHeader::new("이미지 보정 / 효과").default_open(false).show(ui,|ui|{
            let Some(source)=self.effect_source()else{ui.colored_label(Color32::YELLOW,"잘못된 선택 영역");return;};
            ui.weak(format!("활성 레이어 · {} × {} px · {}",source.region.w,source.region.h,if self.selection.region.is_some(){"선택 영역"}else{"전체 영역"}));
            ui.weak("적용 전까지 픽셀 변경 없음 · 레이어 자체 색상 기준 (합성 미리보기 아님)");
            ui.add(egui::Slider::new(&mut state.params.brightness,-100..=100).text("밝기"));
            ui.add(egui::Slider::new(&mut state.params.contrast,-100..=100).text("대비"));
            ui.add(egui::Slider::new(&mut state.params.saturation,-100..=100).text("채도"));
            ui.add(egui::Slider::new(&mut state.params.hue,-180..=180).text("색조 °"));
            ui.add(egui::Slider::new(&mut state.params.alpha,0..=100).text("알파 %"));
            ui.horizontal_wrapped(|ui|{
                ui.checkbox(&mut state.params.gray,"흑백");ui.checkbox(&mut state.params.invert,"반전");
                if ui.button("초기화").clicked(){state.params=Params::default();}
            });
            let key=(source,state.params);
            if state.key!=Some(key){
                let im=&self.stack.layers[source.active].pixels;
                let before=sample(im,source.region);
                if state.key.is_none_or(|(old,_)|old!=source)||state.before.is_none(){upload(ui,&mut state.before,"effect-before",&before);}
                let after=adjusted(&before,state.params);
                upload(ui,&mut state.after,"effect-after",&after);state.key=Some(key);
            }
            let side=((ui.available_width()-24.)/2.).clamp(48.,160.);
            ui.horizontal_wrapped(|ui|{
                ui.vertical(|ui|{ui.label("적용 전");if let Some(t)=&state.before{show_texture(ui,t,side);}});
                ui.vertical(|ui|{ui.label("적용 후");if let Some(t)=&state.after{show_texture(ui,t,side);}});
            });
            ui.weak("미리보기 최대 256px · 실제 적용은 원본 해상도 · 투명 픽셀의 숨은 RGB 보존");
            if ui.add_enabled(self.stack.editable()&&state.params!=Params::default(),egui::Button::new("보정 적용 (실행 취소 1회)")).clicked(){
                changed=self.apply_effect(source,state.params);
                if changed{state.params=Params::default();state.key=None;}
            }
            if !self.stack.editable(){ui.colored_label(Color32::YELLOW,"숨김/잠금 레이어에는 적용할 수 없습니다.");}
        });
        self.effects=state;changed
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn defaults_and_transparent_identity(){
        let p=[12,34,56,78];assert_eq!(Params::default().pixel(p),p);
        let f=Params{brightness:100,invert:true,alpha:0,..Default::default()};
        assert_eq!(f.pixel([12,34,56,0]),[12,34,56,0]);
    }
    #[test]fn brightness_contrast_and_alpha(){
        assert_eq!(Params{brightness:100,..Default::default()}.pixel([0,100,255,200]),[255,255,255,200]);
        assert_eq!(Params{brightness:-100,..Default::default()}.pixel([0,100,255,200]),[0,0,0,200]);
        assert_eq!(Params{contrast:-100,alpha:50,..Default::default()}.pixel([0,100,255,101]),[128,128,128,51]);
    }
    #[test]fn hue_gray_invert_and_saturation(){
        assert_eq!(Params{hue:120,..Default::default()}.pixel([255,0,0,255]),[0,255,0,255]);
        assert_eq!(Params{hue:-120,..Default::default()}.pixel([255,0,0,255]),[0,0,255,255]);
        assert_eq!(Params{gray:true,..Default::default()}.pixel([255,0,0,255]),[54,54,54,255]);
        assert_eq!(Params{saturation:-100,..Default::default()}.pixel([255,0,0,255]),[54,54,54,255]);
        assert_eq!(Params{invert:true,..Default::default()}.pixel([1,2,3,128]),[254,253,252,128]);
    }
    #[test]fn bounded_preview_matches_sampled_region(){
        let im=RgbaImage::from_fn(4,3,|x,y|Rgba([x as u8,y as u8,0,255]));
        let q=Region{x:1,y:1,w:2,h:2};let s=sample(&im,q);assert_eq!(s.dimensions(),(2,2));assert_eq!(s.get_pixel(1,1).0,[2,2,0,255]);
        assert_eq!(adjusted(&s,Params{invert:true,..Default::default()}).get_pixel(1,1).0,[253,253,255,255]);
        assert_eq!(sample(&RgbaImage::new(1024,256),Region{x:0,y:0,w:1024,h:256}).dimensions(),(256,64));
    }
    #[test]fn selection_apply_undo_noop_and_other_layer(){
        let mut p=Pixel::new(RgbaImage::from_pixel(3,2,Rgba([10,20,30,128])));
        p.stack.layers.push(super::super::Layer::new("top".into(),RgbaImage::new(3,2)));
        p.selection.region=Some(Region{x:1,y:0,w:1,h:2});
        let source=p.effect_source().unwrap();
        assert!(!p.apply_effect(source,Params::default()));
        assert!(p.apply_effect(source,Params{invert:true,..Default::default()}));p.changed();
        assert_eq!(p.image.get_pixel(1,1).0,[245,235,225,128]);assert_eq!(p.image.get_pixel(0,1).0,[10,20,30,128]);
        assert_eq!(*p.stack.layers[1].pixels,RgbaImage::new(3,2));assert_eq!(p.undo.len(),1);
        assert!(p.restore(false));assert_eq!(p.image.get_pixel(1,1).0,[10,20,30,128]);
    }
    #[test]fn stale_selection_locked_and_noop_rejected(){
        let mut p=Pixel::new(RgbaImage::new(3,2));let s=p.effect_source().unwrap();
        let f=Params{invert:true,..Default::default()};
        assert!(!p.apply_effect(s,f));assert!(p.undo.is_empty());
        p.selection.region=Some(Region{x:0,y:0,w:1,h:1});assert!(!p.apply_effect(s,f));
        let s=p.effect_source().unwrap();p.stack.layers[0].locked=true;assert!(!p.apply_effect(s,f));
        assert!(region((3,2),Some(Region{x:u32::MAX,y:0,w:2,h:1})).is_none());
    }
}
