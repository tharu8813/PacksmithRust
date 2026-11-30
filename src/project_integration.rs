//! Offline cross-module workflows using only generated temporary assets.
//! No network, game installation, audio device, or native graphics context needed.
use super::{Content,Doc};
use crate::{catalog,core::{self,Project,Ready,Vanilla},model_resolver,mesh,references,shader,animated_texture};
use image::{DynamicImage,Rgba,RgbaImage};
use serde_json::{json,Value};
use std::{collections::{BTreeMap,BTreeSet},fs,io::{Cursor,Read,Write},path::{Path,PathBuf},sync::atomic::AtomicBool};
use zip::{ZipArchive,ZipWriter,write::SimpleFileOptions};
const PARENT:&str="assets/minecraft/models/block/base.json";
const MODEL:&str="assets/test/models/block/demo.json";
const TEX:&str="assets/test/textures/block/demo.png";
const LANG:&str="assets/minecraft/lang/en_us.json";
const INCLUDE:&str="assets/minecraft/shaders/include/test.glsl";
const SHADER:&str="assets/minecraft/shaders/core/demo.fsh";
const VANILLA_ONLY:&str="assets/minecraft/textures/block/original.png";
fn png(im:&RgbaImage)->Vec<u8>{
    let mut out=Cursor::new(vec![]);
    DynamicImage::ImageRgba8(im.clone()).write_to(&mut out,image::ImageFormat::Png).unwrap();
    out.into_inner()
}
fn fixture(root:&Path)->(PathBuf,Project){
    let cache=root.join("cache");
    let folder=cache.join("versions/1.20.1");
    let mut ready=Ready{format:Some((15,0)),..Default::default()};
    let parent=json!({"textures":{"all":"block/original"},"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{"north":{"texture":"#all"}}}]});
    for (name,bytes) in [
        (PARENT,serde_json::to_vec(&parent).unwrap()),
        (LANG,br#"{"block.test.demo":"Original"}"#.to_vec()),
        (INCLUDE,b"float testValue(){return 1.0;}\n".to_vec()),
        (VANILLA_ONLY,png(&RgbaImage::from_pixel(2,2,Rgba([1,2,3,255])))),
    ]{
        core::atomic(&folder.join("jar_assets").join(name),&bytes).unwrap();
        ready.files.insert(name.to_owned());
    }
    core::atomic(&folder.join("ready.json"),&serde_json::to_vec(&ready).unwrap()).unwrap();
    let p=Project::create(root.join("project"),"통합 테스트".into(),Vanilla::open(&cache,"1.20.1").unwrap(),(15,0)).unwrap();
    (cache,p)
}
fn read_zip(path:&Path)->BTreeMap<String,Vec<u8>>{
    let mut archive=ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
    let mut entries=BTreeMap::new();
    for i in 0..archive.len(){
        let mut entry=archive.by_index(i).unwrap();
        assert!(!entry.is_dir());let name=entry.name().to_owned();
        let mut bytes=vec![];entry.read_to_end(&mut bytes).unwrap();
        assert!(entries.insert(name,bytes).is_none());
    }
    entries
}
fn snapshot(p:&Project)->BTreeMap<String,Vec<u8>>{
    p.overrides().unwrap().into_iter().map(|n|{
        let bytes=fs::read(p.pack().join(&n)).unwrap();(n,bytes)
    }).collect()
}
#[test]
fn create_edit_reopen_resolve_export_import_roundtrip(){
    let t=tempfile::tempdir().unwrap();
    let (cache,p)=fixture(t.path());let cancel=AtomicBool::new(false);
    let original=p.read(LANG,&cancel).unwrap();
    let mut doc=Doc::new(LANG.into(),original.clone()).unwrap();
    assert!(!doc.dirty());
    if let Content::Json{value,..}=&mut doc.content{value["block.test.demo"]=json!("Edited");}else{panic!("JSON document expected");}
    assert!(doc.dirty());
    let encoded=doc.encode().unwrap();p.save(LANG,&encoded).unwrap();doc.mark_saved(encoded);
    assert!(!doc.dirty());
    let model=json!({"parent":"minecraft:block/base","textures":{"all":"test:block/demo"}});
    p.save(MODEL,&serde_json::to_vec_pretty(&model).unwrap()).unwrap();
    let im=RgbaImage::from_pixel(2,2,Rgba([13,27,44,255]));let bytes=png(&im);
    p.save(TEX,&bytes).unwrap();
    let companion=RgbaImage::from_pixel(2,2,Rgba([128,128,255,0]));
    let normal=p.create_pbr_companion(TEX,"n",&bytes,&companion).unwrap();
    let source=b"#version 150\n#moj_import <test.glsl>\nvoid main(){float x=testValue();}\n";
    p.save(SHADER,source).unwrap();
    let mut shader_doc=Doc::new(SHADER.into(),source.to_vec()).unwrap();
    if let Content::Shader{code,..}=&mut shader_doc.content{code.push_str("// edited\n");}else{panic!("GLSL document expected");}
    assert!(shader_doc.dirty());
    let encoded=shader_doc.encode().unwrap();p.save(SHADER,&encoded).unwrap();shader_doc.mark_saved(encoded);
    assert!(!shader_doc.dirty());
    core::atomic(&p.layer_path(TEX,&bytes).unwrap(),b"private-sidecar-fixture").unwrap();
    let dir=p.dir.clone();drop(p);
    let p=Project::open(dir,&cache).unwrap();
    assert_eq!(p.meta.name,"통합 테스트");
    assert_eq!(p.read(LANG,&cancel).unwrap(),doc.saved);
    assert_eq!(fs::read(cache.join("versions/1.20.1/jar_assets").join(LANG)).unwrap(),original);
    let entries=catalog::build(&p).unwrap();
    for name in [LANG,MODEL,TEX,normal.as_str(),SHADER]{
        assert!(entries.iter().any(|e|e.name==name&&e.modified),"{name}");
    }
    assert!(entries.iter().any(|e|e.name==PARENT&&!e.modified));
    let known:BTreeSet<String>=entries.iter().map(|e|e.name.clone()).collect();
    let graph=references::scan(&p,MODEL,&model,&known,&cancel).unwrap();
    assert!(!graph.truncated);
    assert!(graph.edges.iter().any(|e|e.link.target==PARENT&&e.state==references::State::Found));
    assert!(graph.edges.iter().any(|e|e.link.target==TEX&&e.state==references::State::Found));
    let resolved=model_resolver::resolve_project(&p,MODEL,&model,&cancel).unwrap();
    assert!(resolved.complete);assert_eq!(resolved.chain.len(),2);
    let baked=mesh::bake(&resolved,&cancel).unwrap();
    assert!(baked.complete);assert_eq!(baked.indices.len(),6);
    assert_eq!(baked.surfaces[0].texture.as_deref(),Some(TEX));
    let code=String::from_utf8(p.read(SHADER,&cancel).unwrap()).unwrap();
    assert!(shader::analyze(&p,SHADER,&code).is_empty());
    let expected=snapshot(&p);let out=t.path().join("export.zip");
    p.export(&out).unwrap();assert_eq!(read_zip(&out),expected);
    assert!(!expected.contains_key(PARENT));assert!(!expected.contains_key(VANILLA_ONLY));assert!(!expected.contains_key(INCLUDE));
    assert!(expected.keys().all(|n|!n.starts_with(".packsmith")));
    let imported=Project::create(t.path().join("imported"),"Imported".into(),Vanilla::open(&cache,"1.20.1").unwrap(),(15,0)).unwrap();
    imported.import_zip(&out).unwrap();assert_eq!(snapshot(&imported),expected);
    assert_eq!(image::load_from_memory(&imported.read(&normal,&cancel).unwrap()).unwrap().to_rgba8(),companion);
    let reopened=Project::open(imported.dir.clone(),&cache).unwrap();
    let model_again:Value=serde_json::from_slice(&reopened.read(MODEL,&cancel).unwrap()).unwrap();
    assert!(model_resolver::resolve_project(&reopened,MODEL,&model_again,&cancel).unwrap().complete);
    reopened.revert(LANG).unwrap();assert_eq!(reopened.read(LANG,&cancel).unwrap(),original);
    assert!(!reopened.has_override(LANG).unwrap());
}
#[test]
fn animation_pair_reopen_preview_and_export(){
    let t=tempfile::tempdir().unwrap();let(cache,p)=fixture(t.path());
    let cancel=AtomicBool::new(false);
    let sheet=RgbaImage::from_fn(2,4,|_,y|if y<2{Rgba([255,0,0,255])}else{Rgba([0,255,0,128])});
    let bytes=png(&sheet);
    let metadata=br#"{"animation":{"width":2,"height":2,"frametime":2,"frames":[0,1]},"texture":{"blur":false}}"#;
    p.save_animation_pair(TEX,&bytes,metadata).unwrap();
    let p=Project::open(p.dir.clone(),&cache).unwrap();
    let mut sprite=animated_texture::prepare(&p,TEX,&BTreeMap::new(),&BTreeMap::new(),&cancel).unwrap().unwrap();
    assert_eq!(sprite.frame(0,&cancel).unwrap().unwrap().get_pixel(0,0).0,[255,0,0,255]);
    assert!(sprite.frame(1,&cancel).unwrap().is_none());
    assert_eq!(sprite.frame(2,&cancel).unwrap().unwrap().get_pixel(0,0).0,[0,255,0,128]);
    let doc=Doc::new(TEX.into(),p.read(TEX,&cancel).unwrap()).unwrap();
    assert!(!doc.dirty());
    if let Content::Pixel(pixel)=&doc.content{assert_eq!(pixel.image,sheet);}else{panic!("PNG document expected");}
    let out=t.path().join("animation.zip");p.export(&out).unwrap();
    let entries=read_zip(&out);assert_eq!(entries[TEX],bytes);assert_eq!(entries[&format!("{TEX}.mcmeta")],metadata);
}
#[test]
fn failed_import_and_invalid_export_preserve_existing_data(){
    let t=tempfile::tempdir().unwrap();let(cache,p)=fixture(t.path());
    let cancel=AtomicBool::new(false);p.save(LANG,br#"{"ok":"saved"}"#).unwrap();
    let original=snapshot(&p);
    let out=t.path().join("valid.zip");p.export(&out).unwrap();let zip_before=fs::read(&out).unwrap();
    let bad=t.path().join("bad.zip");
    {
        let mut z=ZipWriter::new(fs::File::create(&bad).unwrap());
        for (name,bytes) in [("pack.mcmeta",br#"{"pack":{"description":"bad","pack_format":15}}"#.as_slice()),("../escape.txt",b"bad".as_slice())]{
            z.start_file(name,SimpleFileOptions::default()).unwrap();z.write_all(bytes).unwrap();
        }
        z.finish().unwrap();
    }
    assert!(p.import_zip(&bad).is_err());assert_eq!(snapshot(&p),original);
    assert!(!p.dir.join("escape.txt").exists());assert!(!t.path().join("escape.txt").exists());
    p.save(MODEL,b"{broken").unwrap();
    assert!(p.export(&out).is_err());assert_eq!(fs::read(&out).unwrap(),zip_before);
    p.revert(MODEL).unwrap();
    let reopened=Project::open(p.dir.clone(),&cache).unwrap();
    assert_eq!(snapshot(&reopened),original);assert_eq!(reopened.read(LANG,&cancel).unwrap(),br#"{"ok":"saved"}"#);
    assert!(reopened.export(&reopened.pack().join("inside.zip")).is_err());
}

fn edited_shader(name:&str)->Doc{
    let mut doc=Doc::new(name.into(),b"#version 150\nvoid main(){}\n".to_vec()).unwrap();
    if let Content::Shader{code,..}=&mut doc.content{code.push_str("// batch edit\n");}else{panic!("Expected shader");}
    doc
}
#[test]
fn save_all_dirty_tabs_persists_only_modified_documents(){
    let t=tempfile::tempdir().unwrap();let(_,p)=fixture(t.path());
    let mut lang=Doc::new(LANG.into(),p.read(LANG,&AtomicBool::new(false)).unwrap()).unwrap();
    if let Content::Json{value,..}=&mut lang.content{value["block.test.demo"]=json!("Batch edit");}else{panic!("Expected JSON");}
    let clean=Doc::new(PARENT.into(),p.read(PARENT,&AtomicBool::new(false)).unwrap()).unwrap();
    let mut docs=vec![lang,clean,edited_shader(SHADER)];
    let (saved,result)=super::persist_dirty_documents(&p,&mut docs);
    result.unwrap();assert_eq!(saved,2);assert!(docs.iter().all(|d|!d.dirty()));
    assert_eq!(fs::read(p.pack().join(LANG)).unwrap(),docs[0].saved);
    assert_eq!(fs::read(p.pack().join(SHADER)).unwrap(),docs[2].saved);
    assert!(!p.has_override(PARENT).unwrap());
    let (saved,result)=super::persist_dirty_documents(&p,&mut docs);
    result.unwrap();assert_eq!(saved,0);
}
#[test]
fn save_all_stops_at_failed_file_and_preserves_unsaved_edits(){
    let t=tempfile::tempdir().unwrap();let(_,p)=fixture(t.path());
    let blocked="assets/test/shaders/core/blocked.fsh";
    let later="assets/test/shaders/core/later.fsh";
    let blocked_path=p.pack().join(blocked);
    fs::create_dir_all(&blocked_path).unwrap();fs::write(blocked_path.join("keep.txt"),b"keep").unwrap();
    let mut docs=vec![edited_shader(SHADER),edited_shader(blocked),edited_shader(later)];
    let pending:Vec<_>=docs.iter().map(|d|d.encode().unwrap()).collect();
    let (saved,result)=super::persist_dirty_documents(&p,&mut docs);
    assert_eq!(saved,1);assert!(format!("{:#}",result.unwrap_err()).contains(blocked));
    assert!(!docs[0].dirty());assert!(docs[1].dirty()&&docs[2].dirty());
    assert_eq!(docs[1].encode().unwrap(),pending[1]);assert_eq!(docs[2].encode().unwrap(),pending[2]);
    assert_eq!(fs::read(p.pack().join(SHADER)).unwrap(),pending[0]);
    assert_eq!(fs::read(blocked_path.join("keep.txt")).unwrap(),b"keep");
    assert!(!p.pack().join(later).exists());
    fs::remove_dir_all(blocked_path).unwrap();
    let (saved,result)=super::persist_dirty_documents(&p,&mut docs);
    result.unwrap();assert_eq!(saved,2);assert!(docs.iter().all(|d|!d.dirty()));
    assert_eq!(fs::read(p.pack().join(blocked)).unwrap(),pending[1]);
    assert_eq!(fs::read(p.pack().join(later)).unwrap(),pending[2]);
}

#[test]
fn mixed_editor_save_reopen_and_export_repeated_cycles(){
    let t=tempfile::tempdir().unwrap();
    let (cache,p)=fixture(t.path());
    let cancel=AtomicBool::new(false);
    let original_lang=p.read(LANG,&cancel).unwrap();
    let original_parent=p.read(PARENT,&cancel).unwrap();
    p.save(TEX,&png(&RgbaImage::from_pixel(8,8,Rgba([0,0,0,255])))).unwrap();
    p.save(SHADER,b"#version 150\nvoid main(){}\n").unwrap();
    let names=[LANG,TEX,SHADER,PARENT];
    let mut docs:Vec<Doc>=names.iter().map(|&name|
        Doc::new(name.into(),p.read(name,&cancel).unwrap()).unwrap()
    ).collect();
    let out=t.path().join("mixed.zip");
    for cycle in 1..=12u8{
        let label=format!("편집 {cycle}");
        let Content::Json{value,undo,redo}=&mut docs[0].content else{panic!("Expected JSON");};
        let before=value.clone();
        value["block.test.demo"]=json!(&label);
        crate::json_history::push(undo,before);
        redo.clear();

        // Mirror the replace-image editor action: a new flat pixel stack
        // with the previous Doc save baseline retained until persistence.
        let expected_image=RgbaImage::from_fn(8,8,|x,y|Rgba([cycle,x as u8,y as u8,255]));
        let Content::Pixel(pixel)=&mut docs[1].content else{panic!("Expected PNG");};
        *pixel=crate::pixel::Pixel::new(expected_image.clone());
        pixel.mark_replaced();
        let Content::Shader{code,..}=&mut docs[2].content else{panic!("Expected GLSL");};
        code.push_str(&format!("// cycle {cycle}\n"));
        assert!(docs[..3].iter().all(Doc::dirty));
        assert!(!docs[3].dirty());

        let (count,result)=super::persist_dirty_documents(&p,&mut docs);
        result.unwrap();assert_eq!(count,3);
        assert!(docs.iter().all(|d|!d.dirty()));
        assert!(!p.has_override(PARENT).unwrap());
        // A saved JSON undo changes dirty state; returning to the saved
        // value clears it without writing the previous snapshot to disk.
        let Content::Json{value,undo,redo}=&mut docs[0].content else{unreachable!()};
        let old=undo.pop().unwrap();
        crate::json_history::push(redo,std::mem::replace(value,old));
        assert!(docs[0].dirty());
        let Content::Json{value,undo,redo}=&mut docs[0].content else{unreachable!()};
        let next=redo.pop().unwrap();
        crate::json_history::push(undo,std::mem::replace(value,next));
        assert!(!docs[0].dirty());
        let (count,result)=super::persist_dirty_documents(&p,&mut docs);
        result.unwrap();assert_eq!(count,0);

        let reopened=Project::open(p.dir.clone(),&cache).unwrap();
        for (name,doc) in names.iter().zip(&docs){
            let bytes=reopened.read(name,&cancel).unwrap();
            assert_eq!(bytes,doc.saved,"{name}, cycle {cycle}");
            let fresh=Doc::new((*name).into(),bytes).unwrap();
            assert!(!fresh.dirty());
            match fresh.content{
                Content::Json{value,..} if *name==LANG=>assert_eq!(value["block.test.demo"],json!(&label)),
                Content::Pixel(pixel)=>assert_eq!(pixel.image,expected_image),
                Content::Shader{code,..}=>assert!(code.ends_with(&format!("// cycle {cycle}\n"))),
                _=>{},
            }
        }
        reopened.export(&out).unwrap();
        assert_eq!(read_zip(&out),snapshot(&reopened));
    }
    let imported=Project::create(t.path().join("mixed-import"),"Mixed import".into(),
        Vanilla::open(&cache,"1.20.1").unwrap(),(15,0)).unwrap();
    imported.import_zip(&out).unwrap();
    assert_eq!(snapshot(&imported),snapshot(&p));
    assert_eq!(imported.read(PARENT,&cancel).unwrap(),original_parent);
    assert_eq!(fs::read(cache.join("versions/1.20.1/jar_assets").join(LANG)).unwrap(),original_lang);
    assert_eq!(fs::read(cache.join("versions/1.20.1/jar_assets").join(PARENT)).unwrap(),original_parent);
}
