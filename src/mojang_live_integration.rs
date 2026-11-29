//! Explicit network integration. Never distribute client JARs, cached assets or test packs.
use crate::{catalog,core::{self,Project,Vanilla},model_resolver,mesh};
use anyhow::{Context,Result,ensure};
use image::{DynamicImage,Rgba};
use serde_json::{json,Value};
use sha1::{Digest,Sha1};
use std::{collections::BTreeMap,fs,io::{Cursor,Read},sync::atomic::AtomicBool};
use zip::ZipArchive;
const TEXTURE:&str="assets/minecraft/textures/block/stone.png";
const MODEL:&str="assets/minecraft/models/block/stone.json";
fn digest(bytes:&[u8])->String{format!("{:x}",Sha1::digest(bytes))}
fn check(version:&str,expected_format:(u32,u32))->Result<()>{
    let temp=tempfile::tempdir()?;
    let cache=temp.path().join("cache");
    let cancel=AtomicBool::new(false);
    let (versions,cached)=core::versions(&cache,&cancel)?;
    ensure!(!cached,"Fresh manifest required");
    let entry=versions.iter().find(|v|v.id==version&&v.kind=="release").context("Pinned release missing")?;
    ensure!(entry.sha1.is_some(),"Version metadata hash missing");
    let v=Vanilla::open(&cache,version)?.prepare(entry,false,&cancel,&|s|println!("{version}: {s}"))?;
    ensure!(v.ready.format==Some(expected_format),"Unexpected resource pack format: {:?}",v.ready.format);
    ensure!(v.ready.files.len()>1000&&!v.ready.index.is_empty(),"Incomplete vanilla catalog");
    let folder=cache.join("versions").join(version);
    let metadata_bytes=fs::read(folder.join("version-meta.json"))?;
    ensure!(entry.sha1.as_deref()==Some(digest(&metadata_bytes).as_str()),"Metadata SHA-1 mismatch");
    let meta:Value=serde_json::from_slice(&metadata_bytes)?;
    for (file,descriptor) in [("client.jar",&meta["downloads"]["client"]),("asset-index.json",&meta["assetIndex"])]{
        let bytes=fs::read(folder.join(file))?;
        ensure!(descriptor["size"].as_u64()==Some(bytes.len() as u64),"Download size mismatch: {file}");
        ensure!(descriptor["sha1"].as_str()==Some(digest(&bytes).as_str()),"Download hash mismatch: {file}");
    }
    let original=fs::read(v.get(TEXTURE,&cancel)?)?;
    {
        let mut jar=ZipArchive::new(fs::File::open(folder.join("client.jar"))?)?;
        let mut bytes=Vec::new();jar.by_name(TEXTURE)?.read_to_end(&mut bytes)?;
        ensure!(bytes==original,"Extracted texture differs from official JAR");
    }
    let (sound,asset)=v.ready.index.iter().find(|(name,a)|name.ends_with(".ogg")&&a.size>0&&a.size<=1024*1024&&v.local(name).is_none()).context("No uncached small indexed sound")?;
    let sound=sound.clone();let asset=asset.clone();
    let sound_path=v.get(&sound,&cancel)?;
    let sound_bytes=fs::read(&sound_path)?;
    ensure!(sound_bytes.starts_with(b"OggS"),"Indexed sound is not OGG");
    ensure!(sound_bytes.len()as u64==asset.size&&digest(&sound_bytes)==asset.hash,"External asset verification failed");
    // Same-length corruption must not be accepted by the download path.
    let mut corrupted=sound_bytes.clone();corrupted[0]^=0xff;
    fs::write(&sound_path,&corrupted)?;
    ensure!(fs::read(v.get(&sound,&cancel)?)?==sound_bytes,"Corrupted cached object not repaired");
    let reopened=Vanilla::open(&cache,version)?;
    ensure!(reopened.ready.files==v.ready.files&&reopened.ready.format==v.ready.format,"Persisted catalog mismatch");
    ensure!(fs::read(reopened.local(&sound).context("Cached sound missing")?)?==sound_bytes,"Cached sound changed");
    let p=Project::create(temp.path().join("project"),"Mojang integration".into(),reopened,expected_format)?;
    let model:Value=serde_json::from_slice(&p.read(MODEL,&cancel)?)?;
    let resolved=model_resolver::resolve_project(&p,MODEL,&model,&cancel)?;
    ensure!(resolved.complete,"Actual stone model did not resolve: {:?}",resolved.issues);
    let baked=mesh::bake(&resolved,&cancel)?;
    ensure!(baked.complete&&!baked.indices.is_empty(),"Actual stone model did not bake");
    let mut image=image::load_from_memory(&original)?.to_rgba8();
    ensure!(image.width()>0&&image.height()>0,"Empty texture");
    let pixel=image.get_pixel(0,0).0;
    image.put_pixel(0,0,Rgba([pixel[0]^255,pixel[1],pixel[2],pixel[3]]));
    let mut png=Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(image).write_to(&mut png,image::ImageFormat::Png)?;
    let edited=png.into_inner();
    p.save(TEXTURE,&edited)?;
    ensure!(p.read(TEXTURE,&cancel)?==edited&&fs::read(p.vanilla.get(TEXTURE,&cancel)?)?==original,"Override leaked into vanilla cache");
    let catalog=catalog::build(&p)?;
    ensure!(catalog.iter().any(|e|e.name==TEXTURE&&e.modified),"Edited texture not catalogued");
    let out=temp.path().join("export.zip");p.export(&out)?;
    let mut archive=ZipArchive::new(fs::File::open(&out)?)?;
    let mut files=BTreeMap::new();
    for i in 0..archive.len(){
        let mut entry=archive.by_index(i)?;
        let mut bytes=Vec::new();entry.read_to_end(&mut bytes)?;
        ensure!(files.insert(entry.name().to_owned(),bytes).is_none(),"Duplicate ZIP entry");
    }
    ensure!(files.len()==2&&files.get(TEXTURE)==Some(&edited),"Unexpected exported entries");
    let pack:Value=serde_json::from_slice(files.get("pack.mcmeta").context("Missing root pack.mcmeta")?)?;
    core::validate_pack_metadata(&pack)?;
    if expected_format.0>=65{
        let bound=json!([expected_format.0,expected_format.1]);
        ensure!(pack["pack"]["min_format"]==bound&&pack["pack"]["max_format"]==bound,"Modern export pack format mismatch");
        ensure!(pack["pack"].get("pack_format").is_none()&&pack["pack"].get("supported_formats").is_none(),"Unexpected legacy fields in modern pack");
    }else{
        ensure!(pack["pack"]["pack_format"]==json!(expected_format.0),"Export pack format mismatch");
    }
    let imported=Project::create(temp.path().join("imported"),"Imported".into(),Vanilla::open(&cache,version)?,expected_format)?;
    imported.import_zip(&out)?;
    ensure!(imported.read(TEXTURE,&cancel)?==edited,"ZIP roundtrip mismatch");
    imported.revert(TEXTURE)?;
    ensure!(imported.read(TEXTURE,&cancel)?==original,"Vanilla fallback mismatch");
    println!("Mojang live integration passed: {version}, format {}.{}, {} resources, indexed sound bytes {}, model indices {}, export entries {}",expected_format.0,expected_format.1,v.ready.files.len(),sound_bytes.len(),baked.indices.len(),files.len());
    Ok(())
}
#[test]
#[ignore = "Requires live Mojang servers; run explicitly"]
fn mojang_1_20_1()->Result<()>{check("1.20.1",(15,0))}
#[test]
#[ignore = "Requires live Mojang servers; run explicitly"]
fn mojang_1_21_4()->Result<()>{check("1.21.4",(46,0))}

#[test]
#[ignore = "Requires live Mojang servers; run explicitly"]
fn mojang_1_21_9()->Result<()>{check("1.21.9",(69,0))}
#[test]
#[ignore = "Requires live Mojang servers; run explicitly"]
fn mojang_26_3()->Result<()>{check("26.3",(97,1))}
