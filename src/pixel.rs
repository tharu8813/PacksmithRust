use eframe::egui::{self,Color32,RichText,TextureHandle,TextureOptions,Vec2,Ui};
use crate::ui_kit::{self,Action};
use image::{Rgba,RgbaImage};
use std::{collections::VecDeque,sync::Arc};
#[path="layer_store.rs"]
mod layer_store;
#[path="pixel_selection.rs"]
mod pixel_selection;
#[path="pixel_move_preview.rs"]
mod pixel_move_preview;
#[path="pixel_shapes.rs"]
mod pixel_shapes;
#[path="pixel_palette.rs"]
mod pixel_palette;
#[path="pixel_shortcuts.rs"]
mod pixel_shortcuts;
#[path="pixel_effects.rs"]
mod pixel_effects;
#[path="pixel_filters.rs"]
mod pixel_filters;
#[path="pixel_quantize.rs"]
mod pixel_quantize;
#[path="pixel_pbr.rs"]
mod pixel_pbr;
#[path="pixel_sheet.rs"]
mod pixel_sheet;
#[path="pixel_gui_atlas.rs"]
mod pixel_gui_atlas;
#[path="pixel_sheet_structure.rs"]
mod pixel_sheet_structure;
pub(crate) use pixel_sheet_structure::Action as SheetRequest;
pub use pixel_palette::Palette;
pub use pixel_selection::Clipboard;
const MAX_LAYERS:usize=32;
const LIVE_BYTES:usize=128*1024*1024;
const HISTORY_BYTES:usize=128*1024*1024;
const HISTORY_STEPS:usize=32;

#[derive(Clone,Debug)]
struct Layer{
    name:String,visible:bool,locked:bool,opacity:u8,pixels:Arc<RgbaImage>,
}
impl Layer{
    fn new(name:String,pixels:RgbaImage)->Self{Self{name,visible:true,locked:false,opacity:255,pixels:Arc::new(pixels)}}
}
#[derive(Clone,Debug)]
struct Stack{layers:Vec<Layer>,active:usize,revision:u64}
impl Stack{
    fn new(image:RgbaImage)->Self{Self{layers:vec![Layer::new("원본".into(),image)],active:0,revision:0}}
    fn dims(&self)->(u32,u32){self.layers[0].pixels.dimensions()}
    fn bytes(&self)->usize{self.layers.iter().map(|l|l.pixels.as_raw().len()).sum()}
    fn allowed(w:u32,h:u32,n:usize)->bool{
        w>0&&h>0&&w<=4096&&h<=4096&&n>0&&n<=MAX_LAYERS&&(w as u64*h as u64*4*n as u64)<=LIVE_BYTES as u64
    }
    fn can_add(&self)->bool{let(w,h)=self.dims();Self::allowed(w,h,self.layers.len()+1)}
    fn editable(&self)->bool{let l=&self.layers[self.active];l.visible&&!l.locked}
    fn active_mut(&mut self)->&mut RgbaImage{Arc::make_mut(&mut self.layers[self.active].pixels)}
    fn composite(&self)->RgbaImage{compose(&self.layers,self.dims())}
    fn merge_down(&mut self)->bool{
        let i=self.active;if i==0||!self.layers[i].visible||!self.layers[i-1].visible||self.layers[i].locked||self.layers[i-1].locked{return false;}
        let image=compose(&self.layers[i-1..=i],self.dims());
        let name=self.layers[i-1].name.clone();
        self.layers[i-1]=Layer::new(name,image);self.layers.remove(i);self.active=i-1;true
    }
}
// Integer straight-alpha source-over with round-to-nearest, including alpha.
fn over(dst:&mut Rgba<u8>,src:Rgba<u8>){
    let sa=src[3]as u32;let da=dst[3]as u32;
    if sa==0{return;}if sa==255||da==0{*dst=src;return;}
    let a=sa*255+da*(255-sa);
    for k in 0..3{
        let c=src[k]as u32*sa*255+dst[k]as u32*da*(255-sa);
        dst[k]=((c+a/2)/a)as u8;
    }
    dst[3]=((a+127)/255)as u8;
}
fn compose(layers:&[Layer],dims:(u32,u32))->RgbaImage{
    let mut visible=layers.iter().filter(|l|l.visible&&l.opacity>0);
    let Some(first)=visible.next()else{return RgbaImage::new(dims.0,dims.1);};
    // A lone opaque-opacity layer is a byte-exact copy, including hidden RGB.
    let mut image=first.pixels.as_ref().clone();
    if first.opacity!=255{for p in image.pixels_mut(){p[3]=((p[3]as u16*first.opacity as u16+127)/255)as u8;}}
    for layer in visible{
        for (dst,src) in image.pixels_mut().zip(layer.pixels.pixels()){
            if src[3]==0{continue;}
            let mut p=*src;p[3]=((p[3]as u16*layer.opacity as u16+127)/255)as u8;
            if p[3]!=0{over(dst,p);}
        }
    }
    image
}
// Same straight-alpha rules as full composition, restricted to the edited
// rectangle. Preserve the first visible layer's hidden RGB even at alpha 0.
type DirtyRect=pixel_selection::Region;
fn union_rect(a:Option<DirtyRect>,b:DirtyRect)->DirtyRect{
    let Some(a)=a else{return b;};
    let x=a.x.min(b.x);let y=a.y.min(b.y);
    DirtyRect{x,y,w:(a.x+a.w).max(b.x+b.w)-x,h:(a.y+a.h).max(b.y+b.h)-y}
}
fn compose_region(layers:&[Layer],image:&mut RgbaImage,region:DirtyRect){
    debug_assert!(region.fits(image.dimensions()));
    let mut visible=layers.iter().filter(|l|l.visible&&l.opacity>0);
    if let Some(first)=visible.next(){
        for y in region.y..region.y+region.h{for x in region.x..region.x+region.w{
            let mut p=*first.pixels.get_pixel(x,y);
            if first.opacity!=255{p[3]=((p[3]as u16*first.opacity as u16+127)/255)as u8;}
            image.put_pixel(x,y,p);
        }}
        for layer in visible{
            for y in region.y..region.y+region.h{for x in region.x..region.x+region.w{
                let mut p=*layer.pixels.get_pixel(x,y);
                if p[3]==0{continue;}
                p[3]=((p[3]as u16*layer.opacity as u16+127)/255)as u8;
                if p[3]!=0{over(image.get_pixel_mut(x,y),p);}
            }}
        }
    }else{
        region.erase(image);
    }
}
fn trim(history:&mut Vec<Stack>){
    // Conservative logical byte accounting even when Arc snapshots share memory.
    while history.len()>HISTORY_STEPS||history.iter().map(Stack::bytes).sum::<usize>()>HISTORY_BYTES{history.remove(0);}
}
#[derive(Clone,Copy,PartialEq)]enum Tool{Pen,Eraser,Fill,Pick,Select,Move,Line,Rectangle,RectangleFilled,Ellipse,EllipseFilled}
pub struct Pixel{
    pub image:RgbaImage,stack:Stack,tex:Option<TextureHandle>,refresh:bool,dirty_upload:Option<DirtyRect>,
    tool:Tool,color:[u8;4],zoom:f32,brush:u32,grid:bool,last:Option<(u32,u32)>,hover:Option<(u32,u32)>,
    undo:Vec<Stack>,redo:Vec<Stack>,width:u32,height:u32,serial:u64,saved_revision:u64,selection:pixel_selection::Selection,shape:Option<pixel_shapes::Gesture>,color_edit:pixel_palette::ColorEdit,outline_width:u32,effects:pixel_effects::Effects,filters:pixel_filters::Filters,quantize:pixel_quantize::Quantize,sheet:pixel_sheet::Sheet,structural_history:pixel_sheet_structure::History,batch:pixel_sheet_structure::BatchControl,pbr:pixel_pbr::Pbr,gui_atlas:pixel_gui_atlas::Atlas,
}
impl Pixel{
    pub fn new(image:RgbaImage)->Self{
        let(width,height)=image.dimensions();
        Self{stack:Stack::new(image.clone()),image,tex:None,refresh:true,dirty_upload:None,tool:Tool::Pen,color:[255;4],zoom:12.,brush:1,grid:true,last:None,hover:None,undo:vec![],redo:vec![],width,height,serial:0,saved_revision:0,selection:Default::default(),shape:None,color_edit:Default::default(),outline_width:1,effects:Default::default(),filters:Default::default(),quantize:Default::default(),sheet:Default::default(),structural_history:Default::default(),batch:Default::default(),pbr:Default::default(),gui_atlas:Default::default()}
    }
    pub fn mark_replaced(&mut self){self.serial=self.serial.wrapping_add(1);self.stack.revision=self.serial;self.pbr.invalidate();}
    pub fn mark_saved(&mut self){self.saved_revision=self.stack.revision;}
    pub fn layer_dirty(&self)->bool{self.stack.revision!=self.saved_revision}
    pub fn has_editable_layers(&self)->bool{
        self.stack.layers.len()!=1||self.stack.layers[0].opacity!=255||!self.stack.layers[0].visible||self.stack.layers[0].locked||self.stack.layers[0].name!="원본"
    }
    fn snapshot(&mut self){
        self.shape=None;self.selection.cancel_gesture();self.undo.push(self.stack.clone());trim(&mut self.undo);self.redo.clear();
        self.serial=self.serial.wrapping_add(1);self.stack.revision=self.serial;
    }
    fn changed(&mut self){self.image=self.stack.composite();self.refresh=true;self.dirty_upload=None;self.sheet.invalidate();self.pbr.invalidate();}
    fn changed_region(&mut self,region:DirtyRect){
        if self.image.dimensions()!=self.stack.dims()||!region.fits(self.image.dimensions()){self.changed();return;}
        compose_region(&self.stack.layers,&mut self.image,region);
        if !self.refresh{self.dirty_upload=Some(union_rect(self.dirty_upload,region));}
        self.sheet.invalidate();self.pbr.invalidate();
    }
    fn upload_canvas(&mut self,ctx:&egui::Context){
        if self.refresh||self.tex.is_none(){
            let im=egui::ColorImage::from_rgba_unmultiplied([self.image.width()as usize,self.image.height()as usize],self.image.as_raw());
            if let Some(t)=&mut self.tex{t.set(im,TextureOptions::NEAREST);}else{self.tex=Some(ctx.load_texture("pixel-editor",im,TextureOptions::NEAREST));}
            self.refresh=false;self.dirty_upload=None;
        }else if let Some(region)=self.dirty_upload.take(){
            if !region.fits(self.image.dimensions()){
                self.refresh=true;self.upload_canvas(ctx);return;
            }
            let crop=image::imageops::crop_imm(&self.image,region.x,region.y,region.w,region.h).to_image();
            let im=egui::ColorImage::from_rgba_unmultiplied([region.w as usize,region.h as usize],crop.as_raw());
            if let Some(t)=&mut self.tex{t.set_partial([region.x as usize,region.y as usize],im,TextureOptions::NEAREST);}
        }
    }
    fn restore(&mut self,redo:bool)->bool{
        let (from,to)=if redo{(&mut self.redo,&mut self.undo)}else{(&mut self.undo,&mut self.redo)};
        let Some(stack)=from.pop()else{return false;};
        to.push(std::mem::replace(&mut self.stack,stack));trim(to);
        (self.width,self.height)=self.stack.dims();self.last=None;self.selection.clear();self.shape=None;self.changed();true
    }
    fn layer_ui(&mut self,ui:&mut Ui)->bool{
        let mut changed=false;
        ui_kit::section(ui,"pixel_layers","☰","레이어",true,|ui|{
            ui.weak("위쪽 레이어가 앞에 표시됩니다. 저장하면 합성 PNG와 프로젝트 전용 레이어 데이터가 함께 저장됩니다.");
            let active=self.stack.active;
            egui::ScrollArea::vertical().id_salt("pixel_layer_list").max_height(144.).show(ui,|ui|{
                for i in (0..self.stack.layers.len()).rev(){
                    let layer=&self.stack.layers[i];
                    ui.horizontal_wrapped(|ui|{
                        if ui.selectable_label(active==i,&layer.name).clicked(){self.stack.active=i;self.last=None;self.selection.cancel_gesture();self.shape=None;}
                        ui.weak(format!("{} · {} · {}%",if layer.visible{"표시"}else{"숨김"},if layer.locked{"잠금"}else{"편집"},(layer.opacity as u32*100+127)/255));
                    });
                }
            });
            let i=self.stack.active;let layer=&self.stack.layers[i];
            let mut visible=layer.visible;let mut locked=layer.locked;let mut opacity=layer.opacity;let mut name=layer.name.clone();
            let mut edit=false;
            ui.horizontal_wrapped(|ui|{
                edit|=ui.checkbox(&mut visible,"표시").changed();
                edit|=ui.checkbox(&mut locked,"잠금").changed();
                edit|=ui.add(egui::Slider::new(&mut opacity,0..=255).text("불투명도")).changed();
                edit|=ui.add(egui::TextEdit::singleline(&mut name).desired_width(110.).char_limit(80)).changed();
            });
            if edit{
                self.snapshot();let layer=&mut self.stack.layers[i];layer.visible=visible;layer.locked=locked;layer.opacity=opacity;layer.name=name;changed=true;self.last=None;
            }
            let mut op=0;
            let len=self.stack.layers.len();
            ui.horizontal_wrapped(|ui|{
                if ui.add_enabled(self.stack.can_add(),egui::Button::new("+ 레이어")).clicked(){op=1;}
                if ui.add_enabled(self.stack.can_add(),egui::Button::new("복제")).clicked(){op=2;}
                if ui.add_enabled(i+1<len,egui::Button::new("위로")).clicked(){op=3;}
                if ui.add_enabled(i>0,egui::Button::new("아래로")).clicked(){op=4;}
                if ui.add_enabled(len>1&&!self.stack.layers[i].locked,egui::Button::new("삭제")).clicked(){op=5;}
                let merge=i>0&&self.stack.layers[i].visible&&self.stack.layers[i-1].visible&&!self.stack.layers[i].locked&&!self.stack.layers[i-1].locked;
                if ui.add_enabled(merge,egui::Button::new("아래와 병합")).clicked(){op=6;}
            });
            if op!=0{
                self.snapshot();self.last=None;self.selection.cancel_gesture();changed=true;
                match op{
                    1=>{let(w,h)=self.stack.dims();self.stack.layers.insert(i+1,Layer::new(format!("레이어 {}",len+1),RgbaImage::new(w,h)));self.stack.active=i+1;},
                    2=>{let mut copy=self.stack.layers[i].clone();copy.name=format!("{} 복제",copy.name);self.stack.layers.insert(i+1,copy);self.stack.active=i+1;},
                    3=>{self.stack.layers.swap(i,i+1);self.stack.active=i+1;},
                    4=>{self.stack.layers.swap(i,i-1);self.stack.active=i-1;},
                    5=>{self.stack.layers.remove(i);self.stack.active=i.min(len-2);},
                    6=>{self.stack.merge_down();},
                    _=>{}
                }
            }
            if !self.stack.can_add(){ui.weak("레이어 수 / 128 MiB 편집 이미지 한도 도달");}
            if !self.stack.editable(){ui.colored_label(Color32::YELLOW,"선택 레이어가 숨겨져 있거나 잠겨 있어 그릴 수 없습니다.");}
        });changed
    }
    fn mark(&mut self,x:u32,y:u32)->Option<DirtyRect>{
        let color=if self.tool==Tool::Eraser{[0;4]}else{self.color};
        let r=(self.brush as i32-1)/2;let brush=self.brush;let region=self.selection.region;let image=self.stack.active_mut();
        let mut dirty=None;
        for yy in 0..brush as i32{for xx in 0..brush as i32{
            let(a,b)=(x as i32+xx-r,y as i32+yy-r);
            if a>=0&&b>=0&&(a as u32)<image.width()&&(b as u32)<image.height()&&region.is_none_or(|q|q.contains(a as u32,b as u32)){
                let(a,b)=(a as u32,b as u32);
                if *image.get_pixel(a,b)!=Rgba(color){
                    image.put_pixel(a,b,Rgba(color));dirty=Some(union_rect(dirty,DirtyRect{x:a,y:b,w:1,h:1}));
                }
            }
        }}
        dirty
    }
    fn fill(&mut self,x:u32,y:u32){
        let new=Rgba(self.color);let region=self.selection.region;if region.is_some_and(|q|!q.contains(x,y)){return;}let image=self.stack.active_mut();let old=*image.get_pixel(x,y);
        if old==new{return;}
        let mut q=VecDeque::from([(x,y)]);image.put_pixel(x,y,new);
        while let Some((x,y))=q.pop_front(){for(a,b)in[(x.wrapping_sub(1),y),(x+1,y),(x,y.wrapping_sub(1)),(x,y+1)]{
            if a<image.width()&&b<image.height()&&region.is_none_or(|q|q.contains(a,b))&&*image.get_pixel(a,b)==old{image.put_pixel(a,b,new);q.push_back((a,b));}
        }}
    }
    fn canvas_transform(&mut self,op:u8)->bool{
        let (w,h)=self.stack.dims();
        let (nw,nh)=match op{1=>(h,w),4=>(self.width,self.height),_=>(w,h)};
        if !Stack::allowed(nw,nh,self.stack.layers.len())||self.stack.layers.iter().any(|l|l.locked){return false;}
        self.snapshot();
        for layer in &mut self.stack.layers{
            let image=layer.pixels.as_ref();
            layer.pixels=Arc::new(match op{
                1=>image::imageops::rotate90(image),
                2=>image::imageops::flip_horizontal(image),
                3=>image::imageops::flip_vertical(image),
                _=>image::imageops::resize(image,nw,nh,image::imageops::FilterType::Nearest),
            });
        }
        self.width=nw;self.height=nh;self.last=None;self.selection.clear();true
    }
    /// Whole editor in one column (kept for callers without a side panel).
    #[allow(dead_code)]
    pub fn ui(&mut self,ui:&mut Ui,clipboard:&mut Clipboard,palette:&mut Palette,project:&crate::core::Project)->bool{
        let mut changed=self.toolbar_ui(ui);
        changed|=self.panels_ui(ui,clipboard,palette,project);
        changed|=self.canvas_ui(ui,clipboard,palette);
        changed
    }
    /// Tool palette, colour, zoom, history and canvas-wide operations.
    pub fn toolbar_ui(&mut self,ui:&mut Ui)->bool{
        let mut changed=false;
        ui_kit::toolbar_frame().show(ui,|ui|{
            ui.horizontal_wrapped(|ui|{
                ui.spacing_mut().item_spacing.x=3.0;
                let tools=[(Tool::Pen,"✏","연필 (B)"),(Tool::Eraser,"⬜","지우개 (E)"),(Tool::Fill,"💦","채우기 (G)"),(Tool::Pick,"💧","스포이드 (I)"),(Tool::Select,"🔲","영역 선택 (M)"),(Tool::Move,"✋","영역 이동 (V)")];
                for (tool,icon,name) in tools{
                    if ui_kit::tool_button(ui,icon,name,self.tool==tool).clicked()&&self.tool!=tool{self.tool=tool;self.last=None;self.selection.cancel_gesture();self.shape=None;}
                }
                ui_kit::divider(ui);
                let shapes=[(Tool::Line,"📏","직선 (L)"),(Tool::Rectangle,"□","사각형 (R)"),(Tool::RectangleFilled,"■","채운 사각형"),(Tool::Ellipse,"○","타원 (O)"),(Tool::EllipseFilled,"●","채운 타원")];
                for (tool,icon,name) in shapes{
                    if ui_kit::tool_button(ui,icon,name,self.tool==tool).clicked()&&self.tool!=tool{self.tool=tool;self.shape=None;self.last=None;self.selection.cancel_gesture();}
                }
                ui_kit::divider(ui);
                ui.color_edit_button_srgba_unmultiplied(&mut self.color).on_hover_text("그리기 색상");
                ui.add(egui::DragValue::new(&mut self.brush).range(1..=16).prefix("브러시 ").suffix(" px"));
                if pixel_shapes::is_shape(self.tool)&&matches!(self.tool,Tool::Line|Tool::Rectangle|Tool::Ellipse){
                    ui.add(egui::DragValue::new(&mut self.outline_width).range(1..=16).prefix("윤곽 ").suffix(" px"));
                }
                ui_kit::divider(ui);
                if ui.add_enabled(!self.undo.is_empty(),Action::ghost("").icon("⟲").accessible_name("실행 취소").small()).on_hover_text("실행 취소 (Ctrl+Z)").clicked(){changed|=self.restore(false);}
                if ui.add_enabled(!self.redo.is_empty(),Action::ghost("").icon("⟳").accessible_name("다시 실행").small()).on_hover_text("다시 실행 (Ctrl+Y)").clicked(){changed|=self.restore(true);}
                ui_kit::divider(ui);
                if ui.add(Action::ghost("").icon("−").accessible_name("축소").small()).on_hover_text("축소").clicked(){self.zoom=(self.zoom/1.25).max(0.25);}
                ui.add(egui::DragValue::new(&mut self.zoom).range(0.25..=40.).speed(0.1).fixed_decimals(1).suffix("×")).on_hover_text("배율");
                if ui.add(Action::ghost("").icon("✚").accessible_name("확대").small()).on_hover_text("확대").clicked(){self.zoom=(self.zoom*1.25).min(40.);}
                ui.toggle_value(&mut self.grid,"# 격자").on_hover_text("픽셀 격자 표시 (6× 이상)");
            });
            if pixel_shapes::is_shape(self.tool){ui.label(RichText::new("Shift 비율/각도 고정 · 드래그 후 적용 · Esc 취소").size(11.).color(ui_kit::MUTED));}
        });
        if changed{self.changed();}
        changed
    }
    /// Inspector panels: canvas operations, layers, selection, palette and filters.
    pub fn panels_ui(&mut self,ui:&mut Ui,clipboard:&mut Clipboard,palette:&mut Palette,project:&crate::core::Project)->bool{
        let mut changed=false;
        ui_kit::section(ui,"pixel_canvas_ops","▣","캔버스",false,|ui|{
            let unlocked=!self.stack.layers.iter().any(|l|l.locked);
            ui.horizontal_wrapped(|ui|{
                for (op,icon,label) in [(1,"↻","90° 회전"),(2,"↔","좌우 반전"),(3,"↕","상하 반전")]{
                    if ui.add_enabled(unlocked,Action::secondary(label).icon(icon).small()).clicked(){changed|=self.canvas_transform(op);}
                }
            });
            ui.horizontal_wrapped(|ui|{
                ui.label(RichText::new("크기").color(ui_kit::MUTED));ui.add(egui::DragValue::new(&mut self.width).range(1..=4096));ui.label("×");ui.add(egui::DragValue::new(&mut self.height).range(1..=4096));
                if ui.add_enabled(unlocked&&Stack::allowed(self.width,self.height,self.stack.layers.len()),Action::secondary("리사이즈").small()).clicked(){changed|=self.canvas_transform(4);}
            });
            ui.label(RichText::new("캔버스를 클릭한 뒤 사용 · B 연필 / E 지우개 / G 채우기 / I 스포이드 / M 선택 / V 이동 / L 직선 / R 사각형 / O 타원 · Ctrl+A/C/X/V/Z/Y/D · Delete · Esc").size(11.).color(ui_kit::FAINT));
        });
        changed|=self.layer_ui(ui);
        changed|=self.selection_ui(ui,clipboard);
        if changed{self.changed();}
        if self.palette_ui(ui,palette,project){self.changed();changed=true;}
        if self.effects_ui(ui){self.changed();changed=true;}
        if self.filters_ui(ui){self.changed();changed=true;}
        if self.quantize_ui(ui,palette){self.changed();changed=true;}
        changed
    }
    /// Drawing canvas with a status line.
    pub fn canvas_ui(&mut self,ui:&mut Ui,clipboard:&mut Clipboard,palette:&mut Palette)->bool{
        let changed=false;
        ui.horizontal_wrapped(|ui|{ui_kit::pill(ui,&format!("{} × {} px",self.image.width(),self.image.height()),ui_kit::INFO);ui_kit::pill(ui,&format!("레이어 {}개",self.stack.layers.len()),ui_kit::VIOLET);ui_kit::pill(ui,&format!("{:.1}×",self.zoom),ui_kit::MUTED);if let Some(p)=self.hover{ui_kit::pill(ui,&format!("x {} · y {}",p.0,p.1),ui_kit::ACCENT);}});
        self.upload_canvas(ui.ctx());
        let size=Vec2::new(self.image.width()as f32*self.zoom,self.image.height()as f32*self.zoom);
        let mut stroke_changed=false;
        let mut brush_region=None;
        let mut brush_stroke=false;
        egui::ScrollArea::both().id_salt("canvas").auto_shrink([false,false]).show(ui,|ui|{
            let avail=ui.available_size();let(outer,_)=ui.allocate_exact_size(Vec2::new(size.x.max(avail.x),size.y.max(avail.y)),egui::Sense::hover());
            let rect=egui::Rect::from_min_size(outer.min+((outer.size()-size)/2.).max(Vec2::ZERO).floor(),size);let r=ui.interact(rect,ui.id().with("pixel_canvas"),egui::Sense::click_and_drag());let painter=ui.painter_at(rect);
            if ui.is_enabled()&&(r.clicked_by(egui::PointerButton::Primary)||r.is_pointer_button_down_on()&&ui.input(|i|i.pointer.primary_pressed())){r.request_focus();}
            if self.canvas_shortcuts(ui,&r,clipboard){stroke_changed=true;ui.ctx().request_repaint();return;}
            let selection_tool=matches!(self.tool,Tool::Select|Tool::Move);
            if selection_tool{stroke_changed|=self.selection_canvas(ui,rect,&r);self.last=None;}
            self.update_move_preview(ui);
            painter.add(egui::epaint::Shadow{offset:[0,6],blur:18,spread:0,color:Color32::from_black_alpha(120)}.as_shape(rect,0));painter.rect_filled(rect,0.,Color32::from_gray(58));let step=(self.zoom*2.).max(8.);
            let cols=(rect.width()/step).ceil()as usize;let rows=(rect.height()/step).ceil()as usize;
            if cols.saturating_mul(rows)<30000{for y in 0..rows{for x in 0..cols{if (x+y)%2==0{
                let p=rect.min+Vec2::new(x as f32*step,y as f32*step);painter.rect_filled(egui::Rect::from_min_size(p,Vec2::splat(step)).intersect(rect),0.,Color32::from_gray(84));
            }}}}
            if let Some(t)=self.selection.move_texture().or(self.tex.as_ref()){painter.image(t.id(),rect,egui::Rect::from_min_max(egui::Pos2::ZERO,egui::pos2(1.,1.)),Color32::WHITE);}
            if self.grid&&self.zoom>=6.&&self.image.width()+self.image.height()<1500{
                for x in 0..=self.image.width(){let x=rect.left()+x as f32*self.zoom;painter.line_segment([egui::pos2(x,rect.top()),egui::pos2(x,rect.bottom())],(0.5f32,Color32::from_black_alpha(90)));}
                for y in 0..=self.image.height(){let y=rect.top()+y as f32*self.zoom;painter.line_segment([egui::pos2(rect.left(),y),egui::pos2(rect.right(),y)],(0.5f32,Color32::from_black_alpha(90)));}
            }
            if pixel_shapes::is_shape(self.tool){
                stroke_changed|=self.shape_canvas(ui,rect,&r);
                self.last=None;
            }else if selection_tool{
                self.last=None;
            }else if (r.is_pointer_button_down_on()||r.clicked())&&r.interact_pointer_pos().is_some_and(|p|rect.contains(p))&&(self.stack.editable()||self.tool==Tool::Pick){
                let p=r.interact_pointer_pos().unwrap();
                let x=(((p.x-rect.left())/self.zoom)as u32).min(self.image.width()-1);
                let y=(((p.y-rect.top())/self.zoom)as u32).min(self.image.height()-1);
                if self.last.is_none()&&self.tool!=Tool::Pick{self.snapshot();}
                match self.tool{
                    Tool::Pick=>self.color=self.image.get_pixel(x,y).0,
                    Tool::Fill=>{if self.last.is_none(){self.fill(x,y);stroke_changed=true;}},
                    _=>{let(a,b)=self.last.unwrap_or((x,y));let steps=a.abs_diff(x).max(b.abs_diff(y)).max(1);
                        brush_stroke=true;
                        for i in 0..=steps{let t=i as f32/steps as f32;let px=(a as f32+(x as f32-a as f32)*t).round()as u32;let py=(b as f32+(y as f32-b as f32)*t).round()as u32;if let Some(region)=self.mark(px,py){brush_region=Some(union_rect(brush_region,region));}}
                        stroke_changed=true;}
                }
                self.last=Some((x,y));ui.ctx().request_repaint();
            }else{self.last=None;}
            self.hover=r.hover_pos().filter(|p|rect.contains(*p)).map(|p|((((p.x-rect.left())/self.zoom)as u32).min(self.image.width().saturating_sub(1)),(((p.y-rect.top())/self.zoom)as u32).min(self.image.height().saturating_sub(1))));
            self.selection.paint(ui,rect,self.zoom);
            if self.selection.preview_limited(){painter.text(rect.intersect(ui.clip_rect()).left_top()+Vec2::new(8.,8.),egui::Align2::LEFT_TOP,"대형 이미지 · 윤곽 미리보기",egui::FontId::proportional(13.),Color32::YELLOW);}
        });
        if stroke_changed{
            if matches!(self.tool,Tool::Pen|Tool::Fill|Tool::Line|Tool::Rectangle|Tool::RectangleFilled|Tool::Ellipse|Tool::EllipseFilled){palette.record(self.color);}
            if brush_stroke{
                if let Some(region)=brush_region{self.changed_region(region);}
                else{self.sheet.invalidate();self.pbr.invalidate();}
            }else{self.changed();}
            ui.ctx().request_repaint();
        }
        changed||stroke_changed
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn solid(p:[u8;4])->RgbaImage{RgbaImage::from_pixel(1,1,Rgba(p))}
    #[test]fn source_over_preserves_opaque_alpha_and_transparent_identity(){
        for alpha in 0..=255u8{let mut dst=Rgba([255,0,0,255]);over(&mut dst,Rgba([0,0,255,alpha]));assert_eq!(dst.0,[255-alpha,0,alpha,255]);}
        let mut dst=Rgba([1,2,3,0]);over(&mut dst,Rgba([4,5,6,127]));assert_eq!(dst.0,[4,5,6,127]);
    }
    #[test]fn one_layer_byte_exact_including_hidden_rgb(){let im=solid([12,34,56,0]);assert_eq!(Stack::new(im.clone()).composite(),im);}
    #[test]fn visibility_opacity_order_and_alpha(){
        let mut s=Stack::new(solid([255,0,0,255]));
        let mut l=Layer::new("blue".into(),solid([0,0,255,255]));l.opacity=128;s.layers.push(l);
        let p=s.composite().get_pixel(0,0).0;assert!((p[0]as i16-127).abs()<=1&&(p[2]as i16-128).abs()<=1);assert_eq!(p[3],255);
        s.layers[1].visible=false;assert_eq!(s.composite().get_pixel(0,0).0,[255,0,0,255]);
        s.layers[1].visible=true;s.layers.swap(0,1);assert_eq!(s.composite().get_pixel(0,0).0,[255,0,0,255]);
        s.layers[0].visible=false;s.layers[1].visible=false;assert_eq!(s.composite().get_pixel(0,0).0,[0;4]);
    }
    #[test]fn snapshots_are_copy_on_write_and_undo_restores_revision(){
        let mut p=Pixel::new(solid([1,2,3,255]));p.snapshot();p.stack.active_mut().put_pixel(0,0,Rgba([4,5,6,255]));p.changed();assert!(p.layer_dirty());
        assert!(p.restore(false));assert_eq!(p.image.get_pixel(0,0).0,[1,2,3,255]);assert!(!p.layer_dirty());
        assert!(p.restore(true));assert_eq!(p.image.get_pixel(0,0).0,[4,5,6,255]);p.mark_saved();assert!(!p.layer_dirty());
    }
    #[test]fn merge_down_matches_pair_and_rejects_locked(){
        let mut s=Stack::new(solid([255,0,0,255]));s.layers.push(Layer::new("top".into(),solid([0,0,255,128])));s.active=1;
        let expected=s.composite();s.layers[0].locked=true;assert!(!s.merge_down());s.layers[0].locked=false;
        assert!(s.merge_down());assert_eq!(s.layers.len(),1);assert_eq!(s.composite(),expected);
    }
    #[test]
    #[ignore = "diagnostic benchmark; run explicitly in release mode"]
    fn perf_benchmark_pixel_region(){
        use std::hint::black_box;
        let mut stack=Stack::new(RgbaImage::from_pixel(2048,2048,Rgba([23,91,113,255])));
        let mut top=Layer::new("top".into(),RgbaImage::from_pixel(2048,2048,Rgba([9,81,231,127])));
        top.opacity=173;stack.layers.push(top);
        let mut cached=stack.composite();
        let region=DirtyRect{x:100,y:200,w:16,h:16};
        for y in region.y..region.y+region.h{for x in region.x..region.x+region.w{stack.active_mut().put_pixel(x,y,Rgba([8,12,201,178]));}}
        compose_region(&stack.layers,&mut cached,region);
        assert_eq!(cached,stack.composite());
        crate::perf_bench::compare("pixel_2048_two_layers_16x16_region",4,
            ||{black_box(stack.composite());},
            ||{compose_region(black_box(&stack.layers),black_box(&mut cached),region);black_box(cached.as_raw());});
        assert_eq!(cached,stack.composite());
    }
    #[test]fn region_composition_matches_full_including_hidden_rgb_and_opacity(){
        let mut s=Stack::new(RgbaImage::from_fn(12,8,|x,y|Rgba([x as u8,y as u8,77,0])));
        let mut top=Layer::new("top".into(),RgbaImage::from_fn(12,8,|x,y|Rgba([70,x as u8,y as u8,((x+y)*11)as u8])));
        top.opacity=127;s.layers.push(top);s.active=0;
        let mut cached=s.composite();
        let region=DirtyRect{x:3,y:2,w:4,h:3};
        for y in region.y..region.y+region.h{for x in region.x..region.x+region.w{s.active_mut().put_pixel(x,y,Rgba([13,21,51,179]));}}
        compose_region(&s.layers,&mut cached,region);assert_eq!(cached,s.composite());
        for visible in [false,true]{
            s.layers[0].visible=visible;s.layers[0].opacity=73;s.layers[1].visible=false;
            let expected=s.composite();compose_region(&s.layers,&mut cached,region);
            for y in region.y..region.y+region.h{for x in region.x..region.x+region.w{assert_eq!(cached.get_pixel(x,y),expected.get_pixel(x,y));}}
        }
    }
    #[test]fn brush_region_updates_union_and_full_fallback_preserve_history(){
        let mut p=Pixel::new(RgbaImage::from_pixel(1024,1024,Rgba([1,2,3,255])));
        p.refresh=false;p.brush=3;p.color=[9,8,7,128];p.snapshot();
        p.selection.region=Some(DirtyRect{x:2,y:2,w:4,h:4});
        let a=p.mark(2,2).unwrap();assert_eq!(a,DirtyRect{x:2,y:2,w:2,h:2});
        p.changed_region(a);assert_eq!(p.image,p.stack.composite());
        assert!(p.mark(2,2).is_none());
        let b=p.mark(5,5).unwrap();p.changed_region(b);
        assert_eq!(p.dirty_upload,Some(DirtyRect{x:2,y:2,w:4,h:4}));assert!(!p.refresh);
        assert_eq!(p.image,p.stack.composite());
        assert!(p.restore(false));assert!(p.refresh);assert!(p.dirty_upload.is_none());assert_eq!(p.image.get_pixel(2,2).0,[1,2,3,255]);
        assert!(p.restore(true));assert_eq!(p.image,p.stack.composite());
        assert!(p.refresh);assert!(p.dirty_upload.is_none());
    }
    #[test]fn repeated_pixel_strokes_trim_history_and_restore_recent_bytes(){
        let mut p=Pixel::new(RgbaImage::from_pixel(512,512,Rgba([0,0,0,255])));
        p.refresh=false;
        let mut expected=Vec::new();
        for i in 1..=80u8{
            expected.push(p.image.get_pixel(10,10).0);
            p.snapshot();p.color=[i,20,30,255];
            let region=p.mark(10,10).unwrap();p.changed_region(region);
            assert_eq!(p.image.get_pixel(10,10).0,p.color);
            assert!(p.undo.len()<=HISTORY_STEPS);
            assert!(p.undo.iter().map(Stack::bytes).sum::<usize>()<=HISTORY_BYTES);
            assert!(p.redo.is_empty());
        }
        assert_eq!(p.undo.len(),HISTORY_STEPS);
        assert_eq!(p.image,p.stack.composite());
        for old in expected.iter().rev().take(HISTORY_STEPS){
            assert!(p.restore(false));assert_eq!(p.image.get_pixel(10,10).0,*old);
            assert!(p.redo.len()<=HISTORY_STEPS&&p.redo.iter().map(Stack::bytes).sum::<usize>()<=HISTORY_BYTES);
        }
        assert!(!p.restore(false));
        for _ in 0..HISTORY_STEPS{assert!(p.restore(true));}
        assert!(!p.restore(true));assert_eq!(p.image.get_pixel(10,10).0,[80,20,30,255]);
        assert_eq!(p.image,p.stack.composite());
        p.restore(false);p.snapshot();p.color=[99,20,30,255];let region=p.mark(10,10).unwrap();p.changed_region(region);
        assert!(!p.restore(true));assert_eq!(p.image.get_pixel(10,10).0,[99,20,30,255]);
    }
    #[test]fn dimensions_and_memory_limits(){
        assert!(Stack::allowed(4096,4096,2));assert!(!Stack::allowed(4096,4096,3));assert!(!Stack::allowed(16,16,33));assert!(!Stack::allowed(0,16,1));
        let mut p=Pixel::new(RgbaImage::new(2,3));p.stack.layers.push(Layer::new("two".into(),RgbaImage::new(2,3)));
        assert!(p.canvas_transform(1));assert!(p.stack.layers.iter().all(|l|l.pixels.dimensions()==(3,2)));p.changed();assert_eq!(p.image.dimensions(),(3,2));
        p.stack.layers[1].locked=true;assert!(!p.canvas_transform(1));
    }
    #[test]fn hidden_edit_tracks_revision_even_when_composite_unchanged(){
        let mut p=Pixel::new(solid([1,2,3,255]));p.snapshot();let mut l=Layer::new("hidden".into(),solid([9,9,9,255]));l.visible=false;p.stack.layers.push(l);p.changed();
        assert_eq!(p.image.get_pixel(0,0).0,[1,2,3,255]);assert!(p.layer_dirty());
    }

    #[test]
    fn repeated_layered_save_reopen_and_snapshot_release(){
        use std::sync::atomic::AtomicBool;
        let t=tempfile::tempdir().unwrap();
        let cache=t.path().join("cache");
        let project=crate::core::Project::create(t.path().join("project"),"Layer lifecycle".into(),
            crate::core::Vanilla::open(&cache,"1.20.1").unwrap(),(15,0)).unwrap();
        let name="assets/test/textures/block/layered.png";
        let initial=Pixel::new(RgbaImage::from_pixel(32,32,Rgba([1,2,3,255])));
        let mut out=std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(initial.image.clone()).write_to(&mut out,image::ImageFormat::Png).unwrap();
        project.save(name,&out.into_inner()).unwrap();
        let cancel=AtomicBool::new(false);
        for cycle in 1..=8u8{
            let bytes=project.read(name,&cancel).unwrap();
            let mut doc=crate::Doc::new(name.into(),bytes.clone()).unwrap();
            let crate::Content::Pixel(pixel)=&mut doc.content else{panic!("Expected PNG");};
            assert_eq!(pixel.restore_layers(&project,name,&bytes).unwrap(),cycle>1);
            if cycle==1{
                pixel.snapshot();
                let mut hidden=Layer::new("숨김 레이어".into(),RgbaImage::new(32,32));
                hidden.visible=false;hidden.opacity=127;
                pixel.stack.layers.push(hidden);
                pixel.changed();
            }else{
                let hidden=&pixel.stack.layers[1];
                assert_eq!(hidden.name,format!("숨김 {0}",cycle-1));
                assert!(!hidden.visible&&hidden.locked&&hidden.opacity==127);
                assert_eq!(hidden.pixels.get_pixel(1,1).0,[cycle-1,2,3,128]);
            }
            pixel.stack.active=0;
            let mut observed=Vec::new();
            for stroke in 1..=8u8{
                observed.push(Arc::downgrade(&pixel.stack.layers[0].pixels));
                pixel.snapshot();
                pixel.color=[cycle,stroke,5,255];
                let region=pixel.mark(4,4).unwrap();
                pixel.changed_region(region);
                assert_eq!(pixel.image,pixel.stack.composite());
                assert!(pixel.undo.len()<=HISTORY_STEPS);
                assert!(pixel.undo.iter().map(Stack::bytes).sum::<usize>()<=HISTORY_BYTES);
            }
            assert!(pixel.restore(false));assert!(pixel.restore(true));
            assert_eq!(pixel.image.get_pixel(4,4).0,[cycle,8,5,255]);
            assert!(crate::persist_document(&project,&mut doc).unwrap());
            assert!(!doc.dirty());
            let saved=doc.saved.clone();

            // A hidden-layer-only mutation must be saved even though the
            // exported PNG is byte-identical to the previous save.
            let crate::Content::Pixel(pixel)=&mut doc.content else{unreachable!()};
            observed.push(Arc::downgrade(&pixel.stack.layers[1].pixels));
            pixel.snapshot();
            let hidden=&mut pixel.stack.layers[1];
            hidden.name=format!("숨김 {cycle}");
            hidden.locked=true;
            Arc::make_mut(&mut hidden.pixels).put_pixel(1,1,Rgba([cycle,2,3,128]));
            pixel.changed();
            assert_eq!(doc.encode().unwrap(),saved);
            assert!(doc.dirty());
            assert!(crate::persist_document(&project,&mut doc).unwrap());
            assert!(!doc.dirty());
            assert_eq!(project.read(name,&cancel).unwrap(),saved);
            assert!(!crate::persist_document(&project,&mut doc).unwrap());
            let crate::Content::Pixel(pixel)=&doc.content else{unreachable!()};
            for stack in std::iter::once(&pixel.stack).chain(pixel.undo.iter()).chain(pixel.redo.iter()){
                observed.extend(stack.layers.iter().map(|layer|Arc::downgrade(&layer.pixels)));
            }
            drop(doc);
            assert!(observed.iter().all(|weak|weak.upgrade().is_none()),"Layer buffer retained after document drop in cycle {cycle}");
            let reopened=crate::core::Project::open(project.dir.clone(),&cache).unwrap();
            let mut fresh=crate::Doc::new(name.into(),reopened.read(name,&cancel).unwrap()).unwrap();
            let crate::Content::Pixel(pixel)=&mut fresh.content else{unreachable!()};
            assert!(pixel.restore_layers(&reopened,name,&saved).unwrap());
            assert_eq!(pixel.stack.layers[1].name,format!("숨김 {cycle}"));
            assert_eq!(pixel.stack.layers[1].pixels.get_pixel(1,1).0,[cycle,2,3,128]);
            assert!(pixel.undo.is_empty()&&pixel.redo.is_empty());
            assert_eq!(pixel.image.get_pixel(4,4).0,[cycle,8,5,255]);
            assert!(!fresh.dirty());
        }
    }
}
