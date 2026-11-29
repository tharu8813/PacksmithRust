//! GUI sprite scaling metadata editor and bounded pixel-space preview.
use anyhow::{bail,Context,Result};
use eframe::egui::{self,Ui,Color32,TextureHandle,TextureOptions,Vec2};
use image::RgbaImage;
use serde_json::{Value,json};
const MAX_LOGICAL:u32=4096;
const MAX_TARGET:u32=512;
const MAX_SOURCE:u64=4*1024*1024;
const MAX_METADATA:u64=64*1024;
pub fn supported(name:&str)->bool{
    name.strip_prefix("assets/").and_then(|s|s.split_once('/')).is_some_and(|(ns,p)|!ns.is_empty()&&p.starts_with("textures/gui/sprites/")&&p.ends_with(".png.mcmeta"))
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Mode{Stretch,Tile,Nine}
impl Mode{fn key(self)->&'static str{match self{Self::Stretch=>"stretch",Self::Tile=>"tile",Self::Nine=>"nine_slice"}}}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct Scaling{mode:Mode,w:u32,h:u32,b:[u32;4],stretch_inner:bool}
impl Default for Scaling{fn default()->Self{Self{mode:Mode::Stretch,w:16,h:16,b:[2;4],stretch_inner:false}}}
fn number(v:&Value,min:u32)->Result<u32>{
    let n=v.as_u64().context("Expected nonnegative integer")?;
    if n<min as u64||n>MAX_LOGICAL as u64{bail!("Logical dimension outside editor limits");}Ok(n as u32)
}
fn object(v:&Value)->Result<&serde_json::Map<String,Value>>{v.as_object().context("Expected JSON object")}
pub(crate) fn parse(root:&Value)->Result<Scaling>{
    let root=object(root)?;
    let Some(gui)=root.get("gui")else{return Ok(Scaling::default());};
    let Some(v)=object(gui)?.get("scaling")else{return Ok(Scaling::default());};
    let o=object(v)?;
    let mode=match o.get("type").and_then(Value::as_str){Some("stretch")=>Mode::Stretch,Some("tile")=>Mode::Tile,Some("nine_slice")=>Mode::Nine,_=>bail!("Unknown or missing scaling type")};
    let mut s=Scaling{mode,..Default::default()};
    if mode!=Mode::Stretch{
        s.w=number(o.get("width").context("Missing width")?,1)?;
        s.h=number(o.get("height").context("Missing height")?,1)?;
    }
    if mode==Mode::Nine{
        let b=o.get("border").context("Missing border")?;
        if b.is_number(){s.b=[number(b,0)?;4];}
        else{let b=object(b)?;for (i,key) in ["left","top","right","bottom"].iter().enumerate(){s.b[i]=number(b.get(*key).with_context(||format!("Missing {key}"))?,0)?;}}
        s.stretch_inner=match o.get("stretch_inner"){None=>false,Some(v)=>v.as_bool().context("Invalid stretch_inner")?};
    }
    validate(s)?;Ok(s)
}
fn validate(s:Scaling)->Result<()>{
    if s.mode!=Mode::Stretch&&(s.w==0||s.h==0||s.w>MAX_LOGICAL||s.h>MAX_LOGICAL){bail!("Invalid logical size");}
    if s.mode==Mode::Nine&&(s.b[0].saturating_add(s.b[2])>=s.w||s.b[1].saturating_add(s.b[3])>=s.h){bail!("Nine-slice must have a positive inner region");}Ok(())
}
fn apply(root:&mut Value,s:Scaling)->Result<()>{
    validate(s)?;
    // Clone before editing so malformed existing sections cannot be overwritten.
    let mut next=root.clone();let r=next.as_object_mut().context("Invalid metadata root")?;
    let gui=r.entry("gui").or_insert_with(||json!({})).as_object_mut().context("Invalid gui section")?;
    let scale=gui.entry("scaling").or_insert_with(||json!({})).as_object_mut().context("Invalid scaling section")?;
    scale.insert("type".into(),json!(s.mode.key()));
    if s.mode!=Mode::Stretch{scale.insert("width".into(),json!(s.w));scale.insert("height".into(),json!(s.h));}
    if s.mode==Mode::Nine{
        // Preserve unknown keys on existing border objects and scalar representation if uniform.
        let uniform=s.b.iter().all(|n|*n==s.b[0]);
        if uniform&&!scale.get("border").is_some_and(Value::is_object){scale.insert("border".into(),json!(s.b[0]));}
        else{
            let b=scale.entry("border").or_insert_with(||json!({}));
            if !b.is_object(){*b=json!({});}
            let b=b.as_object_mut().unwrap();
            for (i,k) in ["left","top","right","bottom"].iter().enumerate(){b.insert((*k).into(),json!(s.b[i]));}
        }
        scale.insert("stretch_inner".into(),json!(s.stretch_inner));
    }
    // Keep unused known and unknown properties when switching modes.
    *root=next;Ok(())
}
fn stretched(i:u32,dst:u32,src:u32)->u32{((i as u64*src as u64)/dst.max(1)as u64)as u32}
fn axis(i:u32,dst:u32,src:u32,leading:u32,trailing:u32,stretch:bool)->u32{
    // For undersized targets retain outermost edge pixels and crop inner portions.
    let (a,b)=if leading+trailing<=dst{(leading,trailing)}else{(leading.min(dst/2),trailing.min(dst/2))};
    if i<a{return i;}
    if i>=dst-b{return src-(dst-i);}
    let inner=src-leading-trailing;let offset=i-a;let span=dst-a-b;
    leading+if stretch{stretched(offset,span,inner)}else{offset%inner}
}
pub(crate) fn render(source:&RgbaImage,s:Scaling,w:u32,h:u32)->Result<RgbaImage>{
    validate(s)?;
    let (sw,sh)=source.dimensions();
    if sw==0||sh==0||sw as u64*sh as u64>MAX_SOURCE||w==0||h==0||w>MAX_TARGET||h>MAX_TARGET{bail!("Preview size limit exceeded");}
    let mut out=RgbaImage::new(w,h);
    for (x,y,p) in out.enumerate_pixels_mut(){
        let (u,v,lw,lh)=match s.mode{
            Mode::Stretch=>(x,y,w,h),
            Mode::Tile=>(x%s.w,y%s.h,s.w,s.h),
            Mode::Nine=>(axis(x,w,s.w,s.b[0],s.b[2],s.stretch_inner),axis(y,h,s.h,s.b[1],s.b[3],s.stretch_inner),s.w,s.h),
        };
        *p=*source.get_pixel(stretched(u,lw,sw).min(sw-1),stretched(v,lh,sh).min(sh-1));
    }Ok(out)
}
/// Shared static sprite sidecar policy.
pub(crate) fn read_scaling<F:FnMut(&str,u64)->Result<Vec<u8>>>(name:&str,available:&std::collections::BTreeSet<String>,mut read:F)->Result<Scaling>{
    let meta=format!("{name}.mcmeta");
    if !supported(&meta){bail!("Not a GUI sprite");}
    if !available.contains(&meta){return Ok(Scaling::default());}
    let b=read(&meta,MAX_METADATA)?;
    if b.len()as u64>MAX_METADATA{bail!("GUI metadata exceeds size limit");}
    let v:Value=serde_json::from_slice(b.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&b))?;
    if v.get("animation").is_some(){bail!("Animated GUI sprite unsupported");}
    parse(&v)
}
/// Scale full sprite before progress clipping; preserve native stretch pixels.
pub(crate) fn scene_sprite(source:RgbaImage,s:Scaling,w:u32,h:u32)->Result<RgbaImage>{
    validate(s)?;
    let (sw,sh)=source.dimensions();
    if sw==0||sh==0||sw as u64*sh as u64>MAX_SOURCE||w==0||h==0||w>MAX_TARGET||h>MAX_TARGET{bail!("Scene sprite size limit exceeded");}
    if s.mode==Mode::Stretch{return Ok(source);}
    let density=if sw%s.w==0&&sh%s.h==0&&sw/s.w==sh/s.h{(sw/s.w).max(1)}else{1};
    let density=density.min(MAX_TARGET/w).min(MAX_TARGET/h).max(1);
    if density==1{return render(&source,s,w,h);}
    let mut scaled=s;scaled.w*=density;scaled.h*=density;for b in &mut scaled.b{*b*=density;}
    if validate(scaled).is_err(){return render(&source,s,w,h);}
    render(&source,scaled,w*density,h*density)
}
struct Draft{original:Value,settings:Scaling}
#[derive(Default)]
pub struct Preview{owner:Option<String>,draft:Option<Draft>,source:Option<RgbaImage>,texture:Option<TextureHandle>,rendered:Option<(Scaling,u32,u32)>,target:Option<(u32,u32)>,error:Option<String>}
impl Preview{
    pub fn clear(&mut self){*self=Self::default();}
    pub fn show(&mut self,ui:&mut Ui,name:&str,root:&mut Value,source:Option<&RgbaImage>){
        if self.owner.as_deref()!=Some(name){self.clear();self.owner=Some(name.to_owned());}
        crate::ui_kit::section(ui,"GUI 스프라이트 스케일링 편집기","🖥","GUI 스프라이트 스케일링 편집기",false,|ui|{
            let parsed=parse(root);
            if let Err(e)=&parsed{ui.colored_label(Color32::YELLOW,format!("메타데이터 오류: {e:#} · 전체 JSON 속성에서 수정"));self.draft=None;self.texture=None;return;}
            let current=parsed.unwrap();
            if self.draft.as_ref().is_some_and(|d|d.original!=*root){self.draft=None;self.error=Some("메타데이터가 변경되어 이전 설정 초안을 취소했습니다.".into());}
            let mut proposed=self.draft.as_ref().map(|d|d.settings).unwrap_or(current);
            ui.horizontal_wrapped(|ui|{
                ui.selectable_value(&mut proposed.mode,Mode::Stretch,"Stretch");
                ui.selectable_value(&mut proposed.mode,Mode::Tile,"Tile");
                ui.selectable_value(&mut proposed.mode,Mode::Nine,"Nine-Slice");
            });
            if proposed.mode!=Mode::Stretch{
                ui.horizontal(|ui|{
                    ui.label("논리 크기");ui.add(egui::DragValue::new(&mut proposed.w).range(1..=MAX_LOGICAL).prefix("W "));
                    ui.add(egui::DragValue::new(&mut proposed.h).range(1..=MAX_LOGICAL).prefix("H "));
                });
            }
            if proposed.mode==Mode::Nine{
                ui.horizontal_wrapped(|ui|{for (i,label) in ["왼쪽 ","위 ","오른쪽 ","아래 "].iter().enumerate(){ui.add(egui::DragValue::new(&mut proposed.b[i]).range(0..=MAX_LOGICAL).prefix(*label));}});
                ui.checkbox(&mut proposed.stretch_inner,"내부 늘리기 (해제 시 반복)");
            }
            if proposed!=current{self.draft=Some(Draft{original:root.clone(),settings:proposed});}else{self.draft=None;}
            let valid=validate(proposed);
            if let Err(e)=&valid{ui.colored_label(Color32::YELLOW,e.to_string());}
            ui.horizontal_wrapped(|ui|{
                if ui.add_enabled(valid.is_ok(),egui::Button::new("설정 적용")).clicked(){
                    match apply(root,proposed){Ok(())=>{self.draft=None;self.error=None;},Err(e)=>self.error=Some(format!("{e:#}"))}
                }
                if ui.add_enabled(self.draft.is_some(),egui::Button::new("설정 취소")).clicked(){self.draft=None;proposed=current;}
                ui.weak("적용 후 Ctrl+S · 기존 JSON 필드 유지");
            });
            // Require an open source PNG, explicitly refresh the preview snapshot.
            if source.is_none(){self.source=None;self.texture=None;self.rendered=None;ui.weak("PNG 탭을 먼저 열고 메타데이터 탭으로 돌아오세요.");return;}
            if root.get("animation").is_some(){self.source=None;self.texture=None;self.rendered=None;ui.weak("애니메이션 시트 스케일링 미리보기는 아직 지원하지 않습니다.");return;}
            if ui.button("열린 PNG 미리보기 갱신").clicked()||self.source.is_none(){
                self.source=None;self.texture=None;self.rendered=None;
                if let Some(im)=source.filter(|im|im.width()as u64*im.height()as u64<=MAX_SOURCE&&im.width()>0&&im.height()>0){self.source=Some(im.clone());self.error=None;}else{self.error=Some("원본 PNG 크기 한도 초과".into());}
            }
            let (w,h)=self.target.get_or_insert((160,48));
            ui.horizontal_wrapped(|ui|{
                ui.add(egui::Slider::new(w,1..=MAX_TARGET).text("대상 너비"));
                ui.add(egui::Slider::new(h,1..=MAX_TARGET).text("대상 높이"));
            });
            let key=(proposed,*w,*h);
            if validate(proposed).is_err(){self.texture=None;self.rendered=None;}
            else if self.rendered!=Some(key){
                if let Some(im)=&self.source{
                    match render(im,proposed,*w,*h){
                        Ok(im)=>{
                            let color=egui::ColorImage::from_rgba_unmultiplied([*w as usize,*h as usize],im.as_raw());
                            if let Some(tex)=&mut self.texture{tex.set(color,TextureOptions::NEAREST);}else{self.texture=Some(ui.ctx().load_texture("gui-scale-preview",color,TextureOptions::NEAREST));}
                            self.rendered=Some(key);
                        },
                        Err(e)=>{self.texture=None;self.rendered=None;self.error=Some(format!("{e:#}"));}
                    }
                }
            }
            if let Some(tex)=&self.texture{
                let zoom=(ui.available_width().max(1.)/(*w as f32)).min(300./(*h as f32)).min(4.);
                let size=Vec2::new(*w as f32,*h as f32)*zoom;
                let (rect,_)=ui.allocate_exact_size(size,egui::Sense::hover());let painter=ui.painter_at(rect);
                painter.rect_filled(rect,0.,Color32::from_gray(65));
                painter.image(tex.id(),rect,egui::Rect::from_min_max(egui::Pos2::ZERO,egui::pos2(1.,1.)),Color32::WHITE);
            }
            if let Some(e)=&self.error{ui.colored_label(Color32::YELLOW,e);}
            ui.weak("논리 픽셀 근사 미리보기 · 열린 PNG 스냅샷 · 작은 대상은 테두리 내부를 잘라냄");
        });
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn parse_and_apply_preserve_unknown_fields(){
        let mut v=json!({"other":7,"gui":{"custom":true,"scaling":{"type":"nine_slice","width":16,"height":12,"border":{"left":2,"top":3,"right":4,"bottom":1,"unknown":9},"extra":"keep"}}});
        let mut s=parse(&v).unwrap();assert_eq!(s.b,[2,3,4,1]);s.b[0]=1;apply(&mut v,s).unwrap();
        assert_eq!(v["gui"]["scaling"]["border"]["unknown"],9);assert_eq!(v["gui"]["scaling"]["extra"],"keep");assert_eq!(v["other"],7);
        assert_eq!(parse(&v).unwrap(),s);
        let original=v.clone();s.b[0]=16;assert!(apply(&mut v,s).is_err());assert_eq!(v,original);
    }
    #[test]fn stretch_tile_and_nine_slice_corners(){
        let im=RgbaImage::from_fn(4,4,|x,y|image::Rgba([x as u8,y as u8,0,255]));
        let stretch=render(&im,Scaling::default(),8,8).unwrap();assert_eq!(stretch.get_pixel(7,7),im.get_pixel(3,3));
        let mut s=Scaling{mode:Mode::Tile,w:4,h:4,b:[1;4],stretch_inner:false};
        let tile=render(&im,s,9,9).unwrap();assert_eq!(tile.get_pixel(4,4),im.get_pixel(0,0));
        s.mode=Mode::Nine;let n=render(&im,s,9,9).unwrap();
        assert_eq!(n.get_pixel(0,0),im.get_pixel(0,0));assert_eq!(n.get_pixel(8,8),im.get_pixel(3,3));assert_eq!(n.get_pixel(3,3),im.get_pixel(1,1));
        let tiny=render(&im,s,2,2).unwrap();assert_eq!(tiny.get_pixel(1,1),im.get_pixel(3,3));
        s.stretch_inner=true;let n=render(&im,s,8,8).unwrap();assert_eq!(n.get_pixel(4,4),im.get_pixel(2,2));
    }
    #[test]fn scene_density_and_asymmetric_border(){
        let im=RgbaImage::from_fn(8,8,|x,y|image::Rgba([x as u8,y as u8,0,255]));
        assert_eq!(scene_sprite(im.clone(),Scaling::default(),4,4).unwrap(),im);
        let s=Scaling{mode:Mode::Tile,w:4,h:4,b:[1;4],stretch_inner:false};
        let out=scene_sprite(im.clone(),s,12,4).unwrap();
        assert_eq!(out.dimensions(),(24,8));assert_eq!(out.get_pixel(8,3),im.get_pixel(0,3));
        let s=Scaling{mode:Mode::Nine,w:4,h:4,b:[3,1,0,1],stretch_inner:true};
        assert_eq!(render(&im,s,4,4).unwrap().get_pixel(2,0),im.get_pixel(4,0));
    }
    #[test]fn static_sidecar_policy(){
        let name="assets/mod/textures/gui/sprites/button.png";let meta=format!("{name}.mcmeta");
        assert_eq!(read_scaling(name,&Default::default(),|_,_|bail!("unexpected")).unwrap(),Scaling::default());
        let names=std::collections::BTreeSet::from([meta.clone()]);
        assert!(read_scaling(name,&names,|_,_|Ok(br#"{"animation":{}}"#.to_vec())).is_err());
        assert!(read_scaling(name,&names,|_,_|Ok(vec![0;MAX_METADATA as usize+1])).is_err());
        let s=read_scaling(name,&names,|p,n|{assert_eq!(p,meta);assert_eq!(n,MAX_METADATA);Ok(br#"{"gui":{"scaling":{"type":"tile","width":4,"height":4}}}"#.to_vec())}).unwrap();assert_eq!(s.mode,Mode::Tile);
    }
    #[test]fn malformed_metadata_and_bounds(){
        for v in [json!({"gui":false}),json!({"gui":{"scaling":{"type":"tile","width":0,"height":4}}}),json!({"gui":{"scaling":{"type":"nine_slice","width":4,"height":4,"border":2}}})]{assert!(parse(&v).is_err());}
        assert!(render(&RgbaImage::new(1,1),Scaling::default(),513,1).is_err());
        assert!(supported("assets/minecraft/textures/gui/sprites/widget/button.png.mcmeta"));assert!(!supported("assets/minecraft/textures/gui/widgets.png.mcmeta"));
    }
}
