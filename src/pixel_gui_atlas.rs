//! Inspect a single GUI texture using the existing pixel editor's live composite.
//! Presets are explicitly legacy layout conventions, never guessed for arbitrary PNGs.
use super::{Pixel,Tool,pixel_selection::Region};
use eframe::egui::{self,Ui,Color32,Pos2,Rect,Vec2,Stroke,StrokeKind,TextureOptions};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Placement{Center,Bottom,BottomSelection}
#[derive(Clone,Copy,Debug)]
struct Preset{label:&'static str,region:Region,logical:(u32,u32),placement:Placement}
fn gui_tail(name:&str)->Option<&str>{
    let (ns,path)=name.strip_prefix("assets/")?.split_once('/')?;
    if ns.is_empty(){return None;}
    path.strip_prefix("textures/gui/")?.strip_suffix(".png")
}
fn scaled(base:Region,dims:(u32,u32))->Option<Region>{
    // Classic atlases use a 256x256 logical image, including integer HD packs.
    if dims.0!=dims.1||dims.0<256||dims.0%256!=0{return None;}
    let k=dims.0/256;
    let r=Region{x:base.x.checked_mul(k)?,y:base.y.checked_mul(k)?,w:base.w.checked_mul(k)?,h:base.h.checked_mul(k)?};
    r.fits(dims).then_some(r)
}
fn presets(tail:&str,dims:(u32,u32))->Vec<Preset>{
    let mut out=vec![];
    let mut add=|label,base:Region,placement|{
        if let Some(region)=scaled(base,dims){out.push(Preset{label,region,logical:(base.w,base.h),placement});}
    };
    match tail{
        "container/inventory"|"container/crafting_table"|"container/furnace"|"container/blast_furnace"|"container/smoker"|"container/dispenser"|"container/hopper"|"container/anvil"|"container/brewing_stand"=>{
            // Hopper has a shorter standard panel than other listed containers.
            let h=if tail=="container/hopper"{133}else{166};
            add("기본 컨테이너 배경",Region{x:0,y:0,w:176,h},Placement::Center);
        },
        "widgets"=>{
            add("핫바 배경",Region{x:0,y:0,w:182,h:22},Placement::Bottom);
            add("핫바 선택 테두리",Region{x:0,y:22,w:24,h:24},Placement::BottomSelection);
        },
        "sprites/hud/hotbar"=>{
            // Standalone sprites use the full texture; logical geometry is fixed by the game.
            out.push(Preset{label:"핫바 스프라이트",region:Region{x:0,y:0,w:dims.0,h:dims.1},logical:(182,22),placement:Placement::Bottom});
        },
        "sprites/hud/hotbar_selection"=>{
            out.push(Preset{label:"핫바 선택 스프라이트",region:Region{x:0,y:0,w:dims.0,h:dims.1},logical:(24,24),placement:Placement::BottomSelection});
        },
        _=>{},
    }
    out
}
fn uv(r:Region,dims:(u32,u32))->Rect{
    Rect::from_min_max(egui::pos2(r.x as f32/dims.0 as f32,r.y as f32/dims.1 as f32),egui::pos2((r.x+r.w)as f32/dims.0 as f32,(r.y+r.h)as f32/dims.1 as f32))
}
fn point(rect:Rect,pos:Pos2,dims:(u32,u32))->(u32,u32){
    let x=((pos.x-rect.left())/rect.width().max(f32::EPSILON)).clamp(0.,1.);
    let y=((pos.y-rect.top())/rect.height().max(f32::EPSILON)).clamp(0.,1.);
    (((x*dims.0 as f32).floor()as u32).min(dims.0-1),((y*dims.1 as f32).floor()as u32).min(dims.1-1))
}
fn between(a:(u32,u32),b:(u32,u32))->Region{
    Region{x:a.0.min(b.0),y:a.1.min(b.1),w:a.0.abs_diff(b.0)+1,h:a.1.abs_diff(b.1)+1}
}
fn place(screen:Rect,logical:(u32,u32),placement:Placement,scale:f32,slot:u32)->Rect{
    let size=Vec2::new(logical.0 as f32,logical.1 as f32)*scale;
    let min=match placement{
        Placement::Center=>screen.center()-size/2.,
        Placement::Bottom=>egui::pos2(screen.center().x-size.x/2.,screen.bottom()-size.y),
        Placement::BottomSelection=>egui::pos2(screen.center().x+(-92.+20.*slot.min(8)as f32)*scale,screen.bottom()-23.*scale),
    };Rect::from_min_size(min,size)
}
#[derive(Default)]
pub(super) struct Atlas{dims:Option<(u32,u32)>,region:Option<Region>,anchor:Option<(u32,u32)>,preset:Option<usize>,slot:u32}
impl Atlas{
    fn sync(&mut self,dims:(u32,u32)){
        if self.dims!=Some(dims){self.dims=Some(dims);self.region=None;self.anchor=None;self.preset=None;}
    }
    fn show(&mut self,ui:&mut Ui,tail:&str,dims:(u32,u32),texture:egui::TextureId)->Option<Region>{
        self.sync(dims);
        let presets=presets(tail,dims);
        if self.preset.is_some_and(|i|i>=presets.len()){self.preset=None;}
        ui.weak(format!("{} × {} px · 드래그로 픽셀 영역 선택",dims.0,dims.1));
        ui.horizontal_wrapped(|ui|{
            if ui.button("전체 영역").clicked(){self.region=Some(Region{x:0,y:0,w:dims.0,h:dims.1});self.preset=None;self.anchor=None;}
            for (i,p) in presets.iter().enumerate(){
                if ui.selectable_label(self.preset==Some(i),p.label).clicked(){self.region=Some(p.region);self.preset=Some(i);self.anchor=None;}
            }
            if ui.button("선택 해제").clicked(){self.region=None;self.preset=None;self.anchor=None;}
        });
        let scale=(ui.available_width().min(480.).max(1.)/dims.0 as f32).min(320./dims.1 as f32).min(8.);
        let size=Vec2::new(dims.0 as f32,dims.1 as f32)*scale;
        let (rect,response)=ui.allocate_exact_size(size,egui::Sense::click_and_drag());
        let painter=ui.painter_at(rect);
        painter.rect_filled(rect,0.,Color32::from_gray(55));
        // Bound checkerboard work independently of source dimensions.
        let step=12.;let cols=(rect.width()/step).ceil()as usize;let rows=(rect.height()/step).ceil()as usize;
        for y in 0..rows{for x in 0..cols{if (x+y)%2==0{
            painter.rect_filled(Rect::from_min_size(rect.min+Vec2::new(x as f32,y as f32)*step,Vec2::splat(step)).intersect(rect),0.,Color32::from_gray(90));
        }}}
        painter.image(texture,rect,Rect::from_min_max(Pos2::ZERO,egui::pos2(1.,1.)),Color32::WHITE);
        if response.drag_started(){
            if let Some(pos)=ui.input(|i|i.pointer.press_origin()).or(response.interact_pointer_pos()){
                self.anchor=Some(point(rect,pos,dims));self.preset=None;
            }
        }
        if response.dragged()||response.drag_stopped(){
            if let (Some(a),Some(pos))=(self.anchor,response.interact_pointer_pos()){self.region=Some(between(a,point(rect,pos,dims)));}
        }
        if response.drag_stopped(){self.anchor=None;}
        if response.clicked(){if let Some(pos)=response.interact_pointer_pos(){
            let p=point(rect,pos,dims);self.region=Some(between(p,p));self.preset=None;self.anchor=None;
        }}
        let mut apply=None;
        if let Some(r)=self.region.filter(|r|r.fits(dims)){
            let q=uv(r,dims);
            let highlight=Rect::from_min_max(rect.min+q.min.to_vec2()*rect.size(),rect.min+q.max.to_vec2()*rect.size());
            painter.rect_stroke(highlight,0.,Stroke::new(1.5,Color32::LIGHT_BLUE),StrokeKind::Inside);
            ui.horizontal_wrapped(|ui|{
                ui.label(format!("X {} · Y {} · W {} · H {}",r.x,r.y,r.w,r.h));
                if ui.button("픽셀 편집 영역으로 선택").clicked(){apply=Some(r);}
            });
            let zoom=(ui.available_width().min(400.).max(1.)/r.w as f32).min(180./r.h as f32).min(12.);
            let (crop,_)=ui.allocate_exact_size(Vec2::new(r.w as f32,r.h as f32)*zoom,egui::Sense::hover());
            let painter=ui.painter_at(crop);painter.rect_filled(crop,0.,Color32::from_gray(65));painter.image(texture,crop,q,Color32::WHITE);
            if let Some(p)=self.preset.and_then(|i|presets.get(i)){
                ui.weak("단일 텍스처 화면 배치 미리보기 · 실제 게임 렌더링 아님");
                if p.placement==Placement::BottomSelection{ui.add(egui::Slider::new(&mut self.slot,0..=8).text("핫바 슬롯"));}
                let w=ui.available_width().min(480.).max(1.);
                let (screen,_)=ui.allocate_exact_size(Vec2::new(w,w*9./16.),egui::Sense::hover());
                let painter=ui.painter_at(screen);painter.rect_filled(screen,0.,Color32::from_rgb(36,47,58));
                let scale=(screen.width()/320.).min(screen.height()/180.);
                if p.placement==Placement::BottomSelection{
                    let guide=place(screen,(182,22),Placement::Bottom,scale,0);
                    painter.rect_stroke(guide,0.,Stroke::new(1.,Color32::GRAY),StrokeKind::Inside);
                }
                painter.image(texture,place(screen,p.logical,p.placement,scale,self.slot),q,Color32::WHITE);
            }
        }
        apply
    }
}
impl Pixel{
    pub fn gui_atlas_ui(&mut self,ui:&mut Ui,name:&str){
        let Some(tail)=gui_tail(name)else{return;};
        crate::ui_kit::section(ui,"GUI / HUD 아틀라스 검사 및 화면 배치","🖥","GUI / HUD 아틀라스 검사 및 화면 배치",false,|ui|{
            let dims=self.image.dimensions();
            if dims.0==0||dims.1==0{return;}
            if self.refresh||self.tex.is_none(){
                let im=egui::ColorImage::from_rgba_unmultiplied([dims.0 as usize,dims.1 as usize],self.image.as_raw());
                if let Some(t)=&mut self.tex{t.set(im,TextureOptions::NEAREST);}else{self.tex=Some(ui.ctx().load_texture("pixel-editor",im,TextureOptions::NEAREST));}
                self.refresh=false;
            }
            let texture=self.tex.as_ref().unwrap().id();
            if let Some(r)=self.gui_atlas.show(ui,tail,dims,texture){
                self.selection.cancel_gesture();self.selection.region=Some(r);self.tool=Tool::Select;self.shape=None;self.last=None;
            }
            ui.weak("레거시 256² 아틀라스와 정수배 HD 프리셋만 지원. 개별 스프라이트는 전체 영역을 선택할 수 있습니다.");
        });
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn legacy_presets_scale_exactly_and_reject_nonstandard_atlases(){
        let p=presets("widgets",(512,512));assert_eq!(p.len(),2);
        assert_eq!(p[0].region,Region{x:0,y:0,w:364,h:44});assert_eq!(p[0].logical,(182,22));
        assert!(presets("widgets",(512,256)).is_empty());assert!(presets("widgets",(300,300)).is_empty());
        assert_eq!(presets("container/hopper",(256,256))[0].region.h,133);
        assert!(presets("unknown",(256,256)).is_empty());
    }
    #[test]fn modern_sprite_whole_texture_and_safe_names(){
        let p=presets("sprites/hud/hotbar",(364,44));assert_eq!(p[0].region,Region{x:0,y:0,w:364,h:44});
        assert_eq!(gui_tail("assets/custom/textures/gui/sprites/hud/hotbar.png"),Some("sprites/hud/hotbar"));
        assert!(gui_tail("assets/custom/textures/block/stone.png").is_none());
        assert!(gui_tail("assets/custom/textures/gui/widgets.png.mcmeta").is_none());
    }
    #[test]fn frame_mapping_and_reverse_drag_are_bounded(){
        let screen=Rect::from_min_size(Pos2::ZERO,Vec2::new(320.,180.));
        let d=(256,256);assert_eq!(point(screen,egui::pos2(320.,180.),d),(255,255));
        assert_eq!(point(screen,egui::pos2(-50.,-50.),d),(0,0));
        assert_eq!(between((20,30),(10,10)),Region{x:10,y:10,w:11,h:21});
        let r=place(screen,(176,166),Placement::Center,1.,0);assert_eq!(r.center(),screen.center());
        let r=place(screen,(182,22),Placement::Bottom,1.,0);assert_eq!(r.bottom(),180.);
        assert_eq!(place(screen,(24,24),Placement::BottomSelection,1.,8).left(),228.);
    }
}
