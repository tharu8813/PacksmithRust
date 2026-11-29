//! Opt-in isolated launcher directory and bounded local game log review.
//! Never launches Minecraft, changes launcher profiles, or claims a game pass.
use anyhow::{bail,Context,Result};
use sha1::{Digest,Sha1};
use std::collections::BTreeMap;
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
struct Finding{line:usize,error:bool,kind:Kind,reload:usize,message:String,ids:Vec<String>,message_hash:[u8;20]}
#[derive(Default)]
struct LogReview{digest:[u8;20],lines:usize,reloads:usize,pack_mentions:usize,warnings:usize,errors:usize,related:usize,omitted:usize,counts:[usize;7],findings:Vec<Finding>}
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
// Only exact catalog entries can become navigation targets. IDs can refer
// to several different resource types or to the *target* game version.
fn resource_paths(id:&str,k:Kind)->Vec<String>{
    let Some((ns,tail))=id.split_once(':')else{return vec![];};
    if ns.is_empty()||tail.is_empty()||id.len()>240
        ||!ns.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b"_.-".contains(&b))
        ||!tail.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b"_./-".contains(&b))
        ||tail.split('/').any(|p|p.is_empty()||p=="."||p=="..")
        ||matches!(ns,"http"|"https"|"file"){return vec![];}
    let mut out=std::collections::BTreeSet::new();
    let mut add=|relative:&str|{let n=format!("assets/{ns}/{relative}");if crate::core::safe_path(&n).is_ok(){out.insert(n);}};
    let qualified=["textures/","models/","blockstates/","items/","shaders/","sounds/","atlases/","font/","lang/","particles/"].iter().any(|p|tail.starts_with(p))||tail=="sounds.json";
    if qualified{add(tail);}
    let known_suffix=[".png.mcmeta",".png",".json",".vsh",".fsh",".glsl",".vert",".frag",".ogg"].into_iter().find(|s|tail.ends_with(s));
    let mut with_suffix=|prefix:&str,suffix:&str|{
        if qualified&&!tail.starts_with(prefix){return;}
        let relative=tail.strip_prefix(prefix).unwrap_or(tail);
        if known_suffix.is_some_and(|s|s!=suffix){
            if !(suffix==".png.mcmeta"&&known_suffix==Some(".png")){return;}
            add(&format!("{prefix}{relative}.mcmeta"));return;
        }
        let relative=if relative.ends_with(suffix){relative.to_owned()}else{format!("{relative}{suffix}")};
        add(&format!("{prefix}{relative}"));
    };
    match k{
        Kind::Texture=>{
            with_suffix("textures/",".png");
            with_suffix("textures/",".png.mcmeta");
            with_suffix("atlases/",".json");
        }
        Kind::Model=>{
            with_suffix("models/",".json");
            with_suffix("blockstates/",".json");
            with_suffix("items/",".json");
            // A model error can also mention its missing texture.
            with_suffix("textures/",".png");
        }
        Kind::Shader=>{
            for suffix in [".vsh",".fsh",".glsl",".json",".vert",".frag"]{
                with_suffix("shaders/",suffix);
            }
            // Older log messages use bare core/include program names.
            if !tail.contains('/'){
                for prefix in ["shaders/core/","shaders/include/"]{
                    for suffix in [".vsh",".fsh",".glsl",".json"]{with_suffix(prefix,suffix);}
                }
            }
        }
        Kind::Sound=>{
            with_suffix("sounds/",".ogg");
            // Event IDs refer to a namespace registry, not necessarily an OGG.
            add("sounds.json");
        }
        Kind::Metadata|Kind::OtherResource|Kind::Other=>{}
    }
    out.into_iter().collect()
}
fn matching_entries<'a>(f:&Finding,entries:&'a [crate::catalog::Entry])->Vec<&'a crate::catalog::Entry>{
    let mut names=std::collections::BTreeSet::new();
    for id in &f.ids{names.extend(resource_paths(id,f.kind));}
    if f.kind==Kind::Metadata&&f.message.to_ascii_lowercase().contains("pack.mcmeta"){names.insert("pack.mcmeta".into());}
    // catalog::build emits entries in sorted BTreeSet order.
    names.iter().filter_map(|name|entries.binary_search_by(|e|e.name.as_str().cmp(name.as_str())).ok().map(|i|&entries[i])).collect()
}
fn scan(text:&str)->LogReview{
    let mut r=LogReview{digest:Sha1::digest(text.as_bytes()).into(),..Default::default()};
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
                let message_hash=Sha1::digest(message.as_bytes()).into();
                let message:String=message.chars().take(600).collect();
                let ids=candidate_ids(&message);
                r.findings.push(Finding{line:i+1,error,kind:category,reload:r.reloads,message,ids,message_hash});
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
type FindingKey=(bool,usize,[u8;20]);
struct DeltaRow<'a>{finding:&'a Finding,before:usize,after:usize}
fn compare_logs<'a>(before:&'a LogReview,after:&'a LogReview)->Vec<DeltaRow<'a>>{
    let mut rows:BTreeMap<FindingKey,DeltaRow<'a>>=BTreeMap::new();
    for (review,is_after) in [(before,false),(after,true)]{
        for f in &review.findings{
            let row=rows.entry((f.error,f.kind.index(),f.message_hash)).or_insert(DeltaRow{finding:f,before:0,after:0});
            if is_after{row.after+=1;}else{row.before+=1;}
        }
    }
    let mut rows:Vec<_>=rows.into_values().collect();
    rows.sort_by_key(|r|(if r.before==0{0}else if r.after==0{2}else{1},!r.finding.error,r.finding.line));
    rows
}
#[derive(Default)]
pub(crate) struct View{baseline:Option<LogReview>,review:Option<LogReview>,notice:Option<String>,filter:Option<Kind>,errors_only:bool,latest_reload_only:bool}
impl View{
    // Only a successful same-environment replacement rolls the current read
    // into the baseline. Never silently reuse a baseline from two packs ago.
    pub(crate) fn after_pack_refresh(&mut self){
        self.baseline=self.review.take();
        self.notice=None;
    }
    fn inspect(&mut self,root:&Path){
        match read_log(root){
            Ok(r) if self.baseline.as_ref().is_some_and(|b|b.digest==r.digest)=>{
                self.notice=Some("이전 로그와 내용이 동일합니다. 새 게임 실행 후 다시 검사하세요.".into());
            }
            Ok(r)=>{self.review=Some(r);self.notice=None;}
            Err(e)=>self.notice=Some(format!("로그 읽기 실패 (기존 검사 결과 유지): {e:#}")),
        }
    }
    fn show_delta(&self,ui:&mut Ui){
        let Some(before)=&self.baseline else{return;};
        crate::ui_kit::section(ui,"테스트 팩 갱신 전후 로그 비교","▷","테스트 팩 갱신 전후 로그 비교",false,|ui|{
            let Some(after)=&self.review else{ui.weak("갱신 전 검사 결과 보존됨 · 게임을 다시 실행하고 새 로그를 검사하세요.");return;};
            let rows=compare_logs(before,after);
            let new=rows.iter().filter(|r|r.before==0).count();
            let absent=rows.iter().filter(|r|r.after==0).count();
            let repeated=rows.len()-new-absent;
            ui.label(format!("새 후보 {new} · 반복 후보 {repeated} · 새 로그에서 미발견 {absent}"));
            ui.weak("전체 로그의 보존된 후보를 오류 수준(경고/오류)·분류·원문 메시지 기준으로 비교합니다. 시간/스레드 헤더는 제외합니다. 현재 표시 필터와 별개입니다. 미발견은 해결 확정이 아닙니다.");
            if before.omitted>0||after.omitted>0{ui.colored_label(Color32::YELLOW,"후보 생략이 있어 횟수와 미발견 결과가 불완전합니다.");}
            if before.pack_mentions==0||after.pack_mentions==0||before.reloads==0||after.reloads==0{ui.colored_label(Color32::YELLOW,"두 로그 모두에서 테스트 팩 리로드가 관찰되지 않았습니다. 비교 신뢰도가 제한됩니다.");}
            ui.weak("내용이 달라진 로그도 갱신 이후 실행의 증거는 아닙니다. 같은 버전/환경/행동으로 직접 재검증하세요.");
            egui::ScrollArea::vertical().id_salt("game-log-delta").max_height(220.).show(ui,|ui|{
                for row in rows{
                    let label=if row.before==0{"새 후보"}else if row.after==0{"미발견"}else{"반복"};
                    ui.label(format!("{label} · {} · {} → {}회 · {}",row.finding.kind.label(),row.before,row.after,row.finding.message));
                }
            });
        });
    }
    pub(crate) fn show(&mut self,ui:&mut Ui,root:&Path,target:&str,source:&str,entries:&[crate::catalog::Entry])->Option<String>{
        let mut open=None;
        ui.strong(format!("수동 게임 테스트 · Minecraft Java {target}"));
        ui.label(format!("게임 디렉터리: {}",root.display()));
        ui.weak("1. 공식 런처에서 새 설치 설정을 만들고 대상 버전과 위 게임 디렉터리를 지정하세요.");
        ui.weak("2. 직접 실행하고 리소스팩에서 packsmith-review를 활성화하세요. F3+T로 리소스를 다시 로드하고 필요한 경우 새 테스트 월드를 생성하세요.");
        ui.weak("3. 게임을 종료한 뒤 로그를 검사하세요. 기존 월드/런처 프로필은 변경하지 않습니다.");
        if ui.button("테스트 환경 logs/latest.log 검사").clicked(){
            self.inspect(root);
        }
        if let Some(n)=&self.notice{ui.colored_label(Color32::YELLOW,n);}
        self.show_delta(ui);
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
            ui.weak(format!("파일 연결은 현재 원본 프로젝트 ({source}) 카탈로그 기준입니다. 대상 게임 ({target})의 파일이나 생성한 테스트 팩을 직접 열지 않습니다. 후보는 원인 확정이 아닙니다."));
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
                        let matches=matching_entries(f,entries);
                        if matches.is_empty(){
                            if !f.ids.is_empty()||f.kind==Kind::Metadata{ui.weak("현재 프로젝트 카탈로그에 연결 가능한 파일 없음 · 대상 버전 차이 또는 누락 가능");}
                        }else{
                            ui.weak(format!("현재 프로젝트 파일 후보 {}개 · 직접 선택",matches.len()));
                            for e in matches.iter().take(12){
                                ui.horizontal_wrapped(|ui|{
                                    ui.label(if e.modified{"수정본"}else{"바닐라"});
                                    if ui.small_button(&e.name).on_hover_text("현재 원본 프로젝트의 리소스 편집기 열기").clicked(){open=Some(e.name.clone());}
                                });
                            }
                            if matches.len()>12{ui.weak(format!("추가 파일 후보 {}개 생략",matches.len()-12));}
                        }
                    });
                }
            });
            if shown==0{ui.weak("표시할 후보 없음 · 호환성 성공을 의미하지 않음");}
            if r.omitted>0{ui.weak(format!("추가 로그 후보 {}줄 생략 · 필터 결과도 불완전할 수 있음",r.omitted));}
        }
        open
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
    #[test]fn navigation_matches_only_catalog_and_keeps_ambiguous_candidates(){
        let t=tempfile::tempdir().unwrap();
        let v=crate::core::Vanilla::open(t.path(),"1.20.1").unwrap();
        let p=crate::core::Project::create(t.path().join("project"),"test".into(),v,(15,0)).unwrap();
        for name in ["assets/demo/models/block/stone.json","assets/demo/textures/block/stone.png","assets/demo/shaders/core/test.fsh","assets/demo/sounds.json","assets/demo/sounds/test.ogg"]{p.save(name,b"{}").unwrap();}
        let entries=crate::catalog::build(&p).unwrap();
        let r=scan(concat!(
            "[Render thread/WARN]: Missing model demo:block/stone\n",
            "[Render thread/ERROR]: Shader demo:core/test.fsh failed\n",
            "[Render thread/WARN]: Sound demo:test missing\n",
            "[Render thread/ERROR]: Invalid pack.mcmeta\n",
            "[Render thread/WARN]: Missing texture demo:missing\n"
        ));
        let names=|i:usize|matching_entries(&r.findings[i],&entries).iter().map(|e|e.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(0),vec!["assets/demo/models/block/stone.json","assets/demo/textures/block/stone.png"]);
        assert_eq!(names(1),vec!["assets/demo/shaders/core/test.fsh"]);
        assert_eq!(names(2),vec!["assets/demo/sounds.json","assets/demo/sounds/test.ogg"]);
        assert_eq!(names(3),vec!["pack.mcmeta"]);
        assert!(names(4).is_empty());
        assert_eq!(resource_paths("demo:shaders/core/test.fsh",Kind::Shader),vec!["assets/demo/shaders/core/test.fsh"]);
        assert!(!resource_paths("demo:block/stone.png",Kind::Texture).iter().any(|n|n.ends_with(".png.png")));
        for bad in ["demo:../x","demo:/x","../x:a","demo:abc//def","https:example","demo:C:/x","demo:con"]{
            assert!(resource_paths(bad,Kind::Texture).is_empty(),"{bad}");
        }
    }
    #[test]fn log_delta_counts_full_messages_and_ignores_header(){
        let before=scan(concat!("[12:00:00] [Render thread/WARN]: Missing texture demo:a\n","[12:00:01] [Render thread/WARN]: Missing texture demo:a\n","[Render thread/ERROR]: Shader old failed\n"));
        let after=scan(concat!("[13:00:00] [Worker/WARN]: Missing texture demo:a\n","[Worker/ERROR]: Shader new failed\n"));
        let rows=compare_logs(&before,&after);
        assert_eq!(rows.len(),3);
        assert!(rows.iter().any(|r|r.before==2&&r.after==1));
        assert!(rows.iter().any(|r|r.before==1&&r.after==0));
        assert!(rows.iter().any(|r|r.before==0&&r.after==1));
        let prefix="model ".repeat(110);
        let a=scan(&format!("[Worker/ERROR]: {prefix}a"));
        let b=scan(&format!("[Worker/ERROR]: {prefix}b"));
        assert_eq!(a.findings[0].message,b.findings[0].message);
        assert_eq!(compare_logs(&a,&b).len(),2);
    }
    #[test]fn refresh_retains_baseline_and_rejects_identical_log(){
        let t=tempfile::tempdir().unwrap();fs::create_dir(t.path().join("logs")).unwrap();
        let path=t.path().join("logs/latest.log");
        fs::write(&path,"[Worker/ERROR]: Shader old failed").unwrap();
        let mut v=View::default();v.inspect(t.path());v.after_pack_refresh();
        assert!(v.baseline.is_some()&&v.review.is_none());
        v.inspect(t.path());assert!(v.review.is_none()&&v.notice.is_some());
        fs::write(&path,"[Worker/ERROR]: Shader new failed").unwrap();
        v.inspect(t.path());assert!(v.review.is_some()&&v.notice.is_none());
        fs::remove_file(&path).unwrap();v.inspect(t.path());assert!(v.review.is_some());
        v.after_pack_refresh();assert!(v.baseline.is_some()&&v.review.is_none());
        v.after_pack_refresh();assert!(v.baseline.is_none());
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
