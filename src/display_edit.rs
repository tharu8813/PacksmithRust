//! Model display transforms. Preview-only geometry; JSON forms modify local contexts.
use crate::{mesh::{self,Mesh},model_resolver::Resolved};
use anyhow::{bail,Result,Context as _};
use eframe::egui::{self,Color32};
use serde_json::{Value,json};
use std::path::Path;

#[derive(Clone,Copy,Debug,Default,Eq,PartialEq)]
pub enum Context{#[default] Gui,Ground,Fixed,Head,FirstRight,FirstLeft,ThirdRight,ThirdLeft,OnShelf}
impl Context{
    pub const ALL:[Self;9]=[Self::Gui,Self::Ground,Self::Fixed,Self::Head,Self::FirstRight,Self::FirstLeft,Self::ThirdRight,Self::ThirdLeft,Self::OnShelf];
    pub fn key(self)->&'static str{match self{Self::Gui=>"gui",Self::Ground=>"ground",Self::Fixed=>"fixed",Self::Head=>"head",Self::FirstRight=>"firstperson_righthand",Self::FirstLeft=>"firstperson_lefthand",Self::ThirdRight=>"thirdperson_righthand",Self::ThirdLeft=>"thirdperson_lefthand",Self::OnShelf=>"on_shelf"}}
    pub fn label(self)->&'static str{match self{Self::Gui=>"GUI",Self::Ground=>"바닥",Self::Fixed=>"액자",Self::Head=>"머리",Self::FirstRight=>"1인칭 오른손",Self::FirstLeft=>"1인칭 왼손",Self::ThirdRight=>"3인칭 오른손",Self::ThirdLeft=>"3인칭 왼손",Self::OnShelf=>"선반 (신규 버전)"}}
    fn right(self)->Option<Self>{match self{Self::FirstLeft=>Some(Self::FirstRight),Self::ThirdLeft=>Some(Self::ThirdRight),_=>None}}
}
#[derive(Clone,Copy,Debug,PartialEq)]
pub struct Transform{pub rotation:[f32;3],pub translation:[f32;3],pub scale:[f32;3]}
impl Default for Transform{fn default()->Self{Self{rotation:[0.;3],translation:[0.;3],scale:[1.;3]}}}
fn field(value:&Value,key:&str,default:[f32;3])->Result<[f32;3]>{
    match value.get(key){None=>Ok(default),Some(v)=>mesh::vector(v).with_context(||format!("Invalid {key} vector"))}
}
impl Transform{
    fn parse(v:&Value)->Result<Self>{
        if !v.is_object(){bail!("Display context must be an object");}
        Ok(Self{rotation:field(v,"rotation",[0.;3])?,translation:field(v,"translation",[0.;3])?.map(|x|x.clamp(-80.,80.)),scale:field(v,"scale",[1.;3])?.map(|x|x.clamp(-4.,4.))})
    }
    fn json(self)->Value{json!({"rotation":self.rotation,"translation":self.translation,"scale":self.scale})}
    fn handed(mut self,c:Context)->Self{
        if c.right().is_some(){self.rotation[1]=-self.rotation[1];self.rotation[2]=-self.rotation[2];self.translation[0]=-self.translation[0];}
        self
    }
    fn rotate(self,mut p:[f32;3])->[f32;3]{
        // R = Rx * Ry * Rz, column-vector convention (Z applied first).
        let (sx,cx)=self.rotation[0].to_radians().sin_cos();
        let (sy,cy)=self.rotation[1].to_radians().sin_cos();
        let (sz,cz)=self.rotation[2].to_radians().sin_cos();
        p=[cz*p[0]-sz*p[1],sz*p[0]+cz*p[1],p[2]];
        p=[cy*p[0]+sy*p[2],p[1],-sy*p[0]+cy*p[2]];
        [p[0],cx*p[1]-sx*p[2],sx*p[1]+cx*p[2]]
    }
    fn point(self,p:[f32;3])->[f32;3]{
        let p=self.rotate(std::array::from_fn(|i|(p[i]-0.5)*self.scale[i]));
        std::array::from_fn(|i|p[i]+0.5+self.translation[i]/16.)
    }
    fn normal(self,n:[f32;3])->[f32;3]{
        // Inverse transpose for non-uniform signed scales. Cofactor limit for zero scale.
        let q=if self.scale.iter().all(|s|s.abs()>1e-8){
            std::array::from_fn(|i|n[i]/self.scale[i])
        }else{
            [n[0]*self.scale[1]*self.scale[2],n[1]*self.scale[0]*self.scale[2],n[2]*self.scale[0]*self.scale[1]]
        };
        let len=q.iter().map(|x|x*x).sum::<f32>().sqrt();
        if len>1e-8{self.rotate(q.map(|x|x/len))}else{self.rotate(n)}
    }
}
fn resolved_value(model:&Resolved,c:Context)->Option<&Value>{
    model.display.get(c.key()).or_else(||c.right().and_then(|r|model.display.get(r.key())))
}
pub fn effective(model:&Resolved,c:Context)->Result<Transform>{
    resolved_value(model,c).map(Transform::parse).transpose().map(|v|v.unwrap_or_default())
}
pub fn transform_mesh(mesh:&Mesh,t:Transform,c:Context)->Mesh{
    let t=t.handed(c);let mut out=mesh.clone();
    for v in &mut out.vertices{v.position=t.point(v.position);v.normal=t.normal(v.normal);}
    // Keep exterior winding for mirrored scales in this preview.
    if t.scale.iter().filter(|s|**s<0.).count()%2==1{for tri in out.indices.chunks_exact_mut(3){tri.swap(1,2);}}
    // Fixed framing is intentional: auto-fitting would hide scale/translation edits.
    out.bounds=if out.vertices.is_empty(){None}else{Some(([0.;3],[1.;3]))};
    out
}
fn put(root:&mut Value,c:Context,value:Value)->Result<()>{
    if !root.is_object(){bail!("Model must be an object");}
    if root.get("display").is_none(){root["display"]=json!({});}
    root["display"].as_object_mut().context("display must be an object")?.insert(c.key().into(),value);
    Ok(())
}
fn remove(root:&mut Value,c:Context)->Result<()>{
    let d=root.get_mut("display").and_then(Value::as_object_mut).context("display must be an object")?;
    d.remove(c.key());Ok(())
}
pub fn show(ui:&mut egui::Ui,project:&Path,name:&str,root:&mut Value,resolved:Option<&Resolved>){
    crate::ui_kit::section(ui,"표시 환경 / Display Transform","👁","표시 환경 / Display Transform",false,|ui|{
        if !root.is_object()||root.get("display").is_some_and(|v|!v.is_object()){ui.colored_label(Color32::YELLOW,"display 객체를 전체 JSON에서 먼저 수정하세요.");return;}
        let id=ui.id().with((project,name,"display_edit_context"));
        let mut c=ui.ctx().data_mut(|d|d.get_temp::<Context>(id)).unwrap_or_default();
        egui::ComboBox::from_id_salt("display_edit_context").selected_text(c.label()).show_ui(ui,|ui|{for ctx in Context::ALL{ui.selectable_value(&mut c,ctx,ctx.label());}});
        ui.ctx().data_mut(|d|d.insert_temp(id,c));
        if c==Context::OnShelf{ui.weak("on_shelf는 지원되는 게임 버전에서만 사용됩니다.");}
        let local=root.get("display").and_then(|d|d.get(c.key())).cloned();
        let inherited=resolved.and_then(|m|resolved_value(m,c));
        if local.is_none(){
            ui.weak("로컬 설정 없음 · 부모/오른손 대체 설정 또는 기본값");
            if let Some(v)=inherited{if let Ok(t)=Transform::parse(v){ui.weak(format!("회전 {:?} · 위치 {:?} · 크기 {:?}",t.rotation,t.translation,t.scale));}}
            ui.horizontal_wrapped(|ui|{
                if ui.add_enabled(inherited.is_some_and(|v|Transform::parse(v).is_ok()),egui::Button::new("해석된 설정 복사")).clicked(){if let Some(v)=inherited{let _=put(root,c,v.clone());}}
                if ui.button("기본 로컬 설정 생성").clicked(){let _=put(root,c,Transform::default().json());}
            });
        }else if let Some(mut local)=local{
            match Transform::parse(&local){
                Ok(mut t)=>{
                    for (key,label,values,range,speed) in [
                        ("rotation","회전 (°)",&mut t.rotation,-3600.0..=3600.,1.),
                        ("translation","이동 (1/16 블록)",&mut t.translation,-80.0..=80.,0.1),
                        ("scale","크기 배율",&mut t.scale,-4.0..=4.,0.01)]{
                        ui.horizontal_wrapped(|ui|{
                            ui.label(label);let mut changed=false;
                            for (i,axis) in ["X","Y","Z"].into_iter().enumerate(){
                                ui.label(axis);changed|=ui.add(egui::DragValue::new(&mut values[i]).range(range.clone()).speed(speed).clamp_existing_to_range(false)).changed();
                            }
                            if changed{local[key]=json!(*values);}
                        });
                    }
                    if root["display"][c.key()]!=local{let _=put(root,c,local);}
                },
                Err(e)=>{ui.colored_label(Color32::YELLOW,e.to_string());}
            }
            ui.horizontal_wrapped(|ui|{
                if ui.button("로컬 설정 제거 / 상속").clicked(){let _=remove(root,c);}
                if ui.button("변환 값 초기화").clicked(){
                    // Keep unknown local properties; repair a malformed context explicitly.
                    let mut v=root["display"][c.key()].clone();if !v.is_object(){v=json!({});}
                    let t=Transform::default();v["rotation"]=json!(t.rotation);v["translation"]=json!(t.translation);v["scale"]=json!(t.scale);let _=put(root,c,v);
                }
            });
        }
        ui.weak("3D 모델 작업 공간에서 같은 표시 환경을 선택하면 적용된 변환을 확인할 수 있습니다. 손/GUI 배경은 아직 제공하지 않습니다.");
    });
}
#[cfg(test)]
mod tests{
    use super::*;use crate::mesh::Vertex;
    fn near(a:[f32;3],b:[f32;3]){for i in 0..3{assert!((a[i]-b[i]).abs()<1e-5,"{a:?} != {b:?}");}}
    #[test]fn defaults_and_clamps(){
        assert_eq!(Transform::parse(&json!({})).unwrap(),Transform::default());
        let t=Transform::parse(&json!({"translation":[100,-90,1],"scale":[5,-5,0]})).unwrap();
        assert_eq!(t.translation,[80.,-80.,1.]);assert_eq!(t.scale,[4.,-4.,0.]);assert!(Transform::parse(&json!({"rotation":[0,1]})).is_err());
    }
    #[test]fn scale_rotate_translate_about_center(){
        let t=Transform{rotation:[0.,0.,90.],translation:[16.,0.,0.],scale:[2.,1.,1.]};
        near(t.point([1.,0.5,0.5]),[1.5,1.5,0.5]);near(t.point([0.5;3]),[1.5,0.5,0.5]);
    }
    #[test]fn xyz_rotation_order(){
        let t=Transform{rotation:[90.,90.,90.],..Default::default()};
        near(t.rotate([1.,0.,0.]),[0.,0.,1.]);
    }
    #[test]fn left_hand_fallback_and_mirror(){
        let mut model=Resolved::default();model.display.insert("firstperson_righthand".into(),json!({"rotation":[10,20,30],"translation":[1,2,3]}));
        let t=effective(&model,Context::FirstLeft).unwrap().handed(Context::FirstLeft);
        assert_eq!(t.rotation,[10.,-20.,-30.]);assert_eq!(t.translation,[-1.,2.,3.]);
        model.display.insert("firstperson_lefthand".into(),json!({}));assert_eq!(effective(&model,Context::FirstLeft).unwrap(),Transform::default());
    }
    #[test]fn nonuniform_and_mirror_normals(){
        let t=Transform{scale:[2.,1.,1.],..Default::default()};
        near(t.normal([1.,1.,0.]),[1./5f32.sqrt(),2./5f32.sqrt(),0.]);
        let m=Mesh{vertices:vec![Vertex{position:[1.,0.5,0.5],normal:[1.,0.,0.],uv:[0.25,0.75]};3],indices:vec![0,1,2],..Default::default()};
        let out=transform_mesh(&m,Transform{scale:[-1.,1.,1.],..Default::default()},Context::Gui);
        near(out.vertices[0].position,[0.,0.5,0.5]);near(out.vertices[0].normal,[-1.,0.,0.]);assert_eq!(out.indices,vec![0,2,1]);assert_eq!(out.vertices[0].uv,m.vertices[0].uv);assert_eq!(m.indices,vec![0,1,2]);
    }
    #[test]fn local_context_changes_preserve_other_fields(){
        let mut root=json!({"parent":"item/generated","display":{"ground":{"scale":[1,1,1]},"custom":{"x":2}}});
        put(&mut root,Context::Gui,json!({"rotation":[0,90,0],"extra":true})).unwrap();
        assert_eq!(root["display"]["gui"]["extra"],true);remove(&mut root,Context::Gui).unwrap();
        assert_eq!(root["display"]["custom"]["x"],2);assert_eq!(root["parent"],"item/generated");
    }
}
