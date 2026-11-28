//! Bounded RGB median cut and dithering with exact alpha preservation.
use super::{Pixel,Palette,pixel_effects::{self,Source},pixel_selection::Region};
use eframe::egui::{self,Color32,TextureHandle,Ui};
use image::{Rgba,RgbaImage};
type Rgb=[u8;3];
const MAX_PIXELS:u64=1024*1024;
const MAX_COLORS:usize=128;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Dither{None,Floyd,Bayer}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Params{project:bool,count:usize,dither:Dither,strength:u32}
impl Default for Params{fn default()->Self{Self{project:false,count:16,dither:Dither::None,strength:100}}}
#[derive(Clone,Copy,Default)]
struct Bin{n:u64,sum:[u64;3]}
impl Bin{
    fn add(&mut self,c:Rgb,n:u64){self.n+=n;for i in 0..3{self.sum[i]+=c[i]as u64*n;}}
    fn mean(self)->Rgb{self.sum.map(|s|((s+self.n/2)/self.n)as u8)}
}
fn automatic(im:&RgbaImage,count:usize)->Vec<Rgb>{
    let mut exact=std::collections::BTreeMap::<Rgb,u64>::new();
    let mut bins=vec![Bin::default();32768];let mut small=true;
    for p in im.pixels(){
        if p[3]==0{continue;}let c=[p[0],p[1],p[2]];let n=p[3]as u64;
        if small{*exact.entry(c).or_default()+=n;if exact.len()>MAX_COLORS{exact.clear();small=false;}}
        let i=((c[0]as usize>>3)<<10)|((c[1]as usize>>3)<<5)|(c[2]as usize>>3);
        bins[i].add(c,n);
    }
    let points:Vec<(Rgb,u64)>=if small{exact.into_iter().collect()}else{bins.into_iter().filter(|b|b.n>0).map(|b|(b.mean(),b.n)).collect()};
    if points.is_empty(){return vec![];}
    let mut groups=vec![points];
    while groups.len()<count.clamp(1,MAX_COLORS){
        let pick=groups.iter().enumerate().filter(|(_,g)|g.len()>1).map(|(i,g)|{
            let(mut lo,mut hi,mut n)=([255u8;3],[0u8;3],0u64);
            for (c,w) in g{n+=*w;for j in 0..3{lo[j]=lo[j].min(c[j]);hi[j]=hi[j].max(c[j]);}}
            let axis=(0..3).max_by_key(|&j|(hi[j]-lo[j],2-j)).unwrap();
            (i,axis,(hi[axis]-lo[axis])as u64*n)
        }).max_by_key(|&(i,_,score)|(score,std::cmp::Reverse(i)));
        let Some((i,axis,_))=pick else{break;};
        let g=&mut groups[i];g.sort_unstable_by_key(|(c,_)|(c[axis],*c));
        let total=g.iter().map(|p|p.1).sum::<u64>();let mut sum=0;let mut split=1;
        for (j,p) in g.iter().enumerate().take(g.len()-1){sum+=p.1;split=j+1;if sum*2>=total{break;}}
        let right=g.split_off(split);groups.push(right);
    }
    let mut out=vec![];
    for g in groups{let mut b=Bin::default();for(c,n)in g{b.add(c,n);}let c=b.mean();if !out.contains(&c){out.push(c);}}
    out
}
fn project_colors(colors:&[[u8;4]],count:usize)->Vec<Rgb>{
    let mut out=vec![];
    for p in colors{if p[3]==0{continue;}let c=[p[0],p[1],p[2]];if !out.contains(&c){out.push(c);}if out.len()>=count.clamp(1,MAX_COLORS){break;}}
    out
}
fn nearest(c:[f32;3],pal:&[Rgb])->Rgb{
    let mut best=pal[0];let mut min=f32::INFINITY;
    for &p in pal{let d=(0..3).map(|j|{let v=c[j]-p[j]as f32;v*v}).sum::<f32>();if d<min{min=d;best=p;}}
    best
}
const BAYER:[[u8;4];4]=[[0,8,2,10],[12,4,14,6],[3,11,1,9],[15,7,13,5]];
fn quantize(im:&RgbaImage,pal:&[Rgb],p:Params)->Option<RgbaImage>{
    let(w,h)=im.dimensions();
    if w==0||h==0||w as u64*h as u64>MAX_PIXELS||pal.is_empty()||pal.len()>MAX_COLORS{return None;}
    let mut out=im.clone();let strength=p.strength.min(100)as f32/100.;
    let mut row=vec![[0f32;3];w as usize+2];let mut next=row.clone();
    for y in 0..h{
        for x in 0..w{
            let old=im.get_pixel(x,y).0;if old[3]==0{continue;}
            let mut value=[old[0]as f32,old[1]as f32,old[2]as f32];
            match p.dither{
                Dither::None=>{},
                Dither::Bayer=>{let v=((BAYER[y as usize%4][x as usize%4]as f32+0.5)/16.-0.5)*96.*strength;for c in &mut value{*c+=v;}},
                Dither::Floyd=>{for j in 0..3{value[j]+=row[x as usize+1][j];}}
            }
            value=value.map(|v|v.clamp(0.,255.));let c=nearest(value,pal);
            out.put_pixel(x,y,Rgba([c[0],c[1],c[2],old[3]]));
            if p.dither==Dither::Floyd{
                let error:[f32;3]=std::array::from_fn(|j|(value[j]-c[j]as f32)*strength);
                for(dx,dy,weight)in[(1i32,0u32,7.),(-1,1,3.),(0,1,5.),(1,1,1.)]{
                    let tx=x as i32+dx;let ty=y+dy;
                    if tx<0||tx>=w as i32||ty>=h||im.get_pixel(tx as u32,ty)[3]==0{continue;}
                    let dst=if dy==0{&mut row}else{&mut next};
                    for j in 0..3{dst[tx as usize+1][j]+=error[j]*weight/16.;}
                }
            }
        }
        std::mem::swap(&mut row,&mut next);next.fill([0.;3]);
    }
    Some(out)
}
#[derive(Clone,PartialEq,Eq)]
struct Key{source:Source,params:Params,project:Vec<Rgb>}
#[derive(Default)]
pub(super) struct Quantize{
    params:Params,key:Option<Key>,result:Option<RgbaImage>,colors:Vec<Rgb>,before:Option<TextureHandle>,after:Option<TextureHandle>,
}
impl Quantize{fn invalidate(&mut self){self.key=None;self.result=None;self.colors.clear();self.before=None;self.after=None;}}
impl Pixel{
    pub(super) fn quantize_ui(&mut self,ui:&mut Ui,palette:&Palette)->bool{
        let mut state=std::mem::take(&mut self.quantize);let mut changed=false;
        egui::CollapsingHeader::new("색상 양자화 / 디더링").default_open(false).show(ui,|ui|{
            let Some(source)=self.effect_source()else{state.invalidate();return;};let q=source.region;let area=q.w as u64*q.h as u64;
            ui.horizontal_wrapped(|ui|{
                ui.selectable_value(&mut state.params.project,false,"자동 팔레트");
                ui.selectable_value(&mut state.params.project,true,"프로젝트 팔레트");
            });
            ui.add(egui::Slider::new(&mut state.params.count,2..=MAX_COLORS).text("최대 RGB 색상 수"));
            ui.horizontal_wrapped(|ui|{for(d,n)in[(Dither::None,"없음"),(Dither::Floyd,"Floyd–Steinberg"),(Dither::Bayer,"Bayer 4×4")]{ui.selectable_value(&mut state.params.dither,d,n);}});
            if state.params.dither!=Dither::None{ui.add(egui::Slider::new(&mut state.params.strength,0..=100).text("디더링 강도 %"));}
            ui.weak("활성 레이어 / 선택 영역 · 알파 유지 · 완전 투명 픽셀 유지");
            if area>MAX_PIXELS{state.invalidate();ui.colored_label(Color32::YELLOW,"최대 1,048,576픽셀 영역만 지원합니다.");return;}
            let project=if state.params.project{project_colors(palette.colors(),state.params.count)}else{vec![]};
            if state.params.project&&project.is_empty(){state.invalidate();ui.weak("프로젝트 팔레트에 색상을 추가하세요.");return;}
            if state.params.project{ui.weak("저장 순서대로 최대 개수 사용 · RGB 중복/완전 투명 색 제외");}
            let key=Key{source,params:state.params,project};
            if state.key.as_ref()!=Some(&key){state.invalidate();}
            let refresh=ui.button("미리보기 갱신").clicked();let auto=area<=65536;
            if state.key.is_none()&&(refresh||auto){
                if let Some(im)=q.crop(&self.stack.layers[source.active].pixels){
                    let colors=if state.params.project{key.project.clone()}else{automatic(&im,state.params.count)};
                    if let Some(result)=quantize(&im,&colors,state.params){
                        let local=Region{x:0,y:0,w:q.w,h:q.h};
                        pixel_effects::upload(ui,&mut state.before,"quant-before",&pixel_effects::sample(&im,local));
                        pixel_effects::upload(ui,&mut state.after,"quant-after",&pixel_effects::sample(&result,local));
                        state.result=Some(result);state.colors=colors;
                    }
                    state.key=Some(key.clone());
                }
            }
            if !auto{ui.weak("큰 영역은 수동 갱신으로 계산합니다.");}
            if !state.colors.is_empty(){
                ui.label(format!("사용 팔레트: {}색",state.colors.len()));
                ui.horizontal_wrapped(|ui|{for &c in &state.colors{
                    let(rect,r)=ui.allocate_exact_size(egui::Vec2::splat(16.),egui::Sense::hover());
                    ui.painter_at(rect).rect_filled(rect,2.,Color32::from_rgb(c[0],c[1],c[2]));r.on_hover_text(format!("#{:02X}{:02X}{:02X}",c[0],c[1],c[2]));
                }});
                let side=((ui.available_width()-24.)/2.).clamp(48.,160.);
                ui.horizontal_wrapped(|ui|{
                    ui.vertical(|ui|{ui.label("적용 전");if let Some(t)=&state.before{pixel_effects::show_texture(ui,t,side);}});
                    ui.vertical(|ui|{ui.label("적용 후");if let Some(t)=&state.after{pixel_effects::show_texture(ui,t,side);}});
                });
            }else if state.key.is_some(){ui.weak("색상이 있는 픽셀이 없습니다.");}
            if ui.add_enabled(self.stack.editable()&&state.key.as_ref()==Some(&key)&&state.result.is_some(),egui::Button::new("양자화 적용 (실행 취소 1회)")).clicked(){
                if let Some(im)=state.result.as_ref(){changed=self.commit_filter(source,im);}
                if changed{state.invalidate();}
            }
        });self.quantize=state;changed
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn exact_small_palette_and_limit(){
        let im=RgbaImage::from_fn(4,1,|x,_|Rgba([x as u8*70,5,9,255]));
        let p=automatic(&im,4);assert_eq!(p.len(),4);assert_eq!(quantize(&im,&p,Params::default()).unwrap(),im);
        assert_eq!(automatic(&im,2).len(),2);assert!(automatic(&RgbaImage::new(2,2),8).is_empty());
    }
    #[test]fn histogram_deterministic(){
        let im=RgbaImage::from_fn(32,32,|x,y|Rgba([x as u8*8,y as u8*8,(x+y)as u8*4,255]));
        let p=automatic(&im,16);assert_eq!(p.len(),16);assert_eq!(p,automatic(&im,16));
    }
    #[test]fn project_dedup(){assert_eq!(project_colors(&[[1,2,3,0],[4,5,6,128],[4,5,6,255],[7,8,9,255]],2),vec![[4,5,6],[7,8,9]]);}
    #[test]fn modes_preserve_alpha_and_palette(){
        let im=RgbaImage::from_fn(16,4,|x,y|Rgba([x as u8*16,x as u8*16,x as u8*16,y as u8*80]));
        let pal=[[0;3],[255;3]];
        for dither in [Dither::None,Dither::Floyd,Dither::Bayer]{
            let p=Params{dither,..Default::default()};let out=quantize(&im,&pal,p).unwrap();
            assert_eq!(out,quantize(&im,&pal,p).unwrap());
            for(x,y,c)in out.enumerate_pixels(){let old=im.get_pixel(x,y);assert_eq!(c[3],old[3]);if old[3]==0{assert_eq!(c,old);}else{assert!(pal.contains(&[c[0],c[1],c[2]]));}}
        }
    }
    #[test]fn dither_strength_zero_and_pattern(){
        let im=RgbaImage::from_pixel(16,16,Rgba([128,128,128,255]));let pal=[[0;3],[255;3]];
        let plain=quantize(&im,&pal,Params::default()).unwrap();
        for dither in [Dither::Floyd,Dither::Bayer]{
            let out=quantize(&im,&pal,Params{dither,..Default::default()}).unwrap();
            assert!(out.pixels().any(|p|p[0]==0)&&out.pixels().any(|p|p[0]==255));
            assert_eq!(quantize(&im,&pal,Params{dither,strength:0,..Default::default()}).unwrap(),plain);
        }
    }
    #[test]fn selection_commit_undo(){
        let mut p=Pixel::new(RgbaImage::from_pixel(3,1,Rgba([100,100,100,150])));
        let before=p.image.clone();p.selection.region=Some(Region{x:1,y:0,w:1,h:1});
        let s=p.effect_source().unwrap();let crop=s.region.crop(&p.image).unwrap();let im=quantize(&crop,&[[0;3]],Params::default()).unwrap();
        assert!(p.commit_filter(s,&im));p.changed();assert_eq!(p.image.get_pixel(1,0).0,[0,0,0,150]);assert_eq!(p.image.get_pixel(0,0),before.get_pixel(0,0));
        assert!(p.restore(false));assert_eq!(p.image,before);
    }
}
