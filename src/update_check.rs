//! Explicit release check and verified download; never installs or launches code.
use anyhow::{bail,Context,Result};
use eframe::egui::{self,Ui};
use reqwest::{blocking::{Client,Response},redirect::Policy,Url};
use ring::digest::{Context as Hash,SHA256};
use semver::Version;
use serde::Deserialize;
use std::{fs,io::{Read,Write},path::{Path,PathBuf},sync::{Arc,mpsc,atomic::{AtomicBool,AtomicU64,Ordering}},time::Duration};
const API:&str="https://api.github.com/repos/tharu8813/PacksmithRust/releases/latest";
const RELEASE:&str="https://github.com/tharu8813/PacksmithRust/releases";
const MAX_META:u64=2*1024*1024;
const MAX_ASSET:u64=256*1024*1024;
const MAX_CHECKSUM:u64=1024;
#[derive(Deserialize)]
struct Release{id:u64,tag_name:String,draft:bool,prerelease:bool,assets:Vec<RawAsset>}
#[derive(Deserialize)]
struct RawAsset{id:u64,name:String,size:u64,state:String,browser_download_url:String,#[serde(default)]digest:Option<String>}
#[derive(Clone,Debug,PartialEq,Eq)]
struct Asset{release_id:u64,asset_id:u64,checksum_id:u64,name:String,url:String,size:u64,checksum_url:String,checksum_size:u64,digest:Option<String>,checksum_digest:Option<String>}
#[derive(Clone,Debug)]
struct Update{version:Version,assets:Vec<Asset>}
enum Check{NoRelease,Current,Available(Update)}
fn allowed(url:&Url)->bool{
    url.scheme()=="https"&&url.username().is_empty()&&url.password().is_none()&&url.port_or_known_default()==Some(443)&&
    url.fragment().is_none()&&matches!(url.host_str(),Some("api.github.com"|"github.com"|"release-assets.githubusercontent.com"|"objects.githubusercontent.com"))
}
fn asset_redirect_allowed(url:&Url)->bool{
    allowed(url)&&matches!(url.host_str(),Some("release-assets.githubusercontent.com"|"objects.githubusercontent.com"))
}
fn client(asset_download:bool)->Result<Client>{
    Ok(Client::builder().user_agent(concat!("PacksmithStudioRust/",env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15)).timeout(Duration::from_secs(180))
        .redirect(Policy::custom(move|a|{if !asset_download||a.previous().len()>=5||!asset_redirect_allowed(a.url()){a.error("Unexpected release redirect")}else{a.follow()}})).build()?)
}
fn cancelled(flag:&AtomicBool)->Result<()>{if flag.load(Ordering::Relaxed){bail!("Cancelled");}Ok(())}
fn get(c:&Client,url:&str)->Result<Response>{
    let parsed=Url::parse(url)?;
    if !allowed(&parsed){bail!("Untrusted release URL");}
    Ok(c.get(parsed).send()?)
}
fn read_small(r:Response,limit:u64,flag:&AtomicBool)->Result<Vec<u8>>{
    cancelled(flag)?;
    let r=r.error_for_status()?;
    if r.content_length().is_some_and(|n|n>limit){bail!("Response size limit");}
    let mut bytes=Vec::new();r.take(limit+1).read_to_end(&mut bytes)?;
    cancelled(flag)?;if bytes.len()as u64>limit{bail!("Response size limit");}Ok(bytes)
}
fn valid_hash(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_hexdigit())}
fn release_digest(raw:Option<&str>)->Result<Option<String>>{
    raw.map(|d|{
        let d=d.strip_prefix("sha256:").context("Unsupported release digest")?;
        if !valid_hash(d){bail!("Invalid release digest");}
        Ok(d.to_ascii_lowercase())
    }).transpose()
}
fn parse_release(bytes:&[u8],current:&Version)->Result<Check>{
    let r:Release=serde_json::from_slice(bytes)?;
    if r.draft||r.prerelease{bail!("Latest release is not a stable published release");}
    let tag=r.tag_name.strip_prefix('v').unwrap_or(&r.tag_name);
    let version=Version::parse(tag)?;
    if !version.pre.is_empty()||!version.build.is_empty()||version.to_string()!=tag{bail!("Unsupported release tag");}
    if &version<=current{return Ok(Check::Current);}
    if r.id==0||r.assets.len()>256{bail!("Invalid release ID or too many release assets");}
    let mut ids=std::collections::BTreeSet::new();
    if r.assets.iter().any(|a|a.id==0||!ids.insert(a.id)){bail!("Invalid or duplicate release asset ID");}
    let prefix=format!("{RELEASE}/download/{}/",r.tag_name);
    let base=format!("PacksmithStudio-{version}-windows-x64");
    let mut assets=vec![];
    for name in [format!("{base}-setup.exe"),format!("{base}.zip")]{
        let mut found=r.assets.iter().filter(|a|a.name==name);
        let Some(a)=found.next()else{continue;};
        if found.next().is_some(){bail!("Duplicate release asset");}
        let checksum=format!("{name}.sha256");
        let mut sums=r.assets.iter().filter(|a|a.name==checksum);
        let Some(sum)=sums.next()else{continue;};
        if sums.next().is_some(){bail!("Duplicate checksum asset");}
        if a.state!="uploaded"||sum.state!="uploaded"||a.size==0||a.size>MAX_ASSET||sum.size==0||sum.size>MAX_CHECKSUM||a.browser_download_url!=format!("{prefix}{name}")||sum.browser_download_url!=format!("{prefix}{checksum}"){bail!("Invalid release asset metadata");}
        let digest=release_digest(a.digest.as_deref())?;
        let checksum_digest=release_digest(sum.digest.as_deref())?;
        assets.push(Asset{release_id:r.id,asset_id:a.id,checksum_id:sum.id,name,url:a.browser_download_url.clone(),size:a.size,checksum_url:sum.browser_download_url.clone(),checksum_size:sum.size,digest,checksum_digest});
    }
    if assets.is_empty(){bail!("New release has no matching x64 asset and checksum pair");}
    Ok(Check::Available(Update{version,assets}))
}
fn check(flag:&AtomicBool)->Result<Check>{
    cancelled(flag)?;
    let c=client(false)?;let r=get(&c,API)?;
    if r.status()==reqwest::StatusCode::NOT_FOUND{return Ok(Check::NoRelease);}
    let bytes=read_small(r,MAX_META,flag)?;
    parse_release(&bytes,&Version::parse(env!("CARGO_PKG_VERSION"))?)
}
fn parse_checksum(bytes:&[u8],a:&Asset)->Result<String>{
    let s=std::str::from_utf8(bytes)?.trim();
    let mut fields=s.split_whitespace();
    let digest=fields.next().context("Missing checksum")?;
    if !valid_hash(digest)||fields.next()!=Some(a.name.as_str())||fields.next().is_some(){bail!("Invalid checksum sidecar");}
    let digest=digest.to_ascii_lowercase();
    if a.digest.as_ref().is_some_and(|d|d!=&digest){bail!("Release digest and checksum disagree");}
    Ok(digest)
}
fn verified_checksum(bytes:&[u8],a:&Asset)->Result<String>{
    if bytes.len()as u64!=a.checksum_size||bytes.len()as u64>MAX_CHECKSUM{bail!("Checksum asset size mismatch");}
    if let Some(expected)=&a.checksum_digest{
        let actual=ring::digest::digest(&SHA256,bytes).as_ref().iter().map(|b|format!("{b:02x}")).collect::<String>();
        if &actual!=expected{bail!("Checksum asset digest mismatch");}
    }
    parse_checksum(bytes,a)
}
fn validate_snapshot(a:&Asset,fresh:Check)->Result<()>{
    if matches!(fresh,Check::Available(u) if u.assets.iter().any(|candidate|candidate==a)){return Ok(());}
    bail!("Release changed since last check; check for updates again")
}
fn download_to(mut input:impl Read,a:&Asset,expected:&str,parent:&Path,flag:&AtomicBool,progress:&AtomicU64)->Result<PathBuf>{
    cancelled(flag)?;
    let parent=parent.canonicalize()?;
    if !parent.is_dir(){bail!("Invalid download folder");}
    crate::core::safe_path(&a.name)?;
    if a.name.contains('/'){bail!("Invalid download filename");}
    let dest=parent.join(&a.name);
    if fs::symlink_metadata(&dest).is_ok(){bail!("Download already exists; choose another folder");}
    let mut tmp=tempfile::NamedTempFile::new_in(&parent)?;
    let mut hash=Hash::new(&SHA256);let mut bytes=0u64;let mut buf=[0u8;64*1024];
    loop{
        cancelled(flag)?;
        let n=input.read(&mut buf)?;if n==0{break;}
        bytes=bytes.checked_add(n as u64).context("Download size overflow")?;
        if bytes>a.size||bytes>MAX_ASSET{bail!("Download exceeds declared size");}
        hash.update(&buf[..n]);tmp.write_all(&buf[..n])?;progress.store(bytes,Ordering::Relaxed);
    }
    if bytes!=a.size{bail!("Incomplete download");}
    let actual=hash.finish().as_ref().iter().map(|b|format!("{b:02x}")).collect::<String>();
    if actual!=expected{bail!("SHA-256 mismatch");}
    tmp.as_file().sync_all()?;cancelled(flag)?;
    tmp.persist_noclobber(&dest)?;Ok(dest)
}
fn download(a:&Asset,parent:&Path,flag:&AtomicBool,progress:&AtomicU64)->Result<PathBuf>{
    cancelled(flag)?;
    // Re-fetch the official release immediately before requesting its assets.
    // Do not silently switch to a replacement release or changed asset pair.
    validate_snapshot(a,check(flag)?)?;
    cancelled(flag)?;
    let c=client(true)?;
    let expected=verified_checksum(&read_small(get(&c,&a.checksum_url)?,MAX_CHECKSUM,flag)?,a)?;
    let r=get(&c,&a.url)?.error_for_status()?;
    if r.content_length().is_some_and(|n|n!=a.size){bail!("Unexpected download size");}
    download_to(r,a,&expected,parent,flag,progress)
}
enum Message{Checked(Check),Downloaded(PathBuf)}
struct Pending{automatic:bool,rx:mpsc::Receiver<Result<Message>>,cancel:Arc<AtomicBool>,progress:Arc<AtomicU64>,size:Option<u64>}
#[derive(Default)]
pub(crate) struct Panel{auto_attempted:bool,pending:Option<Pending>,update:Option<Update>,notice:Option<String>,saved:Option<PathBuf>}
impl Drop for Panel{fn drop(&mut self){if let Some(p)=&self.pending{p.cancel.store(true,Ordering::Relaxed);}}}
impl Panel{
    fn start(&mut self,ctx:&egui::Context,size:Option<u64>,automatic:bool,work:impl FnOnce(&AtomicBool,&AtomicU64)->Result<Message>+Send+'static){
        if self.pending.is_some(){return;}
        let cancel=Arc::new(AtomicBool::new(false));let progress=Arc::new(AtomicU64::new(0));
        let c=cancel.clone();let p=progress.clone();let ctx=ctx.clone();let(tx,rx)=mpsc::channel();
        self.notice=None;self.saved=None;
        match std::thread::Builder::new().name("release-update".into()).spawn(move||{let result=work(&c,&p);let _=tx.send(result);ctx.request_repaint();}){
            Ok(_)=>self.pending=Some(Pending{automatic,rx,cancel,progress,size}),
            Err(e)=>self.notice=Some(format!("작업 시작 실패: {e}")),
        }
    }
    pub(crate) fn tick(&mut self,ctx:&egui::Context,automatic:bool){
        if !automatic{
            if let Some(p)=&self.pending{if p.automatic{p.cancel.store(true,Ordering::Relaxed);}}
        }
        if let Some(p)=&self.pending{
            let result=match p.rx.try_recv(){Ok(r)=>Some(r),Err(mpsc::TryRecvError::Empty)=>None,Err(mpsc::TryRecvError::Disconnected)=>Some(Err(anyhow::anyhow!("Update worker stopped")))};
            if let Some(result)=result{
                let cancelled=p.cancel.load(Ordering::Relaxed);
                let was_check=p.size.is_none();
                self.pending=None;
                if cancelled&&was_check{self.notice=Some("업데이트 확인 취소 · 다시 확인할 수 있습니다.".into());}else{match result{
                    Ok(Message::Checked(Check::NoRelease))=>self.notice=Some("공개 정식 릴리스가 없거나 접근할 수 없습니다.".into()),
                    Ok(Message::Checked(Check::Current))=>self.notice=Some("현재 버전보다 새로운 정식 릴리스가 없습니다.".into()),
                    Ok(Message::Checked(Check::Available(u)))=>self.update=Some(u),
                    Ok(Message::Downloaded(path))=>{self.saved=Some(path);self.notice=Some("다운로드 및 SHA-256 검사 완료 · 자동 실행하지 않습니다.".into());},
                    Err(e)=>self.notice=Some(format!("업데이트 작업 실패: {e:#} · 다시 시도할 수 있습니다.")),
                }}
            }
        }
        if automatic&&!self.auto_attempted&&self.pending.is_none(){
            self.auto_attempted=true;
            self.update=None;self.start(ctx,None,true,|c,_|check(c).map(Message::Checked));
        }
        if self.pending.is_some(){ctx.request_repaint_after(Duration::from_millis(150));}
    }
    pub(crate) fn available_version(&self)->Option<String>{self.update.as_ref().map(|u|u.version.to_string())}
    pub(crate) fn show(&mut self,ui:&mut Ui,cache:&Path,project:Option<&Path>){
        ui.label(format!("현재 버전: {}",env!("CARGO_PKG_VERSION")));
        ui.weak("GitHub 공식 저장소의 최신 정식 릴리스만 확인합니다. 설정에서 실행 시 자동 확인을 선택할 수 있습니다. 자동 설치/실행은 하지 않습니다.");
        ui.hyperlink_to("GitHub Releases",RELEASE);
        if ui.add_enabled(self.pending.is_none(),egui::Button::new("업데이트 확인")).clicked(){
            self.auto_attempted=true;self.update=None;self.start(ui.ctx(),None,false,|c,_|check(c).map(Message::Checked));
        }
        if let Some(p)=&self.pending{
            ui.horizontal(|ui|{ui.spinner();if ui.button("취소").clicked(){p.cancel.store(true,Ordering::Relaxed);}});
            if let Some(size)=p.size{let n=p.progress.load(Ordering::Relaxed);ui.add(egui::ProgressBar::new((n as f32/size as f32).clamp(0.,1.)).text(format!("{n} / {size} bytes")));}
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        if let Some(u)=self.update.clone(){
            ui.strong(format!("새 버전 {}",u.version));
            ui.weak("다운로드 직전 릴리스 및 파일 정보 재확인 · SHA-256은 전송 무결성 확인용이며 코드 서명 또는 게시자 인증을 대신하지 않습니다.");
            for a in u.assets{
                if ui.add_enabled(self.pending.is_none()&&cfg!(all(windows,target_arch="x86_64")),egui::Button::new(format!("{} 다운로드",a.name))).clicked(){
                    if let Some(dir)=rfd::FileDialog::new().pick_folder(){
                        let safe=dir.canonicalize().ok().filter(|d|!cache.canonicalize().is_ok_and(|c|d.starts_with(c))&&!project.and_then(|p|p.canonicalize().ok()).is_some_and(|p|d.starts_with(p)));
                        if let Some(dir)=safe{self.start(ui.ctx(),Some(a.size),false,move|c,p|download(&a,&dir,c,p).map(Message::Downloaded));}
                        else{self.notice=Some("프로젝트 및 앱 데이터 외부의 다운로드 폴더를 선택하세요.".into());}
                    }
                }
            }
            if !cfg!(all(windows,target_arch="x86_64")){ui.weak("다운로드 기능은 Windows x64 빌드에서 지원합니다.");}
        }
        if let Some(n)=&self.notice{ui.label(n);}
        if let Some(path)=&self.saved{ui.label(path.display().to_string());ui.weak("설치하려면 편집한 파일을 저장하고 앱을 종료한 뒤 직접 실행하세요. 서명 상태를 별도로 확인하세요.");}
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn release()->serde_json::Value{
        let name="PacksmithStudio-0.2.0-windows-x64-setup.exe";let prefix=format!("{RELEASE}/download/v0.2.0/");
        serde_json::json!({"id":10,"tag_name":"v0.2.0","draft":false,"prerelease":false,"assets":[
            {"id":11,"name":name,"size":3,"state":"uploaded","browser_download_url":format!("{prefix}{name}")},
            {"id":12,"name":format!("{name}.sha256"),"size":120,"state":"uploaded","browser_download_url":format!("{prefix}{name}.sha256")}
        ]})
    }
    fn asset()->Asset{let Check::Available(u)=parse_release(&serde_json::to_vec(&release()).unwrap(),&Version::parse("0.1.0").unwrap()).unwrap()else{panic!("expected update")};u.assets[0].clone()}
    #[test]fn automatic_check_is_off_by_default_and_tick_does_not_start_network(){
        let mut panel=Panel::default();let ctx=egui::Context::default();
        panel.tick(&ctx,false);assert!(!panel.auto_attempted);assert!(panel.pending.is_none());
        panel.auto_attempted=true;panel.tick(&ctx,true);assert!(panel.pending.is_none());
    }
    #[test]fn stable_release_and_no_downgrade(){
        let bytes=serde_json::to_vec(&release()).unwrap();
        assert!(matches!(parse_release(&bytes,&Version::parse("0.1.0").unwrap()).unwrap(),Check::Available(_)));
        assert!(matches!(parse_release(&bytes,&Version::parse("0.10.0").unwrap()).unwrap(),Check::Current));
        let mut r=release();r["prerelease"]=true.into();assert!(parse_release(&serde_json::to_vec(&r).unwrap(),&Version::parse("0.1.0").unwrap()).is_err());
    }
    #[test]fn rejects_untrusted_asset_and_redirect(){
        let mut r=release();r["assets"][0]["browser_download_url"]="https://evil.invalid/test".into();
        assert!(parse_release(&serde_json::to_vec(&r).unwrap(),&Version::parse("0.1.0").unwrap()).is_err());
        for u in ["http://github.com/x","https://github.com.evil.invalid/x","https://user@github.com/x","https://github.com:444/x"]{assert!(!allowed(&Url::parse(u).unwrap()));}
        assert!(allowed(&Url::parse("https://release-assets.githubusercontent.com/x").unwrap()));
    }
    #[test]fn release_snapshot_rejects_replaced_release_or_asset_pair(){
        let original=asset();
        let parse=|r:serde_json::Value|parse_release(&serde_json::to_vec(&r).unwrap(),&Version::parse("0.1.0").unwrap()).unwrap();
        validate_snapshot(&original,parse(release())).unwrap();
        for (field,value) in [("id",serde_json::json!(20)),("tag_name",serde_json::json!("v0.3.0"))]{
            let mut r=release();r[field]=value;
            if field=="tag_name"{
                for a in r["assets"].as_array_mut().unwrap(){let name=a["name"].as_str().unwrap().replace("0.2.0","0.3.0");a["name"]=name.clone().into();a["browser_download_url"]=format!("{RELEASE}/download/v0.3.0/{name}").into();}
            }
            assert!(validate_snapshot(&original,parse(r)).is_err());
        }
        for (index,field,value) in [
            (0,"id",serde_json::json!(31)),(1,"id",serde_json::json!(32)),
            (0,"size",serde_json::json!(4)),(1,"size",serde_json::json!(121)),
            (0,"digest",serde_json::json!(format!("sha256:{}","0".repeat(64)))),
            (1,"digest",serde_json::json!(format!("sha256:{}","0".repeat(64)))),
        ]{
            let mut r=release();r["assets"][index][field]=value;
            assert!(validate_snapshot(&original,parse(r)).is_err());
        }
        assert!(validate_snapshot(&original,Check::NoRelease).is_err());
        assert!(validate_snapshot(&original,Check::Current).is_err());
    }
    #[test]fn rejects_invalid_asset_ids_and_checksum_digest(){
        let current=Version::parse("0.1.0").unwrap();
        let parse=|r:&serde_json::Value|parse_release(&serde_json::to_vec(r).unwrap(),&current);
        let mut r=release();r["assets"][1]["id"]=11.into();assert!(parse(&r).is_err());
        let mut r=release();r["id"]=0.into();assert!(parse(&r).is_err());
        let mut r=release();r["assets"][1]["digest"]="sha256:bad".into();assert!(parse(&r).is_err());
    }
    #[test]fn checksum_asset_exact_size_and_optional_digest(){
        let mut a=asset();
        let hash="ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let bytes=format!("{hash}  {}\n",a.name).into_bytes();
        a.checksum_size=bytes.len()as u64;
        assert_eq!(verified_checksum(&bytes,&a).unwrap(),hash);
        a.checksum_digest=Some(ring::digest::digest(&SHA256,&bytes).as_ref().iter().map(|b|format!("{b:02x}")).collect());
        assert_eq!(verified_checksum(&bytes,&a).unwrap(),hash);
        let mut altered=bytes.clone();altered[64]=b'\t';
        assert_eq!(parse_checksum(&altered,&a).unwrap(),hash);
        assert!(verified_checksum(&altered,&a).is_err());
        a.checksum_digest=None;a.checksum_size+=1;
        assert!(verified_checksum(&bytes,&a).is_err());
    }
    #[test]fn asset_redirects_cannot_switch_repository_or_api_endpoint(){
        for url in ["https://github.com/other/project/releases/download/v1/x","https://api.github.com/repos/other/project/releases/latest","https://release-assets.githubusercontent.com/x#fragment","https://release-assets.githubusercontent.com:444/x","https://evil.invalid/x"]{
            assert!(!asset_redirect_allowed(&Url::parse(url).unwrap()),"{url}");
        }
        for url in ["https://release-assets.githubusercontent.com/x?token=example","https://objects.githubusercontent.com/x"]{
            assert!(asset_redirect_allowed(&Url::parse(url).unwrap()),"{url}");
        }
    }
    #[test]fn checksum_filename_and_digest_agreement(){
        let mut a=asset();let hash="ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(parse_checksum(format!("{hash}  {}\r\n",a.name).as_bytes(),&a).unwrap(),hash);
        assert!(parse_checksum(format!("{hash}  wrong.exe").as_bytes(),&a).is_err());
        a.digest=Some("0".repeat(64));assert!(parse_checksum(format!("{hash}  {}",a.name).as_bytes(),&a).is_err());
    }
    #[test]fn verified_publication_and_cancel_no_overwrite(){
        let a=asset();let t=tempfile::tempdir().unwrap();let flag=AtomicBool::new(false);let progress=AtomicU64::new(0);
        let hash="ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(download_to(&b"bad"[..],&a,hash,t.path(),&flag,&progress).is_err());assert!(!t.path().join(&a.name).exists());
        assert!(download_to(&b"ab"[..],&a,hash,t.path(),&flag,&progress).is_err());
        flag.store(true,Ordering::Relaxed);assert!(download_to(&b"abc"[..],&a,hash,t.path(),&flag,&progress).is_err());
        flag.store(false,Ordering::Relaxed);let dest=download_to(&b"abc"[..],&a,hash,t.path(),&flag,&progress).unwrap();
        assert_eq!(fs::read(&dest).unwrap(),b"abc");assert_eq!(progress.load(Ordering::Relaxed),3);
        assert!(download_to(&b"abc"[..],&a,hash,t.path(),&flag,&progress).is_err());assert_eq!(fs::read(dest).unwrap(),b"abc");
    }
}
