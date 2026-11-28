//! Project-only, versioned layer files. The exported PNG is always authoritative.
use super::{Layer,Pixel,Stack,LIVE_BYTES};
use crate::core::Project;
use anyhow::{bail,Context,Result};
use image::RgbaImage;
use serde::{Deserialize,Serialize};
use sha1::{Digest,Sha1};
use std::{fs,io::{self,Read,Write},path::Path,sync::Arc};
const MAGIC:&[u8;8]=b"PSLAYER1";
const MAX_HEADER:usize=64*1024;
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Header{
    name:String,png_sha1:String,width:u32,height:u32,active:usize,layers:Vec<Info>,
}
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Info{name:String,visible:bool,locked:bool,opacity:u8,sha1:String}
fn digest(bytes:&[u8])->String{format!("{:x}",Sha1::digest(bytes))}
fn write_stack(mut writer:impl Write,stack:&Stack,name:&str,png:&[u8])->Result<()>{
    let (width,height)=stack.dims();
    if !Stack::allowed(width,height,stack.layers.len())||stack.active>=stack.layers.len(){bail!("Invalid layer stack");}
    if stack.layers.iter().any(|l|l.pixels.dimensions()!=(width,height)||l.name.chars().count()>256){bail!("Invalid layer properties");}
    let header=Header{name:name.into(),png_sha1:digest(png),width,height,active:stack.active,
        layers:stack.layers.iter().map(|l|Info{name:l.name.clone(),visible:l.visible,locked:l.locked,opacity:l.opacity,sha1:digest(l.pixels.as_raw())}).collect()};
    let bytes=serde_json::to_vec(&header)?;
    if bytes.len()>MAX_HEADER{bail!("Layer header exceeds limit");}
    writer.write_all(MAGIC)?;
    writer.write_all(&(bytes.len()as u32).to_le_bytes())?;
    writer.write_all(&bytes)?;
    for layer in &stack.layers{writer.write_all(layer.pixels.as_raw())?;}
    Ok(())
}
fn read_stack(mut reader:impl Read,name:&str,png:&[u8],dims:(u32,u32))->Result<Stack>{
    let mut magic=[0;8];reader.read_exact(&mut magic)?;
    if &magic!=MAGIC{bail!("Unknown layer file format");}
    let mut length=[0;4];reader.read_exact(&mut length)?;
    let len=u32::from_le_bytes(length)as usize;
    if len==0||len>MAX_HEADER{bail!("Invalid layer header size");}
    let mut bytes=vec![0;len];reader.read_exact(&mut bytes)?;
    let h:Header=serde_json::from_slice(&bytes)?;
    if h.name!=name||h.png_sha1!=digest(png)||(h.width,h.height)!=dims{bail!("Layer file belongs to a different PNG version");}
    if !Stack::allowed(h.width,h.height,h.layers.len())||h.active>=h.layers.len(){bail!("Layer count, dimensions or memory budget invalid");}
    let per=(h.width as usize)*(h.height as usize)*4;
    let mut layers=Vec::with_capacity(h.layers.len());
    for info in h.layers{
        if info.name.chars().count()>256{bail!("Layer name exceeds limit");}
        let mut raw=vec![0;per];reader.read_exact(&mut raw)?;
        if digest(&raw)!=info.sha1{bail!("Layer pixel checksum mismatch");}
        let image=RgbaImage::from_raw(h.width,h.height,raw).context("Layer image length mismatch")?;
        layers.push(Layer{name:info.name,visible:info.visible,locked:info.locked,opacity:info.opacity,pixels:Arc::new(image)});
    }
    let mut trailing=[0;1];if reader.read(&mut trailing)?!=0{bail!("Unexpected layer file trailer");}
    Ok(Stack{layers,active:h.active,revision:0})
}
fn restore_file(path:&Path,name:&str,png:&[u8],image:&RgbaImage)->Result<Option<Stack>>{
    let meta=match fs::symlink_metadata(path){Ok(m)=>m,Err(e) if e.kind()==io::ErrorKind::NotFound=>return Ok(None),Err(e)=>return Err(e.into())};
    if !meta.is_file()||meta.len()>(LIVE_BYTES+MAX_HEADER+12)as u64{bail!("Invalid layer file size or type");}
    let stack=read_stack(io::BufReader::new(fs::File::open(path)?),name,png,image.dimensions())?;
    // The bytes hash detects changed PNG files, and this verifies the actual
    // visible content. Never replace a different flattened texture silently.
    if stack.composite()!=*image{bail!("Layer composite does not match PNG pixels");}
    Ok(Some(stack))
}
fn persist_file(path:&Path,stack:&Stack,name:&str,png:&[u8])->Result<()>{
    let parent=path.parent().context("Missing layer directory")?;
    fs::create_dir_all(parent)?;
    let mut tmp=tempfile::NamedTempFile::new_in(parent)?;
    write_stack(tmp.as_file_mut(),stack,name,png)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}
impl Pixel{
    pub fn restore_layers(&mut self,project:&Project,name:&str,png:&[u8])->Result<bool>{
        // Reverted vanilla resources never inherit layers from an old override.
        if !project.has_override(name)?{return Ok(false);}
        let path=project.layer_path(name,png)?;
        let Some(stack)=restore_file(&path,name,png,&self.image)?else{return Ok(false);};
        self.stack=stack;self.serial=0;self.saved_revision=0;self.undo.clear();self.redo.clear();self.last=None;self.refresh=true;
        Ok(true)
    }
    pub fn persist_layers(&self,project:&Project,name:&str,png:&[u8])->Result<()>{
        let path=project.layer_path(name,png)?;
        // Ordinary flat edits need no sidecar, unless the same PNG already has
        // an older layer file; explicitly overwrite it with the flat stack.
        if !self.has_editable_layers()&&!path.exists(){return Ok(());}
        persist_file(&path,&self.stack,name,png)
    }
}
#[cfg(test)]
mod tests{
    use super::*;use image::Rgba;
    fn fixture()->Stack{
        let mut s=Stack::new(RgbaImage::from_pixel(2,1,Rgba([200,0,0,255])));
        let mut l=Layer::new("숨김".into(),RgbaImage::from_pixel(2,1,Rgba([0,0,255,127])));
        l.visible=false;l.locked=true;l.opacity=90;s.layers.push(l);s.active=1;s
    }
    fn encoded(s:&Stack)->Vec<u8>{let mut b=Vec::new();write_stack(&mut b,s,"a.png",b"png").unwrap();b}
    #[test]fn roundtrip_hidden_pixels_metadata_and_active(){
        let s=fixture();let r=read_stack(encoded(&s).as_slice(),"a.png",b"png",(2,1)).unwrap();
        assert_eq!(r.active,1);assert_eq!(r.layers[1].name,"숨김");assert!(!r.layers[1].visible);assert!(r.layers[1].locked);assert_eq!(r.layers[1].opacity,90);
        assert_eq!(r.layers[1].pixels,s.layers[1].pixels);assert_eq!(r.composite(),s.composite());
    }
    #[test]fn wrong_name_version_and_size_rejected(){
        let b=encoded(&fixture());for (name,png,dims) in [("b.png",b"png".as_slice(),(2,1)),("a.png",b"new".as_slice(),(2,1)),("a.png",b"png".as_slice(),(1,2))]{
            assert!(read_stack(b.as_slice(),name,png,dims).is_err());
        }
    }
    #[test]fn truncated_corrupt_and_trailing_bytes_rejected(){
        let b=encoded(&fixture());
        assert!(read_stack(&b[..b.len()-1],"a.png",b"png",(2,1)).is_err());
        let mut changed=b.clone();*changed.last_mut().unwrap()^=1;assert!(read_stack(changed.as_slice(),"a.png",b"png",(2,1)).is_err());
        let mut extra=b;extra.push(0);assert!(read_stack(extra.as_slice(),"a.png",b"png",(2,1)).is_err());
    }
    #[test]fn oversized_header_rejected_before_allocation(){
        let mut b=MAGIC.to_vec();b.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(read_stack(b.as_slice(),"a.png",b"png",(2,1)).is_err());
    }
    #[test]fn atomic_file_and_composite_check(){
        let dir=tempfile::tempdir().unwrap();let path=dir.path().join("nested/a.pslayers");let s=fixture();
        assert!(restore_file(&path,"a.png",b"png",&s.composite()).unwrap().is_none());
        persist_file(&path,&s,"a.png",b"png").unwrap();
        assert!(restore_file(&path,"a.png",b"png",&s.composite()).unwrap().is_some());
        assert!(restore_file(&path,"a.png",b"png",&RgbaImage::new(2,1)).is_err());
        let flat=Stack::new(s.composite());persist_file(&path,&flat,"a.png",b"png").unwrap();
        assert_eq!(restore_file(&path,"a.png",b"png",&s.composite()).unwrap().unwrap().layers.len(),1);
    }
}
