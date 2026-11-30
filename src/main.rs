#![cfg_attr(all(windows,not(debug_assertions)),windows_subsystem="windows")]
mod core;mod catalog;mod forms;mod shader;mod pixel;mod thumbnails;mod groups;mod references;mod model_resolver;mod mesh;mod viewport;mod live_preview;mod depth_preview;mod picking;mod element_edit;mod uv_edit;mod face_edit;mod texture_browser;mod blockstate;mod state_preview;mod variants_edit;mod multipart_edit;mod state_live;mod item_definition;mod generated_item;mod display_edit;mod item_edit;mod item_preview;mod item_live;mod item_tint;mod animation;mod animated_texture;mod animation_edit;mod sound_preview;mod sound_events;mod sound_event_preview;mod hud_preview;mod container_preview;mod gui_scaling;mod gui_workspace;mod gui_live;mod gui_texture_pool;mod gui_compat;mod version_compare;mod atlas_migration;mod json_migration;mod item_schema_migration;mod pack_format_migration;mod migration_preflight;mod migration_sound_audit;mod migration_shader_audit;mod migration_output_diff;mod migration_game_test;mod brand_icon;mod user_settings;mod diagnostics;mod update_check;mod ui_kit;mod shell;
#[cfg(test)] mod perf_bench;
#[cfg(test)] mod project_integration;
#[cfg(test)] mod mojang_live_integration;
mod native_smoke;mod native_editor_smoke;mod native_input_smoke;
mod json_history;
use anyhow::{Result,Context,bail};
use eframe::egui::{self,Color32,RichText,TextureHandle};
use crate::{core::{Project,Vanilla,Version},catalog::{Category,Entry}};
use std::{path::PathBuf,sync::{Arc,atomic::AtomicBool,mpsc},time::{Duration,Instant},io::Cursor};
use serde_json::Value;
use ui_kit::{ACCENT,Action};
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DocumentShortcut { Previous, Next, Close }

fn document_shortcut_pressed(events: &[egui::Event]) -> Option<DocumentShortcut> {
    events.iter().find_map(|event| match event {
        egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. }
            if modifiers.command && !modifiers.shift && !modifiers.alt => match key {
                egui::Key::PageUp => Some(DocumentShortcut::Previous),
                egui::Key::PageDown => Some(DocumentShortcut::Next),
                egui::Key::W => Some(DocumentShortcut::Close),
                _ => None,
            },
        _ => None,
    })
}

// Slot zero is the library, followed by the open document tabs in visual order.
fn adjacent_document(active: Option<usize>, len: usize, forward: bool) -> Option<usize> {
    if len == 0 { return None; }
    let slot = active.filter(|&i| i < len).map_or(0, |i| i + 1);
    let next = if forward {
        if slot == len { 0 } else { slot + 1 }
    } else if slot == 0 { len } else { slot - 1 };
    next.checked_sub(1)
}

#[cfg(test)]
mod save_shortcut_tests{
    use super::*;
    fn key(key:egui::Key,pressed:bool,repeat:bool,modifiers:egui::Modifiers)->egui::Event{
        egui::Event::Key{key,physical_key:None,pressed,repeat,modifiers}
    }
    #[test]
    fn document_chords_require_exact_modifiers_and_nonrepeat_press() {
        let command = egui::Modifiers::COMMAND;
        for (k, expected) in [
            (egui::Key::PageUp, DocumentShortcut::Previous),
            (egui::Key::PageDown, DocumentShortcut::Next),
            (egui::Key::W, DocumentShortcut::Close),
        ] {
            assert_eq!(document_shortcut_pressed(&[key(k,true,false,command)]),Some(expected));
            for event in [
                key(k,false,false,command), key(k,true,true,command),
                key(k,true,false,egui::Modifiers::NONE),
                key(k,true,false,egui::Modifiers{shift:true,..command}),
                key(k,true,false,egui::Modifiers{alt:true,..command}),
            ] { assert_eq!(document_shortcut_pressed(&[event]),None); }
        }
        assert_eq!(document_shortcut_pressed(&[key(egui::Key::S,true,false,command)]),None);
    }

    #[test]
    fn navigation_wraps_through_library_without_invalid_indices() {
        assert_eq!(adjacent_document(None,0,true),None);
        assert_eq!(adjacent_document(None,0,false),None);
        assert_eq!(adjacent_document(None,3,true),Some(0));
        assert_eq!(adjacent_document(Some(0),3,true),Some(1));
        assert_eq!(adjacent_document(Some(2),3,true),None);
        assert_eq!(adjacent_document(None,3,false),Some(2));
        assert_eq!(adjacent_document(Some(0),3,false),None);
        assert_eq!(adjacent_document(Some(2),3,false),Some(1));
        assert_eq!(adjacent_document(Some(99),3,true),Some(0));
        assert_eq!(adjacent_document(Some(0),1,true),None);
    }

    #[test]
    fn document_close_uses_existing_dirty_confirmation() {
        let temp = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            let mut app = App::new(ctx, user_settings::Store::load(temp.path()), temp.path().to_owned());
            app.docs.push(Doc::new("assets/test/lang/en_us.json".into(), br#"{"name":"original"}"#.to_vec()).unwrap());
            app.active = Some(0);
            if let Content::Json { value, .. } = &mut app.docs[0].content {
                value["name"] = serde_json::json!("edited");
            }
            assert!(app.docs[0].dirty());
            app.apply_document_shortcut(DocumentShortcut::Close);
            assert_eq!(app.confirm_close, Some(0));
            assert_eq!(app.docs.len(), 1);
            assert!(app.docs[0].dirty());
            app.confirm_close = None;
            app.active = None;
            app.apply_document_shortcut(DocumentShortcut::Close);
            assert_eq!(app.docs.len(), 1);
        });
    }

    #[test]
    fn closed_model_preview_clears_only_its_own_session(){
        let temp=tempfile::tempdir().unwrap();let ctx=egui::Context::default();
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            let mut app=App::new(ctx,user_settings::Store::load(temp.path()),temp.path().to_owned());
            app.live.select("assets/test/models/block/example.json".into());
            app.preview.open=true;app.state_view.open=true;app.item_view.open=true;
            app.clear_closed_model_preview();assert!(app.live.root.is_some());
            app.preview.open=false;
            app.clear_closed_model_preview();
            assert!(app.live.root.is_none());assert!(app.resolved_model.is_none());
            assert!(app.preview.gpu_release_pending());assert!(app.state_view.open);assert!(app.item_view.open);
            assert!(!app.state_view.gpu_release_pending());assert!(!app.item_view.gpu_release_pending());
        });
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
fn configure(ctx:&egui::Context){ui_kit::apply(ctx);}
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
struct App{native_smoke:Option<native_smoke::Smoke>,settings:user_settings::Store,diagnostic_view:diagnostics::View,show_diagnostics:bool,update_panel:update_check::Panel,show_updates:bool,import_recovery:Option<(PathBuf,core::ImportRecovery)>,error_visible:bool,cache:PathBuf,project:Option<Project>,versions:Vec<Version>,new:NewProject,show_new:bool,pending:Option<Pending>,prepared:Option<Vanilla>,manual_format: (u32,u32),status:String,error:Option<String>,entries:Vec<Entry>,catalog_cache:catalog::BrowserCache,refs:Vec<String>,category:Category,search:String,kind:String,namespace:String,page:usize,grid:bool,thumbs:thumbnails::Thumbnails,groups:Vec<groups::Group>,group_mode:bool,selected_group:Option<groups::Key>,reference_graph:Option<(String,references::Graph)>,resolved_model:Option<(String,model_resolver::Resolved,mesh::Mesh)>,preview:viewport::Preview,state_view:viewport::Preview,state_snapshot:Option<(blockstate::Plan,mesh::Mesh)>,state_live:state_live::Live,item_view:viewport::Preview,item_snapshot:Option<(item_definition::Plan,mesh::Mesh)>,item_live:item_live::Live,animation:animation::Player,timeline:animation_edit::Timeline,event_player:sound_event_preview::Player,hud:hud_preview::Preview,container:container_preview::Preview,gui_scaling:gui_scaling::Preview,gui_workspace:gui_workspace::Workspace,gui_compat:gui_compat::Audit,version_compare:version_compare::Panel,pixel_clipboard:pixel::Clipboard,pixel_palette:pixel::Palette,live:live_preview::Live,docs:Vec<Doc>,active:Option<usize>,recent:Vec<String>,compiler:Option<PathBuf>,confirm_close:Option<usize>,confirm_revert:Option<usize>,show_add:bool,add_type:usize,add_namespace:String,add_id:String,toasts:ui_kit::Toasts,brand:TextureHandle,inspector_open:bool,pixel_inspector_open:bool}
impl App{fn new(ctx:&egui::Context,settings:user_settings::Store,cache:PathBuf)->Self{configure(ctx);let grid=settings.prefs.grid;let group_mode=settings.prefs.group_mode;let new=NewProject{full:settings.prefs.full_assets,show_snapshots:settings.prefs.show_snapshots,..Default::default()};Self{native_smoke:None,settings,diagnostic_view:Default::default(),show_diagnostics:false,update_panel:Default::default(),show_updates:false,import_recovery:None,error_visible:false,cache,project:None,versions:vec![],new,show_new:false,pending:None,prepared:None,manual_format:(0,0),status:"프로젝트를 생성하거나 열어 주세요.".into(),error:None,entries:vec![],catalog_cache:Default::default(),refs:vec![],category:Category::All,search:String::new(),kind:"ALL".into(),namespace:"ALL".into(),page:0,grid,thumbs:thumbnails::Thumbnails::new(ctx.clone()),groups:vec![],group_mode,selected_group:None,reference_graph:None,resolved_model:None,preview:viewport::Preview::default(),state_view:viewport::Preview::default(),state_snapshot:None,state_live:state_live::Live::default(),item_view:viewport::Preview::default(),item_snapshot:None,item_live:item_live::Live::default(),animation:animation::Player::default(),timeline:animation_edit::Timeline::default(),event_player:Default::default(),hud:Default::default(),container:Default::default(),gui_scaling:Default::default(),gui_workspace:Default::default(),gui_compat:Default::default(),version_compare:Default::default(),pixel_clipboard:Default::default(),pixel_palette:Default::default(),live:live_preview::Live::default(),docs:vec![],active:None,recent:vec![],compiler:None,confirm_close:None,confirm_revert:None,show_add:false,add_type:0,add_namespace:"minecraft".into(),add_id:String::new(),toasts:ui_kit::Toasts::new("프로젝트를 생성하거나 열어 주세요."),inspector_open:true,pixel_inspector_open:true,brand:ctx.load_texture("brand",egui::ColorImage::from_rgba_unmultiplied([64,64],&brand_icon::rgba(64)),egui::TextureOptions::LINEAR)}}
fn open_project_path(&mut self,dir:PathBuf)->Result<()>{
    if !self.project_switch_ok(){return Ok(());}
    if let Some(state)=core::inspect_import_recovery(&dir)?{
        self.import_recovery=Some((dir,state));
        return Ok(());
    }
    let project=Project::open(dir,&self.cache)?;
    self.set_project(project)
}
fn sync_settings(&mut self){
    self.settings.prefs.grid=self.grid;self.settings.prefs.group_mode=self.group_mode;self.settings.prefs.full_assets=self.new.full;self.settings.prefs.show_snapshots=self.new.show_snapshots;
}
fn report(&mut self,r:Result<()>) {if let Err(e)=r{diagnostics::event("error","reported_operation_error");self.error=Some(format!("{e:#}"));}}
fn refresh(&mut self)->Result<()>{self.hud.clear();self.container.clear();self.gui_scaling.clear();self.gui_workspace.invalidate();self.gui_compat.clear();self.version_compare.clear();self.animation.clear();self.timeline.clear();self.entries=if let Some(p)=&self.project{catalog::build(p)?}else{vec![]};self.refs=self.entries.iter().filter_map(|e|{let mut p=e.name.splitn(3,'/');if p.next()? !="assets"{return None;}let ns=p.next()?;let tail=p.next()?;let tail=tail.strip_prefix("textures/").or_else(||tail.strip_prefix("models/"))?;Some(format!("{ns}:{}",tail.rsplit_once('.')?.0))}).collect();self.refs.sort();self.refs.dedup();self.reference_graph=None;self.live.invalidate();self.state_live.invalidate();self.item_live.invalidate();self.groups=groups::build(&self.entries);self.catalog_cache.rebuild(&self.entries);self.thumbs.reset();Ok(())}
fn any_dirty(&self)->bool{self.docs.iter().any(Doc::dirty)||self.gui_workspace.dirty()}
fn project_switch_ok(&mut self)->bool{if self.any_dirty(){self.error=Some("저장하지 않은 편집 탭 또는 GUI 작업 공간이 있습니다. 저장하거나 변경을 취소한 뒤 다시 시도하세요.".into());false}else{true}}
fn set_project(&mut self,p:Project)->Result<()>{self.status=format!("프로젝트 열림 · {} / {}",p.meta.name,p.meta.version);self.clear_preview();self.event_player.stop();self.gui_workspace=Default::default();self.version_compare=Default::default();self.hud=Default::default();self.container=Default::default();self.project=Some(p);self.docs.clear();self.active=None;self.page=0;self.category=Category::All;self.search.clear();self.kind="ALL".into();self.namespace="ALL".into();self.recent.clear();self.selected_group=None;self.refresh()?;if let Some(p)=&self.project{self.settings.prefs.remember(&p.dir);}diagnostics::event("operation_ok","project_opened");Ok(())}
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
fn apply_document_shortcut(&mut self, command: DocumentShortcut) {
    match command {
        DocumentShortcut::Previous => self.active = adjacent_document(self.active, self.docs.len(), false),
        DocumentShortcut::Next => self.active = adjacent_document(self.active, self.docs.len(), true),
        DocumentShortcut::Close => {
            if let Some(i) = self.active.filter(|&i| i < self.docs.len()) {
                self.request_close(i);
            }
        }
    }
}
fn request_close(&mut self,i:usize){if self.docs.get(i).is_some_and(Doc::dirty){self.confirm_close=Some(i);}else{self.close(i);}}
fn close(&mut self,i:usize){if i>=self.docs.len(){return;}let removed=self.docs.remove(i);if self.event_player.owns(&removed.name){self.event_player.stop();}if removed.name.ends_with(".png")||removed.name.ends_with(".png.mcmeta"){self.animation.clear();self.timeline.clear();self.gui_scaling.clear();}if self.item_live.source()==Some(removed.name.as_str()){self.clear_item_preview();}else if model_resolver::supported(&removed.name)||removed.name.ends_with(".png")||removed.name.ends_with(".png.mcmeta"){self.item_live.invalidate();}if self.state_live.source()==Some(removed.name.as_str()){self.clear_state_preview();}else if model_resolver::supported(&removed.name)||removed.name.ends_with(".png")||removed.name.ends_with(".png.mcmeta"){self.state_live.invalidate();}if self.live.root.as_deref()==Some(removed.name.as_str()){self.clear_model_preview();}else if model_resolver::supported(&removed.name)||removed.name.ends_with(".png")||removed.name.ends_with(".png.mcmeta"){self.live.invalidate();}self.active=match self.active{Some(a)if a==i=>if self.docs.is_empty(){None}else{Some(i.min(self.docs.len()-1))},Some(a)if a>i=>Some(a-1),x=>x};}
fn thumb(&mut self,_ctx:&egui::Context,e:&Entry)->Option<TextureHandle>{if e.kind!="PNG"{return None;}if let Some(t)=self.thumbs.cached(&e.name){return t;}if let Some(path)=self.project.as_ref().and_then(|p|p.local(&e.name)){self.thumbs.request(&e.name,path);}None}


fn reference_ui(&self, ui: &mut egui::Ui, _index: usize, name: &str, value: &Value,
    go: &mut Option<String>, request: &mut Option<(String, Value)>) {
    crate::ui_kit::section(ui,"JSON 참조 리소스","🔗","JSON 참조 리소스",false,|ui|{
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
fn clear_model_preview(&mut self){self.live.clear();self.preview.clear();self.resolved_model=None;}
fn clear_closed_model_preview(&mut self){
    if !self.preview.open&&self.live.root.is_some(){self.clear_model_preview();}
}
fn clear_preview(&mut self){self.pixel_clipboard.clear();self.pixel_palette.clear();self.animation.clear();self.timeline.clear();self.clear_model_preview();self.clear_state_preview();self.clear_item_preview();}
fn request_preview(&mut self,name:String){
    if self.live.root.as_deref()!=Some(name.as_str()){
        self.preview.clear();self.resolved_model=None;
    }
    self.live.select(name);self.preview.open=true;
}
fn preview_start_allowed(&self,source:Option<&str>,open:bool)->bool{
    let active=self.active.and_then(|i|self.docs.get(i)).map(|d|d.name.as_str());
    live_preview::can_start(active,source,open,self.live.is_running()||self.state_live.is_running()||self.item_live.is_running())
}
fn preview_inputs(&self,skip:Option<&str>)->live_preview::Inputs{
    let mut inputs=live_preview::Inputs::default();
    for doc in &self.docs{
        if skip==Some(doc.name.as_str())||!doc.dirty(){continue;}
        match &doc.content{
            Content::Json{value,..} if model_resolver::supported(&doc.name)||doc.name.ends_with(".png.mcmeta")=>inputs.add_model(&doc.name,value),
            Content::Pixel(pixel)=>inputs.add_texture(&doc.name,&pixel.image),
            _=>{}
        }
    }
    inputs
}
fn tick_state_preview(&mut self,ctx:&egui::Context){
    let was_running=self.state_live.is_running();
    if let Some(result)=self.state_live.poll(){
        match result{
            Ok(output)=>{self.state_view.replace(output.prepared);self.state_snapshot=Some((output.plan,output.mesh));},
            Err(error)=>self.state_live.error=Some(error),
        }
    }
    // Wake an earlier tick in the next frame even after a stale result
    // was discarded by the generation gate.
    if was_running&&!self.state_live.is_running(){ctx.request_repaint();}
    if !self.preview_start_allowed(self.state_live.source(),self.state_view.open)||self.pending.is_some()||self.import_recovery.is_some()||self.confirm_close.is_some()||self.confirm_revert.is_some()||self.show_new||self.show_add||self.error.is_some(){return;}
    if !self.state_live.ready(ctx){return;}
    let Some(selection)=self.state_live.selection.clone()else{return;};
    let Some(project)=self.project.clone()else{return;};
    let Some(value)=self.docs.iter().find(|d|d.name==selection.source).and_then(|d|match &d.content{Content::Json{value,..}=>Some(value),_=>None})else{
        self.clear_state_preview();return;
    };
    if !live_preview::root_allowed(value){self.state_live.fail("Blockstate exceeds 2 MiB preview limit".into());return;}
    let inputs=self.preview_inputs(None);
    self.state_live.start(ctx,project,selection,value.clone(),inputs);
}
fn tick_item_preview(&mut self,ctx:&egui::Context){
    let was_running=self.item_live.is_running();
    if let Some(result)=self.item_live.poll(){
        match result{
            Ok(output)=>{self.item_view.replace(output.prepared);self.item_snapshot=Some((output.plan,output.mesh));},
            Err(error)=>self.item_live.error=Some(error),
        }
    }
    // Wake an earlier tick in the next frame even after a stale result
    // was discarded by the generation gate.
    if was_running&&!self.item_live.is_running(){ctx.request_repaint();}
    if !self.preview_start_allowed(self.item_live.source(),self.item_view.open)||self.pending.is_some()||self.import_recovery.is_some()||self.confirm_close.is_some()||self.confirm_revert.is_some()||self.show_new||self.show_add||self.error.is_some(){return;}
    if !self.item_live.ready(ctx){return;}
    let Some(selection)=self.item_live.selection.clone()else{return;};
    let Some(project)=self.project.clone()else{return;};
    let Some(value)=self.docs.iter().find(|d|d.name==selection.source).and_then(|d|match &d.content{Content::Json{value,..}=>Some(value),_=>None})else{
        self.clear_item_preview();return;
    };
    if !live_preview::root_allowed(value){self.item_live.fail("Item definition exceeds 2 MiB preview limit".into());return;}
    let inputs=self.preview_inputs(None);
    self.item_live.start(ctx,project,selection,value.clone(),inputs);
}
fn tick_preview(&mut self,ctx:&egui::Context){
    let was_running=self.live.is_running();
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
    // Wake an earlier tick in the next frame even after a stale result
    // was discarded by the generation gate.
    if was_running&&!self.live.is_running(){ctx.request_repaint();}
    if !self.preview_start_allowed(self.live.root.as_deref(),self.preview.open)||self.pending.is_some()||self.import_recovery.is_some()||self.confirm_close.is_some()||self.confirm_revert.is_some()||self.show_new||self.show_add||self.error.is_some(){return;}
    if !self.live.ready(ctx){return;}
    let Some(root)=self.live.root.clone()else{return;};
    let Some(project)=self.project.clone()else{return;};
    let Some(value)=self.docs.iter().find(|d|d.name==root).and_then(|d|match &d.content{Content::Json{value,..}=>Some(value),_=>None})else{
        self.clear_model_preview();return;
    };
    if !live_preview::root_allowed(value){self.live.fail("Model exceeds 2 MiB preview limit".into());return;}
    let inputs=self.preview_inputs(Some(&root));
    self.live.start(ctx,project,root,value.clone(),inputs);
}

fn model_ui(&mut self, ui:&mut egui::Ui, name:&str, go:&mut Option<String>, request:&mut Option<String>){
    crate::ui_kit::section(ui,"모델 상속 / 최종 텍스처","🔷","모델 상속 / 최종 텍스처",false,|ui|{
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

fn editor_ui(&mut self,ui:&mut egui::Ui,ctx:&egui::Context,i:usize){let n=self.docs[i].name.clone();self.editor_header(ui,i);let mut save=false;let mut save_pair=false;let mut structural_request=None;let mut pbr_created=false;let mut close=false;let mut go=None;let mut compile_req=None;let mut graph_req=None;let mut model_req=None;let mut state_model_req=None;let mut state_preview_req=None;let mut item_preview_req=None;let mut create_animation=None;let mut create_gui=None;let mut choose_compiler=false;let mut replace=false;let mut changed=false;let is_json=matches!(&self.docs[i].content,Content::Json{..});let is_pixel=matches!(&self.docs[i].content,Content::Pixel(_));ui_kit::toolbar_frame().show(ui,|ui|{ui.horizontal_wrapped(|ui|{save=ui.add(Action::primary("저장").icon("💾")).on_hover_text("Ctrl+S").clicked();
    let companion=if n.ends_with(".png"){Some(format!("{n}.mcmeta"))}else if n.ends_with(".png.mcmeta"){n.strip_suffix(".mcmeta").map(str::to_owned)}else{None};
    if companion.as_ref().is_some_and(|name|self.docs.iter().any(|d|&d.name==name)){
        save_pair=ui.add(Action::secondary("PNG + mcmeta 함께 저장").icon("🎞")).on_hover_text("두 탭을 검증하고 복구 저널을 사용해 저장").clicked();
    }
    let response=ui.add(Action::ghost("탭 닫기").icon("✖"));if let Some(smoke)=&mut self.native_smoke{smoke.capture("close",&response);}close=response.clicked();if ui.add_enabled(!matches!(&self.docs[i].content,Content::Sound{preview,..} if preview.draft_dirty()),Action::secondary("외부 파일로 교체").icon("⬇")).clicked(){replace=true;}if ui.add(Action::danger("원본 복원 / 수정본 삭제").icon("⟲")).clicked(){self.confirm_revert=Some(i);}if is_json{let response=ui.toggle_value(&mut self.inspector_open,"◐ 인스펙터").on_hover_text("참조 · 관련 리소스 · 모델 분석 패널");if let Some(smoke)=&mut self.native_smoke{smoke.capture("json-inspector",&response);}}else if is_pixel{let response=ui.toggle_value(&mut self.pixel_inspector_open,"◐ 픽셀 도구").on_hover_text("레이어 · 선택 · 팔레트 · 필터 패널 표시 또는 숨기기");if let Some(smoke)=&mut self.native_smoke{smoke.capture("pixel-inspector",&response);}}});});ui.add_space(4.0);
if replace{if let Some(path)=rfd::FileDialog::new().pick_file(){let r=(||->Result<()>{let bytes=std::fs::read(path)?;let mut d=Doc::new(n.clone(),bytes)?;d.saved=self.docs[i].saved.clone();d.saved_pixel=self.docs[i].saved_pixel.clone();d.saved_json=self.docs[i].saved_json.clone();if let Content::Pixel(pixel)=&mut d.content{pixel.mark_replaced();}self.docs[i]=d;changed=true;Ok(())})();self.report(r);}}
let related_names:Vec<String>=self.entries.iter().find(|e|e.name==n).map(|e|self.entries.iter().filter(|x|x.namespace==e.namespace&&x.name!=n&&(x.group==e.group||x.group.starts_with(&format!("{}_",e.group))||e.group.starts_with(&format!("{}_",x.group)))).take(24).map(|r|r.name.clone()).collect()).unwrap_or_default();
if is_json{
    let (min,default,max)=ui_kit::inspector_widths(ui.available_width(),360.,620.);
    egui::SidePanel::right(egui::Id::new(("inspector",&n))).resizable(true).default_width(default).min_width(min).max_width(max).frame(ui_kit::inspector_frame()).show_animated_inside(ui,self.inspector_open,|ui|{
        egui::ScrollArea::vertical().id_salt((&n,"inspector")).auto_shrink([false,false]).show(ui,|ui|{
            ui_kit::section_label(ui,"인스펙터");
            if !related_names.is_empty(){ui_kit::section(ui,"related","🔗",&format!("관련 리소스 · {}",related_names.len()),true,|ui|{if let Some(name)=ui_kit::resource_chips(ui,"related_chips",&related_names,8){go=Some(name);}});}
if let Content::Json{value,..}=&self.docs[i].content { if references::supported(&n) { self.reference_ui(ui,i,&n,value,&mut go,&mut graph_req); } }
if blockstate::supported(&n){if let Content::Json{value,..}=&self.docs[i].content{if let Some(p)=&self.project{blockstate::show(ui,&p.dir,&n,value,&self.entries,&mut go,&mut state_model_req,&mut state_preview_req);}}}
if item_definition::supported(&n){if let (Some(p),Content::Json{value,..})=(&self.project,&self.docs[i].content){item_definition::show(ui,&p.dir,&n,value,&self.entries,&mut go,&mut state_model_req,&mut item_preview_req);}}
if model_resolver::supported(&n)&&matches!(&self.docs[i].content,Content::Json{..}){self.model_ui(ui,&n,&mut go,&mut model_req);}

        });
    });
}else if !related_names.is_empty(){ui_kit::section(ui,("related_inline",&n),"🔗",&format!("관련 리소스 · {}",related_names.len()),false,|ui|{if let Some(name)=ui_kit::resource_chips(ui,"related_chips",&related_names,10){go=Some(name);}});}
egui::CentralPanel::default().frame(egui::Frame::NONE).show_inside(ui,|ui|{let p=self.project.as_ref().unwrap();
if n=="pack.mcmeta"{
    if let Content::Json{value,..}=&self.docs[i].content{
        let (notice,color)=pack_format_migration::support_notice(value,p.vanilla.ready.format);
        ui_kit::toolbar_frame().show(ui,|ui|{
            ui.weak(format!("현재 프로젝트: {} · 편집 중인 메타데이터 기준",p.meta.version));
            ui.colored_label(color,notice);
        });
    }
}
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
Content::Json{value,undo,redo}=>{ui_kit::toolbar_frame().show(ui,|ui|{ui.horizontal_wrapped(|ui|{ui.label(RichText::new("✏  속성 편집기").strong().color(ACCENT));ui_kit::divider(ui);if ui.add_enabled(!undo.is_empty(),Action::ghost("실행 취소").icon("⟲").small()).clicked(){if let Some(v)=undo.pop(){json_history::push(redo,std::mem::replace(value,v));changed=true;}}if ui.add_enabled(!redo.is_empty(),Action::ghost("다시 실행").icon("⟳").small()).clicked(){if let Some(v)=redo.pop(){json_history::push(undo,std::mem::replace(value,v));changed=true;}}});});if changed&&sound_events::supported(&n){self.event_player.stop();}let before=value.clone();egui::ScrollArea::vertical().id_salt((&n,"form")).show(ui,|ui|{ui.push_id(&n,|ui|{if blockstate::supported(&n){if value.get("multipart").is_none(){variants_edit::show(ui,&n,value,&self.entries);}if value.get("variants").is_none(){multipart_edit::show(ui,&p.dir,&n,value,&self.entries);}ui_kit::section(ui,"all_json","{ }","전체 JSON 속성",false,|ui|{forms::edit(ui,value,&self.refs,0);});}else if sound_events::supported(&n){let mut event_selection=None;sound_events::show(ui,&n,value,&self.entries,&mut go,&mut event_selection);ui_kit::section(ui,"all_json","{ }","전체 JSON 속성",false,|ui|{forms::edit(ui,value,&self.refs,0);});if let Some(key)=event_selection{self.event_player.show(ui,p,&n,&key,value);}else{self.event_player.stop();}}else if n.ends_with(".png.mcmeta"){if gui_scaling::supported(&n){self.gui_scaling.show(ui,&n,value,source_image);}if !gui_scaling::supported(&n)||value.get("animation").is_some(){self.timeline.show(ui,p,&n,value,source_image);}ui_kit::section(ui,"all_json","{ }","전체 JSON 속성",false,|ui|{forms::edit(ui,value,&self.refs,0);});}else if item_definition::supported(&n){item_edit::show(ui,&p.dir,&n,value,&self.entries);ui_kit::section(ui,"all_json","{ }","전체 JSON 속성",false,|ui|{forms::edit(ui,value,&self.refs,0);});}else{if model_resolver::supported(&n){let resolved=self.resolved_model.as_ref().filter(|(name,_,_)|name==&n&&self.live.status().is_none()).map(|(_,r,_)|r);display_edit::show(ui,&p.dir,&n,value,resolved);}forms::edit(ui,value,&self.refs,0);}});});if *value!=before{if sound_events::supported(&n){self.event_player.stop();}changed=true;json_history::push(undo,before);redo.clear();}},
Content::Pixel(pixel)=>{
    let meta_name=format!("{n}.mcmeta");
    let companion=earlier.iter().chain(later.iter()).find(|d|d.name==meta_name);
    let meta=companion.and_then(|d|match &d.content{Content::Json{value,..}=>Some(value),_=>None});
    let has_meta=companion.is_some()||self.entries.iter().any(|e|e.name==meta_name);
    if self.pixel_inspector_open {
    let (min,default,max)=ui_kit::inspector_widths(ui.available_width(),330.,560.);
    egui::SidePanel::right(egui::Id::new(("pixel_side",&n))).resizable(true).default_width(default).min_width(min).max_width(max).frame(ui_kit::inspector_frame()).show_inside(ui,|ui|{
        egui::ScrollArea::vertical().id_salt((&n,"pixel_side")).auto_shrink([false,false]).show(ui,|ui|{
            ui_kit::section_label(ui,"픽셀 도구");
            if meta.is_some()||self.entries.iter().any(|e|e.name==meta_name){
                changed|=pixel.sheet_ui(ui,p,&n,meta);
                structural_request=pixel.structural_ui(ui,&p.dir,&n,meta,png_clean&&!changed&&companion.is_some_and(|d|!d.dirty()));
            }
            pixel.gui_atlas_ui(ui,&n);
            changed|=pixel.panels_ui(ui,&mut self.pixel_clipboard,&mut self.pixel_palette,p);
            let saved=if png_clean&&!changed&&structural_request.is_none()&&!replace{Some(doc.saved.as_slice())}else{None};
            let open_names:Vec<&str>=earlier.iter().chain(later.iter()).map(|d|d.name.as_str()).collect();
            pbr_created=pixel.pbr_ui(ui,p,&n,saved,&open_names,meta,has_meta);
        });
    });
    }
    changed|=pixel.toolbar_ui(ui);
    ui.add_space(4.0);
    changed|=pixel.canvas_ui(ui,&mut self.pixel_clipboard,&mut self.pixel_palette);
},
Content::Sound{bytes,preview}=>{
    egui::ScrollArea::vertical().id_salt((&n,"sound_editor")).auto_shrink([false,false]).show(ui,|ui|{
    preview.show(ui,bytes,p,&n);
    if ui.button("현재 저장된/교체된 OGG 내보내기 (PCM 초안 제외)").clicked(){if let Some(path)=rfd::FileDialog::new().set_file_name(n.rsplit('/').next().unwrap_or("sound.ogg")).save_file(){if let Err(e)=core::atomic(&path,bytes){self.error=Some(e.to_string());}}}
    });
},
Content::Binary(b)=>{ui.label(format!("{} bytes",b.len()));ui.weak("이 리소스는 파일 교체 및 내보내기를 지원합니다.");if ui.button("원본/현재 파일 내보내기").clicked(){if let Some(path)=rfd::FileDialog::new().set_file_name(n.rsplit('/').next().unwrap_or("resource")).save_file(){if let Err(e)=core::atomic(&path,b){self.error=Some(e.to_string());}}}},
Content::Shader{code,diagnostics,last_check,check_dirty,completion,compiled}=>{
let diag_id=egui::Id::new((&n,"shader_diagnostics_visible"));
let mut diag_visible=ctx.data(|data|data.get_temp::<bool>(diag_id)).unwrap_or(true);
ui_kit::toolbar_frame().show(ui,|ui|{ui.horizontal_wrapped(|ui|{ui_kit::pill(ui,"✨ GLSL WORKBENCH",ui_kit::INFO);ui_kit::divider(ui);if ui.add(egui::Button::new("자동완성").selected(*completion)).on_hover_text("Ctrl+Space").clicked(){*completion=!*completion;}if ui.add(Action::ghost("기본 검사").icon("✔").small()).clicked(){*diagnostics=shader::analyze(p,&n,code);*compiled=false;*check_dirty=false;}if ui.add(Action::ghost(if self.compiler.is_some(){"컴파일러 변경"}else{"컴파일러 지정"}).icon("🔧").small()).on_hover_text(self.compiler.as_ref().map(|c|c.display().to_string()).unwrap_or_else(||"glslangValidator.exe / glslang.exe".into())).clicked(){choose_compiler=true;}if ui.add_enabled(self.compiler.is_some()&&self.pending.is_none(),Action::primary("컴파일 검사").icon("▶").small()).on_hover_text("F5").clicked()||(self.compiler.is_some()&&self.pending.is_none()&&ctx.input(|i|i.key_pressed(egui::Key::F5))){compile_req=Some((n.clone(),code.clone()));}let response=ui.toggle_value(&mut diag_visible,"◐ 진단 목록");if response.changed(){ctx.data_mut(|data|data.insert_temp(diag_id,diag_visible));}if !*check_dirty&&!diagnostics.is_empty(){if let Some(smoke)=&mut self.native_smoke{smoke.capture("shader-diagnostics",&response);}}});});if ctx.input(|i|i.modifiers.ctrl&&i.key_pressed(egui::Key::Space)){*completion=!*completion;}let mut output=None;let (code_height,diag_height)=ui_kit::shader_panel_heights(ui.available_height(),diag_visible);egui::Frame::new().fill(ui_kit::CANVAS).stroke(egui::Stroke::new(1.0_f32,ui_kit::BORDER)).corner_radius(10).inner_margin(6).show(ui,|ui|{egui::ScrollArea::vertical().id_salt((&n,"shader")).max_height(code_height).show(ui,|ui|{let mut layouter=|ui:&egui::Ui,buf:&str,width:f32|ui.fonts(|f|f.layout_job(shader::layout(buf,width)));let o=egui::TextEdit::multiline(code).id(egui::Id::new((&n,"code"))).code_editor().frame(false).desired_width(f32::INFINITY).desired_rows(16).layouter(&mut layouter).show(ui);output=Some(o);});});if let Some(mut o)=output{if let Some(smoke)=&mut self.native_smoke{smoke.capture("shader-text",&o.response);}if o.response.changed(){*last_check=Instant::now();*check_dirty=true;*compiled=false;*completion=true;}let cursor=o.cursor_range.map(|c|c.primary.ccursor.index).unwrap_or_else(||code.chars().count());let byte=code.char_indices().nth(cursor).map(|(i,_)|i).unwrap_or(code.len());let left=code[..byte].rfind(|c:char|!(c.is_ascii_alphanumeric()||c=='_')).map(|i|i+code[i..].chars().next().unwrap().len_utf8()).unwrap_or(0);let prefix=code[left..byte].to_owned();let line=code[..byte].bytes().filter(|b|*b==b'\n').count()+1;ui.horizontal(|ui|{ui_kit::pill(ui,&format!("Ln {line}"),ui_kit::MUTED);ui_kit::pill(ui,"GLSL",ui_kit::INFO);});if *completion&&!prefix.is_empty(){let choices=shader::suggestions(p,&n,code,&prefix);if !choices.is_empty(){let mut selected=None;ui.group(|ui|{ui.horizontal_wrapped(|ui|{ui.weak("완성 후보");for candidate in choices.iter().take(12){if ui.small_button(candidate).clicked(){selected=Some(candidate.clone());}}});});if let Some(s)=selected{let right=code[byte..].find(|c:char|!(c.is_ascii_alphanumeric()||c=='_')).map(|i|byte+i).unwrap_or(code.len());code.replace_range(left..right,&s);let index=code[..left+s.len()].chars().count();o.state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(index))));o.state.store(ctx,o.response.id);o.response.request_focus();*completion=false;*last_check=Instant::now();*check_dirty=true;*compiled=false;}}}}
if *check_dirty{if last_check.elapsed()>=Duration::from_millis(350){*diagnostics=shader::analyze(p,&n,code);*check_dirty=false;}else{ctx.request_repaint_after(Duration::from_millis(100));}}ui.add_space(4.0);ui.horizontal_wrapped(|ui|{ui.label(RichText::new(if *compiled{"컴파일러 검사"}else{"기본 구문 검사 (컴파일 검증 아님)"}).strong().color(ui_kit::TEXT));if diagnostics.is_empty(){ui_kit::pill(ui,"✔ 문제 없음",ACCENT);}else{ui_kit::pill(ui,&format!("{}개 진단",diagnostics.len()),ui_kit::DANGER);}});if diag_visible{egui::ScrollArea::vertical().id_salt((&n,"diag")).max_height(diag_height).show(ui,|ui|{for d in diagnostics.iter(){if ui.add(egui::Button::new(RichText::new(format!("✖  {}:{}  {}",d.file.rsplit('/').next().unwrap_or(&d.file),d.line,d.message)).color(ui_kit::DANGER)).frame(false)).on_hover_cursor(egui::CursorIcon::PointingHand).clicked(){if d.file!=n{go=Some(d.file.clone());}else{let id=egui::Id::new((&n,"code"));if let Some(mut state)=egui::TextEdit::load_state(ctx,id){let offset=code.split_inclusive('\n').take(d.line.saturating_sub(1)).map(|x|x.chars().count()).sum();state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(offset))));state.store(ctx,id);ctx.memory_mut(|m|m.request_focus(id));}}}}});}if self.compiler.is_none(){ui.weak("정밀 검사는 glslangValidator.exe / glslang.exe를 연결하세요.");}}
}
});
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
impl eframe::App for App{fn update(&mut self,ctx:&egui::Context,frame:&mut eframe::Frame){
if let Some(gl)=frame.gl(){self.preview.collect_retired_gpu(gl);self.state_view.collect_retired_gpu(gl);self.item_view.collect_retired_gpu(gl);}
self.poll();self.thumbs.poll(ctx);if let Some(mut smoke)=self.native_smoke.take(){smoke.drive(self,ctx);self.native_smoke=Some(smoke);}self.update_panel.tick(ctx,self.settings.prefs.auto_check_updates);let busy=self.pending.is_some();let editor_blocked=busy||self.import_recovery.is_some()||self.confirm_close.is_some()||self.confirm_revert.is_some()||self.error.is_some()||self.show_new||self.show_add;let blocked=self.native_smoke.as_ref().is_some_and(|smoke|!smoke.idle_active())||editor_blocked;let editor_enabled=!blocked||(!editor_blocked&&self.native_smoke.as_ref().is_some_and(native_smoke::Smoke::input_active));if busy{ctx.request_repaint_after(Duration::from_millis(16));}if ctx.input(|i|i.viewport().close_requested())&&self.any_dirty(){ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);self.error=Some("저장하지 않은 탭 또는 GUI 작업 공간이 있습니다. 저장하거나 변경을 취소한 뒤 종료하세요.".into());}if editor_enabled&&self.project.is_some()&&ctx.input(|i|save_all_shortcut_pressed(&i.events)){let r=self.save_all();self.report(r);}else if editor_enabled&&ctx.input(|i|save_shortcut_pressed(&i.events)){if let Some(i)=self.active{let r=self.save(i);self.report(r);}}
// Dispatch once, using the existing editor/busy/modal gate. Save chords
// retain priority; a close request must block the editor in this same frame.
if editor_enabled && self.project.is_some() && self.error.is_none()
    && !ctx.input(|i| save_all_shortcut_pressed(&i.events) || save_shortcut_pressed(&i.events))
{
    let command = ctx.input_mut(|i| {
        let command = document_shortcut_pressed(&i.events);
        if command.is_some() {
            i.events.retain(|event| document_shortcut_pressed(std::slice::from_ref(event)).is_none());
        }
        command
    });
    if let Some(command) = command {
        self.apply_document_shortcut(command);
        ctx.request_repaint();
    }
}
let editor_enabled = editor_enabled && self.confirm_close.is_none() && self.error.is_none();
let blocked = blocked || self.confirm_close.is_some() || self.error.is_some();
self.header_ui(ctx,blocked);
self.status_ui(ctx);
self.sidebar_ui(ctx,blocked);
self.central_ui(ctx,editor_enabled);self.new_ui(ctx);self.add_ui(ctx);self.tick_preview(ctx);
// Floating 3D windows belong to one document; show them only while that tab is active.
let active_name=self.active.and_then(|i|self.docs.get(i)).map(|d|d.name.clone());

if let Some((name,resolved,baked))=self.resolved_model.as_ref().filter(|(n,_,_)|active_name.as_deref()==Some(n.as_str())){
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
                json_history::push(undo,before);redo.clear();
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
                viewport::DocumentAction::Undo=>if let Some(old)=undo.pop(){json_history::push(redo,std::mem::replace(value,old));true}else{false},
                viewport::DocumentAction::Redo=>if let Some(next)=redo.pop(){json_history::push(undo,std::mem::replace(value,next));true}else{false},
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
}else if self.preview.open&&self.resolved_model.is_none()&&active_name.is_some()&&active_name.as_deref()==self.live.root.as_deref(){
let mut open=true;egui::Window::new("3D 모델 작업 공간").id(egui::Id::new("model_viewport")).open(&mut open).show(ctx,|ui|{ui.label(self.live.status().unwrap_or("모델 준비 중…"));});self.preview.open=open;}
self.clear_closed_model_preview();
self.tick_item_preview(ctx);
if self.item_view.open&&active_name.is_some()&&active_name.as_deref()==self.item_live.source(){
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
if self.state_view.open&&active_name.is_some()&&active_name.as_deref()==self.state_live.source(){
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
if self.error.is_some()&&!self.error_visible{diagnostics::event("error","ui_error_dialog");}self.error_visible=self.error.is_some();
self.dialogs_ui(ctx);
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
self.toasts.observe_status(&self.status);self.toasts.show(ctx);
// Clears can occur after this frame's GL callbacks have been queued.
// Schedule one more frame to collect retired resources even if no 3D window is visible.
if frame.gl().is_some()&&(self.preview.gpu_release_pending()||self.state_view.gpu_release_pending()||self.item_view.gpu_release_pending()){ctx.request_repaint();}
self.sync_settings();self.settings.prefs.observe_window(ctx);self.settings.tick(ctx);if let Some(smoke)=&mut self.native_smoke{smoke.tick(ctx);}
}
fn on_exit(&mut self,gl:Option<&eframe::glow::Context>){self.sync_settings();self.settings.flush();self.event_player.stop();self.state_live.clear();self.item_live.clear();self.live.clear();if let Some(gl)=gl{self.preview.destroy_gpu(gl);self.state_view.destroy_gpu(gl);self.item_view.destroy_gpu(gl);}if let Some(smoke)=&self.native_smoke{smoke.exited();}}
}
