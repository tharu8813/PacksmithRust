#![cfg_attr(all(windows,not(debug_assertions)),windows_subsystem="windows")]
mod core;mod catalog;mod forms;mod shader;mod pixel;mod thumbnails;mod groups;mod references;mod model_resolver;mod mesh;mod viewport;mod live_preview;mod depth_preview;mod picking;mod element_edit;mod uv_edit;mod face_edit;mod texture_browser;mod blockstate;mod state_preview;mod variants_edit;mod multipart_edit;mod state_live;mod item_definition;mod generated_item;mod display_edit;mod item_edit;mod item_preview;mod item_live;mod item_tint;mod animation;mod animated_texture;mod animation_edit;mod sound_preview;mod sound_events;mod sound_event_preview;mod hud_preview;mod container_preview;mod gui_scaling;mod gui_workspace;mod gui_live;mod gui_texture_pool;mod gui_compat;mod version_compare;mod atlas_migration;mod json_migration;mod item_schema_migration;mod pack_format_migration;mod migration_preflight;mod migration_sound_audit;mod migration_shader_audit;mod migration_output_diff;mod migration_game_test;mod brand_icon;mod user_settings;mod diagnostics;mod update_check;
#[cfg(test)] mod project_integration;
#[cfg(test)] mod mojang_live_integration;
mod native_smoke;mod native_editor_smoke;mod native_input_smoke;
use anyhow::{Result,Context,bail};
use eframe::egui::{self,Color32,RichText,Vec2,TextureHandle};
use crate::{core::{Project,Vanilla,Version},catalog::{Category,Entry}};
use std::{path::PathBuf,sync::{Arc,atomic::{AtomicBool,Ordering},mpsc},time::{Duration,Instant},io::Cursor};
use serde_json::Value;
const ACCENT:Color32=Color32::from_rgb(97,218,178);
const MUTED:Color32=Color32::from_rgb(140,157,175);
const PAGE:usize=72;
const APP_VERSION:&str=env!("CARGO_PKG_VERSION");
 // Read modifiers recorded with the key event, not the end-of-frame state.
 // A quick Ctrl+S may have released Ctrl before the next update.
fn save_shortcut_pressed(events:&[egui::Event])->bool{save_chord_pressed(events,false)}
fn save_all_shortcut_pressed(events:&[egui::Event])->bool{save_chord_pressed(events,true)}
fn save_chord_pressed(events:&[egui::Event],shift:bool)->bool{
    events.iter().any(|event|matches!(event,egui::Event::Key{
        key:egui::Key::S,pressed:true,repeat:false,modifiers,.. 
    } if modifiers.command&&modifiers.shift==shift&&!modifiers.alt))
}
#[cfg(test)]
mod save_shortcut_tests{
    use super::*;
    fn key(key:egui::Key,pressed:bool,repeat:bool,modifiers:egui::Modifiers)->egui::Event{
        egui::Event::Key{key,physical_key:None,pressed,repeat,modifiers}
    }
    #[test]
    fn quick_save_survives_release_in_same_frame(){
        let ctx=egui::Context::default();
        let command=egui::Modifiers{ctrl:true,command:true,..Default::default()};
        let raw=egui::RawInput{
            modifiers:egui::Modifiers::NONE,
            events:vec![key(egui::Key::S,true,false,command),key(egui::Key::S,false,false,egui::Modifiers::NONE)],
            ..Default::default()
        };
        let _=ctx.run(raw,|ctx|{
            assert!(!ctx.input(|i|i.modifiers.command));
            assert!(ctx.input(|i|save_shortcut_pressed(&i.events)));
        });
    }
    #[test]
    fn save_all_requires_shift_and_command_on_key_down(){
        let command=egui::Modifiers::COMMAND;
        let all=egui::Modifiers{shift:true,..command};
        assert!(save_all_shortcut_pressed(&[key(egui::Key::S,true,false,all)]));
        assert!(!save_shortcut_pressed(&[key(egui::Key::S,true,false,all)]));
        for event in [
            key(egui::Key::S,true,false,command),
            key(egui::Key::S,false,false,all),
            key(egui::Key::S,true,true,all),
            key(egui::Key::S,true,false,egui::Modifiers{alt:true,..all}),
        ]{assert!(!save_all_shortcut_pressed(&[event]));}
    }
    #[test]
    fn save_ignores_plain_keys_releases_repeats_and_other_chords(){
        let command=egui::Modifiers::COMMAND;
        assert!(save_shortcut_pressed(&[key(egui::Key::S,true,false,command)]));
        for event in [
            key(egui::Key::S,true,false,egui::Modifiers::NONE),
            key(egui::Key::S,false,false,command),
            key(egui::Key::S,true,true,command),
            key(egui::Key::A,true,false,command),
            key(egui::Key::S,true,false,egui::Modifiers{shift:true,..command}),
            key(egui::Key::S,true,false,egui::Modifiers{alt:true,..command}),
        ]{assert!(!save_shortcut_pressed(&[event]));}
    }
}

fn main(){
    let result=native_smoke::report_path().and_then(|path|{
        let result=run(path.clone());
        if let (Some(path),Err(error))=(&path,&result){
            let _=native_smoke::write_failure(path,error);
        }
        result
    });
    if let Err(e)=result{eprintln!("{e:#}");std::process::exit(1);}
}
fn run(report_path:Option<PathBuf>)->Result<()> {
    let shared=native_smoke::Shared::default();
    if let Some(path)=&report_path{native_smoke::start_trace(&shared,path)?;}
    // The explicit smoke mode never reads or writes the ordinary user cache.
    let isolated=if report_path.is_some(){Some(tempfile::tempdir()?)}else{None};
    let root=isolated.as_ref().map(|t|t.path().join("appdata")).unwrap_or_else(core::root);
    diagnostics::init(&root);
    let settings=user_settings::Store::load(&root);
    native_smoke::stage(&shared,"isolated_settings_loaded");
    let smoke_shared=report_path.as_ref().map(|_|shared.clone());
    let smoke_input=if report_path.is_some(){native_input_smoke::Input::from_env()?}else{None};
    let icon=egui::IconData{rgba:brand_icon::rgba(64),width:64,height:64};
    let options=eframe::NativeOptions{depth_buffer:24,viewport:egui::ViewportBuilder::default().with_inner_size(settings.prefs.window_size).with_min_inner_size([960.0,640.0]).with_maximized(settings.prefs.maximized).with_icon(icon),..Default::default()};
    native_smoke::stage(&shared,"entering_eframe_run_native");
    let result=eframe::run_native(&format!("Packsmith Studio | v{APP_VERSION}"),options,Box::new(move|cc|{
        if let Some(s)=&smoke_shared{
            native_smoke::stage(s,"graphics_context_created");
            // In explicit smoke mode only, identify the actual current GL
            // renderer rather than assuming that an app-local DLL was used.
            if let Some(gl)=&cc.gl{
                use eframe::glow::{self,HasContext};
                let renderer=unsafe{gl.get_parameter_string(glow::RENDERER)};
                let version=unsafe{gl.get_parameter_string(glow::VERSION)};
                native_smoke::graphics_info(s,&renderer,&version);
            }
        }
        let mut app=App::new(&cc.egui_ctx,settings,root);
        if let Some(s)=&smoke_shared{native_smoke::stage(s,"app_constructed");}
        app.native_smoke=smoke_shared.map(|s|native_smoke::Smoke::new(s,smoke_input));Ok(Box::new(app))
    }));
    native_smoke::stage(&shared,if result.is_ok(){"eframe_returned_ok"}else{"eframe_returned_error"});
    if let Err(e)=result{diagnostics::startup_failed();bail!("Native application failed: {e}");}
    diagnostics::finish();
    if let Some(path)=report_path{native_smoke::finish(&shared,&path)?;native_smoke::stage(&shared,"report_written");}
    Ok(())
}
fn configure(ctx:&egui::Context){let mut style=(*ctx.style()).clone();style.visuals=egui::Visuals::dark();style.visuals.panel_fill=Color32::from_rgb(21,27,36);style.visuals.window_fill=Color32::from_rgb(28,36,47);style.visuals.extreme_bg_color=Color32::from_rgb(15,20,28);style.visuals.selection.bg_fill=Color32::from_rgb(40,89,83);style.visuals.widgets.inactive.bg_fill=Color32::from_rgb(38,49,64);style.visuals.widgets.hovered.bg_fill=Color32::from_rgb(49,67,83);style.spacing.item_spacing=Vec2::new(8.0,8.0);style.spacing.button_padding=Vec2::new(10.0,6.0);ctx.set_style(style);let paths=[r"C:\Windows\Fonts\malgun.ttf","/usr/share/fonts/truetype/nanum/NanumGothic.ttf","/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc"];for p in paths{if let Ok(bytes)=std::fs::read(p){let mut fonts=egui::FontDefinitions::default();fonts.font_data.insert("korean".into(),egui::FontData::from_owned(bytes).into());for family in [egui::FontFamily::Proportional,egui::FontFamily::Monospace]{fonts.families.entry(family).or_default().push("korean".into());}ctx.set_fonts(fonts);break;}}}
struct NewProject{dir:Option<PathBuf>,name:String,version:String,full:bool,version_filter:String,show_snapshots:bool}
impl Default for NewProject{fn default()->Self{Self{dir:None,name:"My Resource Pack".into(),version:String::new(),full:false,version_filter:String::new(),show_snapshots:false}}}
struct Pending{label:String,rx:mpsc::Receiver<Message>,cancel:Arc<AtomicBool>}
enum Message{Progress(String),Done(Result<Outcome>)}
enum Outcome{Versions(Vec<Version>,bool),Prepared(Vanilla),Opened(String,Vec<u8>),OpenedModel(String,Vec<u8>),Exported,Imported,Compiler(String,Vec<shader::Diagnostic>),Refreshed(Vanilla),ReferenceGraph(String,references::Graph)}
fn job(label:&str,ctx:&egui::Context,f:impl FnOnce(Arc<AtomicBool>,mpsc::Sender<Message>)->Result<Outcome>+Send+'static)->Pending{let(tx,rx)=mpsc::channel();let cancel=Arc::new(AtomicBool::new(false));let c=cancel.clone();let context=ctx.clone();let diagnostic_label=label.to_owned();diagnostics::event("operation_start",label);std::thread::spawn(move||{let result=f(c,tx.clone());diagnostics::event(if result.is_ok(){"operation_ok"}else{"error"},&diagnostic_label);let _=tx.send(Message::Done(result));context.request_repaint();});Pending{label:label.into(),rx,cancel}}
enum Content{Json{value:Value,undo:Vec<Value>,redo:Vec<Value>},Pixel(pixel::Pixel),Shader{code:String,diagnostics:Vec<shader::Diagnostic>,last_check:Instant,check_dirty:bool,completion:bool,compiled:bool},Sound{bytes:Vec<u8>,preview:sound_preview::Preview},Binary(Vec<u8>)}
struct Doc{name:String,revision:u64,content:Content,saved:Vec<u8>,saved_pixel:Option<(u32,u32,Vec<u8>)>,saved_json:Option<Value>}
impl Doc{fn new(name:String,bytes:Vec<u8>)->Result<Self>{let content=match catalog::kind(&name){"JSON"=>Content::Json{value:serde_json::from_slice(bytes.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&bytes))?,undo:vec![],redo:vec![]},"PNG"=>{let im=image::load_from_memory_with_format(&bytes,image::ImageFormat::Png)?.to_rgba8();if im.width()>4096||im.height()>4096{bail!("Pixel editor limit: 4096 × 4096");}Content::Pixel(pixel::Pixel::new(im))},"GLSL"=>Content::Shader{code:String::from_utf8(bytes.clone())?,diagnostics:vec![],last_check:Instant::now(),check_dirty:true,completion:false,compiled:false},"OGG"=>Content::Sound{bytes:bytes.clone(),preview:Default::default()},_=>Content::Binary(bytes.clone())};let mut doc=Self{name,revision:gui_live::revision(),content,saved:vec![],saved_pixel:None,saved_json:None};doc.mark_saved(bytes);Ok(doc)}fn encode(&self)->Result<Vec<u8>>{match &self.content{Content::Json{value,..}=>Ok(serde_json::to_vec_pretty(value)?),Content::Pixel(p)=>{let mut out=Cursor::new(vec![]);image::DynamicImage::ImageRgba8(p.image.clone()).write_to(&mut out,image::ImageFormat::Png)?;Ok(out.into_inner())},Content::Shader{code,..}=>Ok(code.as_bytes().to_vec()),Content::Sound{bytes,preview}=>{if preview.draft_dirty(){Ok(preview.encoded_for_save()?.to_vec())}else{Ok(bytes.clone())}},Content::Binary(bytes)=>Ok(bytes.clone())}}fn mark_saved(&mut self,b:Vec<u8>){if let Content::Sound{bytes,preview}=&mut self.content{preview.mark_encoded_saved(&b);*bytes=b.clone();}self.saved=b;self.saved_json=match &self.content{Content::Json{value,..}=>Some(value.clone()),_=>None};self.saved_pixel=match &mut self.content{Content::Pixel(p)=>{p.mark_saved();Some((p.image.width(),p.image.height(),p.image.as_raw().clone()))},_=>None};}fn dirty(&self)->bool{match &self.content{Content::Json{value,..}=>self.saved_json.as_ref()!=Some(value),Content::Pixel(p)=>p.layer_dirty()||self.saved_pixel.as_ref().is_none_or(|(w,h,b)|*w!=p.image.width()||*h!=p.image.height()||b!=p.image.as_raw()),Content::Shader{code,..}=>code.as_bytes()!=self.saved.as_slice(),Content::Sound{bytes,preview}=>preview.draft_dirty()||bytes!=&self.saved,Content::Binary(bytes)=>bytes!=&self.saved}}}
// Use the same persistence path for single-tab and all-tab saves.
fn persist_document(p:&Project,d:&mut Doc)->Result<bool>{
    if !d.dirty(){return Ok(false);}
    let bytes=d.encode()?;
    if let Content::Pixel(pixel)=&d.content{pixel.persist_layers(p,&d.name,&bytes)?;}
    p.save(&d.name,&bytes)?;
    d.mark_saved(bytes);
    Ok(true)
}
fn persist_dirty_documents(p:&Project,docs:&mut [Doc])->(usize,Result<()>){
    let mut saved=0;
    for d in docs{
        match persist_document(p,d){
            Ok(true)=>saved+=1,
            Ok(false)=>{},
            Err(e)=>return (saved,Err(e.context(format!("저장 실패: {}",d.name)))),
        }
    }
    (saved,Ok(()))
}
struct App{native_smoke:Option<native_smoke::Smoke>,settings:user_settings::Store,diagnostic_view:diagnostics::View,show_diagnostics:bool,update_panel:update_check::Panel,show_updates:bool,import_recovery:Option<(PathBuf,core::ImportRecovery)>,error_visible:bool,cache:PathBuf,project:Option<Project>,versions:Vec<Version>,new:NewProject,show_new:bool,pending:Option<Pending>,prepared:Option<Vanilla>,manual_format: (u32,u32),status:String,error:Option<String>,entries:Vec<Entry>,refs:Vec<String>,category:Category,search:String,kind:String,namespace:String,page:usize,grid:bool,thumbs:thumbnails::Thumbnails,groups:Vec<groups::Group>,group_mode:bool,selected_group:Option<groups::Key>,reference_graph:Option<(String,references::Graph)>,resolved_model:Option<(String,model_resolver::Resolved,mesh::Mesh)>,preview:viewport::Preview,state_view:viewport::Preview,state_snapshot:Option<(blockstate::Plan,mesh::Mesh)>,state_live:state_live::Live,item_view:viewport::Preview,item_snapshot:Option<(item_definition::Plan,mesh::Mesh)>,item_live:item_live::Live,animation:animation::Player,timeline:animation_edit::Timeline,event_player:sound_event_preview::Player,hud:hud_preview::Preview,container:container_preview::Preview,gui_scaling:gui_scaling::Preview,gui_workspace:gui_workspace::Workspace,gui_compat:gui_compat::Audit,version_compare:version_compare::Panel,pixel_clipboard:pixel::Clipboard,pixel_palette:pixel::Palette,live:live_preview::Live,docs:Vec<Doc>,active:Option<usize>,recent:Vec<String>,compiler:Option<PathBuf>,confirm_close:Option<usize>,confirm_revert:Option<usize>,show_add:bool,add_type:usize,add_namespace:String,add_id:String}
impl App{fn new(ctx:&egui::Context,settings:user_settings::Store,cache:PathBuf)->Self{configure(ctx);let grid=settings.prefs.grid;let group_mode=settings.prefs.group_mode;let new=NewProject{full:settings.prefs.full_assets,show_snapshots:settings.prefs.show_snapshots,..Default::default()};Self{native_smoke:None,settings,diagnostic_view:Default::default(),show_diagnostics:false,update_panel:Default::default(),show_updates:false,import_recovery:None,error_visible:false,cache,project:None,versions:vec![],new,show_new:false,pending:None,prepared:None,manual_format:(0,0),status:"프로젝트를 생성하거나 열어 주세요.".into(),error:None,entries:vec![],refs:vec![],category:Category::All,search:String::new(),kind:"ALL".into(),namespace:"ALL".into(),page:0,grid,thumbs:thumbnails::Thumbnails::new(ctx.clone()),groups:vec![],group_mode,selected_group:None,reference_graph:None,resolved_model:None,preview:viewport::Preview::default(),state_view:viewport::Preview::default(),state_snapshot:None,state_live:state_live::Live::default(),item_view:viewport::Preview::default(),item_snapshot:None,item_live:item_live::Live::default(),animation:animation::Player::default(),timeline:animation_edit::Timeline::default(),event_player:Default::default(),hud:Default::default(),container:Default::default(),gui_scaling:Default::default(),gui_workspace:Default::default(),gui_compat:Default::default(),version_compare:Default::default(),pixel_clipboard:Default::default(),pixel_palette:Default::default(),live:live_preview::Live::default(),docs:vec![],active:None,recent:vec![],compiler:None,confirm_close:None,confirm_revert:None,show_add:false,add_type:0,add_namespace:"minecraft".into(),add_id:String::new()}}
fn open_project_path(&mut self,dir:PathBuf)->Result<()>{
    if !self.project_switch_ok(){return Ok(());}
    if let Some(state)=core::inspect_import_recovery(&dir)?{
        self.import_recovery=Some((dir,state));
        return Ok(());
    }
    let project=Project::open(dir,&self.cache)?;
    self.set_project(project)
}
fn import_recovery_ui(&mut self,ctx:&egui::Context){
    let Some((dir,state))=self.import_recovery.clone()else{return;};
    let mut restore=false;let mut cancel=false;
    egui::Window::new("ZIP 가져오기 복구").collapsible(false).resizable(true).default_width(520.).show(ctx,|ui|{
        ui.label("이전에 중단된 ZIP 가져오기 작업의 백업이 발견되었습니다.");
        ui.label(dir.display().to_string());
        match state{
            core::ImportRecovery::MissingPack=>{
                ui.label("현재 pack 폴더가 없으며, 백업의 경로와 메타데이터 검사를 통과했습니다.");
                ui.weak("복원하면 .packsmith-import-backup 폴더를 pack으로 이동합니다. 다른 프로그램에서 이 프로젝트를 사용하지 않는지 확인하고, 필요하면 별도 복사본을 만드세요.");
                let response=ui.button("백업을 pack으로 복원 후 열기");
                if let Some(smoke)=&mut self.native_smoke{smoke.capture("import-recovery-restore",&response);}
                if response.clicked(){restore=true;}
            }
            core::ImportRecovery::BothPresent=>{
                ui.label("pack과 백업이 모두 존재합니다. 어느 쪽도 덮어쓰거나 삭제하지 않습니다.");
                ui.weak("Packsmith를 닫고 두 폴더를 별도 위치에 복사한 후 내용을 비교하세요. 선택한 pack이 정상인지 확인한 뒤 백업 폴더를 안전한 위치로 이동하고 다시 여세요.");
            }
        }
        let response=ui.button("취소 / 닫기");
        if let Some(smoke)=&mut self.native_smoke{smoke.capture("import-recovery-cancel",&response);}
        if response.clicked(){cancel=true;}
    });
    if cancel{self.import_recovery=None;}
    if restore{
        self.import_recovery=None;
        if self.project_switch_ok(){
            let result=core::restore_import_backup(&dir)
                .and_then(|()|Project::open(dir,&self.cache))
                .and_then(|p|self.set_project(p));
            self.report(result);
        }
    }
}
fn settings_menu(&mut self,ui:&mut egui::Ui){
    ui.menu_button("최근 프로젝트",|ui|{
        let paths=self.settings.prefs.recent_projects.clone();
        if paths.is_empty(){ui.weak("최근 프로젝트 없음");}
        let mut open=None;let mut remove=None;
        for path in paths{
            ui.horizontal(|ui|{
                let name=path.file_name().and_then(|n|n.to_str()).unwrap_or("프로젝트");
                if ui.button(name).on_hover_text(path.display().to_string()).clicked(){open=Some(path.clone());}
                if ui.small_button("삭제").on_hover_text("최근 목록에서만 제거").clicked(){remove=Some(path);}
            });
        }
        if let Some(path)=remove{self.settings.prefs.recent_projects.retain(|p|p!=&path);}
        if ui.button("최근 목록 비우기").clicked(){self.settings.prefs.recent_projects.clear();}
        if let Some(path)=open{
            if self.project_switch_ok(){let r=self.open_project_path(path);self.report(r);}
            ui.close_menu();
        }
    });
    ui.menu_button("설정",|ui|{
        if ui.checkbox(&mut self.grid,"리소스 카드 보기").changed(){self.page=0;}
        if ui.checkbox(&mut self.group_mode,"리소스 그룹 보기").changed(){self.page=0;self.selected_group=None;}
        ui.checkbox(&mut self.new.full,"외부 에셋 전체 다운로드");
        ui.checkbox(&mut self.new.show_snapshots,"스냅샷 버전 표시");
        ui.checkbox(&mut self.settings.prefs.auto_check_updates,"실행 시 업데이트 자동 확인").on_hover_text("선택한 경우 실행당 한 번 GitHub에 최신 릴리스를 요청합니다. 자동 다운로드/설치는 하지 않습니다.");
        if ui.button("보기 및 다운로드 기본값 복원").clicked(){
            let defaults=user_settings::Preferences::default();
            self.grid=defaults.grid;self.group_mode=defaults.group_mode;self.new.full=defaults.full_assets;self.new.show_snapshots=defaults.show_snapshots;self.page=0;self.selected_group=None;
        }
        ui.weak("설정은 이 PC에만 저장됩니다. 최근 목록 삭제는 프로젝트를 삭제하지 않습니다.");
    });
}
fn sync_settings(&mut self){
    self.settings.prefs.grid=self.grid;self.settings.prefs.group_mode=self.group_mode;self.settings.prefs.full_assets=self.new.full;self.settings.prefs.show_snapshots=self.new.show_snapshots;
}
fn report(&mut self,r:Result<()>) {if let Err(e)=r{diagnostics::event("error","reported_operation_error");self.error=Some(format!("{e:#}"));}}
fn refresh(&mut self)->Result<()>{self.hud.clear();self.container.clear();self.gui_scaling.clear();self.gui_workspace.invalidate();self.gui_compat.clear();self.version_compare.clear();self.animation.clear();self.timeline.clear();self.entries=if let Some(p)=&self.project{catalog::build(p)?}else{vec![]};self.refs=self.entries.iter().filter_map(|e|{let mut p=e.name.splitn(3,'/');if p.next()? !="assets"{return None;}let ns=p.next()?;let tail=p.next()?;let tail=tail.strip_prefix("textures/").or_else(||tail.strip_prefix("models/"))?;Some(format!("{ns}:{}",tail.rsplit_once('.')?.0))}).collect();self.refs.sort();self.refs.dedup();self.reference_graph=None;self.live.invalidate();self.state_live.invalidate();self.item_live.invalidate();self.groups=groups::build(&self.entries);self.thumbs.reset();Ok(())}
fn any_dirty(&self)->bool{self.docs.iter().any(Doc::dirty)||self.gui_workspace.dirty()}
fn project_switch_ok(&mut self)->bool{if self.any_dirty(){self.error=Some("저장하지 않은 편집 탭 또는 GUI 작업 공간이 있습니다. 저장하거나 변경을 취소한 뒤 다시 시도하세요.".into());false}else{true}}
fn set_project(&mut self,p:Project)->Result<()>{self.status=format!("{} / {}",p.meta.name,p.meta.version);self.clear_preview();self.event_player.stop();self.gui_workspace=Default::default();self.version_compare=Default::default();self.hud=Default::default();self.container=Default::default();self.project=Some(p);self.docs.clear();self.active=None;self.page=0;self.category=Category::All;self.search.clear();self.kind="ALL".into();self.namespace="ALL".into();self.recent.clear();self.selected_group=None;self.refresh()?;if let Some(p)=&self.project{self.settings.prefs.remember(&p.dir);}diagnostics::event("operation_ok","project_opened");Ok(())}
fn start_versions(&mut self,ctx:&egui::Context){if self.pending.is_some(){return;}let cache=self.cache.clone();self.pending=Some(job("버전 목록 다운로드",ctx,move|c,_|{let(v,cached)=core::versions(&cache,&c)?;Ok(Outcome::Versions(v,cached))}));}
fn prepare(&mut self,ctx:&egui::Context,refresh:bool){let Some(v)=self.versions.iter().find(|v|v.id==self.new.version).cloned()else{self.error=Some("버전을 먼저 선택하세요.".into());return};let cache=self.cache.clone();let full=self.new.full;self.pending=Some(job("원본 리소스 준비",ctx,move|c,tx|{let vanilla=Vanilla::open(&cache,&v.id)?.prepare(&v,full,&c,&|s|{let _=tx.send(Message::Progress(s));})?;Ok(if refresh{Outcome::Refreshed(vanilla)}else{Outcome::Prepared(vanilla)})}));}
fn poll(&mut self){let mut done=None;if let Some(p)=&mut self.pending{loop{match p.rx.try_recv(){Ok(Message::Progress(s))=>{p.label=s;},Ok(Message::Done(x))=>{done=Some(x);break;},Err(mpsc::TryRecvError::Empty)=>break,Err(mpsc::TryRecvError::Disconnected)=>{done=Some(Err(anyhow::anyhow!("Background worker stopped")));break;}}}}if let Some(x)=done{self.pending=None;let r=(||->Result<()>{match x?{Outcome::Versions(v,cached)=>{self.versions=v;if self.new.version.is_empty(){self.new.version=self.versions.iter().find(|v|v.kind=="release").map(|v|v.id.clone()).unwrap_or_default();}self.status=if cached{"캐시된 버전 목록을 사용합니다."}else{"버전 목록 갱신 완료"}.into();},Outcome::Prepared(v)=>{self.manual_format=v.ready.format.unwrap_or((0,0));self.prepared=Some(v);self.status="원본 리소스 준비 완료. 프로젝트를 생성하세요.".into();},Outcome::Refreshed(v)=>{if let Some(p)=&mut self.project{p.vanilla=v;}self.refresh()?;self.status="원본 캐시 갱신 완료".into();},Outcome::Opened(n,b)=>{let mut d=Doc::new(n.clone(),b)?;if let (Some(project),Content::Pixel(pixel))=(&self.project,&mut d.content){match pixel.restore_layers(project,&n,&d.saved){Ok(true)=>self.status="저장된 편집 레이어 복원 완료".into(),Ok(false)=>{},Err(e)=>self.error=Some(format!("레이어 복원 실패 · 합성 PNG로 열었습니다. 기존 레이어 파일은 유지됩니다.\n{e:#}"))}}self.docs.push(d);self.active=Some(self.docs.len()-1);self.recent.retain(|x|x!=&n);self.recent.insert(0,n);self.recent.truncate(100);},Outcome::OpenedModel(n,b)=>{let d=Doc::new(n.clone(),b)?;if !matches!(&d.content,Content::Json{..}){bail!("Model is not JSON");}self.docs.push(d);self.active=Some(self.docs.len()-1);self.recent.retain(|x|x!=&n);self.recent.insert(0,n.clone());self.recent.truncate(100);self.request_preview(n);},Outcome::Exported=>self.status="리소스팩 ZIP 내보내기 완료".into(),Outcome::Imported=>{self.clear_preview();self.docs.clear();self.active=None;self.refresh()?;self.status="ZIP 가져오기 완료".into();},Outcome::ReferenceGraph(n,g)=>{self.reference_graph=Some((n,g));self.status="리소스 참조 분석 완료".into();},Outcome::Compiler(n,d)=>{if let Some(doc)=self.docs.iter_mut().find(|x|x.name==n){if let Content::Shader{diagnostics,compiled,..}=&mut doc.content{*compiled=true;*diagnostics=d;}}self.status="GLSL 컴파일러 검사 완료".into();}}Ok(())})();self.report(r);}}
fn open_resource(&mut self,n:String,ctx:&egui::Context){if let Some(i)=self.docs.iter().position(|d|d.name==n){self.active=Some(i);return;}if self.pending.is_some(){return;}if let Some(p)=self.project.clone(){self.pending=Some(job("리소스 열기",ctx,move|c,_|{let b=p.read(&n,&c)?;Ok(Outcome::Opened(n,b))}));}}
fn open_model_workbench(&mut self,n:String,ctx:&egui::Context){if self.pending.is_some()||!model_resolver::supported(&n){return;}if let Some(i)=self.docs.iter().position(|d|d.name==n){self.active=Some(i);self.request_preview(n);return;}if let Some(p)=self.project.clone(){self.pending=Some(job("블록 상태 모델 열기",ctx,move|c,_|{let b=p.read(&n,&c)?;Ok(Outcome::OpenedModel(n,b))}));}}
fn create_animation_document(&mut self,name:String,gui:bool)->Result<()>{
    if let Some(i)=self.docs.iter().position(|d|d.name==name){self.active=Some(i);return Ok(());}
    let project=self.project.as_ref().context("No project")?;
    if !name.ends_with(".png.mcmeta")||self.entries.iter().any(|e|e.name==name)||project.local(&name).is_some(){bail!("Animation metadata already exists; open it instead");}
    if gui&&!gui_scaling::supported(&name){bail!("GUI sprite metadata required");}
    let root=if gui{serde_json::json!({"gui":{"scaling":{"type":"stretch"}}})}else{serde_json::json!({"animation":{"frametime":1}})};
    let bytes=serde_json::to_vec_pretty(&root)?;
    let mut doc=Doc::new(name,bytes)?;
    // New sidecar is an unsaved document until the user explicitly saves it.
    doc.saved_json=None;
    self.docs.push(doc);self.active=Some(self.docs.len()-1);
    self.live.invalidate();self.state_live.invalidate();self.item_live.invalidate();
    self.status=if gui{"새 GUI 스케일링 설정 · Ctrl+S로 저장"}else{"새 애니메이션 설정 문서 · Ctrl+S로 저장"}.into();Ok(())
}
fn save(&mut self,i:usize)->Result<()>{let p=self.project.as_ref().context("No project")?;let d=self.docs.get_mut(i).context("No document")?;if !persist_document(p,d)?{return Ok(());}self.refresh()?;self.status="변경 사항 저장 완료".into();Ok(())}
fn save_all(&mut self)->Result<()>{
    let p=self.project.as_ref().context("No project")?;
    let total=self.docs.iter().filter(|d|d.dirty()).count();
    let (saved,result)=persist_dirty_documents(p,&mut self.docs);
    // Refresh once, including after partial success, so the catalog reflects
    // the files that did reach disk. Do not mark failed or unattempted tabs clean.
    let refreshed=if saved>0{self.refresh()}else{Ok(())};
    self.status=format!("편집 탭 {saved}/{total}개 저장{}",if self.gui_workspace.dirty(){" · GUI 작업 공간은 별도 저장"}else{""});
    match (result,refreshed){
        (Ok(()),Ok(()))=>Ok(()),
        (Err(e),Ok(()))=>Err(e.context(format!("{saved}/{total}개 저장 완료 · 나머지 미저장 탭 유지"))),
        (Ok(()),Err(e))=>Err(e.context(format!("{saved}/{total}개 파일 저장 완료 · 목록 갱신 실패"))),
        (Err(e),Err(refresh))=>Err(anyhow::anyhow!("{saved}/{total}개 저장 완료 · 나머지 미저장 탭 유지\n{e:#}\n목록 갱신 실패: {refresh:#}")),
    }
}
fn save_animation_pair(&mut self,i:usize)->Result<()>{
    let p=self.project.as_ref().context("No project")?;
    let name=self.docs.get(i).context("No document")?.name.clone();
    let png_name=if name.ends_with(".png"){name}else{name.strip_suffix(".png.mcmeta").map(|_|name.strip_suffix(".mcmeta").unwrap().to_owned()).context("Not an animation texture")?};
    let meta_name=format!("{png_name}.mcmeta");
    let pi=self.docs.iter().position(|d|d.name==png_name).context("Open PNG tab first")?;
    let mi=self.docs.iter().position(|d|d.name==meta_name).context("Open .mcmeta tab first")?;
    if !matches!(&self.docs[pi].content,Content::Pixel(_))||!matches!(&self.docs[mi].content,Content::Json{..}){bail!("Invalid animation document pair");}
    if !self.docs[pi].dirty()&&!self.docs[mi].dirty(){return Ok(());}
    let png=self.docs[pi].encode()?;let meta=self.docs[mi].encode()?;
    if let Content::Pixel(pixel)=&self.docs[pi].content{pixel.persist_layers(p,&png_name,&png)?;}
    p.save_animation_pair(&png_name,&png,&meta)?;
    self.docs[pi].mark_saved(png);self.docs[mi].mark_saved(meta);
    self.animation.clear();self.timeline.clear();self.live.invalidate();self.state_live.invalidate();self.item_live.invalidate();
    self.refresh()?;self.status="PNG + mcmeta 함께 저장 완료".into();Ok(())
}
fn apply_sheet_structure(&mut self,i:usize,request:pixel::SheetRequest)->Result<()>{
    let project=self.project.as_ref().context("No project")?;
    let png_name=self.docs.get(i).context("No PNG document")?.name.clone();
    let meta_name=format!("{png_name}.mcmeta");
    let mi=self.docs.iter().position(|d|d.name==meta_name).context("Open .mcmeta tab first")?;
    if self.docs[i].dirty()||self.docs[mi].dirty(){bail!("Save both documents before changing frame slots");}
    let Content::Pixel(pixel)=&self.docs[i].content else{bail!("Expected PNG");};
    let Content::Json{value,..}=&self.docs[mi].content else{bail!("Expected metadata");};
    // Never silently overwrite an externally changed saved baseline.
    for index in [i,mi]{
        use std::io::Read;
        let d=&self.docs[index];
        let path=project.local(&d.name).context("Saved animation resource unavailable; reopen the project")?;
        let mut bytes=Vec::new();
        std::fs::File::open(path)?.take(d.saved.len() as u64+1).read_to_end(&mut bytes)?;
        if bytes!=d.saved{bail!("Animation resource changed on disk; reopen both tabs before structural editing");}
    }
    let (draft,new_meta)=pixel.structural_history_draft(value,request)?;
    let mut png=Cursor::new(vec![]);
    image::DynamicImage::ImageRgba8(draft.image.clone()).write_to(&mut png,image::ImageFormat::Png)?;
    let png=png.into_inner();let meta=serde_json::to_vec_pretty(&new_meta)?;
    draft.persist_layers(project,&png_name,&png)?;
    project.save_animation_pair(&png_name,&png,&meta)?;
    self.docs[i].content=Content::Pixel(draft);
    self.docs[mi].content=Content::Json{value:new_meta,undo:vec![],redo:vec![]};
    self.docs[i].mark_saved(png);self.docs[mi].mark_saved(meta);
    self.animation.clear();self.timeline.clear();self.live.invalidate();self.state_live.invalidate();self.item_live.invalidate();
    self.refresh()?;self.status="프레임 슬롯 변경 및 통합 저장 완료".into();Ok(())
}
fn request_close(&mut self,i:usize){if self.docs.get(i).is_some_and(Doc::dirty){self.confirm_close=Some(i);}else{self.close(i);}}
fn close(&mut self,i:usize){if i>=self.docs.len(){return;}let removed=self.docs.remove(i);if self.event_player.owns(&removed.name){self.event_player.stop();}if removed.name.ends_with(".png")||removed.name.ends_with(".png.mcmeta"){self.animation.clear();self.timeline.clear();self.gui_scaling.clear();}if self.item_live.source()==Some(removed.name.as_str()){self.clear_item_preview();}else if model_resolver::supported(&removed.name)||removed.name.ends_with(".png")||removed.name.ends_with(".png.mcmeta"){self.item_live.invalidate();}if self.state_live.source()==Some(removed.name.as_str()){self.clear_state_preview();}else if model_resolver::supported(&removed.name)||removed.name.ends_with(".png")||removed.name.ends_with(".png.mcmeta"){self.state_live.invalidate();}if self.live.root.as_deref()==Some(removed.name.as_str()){self.live.clear();self.preview.clear();self.resolved_model=None;}else if model_resolver::supported(&removed.name)||removed.name.ends_with(".png")||removed.name.ends_with(".png.mcmeta"){self.live.invalidate();}self.active=match self.active{Some(a)if a==i=>if self.docs.is_empty(){None}else{Some(i.min(self.docs.len()-1))},Some(a)if a>i=>Some(a-1),x=>x};}
fn thumb(&mut self,_ctx:&egui::Context,e:&Entry)->Option<TextureHandle>{if e.kind!="PNG"{return None;}if let Some(t)=self.thumbs.cached(&e.name){return t;}if let Some(path)=self.project.as_ref().and_then(|p|p.local(&e.name)){self.thumbs.request(&e.name,path);}None}
fn catalog_ui(&mut self,ui:&mut egui::Ui,ctx:&egui::Context){ui.heading(self.category.label());if self.category==Category::Pack{let mut open=None;if let Some(p)=&self.project{ui.collapsing("마인크래프트 버전 리소스 비교",|ui|{open=self.version_compare.show(ui,p,&self.entries,&self.versions);});}if let Some(n)=open{self.open_resource(n,ctx);}}if self.category==Category::Gui{let mut open=None;if let Some(p)=&self.project{ui.collapsing("통합 HUD 미리보기",|ui|{open=self.hud.show(ui,p,&self.entries,&self.docs);});ui.collapsing("인벤토리 / 컨테이너 미리보기",|ui|{if let Some(n)=self.container.show(ui,p,&self.entries,&self.docs){open=Some(n);}});ui.collapsing("GUI 배치 작업 공간",|ui|{if let Some(n)=self.gui_workspace.show(ui,p,&self.entries,&self.docs){open=Some(n);}});ui.collapsing("GUI 버전 호환성 검사",|ui|{if let Some(n)=self.gui_compat.show(ui,p,&self.entries){open=Some(n);}});}if let Some(n)=open{self.open_resource(n,ctx);}}ui.label(RichText::new("리소스 이름이나 ID로 검색하고 바로 편집하세요.").color(MUTED));let mut reset=false;ui.horizontal_wrapped(|ui|{let response=ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("이름 / ID 검색").desired_width(280.0));if let Some(smoke)=&mut self.native_smoke{smoke.capture("search",&response);}reset|=response.changed();let kinds=["ALL","PNG","JSON","GLSL","OGG","FILE"];egui::ComboBox::from_id_salt("kind").selected_text(&self.kind).show_ui(ui,|ui|{for k in kinds{reset|=ui.selectable_value(&mut self.kind,k.into(),k).changed();}});let ns:std::collections::BTreeSet<_>=self.entries.iter().map(|e|e.namespace.clone()).collect();egui::ComboBox::from_id_salt("namespace").selected_text(&self.namespace).show_ui(ui,|ui|{reset|=ui.selectable_value(&mut self.namespace,"ALL".into(),"전체 네임스페이스").changed();for n in ns{reset|=ui.selectable_value(&mut self.namespace,n.clone(),n).changed();}});ui.selectable_value(&mut self.grid,true,"카드");ui.selectable_value(&mut self.grid,false,"목록");if ui.button("+ 리소스").clicked(){self.show_add=true;}});if matches!(self.category,Category::Block|Category::Item){ui.horizontal(|ui|{reset|=ui.selectable_value(&mut self.group_mode,true,"블록 / 아이템 단위").changed();reset|=ui.selectable_value(&mut self.group_mode,false,"개별 파일").changed();});}if reset{self.page=0;self.selected_group=None;}if self.group_mode&&matches!(self.category,Category::Block|Category::Item){self.group_ui(ui,ctx);return;}let q=self.search.to_lowercase();let found:Vec<_>=self.entries.iter().filter(|e|match self.category{Category::All=>true,Category::Modified=>e.modified,Category::Recent=>self.recent.contains(&e.name),Category::Model=>e.name.contains("/models/"),x=>e.category==x}).filter(|e|(self.kind=="ALL"||self.kind==e.kind)&&(self.namespace=="ALL"||self.namespace==e.namespace)&&(q.is_empty()||e.name.to_lowercase().contains(&q)||e.title.to_lowercase().contains(&q))).cloned().collect();let max_page=found.len().saturating_sub(1)/PAGE;self.page=self.page.min(max_page);ui.horizontal(|ui|{ui.label(format!("{}개 리소스",found.len()));if ui.add_enabled(self.page>0,egui::Button::new("‹ 이전")).clicked(){self.page-=1;}ui.label(format!("{} / {}",self.page+1,max_page+1));if ui.add_enabled(self.page<max_page,egui::Button::new("다음 ›")).clicked(){self.page+=1;}});ui.separator();let slice:Vec<_>=found.into_iter().skip(self.page*PAGE).take(PAGE).collect();let mut open=None;egui::ScrollArea::vertical().id_salt(("catalog",self.page)).show(ui,|ui|{if slice.is_empty(){ui.label("일치하는 리소스가 없습니다.");}if self.grid{let columns=((ui.available_width()/196.0) as usize).clamp(1,7);for row in slice.chunks(columns){ui.horizontal_top(|ui|{for e in row{ui.group(|ui|{ui.set_width(172.0);ui.vertical_centered(|ui|{if let Some(t)=self.thumb(ctx,e){if ui.add(egui::Image::new((t.id(),t.size_vec2()*(60.0/t.size_vec2().x.max(t.size_vec2().y)))).sense(egui::Sense::click())).clicked(){open=Some(e.name.clone());}}else{ui.add_sized([110.0,60.0],egui::Label::new(RichText::new(e.kind).size(19.0).color(ACCENT)));}let response=ui.button(RichText::new(&e.title).strong()).on_hover_text(&e.name);if e.name=="assets/smoke/shaders/core/test.fsh"{if let Some(smoke)=&mut self.native_smoke{smoke.capture("shader-resource",&response);}}if response.clicked(){open=Some(e.name.clone());}ui.label(RichText::new(format!("{} · {}",e.kind,if e.modified{"수정됨"}else{"원본"})).small().color(if e.modified{ACCENT}else{MUTED}));});});}});}}else{for e in slice{ui.horizontal(|ui|{let response=ui.button(&e.title).on_hover_text(&e.name);if e.name=="assets/smoke/shaders/core/test.fsh"{if let Some(smoke)=&mut self.native_smoke{smoke.capture("shader-resource",&response);}}if response.clicked(){open=Some(e.name.clone());}ui.label(e.kind);ui.weak(&e.name);if e.modified{ui.colored_label(ACCENT,"수정됨");}});ui.separator();}}});if let Some(n)=open{self.open_resource(n,ctx);}}

fn group_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
    let category = self.category;
    let mut open = None;
    if let Some(key) = self.selected_group.clone() {
        if let Some(group) = self.groups.iter().find(|g| g.key == key).cloned() {
            if ui.button("‹ 카탈로그로 돌아가기").clicked() {
                self.selected_group = None;
                return;
            }
            ui.heading(&group.title);
            ui.weak(format!("{}:{}", group.key.namespace, group.key.id));
            ui.label("같은 리소스 ID의 텍스처, 모델, 정의 파일을 편집합니다.");
            ui.separator();
            egui::ScrollArea::vertical().id_salt("group_detail").show(ui, |ui| {
                for member in &group.members {
                    ui.push_id(&member.entry.name, |ui| {
                        ui.group(|ui| {
                            ui.horizontal(|ui| {
                                if let Some(t) = self.thumb(ctx, &member.entry) {
                                    let size = t.size_vec2();
                                    ui.add(egui::Image::new((t.id(), size * (48.0 / size.x.max(size.y)))));
                                }
                                ui.vertical(|ui| {
                                    ui.strong(member.role.label());
                                    ui.weak(&member.entry.name);
                                    if member.entry.modified { ui.colored_label(ACCENT, "수정됨"); }
                                });
                                if ui.button("편집").clicked() { open = Some(member.entry.name.clone()); }
                            });
                        });
                    });
                }
            });
            if let Some(name) = open { self.open_resource(name, ctx); }
            return;
        }
        self.selected_group = None;
    }
    let q = self.search.to_lowercase();
    let found: Vec<_> = self.groups.iter().filter(|g|
        g.key.category() == category &&
        (self.namespace == "ALL" || self.namespace == g.key.namespace) &&
        g.matches(&q, &self.kind)
    ).collect();
    let max_page = found.len().saturating_sub(1) / PAGE;
    self.page = self.page.min(max_page);
    ui.horizontal(|ui| {
        ui.label(format!("{}개 그룹", found.len()));
        if ui.add_enabled(self.page > 0, egui::Button::new("‹ 이전")).clicked() { self.page -= 1; }
        ui.label(format!("{} / {}", self.page + 1, max_page + 1));
        if ui.add_enabled(self.page < max_page, egui::Button::new("다음 ›")).clicked() { self.page += 1; }
    });
    let slice: Vec<_> = found.into_iter().skip(self.page * PAGE).take(PAGE).cloned().collect();
    ui.separator();
    let mut selected = None;
    egui::ScrollArea::vertical().id_salt(("groups", self.page)).show(ui, |ui| {
        if slice.is_empty() { ui.label("일치하는 블록 또는 아이템이 없습니다."); }
        let columns = if self.grid { ((ui.available_width() / 210.0) as usize).clamp(1, 7) } else { 1 };
        for row in slice.chunks(columns) {
            ui.horizontal_top(|ui| {
                for group in row {
                    ui.push_id((&group.key.namespace, &group.key.id), |ui| {
                        ui.group(|ui| {
                            ui.set_width(if self.grid { 185.0 } else { ui.available_width() });
                            ui.vertical_centered(|ui| {
                                if self.grid {
                                    let image = group.members.iter().find(|m| m.role == groups::Role::Texture)
                                        .and_then(|m| self.thumb(ctx, &m.entry));
                                    if let Some(t) = image {
                                        let size = t.size_vec2();
                                        if ui.add(egui::Image::new((t.id(), size * (64.0 / size.x.max(size.y)))).sense(egui::Sense::click())).clicked() {
                                            selected = Some(group.key.clone());
                                        }
                                    } else {
                                        ui.add_sized([64.0, 64.0], egui::Label::new("◇"));
                                    }
                                }
                                if ui.button(RichText::new(&group.title).strong()).clicked() {
                                    selected = Some(group.key.clone());
                                }
                                ui.weak(format!("{}:{}", group.key.namespace, group.key.id));
                                ui.label(format!("{}개 파일 · {}개 수정", group.members.len(), group.members.iter().filter(|m| m.entry.modified).count()));
                            });
                        });
                    });
                }
            });
        }
    });
    if let Some(key) = selected { self.selected_group = Some(key); }
}

fn new_ui(&mut self,ctx:&egui::Context){if !self.show_new{return;}let mut open=true;let busy=self.pending.is_some();egui::Window::new("새 리소스팩 프로젝트").open(&mut open).default_width(520.0).show(ctx,|ui|{ui.add_enabled_ui(!busy,|ui|{ui.label("프로젝트 이름");ui.text_edit_singleline(&mut self.new.name);if ui.button("빈 프로젝트 폴더 선택").clicked(){if let Some(p)=rfd::FileDialog::new().pick_folder(){self.new.dir=Some(p);}}ui.label(self.new.dir.as_ref().map(|p|p.display().to_string()).unwrap_or_else(||"선택되지 않음".into()));ui.separator();if ui.button("공식 버전 목록 갱신").clicked(){self.start_versions(ctx);}ui.checkbox(&mut self.new.show_snapshots,"스냅샷 및 이전 실험 버전 표시");ui.add(egui::TextEdit::singleline(&mut self.new.version_filter).hint_text("버전 검색"));let old=self.new.version.clone();egui::ComboBox::from_id_salt("versions").selected_text(if old.is_empty(){"버전 선택"}else{&old}).height(350.0).show_ui(ui,|ui|{for v in self.versions.iter().filter(|v|(self.new.show_snapshots||v.kind=="release")&&v.id.contains(&self.new.version_filter)){ui.selectable_value(&mut self.new.version,v.id.clone(),format!("{} · {}",v.id,v.kind));}});if old!=self.new.version{self.prepared=None;}ui.checkbox(&mut self.new.full,"외부 리소스도 모두 다운로드 (사운드 등)");ui.weak("선택하지 않으면 필요한 외부 리소스를 열 때 다운로드합니다.");if ui.add_enabled(!self.new.version.is_empty(),egui::Button::new("원본 리소스 준비")).clicked(){self.prepare(ctx,false);}if let Some(v)=&self.prepared{ui.colored_label(ACCENT,format!("{} · {}개 리소스",v.version,v.ready.files.len()));if v.ready.format.is_none(){ui.colored_label(Color32::YELLOW,"팩 형식을 자동 판별하지 못했습니다. 직접 지정하세요.");}ui.horizontal(|ui|{ui.label("팩 형식 major / minor");ui.add(egui::DragValue::new(&mut self.manual_format.0));ui.add(egui::DragValue::new(&mut self.manual_format.1));});if ui.add_enabled(self.new.dir.is_some()&&self.manual_format.0>0,egui::Button::new("프로젝트 생성")).clicked(){let r=Project::create(self.new.dir.clone().unwrap(),self.new.name.clone(),v.clone(),self.manual_format).and_then(|p|self.set_project(p));if r.is_ok(){self.show_new=false;}self.report(r);}}});});if !open&&!busy{self.show_new=false;}}
fn add_ui(&mut self,ctx:&egui::Context){if !self.show_add{return;}let mut open=true;let mut created=None;egui::Window::new("리소스 생성").open(&mut open).show(ctx,|ui|{let choices=[("블록 텍스처","textures/block","png"),("아이템 텍스처","textures/item","png"),("블록 모델","models/block","json"),("아이템 모델","models/item","json"),("블록 상태","blockstates","json"),("아이템 정의","items","json"),("Vertex Shader","shaders/core","vsh"),("Fragment Shader","shaders/core","fsh"),("Shader Include","shaders/include","glsl"),("언어","lang","json"),("폰트","font","json")];egui::ComboBox::from_id_salt("new_type").selected_text(choices[self.add_type].0).show_ui(ui,|ui|{for (i,c) in choices.iter().enumerate(){ui.selectable_value(&mut self.add_type,i,c.0);}});ui.label("네임스페이스");ui.text_edit_singleline(&mut self.add_namespace);ui.label("리소스 ID (확장자 제외)");ui.text_edit_singleline(&mut self.add_id);let (_,folder,ext)=choices[self.add_type];let name=format!("assets/{}/{}/{}.{}",self.add_namespace,folder,self.add_id,ext);ui.weak(&name);if ui.add_enabled(!self.add_id.is_empty()&&!self.add_namespace.is_empty(),egui::Button::new("생성")).clicked(){let r=(||->Result<()>{if !self.add_namespace.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b"_.-".contains(&b))||!self.add_id.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b"_./-".contains(&b)){bail!("Invalid resource ID");}core::safe_path(&name)?;let p=self.project.as_ref().context("No project")?;if self.entries.iter().any(|e|e.name==name){bail!("Resource already exists");}let b=match ext{"png"=>{let mut c=Cursor::new(vec![]);image::DynamicImage::ImageRgba8(image::RgbaImage::new(16,16)).write_to(&mut c,image::ImageFormat::Png)?;c.into_inner()},"vsh"=>b"#version 150\nin vec3 Position;\nvoid main() {\n    gl_Position = vec4(Position, 1.0);\n}\n".to_vec(),"fsh"=>b"#version 150\nout vec4 fragColor;\nvoid main() {\n    fragColor = vec4(1.0);\n}\n".to_vec(),"glsl"=>b"// Shared shader functions\n".to_vec(),_=>b"{}\n".to_vec()};p.save(&name,&b)?;created=Some(name.clone());Ok(())})();self.report(r);}});if let Some(n)=created{self.show_add=false;let r=self.refresh();self.report(r);self.open_resource(n,ctx);}else if !open{self.show_add=false;}}

fn reference_ui(&self, ui: &mut egui::Ui, _index: usize, name: &str, value: &Value,
    go: &mut Option<String>, request: &mut Option<(String, Value)>) {
    ui.collapsing("JSON 참조 리소스", |ui| {
        let links = references::direct(name, value);
        ui.weak("현재 속성값 기준 · 기본 네임스페이스 minecraft");
        if links.is_empty() { ui.label("지원하는 직접 파일 참조가 없습니다."); }
        egui::ScrollArea::vertical().id_salt((name,"direct_refs")).max_height(120.0).show(ui, |ui| {
            for link in links.iter().take(128) {
                let exists = self.entries.iter().any(|e| e.name == link.target);
                ui.horizontal_wrapped(|ui| {
                    ui.weak(link.role);
                    if ui.add_enabled(exists, egui::Button::new(&link.target)).clicked() { *go = Some(link.target.clone()); }
                    if !exists { ui.colored_label(Color32::YELLOW, "카탈로그에 없음"); }
                });
            }
        });
        if links.len() > 128 { ui.weak("처음 128개 직접 참조만 표시합니다."); }
        if ui.button("연결된 모델까지 참조 분석").clicked() {
            *request = Some((name.to_owned(),value.clone()));
        }
        if let Some((root, graph)) = &self.reference_graph {
            if root == name {
                ui.separator();
                ui.weak("마지막 분석 스냅샷 · 시작 파일은 당시 편집값, 하위 파일은 저장본 기준");
                if graph.truncated { ui.colored_label(Color32::YELLOW,"분석 한도에 도달했습니다."); }
                egui::ScrollArea::vertical().id_salt((name,"graph_refs")).max_height(200.0).show(ui, |ui| {
                    for edge in &graph.edges {
                        ui.push_id((&edge.from,&edge.link.target,edge.link.role), |ui| {
                            ui.weak(format!("{} · {}",edge.from,edge.link.role));
                            ui.horizontal_wrapped(|ui| {
                                if ui.add_enabled(edge.state != references::State::Missing,egui::Button::new(&edge.link.target)).clicked() {
                                    *go = Some(edge.link.target.clone());
                                }
                                ui.label(edge.state.label());
                            });
                        });
                    }
                });
            }
        }
    });
}



fn clear_state_preview(&mut self){self.state_live.clear();self.state_view.clear();self.state_snapshot=None;}
fn clear_item_preview(&mut self){self.item_live.clear();self.item_view.clear();self.item_snapshot=None;}
fn clear_preview(&mut self){self.pixel_clipboard.clear();self.pixel_palette.clear();self.animation.clear();self.timeline.clear();self.live.clear();self.preview.clear();self.resolved_model=None;self.clear_state_preview();self.clear_item_preview();}
fn request_preview(&mut self,name:String){
    if self.live.root.as_deref()!=Some(name.as_str()){
        self.preview.clear();self.resolved_model=None;
    }
    self.live.select(name);self.preview.open=true;
}
fn tick_state_preview(&mut self,ctx:&egui::Context){
    if let Some(result)=self.state_live.poll(){
        match result{
            Ok(output)=>{self.state_view.replace(output.prepared);self.state_snapshot=Some((output.plan,output.mesh));},
            Err(error)=>self.state_live.error=Some(error),
        }
    }
    if !self.state_view.open||self.pending.is_some()||self.confirm_close.is_some()||self.confirm_revert.is_some()||self.show_new||self.show_add||self.error.is_some(){return;}
    if !self.state_live.ready(ctx){return;}
    let Some(selection)=self.state_live.selection.clone()else{return;};
    let Some(project)=self.project.clone()else{return;};
    let Some(value)=self.docs.iter().find(|d|d.name==selection.source).and_then(|d|match &d.content{Content::Json{value,..}=>Some(value),_=>None})else{
        self.clear_state_preview();return;
    };
    if serde_json::to_vec(value).map_or(true,|b|b.len()>2*1024*1024){self.state_live.fail("Blockstate exceeds 2 MiB preview limit".into());return;}
    let mut inputs=live_preview::Inputs::default();
    for doc in &self.docs{
        if !doc.dirty(){continue;}
        match &doc.content{
            Content::Json{value,..} if model_resolver::supported(&doc.name)||doc.name.ends_with(".png.mcmeta")=>inputs.add_model(&doc.name,value),
            Content::Pixel(pixel)=>inputs.add_texture(&doc.name,&pixel.image),
            _=>{}
        }
    }
    self.state_live.start(ctx,project,selection,value.clone(),inputs);
}
fn tick_item_preview(&mut self,ctx:&egui::Context){
    if let Some(result)=self.item_live.poll(){
        match result{
            Ok(output)=>{self.item_view.replace(output.prepared);self.item_snapshot=Some((output.plan,output.mesh));},
            Err(error)=>self.item_live.error=Some(error),
        }
    }
    if !self.item_view.open||self.pending.is_some()||self.confirm_close.is_some()||self.confirm_revert.is_some()||self.show_new||self.show_add||self.error.is_some(){return;}
    if !self.item_live.ready(ctx){return;}
    let Some(selection)=self.item_live.selection.clone()else{return;};
    let Some(project)=self.project.clone()else{return;};
    let Some(value)=self.docs.iter().find(|d|d.name==selection.source).and_then(|d|match &d.content{Content::Json{value,..}=>Some(value),_=>None})else{
        self.clear_item_preview();return;
    };
    if serde_json::to_vec(value).map_or(true,|b|b.len()>2*1024*1024){self.item_live.fail("Item definition exceeds 2 MiB preview limit".into());return;}
    let mut inputs=live_preview::Inputs::default();
    for doc in &self.docs{
        if !doc.dirty(){continue;}
        match &doc.content{
            Content::Json{value,..} if model_resolver::supported(&doc.name)||doc.name.ends_with(".png.mcmeta")=>inputs.add_model(&doc.name,value),
            Content::Pixel(pixel)=>inputs.add_texture(&doc.name,&pixel.image),
            _=>{}
        }
    }
    self.item_live.start(ctx,project,selection,value.clone(),inputs);
}
fn tick_preview(&mut self,ctx:&egui::Context){
    if let Some(result)=self.live.poll(){
        match result{
            Ok(output)=>{
                if self.resolved_model.as_ref().is_some_and(|(name,old,_)|name!=&output.name||old.elements!=output.model.elements){self.preview.clear_selection();}
                self.preview.finish_selection(&output.model.elements);
                self.preview.replace(output.prepared);
                self.resolved_model=Some((output.name,output.model,output.mesh));
            },
            Err(error)=>self.live.error=Some(error),
        }
    }
    if !self.preview.open||self.pending.is_some()||self.confirm_close.is_some()||self.confirm_revert.is_some()||self.show_new||self.show_add||self.error.is_some(){return;}
    if !self.live.ready(ctx){return;}
    let Some(root)=self.live.root.clone()else{return;};
    let Some(project)=self.project.clone()else{return;};
    let Some(value)=self.docs.iter().find(|d|d.name==root).and_then(|d|match &d.content{Content::Json{value,..}=>Some(value.clone()),_=>None})else{
        self.clear_preview();return;
    };
    let mut inputs=live_preview::Inputs::default();
    for doc in &self.docs{
        if doc.name==root||!doc.dirty(){continue;}
        match &doc.content{
            Content::Json{value,..} if model_resolver::supported(&doc.name)||doc.name.ends_with(".png.mcmeta")=>inputs.add_model(&doc.name,value),
            Content::Pixel(pixel)=>inputs.add_texture(&doc.name,&pixel.image),
            _=>{}
        }
    }
    self.live.start(ctx,project,root,value,inputs);
}

fn model_ui(&mut self, ui:&mut egui::Ui, name:&str, go:&mut Option<String>, request:&mut Option<String>){
    ui.collapsing("모델 상속 / 최종 텍스처",|ui|{
        if ui.button("모델 분석 / 3D 작업 공간 열기").clicked(){*request=Some(name.into());}
        if let Some((root,m,baked))=&self.resolved_model {
            if root!=name{return;}
            if ui.button("3D 작업 공간 열기").clicked(){*request=Some(name.into());}
            ui.weak("분석 스냅샷 · 자동 갱신 시 열린 수정본 우선");
            if !m.complete {ui.colored_label(Color32::YELLOW,"일부 부모를 해석하지 못했습니다.");}
            if let Some(b)=&m.builtin{ui.label(format!("내장 모델: {b} · {}",if generated_item::supported(m){"텍스처 기반 생성 미리보기"}else{"기하 생성 미지원"}));}
            ui.label(format!("요소 {}개 · 텍스처 변수 {}개 · 표시 설정 {}개",m.elements.len(),m.textures.len(),m.display.len()));
            ui.label(format!("3D 메시: 정점 {}개 · 삼각형 {}개 · 면 {}개",baked.vertices.len(),baked.indices.len()/3,baked.surfaces.len()));
            if let Some((lo,hi))=baked.bounds{ui.weak(format!("모델 범위 (블록 단위): {:?} ~ {:?}",lo,hi));}
            if !baked.complete {ui.colored_label(Color32::YELLOW,"부분 메시 · 일부 기하 또는 텍스처 미해결");}
            egui::ScrollArea::vertical().id_salt((name,"resolved")).max_height(240.0).show(ui,|ui|{
                for msg in &m.issues{ui.colored_label(Color32::YELLOW,msg);}
                for msg in &baked.issues{ui.colored_label(Color32::YELLOW,msg);}
                for p in &m.chain{if ui.small_button(p).clicked(){*go=Some(p.clone());}}
                ui.separator();
                for (key,t) in &m.textures{
                    ui.horizontal_wrapped(|ui|{
                        ui.weak(format!("#{key}"));
                        match t {
                            Ok(path)=>{let exists=self.entries.iter().any(|e|e.name==*path);if ui.add_enabled(exists,egui::Button::new(path)).clicked(){*go=Some(path.clone());}if !exists{ui.colored_label(Color32::YELLOW,"카탈로그에 없음");}},
                            Err(err)=>{ui.colored_label(Color32::YELLOW,err);}
                        }
                    });
                }
                ui.separator();
                for face in &m.faces{
                    ui.horizontal_wrapped(|ui|{
                        ui.weak(format!("요소 {} / {} · {}",face.element+1,face.direction,face.source));
                        match &face.texture{
                            Ok(path)=>{let exists=self.entries.iter().any(|e|e.name==*path);if ui.add_enabled(exists,egui::Button::new(path)).clicked(){*go=Some(path.clone());}if !exists{ui.colored_label(Color32::YELLOW,"카탈로그에 없음");}},
                            Err(err)=>{ui.colored_label(Color32::YELLOW,err);}
                        }
                    });
                }
            });
        }
    });
}

fn editor_ui(&mut self,ui:&mut egui::Ui,ctx:&egui::Context,i:usize){let n=self.docs[i].name.clone();ui.heading(n.rsplit('/').next().unwrap_or(&n));ui.weak(&n);let mut save=false;let mut save_pair=false;let mut structural_request=None;let mut pbr_created=false;let mut close=false;let mut go=None;let mut compile_req=None;let mut graph_req=None;let mut model_req=None;let mut state_model_req=None;let mut state_preview_req=None;let mut item_preview_req=None;let mut create_animation=None;let mut create_gui=None;let mut choose_compiler=false;let mut replace=false;let mut changed=false;ui.horizontal_wrapped(|ui|{save=ui.button("저장  Ctrl+S").clicked();
    let companion=if n.ends_with(".png"){Some(format!("{n}.mcmeta"))}else if n.ends_with(".png.mcmeta"){n.strip_suffix(".mcmeta").map(str::to_owned)}else{None};
    if companion.as_ref().is_some_and(|name|self.docs.iter().any(|d|&d.name==name)){
        save_pair=ui.button("PNG + mcmeta 함께 저장").on_hover_text("두 탭을 검증하고 복구 저널을 사용해 저장").clicked();
    }
    let response=ui.button("탭 닫기");if let Some(smoke)=&mut self.native_smoke{smoke.capture("close",&response);}close=response.clicked();if ui.button("원본 복원 / 수정본 삭제").clicked(){self.confirm_revert=Some(i);}if ui.add_enabled(!matches!(&self.docs[i].content,Content::Sound{preview,..} if preview.draft_dirty()),egui::Button::new("외부 파일로 교체")).clicked(){replace=true;}});
if replace{if let Some(path)=rfd::FileDialog::new().pick_file(){let r=(||->Result<()>{let bytes=std::fs::read(path)?;let mut d=Doc::new(n.clone(),bytes)?;d.saved=self.docs[i].saved.clone();d.saved_pixel=self.docs[i].saved_pixel.clone();d.saved_json=self.docs[i].saved_json.clone();if let Content::Pixel(pixel)=&mut d.content{pixel.mark_replaced();}self.docs[i]=d;changed=true;Ok(())})();self.report(r);}}
if let Some(e)=self.entries.iter().find(|e|e.name==n){let related:Vec<_>=self.entries.iter().filter(|x|x.namespace==e.namespace&&x.name!=n&&(x.group==e.group||x.group.starts_with(&format!("{}_",e.group))||e.group.starts_with(&format!("{}_",x.group)))).take(16).collect();if !related.is_empty(){ui.horizontal_wrapped(|ui|{ui.weak("관련 리소스");for r in related{if ui.small_button(format!("{} · {}",r.kind,r.group)).on_hover_text(&r.name).clicked(){go=Some(r.name.clone());}}});}}
if let Content::Json{value,..}=&self.docs[i].content { if references::supported(&n) { self.reference_ui(ui,i,&n,value,&mut go,&mut graph_req); } }
if blockstate::supported(&n){if let Content::Json{value,..}=&self.docs[i].content{if let Some(p)=&self.project{blockstate::show(ui,&p.dir,&n,value,&self.entries,&mut go,&mut state_model_req,&mut state_preview_req);}}}
if item_definition::supported(&n){if let (Some(p),Content::Json{value,..})=(&self.project,&self.docs[i].content){item_definition::show(ui,&p.dir,&n,value,&self.entries,&mut go,&mut state_model_req,&mut item_preview_req);}}
if model_resolver::supported(&n)&&matches!(&self.docs[i].content,Content::Json{..}){self.model_ui(ui,&n,&mut go,&mut model_req);}
ui.separator();let p=self.project.as_ref().unwrap();
if n.ends_with(".png"){
    let meta_name=format!("{n}.mcmeta");
    let open_meta=self.docs.iter().find(|d|d.name==meta_name).and_then(|d|match &d.content{Content::Json{value,..}=>Some(value),_=>None});
    if let Content::Pixel(pixel)=&self.docs[i].content{
        if open_meta.is_some()||self.entries.iter().any(|e|e.name==meta_name){
            self.animation.show(ui,p,&n,&pixel.image,open_meta);
            if ui.small_button(if gui_scaling::supported(&meta_name){"GUI / 애니메이션 메타데이터 열기"}else{"애니메이션 설정 열기"}).clicked(){go=Some(meta_name);}
        }else if gui_scaling::supported(&meta_name){
            ui.horizontal_wrapped(|ui|{
                if ui.small_button("GUI 스케일링 설정 생성").clicked(){create_gui=Some(meta_name.clone());}
                if ui.small_button("애니메이션 설정 생성").clicked(){create_animation=Some(meta_name.clone());}
            });
        }else if ui.small_button("애니메이션 설정 생성").clicked(){create_animation=Some(meta_name);}

    }
}else if n.ends_with(".png.mcmeta"){
    if let Some(texture)=n.strip_suffix(".mcmeta"){if ui.small_button("PNG 텍스처 / 재생 미리보기 열기").clicked(){go=Some(texture.into());}}
}
let png_clean=!self.docs[i].dirty();
let (earlier,tail)=self.docs.split_at_mut(i);
let (doc,later)=tail.split_first_mut().unwrap();
let source_image=n.strip_suffix(".png.mcmeta").and_then(|_|n.strip_suffix(".mcmeta")).and_then(|name|earlier.iter().chain(later.iter()).find(|d|d.name==name)).and_then(|d|match &d.content{Content::Pixel(pixel)=>Some(&pixel.image),_=>None});
match &mut doc.content{
Content::Json{value,undo,redo}=>{ui.horizontal(|ui|{ui.colored_label(ACCENT,"속성 편집기");if ui.add_enabled(!undo.is_empty(),egui::Button::new("실행 취소")).clicked(){if let Some(v)=undo.pop(){redo.push(std::mem::replace(value,v));changed=true;}}if ui.add_enabled(!redo.is_empty(),egui::Button::new("다시 실행")).clicked(){if let Some(v)=redo.pop(){undo.push(std::mem::replace(value,v));changed=true;}}});if changed&&sound_events::supported(&n){self.event_player.stop();}let before=value.clone();egui::ScrollArea::vertical().id_salt((&n,"form")).show(ui,|ui|{ui.push_id(&n,|ui|{if blockstate::supported(&n){if value.get("multipart").is_none(){variants_edit::show(ui,&n,value,&self.entries);}if value.get("variants").is_none(){multipart_edit::show(ui,&p.dir,&n,value,&self.entries);}ui.collapsing("전체 JSON 속성",|ui|{forms::edit(ui,value,&self.refs,0);});}else if sound_events::supported(&n){let mut event_selection=None;sound_events::show(ui,&n,value,&self.entries,&mut go,&mut event_selection);ui.collapsing("전체 JSON 속성",|ui|{forms::edit(ui,value,&self.refs,0);});if let Some(key)=event_selection{self.event_player.show(ui,p,&n,&key,value);}else{self.event_player.stop();}}else if n.ends_with(".png.mcmeta"){if gui_scaling::supported(&n){self.gui_scaling.show(ui,&n,value,source_image);}if !gui_scaling::supported(&n)||value.get("animation").is_some(){self.timeline.show(ui,p,&n,value,source_image);}ui.collapsing("전체 JSON 속성",|ui|{forms::edit(ui,value,&self.refs,0);});}else if item_definition::supported(&n){item_edit::show(ui,&p.dir,&n,value,&self.entries);ui.collapsing("전체 JSON 속성",|ui|{forms::edit(ui,value,&self.refs,0);});}else{if model_resolver::supported(&n){let resolved=self.resolved_model.as_ref().filter(|(name,_,_)|name==&n&&self.live.status().is_none()).map(|(_,r,_)|r);display_edit::show(ui,&p.dir,&n,value,resolved);}forms::edit(ui,value,&self.refs,0);}});});if *value!=before{if sound_events::supported(&n){self.event_player.stop();}changed=true;undo.push(before);if undo.len()>32{undo.remove(0);}redo.clear();}},
Content::Pixel(pixel)=>{
    let meta_name=format!("{n}.mcmeta");
    let companion=earlier.iter().chain(later.iter()).find(|d|d.name==meta_name);
    let meta=companion.and_then(|d|match &d.content{Content::Json{value,..}=>Some(value),_=>None});
    if meta.is_some()||self.entries.iter().any(|e|e.name==meta_name){
        changed|=pixel.sheet_ui(ui,p,&n,meta);
        structural_request=pixel.structural_ui(ui,&p.dir,&n,meta,png_clean&&!changed&&companion.is_some_and(|d|!d.dirty()));
    }
    pixel.gui_atlas_ui(ui,&n);
    changed|=pixel.ui(ui,&mut self.pixel_clipboard,&mut self.pixel_palette,p);
    let saved=if png_clean&&!changed&&structural_request.is_none()&&!replace{Some(doc.saved.as_slice())}else{None};
    let open_names:Vec<&str>=earlier.iter().chain(later.iter()).map(|d|d.name.as_str()).collect();
    let has_meta=companion.is_some()||self.entries.iter().any(|e|e.name==meta_name);
    pbr_created=pixel.pbr_ui(ui,p,&n,saved,&open_names,meta,has_meta);
},
Content::Sound{bytes,preview}=>{
    preview.show(ui,bytes,p,&n);
    if ui.button("현재 저장된/교체된 OGG 내보내기 (PCM 초안 제외)").clicked(){if let Some(path)=rfd::FileDialog::new().set_file_name(n.rsplit('/').next().unwrap_or("sound.ogg")).save_file(){if let Err(e)=core::atomic(&path,bytes){self.error=Some(e.to_string());}}}
},
Content::Binary(b)=>{ui.label(format!("{} bytes",b.len()));ui.weak("이 리소스는 파일 교체 및 내보내기를 지원합니다.");if ui.button("원본/현재 파일 내보내기").clicked(){if let Some(path)=rfd::FileDialog::new().set_file_name(n.rsplit('/').next().unwrap_or("resource")).save_file(){if let Err(e)=core::atomic(&path,b){self.error=Some(e.to_string());}}}},
Content::Shader{code,diagnostics,last_check,check_dirty,completion,compiled}=>{ui.horizontal_wrapped(|ui|{ui.colored_label(ACCENT,"GLSL WORKBENCH");if ui.button("자동완성  Ctrl+Space").clicked(){*completion=!*completion;}if ui.button("기본 검사").clicked(){*diagnostics=shader::analyze(p,&n,code);*compiled=false;*check_dirty=false;}if ui.button("컴파일러 지정").clicked(){choose_compiler=true;}if ui.add_enabled(self.compiler.is_some()&&self.pending.is_none(),egui::Button::new("컴파일 검사 F5")).clicked()||(self.compiler.is_some()&&self.pending.is_none()&&ctx.input(|i|i.key_pressed(egui::Key::F5))){compile_req=Some((n.clone(),code.clone()));}});if ctx.input(|i|i.modifiers.ctrl&&i.key_pressed(egui::Key::Space)){*completion=!*completion;}let mut output=None;egui::ScrollArea::vertical().id_salt((&n,"shader")).max_height((ui.available_height()-180.0).max(180.0)).show(ui,|ui|{let mut layouter=|ui:&egui::Ui,buf:&str,width:f32|ui.fonts(|f|f.layout_job(shader::layout(buf,width)));let o=egui::TextEdit::multiline(code).id(egui::Id::new((&n,"code"))).code_editor().desired_width(f32::INFINITY).desired_rows(16).layouter(&mut layouter).show(ui);output=Some(o);});if let Some(mut o)=output{if let Some(smoke)=&mut self.native_smoke{smoke.capture("shader-text",&o.response);}if o.response.changed(){*last_check=Instant::now();*check_dirty=true;*compiled=false;*completion=true;}let cursor=o.cursor_range.map(|c|c.primary.ccursor.index).unwrap_or_else(||code.chars().count());let byte=code.char_indices().nth(cursor).map(|(i,_)|i).unwrap_or(code.len());let left=code[..byte].rfind(|c:char|!(c.is_ascii_alphanumeric()||c=='_')).map(|i|i+code[i..].chars().next().unwrap().len_utf8()).unwrap_or(0);let prefix=code[left..byte].to_owned();let line=code[..byte].bytes().filter(|b|*b==b'\n').count()+1;ui.weak(format!("Ln {line} · GLSL"));if *completion&&!prefix.is_empty(){let choices=shader::suggestions(p,&n,code,&prefix);if !choices.is_empty(){let mut selected=None;ui.group(|ui|{ui.horizontal_wrapped(|ui|{ui.weak("완성 후보");for candidate in choices.iter().take(12){if ui.small_button(candidate).clicked(){selected=Some(candidate.clone());}}});});if let Some(s)=selected{let right=code[byte..].find(|c:char|!(c.is_ascii_alphanumeric()||c=='_')).map(|i|byte+i).unwrap_or(code.len());code.replace_range(left..right,&s);let index=code[..left+s.len()].chars().count();o.state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(index))));o.state.store(ctx,o.response.id);o.response.request_focus();*completion=false;*last_check=Instant::now();*check_dirty=true;*compiled=false;}}}}
if *check_dirty{if last_check.elapsed()>=Duration::from_millis(350){*diagnostics=shader::analyze(p,&n,code);*check_dirty=false;}else{ctx.request_repaint_after(Duration::from_millis(100));}}ui.separator();ui.label(RichText::new(format!("{} · {}개 진단",if *compiled{"컴파일러 검사"}else{"기본 구문 검사 (컴파일 검증 아님)"},diagnostics.len())).strong());egui::ScrollArea::vertical().id_salt((&n,"diag")).max_height(130.0).show(ui,|ui|{for d in diagnostics.iter(){if ui.button(RichText::new(format!("{}:{}  {}",d.file.rsplit('/').next().unwrap_or(&d.file),d.line,d.message)).color(Color32::LIGHT_RED)).clicked(){if d.file!=n{go=Some(d.file.clone());}else{let id=egui::Id::new((&n,"code"));if let Some(mut state)=egui::TextEdit::load_state(ctx,id){let offset=code.split_inclusive('\n').take(d.line.saturating_sub(1)).map(|x|x.chars().count()).sum();state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(offset))));state.store(ctx,id);ctx.memory_mut(|m|m.request_focus(id));}}}}});if self.compiler.is_none(){ui.weak("정밀 검사는 glslangValidator.exe / glslang.exe를 연결하세요.");}}
}
if pbr_created{let r=self.refresh();self.report(r);self.status="PBR 관련 텍스처 저장 완료".into();}
if changed{self.docs[i].revision=gui_live::revision();}
if changed&&n.ends_with(".png"){self.animation.invalidate_image();self.timeline.clear();}
if changed&&(model_resolver::supported(&n)||n.ends_with(".png")||n.ends_with(".png.mcmeta")){self.live.invalidate();self.state_live.invalidate();self.item_live.invalidate();}
if changed&&item_definition::supported(&n){self.reference_graph=None;if self.item_live.source()==Some(n.as_str()){self.item_live.invalidate();}}
if changed&&blockstate::supported(&n){self.reference_graph=None;if self.state_live.source()==Some(n.as_str()){self.state_live.invalidate();}}
if let Some(request)=structural_request{let r=self.apply_sheet_structure(i,request);self.report(r);}else if save_pair{let r=self.save_animation_pair(i);self.report(r);}else if save{let r=self.save(i);self.report(r);}if close{self.request_close(i);}if let Some(n)=go{self.open_resource(n,ctx);}if let Some(name)=create_animation{let r=self.create_animation_document(name,false);self.report(r);}if let Some(name)=create_gui{let r=self.create_animation_document(name,true);self.report(r);}if choose_compiler{self.compiler=rfd::FileDialog::new().pick_file();}if let Some(request)=state_preview_req{
    if self.docs.iter().any(|d|d.name==request.selection.source)&&self.confirm_close.is_none()&&self.confirm_revert.is_none(){
        if request.open{
            if self.state_live.source()!=Some(request.selection.source.as_str()){self.state_view.clear();self.state_snapshot=None;}
            self.state_view.open=true;self.state_live.select(request.selection);
        }else if self.state_view.open{self.state_live.observe(request.selection);}
    }
}
if let Some(request)=item_preview_req{
    if self.docs.iter().any(|d|d.name==request.selection.source)&&self.confirm_close.is_none()&&self.confirm_revert.is_none(){
        if request.open{
            if self.item_live.source()!=Some(request.selection.source.as_str()){self.item_view.clear();self.item_snapshot=None;}
            self.item_view.open=true;self.item_live.select(request.selection);
        }else if self.item_view.open{self.item_live.observe(request.selection);}
    }
}
if let Some(n)=state_model_req{self.open_model_workbench(n,ctx);}else if let Some(n)=model_req{if self.docs.iter().any(|d|d.name==n){self.request_preview(n);}}else if let Some((n,value))=graph_req{if let Some(p)=self.project.clone(){let known=self.entries.iter().map(|e|e.name.clone()).collect();self.pending=Some(job("리소스 참조 분석",ctx,move|c,_|{let g=references::scan(&p,&n,&value,&known,&c)?;Ok(Outcome::ReferenceGraph(n,g))}));}}if let Some((n,src))=compile_req{if let (Some(p),Some(c))=(self.project.clone(),self.compiler.clone()){self.pending=Some(job("GLSL 컴파일 검사",ctx,move|_,_|{let d=shader::compile(&p,&n,&src,&c)?;Ok(Outcome::Compiler(n,d))}));}}
}
}
impl eframe::App for App{fn update(&mut self,ctx:&egui::Context,_:&mut eframe::Frame){self.poll();self.thumbs.poll(ctx);if let Some(mut smoke)=self.native_smoke.take(){smoke.drive(self,ctx);self.native_smoke=Some(smoke);}self.update_panel.tick(ctx,self.settings.prefs.auto_check_updates);let busy=self.pending.is_some();let editor_blocked=busy||self.import_recovery.is_some()||self.confirm_close.is_some()||self.confirm_revert.is_some()||self.error.is_some()||self.show_new||self.show_add;let blocked=self.native_smoke.is_some()||editor_blocked;let editor_enabled=!blocked||(!editor_blocked&&self.native_smoke.as_ref().is_some_and(native_smoke::Smoke::input_active));if busy{ctx.request_repaint_after(Duration::from_millis(100));}if ctx.input(|i|i.viewport().close_requested())&&self.any_dirty(){ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);self.error=Some("저장하지 않은 탭 또는 GUI 작업 공간이 있습니다. 저장하거나 변경을 취소한 뒤 종료하세요.".into());}if editor_enabled&&self.project.is_some()&&ctx.input(|i|save_all_shortcut_pressed(&i.events)){let r=self.save_all();self.report(r);}else if editor_enabled&&ctx.input(|i|save_shortcut_pressed(&i.events)){if let Some(i)=self.active{let r=self.save(i);self.report(r);}}
egui::TopBottomPanel::top("header").show(ctx,|ui|{ui.horizontal_wrapped(|ui|{ui.label(RichText::new("PACKSMITH").size(22.0).strong().color(ACCENT));ui.label(RichText::new(format!("STUDIO / v{APP_VERSION}")).size(12.0).color(MUTED));ui.separator();ui.add_enabled_ui(!blocked,|ui|{ui.horizontal_wrapped(|ui|{if ui.button("새 프로젝트").clicked()&&self.project_switch_ok(){self.new=NewProject{full:self.new.full,show_snapshots:self.new.show_snapshots,..Default::default()};self.prepared=None;self.show_new=true;if self.versions.is_empty(){self.start_versions(ctx);}else{self.new.version=self.versions.iter().find(|v|v.kind=="release").map(|v|v.id.clone()).unwrap_or_default();}}if ui.button("프로젝트 열기").clicked()&&self.project_switch_ok(){if let Some(dir)=rfd::FileDialog::new().pick_folder(){let r=self.open_project_path(dir);self.report(r);}}self.settings_menu(ui);if ui.button("진단 / 오류 기록").clicked(){self.show_diagnostics=true;}let update_label=self.update_panel.available_version().map(|v|format!("업데이트 · v{v}")).unwrap_or_else(||"업데이트".into());if ui.button(update_label).clicked(){self.show_updates=true;}if let Some(p)=self.project.clone(){if ui.add_enabled(self.docs.iter().any(Doc::dirty),egui::Button::new("모든 탭 저장")).on_hover_text("Ctrl+Shift+S · 편집 탭만 저장 (GUI 작업 공간은 별도 저장)").clicked(){let r=self.save_all();self.report(r);}if ui.button("ZIP 가져오기").clicked()&&self.project_switch_ok(){if let Some(path)=rfd::FileDialog::new().add_filter("Resource Pack",&["zip"]).pick_file(){let p=p.clone();self.pending=Some(job("ZIP 가져오기",ctx,move|_,_|{p.import_zip(&path)?;Ok(Outcome::Imported)}));}}if ui.button("ZIP 내보내기").clicked()&&self.project_switch_ok(){if let Some(path)=rfd::FileDialog::new().set_file_name("resourcepack.zip").add_filter("Resource Pack",&["zip"]).save_file(){let p=p.clone();self.pending=Some(job("ZIP 내보내기",ctx,move|_,_|{p.export(&path)?;Ok(Outcome::Exported)}));}}ui.checkbox(&mut self.new.full,"외부 에셋 전체");if ui.button("현재 버전 캐시 갱신").clicked(){self.new.version=p.meta.version.clone();if self.versions.iter().any(|v|v.id==self.new.version){self.prepare(ctx,true);}else{self.start_versions(ctx);self.status="목록 갱신 후 다시 캐시 갱신을 누르세요.".into();}}}});});});});
egui::TopBottomPanel::bottom("status").show(ctx,|ui|{ui.horizontal_wrapped(|ui|{if let Some(p)=&self.pending{ui.spinner();ui.label(&p.label);if !["ZIP 가져오기","ZIP 내보내기","GLSL 컴파일 검사"].contains(&p.label.as_str())&&ui.button("취소 요청").clicked(){p.cancel.store(true,Ordering::Relaxed);}}else{ui.colored_label(ACCENT,"●");ui.label(&self.status);}ui.separator();ui.label(format!("{} resources · {} tabs",self.entries.len(),self.docs.len()));if let Some(w)=&self.settings.warning{ui.colored_label(Color32::YELLOW,w).on_hover_text("settings.json 파일을 백업 또는 이름 변경한 뒤 재시작하면 기본 설정으로 다시 저장할 수 있습니다.");}});});
egui::SidePanel::left("navigation").resizable(false).default_width(188.0).show(ctx,|ui|{ui.heading("WORKSPACE");ui.weak(self.project.as_ref().map(|p|p.meta.name.as_str()).unwrap_or("프로젝트 없음"));ui.separator();ui.add_enabled_ui(!blocked&&self.project.is_some(),|ui|{egui::ScrollArea::vertical().show(ui,|ui|{for c in Category::ALL{let count=self.entries.iter().filter(|e|match c{Category::All=>true,Category::Modified=>e.modified,Category::Recent=>self.recent.contains(&e.name),Category::Model=>e.name.contains("/models/"),_=>e.category==c}).count();if ui.selectable_label(self.active.is_none()&&self.category==c,format!("{}  ({count})",c.label())).clicked(){self.category=c;self.active=None;self.page=0;self.selected_group=None;}}});});});
egui::CentralPanel::default().show(ctx,|ui|{ui.add_enabled_ui(editor_enabled,|ui|{if self.project.is_none(){ui.add_space(70.0);ui.vertical_centered(|ui|{ui.label(RichText::new("Packsmith Studio").size(38.0).strong().color(ACCENT));ui.label(format!("Minecraft Java Edition · Resource Workbench · v{APP_VERSION}"));ui.add_space(24.0);ui.label("버전별 바닐라 리소스를 다운로드하고, 원본을 보존하면서 편집하세요.");if ui.button("새 작업 시작").clicked(){self.show_new=true;self.start_versions(ctx);}});return;}let mut active=self.active;egui::ScrollArea::horizontal().id_salt("tabs").show(ui,|ui|{ui.horizontal(|ui|{let response=ui.selectable_label(active.is_none(),"라이브러리");if let Some(smoke)=&mut self.native_smoke{smoke.capture("library",&response);}if response.clicked(){active=None;}for (i,d) in self.docs.iter().enumerate(){let name=d.name.rsplit('/').next().unwrap_or(&d.name);if ui.selectable_label(active==Some(i),format!("{}{}",if d.dirty(){"● "}else{""},name)).on_hover_text(&d.name).clicked(){active=Some(i);}}});});self.active=active;ui.separator();if let Some(i)=self.active{self.editor_ui(ui,ctx,i);}else{self.catalog_ui(ui,ctx);}});});self.new_ui(ctx);self.add_ui(ctx);self.tick_preview(ctx);

if let Some((name,resolved,baked))=&self.resolved_model{
    let root_value=self.docs.iter().find(|d|d.name==*name).and_then(|doc|match &doc.content{
        Content::Json{value,..}=>Some(value),
        _=>None
    });
    let edit=if resolved.builtin.is_none(){root_value.and_then(|value|element_edit::editable(value,&resolved.elements))}else{None};
    let has_parent=root_value.is_some_and(|value|value.get("parent").is_some());
    let mut texture_source=texture_browser::Source{entries:&self.entries,project:self.project.as_ref(),thumbs:&mut self.thumbs,aliases:&resolved.textures};
    let history=self.docs.iter().find(|d|d.name==*name).map(|d|match &d.content{
        Content::Json{undo,redo,..}=>(d.dirty(),!undo.is_empty(),!redo.is_empty()),_=>(false,false,false)
    }).unwrap_or_default();
    let action=self.preview.show(ctx,name,baked,!blocked,self.live.status(),edit,resolved,has_parent,&mut texture_source,history);
    if let Some(command)=action.edit{
        let name=name.clone();
        let result=(||->Result<()>{
            if self.live.status().is_some()||self.live.root.as_deref()!=Some(name.as_str()){anyhow::bail!("Preview is stale");}
            let doc=self.docs.iter_mut().find(|d|d.name==name).context("Model tab is closed")?;
            let Content::Json{value,undo,redo}=&mut doc.content else{anyhow::bail!("Not a model document");};
            let before=value.clone();
            let changed=match command{
                element_edit::Action::Transform(command)=>{
                    let changed=element_edit::apply(value,&command)?;
                    if changed{
                        if let Some(elements)=value.get("elements").and_then(Value::as_array){
                            self.preview.select_after_refresh(element_edit::ListResult{elements:elements.clone(),selection:Some(command.index)});
                        }
                    }
                    changed
                },
                element_edit::Action::List(command)=>match element_edit::apply_list(value,&command)?{
                    Some(result)=>{self.preview.select_after_refresh(result);true},
                    None=>false,
                },
            };
            if changed{
                undo.push(before);if undo.len()>32{undo.remove(0);}redo.clear();
                self.reference_graph=None;self.live.invalidate();self.state_live.invalidate();self.item_live.invalidate();self.status="모델 요소 수정 완료 · Ctrl+S로 저장".into();
                ctx.request_repaint();
            }
            Ok(())
        })();
        self.report(result);
    }else if let Some(action)=action.document{
        let name=name.clone();
        let result=(||->Result<()>{
            if self.live.status().is_some()||self.live.root.as_deref()!=Some(name.as_str()){anyhow::bail!("Preview is stale");}
            let i=self.docs.iter().position(|d|d.name==name).context("Model tab is closed")?;
            if action==viewport::DocumentAction::Save{return self.save(i);}
            let Content::Json{value,undo,redo}=&mut self.docs[i].content else{anyhow::bail!("Not a model document");};
            let changed=match action{
                viewport::DocumentAction::Undo=>if let Some(old)=undo.pop(){redo.push(std::mem::replace(value,old));true}else{false},
                viewport::DocumentAction::Redo=>if let Some(next)=redo.pop(){undo.push(std::mem::replace(value,next));true}else{false},
                viewport::DocumentAction::Save=>false,
            };
            if changed{
                self.preview.clear_selection();self.reference_graph=None;self.live.invalidate();self.state_live.invalidate();self.item_live.invalidate();
                self.status="모델 편집 기록 갱신".into();ctx.request_repaint();
            }
            Ok(())
        })();
        self.report(result);
    }
}else if self.preview.open{
let mut open=true;egui::Window::new("3D 모델 작업 공간").id(egui::Id::new("model_viewport")).open(&mut open).show(ctx,|ui|{ui.label(self.live.status().unwrap_or("모델 준비 중…"));});self.preview.open=open;}
self.tick_item_preview(ctx);
if self.item_view.open{
    if let Some((plan,mesh))=&self.item_snapshot{
        self.item_view.show_item(ctx,plan,mesh,!blocked,self.item_live.status());
    }else{
        let mut open=true;
        egui::Window::new("아이템 통합 3D 미리보기").id(egui::Id::new("item_composite")).open(&mut open).show(ctx,|ui|{
            ui.strong(self.item_live.source().unwrap_or("아이템"));
            ui.label(self.item_live.status().unwrap_or("미리보기 준비 중…"));
        });self.item_view.open=open;
    }
    if !self.item_view.open{self.clear_item_preview();}
}
self.tick_state_preview(ctx);
if self.state_view.open{
    if let Some((plan,mesh))=&self.state_snapshot{
        self.state_view.show_state(ctx,plan,mesh,!blocked,self.state_live.status());
    }else{
        let mut open=true;
        egui::Window::new("블록 상태 3D 미리보기").id(egui::Id::new("blockstate_composite")).open(&mut open).show(ctx,|ui|{
            ui.strong(self.state_live.source().unwrap_or("블록 상태"));
            ui.label(self.state_live.status().unwrap_or("미리보기 준비 중…"));
            ui.weak("상태 조건 또는 모델을 수정하면 자동으로 다시 시도합니다.");
        });
        self.state_view.open=open;
    }
    if !self.state_view.open{self.clear_state_preview();}
}
if let Some(i)=self.confirm_close{egui::Window::new("저장하지 않은 변경 사항").collapsible(false).show(ctx,|ui|{ui.label("편집한 파일을 저장하시겠습니까?");if matches!(&self.docs[i].content,Content::Pixel(p) if p.has_editable_layers()){ui.weak("저장하면 합성 PNG와 편집용 레이어가 함께 보존됩니다.");}ui.horizontal(|ui|{if ui.button("저장 후 닫기").clicked(){let r=self.save(i);if r.is_ok(){self.close(i);self.confirm_close=None;}self.report(r);}if ui.button("버리고 닫기").clicked(){self.close(i);self.confirm_close=None;}let response=ui.button("취소");if let Some(smoke)=&mut self.native_smoke{smoke.capture("cancel",&response);}if response.clicked(){self.confirm_close=None;}});});}
if let Some(revert_index)=self.confirm_revert{egui::Window::new("수정본 삭제 확인").collapsible(false).show(ctx,|ui|{ui.label("저장된 수정본과 현재 편집 내용을 삭제합니다. 원본 캐시는 변경하지 않습니다. PNG 버전별 레이어 백업은 프로젝트 폴더에 남습니다.");ui.horizontal(|ui|{if ui.button("삭제 / 복원").clicked(){if let Some(p)=self.project.as_ref(){let i=revert_index;let n=self.docs[i].name.clone();let r=p.revert(&n);if r.is_ok(){self.close(i);let r=self.refresh();self.report(r);}else{self.report(r);}}self.confirm_revert=None;}if ui.button("취소").clicked(){self.confirm_revert=None;}});});}
self.import_recovery_ui(ctx);
if self.error.is_some()&&!self.error_visible{diagnostics::event("error","ui_error_dialog");}self.error_visible=self.error.is_some();
if let Some(e)=self.error.clone(){egui::Window::new("오류 / 안내").collapsible(false).default_width(480.0).show(ctx,|ui|{ui.label(e);if ui.button("확인").clicked(){self.error=None;}});}
if !self.active.and_then(|i|self.docs.get(i)).is_some_and(|d|self.event_player.owns(&d.name)){self.event_player.stop();}
for (index,doc) in self.docs.iter_mut().enumerate(){
    if Some(index)!=self.active{if let Content::Sound{preview,..}=&mut doc.content{preview.stop_playback();}}
}
if self.show_diagnostics{
    egui::Window::new("로컬 진단 / 오류 기록").default_width(520.).open(&mut self.show_diagnostics).show(ctx,|ui|self.diagnostic_view.show(ui));
}
if self.show_updates{
    egui::Window::new("Packsmith Studio 업데이트").default_width(520.).open(&mut self.show_updates).show(ctx,|ui|self.update_panel.show(ui,&self.cache,self.project.as_ref().map(|p|p.dir.as_path())));
}
self.sync_settings();self.settings.prefs.observe_window(ctx);self.settings.tick(ctx);if let Some(smoke)=&mut self.native_smoke{smoke.tick(ctx);}
}
fn on_exit(&mut self,gl:Option<&eframe::glow::Context>){self.sync_settings();self.settings.flush();self.event_player.stop();self.state_live.clear();self.item_live.clear();self.live.clear();if let Some(gl)=gl{self.preview.destroy_gpu(gl);self.state_view.destroy_gpu(gl);self.item_view.destroy_gpu(gl);}if let Some(smoke)=&self.native_smoke{smoke.exited();}}
}
