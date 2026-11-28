//! New companion publication and read-only raw channel inspection.
use super::{Project,preview,pixel_effects,pixel_sheet};
use crate::core::pbr_companion_name;
use eframe::egui::{self,TextureHandle,Ui};
use image::RgbaImage;
#[derive(Default)]
pub(super) struct Companions{
    inspected:Option<(String,RgbaImage)>,channel:usize,key:Option<usize>,tex:Option<TextureHandle>,notice:Option<String>,
}
impl Companions{
    pub(super) fn show(&mut self,ui:&mut Ui,project:&Project,source:&str,im:&RgbaImage,saved:Option<&[u8]>,open:&[&str],suffix:&str,draft:Option<&RgbaImage>)->bool{
        let mut created=false;
        if pbr_companion_name(source,"n").is_err(){return false;}
        egui::CollapsingHeader::new("프로젝트 PBR 관련 파일").default_open(false).show(ui,|ui|{
            ui.weak("이름 규칙으로 연결한 후보입니다. 실제 셰이더 호환 여부는 확인하지 않습니다.");
            for kind in ["n","s"]{
                let name=pbr_companion_name(source,kind).expect("validated base texture");
                let exists=project.pbr_resource_exists(&name);
                let is_open=open.iter().any(|n|n.eq_ignore_ascii_case(&name));
                ui.horizontal_wrapped(|ui|{
                    ui.label(&name);
                    match &exists{
                        Ok(true)=>{ui.weak("존재");},
                        Ok(false)=>{ui.weak("없음");},
                        Err(e)=>{ui.colored_label(egui::Color32::YELLOW,format!("{e:#}"));},
                    }
                    if is_open{ui.weak("편집 탭 열림");}
                    if ui.add_enabled(matches!(exists,Ok(true))&&!is_open,egui::Button::new("저장된 채널 확인")).clicked(){
                        self.inspected=None;self.tex=None;self.key=None;
                        let result=project.local(&name).ok_or_else(||anyhow::anyhow!("로컬 파일 없음")).and_then(|p|pixel_sheet::read_frame(&p));
                        match result{
                            Ok(v)=>{self.notice=None;self.inspected=Some((name.clone(),v));},
                            Err(e)=>self.notice=Some(format!("읽기 실패: {e:#}")),
                        }
                    }
                });
            }
            let name=pbr_companion_name(source,suffix).expect("validated suffix");
            let absent=matches!(project.pbr_resource_exists(&name),Ok(false));
            let no_meta=matches!(project.pbr_resource_exists(&format!("{source}.mcmeta")),Ok(false))&&!open.iter().any(|n|n.eq_ignore_ascii_case(&format!("{source}.mcmeta")));
            let target_closed=!open.iter().any(|n|n.eq_ignore_ascii_case(&name)||n.eq_ignore_ascii_case(&format!("{name}.mcmeta")));
            let enabled=absent&&no_meta&&target_closed&&saved.is_some()&&draft.is_some_and(|d|d.dimensions()==im.dimensions());
            ui.weak("새 파일만 생성 · 원본 저장 후 생성 필요 · 애니메이션 미지원 · 일반 픽셀 편집기로 알파 데이터 수정 주의");
            if ui.add_enabled(enabled,egui::Button::new(format!("현재 생성 결과를 _{suffix}.png로 추가"))).clicked(){
                if let (Some(bytes),Some(data))=(saved,draft){
                    match project.create_pbr_companion(source,suffix,bytes,data){
                        Ok(n)=>{created=true;self.notice=Some(format!("추가 완료: {n}"));self.inspected=Some((n,data.clone()));self.key=None;self.tex=None;},
                        Err(e)=>self.notice=Some(format!("추가 실패: {e:#}")),
                    }
                }
            }
            if let Some((name,data))=&self.inspected{
                ui.label(format!("저장본 읽기 전용: {name} · {} × {}",data.width(),data.height()));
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
