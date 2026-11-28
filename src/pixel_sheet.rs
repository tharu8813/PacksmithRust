//! Fixed-grid sprite sheet editing. Physical slot indices and metadata stay unchanged.
use super::{Pixel,Stack,pixel_effects,pixel_selection::Region};
use crate::{animation::{self,Animation},core::Project};
use eframe::egui::{self,Color32,TextureHandle,Ui};
use image::RgbaImage;
use serde_json::Value;
use std::path::PathBuf;
const MAX_FRAME_PIXELS:u64=1024*1024;
const MAX_WORK_PIXELS:u64=4*1024*1024;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Grid{w:u32,h:u32,cols:u32,rows:u32}
impl Grid{
    fn of(a:&Animation)->Self{Self{w:a.width,h:a.height,cols:a.columns,rows:a.rows}}
    fn count(self)->u32{self.cols*self.rows}
    fn cell(self,index:u32)->Option<Region>{
        if self.cols==0||index>=self.count(){return None;}
        Some(Region{x:index%self.cols*self.w,y:index/self.cols*self.h,w:self.w,h:self.h})
    }
    fn matches(self,stack:&Stack)->bool{
        self.w>0&&self.h>0&&self.cols>0&&self.rows>0&&self.w.checked_mul(self.cols)==Some(stack.dims().0)&&self.h.checked_mul(self.rows)==Some(stack.dims().1)
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Op{Copy,Swap,Clear}
fn layer_indices(stack:&Stack,all:bool)->Option<Vec<usize>>{
    let indices=if all{(0..stack.layers.len()).collect::<Vec<_>>()}else{vec![stack.active]};
    // Hidden layers may be included only by explicit all-layer mode.
    if indices.iter().any(|&i|stack.layers[i].locked)||(!all&&!stack.editable()){return None;}
    Some(indices)
}
fn permitted(stack:&Stack,g:Grid,all:bool)->bool{
    let pixels=g.w as u64*g.h as u64;
    g.matches(stack)&&pixels<=MAX_FRAME_PIXELS&&layer_indices(stack,all).is_some_and(|i|pixels*i.len()as u64<=MAX_WORK_PIXELS)
}
fn differs(im:&RgbaImage,a:Region,b:Region)->bool{
    (0..a.h).any(|y|(0..a.w).any(|x|im.get_pixel(a.x+x,a.y+y)!=im.get_pixel(b.x+x,b.y+y)))
}
impl Pixel{
    fn edit_cells(&mut self,g:Grid,src:u32,dst:u32,all:bool,op:Op)->bool{
        if !permitted(&self.stack,g,all){return false;}
        let(Some(a),Some(b))=(g.cell(src),g.cell(dst))else{return false;};
        if op!=Op::Clear&&src==dst{return false;}
        let Some(indices)=layer_indices(&self.stack,all)else{return false;};
        let changed=indices.iter().any(|&i|{
            let im=&self.stack.layers[i].pixels;
            if op==Op::Clear{(a.y..a.y+a.h).any(|y|(a.x..a.x+a.w).any(|x|im.get_pixel(x,y).0!=[0;4]))}
            else{differs(im,a,b)}
        });
        if !changed{return false;}
        self.snapshot();
        for i in indices{
            let im=std::sync::Arc::make_mut(&mut self.stack.layers[i].pixels);
            match op{
                Op::Clear=>a.erase(im),
                Op::Copy=>{let source=a.crop(im).expect("validated frame dimensions");b.write(im,&source);},
                Op::Swap=>{
                    let source=a.crop(im).expect("validated frame dimensions");
                    let target=b.crop(im).expect("validated frame dimensions");
                    a.write(im,&target);b.write(im,&source);
                }
            }
        }
        self.last=None;self.selection.clear();self.changed();true
    }
    fn select_cell(&mut self,g:Grid,index:u32)->bool{
        if !g.matches(&self.stack){return false;}
        let Some(q)=g.cell(index)else{return false;};
        self.selection.clear();self.selection.region=Some(q);self.shape=None;self.last=None;true
    }
}
#[derive(Clone,Copy,PartialEq,Eq)]
struct PreviewKey{grid:Grid,revision:u64,src:u32,dst:u32}
#[derive(Default)]
pub(super) struct Sheet{
    source:Option<(PathBuf,String)>,local:Option<Result<Option<Value>,String>>,
    src:u32,dst:u32,all:bool,confirm:bool,preview:Option<PreviewKey>,a:Option<TextureHandle>,b:Option<TextureHandle>,
}
impl Sheet{
    fn invalidate(&mut self){self.preview=None;self.a=None;self.b=None;}
}
impl Pixel{
    pub(crate) fn sheet_ui(&mut self,ui:&mut Ui,project:&Project,name:&str,open:Option<&Value>)->bool{
        let mut s=std::mem::take(&mut self.sheet);let mut changed=false;
        egui::CollapsingHeader::new("애니메이션 원본 프레임 편집").default_open(false).show(ui,|ui|{
            let key=(project.dir.clone(),name.to_owned());
            if s.source.as_ref()!=Some(&key){s=Sheet::default();s.source=Some(key);}
            if ui.small_button("저장된 설정 다시 읽기").clicked(){s.local=None;s.invalidate();}
            let meta=if let Some(v)=open{Some(v)}else{
                if s.local.is_none(){s.local=Some(animation::load(project,&format!("{name}.mcmeta")).map_err(|e|format!("{e:#}")));}
                match s.local.as_ref().unwrap(){
                    Ok(v)=>v.as_ref(),
                    Err(e)=>{ui.colored_label(Color32::YELLOW,e);return;}
                }
            };
            let Some(meta)=meta else{ui.weak("애니메이션 설정을 먼저 열어 주세요.");return;};
            let a=match Animation::parse(meta,self.image.width(),self.image.height()){
                Ok(Some(a))=>a,Ok(None)=>{ui.weak("animation 섹션이 없습니다.");return;},Err(e)=>{ui.colored_label(Color32::YELLOW,e.to_string());return;}
            };
            let g=Grid::of(&a);let max=g.count()-1;
            s.src=s.src.min(max);s.dst=s.dst.min(max);
            ui.weak(format!("{} × {} px / {} × {} 슬롯 / {}개 재생 구간",g.w,g.h,g.cols,g.rows,a.frames.len()));
            ui.weak(if open.is_some(){"열린 .mcmeta 기준"}else{"로컬 .mcmeta 기준"});
            ui.horizontal_wrapped(|ui|{
                ui.label("원본 슬롯");ui.add(egui::DragValue::new(&mut s.src).range(0..=max));
                if ui.button("이전").clicked(){s.src=s.src.saturating_sub(1);}
                if ui.button("다음").clicked(){s.src=(s.src+1).min(max);}
                ui.label("대상 슬롯");ui.add(egui::DragValue::new(&mut s.dst).range(0..=max));
            });
            let k=PreviewKey{grid:g,revision:self.stack.revision,src:s.src,dst:s.dst};
            if s.preview!=Some(k){
                let qa=g.cell(s.src).unwrap();let qb=g.cell(s.dst).unwrap();
                pixel_effects::upload(ui,&mut s.a,"sheet-cell-source",&pixel_effects::sample(&self.image,qa));
                pixel_effects::upload(ui,&mut s.b,"sheet-cell-target",&pixel_effects::sample(&self.image,qb));
                s.preview=Some(k);s.confirm=false;
            }
            let side=((ui.available_width()-24.)/2.).clamp(48.,128.);
            ui.horizontal_wrapped(|ui|{
                ui.vertical(|ui|{
                    ui.label(format!("#{} · 재생 {}회",s.src,a.frames.iter().filter(|f|f.index==s.src).count()));
                    if let Some(t)=&s.a{pixel_effects::show_texture(ui,t,side);}
                    if ui.button("원본 영역 선택").clicked(){self.select_cell(g,s.src);}
                });
                ui.vertical(|ui|{
                    ui.label(format!("#{} · 재생 {}회",s.dst,a.frames.iter().filter(|f|f.index==s.dst).count()));
                    if let Some(t)=&s.b{pixel_effects::show_texture(ui,t,side);}
                    if ui.button("대상 영역 선택").clicked(){self.select_cell(g,s.dst);}
                });
            });
            ui.weak("영역 선택 후 기존 연필/필터를 사용하세요. 선택 영역을 변경하면 프레임 밖도 편집할 수 있습니다.");
            if ui.checkbox(&mut s.all,"모든 레이어 (숨김 포함)").changed(){s.confirm=false;}
            ui.weak("복제는 대상 슬롯을 덮어쓰고, 교환은 두 슬롯의 픽셀을 바꾸며, 비우기는 원본 슬롯을 투명하게 만듭니다. 슬롯 수·재생 순서·시간은 바꾸지 않습니다.");
            ui.checkbox(&mut s.confirm,"픽셀 교체 / 삭제 확인");
            let can=permitted(&self.stack,g,s.all);
            if !can{ui.colored_label(Color32::YELLOW,"잠금/숨김 상태 또는 프레임 처리 한도 때문에 적용할 수 없습니다.");}
            let mut op=None;
            ui.horizontal_wrapped(|ui|{
                if ui.add_enabled(can&&s.confirm&&s.src!=s.dst,egui::Button::new("대상에 복제")).clicked(){op=Some(Op::Copy);}
                if ui.add_enabled(can&&s.confirm&&s.src!=s.dst,egui::Button::new("슬롯 교환")).clicked(){op=Some(Op::Swap);}
                if ui.add_enabled(can&&s.confirm,egui::Button::new("원본 비우기")).clicked(){op=Some(Op::Clear);}
            });
            if let Some(op)=op{changed=self.edit_cells(g,s.src,s.dst,s.all,op);s.confirm=false;s.invalidate();}
            ui.weak("프레임 슬롯 추가/삭제와 .mcmeta 인덱스 재배치는 별도 작업에서 지원할 예정입니다.");
        });self.sheet=s;changed
    }
}
#[cfg(test)]
mod tests{
    use super::*;use image::Rgba;use crate::pixel::Layer;
    fn grid()->Grid{Grid{w:2,h:1,cols:2,rows:2}}
    fn fixture()->Pixel{Pixel::new(RgbaImage::from_fn(4,2,|x,y|Rgba([x as u8,y as u8,100,if x==1{0}else{255}])))}
    #[test]fn grid_row_major_and_metadata(){
        let a=Animation::parse(&serde_json::json!({"animation":{"width":2,"height":1,"frames":[3,0,3]}}),4,2).unwrap().unwrap();
        let g=Grid::of(&a);assert_eq!(g,grid());assert_eq!(g.cell(3),Some(Region{x:2,y:1,w:2,h:1}));assert!(g.cell(4).is_none());assert_eq!(a.frames[0].index,3);
    }
    #[test]fn copy_preserves_alpha_and_other_cells_undo(){
        let mut p=fixture();let before=p.image.clone();let g=grid();
        assert!(p.edit_cells(g,0,3,false,Op::Copy));assert_eq!(p.image.get_pixel(2,1),before.get_pixel(0,0));assert_eq!(p.image.get_pixel(3,1),before.get_pixel(1,0));
        assert_eq!(p.image.get_pixel(2,0),before.get_pixel(2,0));assert_eq!(p.image.dimensions(),before.dimensions());
        assert!(!p.edit_cells(g,0,3,false,Op::Copy));assert_eq!(p.undo.len(),1);assert!(p.restore(false));assert_eq!(p.image,before);
    }
    #[test]fn swap_all_layers_including_hidden(){
        let mut p=fixture();let mut l=Layer::new("hidden".into(),RgbaImage::from_fn(4,2,|x,y|Rgba([9,x as u8,y as u8,255])));l.visible=false;p.stack.layers.push(l);
        let old=p.stack.layers[1].pixels.clone();assert!(p.edit_cells(grid(),0,3,true,Op::Swap));
        assert_eq!(p.stack.layers[1].pixels.get_pixel(0,0),old.get_pixel(2,1));assert_eq!(p.stack.layers[1].pixels.get_pixel(2,1),old.get_pixel(0,0));assert!(!p.stack.layers[1].visible);
    }
    #[test]fn clear_active_only_and_lock(){
        let mut p=fixture();p.stack.layers.push(Layer::new("top".into(),RgbaImage::from_pixel(4,2,Rgba([1,2,3,255]))));let top=p.stack.layers[1].pixels.clone();
        p.stack.layers[1].locked=true;assert!(!p.edit_cells(grid(),0,3,true,Op::Clear));assert!(p.edit_cells(grid(),0,3,false,Op::Clear));assert_eq!(p.stack.layers[0].pixels.get_pixel(1,0).0,[0;4]);assert_eq!(p.stack.layers[1].pixels,top);
        assert!(!p.edit_cells(grid(),0,3,false,Op::Clear));
    }
    #[test]fn selection_and_invalid_grid(){
        let mut p=fixture();assert!(p.select_cell(grid(),2));assert_eq!(p.selection.region,Some(Region{x:0,y:1,w:2,h:1}));
        assert!(!p.select_cell(grid(),4));assert!(!p.edit_cells(Grid{w:4,..grid()},0,1,false,Op::Swap));assert!(!p.edit_cells(grid(),1,1,false,Op::Swap));
    }
    #[test]fn frame_selection_clips_existing_brush(){
        let mut p=fixture();let old=p.image.clone();p.select_cell(grid(),0);p.brush=3;p.color=[255,0,0,255];p.mark(1,0);p.changed();
        assert_eq!(p.image.get_pixel(1,0).0,[255,0,0,255]);assert_eq!(p.image.get_pixel(2,0),old.get_pixel(2,0));assert_eq!(p.image.get_pixel(1,1),old.get_pixel(1,1));
    }
}
