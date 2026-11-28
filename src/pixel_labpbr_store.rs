//! Versioned editor-only material settings and mask snapshots.
use super::{Lab,Material,masks,specular,MAX_PIXELS,Project};
use anyhow::{bail,Result};
use eframe::egui::{self,Ui};
use image::RgbaImage;
use serde::{Serialize,Deserialize};
use sha1::{Sha1,Digest};
use std::{fs,io::{Read,Write},path::Path};
const MAX_BYTES:u64=5*1024*1024;
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved{
    version:u32,name:String,width:u32,height:u32,fingerprint:String,
    params:Material,alternate:Material,normal_alternate:masks::NormalOverride,
    specular_enabled:bool,normal_enabled:bool,specular_mask:Vec<u8>,normal_mask:Vec<u8>,
}
fn fingerprint(im:&RgbaImage)->String{
    let mut h=Sha1::new();
    h.update(b"packsmith-pbr-rgba-v1");h.update(im.width().to_le_bytes());h.update(im.height().to_le_bytes());h.update(im.as_raw());
    format!("{:x}",h.finalize())
}
fn validate_material(p:Material)->Result<()>{
    if p.strength>800{bail!("Invalid stored normal strength");}
    specular(p)?;Ok(())
}
impl Saved{
    fn capture(lab:&Lab,name:&str,im:&RgbaImage)->Result<Self>{
        let(w,h)=im.dimensions();
        if w==0||h==0||w as u64*h as u64>MAX_PIXELS{bail!("Invalid source size");}
        let s=Self{version:1,name:name.into(),width:w,height:h,fingerprint:fingerprint(im),
            params:lab.params,alternate:lab.alternate,normal_alternate:lab.normal_alternate,
            specular_enabled:lab.mask_enabled,normal_enabled:lab.normal_mask_enabled,
            specular_mask:lab.mask.snapshot(im)?,normal_mask:lab.normal_mask.snapshot(im)?};
        s.validate(name,im)?;Ok(s)
    }
    fn validate(&self,name:&str,im:&RgbaImage)->Result<()>{
        if self.version!=1||self.name!=name||im.dimensions()!=(self.width,self.height)||self.width==0||self.height==0||self.width as u64*self.height as u64>MAX_PIXELS||self.fingerprint!=fingerprint(im){bail!("PBR settings do not match this texture revision");}
        validate_material(self.params)?;validate_material(self.alternate)?;
        if self.normal_alternate.fixed_height==0{bail!("Invalid stored height");}
        Ok(())
    }
    fn apply(self,lab:&mut Lab,name:&str,im:&RgbaImage)->Result<()>{
        self.validate(name,im)?;
        // Validate both masks before modifying any live state.
        let spec=masks::Mask::from_snapshot(im,self.specular_mask)?;
        let normal=masks::Mask::from_snapshot(im,self.normal_mask)?;
        lab.clear_output();lab.params=self.params;lab.alternate=self.alternate;lab.normal_alternate=self.normal_alternate;
        lab.mask=spec;lab.normal_mask=normal;lab.mask_enabled=self.specular_enabled;lab.normal_mask_enabled=self.normal_enabled;
        Ok(())
    }
}
fn save(path:&Path,s:&Saved,overwrite:bool)->Result<()>{
    let bytes=serde_json::to_vec(s)?;
    if bytes.len() as u64>MAX_BYTES{bail!("PBR settings exceed size limit");}
    if overwrite{return crate::core::atomic(path,&bytes);}
    let parent=path.parent().ok_or_else(||anyhow::anyhow!("Missing PBR directory"))?;
    fs::create_dir_all(parent)?;
    let mut f=tempfile::NamedTempFile::new_in(parent)?;
    f.write_all(&bytes)?;f.as_file().sync_all()?;f.persist_noclobber(path)?;Ok(())
}
fn load(path:&Path)->Result<Saved>{
    let mut bytes=Vec::new();
    fs::File::open(path)?.take(MAX_BYTES+1).read_to_end(&mut bytes)?;
    if bytes.len() as u64>MAX_BYTES{bail!("PBR settings exceed size limit");}
    Ok(serde_json::from_slice(&bytes)?)
}
impl Lab{
    pub(super) fn store_ui(&mut self,ui:&mut Ui,project:&Project,name:&str,im:&RgbaImage){
        egui::CollapsingHeader::new("프로젝트 재질 설정 저장 / 복원").default_open(false).show(ui,|ui|{
            ui.weak("현재 합성 픽셀과 정확히 일치하는 버전의 두 마스크 및 재질 설정을 프로젝트 전용 폴더에 저장합니다. 리소스팩 ZIP에는 포함되지 않습니다.");
            ui.weak("원본 텍스처도 저장해야 다음 실행에서 같은 버전을 복원할 수 있습니다. 실행 취소 이력과 생성된 PNG는 저장하지 않습니다.");
            ui.checkbox(&mut self.store_overwrite,"기존 동일 버전 설정 덮어쓰기 허용");
            if ui.button("현재 재질 설정 저장").clicked(){
                let result=(||{
                    let saved=Saved::capture(self,name,im)?;
                    let path=project.pbr_path(name,&saved.fingerprint)?;
                    save(&path,&saved,self.store_overwrite)
                })();
                self.store_overwrite=false;
                self.store_notice=Some(match result{Ok(())=>"프로젝트 설정 저장 완료".into(),Err(e)=>format!("저장 실패: {e:#}")});
            }
            ui.checkbox(&mut self.store_replace,"현재 편집 설정과 마스크 이력을 교체하는 데 동의");
            if ui.add_enabled(self.store_replace,egui::Button::new("일치하는 저장 설정 복원")).clicked(){
                let result=(||{
                    let path=project.pbr_path(name,&fingerprint(im))?;
                    load(&path)?.apply(self,name,im)
                })();
                self.store_replace=false;
                self.store_notice=Some(match result{Ok(())=>"프로젝트 설정 복원 완료".into(),Err(e)=>format!("복원 실패: {e:#}")});
            }
            if let Some(s)=&self.store_notice{ui.label(s);}
        });
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    use image::Rgba;
    fn source()->RgbaImage{RgbaImage::from_fn(2,2,|x,y|Rgba([x as u8*100,y as u8*100,0,if x==1&&y==1{0}else{255}]))}
    const NAME:&str="assets/minecraft/textures/block/test.png";
    #[test]fn roundtrip_settings_and_two_masks(){
        let im=source();let mut l=Lab::default();
        l.params.ao=25;l.alternate.metal=true;l.normal_alternate.fixed_height=71;
        l.mask_enabled=true;l.normal_mask_enabled=true;
        l.mask=masks::Mask::from_snapshot(&im,vec![1,0,0,0]).unwrap();
        l.normal_mask=masks::Mask::from_snapshot(&im,vec![0,1,1,0]).unwrap();
        let s=Saved::capture(&l,NAME,&im).unwrap();
        let dir=tempfile::tempdir().unwrap();let p=dir.path().join("s.json");
        save(&p,&s,false).unwrap();assert!(save(&p,&s,false).is_err());
        save(&p,&s,true).unwrap();
        let mut n=Lab::default();load(&p).unwrap().apply(&mut n,NAME,&im).unwrap();
        assert_eq!(n.params,l.params);assert_eq!(n.alternate,l.alternate);assert_eq!(n.normal_alternate,l.normal_alternate);
        assert!(n.mask_enabled&&n.normal_mask_enabled);
        assert_eq!(n.mask.snapshot(&im).unwrap(),vec![1,0,0,0]);assert_eq!(n.normal_mask.snapshot(&im).unwrap(),vec![0,1,1,0]);
    }
    #[test]fn fingerprint_includes_pixels_and_dimensions(){
        let a=source();let mut b=a.clone();b.put_pixel(0,0,Rgba([1,0,0,255]));
        assert_ne!(fingerprint(&a),fingerprint(&b));
        let b=RgbaImage::from_raw(1,4,a.as_raw().clone()).unwrap();
        assert_ne!(fingerprint(&a),fingerprint(&b));
    }
    #[test]fn wrong_source_or_version_leaves_live_state_unchanged(){
        let im=source();let mut l=Lab::default();l.params.ao=17;
        let s=Saved::capture(&l,NAME,&im).unwrap();let mut other=Lab::default();other.params.ao=99;
        assert!(s.apply(&mut other,"other.png",&im).is_err());assert_eq!(other.params.ao,99);
        let mut s=Saved::capture(&l,NAME,&im).unwrap();s.version=2;
        assert!(s.apply(&mut other,NAME,&im).is_err());assert_eq!(other.params.ao,99);
        let mut b=im.clone();b.put_pixel(0,0,Rgba([3,0,0,255]));
        assert!(Saved::capture(&l,NAME,&im).unwrap().apply(&mut other,NAME,&b).is_err());
    }
    #[test]fn invalid_material_or_mask_is_transactional(){
        let im=source();let mut l=Lab::default();l.params.ao=42;
        let mut s=Saved::capture(&l,NAME,&im).unwrap();s.normal_mask=vec![0,0,0,1];s.params.ao=3;
        assert!(s.apply(&mut l,NAME,&im).is_err());assert_eq!(l.params.ao,42);
        let mut s=Saved::capture(&l,NAME,&im).unwrap();s.params.strength=801;
        assert!(s.apply(&mut l,NAME,&im).is_err());assert_eq!(l.params.ao,42);
        assert!(masks::Mask::from_snapshot(&im,vec![2,0,0,0]).is_err());
        assert!(masks::Mask::from_snapshot(&im,vec![1]).is_err());
    }
    #[test]fn bounded_and_malformed_file_rejected(){
        let d=tempfile::tempdir().unwrap();let p=d.path().join("s.json");
        fs::write(&p,b"{}").unwrap();assert!(load(&p).is_err());
        fs::File::create(&p).unwrap().set_len(MAX_BYTES+1).unwrap();assert!(load(&p).is_err());
    }
}
