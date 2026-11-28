//! Durable roll-forward intent for a PNG and its exact .mcmeta companion.
//! Each file replacement is atomic; the pair is recoverable, not a filesystem transaction.
use super::{atomic,joined,link_like,safe_path};
use crate::animation::Animation;
use anyhow::{bail,Context,Result};
use serde::{Deserialize,Serialize};
use sha1::{Digest,Sha1};
use std::{fs,io::{self,Cursor,Read},path::{Path,PathBuf}};
const JOURNAL:&str=".packsmith-animation-pending";
const MAGIC:&[u8;8]=b"PSPAIR01";
const MAX_HEADER:usize=8192;
const MAX_PNG:usize=80*1024*1024;
const MAX_META:usize=1024*1024;
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Header{
    name:String,png_len:usize,meta_len:usize,old_png:Option<String>,old_meta:Option<String>,new_png:String,new_meta:String,
}
struct Intent{header:Header,png:Vec<u8>,meta:Vec<u8>}
fn hash(b:&[u8])->String{format!("{:x}",Sha1::digest(b))}
fn valid_hash(s:&str)->bool{s.len()==40&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
fn paths(dir:&Path,name:&str)->Result<(PathBuf,PathBuf)>{
    safe_path(name)?;
    if !name.starts_with("assets/")||!name.ends_with(".png")||!name.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b"_./-".contains(&b)){bail!("Expected a lowercase assets PNG path");}
    Ok((joined(dir,&format!("pack/{name}"))?,joined(dir,&format!("pack/{name}.mcmeta"))?))
}
fn read_optional(path:&Path,limit:usize)->Result<Option<Vec<u8>>>{
    let m=match fs::symlink_metadata(path){Ok(m)=>m,Err(e)if e.kind()==io::ErrorKind::NotFound=>return Ok(None),Err(e)=>return Err(e.into())};
    if link_like(&m)||!m.is_file()||m.len()>limit as u64{bail!("Invalid or oversized transaction file: {}",path.display());}
    let mut b=vec![];fs::File::open(path)?.take(limit as u64+1).read_to_end(&mut b)?;
    if b.len()>limit{bail!("Transaction file exceeds limit");}
    Ok(Some(b))
}
fn fingerprint(path:&Path,limit:usize)->Result<Option<String>>{Ok(read_optional(path,limit)?.map(|b|hash(&b)))}
fn validate(png:&[u8],meta:&[u8])->Result<()>{
    if png.is_empty()||png.len()>MAX_PNG||meta.is_empty()||meta.len()>MAX_META{bail!("PNG or metadata exceeds transaction size limit");}
    let dims=image::ImageReader::with_format(Cursor::new(png),image::ImageFormat::Png).into_dimensions()?;
    if dims.0==0||dims.1==0||dims.0>4096||dims.1>4096{bail!("Invalid animation sheet dimensions");}
    let root:serde_json::Value=serde_json::from_slice(meta.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(meta))?;
    Animation::parse(&root,dims.0,dims.1)?.context("Missing animation section")?;
    // Verify the entire encoded PNG, not only its header.
    image::load_from_memory_with_format(png,image::ImageFormat::Png)?;
    Ok(())
}
fn path(dir:&Path)->Result<PathBuf>{joined(dir,JOURNAL)}
pub(super) fn check_clear(dir:&Path)->Result<()>{
    let p=path(dir)?;
    match fs::symlink_metadata(&p){
        Ok(_)=>bail!("Unresolved animation pair journal at {}. Close and reopen the project to recover; do not remove the journal before verifying both files.",p.display()),
        Err(e)if e.kind()==io::ErrorKind::NotFound=>Ok(()),Err(e)=>Err(e.into())
    }
}
fn prepare(dir:&Path,name:&str,png:&[u8],meta:&[u8])->Result<Intent>{
    check_clear(dir)?;validate(png,meta)?;
    let(a,b)=paths(dir,name)?;
    Ok(Intent{header:Header{name:name.into(),png_len:png.len(),meta_len:meta.len(),old_png:fingerprint(&a,MAX_PNG)?,old_meta:fingerprint(&b,MAX_META)?,new_png:hash(png),new_meta:hash(meta)},png:png.to_vec(),meta:meta.to_vec()})
}
fn encode(i:&Intent)->Result<Vec<u8>>{
    let h=serde_json::to_vec(&i.header)?;
    if h.len()>MAX_HEADER{bail!("Animation journal header too large");}
    let mut b=Vec::with_capacity(12+h.len()+i.png.len()+i.meta.len());
    b.extend_from_slice(MAGIC);b.extend_from_slice(&(h.len()as u32).to_le_bytes());b.extend_from_slice(&h);b.extend_from_slice(&i.png);b.extend_from_slice(&i.meta);Ok(b)
}
fn decode(bytes:&[u8])->Result<Intent>{
    if bytes.len()<12||&bytes[..8]!=MAGIC{bail!("Invalid animation journal format");}
    let len=u32::from_le_bytes(bytes[8..12].try_into()?)as usize;
    if len==0||len>MAX_HEADER||12+len>bytes.len(){bail!("Invalid animation journal header size");}
    let h:Header=serde_json::from_slice(&bytes[12..12+len])?;
    if h.png_len==0||h.png_len>MAX_PNG||h.meta_len==0||h.meta_len>MAX_META||12+len+h.png_len+h.meta_len!=bytes.len(){bail!("Invalid animation journal payload size");}
    if !valid_hash(&h.new_png)||!valid_hash(&h.new_meta)||h.old_png.as_deref().is_some_and(|s|!valid_hash(s))||h.old_meta.as_deref().is_some_and(|s|!valid_hash(s)){bail!("Invalid journal fingerprints");}
    let png=&bytes[12+len..12+len+h.png_len];let meta=&bytes[12+len+h.png_len..];
    if hash(png)!=h.new_png||hash(meta)!=h.new_meta{bail!("Animation journal payload checksum mismatch");}
    validate(png,meta)?;
    Ok(Intent{header:h,png:png.to_vec(),meta:meta.to_vec()})
}
fn publish(dir:&Path,i:&Intent)->Result<()>{
    check_clear(dir)?;
    // No pack write before the complete, synced intent is published.
    // persist_noclobber prevents replacing a journal from another attempt.
    use std::io::Write;
    let mut tmp=tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(&encode(i)?)?;tmp.as_file().sync_all()?;tmp.persist_noclobber(path(dir)?)?;Ok(())
}
fn compatible(current:&Option<String>,old:&Option<String>,new:&str)->bool{
    current==old||current.as_deref()==Some(new)
}
fn write_target(path:&Path,bytes:&[u8],old:&Option<String>)->Result<()>{
    if old.is_some(){return atomic(path,bytes);}
    let parent=path.parent().context("Missing animation target directory")?;
    fs::create_dir_all(parent)?;
    use std::io::Write;
    let mut t=tempfile::NamedTempFile::new_in(parent)?;
    t.write_all(bytes)?;t.as_file().sync_all()?;t.persist_noclobber(path)?;
    Ok(())
}
fn finish(dir:&Path,i:&Intent)->Result<()>{
    let h=&i.header;let(a,b)=paths(dir,&h.name)?;
    let ca=fingerprint(&a,MAX_PNG)?;let cb=fingerprint(&b,MAX_META)?;
    // Preflight both targets before any replacement, including recovery.
    if !compatible(&ca,&h.old_png,&h.new_png)||!compatible(&cb,&h.old_meta,&h.new_meta){
        bail!("Animation journal conflicts with external changes; journal preserved at {}",path(dir)?.display());
    }
    if ca.as_deref()!=Some(h.new_png.as_str()){write_target(&a,&i.png,&h.old_png)?;}
    if cb.as_deref()!=Some(h.new_meta.as_str()){write_target(&b,&i.meta,&h.old_meta)?;}
    if fingerprint(&a,MAX_PNG)?.as_deref()!=Some(h.new_png.as_str())||fingerprint(&b,MAX_META)?.as_deref()!=Some(h.new_meta.as_str()){bail!("Animation pair verification failed; journal retained");}
    fs::remove_file(path(dir)?)?;Ok(())
}
pub(super) fn save(dir:&Path,name:&str,png:&[u8],meta:&[u8])->Result<()>{
    let i=prepare(dir,name,png,meta)?;publish(dir,&i)?;
    finish(dir,&i).context("Paired save interrupted; reopen the project to recover. Journal retained unless both files were verified.")
}
pub(super) fn save_new(dir:&Path,name:&str,png:&[u8],meta:&[u8])->Result<()>{
    let i=prepare(dir,name,png,meta)?;
    if i.header.old_png.is_some()||i.header.old_meta.is_some(){bail!("New animation pair target already exists");}
    publish(dir,&i)?;
    finish(dir,&i).context("New paired save interrupted; reopen project to recover. Journal retained unless both files verified.")
}
pub(super) fn replace_checked(dir:&Path,name:&str,png:&[u8],meta:&[u8],old_png:&[u8],old_meta:&[u8])->Result<()>{
    let i=prepare(dir,name,png,meta)?;
    if i.header.old_png.as_deref()!=Some(hash(old_png).as_str())||i.header.old_meta.as_deref()!=Some(hash(old_meta).as_str()){bail!("Animation pair changed before journal preparation");}
    publish(dir,&i)?;
    finish(dir,&i).context("Paired replacement interrupted; reopen project to recover. Journal retained unless both files verified.")
}
pub(super) fn recover(dir:&Path)->Result<()>{
    let Some(bytes)=read_optional(&path(dir)?,12+MAX_HEADER+MAX_PNG+MAX_META)?else{return Ok(());};
    let i=decode(&bytes).context("Cannot read animation journal; preserve it for inspection")?;
    finish(dir,&i).context("Animation recovery failed; preserve journal and inspect both targets")
}
#[cfg(test)]
mod tests{
    use super::*;use image::{Rgba,RgbaImage,DynamicImage};
    const NAME:&str="assets/minecraft/textures/block/test.png";
    fn png(h:u32,c:u8)->Vec<u8>{
        let mut out=Cursor::new(vec![]);
        DynamicImage::ImageRgba8(RgbaImage::from_pixel(2,h,Rgba([c,0,0,255]))).write_to(&mut out,image::ImageFormat::Png).unwrap();out.into_inner()
    }
    const META:&[u8]=br#"{"animation":{"width":2,"height":2,"frames":[0,1]}}"#;
    #[test]fn new_pair_never_replaces_existing_target(){
        let d=tempfile::tempdir().unwrap();let(a,b)=paths(d.path(),NAME).unwrap();
        atomic(&b,META).unwrap();
        assert!(save_new(d.path(),NAME,&png(4,2),META).is_err());
        assert!(!a.exists());assert_eq!(fs::read(&b).unwrap(),META);assert!(check_clear(d.path()).is_ok());
        fs::remove_file(&b).unwrap();save_new(d.path(),NAME,&png(4,2),META).unwrap();
        assert!(save_new(d.path(),NAME,&png(4,3),META).is_err());
        assert_eq!(fs::read(&a).unwrap(),png(4,2));
    }
    #[test]fn new_target_writer_refuses_late_file(){
        let d=tempfile::tempdir().unwrap();let p=d.path().join("late.png");
        atomic(&p,b"external").unwrap();
        assert!(write_target(&p,b"new",&None).is_err());assert_eq!(fs::read(p).unwrap(),b"external");
    }
    #[test]fn checked_replacement_rejects_changed_baselines(){
        let d=tempfile::tempdir().unwrap();let old=png(4,1);let new=png(4,2);
        save_new(d.path(),NAME,&old,META).unwrap();
        assert!(replace_checked(d.path(),NAME,&new,META,&new,META).is_err());
        assert!(replace_checked(d.path(),NAME,&new,META,&old,b"changed").is_err());
        assert!(check_clear(d.path()).is_ok());
        let(a,b)=paths(d.path(),NAME).unwrap();assert_eq!(fs::read(&a).unwrap(),old);
        let m=br#"{"animation":{"width":2,"height":2,"frames":[1,0]}}"#;
        replace_checked(d.path(),NAME,&new,m,&old,META).unwrap();
        assert_eq!(fs::read(a).unwrap(),new);assert_eq!(fs::read(b).unwrap(),m);
    }
    #[test]fn pair_save_and_cleanup(){
        let d=tempfile::tempdir().unwrap();let im=png(4,7);
        save(d.path(),NAME,&im,META).unwrap();let(a,b)=paths(d.path(),NAME).unwrap();
        assert_eq!(fs::read(a).unwrap(),im);assert_eq!(fs::read(b).unwrap(),META);assert!(check_clear(d.path()).is_ok());
    }
    #[test]fn interrupted_first_write_recovers_and_is_idempotent(){
        let d=tempfile::tempdir().unwrap();let old=png(4,1);save(d.path(),NAME,&old,META).unwrap();
        let im=png(4,2);let meta=br#"{"animation":{"width":2,"height":2,"frames":[1,0]}}"#;
        let i=prepare(d.path(),NAME,&im,meta).unwrap();publish(d.path(),&i).unwrap();let(a,b)=paths(d.path(),NAME).unwrap();atomic(&a,&im).unwrap();
        assert!(check_clear(d.path()).is_err());recover(d.path()).unwrap();recover(d.path()).unwrap();assert_eq!(fs::read(a).unwrap(),im);assert_eq!(fs::read(b).unwrap(),meta);
    }
    #[test]fn conflict_preserves_journal_and_both_targets(){
        let d=tempfile::tempdir().unwrap();let i=prepare(d.path(),NAME,&png(4,2),META).unwrap();publish(d.path(),&i).unwrap();
        let(a,b)=paths(d.path(),NAME).unwrap();atomic(&b,b"external").unwrap();
        assert!(recover(d.path()).is_err());assert!(!a.exists());assert_eq!(fs::read(b).unwrap(),b"external");assert!(path(d.path()).unwrap().exists());
    }
    #[test]fn invalid_pair_and_unsafe_names_never_publish(){
        let d=tempfile::tempdir().unwrap();let im=png(2,1);
        assert!(save(d.path(),NAME,&im,META).is_err());
        assert!(save(d.path(),"../bad.png",&png(4,2),META).is_err());
        assert!(save(d.path(),NAME,b"bad",META).is_err());assert!(check_clear(d.path()).is_ok());
    }
    #[test]fn corrupt_journal_is_not_applied(){
        let d=tempfile::tempdir().unwrap();let i=prepare(d.path(),NAME,&png(4,2),META).unwrap();let mut bytes=encode(&i).unwrap();*bytes.last_mut().unwrap()^=1;
        atomic(&path(d.path()).unwrap(),&bytes).unwrap();assert!(recover(d.path()).is_err());let(a,b)=paths(d.path(),NAME).unwrap();assert!(!a.exists()&&!b.exists());assert!(path(d.path()).unwrap().exists());
    }
    #[test]fn pending_journal_blocks_project_mutations_and_export(){
        let d=tempfile::tempdir().unwrap();
        let v=super::super::Vanilla::open(&d.path().join("cache"),"1.20.1").unwrap();
        let p=super::super::Project::create(d.path().join("project"),"test".into(),v,(15,0)).unwrap();
        let i=prepare(&p.dir,NAME,&png(4,2),META).unwrap();publish(&p.dir,&i).unwrap();
        assert!(p.save("assets/a/test.json",b"{}").is_err());assert!(p.revert(NAME).is_err());assert!(p.export(&d.path().join("out.zip")).is_err());assert!(p.import_zip(&d.path().join("missing.zip")).is_err());
        let reopened=super::super::Project::open(p.dir.clone(),&d.path().join("cache")).unwrap();assert!(reopened.has_override(NAME).unwrap());assert!(check_clear(&p.dir).is_ok());
    }
}
