//! Opt-in isolated launcher directory and bounded local game log review.
//! Never launches Minecraft, changes launcher profiles, or claims a game pass.
use anyhow::{bail,Context,Result};
use std::{fs,io::Read,path::Path,sync::atomic::{AtomicBool,Ordering}};
use eframe::egui::{self,Ui,Color32};
const LOG_LIMIT:u64=8*1024*1024;
const MAX_LINES:usize=256;
pub(crate) const PACK_NAME:&str="packsmith-review";
pub(crate) fn publish(stage:&tempfile::TempDir,destination:&Path,target:&str,cancel:&AtomicBool)->Result<()>{
    let pack=stage.path().join("pack");
    if !pack.join("pack.mcmeta").is_file(){bail!("Missing staged pack metadata");}
    // Construct the resourcepacks tree privately before reserving the destination.
    let rp=stage.path().join("resourcepacks");fs::create_dir(&rp)?;
    fs::rename(&pack,rp.join(PACK_NAME))?;
    let guide=format!("Packsmith manual compatibility test\nTarget Minecraft Java version: {target}\nUse a NEW launcher installation with this directory as Game Directory.\nSelect the exact target version, launch manually, enable packsmith-review in Resource Packs, and reload resources (F3+T).\nCreate a disposable test world if needed. Never copy an existing world here for this test.\nClose the game and inspect logs/latest.log in Packsmith. A clean log does not prove compatibility.\n");
    let mut file=tempfile::NamedTempFile::new_in(stage.path())?;
    use std::io::Write;
    file.write_all(guide.as_bytes())?;file.as_file().sync_all()?;
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    fs::create_dir(destination).context("Test game directory already exists or cannot be reserved")?;
    if let Err(e)=fs::rename(&rp,destination.join("resourcepacks")){
        let _=fs::remove_dir(destination);
        return Err(e).context("Could not publish test resourcepacks");
    }
    file.persist_noclobber(destination.join("PACKSMITH-TEST.txt")).with_context(||format!("Test pack retained at {}; instructions could not be published",destination.display()))?;
    Ok(())
}
#[derive(Default)]
struct LogReview{lines:usize,reloads:usize,warnings:usize,errors:usize,related:usize,omitted:usize,findings:Vec<(usize,String)>}
fn scan(text:&str)->LogReview{
    let mut r=LogReview::default();
    for (i,line) in text.lines().enumerate(){
        r.lines+=1;
        let lower=line.to_ascii_lowercase();
        if lower.contains("reloading resourcemanager")||lower.contains("reloading resource manager"){r.reloads+=1;}
        let warning=lower.contains("/warn]")||lower.contains("[warn]");
        let error=lower.contains("/error]")||lower.contains("[error]")||lower.contains("/fatal]")||lower.contains("[fatal]");
        if warning{r.warnings+=1;}
        if error{r.errors+=1;}
        let related=["resource","texture","model","shader","sound","atlas","pack.mcmeta","packsmith-review","glsl","stitch","sprite"].iter().any(|s|lower.contains(s));
        if (warning||error)&&related{r.related+=1;}
        if error||(warning&&related){
            if r.findings.len()<MAX_LINES{r.findings.push((i+1,line.chars().take(600).collect()));}
            else{r.omitted+=1;}
        }
    }
    r
}
fn read_log(root:&Path)->Result<LogReview>{
    let meta=fs::symlink_metadata(root)?;
    if !meta.is_dir()||meta.file_type().is_symlink(){bail!("Unexpected linked game directory");}
    #[cfg(windows)]
    {use std::os::windows::fs::MetadataExt;if meta.file_attributes()&0x400!=0{bail!("Unexpected reparse-point game directory");}}
    let dir=root.canonicalize()?;
    let logs=dir.join("logs");
    let path=logs.join("latest.log");
    // Reject redirects outside the isolated game directory; don't inspect the
    // user's normal launcher log, nor arbitrary selected files.
    if logs.canonicalize()?!=logs||path.canonicalize()?!=path{bail!("Unexpected linked log location");}
    let f=fs::File::open(&path)?;
    let meta=f.metadata()?;
    if !meta.is_file()||meta.len()>LOG_LIMIT{bail!("Log exceeds 8 MiB or is not a regular file");}
    let mut bytes=Vec::new();f.take(LOG_LIMIT+1).read_to_end(&mut bytes)?;
    if bytes.len()as u64>LOG_LIMIT{bail!("Log exceeds 8 MiB");}
    Ok(scan(std::str::from_utf8(&bytes)?))
}
#[derive(Default)]
pub(crate) struct View{review:Option<LogReview>,notice:Option<String>}
impl View{
    pub(crate) fn show(&mut self,ui:&mut Ui,root:&Path,target:&str){
        ui.strong(format!("수동 게임 테스트 · Minecraft Java {target}"));
        ui.label(format!("게임 디렉터리: {}",root.display()));
        ui.weak("1. 공식 런처에서 새 설치 설정을 만들고 대상 버전과 위 게임 디렉터리를 지정하세요.");
        ui.weak("2. 직접 실행하고 리소스팩에서 packsmith-review를 활성화하세요. F3+T로 리소스를 다시 로드하고 필요한 경우 새 테스트 월드를 생성하세요.");
        ui.weak("3. 게임을 종료한 뒤 로그를 검사하세요. 기존 월드/런처 프로필은 변경하지 않습니다.");
        if ui.button("테스트 환경 logs/latest.log 검사").clicked(){
            self.review=None;self.notice=None;
            match read_log(root){Ok(r)=>self.review=Some(r),Err(e)=>self.notice=Some(format!("로그 읽기 실패: {e:#}"))}
        }
        if let Some(n)=&self.notice{ui.colored_label(Color32::YELLOW,n);}
        if let Some(r)=&self.review{
            ui.label(format!("로그 {}줄 · 리로드 표시 {}개 · WARN {}개 · ERROR/FATAL {}개 · 리소스 관련 후보 {}개",r.lines,r.reloads,r.warnings,r.errors,r.related));
            ui.weak("문자열 기반 참고용 분류 · 다른 오류가 포함될 수 있음 · 버전/팩 활성화/게임 호환 성공 판정 없음");
            if r.reloads==0||r.errors>0||r.related>0{ui.colored_label(Color32::YELLOW,"직접 확인 필요");}
            egui::ScrollArea::vertical().id_salt("game-test-log").max_height(240.).show(ui,|ui|{
                for (line,msg) in &r.findings{ui.label(format!("{line}: {msg}"));}
            });
            if r.omitted>0{ui.weak(format!("추가 로그 후보 {}줄 생략",r.omitted));}
        }
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn stage_creates_only_new_game_directory(){
        let t=tempfile::tempdir().unwrap();let stage=tempfile::tempdir_in(t.path()).unwrap();
        fs::create_dir(stage.path().join("pack")).unwrap();fs::write(stage.path().join("pack/pack.mcmeta"),b"{}").unwrap();
        let dest=t.path().join("game");let flag=AtomicBool::new(false);
        publish(&stage,&dest,"1.21.1",&flag).unwrap();
        assert_eq!(fs::read(dest.join("resourcepacks").join(PACK_NAME).join("pack.mcmeta")).unwrap(),b"{}");
        assert!(!dest.join("options.txt").exists());assert!(!dest.join("saves").exists());assert!(!dest.join(".packsmith.json").exists());
        assert!(fs::read_to_string(dest.join("PACKSMITH-TEST.txt")).unwrap().contains("1.21.1"));
    }
    #[test]fn existing_game_dir_is_not_overwritten(){
        let t=tempfile::tempdir().unwrap();let stage=tempfile::tempdir_in(t.path()).unwrap();
        fs::create_dir(stage.path().join("pack")).unwrap();fs::write(stage.path().join("pack/pack.mcmeta"),b"{}").unwrap();
        let dest=t.path().join("game");fs::create_dir(&dest).unwrap();fs::write(dest.join("options.txt"),b"keep").unwrap();
        assert!(publish(&stage,&dest,"1.21.1",&AtomicBool::new(false)).is_err());
        assert_eq!(fs::read(dest.join("options.txt")).unwrap(),b"keep");assert!(!dest.join("resourcepacks").exists());
    }
    #[test]fn log_is_heuristic_and_bounded(){
        let t=tempfile::tempdir().unwrap();fs::create_dir(t.path().join("logs")).unwrap();
        let path=t.path().join("logs/latest.log");
        fs::write(&path,"[Render thread/INFO]: Reloading ResourceManager: vanilla, file/packsmith-review\n[Render thread/WARN]: Missing texture\n[Render thread/ERROR]: Shader failure\n[Server thread/WARN]: unrelated\n").unwrap();
        let r=read_log(t.path()).unwrap();assert_eq!((r.reloads,r.warnings,r.errors,r.related),(1,2,1,2));
        assert_eq!(r.findings.len(),2);
        let r=scan(&"[Render thread/ERROR]: model error\n".repeat(MAX_LINES+1));assert_eq!(r.findings.len(),MAX_LINES);assert_eq!(r.omitted,1);
        fs::File::create(&path).unwrap().set_len(LOG_LIMIT+1).unwrap();assert!(read_log(t.path()).is_err());
    }
}
