//! Drive real App commands across native update passes using generated assets.
//! This is command-level GUI integration, not mouse/keyboard automation.
use super::{App,Content};
use crate::core::{Project,Vanilla};
use anyhow::{ensure,Context,Result};
use eframe::egui;
use serde_json::{json,Value};
use std::sync::atomic::AtomicBool;
const LANG:&str="assets/smoke/lang/en_us.json";
const SHADER:&str="assets/smoke/shaders/core/test.fsh";
const ORIGINAL:&[u8]=br#"{"block.smoke.test":"Original"}"#;
const EDITED:&str="Saved by native workflow";
const MODEL:&str="assets/smoke/models/block/native_preview.json";
const TEXTURE:&str="assets/smoke/textures/block/native_preview.png";
const OTHER_ONLY:&str="assets/smoke/lang/other_project.json";
pub(crate) const STEPS:u32=37;
fn write_model_fixture(p:&Project,other:bool)->Result<()>{
    let width=if other{8}else{16};
    let model=json!({"textures":{"all":"smoke:block/native_preview"},
        "elements":[{"from":[0,0,0],"to":[width,16,16],"faces":{
            "south":{"texture":"#all"},"east":{"texture":"#all"},"up":{"texture":"#all"}
        }}]});
    p.save(MODEL,&serde_json::to_vec(&model)?)?;
    let mut png=std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(width,16,|x,y|
        if other{image::Rgba([190,20+x as u8*9,30+y as u8*8,255])}
        else{image::Rgba([40+x as u8*9,55+y as u8*8,120,255])}
    )).write_to(&mut png,image::ImageFormat::Png)?;
    p.save(TEXTURE,&png.into_inner())?;
    Ok(())
}
fn preview_drawn(app:&App,expected_width:f32)->Result<bool>{
    ensure!(app.preview.open&&app.live.root.as_deref()==Some(MODEL),"Expected open model preview");
    if let Some(error)=&app.live.error{anyhow::bail!("Model preview worker failed: {error}");}
    if let Some(error)=app.preview.gpu_error(){anyhow::bail!("Model depth renderer failed: {error}");}
    let Some((name,_,mesh))=&app.resolved_model else{return Ok(false);};
    ensure!(name==MODEL&&mesh.complete&&!mesh.surfaces.is_empty(),"Unexpected project model mesh");
    ensure!(mesh.bounds==Some(([0.;3],[expected_width,1.,1.])),"Wrong project model bounds: {:?}",mesh.bounds);
    if !app.preview.gpu_has_vertices(){return Ok(false);}
    ensure!(app.live.status().is_none()&&!app.preview.gpu_release_pending(),"Preview still pending after draw");
    let size=app.preview.texture_size(TEXTURE);
    ensure!(size==Some([(expected_width*16.)as usize,16]),"Wrong project preview texture dimensions: {size:?}");
    Ok(true)
}
fn retired(app:&App)->Result<()>{
    ensure!(!app.preview.open&&app.live.root.is_none()&&app.resolved_model.is_none(),"Old model session retained");
    ensure!(!app.preview.gpu_release_pending()&&!app.preview.gpu_allocated(),"Old model GPU state retained");
    ensure!(!app.state_view.open&&app.state_live.source().is_none()&&app.state_snapshot.is_none(),"Old blockstate session retained");
    ensure!(!app.item_view.open&&app.item_live.source().is_none()&&app.item_snapshot.is_none(),"Old item session retained");
    ensure!(app.preview.texture_size(TEXTURE).is_none(),"Old model texture retained");
    Ok(())
}
#[derive(Default)]
pub(crate) struct Workflow{stage:u32}
impl Workflow{
    pub(crate) fn completed(&self)->u32{self.stage}
    pub(crate) fn drive(&mut self,app:&mut App,ctx:&egui::Context)->Result<()>{
        if self.stage==STEPS{return Ok(());}
        // Stage 4 deliberately opens the unsaved-change dialogs. All other
        // unexpected application errors fail the test.
        if self.stage!=4{ensure!(app.error.is_none(),"Editor reported an unexpected error: {:?}",app.error);}
        if app.pending.is_some(){return Ok(());}
        match self.stage{
            0=>{
                // Keep the initial landing screen for one complete update pass.
                ensure!(app.project.is_none(),"Expected empty landing screen");
            }
            1=>{
                let dir=app.cache.join("native-smoke-project");
                let v=Vanilla::open(&app.cache,"1.20.1")?;
                let p=Project::create(dir.clone(),"Native smoke".into(),v,(15,0))?;
                p.save(LANG,ORIGINAL)?;
                p.save(SHADER,b"#version 150\nvoid main(){}\n")?;
                // Entirely local fixture: no vanilla assets or network required.
                write_model_fixture(&p,false)?;
                app.set_project(Project::open(dir,&app.cache)?)?;
                ensure!(app.docs.is_empty()&&app.active.is_none(),"Initial tabs not empty");
                ensure!(app.entries.iter().any(|e|e.name==LANG)&&app.entries.iter().any(|e|e.name==SHADER),"Fixture catalog entries missing");
            }
            2=>app.open_resource(LANG.into(),ctx),
            3=>{
                ensure!(app.docs.len()==1&&app.active==Some(0),"JSON open worker did not activate tab");
                let d=&mut app.docs[0];ensure!(d.name==LANG&&!d.dirty(),"Incorrect initial document");
                let Content::Json{value,..}=&mut d.content else{anyhow::bail!("Expected JSON editor");};
                value["block.smoke.test"]=json!(EDITED);
                ensure!(app.any_dirty(),"Dirty edit not detected");
                ensure!(!app.project_switch_ok()&&app.error.is_some(),"Dirty project switch not blocked");
                app.error=None;
                app.request_close(0);
                ensure!(app.confirm_close==Some(0)&&app.docs.len()==1,"Dirty tab close was not deferred");
            }
            4=>{
                ensure!(app.confirm_close==Some(0)&&app.any_dirty(),"Dirty close confirmation lost");
                app.confirm_close=None; // Cancel close; keep edit.
                app.save(0)?;
                ensure!(!app.any_dirty()&&app.project_switch_ok(),"Save did not clear dirty guard");
                let p=app.project.as_ref().context("Missing fixture project")?;
                let value:Value=serde_json::from_slice(&p.read(LANG,&AtomicBool::new(false))?)?;
                ensure!(value["block.smoke.test"]==json!(EDITED),"Saved JSON did not reach disk");
                ensure!(app.entries.iter().any(|e|e.name==LANG&&e.modified),"Saved catalog entry missing");
            }
            5=>app.open_resource(SHADER.into(),ctx),
            6=>{
                ensure!(app.docs.len()==2&&app.active==Some(1)&&app.docs[1].name==SHADER,"Shader tab not active");
                ensure!(matches!(&app.docs[1].content,Content::Shader{..}),"Expected shader editor");
            }
            7=>{
                app.open_resource(LANG.into(),ctx);
                ensure!(app.docs.len()==2&&app.active==Some(0)&&app.pending.is_none(),"Existing tab selection duplicated or reloaded document");
                app.request_close(1);
                ensure!(app.docs.len()==1&&app.active==Some(0)&&app.confirm_close.is_none(),"Clean tab close failed");
            }
            8=>{
                let dir=app.project.as_ref().context("Missing fixture project")?.dir.clone();
                ensure!(app.project_switch_ok(),"Clean project switch blocked");
                app.set_project(Project::open(dir,&app.cache)?)?;
                ensure!(app.docs.is_empty()&&app.active.is_none(),"Reopen retained stale tabs");
                app.open_resource(LANG.into(),ctx);
            }
            9=>{
                ensure!(app.docs.len()==1&&app.active==Some(0),"Saved resource reopen failed");
                let d=&app.docs[0];
                let Content::Json{value,..}=&d.content else{anyhow::bail!("Reopened document not JSON");};
                ensure!(value["block.smoke.test"]==json!(EDITED)&&!d.dirty(),"Reopened edit missing or dirty");
            }
            10=>app.open_resource(MODEL.into(),ctx),
            11=>{
                ensure!(app.docs.len()==2&&app.active==Some(1)&&app.docs[1].name==MODEL&&!app.any_dirty(),"Model fixture did not open");
                app.request_preview(MODEL.into());
            }
            12|14=>{
                ensure!(app.preview.open&&app.live.root.as_deref()==Some(MODEL),"Expected open model preview");
                if let Some(error)=&app.live.error{anyhow::bail!("Model preview worker failed: {error}");}
                if let Some(error)=app.preview.gpu_error(){anyhow::bail!("Model depth renderer failed: {error}");}
                let Some((name,_,mesh))=&app.resolved_model else{return Ok(());};
                ensure!(name==MODEL&&mesh.complete&&!mesh.surfaces.is_empty(),"Unexpected model mesh");
                // Wait across actual native update/paint passes, not a
                // synthetic packet test. The nonempty VBO snapshot is set
                // only from the real Glow callback.
                if !app.preview.gpu_has_vertices(){return Ok(());}
                ensure!(app.live.status().is_none()&&!app.preview.gpu_release_pending(),"Preview still pending after draw");
                if self.stage==12{
                    // Command-level equivalent of the window close flag.
                    // App::update must observe and retire the session.
                    app.preview.open=false;
                }else{
                    app.request_close(1);
                    ensure!(app.confirm_close.is_none(),"Clean model tab close was deferred");
                }
            }
            13|15=>{
                ensure!(!app.preview.open&&app.live.root.is_none()&&app.resolved_model.is_none(),"Closed model session retained CPU data");
                ensure!(!app.preview.gpu_release_pending()&&!app.preview.gpu_allocated(),"Retired model retained GPU state");
                if self.stage==13{
                    ensure!(app.docs.len()==2&&app.active==Some(1)&&!app.any_dirty(),"Window close modified its document");
                    app.request_preview(MODEL.into());
                }else{
                    ensure!(app.docs.len()==1&&app.active==Some(0)&&app.docs[0].name==LANG&&!app.any_dirty(),"Model tab close did not restore clean language tab");
                }
            }
            16=>{
                let dir=app.cache.join("native-preview-other-project");
                let v=Vanilla::open(&app.cache,"1.20.1")?;
                let p=Project::create(dir,"Other preview fixture".into(),v,(15,0))?;
                write_model_fixture(&p,true)?;
                p.save(OTHER_ONLY,br#"{"project":"other"}"#)?;
                app.open_resource(MODEL.into(),ctx);
            }
            17=>{
                ensure!(app.docs.len()==2&&app.active==Some(1)&&app.docs[1].name==MODEL&&!app.any_dirty(),"Original model tab missing");
                app.request_preview(MODEL.into());
            }
            18=>{
                if !preview_drawn(app,1.)?{return Ok(());}
                let path=app.project.as_ref().and_then(|p|p.local(TEXTURE)).context("Original texture missing")?;
                let Some(thumb)=app.thumbs.cached(TEXTURE)else{app.thumbs.request(TEXTURE,path);return Ok(());};
                let thumb=thumb.context("Original thumbnail decode failed")?;
                let [w,h]=thumb.size();ensure!(w==h,"Original thumbnail must be square");
                // Start a second actual worker, then switch projects on the
                // next update before its receiver is drained.
                app.request_preview(MODEL.into());
            }
            19=>{
                ensure!(app.live.is_running(),"Expected original preview worker awaiting drain");
                ensure!(app.preview.gpu_has_vertices()&&!app.any_dirty(),"Original preview not ready for clean switch");
                app.open_project_path(app.cache.join("native-preview-other-project"))?;
                ensure!(app.project.as_ref().is_some_and(|p|p.dir==app.cache.join("native-preview-other-project")),"Project switch failed");
                ensure!(app.docs.is_empty()&&app.active.is_none()&&app.recent.is_empty(),"Old tabs or recent resources retained");
                ensure!(app.thumbs.cached(TEXTURE).is_none(),"Same-name old thumbnail survived project switch");
                ensure!(app.live.root.is_none()&&app.resolved_model.is_none()&&!app.preview.open,"Old model session not cleared");
                ensure!(app.preview.gpu_release_pending(),"Old renderer not retired");
                ensure!(app.entries.iter().any(|e|e.name==OTHER_ONLY)&&!app.entries.iter().any(|e|e.name==SHADER),"Catalog mixed across projects");
            }
            20=>{
                retired(app)?;
                if app.live.is_running(){return Ok(());}
                ensure!(app.live.error.is_none()&&app.resolved_model.is_none(),"Old worker result accepted in new project");
                app.open_resource(MODEL.into(),ctx);
            }
            21=>{
                ensure!(app.docs.len()==1&&app.active==Some(0)&&app.docs[0].name==MODEL&&!app.any_dirty(),"Other model tab missing");
                app.request_preview(MODEL.into());
            }
            22=>{
                if !preview_drawn(app,0.5)?{return Ok(());}
                let path=app.project.as_ref().and_then(|p|p.local(TEXTURE)).context("Other texture missing")?;
                let Some(thumb)=app.thumbs.cached(TEXTURE)else{app.thumbs.request(TEXTURE,path);return Ok(());};
                let thumb=thumb.context("Other thumbnail decode failed")?;
                let [w,h]=thumb.size();ensure!(w*2==h,"Same-name thumbnail came from wrong project");
                app.open_project_path(app.cache.join("native-smoke-project"))?;
                ensure!(app.thumbs.cached(TEXTURE).is_none(),"Other thumbnail survived return switch");
                ensure!(app.docs.is_empty()&&app.active.is_none(),"Other model tab survived return switch");
            }
            23=>{
                retired(app)?;
                ensure!(app.entries.iter().any(|e|e.name==SHADER)&&!app.entries.iter().any(|e|e.name==OTHER_ONLY),"Original catalog not restored");
                app.open_resource(LANG.into(),ctx);
            }
            24=>{
                ensure!(app.docs.len()==1&&app.active==Some(0)&&!app.any_dirty(),"Original clean language tab not restored");
                let doc=&app.docs[0];
                ensure!(doc.name==LANG&&matches!(&doc.content,Content::Json{value,..} if value["block.smoke.test"]==json!(EDITED)),"Original saved content changed");
            }
            25=>app.open_resource(MODEL.into(),ctx),
            26|29|32=>{
                retired(app)?;
                ensure!(!app.live.is_running()&&app.docs.len()==2&&app.active==Some(1)
                    &&app.docs[1].name==MODEL&&!app.any_dirty(),"Repeated model fixture not ready");
                app.request_preview(MODEL.into());
            }
            27|30|33=>{
                if !preview_drawn(app,1.)?{return Ok(());}
                ensure!(app.preview.gpu_allocated(),"Draw did not allocate native renderer");
                // Alternate between actual draw and a fully retired window.
                app.preview.open=false;
            }
            28|31|34=>{
                retired(app)?;
                ensure!(!app.live.is_running()&&app.docs.len()==2&&app.active==Some(1)
                    &&!app.any_dirty(),"Repeated preview retirement changed document");
            }
            35=>app.request_close(1),
            36=>{
                retired(app)?;
                ensure!(app.docs.len()==1&&app.active==Some(0)&&!app.any_dirty()
                    &&app.confirm_close.is_none(),"Final model tab close failed");
                let doc=&app.docs[0];
                ensure!(doc.name==LANG&&matches!(&doc.content,Content::Json{value,..}
                    if value["block.smoke.test"]==json!(EDITED)),"Repeated preview changed saved language");
            }
            _=>unreachable!(),
        }
        self.stage+=1;Ok(())
    }
}
