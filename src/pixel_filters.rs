//! Selection-local spatial filters; premultiplied-alpha sampling avoids color halos.
use super::{Pixel,pixel_effects::{self,Source},pixel_selection::Region};
use eframe::egui::{self,Color32,TextureHandle,Ui};
use image::{Rgba,RgbaImage};
const MAX_PIXELS:u64=1024*1024;
const AUTO_PIXELS:u64=256*256;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Kind{Box,Gaussian,Sharpen,Pixelate}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Params{kind:Kind,radius:u32,strength:u32,block:u32}
impl Default for Params{fn default()->Self{Self{kind:Kind::Gaussian,radius:2,strength:100,block:4}}}
fn area(q:Region)->u64{q.w as u64*q.h as u64}
fn allowed(w:u32,h:u32)->bool{w>0&&h>0&&w as u64*h as u64<=MAX_PIXELS}
fn byte(v:f32)->u8{v.round().clamp(0.,255.)as u8}
fn premultiply(p:Rgba<u8>)->[f32;4]{
    let a=p[3]as f32/255.;
    [p[0]as f32*a,p[1]as f32*a,p[2]as f32*a,p[3]as f32]
}
fn straight(p:[f32;4])->Rgba<u8>{
    let a=byte(p[3]);
    if a==0||p[3]<=0.{return Rgba([0;4]);}
    Rgba([byte(p[0]*255./p[3]),byte(p[1]*255./p[3]),byte(p[2]*255./p[3]),a])
}
fn kernel(radius:u32,gaussian:bool)->Vec<f32>{
    let r=radius.clamp(1,8)as i32;
    let sigma=(r as f32/2.).max(0.5);
    let mut k:Vec<_>=(-r..=r).map(|x|if gaussian{(-(x*x)as f32/(2.*sigma*sigma)).exp()}else{1.}).collect();
    let total:f32=k.iter().sum();
    for v in &mut k{*v/=total;}
    k
}
fn blur(im:&RgbaImage,k:&[f32])->RgbaImage{
    let(w,h)=im.dimensions();let r=(k.len()/2)as i32;
    let mut horizontal=vec![[0f32;4];w as usize*h as usize];
    for y in 0..h{for x in 0..w{
        let mut sum=[0f32;4];
        for(i,&weight)in k.iter().enumerate(){
            let sx=(x as i32+i as i32-r).clamp(0,w as i32-1)as u32;
            let p=premultiply(*im.get_pixel(sx,y));
            for c in 0..4{sum[c]+=p[c]*weight;}
        }
        horizontal[(y*w+x)as usize]=sum;
    }}
    RgbaImage::from_fn(w,h,|x,y|{
        let mut sum=[0f32;4];
        for(i,&weight)in k.iter().enumerate(){
            let sy=(y as i32+i as i32-r).clamp(0,h as i32-1)as u32;
            let p=horizontal[(sy*w+x)as usize];
            for c in 0..4{sum[c]+=p[c]*weight;}
        }
        straight(sum)
    })
}
fn pixelate(im:&RgbaImage,block:u32)->RgbaImage{
    let(w,h)=im.dimensions();let block=block.clamp(1,64);
    if block==1{return im.clone();}
    let mut out=RgbaImage::new(w,h);
    for y in (0..h).step_by(block as usize){for x in (0..w).step_by(block as usize){
        let xe=(x+block).min(w);let ye=(y+block).min(h);
        // Exact integer accumulation of premultiplied RGB and alpha.
        let mut sum=[0u64;4];
        for yy in y..ye{for xx in x..xe{
            let p=im.get_pixel(xx,yy);let a=p[3]as u64;
            for c in 0..3{sum[c]+=p[c]as u64*a;}sum[3]+=a;
        }}
        let n=(xe-x)as u64*(ye-y)as u64;
        let a=((sum[3]+n/2)/n)as u8;
        let c=if a==0||sum[3]==0{Rgba([0;4])}else{
            Rgba([((sum[0]+sum[3]/2)/sum[3])as u8,((sum[1]+sum[3]/2)/sum[3])as u8,((sum[2]+sum[3]/2)/sum[3])as u8,a])
        };
        for yy in y..ye{for xx in x..xe{out.put_pixel(xx,yy,c);}}
    }}
    out
}
fn filter(im:&RgbaImage,p:Params)->Option<RgbaImage>{
    if !allowed(im.width(),im.height()){return None;}
    Some(match p.kind{
        Kind::Box=>blur(im,&kernel(p.radius,false)),
        Kind::Gaussian=>blur(im,&kernel(p.radius,true)),
        Kind::Pixelate=>pixelate(im,p.block),
        Kind::Sharpen=>{
            if p.strength==0{return Some(im.clone());}
            let smooth=blur(im,&kernel(p.radius,true));let amount=p.strength.min(200)as f32/100.;
            RgbaImage::from_fn(im.width(),im.height(),|x,y|{
                let old=*im.get_pixel(x,y);let low=*smooth.get_pixel(x,y);
                if old[3]==0||low[3]==0{return old;}
                let mut out=old;
                for c in 0..3{out[c]=byte(old[c]as f32+amount*(old[c]as f32-low[c]as f32));}
                out
            })
        }
    })
}
#[derive(Default)]
pub(super) struct Filters{
    params:Params,key:Option<(Source,Params)>,result:Option<RgbaImage>,before:Option<TextureHandle>,after:Option<TextureHandle>,
}
impl Filters{
    fn invalidate(&mut self){self.key=None;self.result=None;self.before=None;self.after=None;}
}
impl Pixel{
    fn filter_result(&self,source:Source,p:Params)->Option<RgbaImage>{
        if self.effect_source()!=Some(source)||!allowed(source.region.w,source.region.h){return None;}
        let im=source.region.crop(&self.stack.layers[source.active].pixels)?;
        filter(&im,p)
    }
    pub(super) fn commit_filter(&mut self,source:Source,result:&RgbaImage)->bool{
        if !self.stack.editable()||self.effect_source()!=Some(source)||!allowed(source.region.w,source.region.h)||result.dimensions()!=(source.region.w,source.region.h){return false;}
        let q=source.region;let im=&self.stack.layers[source.active].pixels;
        if !result.enumerate_pixels().any(|(x,y,p)|p!=im.get_pixel(q.x+x,q.y+y)){return false;}
        self.snapshot();q.write(self.stack.active_mut(),result);self.last=None;true
    }
    pub(super) fn filters_ui(&mut self,ui:&mut Ui)->bool{
        let mut state=std::mem::take(&mut self.filters);let mut changed=false;
        egui::CollapsingHeader::new("이미지 필터").default_open(false).show(ui,|ui|{
            let Some(source)=self.effect_source()else{state.invalidate();return;};
            let q=source.region;
            ui.weak(format!("활성 레이어 · {} × {} px · 영역 경계 픽셀 반복",q.w,q.h));
            ui.horizontal_wrapped(|ui|{
                for(k,name)in[(Kind::Box,"블러"),(Kind::Gaussian,"가우시안"),(Kind::Sharpen,"선명화"),(Kind::Pixelate,"픽셀화")]{ui.selectable_value(&mut state.params.kind,k,name);}
            });
            if state.params.kind==Kind::Pixelate{ui.add(egui::Slider::new(&mut state.params.block,1..=64).text("블록 크기 px"));}
            else{ui.add(egui::Slider::new(&mut state.params.radius,1..=8).text("반경 px"));}
            if state.params.kind==Kind::Sharpen{ui.add(egui::Slider::new(&mut state.params.strength,0..=200).text("강도 %"));}
            if !allowed(q.w,q.h){state.invalidate();ui.colored_label(Color32::YELLOW,"필터는 최대 1,048,576픽셀 영역에서 지원됩니다. 더 작은 영역을 선택하세요.");return;}
            let key=(source,state.params);
            let automatic=area(q)<=AUTO_PIXELS;
            let refresh=ui.button("미리보기 갱신").clicked();
            if state.key!=Some(key){state.invalidate();}
            if state.key.is_none()&&(automatic||refresh){
                if let Some(result)=self.filter_result(source,state.params){
                    let before=pixel_effects::sample(&self.stack.layers[source.active].pixels,q);
                    let after=pixel_effects::sample(&result,Region{x:0,y:0,w:q.w,h:q.h});
                    pixel_effects::upload(ui,&mut state.before,"filter-before",&before);
                    pixel_effects::upload(ui,&mut state.after,"filter-after",&after);
                    state.result=Some(result);state.key=Some(key);
                }
            }
            if !automatic{ui.weak("큰 영역은 미리보기 갱신 버튼으로 계산합니다.");}
            if state.key==Some(key){
                let side=((ui.available_width()-24.)/2.).clamp(48.,160.);
                ui.horizontal_wrapped(|ui|{
                    ui.vertical(|ui|{ui.label("적용 전");if let Some(t)=&state.before{pixel_effects::show_texture(ui,t,side);}});
                    ui.vertical(|ui|{ui.label("적용 후");if let Some(t)=&state.after{pixel_effects::show_texture(ui,t,side);}});
                });
            }
            ui.weak("원본 해상도로 계산 후 최대 256px 표시 · 블러/픽셀화는 알파도 평균 · 선명화는 알파 유지");
            if ui.add_enabled(self.stack.editable()&&state.key==Some(key)&&state.result.is_some(),egui::Button::new("필터 적용 (실행 취소 1회)")).clicked(){
                if let Some(result)=state.result.as_ref(){changed=self.commit_filter(source,result);}
                if changed{state.invalidate();}
            }
            if !self.stack.editable(){ui.colored_label(Color32::YELLOW,"숨김/잠금 레이어에는 적용할 수 없습니다.");}
        });
        self.filters=state;changed
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn normalized_kernel_and_constant_image(){
        for radius in 1..=8{for g in [false,true]{let k=kernel(radius,g);assert!((k.iter().sum::<f32>()-1.).abs()<1e-5);assert_eq!(k.len(),(radius*2+1)as usize);}}
        let im=RgbaImage::from_pixel(3,2,Rgba([123,45,67,128]));
        for kind in [Kind::Box,Kind::Gaussian,Kind::Sharpen,Kind::Pixelate]{assert_eq!(filter(&im,Params{kind,..Default::default()}).unwrap(),im);}
    }
    #[test]fn transparent_rgb_does_not_bleed(){
        let im=RgbaImage::from_fn(3,1,|x,_|if x==1{Rgba([255,0,0,255])}else{Rgba([0,255,0,0])});
        for kind in [Kind::Box,Kind::Gaussian,Kind::Pixelate]{
            let result=filter(&im,Params{kind,radius:1,block:3,..Default::default()}).unwrap();
            for p in result.pixels(){assert_eq!(p[1],0);if p[3]>0{assert_eq!(p[0],255);}}
        }
        assert_eq!(filter(&im,Params{kind:Kind::Box,radius:1,..Default::default()}).unwrap().get_pixel(1,0).0,[255,0,0,85]);
    }
    #[test]fn gaussian_impulse_symmetric_and_sharpen_alpha(){
        let im=RgbaImage::from_fn(5,1,|x,_|Rgba([if x==2{200}else{20},0,0,180]));
        let g=filter(&im,Params::default()).unwrap();
        assert_eq!(g.get_pixel(0,0),g.get_pixel(4,0));assert_eq!(g.get_pixel(1,0),g.get_pixel(3,0));
        assert!(g.get_pixel(2,0)[0]<200);
        let s=filter(&im,Params{kind:Kind::Sharpen,..Default::default()}).unwrap();
        assert!(s.get_pixel(2,0)[0]>200);assert!(s.pixels().all(|p|p[3]==180));
    }
    #[test]fn pixel_blocks_partial_edge_and_identity(){
        let im=RgbaImage::from_fn(3,1,|x,_|Rgba([x as u8*100,0,0,255]));
        let out=pixelate(&im,2);
        assert_eq!(out.get_pixel(0,0).0,[50,0,0,255]);assert_eq!(out.get_pixel(1,0),out.get_pixel(0,0));assert_eq!(out.get_pixel(2,0),im.get_pixel(2,0));
        assert_eq!(pixelate(&im,1),im);
    }
    #[test]fn selection_result_commit_and_undo(){
        let mut p=Pixel::new(RgbaImage::from_fn(4,1,|x,_|Rgba([x as u8*60,0,0,255])));
        let original=p.image.clone();p.selection.region=Some(Region{x:1,y:0,w:2,h:1});
        let source=p.effect_source().unwrap();let result=p.filter_result(source,Params{kind:Kind::Pixelate,block:2,..Default::default()}).unwrap();
        assert_eq!(p.image,original);assert!(p.undo.is_empty());assert!(p.commit_filter(source,&result));p.changed();
        assert_eq!(p.image.get_pixel(0,0),original.get_pixel(0,0));assert_eq!(p.image.get_pixel(3,0),original.get_pixel(3,0));assert_eq!(p.image.get_pixel(1,0).0,[90,0,0,255]);
        assert!(!p.commit_filter(source,&result));assert!(p.restore(false));assert_eq!(p.image,original);
    }
    #[test]fn budget_stale_lock_and_noop(){
        assert!(allowed(1024,1024));assert!(!allowed(1025,1024));assert!(!allowed(0,1));
        let mut p=Pixel::new(RgbaImage::from_pixel(2,2,Rgba([1,2,3,255])));let source=p.effect_source().unwrap();let result=p.filter_result(source,Params::default()).unwrap();
        assert!(!p.commit_filter(source,&result));p.stack.layers[0].locked=true;assert!(!p.commit_filter(source,&RgbaImage::new(2,2)));
        p.stack.layers[0].locked=false;p.selection.region=Some(Region{x:0,y:0,w:1,h:1});assert!(!p.commit_filter(source,&result));assert!(p.undo.is_empty());
    }
}
