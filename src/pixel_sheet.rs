//! Fixed-grid sprite sheet editing. Physical slot indices and metadata stay unchanged.
use super::{Pixel,Stack,pixel_effects,pixel_selection::Region};
use crate::{animation::{self,Animation},core::Project};
use eframe::egui::{self,Color32,TextureHandle,Ui};
use image::RgbaImage;
use serde_json::Value;
use std::{path::{Path,PathBuf},io::{Cursor,Read,Write}};
use anyhow::{bail,Context,Result as AnyResult};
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
    src:u32,dst:u32,all:bool,confirm:bool,preview:Option<PreviewKey>,a:Option<TextureHandle>,b:Option<TextureHandle>,io:FrameIo,batch_export:BatchExport,thumbs:Thumbnails,
}
impl Sheet{
    pub(super) fn invalidate(&mut self){self.preview=None;self.a=None;self.b=None;self.thumbs.key=None;}
}
impl Pixel{
    pub(crate) fn sheet_ui(&mut self,ui:&mut Ui,project:&Project,name:&str,open:Option<&Value>)->bool{
        let mut s=std::mem::take(&mut self.sheet);let mut changed=false;
        crate::ui_kit::section(ui,"애니메이션 원본 프레임 편집","🎞","애니메이션 원본 프레임 편집",false,|ui|{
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
            s.thumbs.show(ui,&self.image,g,&a,self.stack.revision,&mut s.src,&mut s.dst);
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
            ui.separator();
            changed|=self.frame_io_ui(ui,project,name,g,s.src,s.dst,&mut s.io);
            if changed{s.invalidate();}
            self.batch_export_ui(ui,project,name,g,&a,&mut s.batch_export);
            ui.weak("슬롯 수 변경은 프레임 슬롯 추가 / 삭제 패널에서 처리합니다.");
        });self.sheet=s;changed
    }
}

const THUMB_PAGE:u32=24;
const THUMB_SIDE:u32=64;
fn thumb_range(count:u32,page:u32)->std::ops::Range<u32>{
    let pages=count.div_ceil(THUMB_PAGE);
    let start=page.min(pages.saturating_sub(1))*THUMB_PAGE;
    start..(start+THUMB_PAGE).min(count)
}
fn thumb_image(im:&RgbaImage,q:Region)->RgbaImage{
    let scale=(THUMB_SIDE as f64/q.w.max(q.h) as f64).min(1.);
    let w=((q.w as f64*scale).round() as u32).max(1);
    let h=((q.h as f64*scale).round() as u32).max(1);
    RgbaImage::from_fn(w,h,|x,y|{
        let sx=((2*x as u64+1)*q.w as u64/(2*w as u64)) as u32;
        let sy=((2*y as u64+1)*q.h as u64/(2*h as u64)) as u32;
        *im.get_pixel(q.x+sx.min(q.w-1),q.y+sy.min(q.h-1))
    })
}
#[derive(Default)]
struct Thumbnails{
    page:u32,target:bool,key:Option<(Grid,u64,u32)>,textures:Vec<Option<TextureHandle>>,
}
impl Thumbnails{
    fn show(&mut self,ui:&mut Ui,im:&RgbaImage,g:Grid,a:&Animation,revision:u64,src:&mut u32,dst:&mut u32){
        crate::ui_kit::section(ui,"프레임 썸네일 탐색","🖼","프레임 썸네일 탐색",false,|ui|{
            let count=g.count();let pages=count.div_ceil(THUMB_PAGE);
            self.page=self.page.min(pages.saturating_sub(1));
            ui.horizontal_wrapped(|ui|{
                ui.selectable_value(&mut self.target,false,"원본 선택");
                ui.selectable_value(&mut self.target,true,"대상 선택");
                if ui.button("원본 위치").clicked(){self.page=*src/THUMB_PAGE;}
                if ui.button("대상 위치").clicked(){self.page=*dst/THUMB_PAGE;}
            });
            ui.horizontal_wrapped(|ui|{
                if ui.add_enabled(self.page>0,egui::Button::new("이전 페이지")).clicked(){self.page-=1;}
                if ui.add_enabled(self.page+1<pages,egui::Button::new("다음 페이지")).clicked(){self.page+=1;}
                let mut page=self.page+1;
                if ui.add(egui::DragValue::new(&mut page).range(1..=pages)).changed(){self.page=page-1;}
                ui.label(format!("/ {pages} 페이지"));
            });
            let range=thumb_range(count,self.page);
            ui.weak(format!("슬롯 #{}–#{} · 원본 S / 대상 T · 미사용 슬롯 포함",range.start,range.end-1));
            let key=(g,revision,self.page);
            if self.key!=Some(key){
                self.textures.resize_with(range.len(),||None);
                for (i,index) in range.clone().enumerate(){
                    let q=g.cell(index).expect("validated frame grid");
                    pixel_effects::upload(ui,&mut self.textures[i],"sheet-slot-thumbnail",&thumb_image(im,q));
                }
                self.key=Some(key);
            }
            let mut uses=vec![0usize;count as usize];
            for f in &a.frames{uses[f.index as usize]+=1;}
            ui.horizontal_wrapped(|ui|{
                for (i,index) in range.enumerate(){
                    let Some(t)=&self.textures[i]else{continue;};
                    ui.push_id(index,|ui|{
                        ui.vertical(|ui|{
                            let (rect,response)=ui.allocate_exact_size(egui::Vec2::splat(64.),egui::Sense::click());
                            let painter=ui.painter_at(rect);
                            for y in 0..8{for x in 0..8{
                                painter.rect_filled(egui::Rect::from_min_size(rect.min+egui::vec2(x as f32*8.,y as f32*8.),egui::Vec2::splat(8.)),0.,Color32::from_gray(if (x+y)%2==0{85}else{140}));
                            }}
                            let size=t.size_vec2()*(64./t.size_vec2().max_elem());
                            painter.image(t.id(),egui::Rect::from_center_size(rect.center(),size),egui::Rect::from_min_max(egui::Pos2::ZERO,egui::pos2(1.,1.)),Color32::WHITE);
                            let marker=match(index==*src,index==*dst){(true,true)=>" ST",(true,false)=>" S",(false,true)=>" T",_=>""};
                            let selected=if self.target{index==*dst}else{index==*src};
                            if selected{painter.rect_stroke(rect,0.,egui::Stroke::new(2.,ui.visuals().selection.stroke.color),egui::StrokeKind::Inside);}
                            let clicked=response.on_hover_text(format!("슬롯 #{index} · 재생 {}회",uses[index as usize])).clicked();
                            if ui.selectable_label(selected,format!("#{index}{marker}")).clicked()||clicked{
                                if self.target{*dst=index;}else{*src=index;}
                            }
                            ui.weak(format!("{}회",uses[index as usize]));
                        });
                    });
                }
            });
            ui.weak("썸네일 클릭은 슬롯 번호만 변경하며 실제 픽셀이나 재생 순서를 수정하지 않습니다.");
        });
    }
}

const MAX_INPUT_BYTES:usize=32*1024*1024;
const MAX_INPUT_PIXELS:u64=4*1024*1024;
pub(super) fn read_frame(path:&Path)->AnyResult<RgbaImage>{
    let mut bytes=vec![];
    let f=std::fs::File::open(path)?;
    if !f.metadata()?.is_file()||f.metadata()?.len()>MAX_INPUT_BYTES as u64{bail!("PNG exceeds input size limit");}
    f.take(MAX_INPUT_BYTES as u64+1).read_to_end(&mut bytes)?;
    if bytes.len()>MAX_INPUT_BYTES{bail!("PNG exceeds input size limit");}
    let (w,h)=image::ImageReader::with_format(Cursor::new(&bytes),image::ImageFormat::Png).into_dimensions()?;
    if w==0||h==0||w>4096||h>4096||w as u64*h as u64>MAX_INPUT_PIXELS{bail!("PNG exceeds input dimension limit");}
    let im=image::load_from_memory_with_format(&bytes,image::ImageFormat::Png)?.to_rgba8();
    if im.dimensions()!=(w,h){bail!("PNG dimensions changed during decoding");}
    Ok(im)
}
fn prepare_frame(im:&RgbaImage,g:Grid,resize:bool)->AnyResult<RgbaImage>{
    if g.w==0||g.h==0||g.w as u64*g.h as u64>MAX_FRAME_PIXELS{bail!("Frame size exceeds edit limit");}
    if im.width()==0||im.height()==0{bail!("Empty source frame");}
    if im.dimensions()==(g.w,g.h){return Ok(im.clone());}
    if !resize{bail!("Source dimensions differ; enable nearest-neighbor resizing explicitly");}
    // Integer nearest-neighbor sampling preserves exact RGBA, including hidden RGB.
    Ok(RgbaImage::from_fn(g.w,g.h,|x,y|{
        let sx=((2*x as u64+1)*im.width()as u64/(2*g.w as u64))as u32;
        let sy=((2*y as u64+1)*im.height()as u64/(2*g.h as u64))as u32;
        *im.get_pixel(sx.min(im.width()-1),sy.min(im.height()-1))
    }))
}
fn encode_frame(im:&RgbaImage)->AnyResult<Vec<u8>>{
    let mut out=Cursor::new(vec![]);
    image::DynamicImage::ImageRgba8(im.clone()).write_to(&mut out,image::ImageFormat::Png)?;
    Ok(out.into_inner())
}
pub(super) fn export_frame(project:&Path,path:&Path,im:&RgbaImage)->AnyResult<()>{
    // Export is never allowed to replace an existing file or write into the project.
    // Canonicalize parent before creating the temporary file, including junctions.
    let parent=path.parent().filter(|p|!p.as_os_str().is_empty()).unwrap_or(Path::new(".")).canonicalize()?;
    let root=project.canonicalize()?;
    if parent.starts_with(&root){bail!("Export outside the project directory");}
    let name=path.file_name().context("Missing output filename")?;
    let dest=parent.join(name);
    if dest.extension().and_then(|s|s.to_str()).is_none_or(|s|!s.eq_ignore_ascii_case("png")){bail!("Choose a .png filename");}
    let mut tmp=tempfile::NamedTempFile::new_in(&parent)?;
    tmp.write_all(&encode_frame(im)?)?;tmp.as_file().sync_all()?;
    tmp.persist_noclobber(dest).context("Could not create output PNG (existing file is not overwritten)")?;
    Ok(())
}
#[derive(Clone,Copy,PartialEq,Eq)]
struct ImportKey{grid:Grid,revision:u64,active:usize,dst:u32}
struct ImportDraft{key:ImportKey,name:String,image:RgbaImage,preview:Option<TextureHandle>}
#[derive(Default)]
struct FrameIo{
    draft:Option<ImportDraft>,resize:bool,raw_export:bool,notice:Option<String>,
}
impl Pixel{
    fn import_key(&self,g:Grid,dst:u32)->ImportKey{ImportKey{grid:g,revision:self.stack.revision,active:self.stack.active,dst}}
    fn import_frame(&mut self,key:ImportKey,im:&RgbaImage)->bool{
        let g=key.grid;
        if key!=self.import_key(g,key.dst)||!permitted(&self.stack,g,false)||im.dimensions()!=(g.w,g.h){return false;}
        let Some(q)=g.cell(key.dst)else{return false;};
        let layer=&self.stack.layers[self.stack.active].pixels;
        if !im.enumerate_pixels().any(|(x,y,p)|p!=layer.get_pixel(q.x+x,q.y+y)){return false;}
        self.snapshot();q.write(self.stack.active_mut(),im);
        self.selection.clear();self.selection.region=Some(q);self.last=None;self.changed();true
    }
    fn extract_frame(&self,g:Grid,index:u32,raw:bool)->AnyResult<RgbaImage>{
        if !g.matches(&self.stack)||g.w as u64*g.h as u64>MAX_FRAME_PIXELS{bail!("Frame exceeds export limit");}
        let q=g.cell(index).context("Invalid frame index")?;
        q.crop(if raw{&self.stack.layers[self.stack.active].pixels}else{&self.image}).context("Cannot extract frame")
    }
    fn frame_io_ui(&mut self,ui:&mut Ui,project:&Project,name:&str,g:Grid,src:u32,dst:u32,state:&mut FrameIo)->bool{
        let key=self.import_key(g,dst);
        if state.draft.as_ref().is_some_and(|d|d.key!=key){
            state.draft=None;state.notice=Some("편집 상태 또는 대상 슬롯이 바뀌어 가져오기 미리보기를 폐기했습니다.".into());
        }
        let mut changed=false;
        ui.strong("개별 프레임 PNG");
        ui.horizontal_wrapped(|ui|{
            ui.checkbox(&mut state.raw_export,"활성 레이어만 내보내기");
            if ui.add_enabled(g.w as u64*g.h as u64<=MAX_FRAME_PIXELS,egui::Button::new(format!("#{src} PNG 내보내기"))).clicked(){
                let stem=name.rsplit('/').next().unwrap_or("texture.png").strip_suffix(".png").unwrap_or("texture");
                if let Some(path)=rfd::FileDialog::new().add_filter("PNG",&["png"]).set_file_name(format!("{stem}-frame-{src}.png")).save_file(){
                    state.notice=Some(match self.extract_frame(g,src,state.raw_export).and_then(|im|export_frame(&project.dir,&path,&im)){
                        Ok(())=>format!("프레임 #{src} 내보내기 완료"),
                        Err(e)=>format!("내보내기 실패: {e:#}")
                    });
                }
            }
            if ui.add_enabled(permitted(&self.stack,g,false),egui::Button::new(format!("#{dst} PNG 가져오기"))).clicked(){
                if let Some(path)=rfd::FileDialog::new().add_filter("PNG",&["png"]).pick_file(){
                    state.draft=None;
                    match read_frame(&path){
                        Ok(image)=>{
                            state.notice=None;state.resize=false;
                            state.draft=Some(ImportDraft{key,name:path.file_name().unwrap_or_default().to_string_lossy().into_owned(),image,preview:None});
                        },
                        Err(e)=>state.notice=Some(format!("가져오기 실패: {e:#}"))
                    }
                }
            }
        });
        ui.weak("내보내기는 프로젝트 외부의 새 PNG 파일만 허용 · 현재 편집 이미지 기준");
        let mut discard=false;let mut apply=None;
        if let Some(d)=&mut state.draft{
            ui.label(format!("{} · {} × {} → {} × {} px · 대상 #{}",d.name,d.image.width(),d.image.height(),g.w,g.h,dst));
            let mismatch=d.image.dimensions()!=(g.w,g.h);
            if mismatch{
                ui.checkbox(&mut state.resize,"프레임 크기에 맞춰 최근접 리사이즈 (비율 변경 가능)");
            }
            if d.preview.is_none(){
                let q=Region{x:0,y:0,w:d.image.width(),h:d.image.height()};
                pixel_effects::upload(ui,&mut d.preview,"frame-import",&pixel_effects::sample(&d.image,q));
            }
            if let Some(t)=&d.preview{pixel_effects::show_texture(ui,t,96.);}
            ui.weak("원본 파일 미리보기 · 적용 시 활성 레이어 대상 슬롯만 RGBA 교체 · 다른 레이어/메타데이터 유지");
            ui.horizontal_wrapped(|ui|{
                if ui.add_enabled(permitted(&self.stack,g,false)&&(!mismatch||state.resize),egui::Button::new("대상 슬롯 덮어쓰기 (실행 취소 1회)")).clicked(){apply=Some(prepare_frame(&d.image,g,state.resize));}
                if ui.button("취소").clicked(){discard=true;}
            });
        }
        if let Some(result)=apply{
            state.notice=Some(match result{
                Ok(im)=>{changed=self.import_frame(key,&im);discard=true;if changed{"프레임 가져오기 완료 · 저장 필요".into()}else{"변경 없음 또는 편집 상태 불일치".into()}},
                Err(e)=>format!("가져오기 실패: {e:#}")
            });
        }
        if discard{state.draft=None;state.resize=false;}
        if let Some(n)=&state.notice{ui.label(n);}
        changed
    }
}
const MAX_EXPORT_PIXELS:u64=16*1024*1024;
const MAX_EXPORT_ENTRIES:usize=4096;
#[derive(Clone,Copy,Debug,PartialEq,Eq,Default)]
enum ExportOrder{#[default] Slots,Playback}
#[derive(Default)]
struct BatchExport{order:ExportOrder,raw:bool,notice:Option<String>}
#[derive(Clone,Debug,serde::Serialize,PartialEq,Eq)]
struct ExportEntry{file:String,index:u32,ticks:Option<u32>}
fn export_plan(g:Grid,a:&Animation,order:ExportOrder)->AnyResult<Vec<ExportEntry>>{
    if g!=Grid::of(a)||g.count()==0||g.w as u64*g.h as u64>MAX_FRAME_PIXELS{bail!("Invalid or oversized frame grid");}
    let count=match order{ExportOrder::Slots=>g.count()as usize,ExportOrder::Playback=>a.frames.len()};
    if count==0||count>MAX_EXPORT_ENTRIES||g.w as u64*g.h as u64*count as u64>MAX_EXPORT_PIXELS{bail!("Batch export exceeds 4096 entries or 16777216 pixels");}
    let result=match order{
        ExportOrder::Slots=>(0..g.count()).map(|i|ExportEntry{file:format!("frame-{i:04}.png"),index:i,ticks:None}).collect(),
        ExportOrder::Playback=>a.frames.iter().enumerate().map(|(step,f)|ExportEntry{file:format!("step-{step:04}-frame-{:04}.png",f.index),index:f.index,ticks:Some(f.ticks)}).collect(),
    };
    Ok(result)
}
fn write_batch<W:Write+std::io::Seek>(writer:W,image:&RgbaImage,g:Grid,a:&Animation,order:ExportOrder,raw:bool)->AnyResult<W>{
    let entries=export_plan(g,a,order)?;
    if g.w.checked_mul(g.cols)!=Some(image.width())||g.h.checked_mul(g.rows)!=Some(image.height()){bail!("Image dimensions do not match frame grid");}
    let mut zip=zip::ZipWriter::new(writer);
    let opts=zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for entry in &entries{
        let q=g.cell(entry.index).context("Invalid slot index")?;
        let frame=q.crop(image).context("Cannot extract frame")?;
        zip.start_file(&entry.file,opts)?;zip.write_all(&encode_frame(&frame)?)?;
    }
    // Manifest preserves timing even for physical-slot export and documents duplicate playback steps.
    let manifest=serde_json::json!({
        "format":1,"order":if order==ExportOrder::Slots{"slots"}else{"playback"},
        "source":if raw{"active_layer"}else{"composite"},
        "width":g.w,"height":g.h,"columns":g.cols,"rows":g.rows,"interpolate":a.interpolate,
        "files":entries,"playback":a.frames.iter().map(|f|serde_json::json!({"index":f.index,"ticks":f.ticks})).collect::<Vec<_>>()
    });
    zip.start_file("frames.json",opts)?;zip.write_all(&serde_json::to_vec_pretty(&manifest)?)?;
    Ok(zip.finish()?)
}
fn export_batch(project:&Path,path:&Path,image:&RgbaImage,g:Grid,a:&Animation,order:ExportOrder,raw:bool)->AnyResult<()>{
    // Complete the archive in a temporary file; no partial final ZIP or clobber.
    let parent=path.parent().filter(|p|!p.as_os_str().is_empty()).unwrap_or(Path::new(".")).canonicalize()?;
    if parent.starts_with(project.canonicalize()?){bail!("Export outside the project directory");}
    let dest=parent.join(path.file_name().context("Missing output filename")?);
    if dest.extension().and_then(|s|s.to_str()).is_none_or(|s|!s.eq_ignore_ascii_case("zip")){bail!("Choose a .zip filename");}
    if std::fs::symlink_metadata(&dest).is_ok(){bail!("Output already exists");}
    let mut tmp=tempfile::NamedTempFile::new_in(&parent)?;
    write_batch(tmp.as_file_mut(),image,g,a,order,raw)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(dest).context("Could not publish archive; existing file is not overwritten")?;
    Ok(())
}
impl Pixel{
    fn batch_export_ui(&self,ui:&mut Ui,project:&Project,name:&str,g:Grid,a:&Animation,state:&mut BatchExport){
        crate::ui_kit::section(ui,"프레임 일괄 내보내기 (ZIP)","⬆","프레임 일괄 내보내기 (ZIP)",false,|ui|{
            ui.horizontal_wrapped(|ui|{
                ui.selectable_value(&mut state.order,ExportOrder::Slots,"원본 슬롯 순서");
                ui.selectable_value(&mut state.order,ExportOrder::Playback,"실제 재생 순서");
                ui.checkbox(&mut state.raw,"활성 레이어만");
            });
            let can=match export_plan(g,a,state.order){
                Ok(plan)=>{ui.label(format!("PNG {}개 + frames.json · 현재 편집 이미지 기준",plan.len()));true},
                Err(e)=>{ui.colored_label(Color32::YELLOW,e.to_string());false}
            };
            ui.weak("재생 순서는 반복 프레임도 개별 파일로 저장 · 시간/인덱스는 frames.json에 기록 · 프로젝트 외부 새 ZIP만 허용");
            if ui.add_enabled(can,egui::Button::new("프레임 ZIP 저장")).clicked(){
                let stem=name.rsplit('/').next().unwrap_or("texture.png").strip_suffix(".png").unwrap_or("texture");
                if let Some(path)=rfd::FileDialog::new().add_filter("ZIP",&["zip"]).set_file_name(format!("{stem}-frames.zip")).save_file(){
                    let im=if state.raw{self.stack.layers[self.stack.active].pixels.as_ref()}else{&self.image};
                    state.notice=Some(match export_batch(&project.dir,&path,im,g,a,state.order,state.raw){
                        Ok(())=>"프레임 ZIP 내보내기 완료".into(),Err(e)=>format!("내보내기 실패: {e:#}")
                    });
                }
            }
            if let Some(n)=&state.notice{ui.label(n);}
        });
    }
}
#[cfg(test)]
mod tests{
    use super::*;use image::Rgba;use crate::pixel::Layer;
    fn grid()->Grid{Grid{w:2,h:1,cols:2,rows:2}}
    fn fixture()->Pixel{Pixel::new(RgbaImage::from_fn(4,2,|x,y|Rgba([x as u8,y as u8,100,if x==1{0}else{255}])))}
    #[test]fn thumbnail_pages_are_bounded_and_clamped(){
        assert_eq!(thumb_range(0,0),0..0);
        assert_eq!(thumb_range(1,99),0..1);
        assert_eq!(thumb_range(25,0),0..24);
        assert_eq!(thumb_range(25,1),24..25);
        assert_eq!(thumb_range(4096,u32::MAX),4080..4096);
    }
    #[test]fn thumbnail_uses_native_slot_and_preserves_aspect(){
        let p=fixture();
        let im=thumb_image(&p.image,grid().cell(3).unwrap());
        assert_eq!(im,grid().cell(3).unwrap().crop(&p.image).unwrap());
        let wide=RgbaImage::from_pixel(256,32,Rgba([7,8,9,100]));
        let thumb=thumb_image(&wide,Region{x:0,y:0,w:256,h:32});
        assert_eq!(thumb.dimensions(),(64,8));
        assert_eq!(thumb.get_pixel(0,0).0,[7,8,9,100]);
    }
    #[test]fn thumbnail_cache_invalidates_during_same_revision_stroke(){
        let mut p=fixture();
        p.snapshot();
        let rev=p.stack.revision;
        p.sheet.thumbs.key=Some((grid(),rev,0));
        p.stack.active_mut().put_pixel(0,0,Rgba([1,2,3,4]));
        p.changed();
        assert_eq!(p.stack.revision,rev);
        assert!(p.sheet.thumbs.key.is_none());
    }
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

    #[test]fn frame_png_roundtrip_preserves_hidden_rgb(){
        let im=RgbaImage::from_fn(2,1,|x,_|Rgba([12,34,x as u8,if x==0{0}else{128}]));
        let dir=tempfile::tempdir().unwrap();let path=dir.path().join("f.png");
        std::fs::write(&path,encode_frame(&im).unwrap()).unwrap();
        assert_eq!(read_frame(&path).unwrap(),im);
        std::fs::write(&path,b"not png").unwrap();assert!(read_frame(&path).is_err());
    }
    #[test]fn resize_requires_opt_in_and_preserves_rgba(){
        let im=RgbaImage::from_pixel(1,1,Rgba([1,2,3,0]));
        assert!(prepare_frame(&im,grid(),false).is_err());
        let out=prepare_frame(&im,grid(),true).unwrap();
        assert_eq!(out,RgbaImage::from_pixel(2,1,Rgba([1,2,3,0])));
    }
    #[test]fn import_is_local_undoable_and_does_not_modify_other_layers(){
        let mut p=fixture();let before=p.image.clone();
        let mut layer=Layer::new("hidden".into(),RgbaImage::from_pixel(4,2,Rgba([7;4])));layer.visible=false;p.stack.layers.push(layer);
        let old=p.stack.layers[1].pixels.clone();
        let im=RgbaImage::from_pixel(2,1,Rgba([9,8,7,128]));
        assert!(p.import_frame(p.import_key(grid(),3),&im));assert_eq!(p.image.get_pixel(2,1).0,[9,8,7,128]);assert_eq!(p.image.get_pixel(0,0),before.get_pixel(0,0));assert_eq!(p.stack.layers[1].pixels,old);
        assert!(!p.import_frame(p.import_key(grid(),3),&im));assert_eq!(p.undo.len(),1);assert!(p.restore(false));assert_eq!(p.image,before);
    }
    #[test]fn stale_import_and_locked_layer_rejected(){
        let mut p=fixture();let key=p.import_key(grid(),0);let im=RgbaImage::new(2,1);
        p.stack.layers[0].locked=true;assert!(!p.import_frame(key,&im));
        p.stack.layers[0].locked=false;p.snapshot();assert!(!p.import_frame(key,&im));assert!(!p.import_frame(p.import_key(grid(),5),&im));
    }
    #[test]fn composite_and_raw_export_are_distinct(){
        let mut p=fixture();let raw=p.extract_frame(grid(),0,true).unwrap();
        p.stack.layers.push(Layer::new("top".into(),RgbaImage::from_pixel(4,2,Rgba([255,0,0,255]))));p.changed();
        assert_eq!(p.extract_frame(grid(),0,true).unwrap(),raw);
        assert_eq!(p.extract_frame(grid(),0,false).unwrap(),RgbaImage::from_pixel(2,1,Rgba([255,0,0,255])));
    }
    #[test]fn export_refuses_project_and_existing_targets(){
        let dir=tempfile::tempdir().unwrap();let root=dir.path().join("project");std::fs::create_dir(&root).unwrap();
        let im=RgbaImage::new(2,1);assert!(export_frame(&root,&root.join("inside.png"),&im).is_err());
        let out=dir.path().join("out.png");export_frame(&root,&out,&im).unwrap();assert_eq!(read_frame(&out).unwrap(),im);
        assert!(export_frame(&root,&out,&RgbaImage::from_pixel(2,1,Rgba([255;4]))).is_err());assert_eq!(read_frame(&out).unwrap(),im);
    }

    fn export_animation()->Animation{
        Animation::parse(&serde_json::json!({"animation":{"width":2,"height":1,"frametime":3,"interpolate":true,"frames":[3,{"index":0,"time":7},3]}}),4,2).unwrap().unwrap()
    }
    #[test]fn batch_plan_physical_and_repeated_playback(){
        let a=export_animation();let slots=export_plan(grid(),&a,ExportOrder::Slots).unwrap();
        assert_eq!(slots.iter().map(|f|f.index).collect::<Vec<_>>(),vec![0,1,2,3]);
        assert!(slots.iter().all(|f|f.ticks.is_none()));
        let steps=export_plan(grid(),&a,ExportOrder::Playback).unwrap();
        assert_eq!(steps.iter().map(|f|(f.index,f.ticks)).collect::<Vec<_>>(),vec![(3,Some(3)),(0,Some(7)),(3,Some(3))]);
        assert_ne!(steps[0].file,steps[2].file);
    }
    #[test]fn batch_zip_png_and_manifest_roundtrip(){
        let p=fixture();let a=export_animation();
        let output=write_batch(Cursor::new(vec![]),&p.image,grid(),&a,ExportOrder::Playback,false).unwrap();
        let mut zip=zip::ZipArchive::new(Cursor::new(output.into_inner())).unwrap();assert_eq!(zip.len(),4);
        let mut b=vec![];zip.by_name("step-0000-frame-0003.png").unwrap().read_to_end(&mut b).unwrap();
        assert_eq!(image::load_from_memory_with_format(&b,image::ImageFormat::Png).unwrap().to_rgba8(),p.extract_frame(grid(),3,false).unwrap());
        let m:Value=serde_json::from_reader(zip.by_name("frames.json").unwrap()).unwrap();
        assert_eq!(m["playback"][1]["ticks"],7);assert_eq!(m["interpolate"],true);assert_eq!(m["files"][2]["index"],3);
    }
    #[test]fn batch_budget_and_wrong_grid(){
        let a=export_animation();assert!(export_plan(Grid{w:1,..grid()},&a,ExportOrder::Slots).is_err());
        let m=serde_json::json!({"animation":{"width":1024,"height":1024,"frames":vec![0;17]}});
        let a=Animation::parse(&m,1024,1024).unwrap().unwrap();
        assert!(export_plan(Grid::of(&a),&a,ExportOrder::Playback).is_err());
        assert!(export_plan(Grid::of(&a),&a,ExportOrder::Slots).is_ok());
    }
    #[test]fn batch_export_no_overwrite_or_project_output(){
        let dir=tempfile::tempdir().unwrap();let project=dir.path().join("project");std::fs::create_dir(&project).unwrap();
        let p=fixture();let a=export_animation();let out=dir.path().join("frames.zip");
        assert!(export_batch(&project,&project.join("inside.zip"),&p.image,grid(),&a,ExportOrder::Slots,false).is_err());
        export_batch(&project,&out,&p.image,grid(),&a,ExportOrder::Slots,false).unwrap();
        let bytes=std::fs::read(&out).unwrap();
        assert!(export_batch(&project,&out,&p.image,grid(),&a,ExportOrder::Playback,true).is_err());assert_eq!(std::fs::read(&out).unwrap(),bytes);
    }
    #[test]fn failed_batch_does_not_publish_partial_archive(){
        let dir=tempfile::tempdir().unwrap();let project=dir.path().join("project");std::fs::create_dir(&project).unwrap();
        let out=dir.path().join("broken.zip");let a=export_animation();
        assert!(export_batch(&project,&out,&RgbaImage::new(1,1),grid(),&a,ExportOrder::Slots,false).is_err());
        assert!(!out.exists());assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(),1);
    }
    #[test]fn raw_manifest_and_no_editor_mutation(){
        let p=fixture();let before=p.image.clone();let a=export_animation();
        let out=write_batch(Cursor::new(vec![]),&p.stack.layers[0].pixels,grid(),&a,ExportOrder::Slots,true).unwrap();
        let mut zip=zip::ZipArchive::new(Cursor::new(out.into_inner())).unwrap();let m:Value=serde_json::from_reader(zip.by_name("frames.json").unwrap()).unwrap();
        assert_eq!(m["source"],"active_layer");assert_eq!(m["files"].as_array().unwrap().len(),4);assert_eq!(p.image,before);assert!(p.undo.is_empty());
    }
}
