//! Interactive orthographic preview: CPU camera/projection and painter ordering,
//! with textured triangles rasterized by the existing egui/Glow renderer.
use crate::{core::Project,mesh::Mesh};
use anyhow::{bail,Result};
use eframe::egui::{self,Color32,ColorImage,Pos2,Rect,TextureHandle,TextureOptions,Vec2};
use std::{collections::{BTreeMap,BTreeSet},path::Path,sync::atomic::{AtomicBool,Ordering}};

const MAX_TEXTURES:usize=64;
const MAX_SOURCE_SIDE:u32=4096;
const MAX_SOURCE_BYTES:u64=32*1024*1024;
const PREVIEW_SIDE:u32=512;
const MAX_ISSUES:usize=64;

#[derive(Default)]
pub struct Prepared{
    images:BTreeMap<String,ColorImage>,
    issues:Vec<String>,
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
    let rgba=if w.max(h)>PREVIEW_SIDE{
        let scale=PREVIEW_SIDE as f32/w.max(h) as f32;
        image::imageops::resize(image,((w as f32*scale).round()as u32).max(1),((h as f32*scale).round()as u32).max(1),image::imageops::FilterType::Nearest)
    }else{image.clone()};
    ColorImage::from_rgba_unmultiplied([rgba.width()as usize,rgba.height()as usize],rgba.as_raw())
}
pub fn prepare(project:&Project,mesh:&Mesh,cancel:&AtomicBool)->Result<Prepared>{
    prepare_with_overlays(project,mesh,&BTreeMap::new(),cancel)
}
pub fn prepare_with_overlays(project:&Project,mesh:&Mesh,overlays:&BTreeMap<String,image::RgbaImage>,cancel:&AtomicBool)->Result<Prepared>{
    let names:BTreeSet<_>=mesh.surfaces.iter().filter_map(|s|s.texture.as_ref()).collect();
    let mut out=Prepared::default();
    for (i,name) in names.into_iter().enumerate(){
        if cancel.load(Ordering::Relaxed){bail!("Cancelled")}
        if i>=MAX_TEXTURES{out.issues.push("Preview texture limit reached (64)".into());break;}
        let decoded=if let Some(image)=overlays.get(name){Ok(preview_image(image))}else{project.local(name).ok_or_else(||anyhow::anyhow!("Texture not available locally")).and_then(|p|decode(&p))};
        match decoded{
            Ok(image)=>{out.images.insert(name.clone(),image);}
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
    fn rotate(self,p:[f32;3])->[f32;3]{
        let (sy,cy)=self.yaw.sin_cos();let(sp,cp)=self.pitch.sin_cos();
        let x=p[0]*cy-p[2]*sy;let z=p[0]*sy+p[2]*cy;
        [x,p[1]*cp-z*sp,p[1]*sp+z*cp]
    }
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
}
impl Default for Preview{fn default()->Self{Self{open:false,camera:Camera::default(),wireframe:false,two_sided:false,unlit:false,prepared:Prepared::default(),textures:BTreeMap::new(),fallback:None,depth:Default::default(),use_depth:true,blend_alpha:true,alpha_modes:BTreeMap::new(),alpha_masks:BTreeMap::new(),selected:None,selected_face:None,draft:None,move_axis:None,captured_axis:None,tool:Tool::Move,ring_drag:None}}}
impl Preview{
    pub fn clear(&mut self){let depth=self.depth.clone();*self=Self::default();self.depth=depth;}
    pub fn destroy_gpu(&self,gl:&eframe::glow::Context){self.depth.destroy(gl);}
    pub fn clear_selection(&mut self){self.selected=None;self.selected_face=None;self.draft=None;self.move_axis=None;self.captured_axis=None;self.ring_drag=None;}
    pub fn replace(&mut self,prepared:Prepared){
        self.prepared=prepared;self.textures.clear();self.alpha_modes.clear();self.alpha_masks.clear();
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
        if self.fallback.is_none(){
            self.fallback=Some(ctx.load_texture("preview/missing",
                ColorImage::from_rgba_unmultiplied([2,2],&[255,0,255,255,0,0,0,255,0,0,0,255,255,0,255,255]),
                TextureOptions::NEAREST));
        }
    }
    pub fn show(&mut self,ctx:&egui::Context,name:&str,mesh:&Mesh,enabled:bool,status:Option<&str>,editable:Option<&[serde_json::Value]>)->Option<crate::element_edit::Command>{
        if !self.open{return None;}
        let mut command=None;
        self.upload(ctx);
        let mut open=self.open;
        egui::Window::new("3D 모델 미리보기").id(egui::Id::new("model_viewport"))
            .open(&mut open).default_size([620.,510.]).min_width(340.).resizable(true)
            .show(ctx,|ui|{ui.add_enabled_ui(enabled,|ui|{
                ui.weak(name);if let Some(status)=status{ui.colored_label(Color32::YELLOW,status);}else{ui.weak("자동 갱신 활성화");}
                ui.horizontal_wrapped(|ui|{
                    if ui.button("카메라 초기화").clicked(){self.camera=Camera::default();}
                    ui.checkbox(&mut self.wireframe,"와이어프레임");
                    ui.checkbox(&mut self.two_sided,"양면");
                    ui.checkbox(&mut self.unlit,"조명 끄기");ui.checkbox(&mut self.use_depth,"GPU 깊이 테스트");ui.add_enabled_ui(self.use_depth,|ui|{ui.checkbox(&mut self.blend_alpha,"반투명 혼합");});
                });
                ui.add(egui::Slider::new(&mut self.camera.zoom,0.3..=4.).text("확대").logarithmic(true));
                ui.weak("클릭: 요소 선택 / 핸들 드래그: 변환 / 빈 곳 드래그: 카메라 / 휠: 확대");
                let can_select=status.is_none()&&self.prepared.images.is_empty();
                ui.add_enabled_ui(can_select,|ui|{
                    let elements:BTreeSet<_>=mesh.surfaces.iter().map(|s|s.element).collect();
                    ui.horizontal_wrapped(|ui|{
                        let label=self.selected.map(|i|format!("요소 {}",i+1)).unwrap_or_else(||"선택 없음".into());
                        egui::ComboBox::from_id_salt("selected_model_element").selected_text(label).show_ui(ui,|ui|{
                            if ui.selectable_label(self.selected.is_none(),"선택 없음").clicked(){self.clear_selection();}
                            for i in elements{if ui.selectable_label(self.selected==Some(i),format!("요소 {}",i+1)).clicked(){self.selected=Some(i);self.selected_face=None;}}
                        });
                        if let Some(face)=self.selected_face{ui.weak(format!("선택 면: {face:?}"));}
                        if ui.button("선택 해제").clicked(){self.clear_selection();}
                    });
                });
                if !can_select{ui.weak("최신 미리보기가 준비되면 선택할 수 있습니다.");}
                self.transform_ui(ui,editable,can_select&&enabled,&mut command);
                if !mesh.complete{ui.colored_label(Color32::YELLOW,"부분 모델: 기하 또는 텍스처 미해결");}
                if !self.prepared.images.is_empty(){ui.label("텍스처 업로드 중…");}
                let size=Vec2::new(ui.available_width().max(180.),(ui.available_height()-45.).clamp(240.,720.));
                let (rect,response)=ui.allocate_exact_size(size,egui::Sense::click_and_drag());
                if !can_select||!enabled||self.draft.is_none(){self.captured_axis=None;self.ring_drag=None;}
                if can_select&&enabled&&response.is_pointer_button_down_on()&&ui.input(|i|i.pointer.button_pressed(egui::PointerButton::Primary)){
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
                        if can_select&&enabled{if let (Some(pos),Some(bounds))=(response.interact_pointer_pos(),mesh.bounds){self.drag_ring(rect,bounds,pos);}}
                    }else if let Some(axis)=self.captured_axis.or(if self.tool==Tool::Move{self.move_axis}else{None}){
                        if can_select&&enabled{if let Some(bounds)=mesh.bounds{self.drag_axis(rect,bounds,axis,delta);}}
                    }else{self.camera.orbit(delta);}
                    ctx.request_repaint();
                }
                if response.hovered()&&self.captured_axis.is_none()&&self.ring_drag.is_none(){
                    let wheel=ui.input(|i|i.smooth_scroll_delta.y);
                    self.camera.zoom=(self.camera.zoom*(wheel*0.002).exp()).clamp(0.3,4.);
                }
                if can_select&&self.captured_axis.is_none()&&self.ring_drag.is_none()&&(self.tool!=Tool::Move||self.move_axis.is_none())&&response.clicked_by(egui::PointerButton::Primary){
                    if let (Some(pos),Some(bounds))=(response.interact_pointer_pos(),mesh.bounds){self.pick(rect,pos,mesh,bounds);}else{self.clear_selection();}
                }
                if !ui.input(|i|i.pointer.button_down(egui::PointerButton::Primary)){self.captured_axis=None;self.ring_drag=None;}
                let painter=ui.painter_at(rect);
                painter.rect_filled(rect,4.,Color32::from_rgb(15,20,28));
                if let Some(bounds)=mesh.bounds{
                    if self.use_depth&&self.depth.error().is_none(){self.paint_depth(&painter,rect,mesh,bounds);self.axes(&painter,rect);}
                    else{self.paint(&painter,rect,mesh,bounds);}
                    if can_select{self.draw_transform(&painter,rect,mesh,bounds);}
                }
                else{painter.text(rect.center(),egui::Align2::CENTER_CENTER,"표시할 모델 기하가 없습니다.",egui::FontId::proportional(14.),Color32::LIGHT_GRAY);}
                if let Some(error)=self.depth.error(){ui.colored_label(Color32::YELLOW,format!("GPU 초기화 실패 · 기존 렌더러 사용: {error}"));}
                if self.use_depth&&self.depth.error().is_none(){ui.weak(if self.blend_alpha{"GPU 깊이 테스트 · 반투명 삼각형 정렬"}else{"GPU 깊이 테스트 · 알파 컷아웃"});}else{ui.weak("기존 면 정렬 방식 · 겹침 및 반투명 정확도 제한");}
                if !self.prepared.issues.is_empty(){ui.collapsing(format!("텍스처 안내 {}건",self.prepared.issues.len()),|ui|{
                    egui::ScrollArea::vertical().id_salt("preview_issues").max_height(100.).show(ui,|ui|{
                        for issue in &self.prepared.issues{ui.colored_label(Color32::YELLOW,issue);}
                    });
                });}
            });});
        self.open=open;
        command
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
                ui.collapsing("회전 설정",|ui|{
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
        let hit=crate::picking::pick(mesh,[(pos.x-rect.center().x)/scale,(rect.center().y-pos.y)/scale],|p|self.camera.rotate(std::array::from_fn(|k|p[k]-center[k])),|n|self.camera.rotate(n),self.two_sided,|path,uv|{
            let alpha=path.and_then(|n|self.alpha_masks.get(n)).map_or(255,|m|m.sample(uv));
            if gpu&&!self.blend_alpha{alpha>=128}else{alpha>0}
        });
        self.selected=hit.map(|h|h.element);self.selected_face=hit.map(|h|h.direction);
    }
    fn paint_depth(&self,painter:&egui::Painter,rect:Rect,mesh:&Mesh,bounds:([f32;3],[f32;3])){
        let(center,diameter)=framing(bounds);
        let scale=rect.width().min(rect.height())*0.8*self.camera.zoom/diameter;
        let packet=crate::depth_preview::packet_selected(mesh,center,diameter,[2.*scale/rect.width(),2.*scale/rect.height()],|p|self.camera.rotate(p),self.two_sided,self.unlit,|path|{
            use crate::depth_preview::AlphaMode;
            if let Some((name,t))=path.and_then(|n|self.textures.get(n).map(|t|(n,t))){
                let mode=self.alpha_modes.get(name).copied().unwrap_or(AlphaMode::Opaque);
                return Some((t.id(),if self.blend_alpha{mode}else{AlphaMode::Cutout}));
            }
            self.fallback.as_ref().map(|t|(t.id(),AlphaMode::Opaque))
        },self.selected);
        self.depth.paint(painter,rect,packet,self.wireframe);
    }
    fn paint(&self,painter:&egui::Painter,rect:Rect,mesh:&Mesh,bounds:([f32;3],[f32;3])){
        let (center,diameter)=framing(bounds);
        let scale=rect.width().min(rect.height())*0.8*self.camera.zoom/diameter;
        let mut projected=Vec::with_capacity(mesh.vertices.len());
        for v in &mesh.vertices{
            let p=self.camera.rotate(std::array::from_fn(|i|v.position[i]-center[i]));
            projected.push((rect.center()+Vec2::new(p[0]*scale,-p[1]*scale),p[2]));
        }
        let mut surfaces=Vec::new();
        for (i,s) in mesh.surfaces.iter().enumerate(){
            let Some(indices)=mesh.indices.get(s.first_index..s.first_index+6)else{continue;};
            if indices.iter().any(|&j|j as usize>=projected.len()){continue;}
            let normal=self.camera.rotate(mesh.vertices[indices[0]as usize].normal);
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
}
