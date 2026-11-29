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
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Kind{Texture,Model,Shader,Sound,Metadata,OtherResource,Other}
impl Kind{
    const ALL:[Self;7]=[Self::Texture,Self::Model,Self::Shader,Self::Sound,Self::Metadata,Self::OtherResource,Self::Other];
    fn label(self)->&'static str{match self{Self::Texture=>"텍스처 / 아틀라스",Self::Model=>"모델 / 블록 상태",Self::Shader=>"셰이더",Self::Sound=>"사운드",Self::Metadata=>"팩 메타데이터",Self::OtherResource=>"기타 리소스",Self::Other=>"기타 오류"}}
    fn hint(self)->&'static str{match self{
        Self::Texture=>"PNG 경로, 이미지 크기, 애니메이션 mcmeta 및 아틀라스 정의 확인",
        Self::Model=>"JSON 문법, parent, 모델·텍스처 참조 및 대상 버전 스키마 확인",
        Self::Shader=>"GLSL 문법, include, 대상 버전의 셰이더 인터페이스 및 링크 오류 확인",
        Self::Sound=>"sounds.json 이벤트 ID, OGG 경로 및 디코딩 확인",
        Self::Metadata=>"pack.mcmeta의 버전 범위, 설명 및 overlays 확인",
        Self::OtherResource=>"대상 버전 리소스 경로와 의존성 확인",
        Self::Other=>"리소스팩 외부 오류일 수 있습니다. 게임 로그 원문 확인",
    }}
    fn index(self)->usize{self as usize}
}
#[derive(Debug)]
struct Finding{line:usize,error:bool,kind:Kind,reload:usize,message:String,ids:Vec<String>}
#[derive(Default)]
struct LogReview{lines:usize,reloads:usize,pack_mentions:usize,warnings:usize,errors:usize,related:usize,omitted:usize,counts:[usize;7],findings:Vec<Finding>}
fn severity(line:&str)->Option<bool>{
    // Inspect the log header only, never severity-looking strings in messages.
    let (header,_)=line.split_once("]: ")?;
    let header=header.trim_start();
    if !header.starts_with('['){return None;}
    let tag=header.rsplit('[').next()?.rsplit('/').next()?.to_ascii_uppercase();
    match tag.as_str(){"WARN"=>Some(false),"ERROR"|"FATAL"=>Some(true),_=>None}
}
fn kind(message:&str)->Kind{
    let l=message.to_ascii_lowercase();
    let has=|words:&[&str]|words.iter().any(|w|l.contains(*w));
    if has(&["shader","glsl","program link",".vsh",".fsh"]){Kind::Shader}
    else if has(&["sound","ogg","audio"]){Kind::Sound}
    else if has(&["pack.mcmeta","pack metadata","pack_format","min_format","max_format","resource pack format"]){Kind::Metadata}
    else if has(&["model","blockstate","block state"]){Kind::Model}
    else if has(&["texture","atlas","stitch","sprite",".png"]){Kind::Texture}
    else if has(&["resource","packsmith-review","resourcepack","resource pack"]){Kind::OtherResource}
    else{Kind::Other}
}
fn candidate_ids(message:&str)->Vec<String>{
    // Restrict IDs to the resource-location alphabet; never resolve them as
    // arbitrary paths. Exclude URL schemes and keep a small distinct sample.
    static RE:std::sync::OnceLock<regex::Regex>=std::sync::OnceLock::new();
    let re=RE.get_or_init(||regex::Regex::new(r"(?:^|[^A-Za-z0-9_.-])([a-z0-9_.-]+:[a-z0-9_./-]+)").expect("static resource ID regex"));
    let mut ids=Vec::new();
    for cap in re.captures_iter(message){
        let Some(m)=cap.get(1)else{continue;};let id=m.as_str();
        let Some((ns,p))=id.split_once(':')else{continue;};
        if id.len()>240||matches!(ns,"http"|"https"|"file")||p.starts_with('/')||p.split('/').any(|s|s.is_empty()||s=="."||s==".."){continue;}
        if !ids.iter().any(|x|x==id){ids.push(id.to_owned());}
        if ids.len()>=8{break;}
    }
    ids
}
fn scan(text:&str)->LogReview{
    let mut r=LogReview::default();
    for (i,line) in text.lines().enumerate(){
        r.lines+=1;
        let message=line.split_once("]: ").map(|(_,m)|m).unwrap_or(line);
        let lower=message.to_ascii_lowercase();
        if lower.starts_with("reloading resourcemanager:")||lower.starts_with("reloading resource manager:"){
            r.reloads+=1;
            if lower.split(|c:char|c.is_whitespace()||matches!(c,','|'['|']'|'(' | ')' | '"')).any(|p|p=="file/packsmith-review"||p=="packsmith-review"){r.pack_mentions+=1;}
        }
        let Some(error)=severity(line)else{continue;};
        if error{r.errors+=1;}else{r.warnings+=1;}
        let category=kind(message);
        let related=category!=Kind::Other;
        if related{r.related+=1;}
        if error||related{
            r.counts[category.index()]+=1;
            if r.findings.len()<MAX_LINES{
                let message:String=message.chars().take(600).collect();
                let ids=candidate_ids(&message);
                r.findings.push(Finding{line:i+1,error,kind:category,reload:r.reloads,message,ids});
            }else{r.omitted+=1;}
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
    for entry in [&logs,&path]{
        let m=fs::symlink_metadata(entry)?;
        if m.file_type().is_symlink(){bail!("Unexpected linked log location");}
        #[cfg(windows)]
        {use std::os::windows::fs::MetadataExt;if m.file_attributes()&0x400!=0{bail!("Unexpected reparse-point log location");}}
    }
    let f=fs::File::open(&path)?;
    let meta=f.metadata()?;
    if !meta.is_file()||meta.len()>LOG_LIMIT{bail!("Log exceeds 8 MiB or is not a regular file");}
    let mut bytes=Vec::new();f.take(LOG_LIMIT+1).read_to_end(&mut bytes)?;
    if bytes.len()as u64>LOG_LIMIT{bail!("Log exceeds 8 MiB");}
    Ok(scan(std::str::from_utf8(&bytes)?))
}
#[derive(Default)]
pub(crate) struct View{review:Option<LogReview>,notice:Option<String>,filter:Option<Kind>,errors_only:bool,latest_reload_only:bool}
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
            ui.weak(format!("리로드 목록에서 테스트 팩 이름이 나타난 횟수: {} · 실제 활성화/성공 여부는 확정할 수 없음",r.pack_mentions));
            ui.weak("문자열 기반 참고용 분류 · 다른 오류가 포함될 수 있음 · 버전/팩 활성화/게임 호환 성공 판정 없음");
            if r.reloads==0||r.pack_mentions==0||r.errors>0||r.related>0{ui.colored_label(Color32::YELLOW,"직접 확인 필요");}
            ui.horizontal_wrapped(|ui|{
                egui::ComboBox::from_id_salt("game-log-kind").selected_text(self.filter.map_or("전체 분류",Kind::label)).show_ui(ui,|ui|{
                    ui.selectable_value(&mut self.filter,None,"전체 분류");
                    for k in Kind::ALL{ui.selectable_value(&mut self.filter,Some(k),format!("{} ({})",k.label(),r.counts[k.index()]));}
                });
                ui.checkbox(&mut self.errors_only,"ERROR/FATAL만");
                ui.add_enabled(r.reloads>0,egui::Checkbox::new(&mut self.latest_reload_only,"마지막 리로드 이후만"));
            });
            let mut shown=0;
            egui::ScrollArea::vertical().id_salt("game-test-log").max_height(300.).show(ui,|ui|{
                for f in &r.findings{
                    if self.filter.is_some_and(|k|k!=f.kind)||(self.errors_only&&!f.error)||(self.latest_reload_only&&r.reloads>0&&f.reload!=r.reloads){continue;}
                    shown+=1;
                    ui.group(|ui|{
                        ui.colored_label(if f.error{Color32::LIGHT_RED}else{Color32::YELLOW},format!("{} · {} · {}줄",if f.error{"ERROR/FATAL"}else{"WARN"},f.kind.label(),f.line));
                        ui.label(&f.message);
                        if !f.ids.is_empty(){ui.weak(format!("리소스 ID 후보: {}",f.ids.join(", ")));}
                        ui.weak(f.kind.hint());
                    });
                }
            });
            if shown==0{ui.weak("표시할 후보 없음 · 호환성 성공을 의미하지 않음");}
            if r.omitted>0{ui.weak(format!("추가 로그 후보 {}줄 생략 · 필터 결과도 불완전할 수 있음",r.omitted));}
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
    #[test]fn classifies_severity_resource_candidates_and_reload_scope(){
        let r=scan(concat!(
            "[12:00:00] [Render thread/INFO]: Reloading ResourceManager: vanilla, file/packsmith-review\n",
            "[Render thread/WARN]: Unable to load model minecraft:block/stone\n",
            "[Render thread/INFO]: message contains [ERROR] and shader\n",
            "[Render thread/ERROR]: Shader minecraft:core/rendertype_solid.fsh failed\n",
            "[Render thread/INFO]: Reloading ResourceManager: vanilla, file/packsmith-review-old\n",
            "[Render thread/WARN]: Missing texture demo:block/a.png, demo:block/a.png\n",
            "[Render thread/FATAL]: unrelated failure\n",
        ));
        assert_eq!((r.reloads,r.pack_mentions,r.warnings,r.errors,r.related),(2,1,2,2,3));
        assert_eq!(r.findings.iter().map(|f|f.kind).collect::<Vec<_>>(),vec![Kind::Model,Kind::Shader,Kind::Texture,Kind::Other]);
        assert_eq!(r.findings[2].ids,vec!["demo:block/a.png"]);
        assert_eq!(r.findings[2].reload,2);assert_eq!(r.counts[Kind::Shader.index()],1);
        assert!(candidate_ids("https://example.com file:/tmp/data demo:../outside").is_empty());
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
