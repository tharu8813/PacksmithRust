use anyhow::{anyhow, bail, Context, Result};
use rayon::prelude::*;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use std::{collections::{BTreeMap, BTreeSet}, fs, io::{self, Read, Write}, path::{Path, PathBuf}, sync::{Arc,atomic::{AtomicBool, AtomicUsize, Ordering}}, time::Duration};
use walkdir::WalkDir;
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};

#[path="animation_pair.rs"]
mod animation_pair;

const MANIFEST: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const OBJECTS: &str = "https://resources.download.minecraft.net";
const MAX_IMPORT: u64 = 2 * 1024 * 1024 * 1024;
pub type Progress<'a> = dyn Fn(String) + Sync + 'a;

pub fn root() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share"))).unwrap_or_else(std::env::temp_dir);
    base.join("PacksmithStudioRust")
}

// Reject platform-specific aliases, traversal, ADS and reserved Windows names even on Unix.
pub fn safe_path(s: &str) -> Result<PathBuf> {
    if s.is_empty() || s.len() > 1024 || s.chars().any(|c| c.is_control() || "\\:*?\"<>|".contains(c)) { bail!("Unsafe resource path: {s}"); }
    for p in s.split('/') {
        let stem = p.split('.').next().unwrap_or("").to_ascii_uppercase();
        let device = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str()) || ["COM", "LPT"].iter().any(|prefix| stem.strip_prefix(*prefix).is_some_and(|x| matches!(x,"1"|"2"|"3"|"4"|"5"|"6"|"7"|"8"|"9"|"¹"|"²"|"³")));
        if p.is_empty() || p == "." || p == ".." || p.ends_with('.') || p.ends_with(' ') || device { bail!("Unsafe resource path: {s}"); }
    }
    Ok(PathBuf::from(s))
}
pub fn pbr_companion_name(source:&str,suffix:&str)->Result<String>{
    safe_path(source)?;
    let p:Vec<_>=source.split('/').collect();
    if p.len()<4||p[0]!="assets"||p[2]!="textures"||!source.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b"_./-".contains(&b)){bail!("PBR companion requires a texture resource ID");}
    let stem=source.strip_suffix(".png").context("Expected texture PNG")?;
    let last=stem.rsplit('/').next().unwrap_or("");
    if last.is_empty()||last.ends_with("_n")||last.ends_with("_s")||!matches!(suffix,"n"|"s"){bail!("Expected a base texture and n/s companion suffix");}
    let name=format!("{stem}_{suffix}.png");safe_path(&name)?;Ok(name)
}
pub(crate) fn joined(base: &Path, name: &str) -> Result<PathBuf> {
    let relative = safe_path(name)?;
    let mut path = base.to_owned();
    if fs::symlink_metadata(&path).is_ok_and(|m| link_like(&m)) { bail!("Linked directory is not supported"); }
    for part in relative.components() {
        path.push(part.as_os_str());
        if fs::symlink_metadata(&path).is_ok_and(|m| link_like(&m)) { bail!("Linked path is not supported: {}", path.display()); }
    }
    Ok(path)
}
pub(crate) fn link_like(m: &fs::Metadata) -> bool {
    #[cfg(windows)] { use std::os::windows::fs::MetadataExt; m.file_type().is_symlink() || m.file_attributes() & 0x400 != 0 }
    #[cfg(not(windows))] { m.file_type().is_symlink() }
}
pub fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}
const PBR_FILE_LIMIT:u64=16*1024*1024;
fn read_pbr_bytes(path:&Path)->Result<Vec<u8>>{
    let f=fs::File::open(path)?;
    let m=f.metadata()?;
    if !m.is_file()||m.len()>PBR_FILE_LIMIT{bail!("PBR file exceeds size limit or is not a regular file");}
    let mut bytes=vec![];
    f.take(PBR_FILE_LIMIT+1).read_to_end(&mut bytes)?;
    if bytes.len()as u64>PBR_FILE_LIMIT{bail!("PBR file exceeds size limit");}
    Ok(bytes)
}
fn write_json(path: &Path, value: &impl Serialize) -> Result<()> { atomic(path, &serde_json::to_vec_pretty(value)?) }
fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> { let b = fs::read(path)?; Ok(serde_json::from_slice(b.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&b))?) }
fn client() -> Result<Client> { Ok(Client::builder().user_agent("PacksmithStudioRust/0.1").connect_timeout(Duration::from_secs(15)).timeout(Duration::from_secs(180)).build()?) }
fn sha_file(path: &Path) -> Result<String> { let mut f = fs::File::open(path)?; let mut h = Sha1::new(); let mut b = [0u8;65536]; loop { let n = f.read(&mut b)?; if n == 0 { break; } h.update(&b[..n]); } Ok(format!("{:x}",h.finalize())) }
fn fetch(c: &Client, url: &str, target: &Path, sha: Option<&str>, size: Option<u64>, cancel: &AtomicBool) -> Result<()> {
    let valid = |p: &Path| -> bool { p.is_file() && size.is_none_or(|s| fs::metadata(p).is_ok_and(|m| m.len()==s)) && sha.is_none_or(|s| sha_file(p).is_ok_and(|h|h==s)) };
    if cancel.load(Ordering::Relaxed) { bail!("Cancelled"); }
    if (sha.is_some() || size.is_some()) && valid(target) { return Ok(()); }
    if !url.starts_with("https://") { bail!("HTTPS required"); }
    let parent = target.parent().context("Missing destination parent")?; fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    let mut res = c.get(url).send()?.error_for_status()?;
    let mut buf = [0u8;65536]; let mut total = 0u64;
    loop { if cancel.load(Ordering::Relaxed) { bail!("Cancelled"); } let n = res.read(&mut buf)?; if n==0 {break;} total += n as u64; if total > size.unwrap_or(MAX_IMPORT) { bail!("Download exceeded expected size"); } tmp.write_all(&buf[..n])?; }
    tmp.flush()?;
    if !valid(tmp.path()) { bail!("Size or SHA-1 verification failed: {url}"); }
    tmp.as_file().sync_all()?; tmp.persist(target)?; Ok(())
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Version { pub id: String, #[serde(rename="type")] pub kind: String, pub url: String, pub sha1: Option<String> }
#[derive(Deserialize)] struct Manifest { versions: Vec<Version> }
pub fn versions(cache: &Path, cancel: &AtomicBool) -> Result<(Vec<Version>, bool)> {
    let path=cache.join("manifest.json");
    let fresh=(|| -> Result<Manifest> { let mut res=client()?.get(MANIFEST).send()?.error_for_status()?; let mut bytes=Vec::new(); res.by_ref().take(32*1024*1024).read_to_end(&mut bytes)?; if cancel.load(Ordering::Relaxed) {bail!("Cancelled");} let data=serde_json::from_slice(&bytes)?; atomic(&path,&bytes)?; Ok(data) })();
    match fresh { Ok(v)=>Ok((v.versions,false)), Err(e)=>Ok((read_json::<Manifest>(&path).with_context(||format!("Manifest download failed: {e}"))?.versions,true)) }
}
#[derive(Clone, Debug, Serialize, Deserialize)] pub struct Asset { pub hash:String, pub size:u64 }
#[derive(Clone, Debug, Default, Serialize, Deserialize)] pub struct Ready { pub files:BTreeSet<String>, pub index:BTreeMap<String,Asset>, pub format:Option<(u32,u32)> }
#[derive(Clone, Debug)] pub struct Vanilla { pub cache:PathBuf, pub version:String, pub ready:Arc<Ready> }
impl Vanilla {
    fn folder(&self)->PathBuf { self.cache.join("versions").join(&self.version) }
    pub fn open(cache:&Path, version:&str)->Result<Self> { if safe_path(version)?.components().count()!=1 {bail!("Invalid version");} let path=cache.join("versions").join(version).join("ready.json"); let ready=if path.exists(){read_json(&path)?}else{Ready::default()}; Ok(Self{cache:cache.to_owned(),version:version.into(),ready:Arc::new(ready)}) }
    fn object_path(&self, a:&Asset)->Result<PathBuf> { if a.hash.len()!=40 || !a.hash.bytes().all(|x| x.is_ascii_digit() || (b'a'..=b'f').contains(&x)) {bail!("Invalid asset hash");} Ok(self.cache.join("objects").join(&a.hash[..2]).join(&a.hash)) }
    pub fn local(&self,name:&str)->Option<PathBuf> { let p=joined(&self.folder().join("jar_assets"),name).ok()?; if p.is_file(){return Some(p)} self.ready.index.get(name).and_then(|a|self.object_path(a).ok().filter(|p|p.is_file() && fs::metadata(p).is_ok_and(|m|m.len()==a.size))) }
    pub fn get(&self,name:&str,cancel:&AtomicBool)->Result<PathBuf> { let p=joined(&self.folder().join("jar_assets"),name)?; if p.is_file(){return Ok(p)} let a=self.ready.index.get(name).context("Resource not found")?; let path=self.object_path(a)?; fetch(&client()?,&format!("{OBJECTS}/{}/{}",&a.hash[..2],a.hash),&path,Some(&a.hash),Some(a.size),cancel)?; Ok(path) }
    /// Offline fingerprint of the same vanilla resource resolution used by get().
    /// JAR-extracted bytes take precedence over the external asset index.
    pub(crate) fn compare_fingerprint(&self,name:&str,budget:&mut u64,cancel:&AtomicBool)->Result<(u64,String)>{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        if !self.ready.files.contains(name){bail!("Not in vanilla catalog");}
        let path=joined(&self.folder().join("jar_assets"),name)?;
        match fs::metadata(&path){
            Ok(meta)=>{
                if !meta.is_file(){bail!("Not a regular file");}
                let size=meta.len();
                if size>64*1024*1024||size>*budget{bail!("Comparison byte limit");}
                let mut f=fs::File::open(&path)?;let mut hash=Sha1::new();let mut read=0u64;let mut block=[0u8;64*1024];
                while read<size{
                    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
                    let cap=(size-read).min(block.len() as u64)as usize;
                    let n=f.read(&mut block[..cap])?;if n==0{bail!("File changed during comparison");}
                    read+=n as u64;*budget-=n as u64;hash.update(&block[..n]);
                }
                if f.read(&mut block[..1])?!=0||f.metadata()?.len()!=size{bail!("File changed during comparison");}
                if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
                Ok((size,format!("{:x}",hash.finalize())))
            },
            Err(e) if e.kind()==io::ErrorKind::NotFound=>{
                let a=self.ready.index.get(name).context("Extracted asset missing")?;
                self.object_path(a)?;Ok((a.size,a.hash.clone()))
            },
            Err(e)=>Err(e.into()),
        }
    }
    pub fn prepare(mut self,v:&Version,full:bool,cancel:&AtomicBool,progress:&Progress<'_>)->Result<Self> {
        if v.id!=self.version {bail!("Version mismatch");} let c=client()?; let folder=self.folder();
        if self.ready.files.is_empty() {
            progress("Downloading version metadata".into()); let meta=folder.join("version-meta.json"); fetch(&c,&v.url,&meta,v.sha1.as_deref(),None,cancel)?; let data:Value=read_json(&meta)?;
            let dl=&data["downloads"]["client"]; let jar=folder.join("client.jar"); progress("Downloading and verifying client JAR".into());
            fetch(&c,dl["url"].as_str().context("No client JAR")?,&jar,dl["sha1"].as_str(),dl["size"].as_u64(),cancel)?;
            let mut zip=ZipArchive::new(fs::File::open(&jar)?)?; let mut ready=Ready::default();
            let info:Value=zip.by_name("version.json").ok().and_then(|mut f|{let mut b=Vec::new(); f.read_to_end(&mut b).ok()?; serde_json::from_slice(&b).ok()}).unwrap_or(Value::Null);
            ready.format=resource_format(&info,&v.id);
            progress("Extracting base resources".into());
            for i in 0..zip.len() { if cancel.load(Ordering::Relaxed){bail!("Cancelled");} let mut f=zip.by_index(i)?; let name=f.name().to_owned(); if f.is_dir() || !name.starts_with("assets/"){continue;} let p=joined(&folder.join("jar_assets"),&name)?; let mut b=Vec::new(); f.read_to_end(&mut b)?; atomic(&p,&b)?; ready.files.insert(name); }
            if let Some(url)=data["assetIndex"]["url"].as_str() { progress("Downloading external asset index".into()); let p=folder.join("asset-index.json"); let ai=&data["assetIndex"]; fetch(&c,url,&p,ai["sha1"].as_str(),ai["size"].as_u64(),cancel)?; let raw:Value=read_json(&p)?; if let Some(obj)=raw["objects"].as_object(){for (key,val) in obj { let name=if key.starts_with("minecraft/")||key.starts_with("realms/"){format!("assets/{key}")}else{format!("assets/minecraft/{key}")}; safe_path(&name)?; let a:Asset=serde_json::from_value(val.clone())?; self.object_path(&a)?; ready.files.insert(name.clone()); ready.index.insert(name,a); }} }
            if ready.files.is_empty(){bail!("No resource-pack assets found; very old versions are unsupported");} write_json(&folder.join("ready.json"),&ready)?; self.ready=Arc::new(ready);
        }
        if full { let total=self.ready.index.len(); let done=AtomicUsize::new(0); let pool=rayon::ThreadPoolBuilder::new().num_threads(8).build()?; pool.install(||self.ready.index.par_iter().try_for_each(|(name,a)| -> Result<()> { if self.folder().join("jar_assets").join(safe_path(name)?).is_file(){return Ok(());} let p=self.object_path(a)?; fetch(&c,&format!("{OBJECTS}/{}/{}",&a.hash[..2],a.hash),&p,Some(&a.hash),Some(a.size),cancel)?; let n=done.fetch_add(1,Ordering::Relaxed)+1; if n%32==0 || n==total {progress(format!("External assets {n}/{total}"));} Ok(()) }))?; }
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");} progress(format!("Ready: {} resources",self.ready.files.len())); Ok(self)
    }
}
fn resource_format(v:&Value,version:&str)->Option<(u32,u32)> {
    let n=|x:&Value| x.as_u64().and_then(|n|u32::try_from(n).ok());
    let p=&v["pack_version"];
    if let Some(major)=n(&p["resource_major"]){return Some((major,n(&p["resource_minor"]).unwrap_or(0)))}
    let r=p.get("resource").unwrap_or(&v["resource_pack_version"]);
    if let Some(major)=n(r){return Some((major,n(&v["resource_pack_version_minor"]).unwrap_or(0)))}
    if let Some(major)=n(&r["major"]){return Some((major,n(&r["minor"]).unwrap_or(0)))}
    if let Some(a)=r.as_array(){if a.len()==2{return Some((n(&a[0])?,n(&a[1])?))}}
    let parts:Vec<_>=version.split('.').collect(); if !(2..=3).contains(&parts.len()) || parts[0]!="1" {return None;} let a=parts[1].parse::<u32>().ok()?; let b=if parts.len()==3{parts[2].parse::<u32>().ok()?}else{0};
    let major=match a {6..=8=>1,9..=10=>2,11..=12=>3,13..=14=>4,15=>5,16=>if b<=1{5}else{6},17=>7,18=>8,19=>match b{0..=2=>9,3=>12,4=>13,_=>return None},20=>match b{0..=1=>15,2=>18,3..=4=>22,5..=6=>32,_=>return None},21=>match b{0..=1=>34,2..=3=>42,4=>46,5=>55,6=>63,7..=8=>64,_=>return None},_=>return None}; Some((major,0))
}
// Minecraft 1.21.9+ supports exact major/minor bounds and integer shorthand.
// Validate the top-level pack version declaration, not game-specific content.
fn pack_bound(v:&Value,upper:bool)->Result<(u32,u32)>{
    let number=|x:&Value|x.as_u64().filter(|&n|n<=i32::MAX as u64).map(|n|n as u32).context("Pack version must be a nonnegative 32-bit integer");
    let (major,minor)=if let Some(a)=v.as_array(){
        match a.as_slice(){
            [major] => (number(major)?,if upper{i32::MAX as u32}else{0}),
            [major,minor] => (number(major)?,number(minor)?),
            _ => bail!("Pack version must contain one or two integers"),
        }
    }else{(number(v)?,if upper{i32::MAX as u32}else{0})};
    if major==0{bail!("Pack major version must be positive");}
    Ok((major,minor))
}
// Legacy inclusive ranges (supported_formats and overlay formats) use the same syntax.
fn legacy_pack_range(value:&Value)->Result<(u32,u32)>{
    let number=|v:&Value|v.as_u64().filter(|&n|n>0&&n<=i32::MAX as u64).map(|n|n as u32).context("Legacy pack format must be a positive 32-bit integer");
    let (lo,hi)=if let Some(a)=value.as_array(){
        match a.as_slice(){[lo,hi]=>(number(lo)?,number(hi)?),_=>bail!("Legacy format range array must have two bounds")}
    }else if let Some(o)=value.as_object(){
        (number(o.get("min_inclusive").context("Missing min_inclusive")?)?,number(o.get("max_inclusive").context("Missing max_inclusive")?)?)
    }else{
        let n=number(value)?;(n,n)
    };
    if lo>hi{bail!("Reversed legacy format range");}
    Ok((lo,hi))
}
// A modern pack must declare modern bounds for every overlay. The legacy
// formats field is required on ALL entries if ANY overlay targets an old
// resource-pack format, independently of the top-level pack's lower bound.
fn validate_overlay_metadata(value:&Value,modern:bool)->Result<()>{
    let Some(overlays)=value.get("overlays") else{return Ok(());};
    let entries=overlays.as_object().context("overlays must be an object")?
        .get("entries").and_then(Value::as_array).context("overlays.entries must be an array")?;
    let mut requires_legacy=!modern;
    for (index,entry) in entries.iter().enumerate(){
        let result=(||->Result<()>{
            let e=entry.as_object().context("Overlay entry must be an object")?;
            let directory=e.get("directory").and_then(Value::as_str).context("Missing overlay directory")?;
            if directory.is_empty()||!directory.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b"_-".contains(&b)){
                bail!("Invalid overlay directory name");
            }
            // Packsmith additionally requires portable, safe filesystem paths.
            safe_path(directory)?;
            if let Some(formats)=e.get("formats"){legacy_pack_range(formats).context("Invalid overlay formats")?;}
            match (e.get("min_format"),e.get("max_format")){
                (Some(min),Some(max))=>{
                    let lo=pack_bound(min,false)?;let hi=pack_bound(max,true)?;
                    if lo>hi{bail!("Reversed overlay format range");}
                    requires_legacy|=lo.0<65;
                }
                (None,None) if !modern=>{},
                _=>bail!("Both overlay min_format and max_format are required"),
            }
            Ok(())
        })();
        result.with_context(||format!("overlays.entries[{index}]"))?;
    }
    for (index,entry) in entries.iter().enumerate(){
        let has_legacy=entry.get("formats").is_some();
        if requires_legacy&&!has_legacy{bail!("overlays.entries[{index}]: legacy formats required on every overlay");}
        if !requires_legacy&&has_legacy{bail!("overlays.entries[{index}]: modern-only overlays must not declare formats");}
    }
    Ok(())
}
pub(crate) fn validate_pack_metadata(value:&Value)->Result<()>{
    let p=value.get("pack").and_then(Value::as_object).context("Missing pack object")?;
    if p.get("description").is_none_or(Value::is_null){bail!("Missing pack description");}
    let legacy=p.get("pack_format");
    if let Some(v)=legacy{if !v.as_u64().is_some_and(|n|n>0&&n<=i32::MAX as u64){bail!("Invalid pack_format");}}
    if let Some(value)=p.get("supported_formats"){
        let (lo,hi)=legacy_pack_range(value).context("Invalid supported_formats")?;
        let major=legacy.and_then(Value::as_u64).context("supported_formats requires pack_format")?;
        if !(lo as u64..=hi as u64).contains(&major){bail!("supported_formats must contain pack_format");}
    }
    match (p.get("min_format"),p.get("max_format")){
        (None,None)=>{
            let major=legacy.and_then(Value::as_u64).context("Missing pack_format or modern format range")?;
            if major>=65{bail!("Modern resource packs require min_format and max_format");}
        }
        (Some(min),Some(max))=>{
            let lo=pack_bound(min,false)?;let hi=pack_bound(max,true)?;
            if lo>hi{bail!("Reversed resource pack format range");}
            if lo.0<65{
                if legacy.is_none()||p.get("supported_formats").is_none_or(Value::is_null){bail!("Legacy-compatible modern ranges require pack_format and supported_formats");}
            }else if p.contains_key("supported_formats"){bail!("Modern-only ranges must not declare supported_formats");}
        }
        _=>bail!("Both min_format and max_format are required"),
    }
    validate_overlay_metadata(value,p.contains_key("min_format"))?;
    Ok(())
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum DeclaredSupport{
    Included,Outside,UnknownTarget,MissingDeclaration,
}
// Compare only the format declaration understood by the selected generation.
// Do not infer runtime compatibility, or silently widen a legacy range.
pub(crate) fn declared_pack_support(value:&Value,target:Option<(u32,u32)>)->Result<DeclaredSupport>{
    validate_pack_metadata(value)?;
    use DeclaredSupport::*;
    let Some((major,minor))=target.filter(|&(major,minor)|major>0&&major<=i32::MAX as u32&&minor<=i32::MAX as u32&&(major>=65||minor==0)) else{return Ok(UnknownTarget);};
    let p=&value["pack"];
    let included=if major>=65{
        let (Some(lo),Some(hi))=(p.get("min_format"),p.get("max_format"))else{return Ok(MissingDeclaration);};
        (pack_bound(lo,false)?..=pack_bound(hi,true)?).contains(&(major,minor))
    }else{
        let Some(primary)=p.get("pack_format").and_then(Value::as_u64)else{return Ok(MissingDeclaration);};
        // supported_formats was introduced in resource format 18; older
        // clients only recognize the primary integer declaration.
        if major>=18{
            if let Some(range)=p.get("supported_formats"){
                let (lo,hi)=legacy_pack_range(range)?;
                (lo..=hi).contains(&major)
            }else{primary==major as u64}
        }else{primary==major as u64}
    };
    Ok(if included{Included}else{Outside})
}
pub fn metadata(format:(u32,u32),name:&str)->Value {if format.0>=65 {json!({"pack":{"description":name,"min_format":[format.0,format.1],"max_format":[format.0,format.1]}})}else{json!({"pack":{"description":name,"pack_format":format.0}})}}
// Keep the backup outside the temporary staging directory so a process crash
// or a failed rollback cannot cause its automatic deletion.
fn import_backup(dir: &Path) -> PathBuf {
    dir.join(".packsmith-import-backup")
}
fn check_import_backup(dir: &Path) -> Result<()> {
    let backup = import_backup(dir);
    match fs::symlink_metadata(&backup) {
        Ok(_) => bail!("Unresolved ZIP import backup at {}. Close Packsmith and inspect the pack and backup before reopening.", backup.display()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum ImportRecovery { MissingPack, BothPresent }
// Only a missing live pack can be restored automatically after confirmation.
// Any existing destination (including an empty directory or a link) blocks it.
pub(crate) fn inspect_import_recovery(dir:&Path)->Result<Option<ImportRecovery>>{
    let backup=import_backup(dir);
    let meta=match fs::symlink_metadata(&backup){
        Ok(m)=>m,Err(e) if e.kind()==io::ErrorKind::NotFound=>return Ok(None),Err(e)=>return Err(e.into()),
    };
    let root=fs::symlink_metadata(dir)?;
    anyhow::ensure!(root.is_dir()&&!link_like(&root),"Recovery project root must be an ordinary directory");
    anyhow::ensure!(meta.is_dir()&&!link_like(&meta),"Import backup must be an ordinary directory");
    match fs::symlink_metadata(dir.join("pack")){
        Ok(_)=>return Ok(Some(ImportRecovery::BothPresent)),
        Err(e) if e.kind()==io::ErrorKind::NotFound=>{},
        Err(e)=>return Err(e.into()),
    }
    // Validate the project and backup before offering restoration. Do not
    // follow links or parse arbitrary large metadata files on the UI thread.
    let read_metadata=|path:&Path|->Result<Vec<u8>>{
        let m=fs::symlink_metadata(path)?;
        anyhow::ensure!(m.is_file()&&!link_like(&m)&&m.len()<=1024*1024,"Invalid or oversized recovery metadata");
        let mut bytes=Vec::new();
        fs::File::open(path)?.take(1024*1024+1).read_to_end(&mut bytes)?;
        anyhow::ensure!(bytes.len()<=1024*1024,"Recovery metadata too large");
        Ok(bytes)
    };
    let bytes=read_metadata(&dir.join(".packsmith.json"))?;
    let project:ProjectMeta=serde_json::from_slice(bytes.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&bytes))?;
    anyhow::ensure!(!project.name.trim().is_empty()&&safe_path(&project.version)?.components().count()==1,"Invalid project metadata");
    animation_pair::check_clear(dir)?;
    let bytes=read_metadata(&backup.join("pack.mcmeta"))?;
    let pack:Value=serde_json::from_slice(bytes.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&bytes))?;
    validate_pack_metadata(&pack)?;
    for (index,entry) in WalkDir::new(&backup).follow_links(false).into_iter().enumerate(){
        anyhow::ensure!(index<100_000,"Backup contains too many entries for guided recovery");
        let entry=entry?;
        let m=fs::symlink_metadata(entry.path())?;
        anyhow::ensure!(!link_like(&m)&&(m.is_file()||m.is_dir()),"Unsupported linked or special backup entry");
        let relative=entry.path().strip_prefix(&backup)?;
        if !relative.as_os_str().is_empty(){
            let name=relative.to_str().context("Non-UTF-8 backup path")?.replace('\\',"/");
            safe_path(&name)?;
        }
    }
    Ok(Some(ImportRecovery::MissingPack))
}
pub(crate) fn restore_import_backup(dir:&Path)->Result<()>{
    anyhow::ensure!(inspect_import_recovery(dir)?==Some(ImportRecovery::MissingPack),"Only a validated backup with a missing pack can be restored");
    // Recheck vacancy immediately before rename. Like import itself, this
    // assumes no concurrent external filesystem changes to the project.
    match fs::symlink_metadata(dir.join("pack")){
        Err(e) if e.kind()==io::ErrorKind::NotFound=>{},
        Err(e)=>return Err(e.into()),
        Ok(_)=>bail!("Pack destination appeared; recovery refused"),
    }
    fs::rename(import_backup(dir),dir.join("pack")).context("Restore import backup")?;
    Ok(())
}
fn copy_pack_tree(source: &Path, target: &Path) -> Result<()> {
    for entry in WalkDir::new(source).follow_links(false) {
        let entry = entry?;
        let meta = fs::symlink_metadata(entry.path())?;
        if link_like(&meta) {
            bail!("Linked pack entry is not supported: {}", entry.path().display());
        }
        let relative = entry.path().strip_prefix(source)?;
        if relative.as_os_str().is_empty() {
            if !meta.is_dir() { bail!("Pack root must be a directory"); }
            fs::create_dir_all(target)?;
            continue;
        }
        let name = relative.to_str().context("Non-UTF-8 pack path")?.replace('\\', "/");
        let dest = joined(target, &name)?;
        if meta.is_dir() {
            fs::create_dir_all(&dest)?;
        } else if meta.is_file() {
            fs::copy(entry.path(), &dest)?;
        } else {
            bail!("Unsupported pack entry: {name}");
        }
    }
    Ok(())
}
#[derive(Clone, Debug, Serialize, Deserialize)] pub struct ProjectMeta {pub name:String,pub version:String}
#[derive(Clone, Debug)] pub struct Project {pub dir:PathBuf,pub meta:ProjectMeta,pub vanilla:Vanilla}
impl Project {
    pub fn open(dir:PathBuf,cache:&Path)->Result<Self>{check_import_backup(&dir)?;let meta:ProjectMeta=read_json(&dir.join(".packsmith.json"))?; let vanilla=Vanilla::open(cache,&meta.version)?; animation_pair::recover(&dir)?; Ok(Self{dir,meta,vanilla})}
    pub fn create(dir:PathBuf,name:String,vanilla:Vanilla,format:(u32,u32))->Result<Self>{if dir.exists()&&fs::read_dir(&dir)?.next().is_some(){bail!("Select an empty project folder");} if name.trim().is_empty(){bail!("Project name is required");} let meta=ProjectMeta{name,version:vanilla.version.clone()}; write_json(&dir.join("pack/pack.mcmeta"),&metadata(format,&meta.name))?; write_json(&dir.join(".packsmith.json"),&meta)?; Ok(Self{dir,meta,vanilla})}
    pub fn pack(&self)->PathBuf{self.dir.join("pack")}
    pub fn has_override(&self,name:&str)->Result<bool>{
        animation_pair::check_clear(&self.dir)?;
        Ok(joined(&self.pack(),name)?.is_file())
    }
    pub fn sound_draft_path(&self,name:&str,source:&[u8],automatic:bool)->Result<PathBuf>{
        check_import_backup(&self.dir)?;animation_pair::check_clear(&self.dir)?;
        safe_path(name)?;
        if !name.starts_with("assets/")||name.split('/').nth(2)!=Some("sounds")||!name.ends_with(".ogg"){bail!("Sound recovery requires an OGG resource");}
        let key=format!("{:x}",Sha1::digest(name.as_bytes()));
        let fingerprint=format!("{:x}",Sha1::digest(source));
        let suffix=if automatic{"auto.pcm"}else{"pcm"};
        joined(&self.dir,&format!(".packsmith-sound-drafts/{key}/{fingerprint}.{suffix}"))
    }
    pub fn gui_workspace_path(&self)->Result<PathBuf>{
        check_import_backup(&self.dir)?;animation_pair::check_clear(&self.dir)?;
        joined(&self.dir,".packsmith-gui-workspace.json")
    }
    pub fn palette_path(&self)->Result<PathBuf>{
        check_import_backup(&self.dir)?;
        joined(&self.dir,".packsmith-palette.json")
    }
    // Includes catalogued vanilla assets and disk-only overrides. Errors are not treated as absence.
    pub fn pbr_resource_exists(&self,name:&str)->Result<bool>{
        check_import_backup(&self.dir)?;animation_pair::check_clear(&self.dir)?;
        let path=joined(&self.pack(),name)?;
        match fs::symlink_metadata(&path){
            Ok(_)=>Ok(true),
            Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(self.vanilla.ready.files.contains(name)||self.vanilla.local(name).is_some()),
            Err(e)=>Err(e.into()),
        }
    }
    pub fn create_pbr_companion(&self,source:&str,suffix:&str,saved:&[u8],im:&image::RgbaImage)->Result<String>{
        let name=pbr_companion_name(source,suffix)?;
        if self.pbr_resource_exists(&name)?||self.pbr_resource_exists(&format!("{name}.mcmeta"))?{bail!("Companion or its animation metadata already exists");}
        self.validate_pbr_source(source,saved,im)?;
        let path=joined(&self.pack(),&name)?;
        let parent=path.parent().context("Missing companion directory")?;
        fs::create_dir_all(parent)?;
        let mut temp=tempfile::NamedTempFile::new_in(parent)?;
        image::DynamicImage::ImageRgba8(im.clone()).write_to(temp.as_file_mut(),image::ImageFormat::Png)?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(&path)?;
        Ok(name)
    }
    fn validate_pbr_source(&self,source:&str,saved:&[u8],im:&image::RgbaImage)->Result<()>{
        if self.pbr_resource_exists(&format!("{source}.mcmeta"))?{bail!("Animated source requires frame-aware generation");}
        self.validate_pbr_source_png(source,saved,im)
    }
    fn validate_pbr_source_png(&self,source:&str,saved:&[u8],im:&image::RgbaImage)->Result<()>{
        check_import_backup(&self.dir)?;animation_pair::check_clear(&self.dir)?;
        let local=self.local(source).context("Saved source PNG is not locally available")?;
        let f=fs::File::open(local)?;
        if !f.metadata()?.is_file()||f.metadata()?.len()!=saved.len()as u64{bail!("Saved source changed; reopen texture");}
        let mut current=Vec::new();f.take(saved.len()as u64+1).read_to_end(&mut current)?;
        if current!=saved{bail!("Saved source changed; reopen texture");}
        let dims=image::ImageReader::with_format(io::Cursor::new(saved),image::ImageFormat::Png).into_dimensions()?;
        if dims!=im.dimensions()||im.width()==0||im.height()==0||im.width() as u64*im.height() as u64>1024*1024{bail!("Invalid companion dimensions");}
        Ok(())
    }
    fn pbr_animation_metadata(&self,source:&str,expected:&Value,im:&image::RgbaImage)->Result<Vec<u8>>{
        let name=format!("{source}.mcmeta");
        if !self.pbr_resource_exists(&name)?{bail!("Source animation metadata missing");}
        let path=self.local(&name).context("Source animation metadata is not locally available")?;
        let f=fs::File::open(path)?;
        let m=f.metadata()?;
        if !m.is_file()||m.len()>1024*1024{bail!("Invalid source metadata file");}
        let mut bytes=vec![];f.take(1024*1024+1).read_to_end(&mut bytes)?;
        if bytes.len()>1024*1024{bail!("Source animation metadata exceeds 1 MiB");}
        let actual:Value=serde_json::from_slice(bytes.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&bytes))?;
        if &actual!=expected{bail!("Source animation metadata changed; reload PBR settings");}
        crate::animation::Animation::parse(&actual,im.width(),im.height())?.context("Missing animation section")?;
        Ok(bytes)
    }
    pub fn create_animated_pbr_companion(&self,source:&str,suffix:&str,saved:&[u8],expected_meta:&Value,im:&image::RgbaImage)->Result<String>{
        let name=pbr_companion_name(source,suffix)?;
        if self.pbr_resource_exists(&name)?||self.pbr_resource_exists(&format!("{name}.mcmeta"))?{bail!("Companion or its metadata already exists");}
        self.validate_pbr_source_png(source,saved,im)?;
        let metadata=self.pbr_animation_metadata(source,expected_meta,im)?;
        let mut png=io::Cursor::new(vec![]);
        image::DynamicImage::ImageRgba8(im.clone()).write_to(&mut png,image::ImageFormat::Png)?;
        self.validate_pbr_source_png(source,saved,im)?;
        if self.pbr_animation_metadata(source,expected_meta,im)?!=metadata{bail!("Source animation metadata changed during preparation");}
        if self.pbr_resource_exists(&name)?||self.pbr_resource_exists(&format!("{name}.mcmeta"))?{bail!("Companion or its metadata already exists");}
        animation_pair::save_new(&self.dir,&name,&png.into_inner(),&metadata)?;
        Ok(name)
    }
    pub fn read_pbr_override_meta(&self,name:&str)->Result<Option<Vec<u8>>>{
        let result=self.read_pbr_override(&format!("{name}.mcmeta"))?;
        if result.as_ref().is_some_and(|v|v.len()>1024*1024){bail!("Companion metadata exceeds 1 MiB");}
        Ok(result)
    }
    pub fn update_animated_pbr_companion(&self,source:&str,suffix:&str,saved:&[u8],expected_source_meta:&Value,expected_png:&[u8],expected_meta:&[u8],im:&image::RgbaImage)->Result<PathBuf>{
        let name=pbr_companion_name(source,suffix)?;
        self.validate_pbr_source_png(source,saved,im)?;
        let metadata=self.pbr_animation_metadata(source,expected_source_meta,im)?;
        let current=self.read_pbr_override(&name)?.context("Only project PNG overrides may be updated")?;
        let current_meta=self.read_pbr_override_meta(&name)?.context("Only project metadata overrides may be updated")?;
        if current!=expected_png||current_meta!=expected_meta{bail!("Companion pair changed; inspect again");}
        let dims=image::ImageReader::with_format(io::Cursor::new(&current),image::ImageFormat::Png).into_dimensions()?;
        if dims!=im.dimensions(){bail!("Existing companion dimensions differ");}
        image::load_from_memory_with_format(&current,image::ImageFormat::Png)?;
        let old_root:Value=serde_json::from_slice(current_meta.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&current_meta))?;
        crate::animation::Animation::parse(&old_root,dims.0,dims.1)?.context("Existing companion has no animation section")?;
        let mut png=io::Cursor::new(vec![]);
        image::DynamicImage::ImageRgba8(im.clone()).write_to(&mut png,image::ImageFormat::Png)?;
        let key=format!("{:x}",Sha1::digest(name.as_bytes()));
        let mut h=Sha1::new();h.update((current.len()as u64).to_le_bytes());h.update(&current);h.update(&current_meta);
        let version=format!("{:x}",h.finalize());
        let base=format!(".packsmith-pbr-backups/{key}/pairs/{version}");
        for (file,bytes) in [("texture.png",current.as_slice()),("texture.png.mcmeta",current_meta.as_slice())]{
            let relative=format!("{base}/{file}");
            let path=joined(&self.dir,&relative)?;
            let parent=path.parent().context("Missing backup directory")?;
            fs::create_dir_all(parent)?;
            let mut t=tempfile::NamedTempFile::new_in(parent)?;
            t.write_all(bytes)?;t.as_file().sync_all()?;
            match t.persist_noclobber(&path){
                Ok(_)=>{},
                Err(e) if e.error.kind()==io::ErrorKind::AlreadyExists=>{
                    if read_pbr_bytes(&joined(&self.dir,&relative)?)?!=bytes{bail!("Existing pair backup differs");}
                },
                Err(e)=>return Err(e.into()),
            }
        }
        self.validate_pbr_source_png(source,saved,im)?;
        if self.pbr_animation_metadata(source,expected_source_meta,im)?!=metadata{bail!("Source metadata changed during preparation");}
        if self.read_pbr_override(&name)?.as_deref()!=Some(expected_png)||self.read_pbr_override_meta(&name)?.as_deref()!=Some(expected_meta){bail!("Companion pair changed during preparation");}
        animation_pair::replace_checked(&self.dir,&name,&png.into_inner(),&metadata,expected_png,expected_meta)?;
        joined(&self.dir,&base)
    }
    pub fn read_pbr_override(&self,name:&str)->Result<Option<Vec<u8>>>{
        check_import_backup(&self.dir)?;animation_pair::check_clear(&self.dir)?;
        let path=joined(&self.pack(),name)?;
        match fs::symlink_metadata(&path){
            Ok(m) if m.is_file()=>Ok(Some(read_pbr_bytes(&path)?)),
            Ok(_)=>bail!("Companion is not a regular file"),
            Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(None),
            Err(e)=>Err(e.into()),
        }
    }
    pub fn update_pbr_companion(&self,source:&str,suffix:&str,saved:&[u8],expected:&[u8],im:&image::RgbaImage)->Result<PathBuf>{
        let name=pbr_companion_name(source,suffix)?;
        self.validate_pbr_source(source,saved,im)?;
        if self.pbr_resource_exists(&format!("{name}.mcmeta"))?{bail!("Animated companion update is unsupported");}
        let current=self.read_pbr_override(&name)?.context("Only project overrides may be updated")?;
        if current!=expected{bail!("Companion changed; inspect again");}
        let dims=image::ImageReader::with_format(io::Cursor::new(&current),image::ImageFormat::Png).into_dimensions()?;
        if dims!=im.dimensions(){bail!("Existing companion dimensions differ");}
        // Decode bounded original before backup/publication; corrupt input is not replaceable here.
        image::load_from_memory_with_format(&current,image::ImageFormat::Png)?;
        let target=joined(&self.pack(),&name)?;
        let parent=target.parent().context("Missing companion directory")?;
        let mut temp=tempfile::NamedTempFile::new_in(parent)?;
        image::DynamicImage::ImageRgba8(im.clone()).write_to(temp.as_file_mut(),image::ImageFormat::Png)?;
        temp.as_file().sync_all()?;
        let key=format!("{:x}",Sha1::digest(name.as_bytes()));
        let version=format!("{:x}",Sha1::digest(&current));
        let backup=joined(&self.dir,&format!(".packsmith-pbr-backups/{key}/{version}.png"))?;
        let bparent=backup.parent().context("Missing backup directory")?;
        fs::create_dir_all(bparent)?;
        let mut b=tempfile::NamedTempFile::new_in(bparent)?;
        b.write_all(&current)?;b.as_file().sync_all()?;
        match b.persist_noclobber(&backup){
            Ok(_)=>{},
            Err(e) if e.error.kind()==io::ErrorKind::AlreadyExists=>{
                // Recheck the guarded path; never accept a mismatched existing backup.
                joined(&self.dir,&format!(".packsmith-pbr-backups/{key}/{version}.png"))?;
                if read_pbr_bytes(&backup)?!=current{bail!("Existing PBR backup differs");}
            },
            Err(e)=>return Err(e.into()),
        }
        self.validate_pbr_source(source,saved,im)?;
        if self.pbr_resource_exists(&format!("{name}.mcmeta"))?||self.read_pbr_override(&name)?.as_deref()!=Some(expected){bail!("Companion changed during preparation; inspect again");}
        temp.persist(joined(&self.pack(),&name)?)?;
        Ok(backup)
    }
    pub fn pbr_path(&self,name:&str,version:&str)->Result<PathBuf>{
        check_import_backup(&self.dir)?;animation_pair::check_clear(&self.dir)?;
        safe_path(name)?;
        if !name.starts_with("assets/")||name.split('/').nth(2)!=Some("textures")||!name.ends_with(".png"){bail!("PBR storage requires a texture PNG");}
        if version.len()!=40||!version.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)){bail!("Invalid PBR source fingerprint");}
        let key=format!("{:x}",Sha1::digest(name.as_bytes()));
        joined(&self.dir,&format!(".packsmith-pbr/{key}/{version}.json"))
    }
    pub fn layer_path(&self,name:&str,png:&[u8])->Result<PathBuf>{
        check_import_backup(&self.dir)?;animation_pair::check_clear(&self.dir)?;
        safe_path(name)?;
        if !name.ends_with(".png"){bail!("Layer storage is only for PNG resources");}
        // Keep each PNG version separate, so an interrupted PNG save cannot
        // replace the layer data associated with the previous PNG version.
        let key=format!("{:x}",Sha1::digest(name.as_bytes()));
        let version=format!("{:x}",Sha1::digest(png));
        joined(&self.dir,&format!(".packsmith-layers/{key}/{version}.pslayers"))
    }
    pub fn overrides(&self)->Result<BTreeSet<String>> {animation_pair::check_clear(&self.dir)?;let base=self.pack();let mut names=BTreeSet::new(); if !base.exists(){return Ok(names)} for e in WalkDir::new(&base).follow_links(false){let e=e?;if e.file_type().is_file(){let n=e.path().strip_prefix(&base)?.to_string_lossy().replace('\\',"/"); joined(&base,&n)?; names.insert(n);}} Ok(names)}
    pub fn local(&self,n:&str)->Option<PathBuf>{animation_pair::check_clear(&self.dir).ok()?;let p=joined(&self.pack(),n).ok()?;if p.is_file(){Some(p)}else{self.vanilla.local(n)}}
    pub fn read(&self,n:&str,cancel:&AtomicBool)->Result<Vec<u8>>{animation_pair::check_clear(&self.dir)?;let p=joined(&self.pack(),n)?; Ok(fs::read(if p.is_file(){p}else{self.vanilla.get(n,cancel)?})?)}
    /// Reject links and non-UTF8 paths instead of silently omitting them from full exports.
    pub(crate) fn migration_export_names(&self,cancel:&AtomicBool)->Result<BTreeSet<String>>{
        check_import_backup(&self.dir)?;animation_pair::check_clear(&self.dir)?;
        let base=self.pack();let mut names=BTreeSet::new();
        for e in WalkDir::new(&base).follow_links(false){
            if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
            let e=e?;let m=fs::symlink_metadata(e.path())?;
            if link_like(&m){bail!("Linked pack path is not supported");}
            if m.is_dir(){continue;}
            if !m.is_file(){bail!("Non-regular pack entry");}
            let relative=e.path().strip_prefix(&base)?.to_str().context("Non-UTF8 pack path")?;
            #[cfg(not(windows))]
            if relative.contains('\\'){bail!("Backslash in pack filename");}
            let n=relative.replace('\\',"/");
            safe_path(&n)?;if !names.insert(n){bail!("Duplicate pack path");}
            if names.len()>200_000{bail!("Pack path limit");}
        }
        Ok(names)
    }
    /// Bound full saved-pack content fingerprint; never read vanilla or follow linked paths.
    pub(crate) fn migration_stamp(&self,names:&BTreeSet<String>,cancel:&AtomicBool)->Result<String>{
        check_import_backup(&self.dir)?;animation_pair::check_clear(&self.dir)?;
        if names.len()>200_000{bail!("Pack fingerprint path limit");}
        let mut left=512u64*1024*1024;let mut hash=Sha1::new();let mut block=[0u8;64*1024];
        for n in names{
            if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
            let path=joined(&self.pack(),n)?;let mut f=fs::File::open(path)?;let m=f.metadata()?;
            let size=m.len();if !m.is_file()||size>left{bail!("Pack fingerprint byte limit");}
            hash.update((n.len()as u64).to_le_bytes());hash.update(n.as_bytes());hash.update(size.to_le_bytes());
            let mut remain=size;
            while remain>0{
                if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
                let cap=remain.min(block.len()as u64)as usize;let count=f.read(&mut block[..cap])?;
                if count==0{bail!("File changed during fingerprint");}
                remain-=count as u64;left-=count as u64;hash.update(&block[..count]);
            }
            if f.read(&mut block[..1])?!=0||f.metadata()?.len()!=size{bail!("File changed during fingerprint");}
        }
        if &self.overrides()?!=names{bail!("Saved file list changed");}
        Ok(format!("{:x}",hash.finalize()))
    }
    pub(crate) fn read_override_bounded(&self,n:&str,limit:u64,cancel:&AtomicBool)->Result<Vec<u8>>{
        check_import_backup(&self.dir)?;animation_pair::check_clear(&self.dir)?;
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        let f=fs::File::open(joined(&self.pack(),n)?)?;
        let m=f.metadata()?;if !m.is_file()||m.len()>limit{bail!("Override exceeds limit or is not a file");}
        let mut b=vec![];f.take(limit+1).read_to_end(&mut b)?;
        if b.len()as u64>limit||cancel.load(Ordering::Relaxed){bail!("Override read limit or cancellation");}Ok(b)
    }
    pub fn read_bounded(&self,n:&str,limit:u64,cancel:&AtomicBool)->Result<Vec<u8>>{
        check_import_backup(&self.dir)?;animation_pair::check_clear(&self.dir)?;
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        let path=joined(&self.pack(),n)?;
        let path=if path.is_file(){path}else{
            if self.vanilla.ready.index.get(n).is_some_and(|a|a.size>limit){bail!("Resource exceeds preview size limit");}
            self.vanilla.get(n,cancel)?
        };
        let f=fs::File::open(path)?;let meta=f.metadata()?;
        if !meta.is_file()||meta.len()>limit{bail!("Resource exceeds preview size limit");}
        let mut b=Vec::new();f.take(limit+1).read_to_end(&mut b)?;
        if b.len()as u64>limit||cancel.load(Ordering::Relaxed){bail!("Resource exceeded limit or was cancelled");}
        Ok(b)
    }
    pub fn save_animation_pair(&self,n:&str,png:&[u8],meta:&[u8])->Result<()>{check_import_backup(&self.dir)?;animation_pair::save(&self.dir,n,png,meta)}
    pub fn save(&self,n:&str,b:&[u8])->Result<()>{check_import_backup(&self.dir)?;animation_pair::check_clear(&self.dir)?;atomic(&joined(&self.pack(),n)?,b)}
    pub fn revert(&self,n:&str)->Result<()>{check_import_backup(&self.dir)?;animation_pair::check_clear(&self.dir)?;if n=="pack.mcmeta"{bail!("Pack metadata cannot be removed");} let p=joined(&self.pack(),n)?;if p.is_file(){fs::remove_file(p)?;}Ok(())}
    pub fn export(&self,out:&Path)->Result<()> {check_import_backup(&self.dir)?;animation_pair::check_clear(&self.dir)?;let names=self.overrides()?; if !names.contains("pack.mcmeta"){bail!("Missing pack.mcmeta");} let meta:Value=read_json(&self.pack().join("pack.mcmeta"))?;validate_pack_metadata(&meta).context("Invalid pack metadata")?; for n in &names{let path=joined(&self.pack(),n)?;if n.ends_with(".json")||n.ends_with(".mcmeta"){let _:Value=read_json(&path).with_context(||n.clone())?;} if n.ends_with(".png"){image::open(&path).with_context(||n.clone())?;} if n.starts_with("assets/")&&!n.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b"_./-".contains(&b)){bail!("Invalid resource identifier: {n}");}}
        let parent=out.parent().filter(|p|!p.as_os_str().is_empty()).unwrap_or(Path::new(".")); if out.starts_with(self.pack())||parent.canonicalize().is_ok_and(|p|self.pack().canonicalize().is_ok_and(|pack|p.starts_with(pack))){bail!("Export outside the pack folder");}fs::create_dir_all(parent)?;let mut tmp=tempfile::NamedTempFile::new_in(parent)?;{let mut z=ZipWriter::new(tmp.as_file_mut());for n in names{z.start_file(&n,SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated))?;io::copy(&mut fs::File::open(joined(&self.pack(),&n)?)?,&mut z)?;}z.finish()?;}tmp.as_file().sync_all()?;tmp.persist(out)?;Ok(())}
    pub fn import_zip(&self, path: &Path) -> Result<()> {
        check_import_backup(&self.dir)?;animation_pair::check_clear(&self.dir)?;
        let mut z = ZipArchive::new(fs::File::open(path)?)?;
        let stage = tempfile::tempdir_in(&self.dir)?;
        let incoming = stage.path().join("incoming");
        let candidate = stage.path().join("candidate");
        fs::create_dir(&incoming)?;
        let mut names = BTreeSet::new();
        let mut total = 0u64;
        for i in 0..z.len() {
            let mut f = z.by_index(i)?;
            if f.is_dir() { continue; }
            let n = f.name().to_owned();
            safe_path(&n)?;
            if f.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
                bail!("ZIP symbolic links not allowed");
            }
            if !names.insert(n.to_ascii_lowercase()) { bail!("Duplicate ZIP path: {n}"); }
            total = total.checked_add(f.size()).context("ZIP size overflow")?;
            if total > MAX_IMPORT { bail!("ZIP exceeds 2 GiB"); }
            let p = joined(&incoming, &n)?;
            fs::create_dir_all(p.parent().context("No parent")?)?;
            let mut out = fs::File::create(p)?;
            let size = f.size();
            let copied = io::copy(&mut f.by_ref().take(size + 1), &mut out)?;
            if copied != size { bail!("ZIP size mismatch"); }
        }
        let meta: Value = read_json(&incoming.join("pack.mcmeta"))
            .context("ZIP must have pack.mcmeta at root")?;
        validate_pack_metadata(&meta).context("Invalid imported pack.mcmeta")?;

        // Build the complete merged pack before touching the live directory.
        // A conflicting directory, unreadable source, or full disk leaves it intact.
        let pack = self.pack();
        copy_pack_tree(&pack, &candidate)?;
        copy_pack_tree(&incoming, &candidate)?;
        let backup = import_backup(&self.dir);
        fs::rename(&pack, &backup).context("Could not move current pack to import backup")?;
        if let Err(swap_error) = fs::rename(&candidate, &pack) {
            if let Err(rollback_error) = fs::rename(&backup, &pack) {
                bail!("ZIP import failed: {swap_error}; rollback failed: {rollback_error}. Original pack retained at {}", backup.display());
            }
            return Err(swap_error).context("ZIP import failed; original pack restored");
        }
        fs::remove_dir_all(&backup).with_context(|| format!(
            "ZIP import committed, but backup cleanup failed at {}. Close Packsmith and inspect the backup before the next import.", backup.display()
        ))?;
        Ok(())
    }
}
#[cfg(test)] mod tests {use super::*;#[test]fn paths(){for p in ["../x","a/../x","/a","a\\b","C:/x","a//b","a/CON.png","a/x.","a/LPT1"]{assert!(safe_path(p).is_err(),"{p}");}assert!(safe_path("assets/minecraft/textures/block/stone.png").is_ok());}#[test]fn formats(){assert_eq!(resource_format(&json!({"pack_version":{"resource_major":69,"resource_minor":2}}),"x"),Some((69,2)));assert_eq!(resource_format(&Value::Null,"1.20.1"),Some((15,0)));assert_eq!(resource_format(&Value::Null,"26.9"),None);assert_eq!(metadata((69,2),"x")["pack"]["min_format"],json!([69,2]));}#[test]fn overlay_zip(){let t=tempfile::tempdir().unwrap();let cache=t.path().join("cache");let mut v=Vanilla::open(&cache,"1.20.1").unwrap();let n="assets/minecraft/lang/en_us.json";let p=v.folder().join("jar_assets").join(n);atomic(&p,b"{}").unwrap();Arc::make_mut(&mut v.ready).files.insert(n.into());let a=Project::create(t.path().join("project"),"Test".into(),v,(15,0)).unwrap();a.save(n,b"{\"test\":\"yes\"}").unwrap();assert_eq!(fs::read(&p).unwrap(),b"{}");let out=t.path().join("out.zip");a.export(&out).unwrap();a.revert(n).unwrap();assert_eq!(a.read(n,&AtomicBool::new(false)).unwrap(),b"{}");a.import_zip(&out).unwrap();assert_eq!(a.read(n,&AtomicBool::new(false)).unwrap(),b"{\"test\":\"yes\"}");}}

#[cfg(test)]
mod import_transaction_tests {
    use super::*;
    fn fixture(t: &tempfile::TempDir) -> Project {
        let v = Vanilla::open(&t.path().join("cache"), "1.20.1").unwrap();
        Project::create(t.path().join("project"), "Test".into(), v, (15, 0)).unwrap()
    }
    fn archive(path: &Path, files: &[(&str, &[u8])]) {
        let mut zip = ZipWriter::new(fs::File::create(path).unwrap());
        for (name, bytes) in files {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }
    fn png_bytes(im:&image::RgbaImage)->Vec<u8>{
        let mut out=io::Cursor::new(vec![]);image::DynamicImage::ImageRgba8(im.clone()).write_to(&mut out,image::ImageFormat::Png).unwrap();out.into_inner()
    }
    #[test]
    fn pbr_companion_names_and_rejections(){
        assert_eq!(pbr_companion_name("assets/test/textures/block/a.png","n").unwrap(),"assets/test/textures/block/a_n.png");
        assert_eq!(pbr_companion_name("assets/test/textures/item/a.png","s").unwrap(),"assets/test/textures/item/a_s.png");
        for n in ["../a.png","assets/test/models/a.png","assets/test/textures/a_n.png","assets/test/textures/A.png","assets/test/textures/.png"]{assert!(pbr_companion_name(n,"n").is_err());}
        assert!(pbr_companion_name("assets/test/textures/a.png","x").is_err());
    }
    #[test]
    fn pbr_create_exact_bytes_no_clobber_and_zip(){
        let t=tempfile::tempdir().unwrap();let p=fixture(&t);
        let n="assets/test/textures/block/a.png";let src=png_bytes(&image::RgbaImage::from_pixel(2,2,image::Rgba([7,8,9,255])));
        p.save(n,&src).unwrap();
        let data=image::RgbaImage::from_pixel(2,2,image::Rgba([123,45,67,0]));
        let name=p.create_pbr_companion(n,"s",&src,&data).unwrap();
        let path=p.pack().join(&name);assert_eq!(image::open(&path).unwrap().to_rgba8(),data);
        assert!(p.create_pbr_companion(n,"s",&src,&data).is_err());
        let out=t.path().join("pbr.zip");p.export(&out).unwrap();
        let mut z=ZipArchive::new(fs::File::open(out).unwrap()).unwrap();let mut b=vec![];z.by_name(&name).unwrap().read_to_end(&mut b).unwrap();
        assert_eq!(image::load_from_memory(&b).unwrap().to_rgba8(),data);
    }
    #[test]
    fn pbr_rejects_stale_source_animation_and_vanilla(){
        let t=tempfile::tempdir().unwrap();let mut p=fixture(&t);
        let n="assets/test/textures/block/a.png";let im=image::RgbaImage::from_pixel(2,2,image::Rgba([7,8,9,255]));let src=png_bytes(&im);p.save(n,&src).unwrap();
        assert!(p.create_pbr_companion(n,"n",b"stale",&im).is_err());
        assert!(p.create_pbr_companion(n,"n",&src,&image::RgbaImage::new(1,1)).is_err());
        p.save(&format!("{n}.mcmeta"),b"{}").unwrap();assert!(p.create_pbr_companion(n,"n",&src,&im).is_err());
        p.revert(&format!("{n}.mcmeta")).unwrap();
        let dest=pbr_companion_name(n,"n").unwrap();Arc::make_mut(&mut p.vanilla.ready).files.insert(dest.clone());
        assert!(p.create_pbr_companion(n,"n",&src,&im).is_err());
        assert!(!p.pack().join(dest).exists());
    }
    #[test]
    fn pbr_animated_pair_preserves_metadata_and_exact_rgba(){
        let t=tempfile::tempdir().unwrap();let p=fixture(&t);
        let n="assets/test/textures/block/a.png";
        let im=image::RgbaImage::from_pixel(2,4,image::Rgba([7,8,9,255]));let src=png_bytes(&im);p.save(n,&src).unwrap();
        let meta=br#"{ "animation": {"width":2,"height":2,"frametime":3,"frames":[1,{"index":0,"time":4},1],"interpolate":true}, "texture":{"blur":false} }"#;
        p.save(&format!("{n}.mcmeta"),meta).unwrap();
        let expected:Value=serde_json::from_slice(meta).unwrap();
        let data=image::RgbaImage::from_fn(2,4,|x,y|image::Rgba([128,128,(x+y)as u8,if y<2{0}else{254}]));
        let name=p.create_animated_pbr_companion(n,"s",&src,&expected,&data).unwrap();
        assert_eq!(image::open(p.pack().join(&name)).unwrap().to_rgba8(),data);
        assert_eq!(fs::read(p.pack().join(format!("{name}.mcmeta"))).unwrap(),meta);
        assert!(p.create_animated_pbr_companion(n,"s",&src,&expected,&data).is_err());
        assert!(animation_pair::check_clear(&p.dir).is_ok());
        let zip=t.path().join("animated.zip");p.export(&zip).unwrap();
        let mut z=ZipArchive::new(fs::File::open(zip).unwrap()).unwrap();
        let mut bytes=vec![];z.by_name(&format!("{name}.mcmeta")).unwrap().read_to_end(&mut bytes).unwrap();assert_eq!(bytes,meta);
    }
    #[test]
    fn pbr_animated_pair_rejects_stale_and_partial_targets(){
        let t=tempfile::tempdir().unwrap();let mut p=fixture(&t);
        let n="assets/test/textures/block/a.png";let im=image::RgbaImage::from_pixel(2,4,image::Rgba([7,8,9,255]));let src=png_bytes(&im);p.save(n,&src).unwrap();
        let meta=br#"{"animation":{"width":2,"height":2,"frames":[1,0]}}"#;let expected:Value=serde_json::from_slice(meta).unwrap();
        assert!(p.create_animated_pbr_companion(n,"n",&src,&expected,&im).is_err());
        p.save(&format!("{n}.mcmeta"),meta).unwrap();
        assert!(p.create_animated_pbr_companion(n,"n",b"stale",&expected,&im).is_err());
        assert!(p.create_animated_pbr_companion(n,"n",&src,&json!({"animation":{}}),&im).is_err());
        let name=pbr_companion_name(n,"n").unwrap();let target_meta=format!("{name}.mcmeta");
        p.save(&target_meta,b"{}").unwrap();
        assert!(p.create_animated_pbr_companion(n,"n",&src,&expected,&im).is_err());assert!(!p.pack().join(&name).exists());
        p.revert(&target_meta).unwrap();Arc::make_mut(&mut p.vanilla.ready).files.insert(target_meta);
        assert!(p.create_animated_pbr_companion(n,"n",&src,&expected,&im).is_err());assert!(animation_pair::check_clear(&p.dir).is_ok());
    }
    #[test]
    fn animated_pbr_update_preserves_exact_old_pair_and_new_channels(){
        let t=tempfile::tempdir().unwrap();let p=fixture(&t);
        let n="assets/test/textures/block/a.png";let im=image::RgbaImage::from_pixel(2,4,image::Rgba([7,8,9,255]));let src=png_bytes(&im);p.save(n,&src).unwrap();
        let m1=br#"{"animation":{"width":2,"height":2,"frames":[0,1]}}"#;
        let m2=br#"{ "animation":{"width":2,"height":2,"frames":[1,0],"frametime":4} }"#;
        let v1:Value=serde_json::from_slice(m1).unwrap();let v2:Value=serde_json::from_slice(m2).unwrap();
        p.save(&format!("{n}.mcmeta"),m1).unwrap();
        let old=image::RgbaImage::from_pixel(2,4,image::Rgba([12,45,67,0]));
        let name=p.create_animated_pbr_companion(n,"s",&src,&v1,&old).unwrap();
        let bytes=p.read_pbr_override(&name).unwrap().unwrap();
        p.save(&format!("{n}.mcmeta"),m2).unwrap();
        let new=image::RgbaImage::from_pixel(2,4,image::Rgba([10,230,99,254]));
        let backup=p.update_animated_pbr_companion(n,"s",&src,&v2,&bytes,m1,&new).unwrap();
        assert_eq!(fs::read(backup.join("texture.png")).unwrap(),bytes);
        assert_eq!(fs::read(backup.join("texture.png.mcmeta")).unwrap(),m1);
        assert_eq!(image::open(p.pack().join(&name)).unwrap().to_rgba8(),new);
        assert_eq!(p.read_pbr_override_meta(&name).unwrap().unwrap(),m2);
        assert!(animation_pair::check_clear(&p.dir).is_ok());
        assert!(p.update_animated_pbr_companion(n,"s",&src,&v2,&bytes,m1,&new).is_err());
    }
    #[test]
    fn animated_pbr_update_rejects_stale_source_and_target_metadata(){
        let t=tempfile::tempdir().unwrap();let p=fixture(&t);
        let n="assets/test/textures/block/a.png";let im=image::RgbaImage::from_pixel(2,4,image::Rgba([7,8,9,255]));let src=png_bytes(&im);p.save(n,&src).unwrap();
        let meta=br#"{"animation":{"width":2,"height":2}}"#;let v:Value=serde_json::from_slice(meta).unwrap();
        p.save(&format!("{n}.mcmeta"),meta).unwrap();
        let name=p.create_animated_pbr_companion(n,"n",&src,&v,&im).unwrap();
        let bytes=p.read_pbr_override(&name).unwrap().unwrap();
        assert!(p.update_animated_pbr_companion(n,"n",b"stale",&v,&bytes,meta,&im).is_err());
        assert!(p.update_animated_pbr_companion(n,"n",&src,&v,&bytes,b"stale",&im).is_err());
        assert!(p.update_animated_pbr_companion(n,"n",&src,&json!({"animation":{}}),&bytes,meta,&im).is_err());
        p.revert(&format!("{name}.mcmeta")).unwrap();
        assert!(p.update_animated_pbr_companion(n,"n",&src,&v,&bytes,meta,&im).is_err());
        assert_eq!(p.read_pbr_override(&name).unwrap().unwrap(),bytes);
        assert!(animation_pair::check_clear(&p.dir).is_ok());
    }
    #[test]
    fn animated_pbr_update_rejects_conflicting_backup(){
        let t=tempfile::tempdir().unwrap();let p=fixture(&t);
        let n="assets/test/textures/block/a.png";let im=image::RgbaImage::from_pixel(2,4,image::Rgba([7,8,9,255]));let src=png_bytes(&im);p.save(n,&src).unwrap();
        let meta=br#"{"animation":{"width":2,"height":2}}"#;let v:Value=serde_json::from_slice(meta).unwrap();
        p.save(&format!("{n}.mcmeta"),meta).unwrap();let name=p.create_animated_pbr_companion(n,"n",&src,&v,&im).unwrap();
        let bytes=p.read_pbr_override(&name).unwrap().unwrap();let key=format!("{:x}",Sha1::digest(name.as_bytes()));
        let mut h=Sha1::new();h.update((bytes.len()as u64).to_le_bytes());h.update(&bytes);h.update(meta);let version=format!("{:x}",h.finalize());
        let backup=p.dir.join(format!(".packsmith-pbr-backups/{key}/pairs/{version}/texture.png.mcmeta"));
        atomic(&backup,b"wrong").unwrap();
        assert!(p.update_animated_pbr_companion(n,"n",&src,&v,&bytes,meta,&im).is_err());
        assert_eq!(fs::read(backup).unwrap(),b"wrong");assert_eq!(p.read_pbr_override(&name).unwrap().unwrap(),bytes);
        assert_eq!(p.read_pbr_override_meta(&name).unwrap().unwrap(),meta);assert!(animation_pair::check_clear(&p.dir).is_ok());
    }
    #[test]
    fn pbr_update_backups_and_exact_channels(){
        let t=tempfile::tempdir().unwrap();let p=fixture(&t);
        let n="assets/test/textures/block/a.png";let im=image::RgbaImage::from_pixel(2,2,image::Rgba([7,8,9,255]));let src=png_bytes(&im);p.save(n,&src).unwrap();
        let old=image::RgbaImage::from_pixel(2,2,image::Rgba([120,45,67,0]));
        let new=image::RgbaImage::from_pixel(2,2,image::Rgba([10,230,99,254]));
        let name=p.create_pbr_companion(n,"s",&src,&old).unwrap();let bytes=p.read_pbr_override(&name).unwrap().unwrap();
        let backup=p.update_pbr_companion(n,"s",&src,&bytes,&new).unwrap();
        assert!(backup.starts_with(p.dir.join(".packsmith-pbr-backups")));assert_eq!(fs::read(&backup).unwrap(),bytes);
        assert_eq!(image::open(p.pack().join(&name)).unwrap().to_rgba8(),new);
        assert!(p.update_pbr_companion(n,"s",&src,&bytes,&old).is_err());
        let latest=p.read_pbr_override(&name).unwrap().unwrap();
        p.update_pbr_companion(n,"s",&src,&latest,&old).unwrap();
        let restored=p.read_pbr_override(&name).unwrap().unwrap();
        assert_eq!(restored,bytes);
        assert_eq!(p.update_pbr_companion(n,"s",&src,&restored,&new).unwrap(),backup);
        assert_eq!(fs::read(&backup).unwrap(),bytes);
    }
    #[test]
    fn pbr_update_rejects_missing_stale_animation_and_wrong_size(){
        let t=tempfile::tempdir().unwrap();let p=fixture(&t);
        let n="assets/test/textures/block/a.png";let im=image::RgbaImage::from_pixel(2,2,image::Rgba([7,8,9,255]));let src=png_bytes(&im);p.save(n,&src).unwrap();
        assert!(p.update_pbr_companion(n,"n",&src,b"",&im).is_err());
        let name=p.create_pbr_companion(n,"n",&src,&im).unwrap();let bytes=p.read_pbr_override(&name).unwrap().unwrap();
        assert!(p.update_pbr_companion(n,"n",b"stale",&bytes,&im).is_err());
        assert!(p.update_pbr_companion(n,"n",&src,&bytes,&image::RgbaImage::new(1,1)).is_err());
        p.save(&format!("{name}.mcmeta"),b"{}").unwrap();
        assert!(p.update_pbr_companion(n,"n",&src,&bytes,&im).is_err());
        assert_eq!(p.read_pbr_override(&name).unwrap().unwrap(),bytes);
    }
    #[test]
    fn pbr_update_rejects_corrupt_existing_backup(){
        let t=tempfile::tempdir().unwrap();let p=fixture(&t);
        let n="assets/test/textures/block/a.png";let im=image::RgbaImage::from_pixel(2,2,image::Rgba([7,8,9,255]));let src=png_bytes(&im);p.save(n,&src).unwrap();
        let name=p.create_pbr_companion(n,"n",&src,&im).unwrap();let bytes=p.read_pbr_override(&name).unwrap().unwrap();
        let key=format!("{:x}",Sha1::digest(name.as_bytes()));let version=format!("{:x}",Sha1::digest(&bytes));
        let backup=p.dir.join(format!(".packsmith-pbr-backups/{key}/{version}.png"));atomic(&backup,b"bad").unwrap();
        assert!(p.update_pbr_companion(n,"n",&src,&bytes,&im).is_err());assert_eq!(p.read_pbr_override(&name).unwrap().unwrap(),bytes);
        assert_eq!(fs::read(backup).unwrap(),b"bad");
    }
    #[test]
    fn import_preserves_unrelated_overrides() {
        let t = tempfile::tempdir().unwrap();
        let p = fixture(&t);
        p.save("assets/minecraft/lang/en_us.json", b"{}").unwrap();
        let z = t.path().join("in.zip");
        archive(&z, &[("pack.mcmeta", br#"{"pack":{"description":"New","pack_format":15}}"#),
            ("assets/minecraft/lang/ko_kr.json", b"{}")]);
        p.import_zip(&z).unwrap();
        assert!(p.pack().join("assets/minecraft/lang/en_us.json").is_file());
        assert!(p.pack().join("assets/minecraft/lang/ko_kr.json").is_file());
        assert!(!import_backup(&p.dir).exists());
    }
    #[test]
    fn invalid_imported_version_range_preserves_live_pack(){
        let t=tempfile::tempdir().unwrap();let p=fixture(&t);
        let n="assets/a/lang/en_us.json";p.save(n,b"{}").unwrap();
        let before=fs::read(p.pack().join("pack.mcmeta")).unwrap();
        let z=t.path().join("invalid.zip");
        for metadata in [
            br#"{"pack":{"description":"x","pack_format":46,"supported_formats":[47,64]}}"#.as_slice(),
            br#"{"pack":{"description":"x","min_format":[97,2],"max_format":[97,1]}}"#.as_slice(),
            br#"{"pack":{"description":"x","pack_format":15,"supported_formats":null}}"#.as_slice(),
        ]{
            archive(&z,&[("pack.mcmeta",metadata),(n,b"{\"changed\":true}")]);
            assert!(p.import_zip(&z).is_err());
            assert_eq!(fs::read(p.pack().join("pack.mcmeta")).unwrap(),before);
            assert_eq!(fs::read(p.pack().join(n)).unwrap(),b"{}");
            assert!(!import_backup(&p.dir).exists());
        }
        // Valid multi-version declarations remain byte-for-byte unchanged.
        let valid=br#"{"pack":{"description":"x","pack_format":46,"supported_formats":{"min_inclusive":15,"max_inclusive":64}}}"#;
        archive(&z,&[("pack.mcmeta",valid)]);
        p.import_zip(&z).unwrap();
        assert_eq!(fs::read(p.pack().join("pack.mcmeta")).unwrap(),valid);
    }
    #[test]
    fn invalid_overlay_import_and_export_preserve_existing_data(){
        let t=tempfile::tempdir().unwrap();let p=fixture(&t);
        let n="overlay_new/assets/a/lang/en_us.json";
        let valid=br#"{"pack":{"description":"x","pack_format":15,"supported_formats":[15,64]},"overlays":{"entries":[{"directory":"overlay_new","formats":[18,64]}]}}"#;
        let invalid=br#"{"pack":{"description":"x","pack_format":15},"overlays":{"entries":[{"directory":"../escape","formats":[64,18]}]}}"#;
        let z=t.path().join("in.zip");
        archive(&z,&[("pack.mcmeta",valid),(n,b"{}")]);
        p.import_zip(&z).unwrap();
        assert_eq!(fs::read(p.pack().join("pack.mcmeta")).unwrap(),valid);
        let out=t.path().join("out.zip");p.export(&out).unwrap();
        let before=fs::read(&out).unwrap();
        {
            let mut exported=ZipArchive::new(fs::File::open(&out).unwrap()).unwrap();
            let mut bytes=Vec::new();exported.by_name(n).unwrap().read_to_end(&mut bytes).unwrap();
            assert_eq!(bytes,b"{}");
        }
        archive(&z,&[("pack.mcmeta",invalid),(n,b"{\"changed\":true}")]);
        assert!(p.import_zip(&z).is_err());
        assert_eq!(fs::read(p.pack().join("pack.mcmeta")).unwrap(),valid);
        assert_eq!(fs::read(p.pack().join(n)).unwrap(),b"{}");
        assert!(!import_backup(&p.dir).exists());
        p.save("pack.mcmeta",invalid).unwrap();
        assert!(p.export(&out).is_err());assert_eq!(fs::read(&out).unwrap(),before);
    }
    #[test]
    fn import_conflict_leaves_live_pack_unchanged() {
        let t = tempfile::tempdir().unwrap();
        let p = fixture(&t);
        p.save("assets/a/conflict/file.json", b"{}").unwrap();
        let before = fs::read(p.pack().join("pack.mcmeta")).unwrap();
        let z = t.path().join("in.zip");
        archive(&z, &[("pack.mcmeta", br#"{"pack":{"description":"New","pack_format":15}}"#),
            ("assets/a/conflict", b"not a directory")]);
        assert!(p.import_zip(&z).is_err());
        assert_eq!(fs::read(p.pack().join("pack.mcmeta")).unwrap(), before);
        assert!(p.pack().join("assets/a/conflict/file.json").is_file());
        assert!(!import_backup(&p.dir).exists());
    }
    #[test]
    fn guided_import_recovery_restores_missing_pack(){
        let t=tempfile::tempdir().unwrap();let p=fixture(&t);
        let n="assets/a/lang/en_us.json";p.save(n,b"{}").unwrap();
        assert_eq!(inspect_import_recovery(&p.dir).unwrap(),None);
        let backup=import_backup(&p.dir);fs::rename(p.pack(),&backup).unwrap();
        assert_eq!(inspect_import_recovery(&p.dir).unwrap(),Some(ImportRecovery::MissingPack));
        assert!(!p.pack().exists());assert!(backup.exists());
        restore_import_backup(&p.dir).unwrap();
        let reopened=Project::open(p.dir.clone(),&t.path().join("cache")).unwrap();
        assert_eq!(fs::read(reopened.pack().join(n)).unwrap(),b"{}");
        assert!(!backup.exists());assert!(restore_import_backup(&p.dir).is_err());
    }
    #[test]
    fn guided_import_recovery_refuses_existing_destination_and_invalid_metadata(){
        let t=tempfile::tempdir().unwrap();let p=fixture(&t);
        let backup=import_backup(&p.dir);fs::rename(p.pack(),&backup).unwrap();
        fs::create_dir(p.pack()).unwrap();
        assert_eq!(inspect_import_recovery(&p.dir).unwrap(),Some(ImportRecovery::BothPresent));
        assert!(restore_import_backup(&p.dir).is_err());assert!(p.pack().is_dir());assert!(backup.join("pack.mcmeta").is_file());
        fs::remove_dir(p.pack()).unwrap();
        fs::write(backup.join("pack.mcmeta"),b"{broken").unwrap();
        assert!(inspect_import_recovery(&p.dir).is_err());assert!(restore_import_backup(&p.dir).is_err());
        assert!(!p.pack().exists());assert_eq!(fs::read(backup.join("pack.mcmeta")).unwrap(),b"{broken");
    }
    #[test]
    fn unresolved_backup_blocks_open_and_import() {
        let t = tempfile::tempdir().unwrap();
        let p = fixture(&t);
        let backup = import_backup(&p.dir);
        fs::rename(p.pack(), &backup).unwrap();
        assert!(Project::open(p.dir.clone(), &t.path().join("cache")).is_err());
        assert!(p.import_zip(&t.path().join("missing.zip")).is_err());
        assert!(backup.join("pack.mcmeta").is_file());
        assert!(p.save("assets/a/test.json", b"{}").is_err());
        assert!(p.revert("assets/a/test.json").is_err());
        assert!(p.export(&t.path().join("out.zip")).is_err());
        assert!(!p.pack().exists());
    }
}

#[cfg(test)]
mod modern_pack_metadata_tests{
    use super::*;
    #[test]fn modern_bounds_and_legacy_shorthand(){
        for f in [(15,0),(46,0),(69,0),(97,1)]{validate_pack_metadata(&metadata(f,"test")).unwrap();}
        for p in [
            json!({"description":"x","min_format":97,"max_format":[97,1]}),
            json!({"description":"x","min_format":[97,1],"max_format":[97]}),
            json!({"description":"x","pack_format":46,"supported_formats":[46,97],"min_format":46,"max_format":[97,1]}),
        ]{validate_pack_metadata(&json!({"pack":p})).unwrap();}
        for p in [
            json!({"description":null,"pack_format":15}),
            json!({"description":"x","pack_format":"15"}),
            json!({"description":"x","pack_format":97}),
            json!({"description":"x","min_format":[97,2],"max_format":[97,1]}),
            json!({"description":"x","min_format":[97,-1],"max_format":97}),
            json!({"description":"x","min_format":[97,0,1],"max_format":97}),
            json!({"description":"x","min_format":97}),
            json!({"description":"x","min_format":46,"max_format":97}),
            json!({"description":"x","min_format":97,"max_format":97,"supported_formats":[97,97]}),
        ]{assert!(validate_pack_metadata(&json!({"pack":p.clone()})).is_err(),"{p}");}
    }
    #[test]fn legacy_supported_formats_are_inclusive_and_contain_primary(){
        for range in [json!(46),json!([15,46]),json!([46,64]),json!({"min_inclusive":15,"max_inclusive":64})]{
            validate_pack_metadata(&json!({"pack":{"description":"x","pack_format":46,"supported_formats":range}})).unwrap();
        }
        for range in [json!(null),json!("46"),json!(46.5),json!(-1),json!(0),json!(2147483648u64),json!(45),json!([47,64]),json!([64,15]),json!([46]),json!([15,46,64]),json!({"min_inclusive":15}),json!({"min_inclusive":64,"max_inclusive":15}),json!({"min_inclusive":47,"max_inclusive":64})]{
            let v=json!({"pack":{"description":"x","pack_format":46,"supported_formats":range}});
            assert!(validate_pack_metadata(&v).is_err(),"{v}");
            let mixed=json!({"pack":{"description":"x","pack_format":46,"supported_formats":v["pack"]["supported_formats"],"min_format":15,"max_format":[97,1]}});
            assert!(validate_pack_metadata(&mixed).is_err(),"{mixed}");
        }
    }
    #[test]fn invalid_legacy_export_preserves_existing_zip(){
        let t=tempfile::tempdir().unwrap();
        let v=Vanilla::open(&t.path().join("cache"),"1.21.4").unwrap();
        let p=Project::create(t.path().join("project"),"Legacy".into(),v,(46,0)).unwrap();
        let out=t.path().join("pack.zip");p.export(&out).unwrap();
        let before=fs::read(&out).unwrap();
        p.save("pack.mcmeta",br#"{"pack":{"description":"x","pack_format":46,"supported_formats":[47,64]}}"#).unwrap();
        assert!(p.export(&out).is_err());assert_eq!(fs::read(&out).unwrap(),before);
    }
    #[test]fn overlay_metadata_legacy_shapes_and_safe_names(){
        let pack=json!({"description":"x","pack_format":46});
        let check=|entries:Value|validate_pack_metadata(&json!({"pack":pack,"overlays":{"entries":entries}}));
        for formats in [json!(46),json!([18,64]),json!({"min_inclusive":18,"max_inclusive":64})]{
            check(json!([{"directory":"overlay_46-new","formats":formats}])).unwrap();
        }
        check(json!([])).unwrap();
        for directory in ["","../escape","a/b","a\\b","A","a.b","a b","con"]{
            assert!(check(json!([{"directory":directory,"formats":46}])).is_err(),"{directory}");
        }
        for entries in [json!(null),json!({}),json!([null]),json!([{"directory":"a"}]),json!([{"directory":"a","formats":[64,18]}]),json!([{"directory":"a","formats":46,"min_format":46}])]{
            assert!(check(entries.clone()).is_err(),"{entries}");
        }
        for overlays in [json!(null),json!([]),json!({})]{
            assert!(validate_pack_metadata(&json!({"pack":pack,"overlays":overlays})).is_err());
        }
    }
    #[test]fn overlay_metadata_modern_and_mixed_global_rule(){
        let pack=json!({"description":"x","min_format":[65,0],"max_format":[97,1]});
        let check=|entries:Value|validate_pack_metadata(&json!({"pack":pack,"overlays":{"entries":entries}}));
        let modern=json!({"directory":"modern","min_format":[65,0],"max_format":97});
        let modern_legacy=json!({"directory":"modern","min_format":[65,0],"max_format":97,"formats":[65,97]});
        let old=json!({"directory":"old","min_format":46,"max_format":[65,0],"formats":[46,65]});
        check(json!([modern])).unwrap();
        // An old overlay forces legacy fields on all entries, regardless of order.
        check(json!([old,modern_legacy])).unwrap();
        check(json!([modern_legacy,old])).unwrap();
        for entries in [
            json!([modern_legacy]),
            json!([old,modern]),
            json!([modern,old]),
            json!([{"directory":"old","min_format":46,"max_format":64}]),
            json!([{"directory":"a","formats":97}]),
            json!([{"directory":"a","min_format":[97,2],"max_format":[97,1]}]),
            json!([{"directory":"a","min_format":[97,-1],"max_format":97}]),
            json!([{"directory":"a","min_format":97}]),
        ]{assert!(check(entries.clone()).is_err(),"{entries}");}
    }
    #[test]fn declared_support_uses_target_generation_and_exact_minor(){
        use DeclaredSupport::*;
        let legacy=json!({"pack":{"description":"x","pack_format":46,"supported_formats":[15,64]}});
        for (target,expected) in [((15,0),Outside),((18,0),Included),((46,0),Included),((64,0),Included),((65,0),MissingDeclaration)]{
            assert_eq!(declared_pack_support(&legacy,Some(target)).unwrap(),expected);
        }
        let modern=json!({"pack":{"description":"x","min_format":[65,1],"max_format":[97,1]}});
        for (target,expected) in [((64,0),MissingDeclaration),((65,0),Outside),((65,1),Included),((97,1),Included),((97,2),Outside)]{
            assert_eq!(declared_pack_support(&modern,Some(target)).unwrap(),expected);
        }
        let mixed=json!({"pack":{"description":"x","pack_format":15,"supported_formats":[15,97],"min_format":15,"max_format":[97,1]}});
        for (target,expected) in [((15,0),Included),((18,0),Included),((97,1),Included),((97,2),Outside)]{
            assert_eq!(declared_pack_support(&mixed,Some(target)).unwrap(),expected);
        }
        let shorthand=json!({"pack":{"description":"x","min_format":97,"max_format":[97]}});
        assert_eq!(declared_pack_support(&shorthand,Some((97,900))).unwrap(),Included);
    }
    #[test]fn declared_support_distinguishes_unknown_and_invalid_metadata(){
        use DeclaredSupport::*;
        let valid=metadata((46,0),"x");
        for target in [None,Some((0,0)),Some((46,1)),Some((u32::MAX,0))]{
            assert_eq!(declared_pack_support(&valid,target).unwrap(),UnknownTarget);
        }
        assert!(declared_pack_support(&json!({"pack":{"description":"x","pack_format":46,"supported_formats":[47,64]}}),None).is_err());
        assert_eq!(declared_pack_support(&valid,Some((46,0))).unwrap(),Included);
        assert_eq!(declared_pack_support(&valid,Some((47,0))).unwrap(),Outside);
    }
    #[test]fn invalid_modern_export_preserves_existing_zip(){
        let t=tempfile::tempdir().unwrap();
        let v=Vanilla::open(&t.path().join("cache"),"26.3").unwrap();
        let p=Project::create(t.path().join("project"),"Modern".into(),v,(97,1)).unwrap();
        let out=t.path().join("pack.zip");p.export(&out).unwrap();
        let before=fs::read(&out).unwrap();
        p.save("pack.mcmeta",br#"{"pack":{"description":"x","min_format":[97,2],"max_format":[97,1]}}"#).unwrap();
        assert!(p.export(&out).is_err());assert_eq!(fs::read(&out).unwrap(),before);
    }
}
