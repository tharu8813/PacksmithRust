//! Model workbench with orthographic camera, Glow depth rendering and a painter fallback.
use crate::{core::Project,mesh::Mesh};
use anyhow::{bail,Result};
use eframe::egui::{self,Color32,ColorImage,Pos2,Rect,TextureHandle,TextureOptions,Vec2};
use std::{collections::{BTreeMap,BTreeSet},path::Path,sync::atomic::{AtomicBool,Ordering}};

#[path="viewport_material.rs"]
mod materials;
const MAX_TEXTURES:usize=64;
const MAX_SOURCE_SIDE:u32=4096;
const MAX_SOURCE_BYTES:u64=32*1024*1024;
const PREVIEW_SIDE:u32=512;
const MAX_ISSUES:usize=64;

#[derive(Default)]
pub struct Prepared{
    images:BTreeMap<String,ColorImage>,
    issues:Vec<String>,
    animated:BTreeMap<String,crate::animated_texture::Sprite>,
    materials:materials::Prepared,
}
impl Prepared{pub fn add_issue(&mut self,issue:String){self.issues.push(issue);}}
fn decode(path:&Path)->Result<ColorImage>{
    if std::fs::metadata(path)?.len()>MAX_SOURCE_BYTES{bail!("PNG exceeds preview byte limit");}
    let (w,h)=image::ImageReader::open(path)?.into_dimensions()?;
    if w==0||h==0||w>MAX_SOURCE_SIDE||h>MAX_SOURCE_SIDE{bail!("PNG exceeds preview dimensions");}
    let image=image::ImageReader::open(path)?.decode()?.to_rgba8();
    Ok(preview_image(&image))
}
fn preview_image(image:&image::RgbaImage)->ColorImage{
    let (w,h)=image.dimensions();
    // Preserve pixel art and the source aspect ratio. Animation strips remain intact.
    if w.max(h)<=PREVIEW_SIDE{
        return ColorImage::from_rgba_unmultiplied([w as usize,h as usize],image.as_raw());
    }
    let scale=PREVIEW_SIDE as f32/w.max(h) as f32;
    let rgba=image::imageops::resize(image,((w as f32*scale).round()as u32).max(1),((h as f32*scale).round()as u32).max(1),image::imageops::FilterType::Nearest);
    ColorImage::from_rgba_unmultiplied([rgba.width()as usize,rgba.height()as usize],rgba.as_raw())
}
pub fn prepare(project:&Project,mesh:&Mesh,cancel:&AtomicBool)->Result<Prepared>{
    prepare_with_overlays(project,mesh,&BTreeMap::new(),cancel)
}
pub fn prepare_with_overlays(project:&Project,mesh:&Mesh,overlays:&BTreeMap<String,image::RgbaImage>,cancel:&AtomicBool)->Result<Prepared>{
    prepare_animated(project,mesh,overlays,&BTreeMap::new(),cancel)
}
pub fn prepare_animated(project:&Project,mesh:&Mesh,overlays:&BTreeMap<String,image::RgbaImage>,metadata:&BTreeMap<String,serde_json::Value>,cancel:&AtomicBool)->Result<Prepared>{
    let names:BTreeSet<_>=mesh.surfaces.iter().filter_map(|s|s.texture.as_ref()).collect();
    let mut out=Prepared::default();let mut animated_bytes=0usize;
    for (i,name) in names.into_iter().enumerate(){
        if cancel.load(Ordering::Relaxed){bail!("Cancelled")}
        if i>=MAX_TEXTURES{out.issues.push("Preview texture limit reached (64)".into());break;}
        match crate::animated_texture::prepare(project,name,overlays,metadata,cancel){
            Ok(Some(mut sprite))=>{
                let initial=sprite.frame(0,cancel)?;
                if let Some(image)=initial{
                    out.materials.prepare_animated_one(project,name,overlays,metadata,cancel,sprite.animation());
                    out.images.insert(name.clone(),preview_image(&image));
                    let bytes=sprite.bytes();
                    if out.animated.len()<16&&bytes<=32usize.saturating_mul(1024*1024).saturating_sub(animated_bytes){
                        animated_bytes+=bytes;out.animated.insert(name.clone(),sprite);
                    }else{
                        out.materials.freeze(name);
                        if out.issues.len()<MAX_ISSUES{out.issues.push(format!("{name}: animation budget reached; first frame only"));}
                    }
                    continue;
                }
            },
            Ok(None)=>{},
            Err(e)=>{
                if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
                if out.issues.len()<MAX_ISSUES{out.issues.push(format!("{name}: animation: {e:#}; static texture fallback"));}
            }
        }
        let decoded=if let Some(image)=overlays.get(name){Ok(preview_image(image))}else{project.local(name).ok_or_else(||anyhow::anyhow!("Texture not available locally")).and_then(|p|decode(&p))};
        match decoded{
            Ok(image)=>{
                out.materials.prepare_one(project,name,overlays,metadata,cancel);
                out.images.insert(name.clone(),image);
            }
            Err(e)=>{if out.issues.len()<MAX_ISSUES{out.issues.push(format!("{name}: {e}"));}}
        }
    }
    if cancel.load(Ordering::Relaxed){bail!("Cancelled")}
    Ok(out)
}

#[derive(Clone,Copy,Debug)]
struct Camera{yaw:f32,pitch:f32,zoom:f32}
impl Default for Camera{fn default()->Self{Self{yaw:35f32.to_radians(),pitch:25f32.to_radians(),zoom:1.}}}
impl Camera{
    // The camera is located in positive view Z; larger Z is nearer.
    fn rotation(self)->impl Fn([f32;3])->[f32;3]{
        let (sy,cy)=self.yaw.sin_cos();let(sp,cp)=self.pitch.sin_cos();
        move|p|{
            let x=p[0]*cy-p[2]*sy;let z=p[0]*sy+p[2]*cy;
            [x,p[1]*cp-z*sp,p[1]*sp+z*cp]
        }
    }
    fn rotate(self,p:[f32;3])->[f32;3]{self.rotation()(p)}
    fn orbit(&mut self,delta:Vec2){
        self.yaw=(self.yaw-delta.x*0.012).rem_euclid(std::f32::consts::TAU);
        self.pitch=(self.pitch+delta.y*0.012).clamp(-1.5,1.5);
    }
}
fn framing(bounds:([f32;3],[f32;3]))->([f32;3],f32){
    let (a,b)=bounds;
    let center=std::array::from_fn(|i|(a[i]+b[i])*0.5);
    let diameter=(0..3).map(|i|(b[i]-a[i]).powi(2)).sum::<f32>().sqrt().max(0.001);
    (center,diameter)
}
#[derive(Clone,Copy,Debug,Default,Eq,PartialEq)]
enum Tool{#[default] Move,Resize,Rotate}
#[derive(Clone,Copy,Debug)]
struct RingDrag{last:f64,raw:f64}
const RING_RADIUS:f32=52.;
#[derive(Clone,Copy,Debug,Default,Eq,PartialEq)]
enum Inspector{#[default] Elements,Transform,Uv,Faces}
#[derive(Clone,Copy,Debug,Default,Eq,PartialEq)]
enum CompactPane{#[default] Viewport,Inspector}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum DocumentAction{Save,Undo,Redo}
#[derive(Default)]
pub struct WorkbenchAction{pub edit:Option<crate::element_edit::Action>,pub document:Option<DocumentAction>}
/// Keep both columns usable. Smaller workspaces switch to a tabbed layout.
fn split_width(width:f32,gap:f32,requested:f32)->Option<(f32,f32)>{
    let usable=width-gap;
    if !usable.is_finite()||usable<660.{return None;}
    let inspector=requested.clamp(300.,(usable-360.).min(520.));
    Some((usable-inspector,inspector))
}
pub struct Preview{
    pub open:bool,
    camera:Camera,
    wireframe:bool,
    two_sided:bool,
    unlit:bool,
    prepared:Prepared,
    textures:BTreeMap<String,TextureHandle>,
    fallback:Option<TextureHandle>,
    depth:crate::depth_preview::Depth,
    use_depth:bool,
    blend_alpha:bool,
    alpha_modes:BTreeMap<String,crate::depth_preview::AlphaMode>,
    alpha_masks:BTreeMap<String,crate::picking::AlphaMask>,
    selected:Option<usize>,
    selected_face:Option<crate::mesh::Direction>,
    draft:Option<crate::element_edit::Draft>,
    move_axis:Option<usize>,
    captured_axis:Option<usize>,
    tool:Tool,
    ring_drag:Option<RingDrag>,
    add_texture:String,
    delete_confirm:Option<(usize,serde_json::Value)>,
    pending_selection:Option<(Vec<serde_json::Value>,Option<usize>)>,
    uv:Option<crate::uv_edit::Draft>,
    faces:crate::face_edit::Panel,
    add_browser:crate::texture_browser::Browser,
    uv_browser:crate::texture_browser::Browser,
    inspector:Inspector,
    compact:CompactPane,
    inspector_width:f32,
    display_context:Option<crate::display_edit::Context>,
    animation_clock:crate::animated_texture::Clock,
    animation_cursor:usize,
    material_inspector:materials::Inspector,
    pbr_enabled:bool,pbr_light:crate::depth_preview::Lighting,
}
impl Default for Preview{fn default()->Self{Self{open:false,camera:Camera::default(),wireframe:false,two_sided:false,unlit:false,prepared:Prepared::default(),textures:BTreeMap::new(),fallback:None,depth:Default::default(),use_depth:true,blend_alpha:true,alpha_modes:BTreeMap::new(),alpha_masks:BTreeMap::new(),selected:None,selected_face:None,draft:None,move_axis:None,captured_axis:None,tool:Tool::Move,ring_drag:None,add_texture:"#all".into(),delete_confirm:None,pending_selection:None,uv:None,faces:Default::default(),add_browser:Default::default(),uv_browser:Default::default(),inspector:Inspector::Elements,compact:CompactPane::Viewport,inspector_width:360.,display_context:None,animation_clock:Default::default(),animation_cursor:0,material_inspector:Default::default(),pbr_enabled:false,pbr_light:Default::default()}}}
impl Preview{
    pub fn clear(&mut self){self.depth.request_release();let depth=self.depth.clone();let width=self.inspector_width;*self=Self::default();self.depth=depth;self.inspector_width=width;}
    pub fn gpu_release_pending(&self)->bool{self.depth.release_pending()}
    pub(crate) fn gpu_allocated(&self)->bool{self.depth.gpu_allocated()}
    pub(crate) fn gpu_has_vertices(&self)->bool{self.depth.gpu_has_vertices()}
    pub(crate) fn gpu_error(&self)->Option<String>{self.depth.error()}
    pub(crate) fn texture_size(&self,name:&str)->Option<[usize;2]>{self.textures.get(name).map(TextureHandle::size)}
    pub fn collect_retired_gpu(&self,gl:&eframe::glow::Context){self.depth.collect_retired(gl);}
    pub fn destroy_gpu(&self,gl:&eframe::glow::Context){self.depth.destroy(gl);}
    pub fn clear_selection(&mut self){self.selected=None;self.selected_face=None;self.draft=None;self.move_axis=None;self.captured_axis=None;self.ring_drag=None;self.delete_confirm=None;self.uv=None;self.faces=Default::default();}
    pub fn select_after_refresh(&mut self,result:crate::element_edit::ListResult){self.clear_selection();self.pending_selection=Some((result.elements,result.selection));}
    pub fn finish_selection(&mut self,elements:&[serde_json::Value]){if let Some((expected,selection))=self.pending_selection.take(){if expected.as_slice()==elements{self.selected=selection.filter(|i|*i<elements.len());}}}
    pub fn replace(&mut self,prepared:Prepared){
        self.prepared=prepared;self.textures.clear();self.alpha_modes.clear();self.alpha_masks.clear();self.animation_clock.reset();self.animation_cursor=0;self.material_inspector=Default::default();
    }
    fn upload(&mut self,ctx:&egui::Context){
        // Bound uploads per frame; request another frame for outstanding textures.
        let keys:Vec<_>=self.prepared.images.keys().take(8).cloned().collect();
        for key in keys{if let Some(image)=self.prepared.images.remove(&key){
            self.alpha_modes.insert(key.clone(),crate::depth_preview::AlphaMode::classify(&image));
            self.alpha_masks.insert(key.clone(),crate::picking::AlphaMask::new(&image));
            let handle=ctx.load_texture(format!("preview/{key}"),image,TextureOptions::NEAREST);
            self.textures.insert(key,handle);
        }}
        if !self.prepared.images.is_empty(){ctx.request_repaint();}
        self.animate(ctx);
        if self.fallback.is_none(){
            self.fallback=Some(ctx.load_texture("preview/missing",
                ColorImage::from_rgba_unmultiplied([2,2],&[255,0,255,255,0,0,0,255,0,0,0,255,255,0,255,255]),
                TextureOptions::NEAREST));
        }
    }
    fn animate(&mut self,ctx:&egui::Context){
        let keys:Vec<_>=self.prepared.animated.keys().cloned().collect();
        if keys.is_empty(){return;}
        let tick=self.animation_clock.tick();
        let mut updates=0;
        // Round-robin: a large/fast texture cannot starve later textures.
        for _ in 0..keys.len(){
            let key=&keys[self.animation_cursor%keys.len()];
            self.animation_cursor=(self.animation_cursor+1)%keys.len();
            let Some(handle)=self.textures.get_mut(key)else{continue;};
            let Some(sprite)=self.prepared.animated.get_mut(key)else{continue;};
            match sprite.frame(tick,&AtomicBool::new(false)){
                Ok(Some(frame))=>{
                    let image=preview_image(&frame);
                    self.alpha_modes.insert(key.clone(),crate::depth_preview::AlphaMode::classify(&image));
                    self.alpha_masks.insert(key.clone(),crate::picking::AlphaMask::new(&image));
                    handle.set(image,TextureOptions::NEAREST);
                    self.prepared.materials.advance(key,tick);
                    updates+=1;
                    if updates>=4{ctx.request_repaint();break;}
                },
                Ok(None)=>{},
                Err(e)=>{if self.prepared.issues.len()<MAX_ISSUES{self.prepared.issues.push(format!("{key}: animation frame: {e:#}"));}sprite.disable();self.prepared.materials.freeze(key);}
            }
        }
        if self.animation_clock.playing(){ctx.request_repaint_after(std::time::Duration::from_millis(50));}
    }
    fn pbr_controls(&mut self,ui:&mut egui::Ui){
        if !self.prepared.materials.has_materials(){return;}
        let available=self.use_depth&&!self.unlit&&self.depth.error().is_none()&&self.depth.pbr_error().is_none();
        ui.add_enabled(available,egui::Checkbox::new(&mut self.pbr_enabled,"GPU PBR 조명 (실험)"));
        if let Some(e)=self.depth.pbr_error(){ui.colored_label(Color32::YELLOW,format!("PBR 초기화 실패 · 일반 렌더링: {e}"));}
        if self.pbr_enabled&&available{
            crate::ui_kit::section(ui,"pbr_light_controls","☀","PBR 조명 설정",false,|ui|{
            ui.horizontal_wrapped(|ui|{
                ui.add(egui::Slider::new(&mut self.pbr_light.azimuth,-180..=180).text("광원 방위각"));
                ui.add(egui::Slider::new(&mut self.pbr_light.elevation,-90..=90).text("고도"));
                ui.add(egui::Slider::new(&mut self.pbr_light.intensity,0..=300).text("광원 %"));
                ui.add(egui::Slider::new(&mut self.pbr_light.ambient,0..=100).text("환경광 %"));
            });
            crate::ui_kit::section(ui,"환경 반사 및 추가 재질 효과","▷","환경 반사 및 추가 재질 효과",false,|ui|{
                use crate::depth_preview::Environment;
                let light=&mut self.pbr_light;
                ui.horizontal_wrapped(|ui|{
                    ui.selectable_value(&mut light.environment,Environment::Studio,"스튜디오");
                    ui.selectable_value(&mut light.environment,Environment::Outdoor,"야외");
                    ui.selectable_value(&mut light.environment,Environment::Neutral,"중립");
                });
                ui.add(egui::Slider::new(&mut light.reflection,0..=200).text("환경 반사 %"));
                ui.add(egui::Slider::new(&mut light.wetness,0..=100).text("습윤도 (다공성) %"));
                ui.add(egui::Slider::new(&mut light.scattering,0..=100).text("표면하 산란 근사 %"));
                ui.add(egui::Slider::new(&mut light.parallax,0..=100).text("높이 깊이 (POM) %"));
                ui.add_enabled_ui(light.parallax>0,|ui|{
                    use crate::depth_preview::ParallaxQuality;
                    ui.horizontal_wrapped(|ui|{
                        ui.selectable_value(&mut light.parallax_quality,ParallaxQuality::Low,"8 샘플");
                        ui.selectable_value(&mut light.parallax_quality,ParallaxQuality::Medium,"16 샘플");
                        ui.selectable_value(&mut light.parallax_quality,ParallaxQuality::High,"24 샘플");
                    });
                });
                ui.weak("노멀 A 높이 기반 · 불투명 픽셀만 이동 · 면 UV 경계 밖은 원래 좌표 사용");
                if ui.button("PBR 조명 초기화").clicked(){*light=Default::default();}
                ui.weak("절차적 환경광 · 실제 HDR 환경 맵/볼륨 산란 아님 · 선택적 효과는 기본 꺼짐");
            });
            });
            ui.weak("LabPBR 근사 · 애니메이션 재질은 원본과 동기화 · 미연결 재질 및 조명 끈 면은 일반 렌더링");
        }
    }
    fn animation_controls(&mut self,ui:&mut egui::Ui){
        if self.prepared.animated.is_empty(){return;}
        ui.horizontal_wrapped(|ui|{
            ui.weak(format!("애니메이션 텍스처 {}개",self.prepared.animated.len()));
            if ui.button(if self.animation_clock.playing(){"재생 정지"}else{"재생 시작"}).clicked(){
                self.animation_clock.toggle();ui.ctx().request_repaint();
            }
            if ui.button("처음부터").clicked(){self.animation_clock.reset();ui.ctx().request_repaint();}
            if ui.add_enabled(!self.animation_clock.playing(),egui::Button::new("+ 1 tick")).clicked(){self.animation_clock.step();ui.ctx().request_repaint();}
        });
    }
    fn has_dirty_draft(&self)->bool{
        self.draft.as_ref().is_some_and(|d|!d.command().is_ok_and(|c|c.expected==c.replacement))||self.uv.as_ref().is_some_and(|d|d.dirty())
    }
    fn sync_draft(&mut self,editable:Option<&[serde_json::Value]>){
        let current=self.selected.and_then(|i|editable.and_then(|a|a.get(i)).map(|v|(i,v)));
        let Some((i,value))=current else{self.draft=None;self.move_axis=None;self.captured_axis=None;self.ring_drag=None;self.uv=None;return;};
        if !self.draft.as_ref().is_some_and(|d|d.index==i&&d.expected==*value){
            self.draft=crate::element_edit::Draft::new(i,value).ok();self.move_axis=None;self.captured_axis=None;self.ring_drag=None;
        }
        if self.uv.as_ref().is_some_and(|d|d.index!=i||d.expected!=*value){self.uv=None;}
    }
    pub fn show(&mut self,ctx:&egui::Context,name:&str,mesh:&Mesh,enabled:bool,status:Option<&str>,editable:Option<&[serde_json::Value]>,resolved:&crate::model_resolver::Resolved,has_parent:bool,source:&mut crate::texture_browser::Source<'_>,history:(bool,bool,bool))->WorkbenchAction{
        if !self.open{return WorkbenchAction::default();}
        let mut command=None;
        let mut list_command=None;
        let mut document=None;
        self.upload(ctx);
        let mut open=self.open;
        egui::Window::new("3D 모델 작업 공간").id(egui::Id::new("model_viewport"))
            .open(&mut open).default_size([1050.,680.]).min_width(340.).resizable(true)
            .show(ctx,|ui|{ui.add_enabled_ui(enabled,|ui|{
                ui.horizontal_wrapped(|ui|{
                    ui.strong("모델 편집");
                    ui.label(name).on_hover_text(name);
                });
                let can_select=status.is_none()&&self.prepared.images.is_empty();
                if let Some(status)=status{ui.colored_label(Color32::YELLOW,status);}else{ui.weak(if editable.is_some(){"자동 갱신 · 로컬 편집"}else{"자동 갱신 · 읽기 전용"});}
                if !mesh.complete{ui.colored_label(Color32::YELLOW,"부분 모델: 기하 또는 텍스처 미해결");}
                if !self.prepared.images.is_empty(){ui.weak("텍스처 업로드 중…");}
                // Do not silently throw away drafts while changing panels or undoing history.
                if can_select{self.sync_draft(editable);}
                let dirty=self.has_dirty_draft();
                ui.horizontal_wrapped(|ui|{
                    let history_enabled=can_select&&!dirty;
                    if ui.add_enabled(history_enabled&&history.0,egui::Button::new("모델 저장")).clicked(){document=Some(DocumentAction::Save);}
                    if ui.add_enabled(history_enabled&&history.1,egui::Button::new("실행 취소")).clicked(){document=Some(DocumentAction::Undo);}
                    if ui.add_enabled(history_enabled&&history.2,egui::Button::new("다시 실행")).clicked(){document=Some(DocumentAction::Redo);}
                    if dirty{
                        ui.colored_label(Color32::YELLOW,"적용되지 않은 초안");
                        if ui.button("초안 편집으로").clicked(){
                            self.inspector=if self.uv.as_ref().is_some_and(|d|d.dirty()){Inspector::Uv}else{Inspector::Transform};
                            self.compact=CompactPane::Inspector;
                        }
                        if ui.button("초안 버리기").clicked(){self.draft=None;self.uv=None;self.captured_axis=None;self.ring_drag=None;self.sync_draft(editable);}
                    }
                });
                crate::ui_kit::toolbar_frame().show(ui,|ui|{ui.horizontal_wrapped(|ui|{
                    if ui.button("카메라 초기화").clicked(){self.camera=Camera::default();}
                    ui.checkbox(&mut self.wireframe,"와이어프레임");
                    ui.checkbox(&mut self.two_sided,"양면");
                    ui.checkbox(&mut self.unlit,"조명 끄기");
                    ui.checkbox(&mut self.use_depth,"GPU 깊이 테스트");
                    ui.add_enabled_ui(self.use_depth,|ui|{ui.checkbox(&mut self.blend_alpha,"반투명 혼합");});
                    ui.add(egui::Slider::new(&mut self.camera.zoom,0.3..=4.).text("확대").logarithmic(true));
                });});
                ui.horizontal_wrapped(|ui|{
                    let previous=self.display_context;
                    ui.add_enabled_ui(!self.has_dirty_draft(),|ui|{
                        egui::ComboBox::from_id_salt("display_preview_context").selected_text(self.display_context.map_or("원본 모델",|c|c.label())).show_ui(ui,|ui|{
                            ui.selectable_value(&mut self.display_context,None,"원본 모델");
                            for c in crate::display_edit::Context::ALL{ui.selectable_value(&mut self.display_context,Some(c),c.label());}
                        });
                    });
                    if previous!=self.display_context{
                        self.clear_selection();
                        if self.display_context.is_some(){self.camera=Camera{yaw:0.,pitch:0.,zoom:1.};}else{self.camera=Camera::default();}
                    }
                });
                self.animation_controls(ui);
                self.pbr_controls(ui);
                self.material_inspector.show(ui,&self.prepared.materials,status.is_some());
                let transformed=if let Some(c)=self.display_context{
                    match crate::display_edit::effective(resolved,c){
                        Ok(t)=>Some(crate::display_edit::transform_mesh(mesh,t,c)),
                        Err(e)=>{ui.colored_label(Color32::YELLOW,format!("표시 변환 오류: {e}"));None}
                    }
                }else{None};
                let display_mode=self.display_context.is_some();
                let shown=transformed.as_ref().unwrap_or(mesh);
                if display_mode{
                    ui.weak("표시 변환 미리보기 · 고정 원점/스케일 · 원본 좌표 편집 비활성화");
                    if transformed.is_none(){ui.colored_label(Color32::YELLOW,"유효하지 않은 display 설정 · 원본 기하 표시");}
                }
                let can_select=can_select&&!display_mode;
                ui.separator();
                let gap=ui.spacing().item_spacing.x;
                if split_width(ui.available_width(),gap*2.+8.,self.inspector_width).is_some(){
                    ui.horizontal(|ui|{
                        ui.label("속성 패널 너비");
                        let max=(ui.available_width()-360.).clamp(300.,520.);
                        ui.add(egui::Slider::new(&mut self.inspector_width,300.0..=max).suffix(" px"));
                    });
                    let (view_width,inspector_width)=split_width(ui.available_width(),gap*2.+8.,self.inspector_width).unwrap();
                    let height=(ui.available_height()-54.).clamp(240.,1000.);
                    ui.horizontal_top(|ui|{
                        ui.allocate_ui_with_layout(Vec2::new(view_width,height),egui::Layout::top_down(egui::Align::Min),|ui|{
                            ui.set_width(view_width);
                            ui.set_height(height);
                            self.viewport_ui(ui,shown,can_select,enabled);
                        });
                        // Explicit divider; independent clipping/scrolling in inspector.
                        let (line,_)=ui.allocate_exact_size(Vec2::new(8.,height),egui::Sense::hover());
                        ui.painter().vline(line.center().x,line.y_range(),egui::Stroke::new(1.,ui.visuals().widgets.noninteractive.bg_stroke.color));
                        ui.allocate_ui_with_layout(Vec2::new(inspector_width,height),egui::Layout::top_down(egui::Align::Min),|ui|{
                            ui.set_width(inspector_width);
                            ui.set_height(height);
                            if display_mode{ui.label("Display 속성은 모델 JSON 편집기에서 수정하세요.");}else{self.inspector_ui(ui,editable,resolved,has_parent,can_select&&enabled,source,&mut command,&mut list_command);}
                        });
                    });
                }else{
                    ui.horizontal(|ui|{
                        ui.selectable_value(&mut self.compact,CompactPane::Viewport,"3D 뷰포트");
                        ui.selectable_value(&mut self.compact,CompactPane::Inspector,"속성 패널");
                    });
                    match self.compact{
                        CompactPane::Viewport=>self.viewport_ui(ui,shown,can_select,enabled),
                        CompactPane::Inspector=>{if display_mode{ui.label("Display 속성은 모델 JSON 편집기에서 수정하세요.");}else{self.inspector_ui(ui,editable,resolved,has_parent,can_select&&enabled,source,&mut command,&mut list_command);}},
                    }
                }
                if let Some(error)=self.depth.error(){ui.colored_label(Color32::YELLOW,format!("GPU 초기화 실패 · 기존 렌더러 사용: {error}"));}
                else{ui.weak(if self.use_depth{if self.blend_alpha{"GPU 깊이 테스트 · 반투명 혼합"}else{"GPU 깊이 테스트 · 컷아웃"}}else{"기존 면 정렬 방식 · 정확도 제한"});}
                if !self.prepared.issues.is_empty(){ui.collapsing(format!("텍스처 안내 {}건",self.prepared.issues.len()),|ui|{
                    egui::ScrollArea::vertical().id_salt("preview_issues").max_height(100.).show(ui,|ui|{
                        for issue in &self.prepared.issues{ui.colored_label(Color32::YELLOW,issue);}
                    });
                });}
            });});
        // Closing this floating workspace does not commit an unapplied draft.
        self.open=open;
        WorkbenchAction{edit:list_command.map(crate::element_edit::Action::List).or_else(||command.map(crate::element_edit::Action::Transform)),document}
    }
    pub fn show_state(&mut self,ctx:&egui::Context,plan:&crate::blockstate::Plan,mesh:&Mesh,enabled:bool,status:Option<&str>){
        if !self.open{return;}
        self.upload(ctx);let mut open=self.open;
        egui::Window::new("블록 상태 3D 미리보기").id(egui::Id::new("blockstate_composite"))
            .default_size([720.,550.]).min_width(340.).open(&mut open).show(ctx,|ui|{
                ui.strong(&plan.source);
                ui.weak(format!("읽기 전용 스냅샷 · 시드 {} · {}개 모델",plan.seed,plan.parts.len()));
                ui.weak(plan.state.iter().map(|(k,v)|format!("{k}={v}")).collect::<Vec<_>>().join(", "));
                if let Some(status)=status{ui.colored_label(Color32::YELLOW,format!("이전 결과 표시 중 · {status}"));}else{ui.weak("자동 갱신 · 현재 적용된 문서 기준");}
                if !mesh.complete{ui.colored_label(Color32::YELLOW,"부분 미리보기 · 진단 확인");}
                ui.add_enabled_ui(enabled,|ui|{
                    ui.horizontal_wrapped(|ui|{
                        if ui.button("카메라 초기화").clicked(){self.camera=Camera::default();}
                        ui.checkbox(&mut self.wireframe,"와이어프레임");ui.checkbox(&mut self.two_sided,"양면");ui.checkbox(&mut self.unlit,"조명 끄기");ui.checkbox(&mut self.use_depth,"GPU 깊이 테스트");
                    });
                    self.animation_controls(ui);
                self.pbr_controls(ui);
                self.material_inspector.show(ui,&self.prepared.materials,status.is_some());
                    self.viewport_ui(ui,mesh,false,enabled);
                });
                if let Some(error)=self.depth.error(){ui.colored_label(Color32::YELLOW,error);}
                crate::ui_kit::section(ui,"모델 및 진단","🔷","모델 및 진단",false,|ui|{
                    egui::ScrollArea::vertical().max_height(140.).show(ui,|ui|{
                        for part in &plan.parts{ui.label(format!("{} · X {}° Y {}° · UV lock {}",part.path,part.x,part.y,part.uvlock));}
                        for issue in mesh.issues.iter().chain(&self.prepared.issues){ui.colored_label(Color32::YELLOW,issue);}
                    });
                });
            });
        self.open=open;
    }
    pub fn show_item(&mut self,ctx:&egui::Context,plan:&crate::item_definition::Plan,mesh:&Mesh,enabled:bool,status:Option<&str>){
        if !self.open{return;}
        self.upload(ctx);let mut open=self.open;
        egui::Window::new("아이템 통합 3D 미리보기").id(egui::Id::new("item_composite"))
            .default_size([720.,550.]).min_width(340.).open(&mut open).show(ctx,|ui|{
                ui.strong(&plan.source);
                ui.weak(format!("읽기 전용 · {} · 모델 {}개",plan.context.map_or("원본 모델",|c|c.label()),plan.paths.len()));
                if let Some(status)=status{ui.colored_label(Color32::YELLOW,format!("이전 결과 표시 중 · {status}"));}else{ui.weak("자동 갱신 · 적용된 문서 기준");}
                if !mesh.complete{ui.colored_label(Color32::YELLOW,"부분 미리보기 · 진단 확인");}
                if mesh.vertices.is_empty()&&mesh.complete{ui.weak("선택 결과: 표시할 기하 없음");}
                ui.add_enabled_ui(enabled,|ui|{
                    ui.horizontal_wrapped(|ui|{
                        if ui.button("카메라 초기화").clicked(){self.camera=if plan.context.is_some(){Camera{yaw:0.,pitch:0.,zoom:1.}}else{Camera::default()};}
                        ui.checkbox(&mut self.wireframe,"와이어프레임");ui.checkbox(&mut self.two_sided,"양면");ui.checkbox(&mut self.unlit,"조명 끄기");ui.checkbox(&mut self.use_depth,"GPU 깊이 테스트");
                    });
                    self.animation_controls(ui);
                self.pbr_controls(ui);
                self.material_inspector.show(ui,&self.prepared.materials,status.is_some());
                    self.viewport_ui(ui,mesh,false,enabled);
                });
                if let Some(error)=self.depth.error(){ui.colored_label(Color32::YELLOW,error);}
                crate::ui_kit::section(ui,"모델 및 진단","🔷","모델 및 진단",false,|ui|{
                    egui::ScrollArea::vertical().max_height(140.).show(ui,|ui|{
                        for path in &plan.paths{ui.label(path);}
                        for issue in mesh.issues.iter().chain(&self.prepared.issues){ui.colored_label(Color32::YELLOW,issue);}
                    });
                });
            });
        self.open=open;
    }
    fn inspector_ui(&mut self,ui:&mut egui::Ui,editable:Option<&[serde_json::Value]>,resolved:&crate::model_resolver::Resolved,has_parent:bool,enabled:bool,source:&mut crate::texture_browser::Source<'_>,command:&mut Option<crate::element_edit::Command>,list_command:&mut Option<crate::element_edit::ListCommand>){
        ui.horizontal_wrapped(|ui|{
            ui.selectable_value(&mut self.inspector,Inspector::Elements,"요소");
            ui.selectable_value(&mut self.inspector,Inspector::Transform,"변환");
            ui.selectable_value(&mut self.inspector,Inspector::Uv,"UV");
            ui.selectable_value(&mut self.inspector,Inspector::Faces,"면 관리");
        });
        ui.weak(self.selected.map(|i|format!("선택: 요소 {}",i+1)).unwrap_or_else(||"선택 없음".into()));
        let height=(ui.available_height()-4.).clamp(100.,1000.);
        egui::ScrollArea::vertical().id_salt(("model_inspector",self.inspector as u8)).max_height(height).auto_shrink([false,false]).show(ui,|ui|{
            match self.inspector{
                Inspector::Elements=>self.elements_ui(ui,&resolved.elements,editable,has_parent,enabled,list_command,source),
                Inspector::Transform=>self.transform_ui(ui,editable,enabled&&!self.uv.as_ref().is_some_and(|d|d.dirty()),command),
                Inspector::Uv=>self.uv_ui(ui,editable,resolved,enabled,command,source),
                Inspector::Faces=>{
                    let clean=!self.has_dirty_draft();
                    if let Some((index,element))=self.selected.and_then(|i|editable.and_then(|a|a.get(i)).map(|e|(i,e))){
                        self.faces.show(ui,index,element,enabled&&clean,command,source);
                    }else{ui.weak("편집할 로컬 요소를 선택하세요.");}
                }
            }
        });
    }
    fn viewport_ui(&mut self,ui:&mut egui::Ui,mesh:&Mesh,can_select:bool,enabled:bool){
        let ctx=ui.ctx().clone();
        let uv_dirty=self.uv.as_ref().is_some_and(|d|d.dirty());
        ui.weak("클릭: 선택 · 드래그: 변환/카메라 · 휠: 확대");
                let size=Vec2::new(ui.available_width().max(1.),ui.available_height().clamp(120.,1200.));
                let (rect,response)=ui.allocate_exact_size(size,egui::Sense::click_and_drag());
                if !can_select||!enabled||self.draft.is_none(){self.captured_axis=None;self.ring_drag=None;}
                if can_select&&enabled&&!uv_dirty&&response.is_pointer_button_down_on()&&ui.input(|i|i.pointer.button_pressed(egui::PointerButton::Primary)){
                    self.captured_axis=None;self.ring_drag=None;
                    if let (Some(pos),Some(bounds))=(response.interact_pointer_pos(),mesh.bounds){
                        if self.tool==Tool::Rotate{
                            if let Some((o,u,v))=self.ring(rect,bounds){
                                if let Some(last)=crate::element_edit::ring_hit([pos.x,pos.y],[o.x,o.y],[u.x,u.y],[v.x,v.y],RING_RADIUS){
                                    if let Some(r)=self.draft.as_ref().and_then(|d|d.rotation.as_ref()){self.ring_drag=Some(RingDrag{last,raw:r.angle});}
                                }
                            }
                        }else{
                            self.captured_axis=self.gizmo(rect,bounds).and_then(|(o,t)|crate::element_edit::hit_axis([pos.x,pos.y],[o.x,o.y],t.map(|p|[p.x,p.y])));
                        }
                    }
                }
                if response.dragged_by(egui::PointerButton::Primary){
                    let delta=ui.input(|i|i.pointer.delta());
                    if self.ring_drag.is_some(){
                        if can_select&&enabled&&!uv_dirty{if let (Some(pos),Some(bounds))=(response.interact_pointer_pos(),mesh.bounds){self.drag_ring(rect,bounds,pos);}}
                    }else if let Some(axis)=self.captured_axis.or(if self.tool==Tool::Move{self.move_axis}else{None}){
                        if can_select&&enabled&&!uv_dirty{if let Some(bounds)=mesh.bounds{self.drag_axis(rect,bounds,axis,delta);}}
                    }else{self.camera.orbit(delta);}
                    ctx.request_repaint();
                }
                if response.hovered()&&self.captured_axis.is_none()&&self.ring_drag.is_none(){
                    let wheel=ui.input(|i|i.smooth_scroll_delta.y);
                    self.camera.zoom=(self.camera.zoom*(wheel*0.002).exp()).clamp(0.3,4.);
                }
                if can_select&&!self.has_dirty_draft()&&self.captured_axis.is_none()&&self.ring_drag.is_none()&&(self.tool!=Tool::Move||self.move_axis.is_none())&&response.clicked_by(egui::PointerButton::Primary){
                    if let (Some(pos),Some(bounds))=(response.interact_pointer_pos(),mesh.bounds){self.pick(rect,pos,mesh,bounds);}else{self.clear_selection();}
                }
                if !ui.input(|i|i.pointer.button_down(egui::PointerButton::Primary)){self.captured_axis=None;self.ring_drag=None;}
                let painter=ui.painter_at(rect);
                painter.rect_filled(rect,4.,Color32::from_rgb(15,20,28));
                if let Some(bounds)=mesh.bounds{
                    if self.use_depth&&self.depth.error().is_none(){self.paint_depth(&painter,rect,mesh,bounds);self.axes(&painter,rect);}
                    else{self.paint(&painter,rect,mesh,bounds);}
                    if can_select&&!uv_dirty{self.draw_transform(&painter,rect,mesh,bounds);}
                }
                else{painter.text(rect.center(),egui::Align2::CENTER_CENTER,"표시할 모델 기하가 없습니다.",egui::FontId::proportional(14.),Color32::LIGHT_GRAY);}
    }

    fn elements_ui(&mut self,ui:&mut egui::Ui,resolved:&[serde_json::Value],editable:Option<&[serde_json::Value]>,has_parent:bool,enabled:bool,command:&mut Option<crate::element_edit::ListCommand>,source:&mut crate::texture_browser::Source<'_>){
        use crate::element_edit::{ListCommand,ListOp,MAX_EDIT_ELEMENTS,element_label};
        if self.selected.is_some_and(|i|i>=resolved.len()){self.clear_selection();}
        egui::CollapsingHeader::new(format!("모델 요소 ({})",resolved.len())).default_open(true).show(ui,|ui|{
            ui.add_enabled_ui(enabled,|ui|{
                if editable.is_none(){ui.weak("상속된 요소 / 읽기 전용");}
                egui::ScrollArea::vertical().id_salt("model_elements").max_height(132.).show_rows(ui,22.,resolved.len(),|ui,range|{
                    for i in range{
                        if ui.add_enabled(!self.has_dirty_draft(),egui::SelectableLabel::new(self.selected==Some(i),element_label(i,&resolved[i]))).clicked(){
                            self.clear_selection();self.selected=Some(i);
                        }
                    }
                });
                ui.horizontal_wrapped(|ui|{
                    if let Some(face)=self.selected_face{ui.weak(format!("선택 면: {face:?}"));}
                    if ui.add_enabled(!self.has_dirty_draft(),egui::Button::new("선택 해제")).clicked(){self.clear_selection();}
                });
                let Some(local)=editable else{self.delete_confirm=None;return;};
                let clean_draft=self.draft.as_ref().is_none_or(|d|d.command().is_ok_and(|c|c.expected==c.replacement))&&!self.uv.as_ref().is_some_and(|d|d.dirty());
                if !clean_draft{ui.weak("변환/UV 초안을 적용하거나 초기화한 뒤 목록을 편집하세요.");self.delete_confirm=None;}
                ui.add_enabled_ui(clean_draft,|ui|{
                    let selected=self.selected.filter(|i|*i<local.len());
                    let make=|op|ListCommand{expected:local.to_vec(),op};
                    ui.horizontal_wrapped(|ui|{
                        ui.label("새 요소 텍스처");
                        ui.add(egui::TextEdit::singleline(&mut self.add_texture).desired_width(130.).char_limit(512));
                        self.add_browser.show(ui,&mut self.add_texture,source);
                        if ui.add_enabled(local.len()<MAX_EDIT_ELEMENTS,egui::Button::new("직육면체 추가")).clicked(){
                            *command=Some(make(ListOp::Add{texture:self.add_texture.trim().into()}));self.delete_confirm=None;
                        }
                    });
                    ui.horizontal_wrapped(|ui|{
                        if ui.add_enabled(selected.is_some()&&local.len()<MAX_EDIT_ELEMENTS,egui::Button::new("복제")).clicked(){
                            if let Some(index)=selected{*command=Some(make(ListOp::Duplicate{index}));self.delete_confirm=None;}
                        }
                        if ui.add_enabled(selected.is_some_and(|i|i>0),egui::Button::new("위로")).clicked(){
                            if let Some(index)=selected{*command=Some(make(ListOp::Move{index,to:index-1}));self.delete_confirm=None;}
                        }
                        if ui.add_enabled(selected.is_some_and(|i|i+1<local.len()),egui::Button::new("아래로")).clicked(){
                            if let Some(index)=selected{*command=Some(make(ListOp::Move{index,to:index+1}));self.delete_confirm=None;}
                        }
                        if ui.add_enabled(selected.is_some()&&!(has_parent&&local.len()==1),egui::Button::new("삭제")).clicked(){
                            if let Some(i)=selected{self.delete_confirm=Some((i,local[i].clone()));}
                        }
                    });
                    if has_parent&&local.len()==1{ui.weak("버전별 상속 차이 때문에 마지막 로컬 요소는 삭제할 수 없습니다.");}
                    if let Some((i,expected))=&self.delete_confirm{
                        if selected==Some(*i)&&local.get(*i)==Some(expected){
                            let index=*i;
                            ui.horizontal_wrapped(|ui|{
                                ui.colored_label(Color32::YELLOW,format!("요소 {} 삭제?",index+1));
                                if ui.button("삭제 확인").clicked(){*command=Some(make(ListOp::Delete{index}));self.delete_confirm=None;}
                                if ui.button("취소").clicked(){self.delete_confirm=None;}
                            });
                        }else{self.delete_confirm=None;}
                    }
                    ui.weak("새 요소: 8×8×8 · 6개 면. 복제는 원본과 같은 위치에 생성됩니다. #별칭 또는 텍스처 ID를 입력하세요.");
                });
            });
        });
    }

    fn transform_ui(&mut self,ui:&mut egui::Ui,editable:Option<&[serde_json::Value]>,enabled:bool,command:&mut Option<crate::element_edit::Command>){
        use crate::element_edit::Draft;
        let current=self.selected.and_then(|i|editable.and_then(|a|a.get(i)).map(|v|(i,v)));
        let Some((i,value))=current else{
            self.draft=None;self.move_axis=None;
            if self.selected.is_some(){ui.weak("상속된 요소 또는 현재 편집할 수 없는 요소입니다. 원본 모델에서 수정하세요.");}
            return;
        };
        if !self.draft.as_ref().is_some_and(|d|d.index==i&&d.expected==*value){
            self.draft=Draft::new(i,value).ok();self.move_axis=None;self.captured_axis=None;self.ring_drag=None;
        }
        let Some(draft)=&mut self.draft else{ui.weak("유효한 from/to 좌표가 필요합니다.");return;};
        ui.group(|ui|{
            ui.strong(format!("요소 {} 변환",i+1));
            ui.add_enabled_ui(enabled,|ui|{
                egui::Grid::new("element_transform_values").num_columns(4).show(ui,|ui|{
                    ui.label("");for axis in ["X","Y","Z"]{ui.strong(axis);}ui.end_row();
                    ui.label("위치 (from)");
                    for x in &mut draft.position{ui.add(egui::DragValue::new(x).speed(0.25).max_decimals(4));}ui.end_row();
                    ui.label("크기");
                    for x in &mut draft.size{ui.add(egui::DragValue::new(x).speed(0.25).max_decimals(4));}ui.end_row();
                });
                ui.horizontal_wrapped(|ui|{
                    ui.label("기즈모");
                    let previous=self.tool;
                    ui.selectable_value(&mut self.tool,Tool::Move,"이동");
                    ui.selectable_value(&mut self.tool,Tool::Resize,"크기");
                    ui.selectable_value(&mut self.tool,Tool::Rotate,"회전");
                    if previous!=self.tool{self.captured_axis=None;self.ring_drag=None;self.move_axis=None;}
                    if self.tool==Tool::Rotate{
                        if ui.add_enabled(draft.rotation.is_none(),egui::Button::new("회전 사용")).clicked(){draft.enable_rotation();}
                        if let Some(r)=&mut draft.rotation{for (i,label) in ["X","Y","Z"].into_iter().enumerate(){ui.selectable_value(&mut r.axis,i,label);}}
                    }
                });
                if self.tool==Tool::Resize{ui.weak("양의 축 핸들: from 고정, 크기 변경 (회전 전 좌표)");}
                if self.tool==Tool::Rotate{ui.weak("선택 축의 링 드래그: 22.5° 단위, -45°~45°");}
                if self.tool==Tool::Move{ui.horizontal_wrapped(|ui|{
                    ui.label("드래그 동작");
                    ui.selectable_value(&mut self.move_axis,None,"카메라");
                    for (axis,label) in ["X 이동","Y 이동","Z 이동"].into_iter().enumerate(){
                        ui.selectable_value(&mut self.move_axis,Some(axis),label);
                    }
                });}
                crate::ui_kit::section(ui,"회전 설정","▷","회전 설정",false,|ui|{
                    let mut enabled=draft.rotation.is_some();
                    if ui.checkbox(&mut enabled,"요소 회전 사용").changed(){
                        if enabled{draft.enable_rotation();}else{draft.rotation=None;}
                    }
                    if let Some(rotation)=&mut draft.rotation{
                        ui.horizontal_wrapped(|ui|{
                            ui.label("축");
                            for (i,label) in ["X","Y","Z"].into_iter().enumerate(){ui.selectable_value(&mut rotation.axis,i,label);}
                            egui::ComboBox::from_id_salt("element_angle").selected_text(format!("{}°",rotation.angle)).show_ui(ui,|ui|{
                                for angle in crate::element_edit::ANGLES{ui.selectable_value(&mut rotation.angle,angle,format!("{angle}°"));}
                            });
                            ui.checkbox(&mut rotation.rescale,"크기 보정");
                        });
                        ui.horizontal_wrapped(|ui|{
                            ui.label("회전 중심 (from 상대 좌표)");
                            for x in &mut rotation.origin{ui.add(egui::DragValue::new(x).speed(0.25).max_decimals(4));}
                        });
                    }
                });
                let result=draft.command();
                if let Err(e)=&result{ui.colored_label(Color32::YELLOW,e.to_string());}
                ui.horizontal(|ui|{
                    if ui.add_enabled(result.as_ref().is_ok_and(|c|c.replacement!=c.expected),egui::Button::new("적용")).clicked(){
                        if let Ok(c)=result{*command=Some(c);}
                    }
                    if ui.button("초안 초기화").clicked(){if let Ok(original)=Draft::new(i,value){*draft=original;}}
                });
                ui.weak("청록색 선은 초안. 적용 후 3D 갱신 / 실행 취소 1회. 저장은 Ctrl+S.");
            });
        });
    }

    fn uv_ui(&mut self,ui:&mut egui::Ui,editable:Option<&[serde_json::Value]>,resolved:&crate::model_resolver::Resolved,enabled:bool,command:&mut Option<crate::element_edit::Command>,source:&mut crate::texture_browser::Source<'_>){
        use crate::uv_edit::{Draft,DIRECTIONS};
        let Some((index,element))=self.selected.and_then(|i|editable.and_then(|a|a.get(i)).map(|e|(i,e)))else{self.uv=None;return;};
        let Some(faces)=element.get("faces").and_then(serde_json::Value::as_object)else{self.uv=None;return;};
        let existing:Vec<_>=DIRECTIONS.into_iter().filter(|key|faces.get(*key).is_some_and(|v|v.is_object())).collect();
        if existing.is_empty(){self.uv=None;return;}
        let preferred=self.selected_face.and_then(|dir|existing.iter().copied().find(|key|crate::mesh::Direction::parse(key)==Some(dir))).unwrap_or(existing[0]);
        if !self.uv.as_ref().is_some_and(|d|d.index==index&&d.expected==*element&&existing.contains(&d.face.as_str())){
            self.uv=Draft::new(index,element,preferred).ok();
        }
        let transform_dirty=self.draft.as_ref().is_some_and(|d|!d.command().is_ok_and(|c|c.expected==c.replacement));
        crate::ui_kit::section(ui,"면 / UV 편집기","□","면 / UV 편집기",true,|ui|{
            if transform_dirty{ui.weak("변환 초안을 먼저 적용하거나 초기화하세요.");}
            ui.add_enabled_ui(enabled&&!transform_dirty,|ui|{
                let mut face=self.uv.as_ref().map(|d|d.face.clone()).unwrap_or_else(||preferred.into());
                let old_face=face.clone();
                ui.horizontal_wrapped(|ui|{
                    ui.label("면");
                    ui.add_enabled_ui(!self.uv.as_ref().is_some_and(|d|d.dirty()),|ui|{
                        egui::ComboBox::from_id_salt("uv_face").selected_text(&face).show_ui(ui,|ui|{
                            for key in &existing{ui.selectable_value(&mut face,(*key).to_owned(),*key);}
                        });
                    });
                });
                if old_face!=face||self.uv.is_none(){self.uv=Draft::new(index,element,&face).ok();}
                self.selected_face=crate::mesh::Direction::parse(&face);
                let Some(d)=&mut self.uv else{ui.weak("유효한 면/UV 속성이 필요합니다.");return;};
                ui.horizontal_wrapped(|ui|{
                    ui.label("텍스처");
                    ui.add(egui::TextEdit::singleline(&mut d.texture).desired_width(160.).char_limit(512));
                    self.uv_browser.show(ui,&mut d.texture,source);
                    egui::ComboBox::from_id_salt("uv_alias").selected_text("별칭").show_ui(ui,|ui|{
                        for key in resolved.textures.keys().take(256){let alias=format!("#{key}");if ui.selectable_label(d.texture==alias,&alias).clicked(){d.texture=alias;}}
                    });
                });
                let path=if let Some(alias)=d.texture.strip_prefix('#'){
                    resolved.textures.get(alias).and_then(|t|t.as_ref().ok()).cloned()
                }else{crate::references::target(&d.texture,"textures","png")};
                let texture=path.as_ref().and_then(|p|self.textures.get(p).cloned().or_else(||source.thumbnail(p)));
                if let Some(path)=&path{ui.weak(path);}else{ui.colored_label(Color32::YELLOW,"텍스처 참조를 해석할 수 없습니다.");}
                if texture.is_none(){ui.weak("텍스처 준비 중 또는 미캐시 · 적용 후 다시 확인");}else if path.as_ref().is_some_and(|p|!self.textures.contains_key(p)){ui.weak("저장된 파일의 64px 썸네일 · 적용 후 실제 미리보기 갱신");}
                if ui.checkbox(&mut d.explicit,"UV 직접 지정").changed(){d.reset_drag();}
                ui.horizontal_wrapped(|ui|{
                    ui.label("회전");
                    for angle in [0,90,180,270]{ui.selectable_value(&mut d.rotation,angle,format!("{angle}°"));}
                });
                ui.add_enabled_ui(d.explicit,|ui|{
                    ui.horizontal_wrapped(|ui|{
                        for (i,label) in ["U1","V1","U2","V2"].into_iter().enumerate(){ui.label(label);ui.add(egui::DragValue::new(&mut d.uv[i]).speed(0.1).max_decimals(4).range(0.0..=16.0));}
                    });
                    ui.horizontal_wrapped(|ui|{
                        if ui.button("가로 반전").clicked(){d.uv.swap(0,2);}
                        if ui.button("세로 반전").clicked(){d.uv.swap(1,3);}
                        if ui.button("전체 영역").clicked(){d.uv=[0.,0.,16.,16.];}
                        if ui.button("자동 UV 값").clicked(){d.uv=d.default_uv;}
                    });
                });
                d.canvas(ui,texture.as_ref());
                ui.weak("UV 0~16 · 사각형 내부 이동 / 오른쪽 아래 핸들 크기 조절. 회전/반전은 적용 후 3D 반영.");
                let result=d.command();
                if let Err(error)=&result{ui.colored_label(Color32::YELLOW,error.to_string());}
                ui.horizontal(|ui|{
                    if ui.add_enabled(result.as_ref().is_ok_and(|c|c.expected!=c.replacement),egui::Button::new("UV 적용")).clicked(){if let Ok(c)=result{*command=Some(c);}}
                    if ui.button("UV 초안 초기화").clicked(){if let Ok(original)=Draft::new(index,element,&face){*d=original;}}
                });
            });
        });
    }

    fn drag_axis(&mut self,rect:Rect,bounds:([f32;3],[f32;3]),axis:usize,delta:Vec2){
        let (_,diameter)=framing(bounds);
        let scale=rect.width().min(rect.height())*0.8*self.camera.zoom/diameter;
        let mut direction=[0.;3];direction[axis]=1.;
        let p=self.camera.rotate(direction);
        if let Some(draft)=&mut self.draft{
            if let Some(amount)=crate::element_edit::axis_delta([delta.x,delta.y],[p[0],-p[1]],scale){
                if self.tool==Tool::Resize{crate::element_edit::resize_axis(draft,axis,amount);}else{
                    let max=32.-draft.size[axis];
                    if max.is_finite()&&max>=-16.{draft.position[axis]=(draft.position[axis]+amount).clamp(-16.,max);}
                }
            }
        }
    }
    fn ring(&self,rect:Rect,bounds:([f32;3],[f32;3]))->Option<(Pos2,Vec2,Vec2)>{
        let draft=self.draft.as_ref()?;draft.command().ok()?;
        let rotation=draft.rotation.as_ref()?;if rotation.axis>=3{return None;}
        let (center,diameter)=framing(bounds);
        let scale=rect.width().min(rect.height())*0.8*self.camera.zoom/diameter;
        let p=self.camera.rotate(std::array::from_fn(|i|((draft.position[i]+rotation.origin[i])/16.)as f32-center[i]));
        let origin=rect.center()+Vec2::new(p[0],-p[1])*scale;
        let projected=|axis:usize|{let mut p=[0.;3];p[axis]=1.;let p=self.camera.rotate(p);Vec2::new(p[0],-p[1])};
        let u=projected((rotation.axis+1)%3);let v=projected((rotation.axis+2)%3);
        if (u.x*v.y-u.y*v.x).abs()<0.12{return None;}
        Some((origin,u,v))
    }
    fn drag_ring(&mut self,rect:Rect,bounds:([f32;3],[f32;3]),pos:Pos2){
        let Some((o,u,v))=self.ring(rect,bounds)else{return;};
        let Some(next)=crate::element_edit::ring_angle([pos.x,pos.y],[o.x,o.y],[u.x,u.y],[v.x,v.y])else{return;};
        if let (Some(drag),Some(rotation))=(&mut self.ring_drag,self.draft.as_mut().and_then(|d|d.rotation.as_mut())){
            drag.raw=(drag.raw+crate::element_edit::angle_delta(drag.last,next).to_degrees()).clamp(-45.,45.);
            drag.last=next;rotation.angle=crate::element_edit::snap_angle(drag.raw);
        }
    }
    fn gizmo(&self,rect:Rect,bounds:([f32;3],[f32;3]))->Option<(Pos2,[Pos2;3])>{
        let draft=self.draft.as_ref()?;
        draft.command().ok()?;
        let (center,diameter)=framing(bounds);
        let scale=rect.width().min(rect.height())*0.8*self.camera.zoom/diameter;
        // Anchor at the draft's unrotated cuboid center; handles are world axes.
        let p=self.camera.rotate(std::array::from_fn(|i|((draft.position[i]+draft.size[i]*0.5)/16.)as f32-center[i]));
        let origin=rect.center()+Vec2::new(p[0],-p[1])*scale;
        let tips=std::array::from_fn(|i|{
            let mut axis=[0.;3];axis[i]=1.;let p=self.camera.rotate(axis);
            origin+Vec2::new(p[0],-p[1])*45.
        });
        Some((origin,tips))
    }
    fn draw_transform(&self,painter:&egui::Painter,rect:Rect,_mesh:&Mesh,bounds:([f32;3],[f32;3])){
        let Some(draft)=&self.draft else{return;};
        let Ok(command)=draft.command()else{return;};
        let Some((origin,tips))=self.gizmo(rect,bounds)else{return;};
        let (center,diameter)=framing(bounds);
        let scale=rect.width().min(rect.height())*0.8*self.camera.zoom/diameter;
        let project=|p:[f32;3]|{
            let q=self.camera.rotate(std::array::from_fn(|i|p[i]-center[i]));
            rect.center()+Vec2::new(q[0],-q[1])*scale
        };
        if command.expected!=command.replacement{
            // Reuse the exact conventional cuboid baker for a geometry-only draft.
            let model=crate::model_resolver::Resolved{complete:true,elements:vec![command.replacement],..Default::default()};
            if let Ok(ghost)=crate::mesh::bake(&model,&AtomicBool::new(false)){
                for tri in ghost.indices.chunks_exact(3){
                    for j in 0..3{
                        let a=ghost.vertices[tri[j]as usize].position;
                        let b=ghost.vertices[tri[(j+1)%3]as usize].position;
                        painter.line_segment([project(a),project(b)],egui::Stroke::new(1.,Color32::from_rgb(110,220,230)));
                    }
                }
            }
        }
        if self.tool==Tool::Rotate{
            if let Some((o,u,v))=self.ring(rect,bounds){
                let points:Vec<_>=(0..=64).map(|i|{let a=i as f32*std::f32::consts::TAU/64.;o+(u*a.cos()+v*a.sin())*RING_RADIUS}).collect();
                let axis=draft.rotation.as_ref().map(|r|r.axis).unwrap_or(1);
                let color=[Color32::LIGHT_RED,Color32::LIGHT_GREEN,Color32::LIGHT_BLUE][axis];
                let hover=painter.ctx().pointer_hover_pos().and_then(|p|crate::element_edit::ring_hit([p.x,p.y],[o.x,o.y],[u.x,u.y],[v.x,v.y],RING_RADIUS)).is_some();
                painter.add(egui::Shape::line(points,egui::Stroke::new(if hover||self.ring_drag.is_some(){3.}else{1.5},color)));
                painter.circle_filled(o,3.,color);
                painter.text(o,egui::Align2::CENTER_BOTTOM,format!("{}°",draft.rotation.as_ref().unwrap().angle),egui::FontId::monospace(12.),color);
            }else{painter.text(origin,egui::Align2::CENTER_CENTER,"회전 축 또는 카메라 방향 확인",egui::FontId::proportional(12.),Color32::LIGHT_GRAY);}
            return;
        }
        let hovered=painter.ctx().pointer_hover_pos().and_then(|p|crate::element_edit::hit_axis([p.x,p.y],[origin.x,origin.y],tips.map(|p|[p.x,p.y])));
        for (i,(label,color)) in [("X",Color32::LIGHT_RED),("Y",Color32::LIGHT_GREEN),("Z",Color32::LIGHT_BLUE)].into_iter().enumerate(){
            let tip=tips[i];
            if (tip-origin).length()<9.{continue;}
            let active=self.captured_axis.or(self.move_axis)==Some(i)||hovered==Some(i);
            let stroke=egui::Stroke::new(if active{3.}else{1.5},color);
            if self.tool==Tool::Resize{painter.line_segment([origin,tip],stroke);painter.rect_filled(Rect::from_center_size(tip,Vec2::splat(if active{11.}else{8.})),1.,color);}else{painter.arrow(origin,tip-origin,stroke);}
            painter.text(tip,egui::Align2::CENTER_CENTER,label,egui::FontId::monospace(11.),color);
        }
    }

    fn pick(&mut self,rect:Rect,pos:Pos2,mesh:&Mesh,bounds:([f32;3],[f32;3])){
        let(center,diameter)=framing(bounds);
        let scale=rect.width().min(rect.height())*0.8*self.camera.zoom/diameter;
        let gpu=self.use_depth&&self.depth.error().is_none();
        let rotate=self.camera.rotation();
        let hit=crate::picking::pick(mesh,[(pos.x-rect.center().x)/scale,(rect.center().y-pos.y)/scale],|p|rotate(std::array::from_fn(|k|p[k]-center[k])),|n|rotate(n),self.two_sided,|path,uv|{
            let alpha=path.and_then(|n|self.alpha_masks.get(n)).map_or(255,|m|m.sample(uv));
            if gpu&&!self.blend_alpha{alpha>=128}else{alpha>0}
        });
        let selection=hit.map(|h|h.element);let face=hit.map(|h|h.direction);
        if self.selected!=selection{self.clear_selection();}else if self.selected_face!=face{self.uv=None;}
        self.selected=selection;self.selected_face=face;
    }
    fn paint_depth(&self,painter:&egui::Painter,rect:Rect,mesh:&Mesh,bounds:([f32;3],[f32;3])){
        let(center,diameter)=framing(bounds);
        let scale=rect.width().min(rect.height())*0.8*self.camera.zoom/diameter;
        let depth_range=mesh.vertices.iter().map(|v|(0..3).map(|i|(v.position[i]-center[i]).powi(2)).sum::<f32>().sqrt()).fold(diameter,f32::max).max(0.001)*1.001;
        let mut packet=crate::depth_preview::packet_selected(mesh,center,depth_range,[2.*scale/rect.width(),2.*scale/rect.height()],self.camera.rotation(),self.two_sided,self.unlit,|path|{
            use crate::depth_preview::AlphaMode;
            if let Some((name,t))=path.and_then(|n|self.textures.get(n).map(|t|(n,t))){
                let mode=self.alpha_modes.get(name).copied().unwrap_or(AlphaMode::Opaque);
                return Some((t.id(),if self.blend_alpha{mode}else{AlphaMode::Cutout}));
            }
            self.fallback.as_ref().map(|t|(t.id(),AlphaMode::Opaque))
        },self.selected);
        if self.pbr_enabled&&!self.unlit&&self.depth.pbr_error().is_none(){packet.material_inputs(self.prepared.materials.gpu_inputs(&self.textures),self.pbr_light);}
        self.depth.paint(painter,rect,packet,self.wireframe);
    }
    fn paint(&self,painter:&egui::Painter,rect:Rect,mesh:&Mesh,bounds:([f32;3],[f32;3])){
        let (center,diameter)=framing(bounds);
        let scale=rect.width().min(rect.height())*0.8*self.camera.zoom/diameter;
        let rotate=self.camera.rotation();
        let mut projected=Vec::with_capacity(mesh.vertices.len());
        for v in &mesh.vertices{
            let p=rotate(std::array::from_fn(|i|v.position[i]-center[i]));
            projected.push((rect.center()+Vec2::new(p[0]*scale,-p[1]*scale),p[2]));
        }
        let mut surfaces=Vec::new();
        for (i,s) in mesh.surfaces.iter().enumerate(){
            let Some(indices)=mesh.indices.get(s.first_index..s.first_index+6)else{continue;};
            if indices.iter().any(|&j|j as usize>=projected.len()){continue;}
            let normal=rotate(mesh.vertices[indices[0]as usize].normal);
            if !self.two_sided&&normal[2]<=0.00001{continue;}
            let depth=indices.iter().map(|&j|projected[j as usize].1).sum::<f32>()/6.;
            surfaces.push((depth,i,normal));
        }
        // Far to near, stable tiebreaker for deterministic rendering.
        surfaces.sort_by(|a,b|a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for (_,i,normal) in surfaces{
            let s=&mesh.surfaces[i];
            let indices=&mesh.indices[s.first_index..s.first_index+6];
            let tex=s.texture.as_ref().and_then(|n|self.textures.get(n)).or(self.fallback.as_ref());
            let Some(tex)=tex else{continue;};
            let intensity=if self.unlit||!s.shade{1.}else{(0.55+0.45*(normal[0]*0.3+normal[1]*0.7+normal[2]*0.6).abs()).clamp(0.,1.)};
            let tint=if self.selected==Some(s.element){Color32::from_rgb((intensity*255.)as u8,(intensity*200.)as u8,(intensity*100.)as u8)}else{Color32::from_gray((intensity*255.)as u8)};
            let mut draw=egui::Mesh::with_texture(tex.id());
            for &index in indices{
                let j=index as usize;
                let uv=mesh.vertices[j].uv;
                draw.vertices.push(egui::epaint::Vertex{pos:projected[j].0,uv:Pos2::new(uv[0].clamp(0.,1.),uv[1].clamp(0.,1.)),color:tint});
            }
            draw.indices.extend(0u32..6);
            painter.add(egui::Shape::mesh(draw));
            if self.wireframe||self.selected==Some(s.element){
                for triangle in indices.chunks_exact(3){
                    for k in 0..3{painter.line_segment([projected[triangle[k]as usize].0,projected[triangle[(k+1)%3]as usize].0],egui::Stroke::new(1.,if self.selected==Some(s.element){Color32::from_rgb(255,195,60)}else{Color32::from_white_alpha(145)}));}
                }
            }
        }
        self.axes(painter,rect);
    }
    fn axes(&self,painter:&egui::Painter,rect:Rect){
        let origin=rect.left_bottom()+Vec2::new(26.,-26.);
        for (axis,color,label) in [([1.,0.,0.],Color32::LIGHT_RED,"X"),([0.,1.,0.],Color32::LIGHT_GREEN,"Y"),([0.,0.,1.],Color32::LIGHT_BLUE,"Z")]{
            let p=self.camera.rotate(axis);
            let tip=origin+Vec2::new(p[0],-p[1])*19.;
            painter.line_segment([origin,tip],egui::Stroke::new(2.,color));
            painter.text(tip,egui::Align2::CENTER_CENTER,label,egui::FontId::monospace(10.),color);
        }
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn framing_handles_offset_and_flat_models(){
        let (c,d)=framing(([10.,2.,-3.],[12.,2.,1.]));
        assert_eq!(c,[11.,2.,-1.]);assert!((d-20f32.sqrt()).abs()<1e-5);
        assert!(framing(([0.;3],[0.;3])).1>0.);
    }
    #[test]fn orbit_is_bounded_and_rotation_preserves_length(){
        let mut c=Camera::default();c.orbit(Vec2::new(10000.,10000.));
        assert!(c.pitch<=1.5);assert!((0.0..std::f32::consts::TAU).contains(&c.yaw));
        let r=c.rotate([1.,2.,3.]);assert!((r.iter().map(|x|x*x).sum::<f32>()-14.).abs()<1e-4);
    }
    #[test]fn reusable_camera_rotation_matches_original_formula(){
        for (yaw,pitch) in [(0.,0.),(0.7,0.4),(3.2,-1.5)]{
            let camera=Camera{yaw,pitch,zoom:1.};let rotate=camera.rotation();
            let (sy,cy)=yaw.sin_cos();let(sp,cp)=pitch.sin_cos();
            for p in [[0.,0.,0.],[1.,2.,3.],[-2.,9.,-4.]]{
                let x=p[0]*cy-p[2]*sy;let z=p[0]*sy+p[2]*cy;
                let expected=[x,p[1]*cp-z*sp,p[1]*sp+z*cp];
                assert_eq!(rotate(p).map(f32::to_bits),expected.map(f32::to_bits));
            }
        }
    }
    #[test]fn small_preview_preserves_rgba_conversion(){
        let source=image::RgbaImage::from_fn(17,9,|x,y|image::Rgba([x as u8,y as u8,87,((x+y)*5)as u8]));
        let expected=ColorImage::from_rgba_unmultiplied([17,9],source.as_raw());
        let actual=preview_image(&source);
        assert_eq!(actual.size,expected.size);assert_eq!(actual.pixels,expected.pixels);
    }
    #[test]fn preview_decode_preserves_aspect_and_alpha(){
        let t=tempfile::tempdir().unwrap();let path=t.path().join("test.png");
        image::RgbaImage::from_pixel(1024,256,image::Rgba([20,40,60,128])).save(&path).unwrap();
        let im=decode(&path).unwrap();assert_eq!(im.size,[512,128]);assert_eq!(im.pixels[0].a(),128);
    }
    #[test]fn invalid_and_large_texture_rejected(){
        let t=tempfile::tempdir().unwrap();let p=t.path().join("test.png");
        std::fs::write(&p,b"not png").unwrap();assert!(decode(&p).is_err());
        image::RgbaImage::new(MAX_SOURCE_SIDE+1,1).save(&p).unwrap();assert!(decode(&p).is_err());
    }

    #[test]fn workbench_split_keeps_minimum_view_and_inspector(){
        assert!(split_width(660.,16.,360.).is_none());
        assert_eq!(split_width(676.,16.,500.),Some((360.,300.)));
        assert_eq!(split_width(1000.,16.,360.),Some((624.,360.)));
        assert_eq!(split_width(1400.,16.,1000.),Some((864.,520.)));
    }
    #[test]fn clearing_model_keeps_layout_width_but_not_drafts(){
        let mut p=Preview::default();p.inspector_width=410.;p.selected=Some(7);p.open=true;
        p.clear();assert_eq!(p.inspector_width,410.);assert_eq!(p.selected,None);assert!(!p.open);assert!(p.gpu_release_pending());
    }
}
