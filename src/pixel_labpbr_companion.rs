//! Companion publication, raw channel inspection and guarded replacement.
use super::{Project,preview,pixel_effects,pixel_sheet};
use crate::core::pbr_companion_name;
use eframe::egui::{self,TextureHandle,Ui};
use image::RgbaImage;
#[derive(Default)]
pub(super) struct Companions{
    inspected:Option<(String,RgbaImage)>,baseline:Option<(String,Vec<u8>)>,meta_baseline:Option<Vec<u8>>,confirm:bool,channel:usize,key:Option<usize>,tex:Option<TextureHandle>,notice:Option<String>,
}
impl Companions{
    pub(super) fn show(&mut self,ui:&mut Ui,project:&Project,source:&str,im:&RgbaImage,saved:Option<&[u8]>,open:&[&str],suffix:&str,draft:Option<&RgbaImage>,publish_meta:Option<&serde_json::Value>)->bool{
        let mut created=false;
        if pbr_companion_name(source,"n").is_err(){return false;}
        egui::CollapsingHeader::new("프로젝트 PBR 관련 파일").default_open(false).show(ui,|ui|{
            ui.weak("이름 규칙으로 연결한 후보입니다. 실제 셰이더 호환 여부는 확인하지 않습니다.");
            for kind in ["n","s"]{
                let name=pbr_companion_name(source,kind).expect("validated base texture");
                let exists=project.pbr_resource_exists(&name);
                let is_open=open.iter().any(|n|n.eq_ignore_ascii_case(&name)||n.eq_ignore_ascii_case(&format!("{name}.mcmeta")));
                ui.horizontal_wrapped(|ui|{
                    ui.label(&name);
                    match &exists{
                        Ok(true)=>{ui.weak("존재");},
                        Ok(false)=>{ui.weak("없음");},
                        Err(e)=>{ui.colored_label(egui::Color32::YELLOW,format!("{e:#}"));},
                    }
                    if is_open{ui.weak("편집 탭 열림");}
                    if ui.add_enabled(matches!(exists,Ok(true))&&!is_open,egui::Button::new("저장된 채널 확인")).clicked(){
                        self.inspected=None;self.baseline=None;self.meta_baseline=None;self.confirm=false;self.tex=None;self.key=None;
                        let result=(||->anyhow::Result<(RgbaImage,Option<Vec<u8>>,Option<Vec<u8>>)>{
                            if let Some(bytes)=project.read_pbr_override(&name)?{
                                let dims=image::ImageReader::with_format(std::io::Cursor::new(&bytes),image::ImageFormat::Png).into_dimensions()?;
                                if dims.0==0||dims.1==0||dims.0>4096||dims.1>4096||dims.0 as u64*dims.1 as u64>4*1024*1024{anyhow::bail!("PNG dimensions exceed inspector limit");}
                                let data=image::load_from_memory_with_format(&bytes,image::ImageFormat::Png)?.to_rgba8();
                                let meta=project.read_pbr_override_meta(&name)?;
                                Ok((data,Some(bytes),meta))
                            }else{
                                let path=project.local(&name).ok_or_else(||anyhow::anyhow!("로컬 파일 없음"))?;
                                Ok((pixel_sheet::read_frame(&path)?,None,None))
                            }
                        })();
                        match result{
                            Ok((v,bytes,meta))=>{self.notice=None;self.inspected=Some((name.clone(),v));self.baseline=bytes.map(|b|(name.clone(),b));self.meta_baseline=meta;},
                            Err(e)=>self.notice=Some(format!("읽기 실패: {e:#}")),
                        }
                    }
                });
            }
            let name=pbr_companion_name(source,suffix).expect("validated suffix");
            let absent=matches!(project.pbr_resource_exists(&name),Ok(false));
            let source_meta_closed=!open.iter().any(|n|n.eq_ignore_ascii_case(&format!("{source}.mcmeta")));
            let source_meta_exists=project.pbr_resource_exists(&format!("{source}.mcmeta"));
            let no_meta=matches!(&source_meta_exists,Ok(false))&&source_meta_closed;
            let animated=matches!(&source_meta_exists,Ok(true))&&source_meta_closed&&publish_meta.is_some();
            let target_closed=!open.iter().any(|n|n.eq_ignore_ascii_case(&name)||n.eq_ignore_ascii_case(&format!("{name}.mcmeta")));
            let target_meta_absent=matches!(project.pbr_resource_exists(&format!("{name}.mcmeta")),Ok(false));
            let enabled=absent&&target_meta_absent&&(no_meta||animated)&&target_closed&&saved.is_some()&&draft.is_some_and(|d|d.dimensions()==im.dimensions());
            ui.weak("원본 저장 후 생성 · 애니메이션은 새 PNG와 mcmeta 함께 저장 · 기존 애니메이션은 두 파일 확인 및 백업 후 갱신 · 일반 픽셀 편집기로 알파 데이터 수정 주의");
            if matches!(&source_meta_exists,Ok(true)){ui.weak("원본 mcmeta 저장 및 탭 닫기 후 PBR 설정 다시 읽기. 저장된 메타데이터 전체를 복제합니다.");}
            if ui.add_enabled(enabled,egui::Button::new(if animated{format!("_{suffix}.png + mcmeta 함께 추가")}else{format!("현재 생성 결과를 _{suffix}.png로 추가")})).clicked(){
                if let (Some(bytes),Some(data))=(saved,draft){
                    let result=if animated{
                        match publish_meta{Some(m)=>project.create_animated_pbr_companion(source,suffix,bytes,m,data),None=>Err(anyhow::anyhow!("Missing animation metadata"))}
                    }else{project.create_pbr_companion(source,suffix,bytes,data)};
                    match result{
                        Ok(n)=>{created=true;self.notice=Some(format!("추가 완료: {n}"));self.inspected=Some((n,data.clone()));self.baseline=None;self.meta_baseline=None;self.confirm=false;self.key=None;self.tex=None;},
                        Err(e)=>self.notice=Some(format!("추가 실패: {e:#}")),
                    }
                }
            }
            let inspected_target=self.baseline.as_ref().is_some_and(|(n,_)|n==&name)&&self.inspected.as_ref().is_some_and(|(n,d)|n==&name&&d.dimensions()==im.dimensions());
            let animated_update=animated&&self.meta_baseline.is_some()&&!target_meta_absent;
            let static_update=no_meta&&target_meta_absent&&self.meta_baseline.is_none();
            let update_ready=inspected_target&&(static_update||animated_update)&&target_closed&&saved.is_some()&&draft.is_some_and(|d|d.dimensions()==im.dimensions());
            if !update_ready{self.confirm=false;}
            ui.weak("기존 프로젝트 파일 갱신은 대상 채널을 다시 확인한 뒤에만 가능. 이전 파일은 프로젝트 백업에 보존됩니다.");
            if animated_update{ui.weak("기존 PNG 및 mcmeta가 모두 백업되며, mcmeta는 원본의 저장된 설정 전체로 교체됩니다.");}
            ui.add_enabled(update_ready,egui::Checkbox::new(&mut self.confirm,if animated_update{"확인한 PNG + mcmeta를 현재 결과 및 원본 설정으로 교체"}else{"확인한 기존 파일을 현재 생성 결과로 교체"}));
            if ui.add_enabled(update_ready&&self.confirm,egui::Button::new(if animated_update{format!("기존 _{suffix}.png + mcmeta 갱신")}else{format!("기존 _{suffix}.png 갱신")})).clicked(){
                if let (Some(bytes),Some(data),Some((_,expected)))=(saved,draft,&self.baseline){
                    let result=if animated_update{
                        match (publish_meta,self.meta_baseline.as_deref()){
                            (Some(m),Some(old))=>project.update_animated_pbr_companion(source,suffix,bytes,m,expected,old,data),
                            _=>Err(anyhow::anyhow!("Missing inspected metadata")),
                        }
                    }else{project.update_pbr_companion(source,suffix,bytes,expected,data)};
                    match result{
                        Ok(backup)=>{created=true;self.notice=Some(format!("갱신 완료 · 백업: {}",backup.display()));self.inspected=Some((name.clone(),data.clone()));self.key=None;self.tex=None;},
                        Err(e)=>self.notice=Some(format!("갱신 실패: {e:#}")),
                    }
                }
                self.confirm=false;self.baseline=None;self.meta_baseline=None;
            }
            if let Some((name,data))=&self.inspected{
                ui.label(format!("저장본 읽기 전용: {name} · {} × {}",data.width(),data.height()));
                if let Some(bytes)=&self.meta_baseline{
                    let parsed=serde_json::from_slice::<serde_json::Value>(bytes.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(bytes));
                    match parsed.map_err(anyhow::Error::from).and_then(|v|crate::animation::Animation::parse(&v,data.width(),data.height())){
                        Ok(Some(a))=>{ui.label(format!("저장된 애니메이션: {} × {} px · {} 단계 · {} ticks · 보간 {}",a.width,a.height,a.frames.len(),a.total,a.interpolate));},
                        Ok(None)=>{ui.colored_label(egui::Color32::YELLOW,"저장된 mcmeta에 animation 없음");},
                        Err(e)=>{ui.colored_label(egui::Color32::YELLOW,format!("기존 mcmeta 오류: {e:#}"));},
                    }
                }
                if data.dimensions()!=im.dimensions(){ui.colored_label(egui::Color32::YELLOW,"원본과 크기가 다릅니다.");}
                ui.horizontal_wrapped(|ui|{
                    for (i,l) in ["R","G","B","A","RGB"].iter().enumerate(){ui.selectable_value(&mut self.channel,i,*l);}
                });
                if self.key!=Some(self.channel){
                    pixel_effects::upload(ui,&mut self.tex,"labpbr-companion-inspect",&preview(data,self.channel));self.key=Some(self.channel);
                }
                if let Some(t)=&self.tex{pixel_effects::show_texture(ui,t,ui.available_width().clamp(48.,192.));}
            }
            if let Some(n)=&self.notice{ui.label(n);}
        });
        created
    }
}
