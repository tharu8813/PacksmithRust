//! CPU mesh baking for conventional Java cuboid models.
//! Coordinates: +X east, +Y up, +Z south, 1 block = 1 unit; UV origin top-left.
use crate::model_resolver::Resolved;
use anyhow::{bail,Result};
use serde_json::Value;
use std::{collections::BTreeMap,sync::atomic::{AtomicBool,Ordering}};

const MAX_ELEMENTS:usize=4096;
const MAX_SURFACES:usize=4096;
const MAX_ISSUES:usize=128;
type V3=[f32;3];
type V2=[f32;2];
#[derive(Clone,Copy,Debug)]
pub struct Vertex{pub position:V3,pub normal:V3,pub uv:V2}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum Direction{Down,Up,North,South,West,East}
impl Direction{
    pub(crate) fn parse(s:&str)->Option<Self>{match s{
        "down"=>Some(Self::Down),"up"=>Some(Self::Up),"north"=>Some(Self::North),
        "south"=>Some(Self::South),"west"=>Some(Self::West),"east"=>Some(Self::East),_=>None}}
    pub(crate) fn normal(self)->V3{match self{
        Self::Down=>[0.,-1.,0.],Self::Up=>[0.,1.,0.],Self::North=>[0.,0.,-1.],
        Self::South=>[0.,0.,1.],Self::West=>[-1.,0.,0.],Self::East=>[1.,0.,0.]}}
    // Top-left, bottom-left, bottom-right, top-right viewed from outside.
    pub(crate) fn corners(self,a:V3,b:V3)->[V3;4]{
        let [x,y,z]=a;let [X,Y,Z]=b;
        match self{
            Self::Down=>[[x,y,Z],[x,y,z],[X,y,z],[X,y,Z]],
            Self::Up=>[[x,Y,z],[x,Y,Z],[X,Y,Z],[X,Y,z]],
            Self::North=>[[X,Y,z],[X,y,z],[x,y,z],[x,Y,z]],
            Self::South=>[[x,Y,Z],[x,y,Z],[X,y,Z],[X,Y,Z]],
            Self::West=>[[x,Y,z],[x,y,z],[x,y,Z],[x,Y,Z]],
            Self::East=>[[X,Y,Z],[X,y,Z],[X,y,z],[X,Y,z]],
        }
    }
    pub(crate) fn default_uv(self,a:V3,b:V3)->[f32;4]{
        let [x,y,z]=a;let [X,Y,Z]=b;
        match self{
            Self::Down=>[x,16.-Z,X,16.-z],Self::Up=>[x,z,X,Z],
            Self::North=>[16.-X,16.-Y,16.-x,16.-y],Self::South=>[x,16.-Y,X,16.-y],
            Self::West=>[z,16.-Y,Z,16.-y],Self::East=>[16.-Z,16.-Y,16.-z,16.-y],
        }
    }
}
#[derive(Clone,Debug)]
pub struct Surface{
    pub element:usize,pub direction:Direction,pub first_index:usize,
    pub texture:Option<String>,pub tint_index:Option<i32>,pub cull_face:Option<Direction>,pub shade:bool,
}
#[derive(Clone,Debug,Default)]
pub struct Mesh{
    pub vertices:Vec<Vertex>,pub indices:Vec<u32>,pub surfaces:Vec<Surface>,
    pub bounds:Option<(V3,V3)>,pub complete:bool,pub issues:Vec<String>,
}
impl Mesh{
    pub(crate) fn issue(&mut self,msg:String){self.complete=false;if self.issues.len()<MAX_ISSUES{self.issues.push(msg);}}
    pub(crate) fn vertex(&mut self,v:Vertex){
        match &mut self.bounds{
            None=>self.bounds=Some((v.position,v.position)),
            Some((lo,hi))=>for i in 0..3{lo[i]=lo[i].min(v.position[i]);hi[i]=hi[i].max(v.position[i]);}
        }
        self.vertices.push(v);
    }
}
pub(crate) fn vector<const N:usize>(value:&Value)->Option<[f32;N]>{
    let a=value.as_array()?;if a.len()!=N{return None;}
    let mut result=[0.;N];
    for (i,v) in a.iter().enumerate(){
        let n=v.as_f64()? as f32;
        if !n.is_finite()||n.abs()>1_000_000.{return None;}
        result[i]=n;
    }
    Some(result)
}
fn sub(a:V3,b:V3)->V3{[a[0]-b[0],a[1]-b[1],a[2]-b[2]]}
fn cross(a:V3,b:V3)->V3{[a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]]}
fn normalize(v:V3)->Option<V3>{
    let len=(v.iter().map(|x|x*x).sum::<f32>()).sqrt();
    if !len.is_finite()||len<=0.000001{return None;}
    Some(v.map(|x|x/len))
}
#[derive(Clone,Copy,Debug)]
struct Rotation{origin:V3,axis:usize,sin:f32,cos:f32,rescale:bool}
impl Rotation{
    fn parse(v:&Value)->Option<Self>{
        let origin=vector(&v["origin"])?;
        let axis=match v["axis"].as_str()?{"x"=>0,"y"=>1,"z"=>2,_=>return None};
        let angle=v["angle"].as_f64()? as f32;
        if ![-45.,-22.5,0.,22.5,45.].contains(&angle){return None;}
        let rescale=match v.get("rescale"){None=>false,Some(x)=>x.as_bool()?};
        let(sin,cos)=angle.to_radians().sin_cos();
        Some(Self{origin,axis,sin,cos,rescale})
    }
    fn apply(self,p:V3)->V3{
        let [x,y,z]=sub(p,self.origin);let(s,c)=(self.sin,self.cos);
        let mut q=match self.axis{
            0=>[x,y*c-z*s,y*s+z*c],
            1=>[x*c+z*s,y,-x*s+z*c],
            _=>[x*c-y*s,x*s+y*c,z],
        };
        for i in 0..3{
            if self.rescale&&i!=self.axis{q[i]/=c;}
            q[i]+=self.origin[i];
        }
        q
    }
}
pub fn bake(model:&Resolved,cancel:&AtomicBool)->Result<Mesh>{
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    let mut mesh=Mesh{complete:model.complete,..Default::default()};
    if model.builtin.is_some(){mesh.issue("Builtin geometry generation is not supported".into());return Ok(mesh);}
    let mut textures=BTreeMap::new();
    for f in &model.faces{textures.insert((f.element,f.direction.as_str()),f.texture.as_ref().ok());}
    'elements: for (i,e) in model.elements.iter().enumerate(){
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        if i>=MAX_ELEMENTS{mesh.issue("Element limit reached".into());break;}
        let(Some(a),Some(b))=(vector::<3>(&e["from"]),vector::<3>(&e["to"]))else{mesh.issue(format!("Element {}: invalid from/to",i+1));continue;};
        if (0..3).any(|k|a[k]>b[k]){mesh.issue(format!("Element {}: reversed bounds",i+1));continue;}
        let rotation=match e.get("rotation"){
            None=>None,Some(v)=>match Rotation::parse(v){
                Some(r)=>Some(r),None=>{mesh.issue(format!("Element {}: unsupported or invalid rotation",i+1));continue;}
            }
        };
        let shade=e.get("shade").and_then(Value::as_bool).unwrap_or(true);
        let Some(faces)=e["faces"].as_object()else{mesh.issue(format!("Element {}: invalid faces",i+1));continue;};
        for (key,f) in faces{
            if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
            if mesh.surfaces.len()>=MAX_SURFACES{mesh.issue("Surface limit reached".into());break 'elements;}
            let Some(dir)=Direction::parse(key)else{mesh.issue(format!("Element {}: invalid face {key}",i+1));continue;};
            if !f.is_object(){mesh.issue(format!("Element {} / {key}: invalid face object",i+1));continue;}
            let uv=match f.get("uv"){
                None=>dir.default_uv(a,b),Some(v)=>match vector::<4>(v){Some(v)=>v,None=>{mesh.issue(format!("Element {} / {key}: invalid UV",i+1));continue;}}
            };
            let shift=match f.get("rotation"){
                None=>0,Some(v)=>match v.as_u64(){Some(x @ (0|90|180|270))=>(x/90)as usize,_=>{mesh.issue(format!("Element {} / {key}: invalid UV rotation",i+1));continue;}}
            };
            let [u0,v0,u1,v1]=uv.map(|v|v/16.);
            let uv=[[u0,v0],[u0,v1],[u1,v1],[u1,v0]];
            let mut corners=dir.corners(a,b);
            for p in &mut corners{
                if let Some(r)=rotation{*p=r.apply(*p);}
                *p=p.map(|x|x/16.);
            }
            let Some(normal)=normalize(cross(sub(corners[1],corners[0]),sub(corners[2],corners[0])))else{
                mesh.issue(format!("Element {} / {key}: degenerate face",i+1));continue;
            };
            debug_assert!(rotation.is_some()||(0..3).all(|k|(normal[k]-dir.normal()[k]).abs()<0.0001));
            let texture=textures.get(&(i,key.as_str())).and_then(|x|*x).cloned();
            if texture.is_none(){mesh.issue(format!("Element {} / {key}: unresolved texture",i+1));}
            let start=mesh.vertices.len() as u32;
            let first_index=mesh.indices.len();
            for j in 0..4{mesh.vertex(Vertex{position:corners[j],normal,uv:uv[(j+shift)%4]});}
            mesh.indices.extend([start,start+1,start+2,start,start+2,start+3]);
            mesh.surfaces.push(Surface{element:i,direction:dir,first_index,texture,
                tint_index:f["tintindex"].as_i64().and_then(|x|i32::try_from(x).ok()).filter(|x|*x>=0),
                cull_face:f["cullface"].as_str().and_then(Direction::parse),shade});
        }
    }
    Ok(mesh)
}
#[cfg(test)]
mod tests{
    use super::*;use serde_json::json;use crate::model_resolver::Face;
    fn model(element:Value)->Resolved{
        let faces=element["faces"].as_object().unwrap().keys().map(|key|Face{element:0,direction:key.clone(),source:"#all".into(),texture:Ok("assets/minecraft/textures/block/stone.png".into())}).collect();
        Resolved{complete:true,elements:vec![element],faces,..Default::default()}
    }
    fn close(a:f32,b:f32){assert!((a-b).abs()<0.0001,"{a} != {b}");}
    #[test]fn cube_has_outward_faces_and_valid_indices(){
        let m=model(json!({"from":[0,0,0],"to":[16,16,16],"faces":{"down":{},"up":{},"north":{},"south":{},"west":{},"east":{}}}));
        let b=bake(&m,&AtomicBool::new(false)).unwrap();
        assert!(b.complete);assert_eq!(b.vertices.len(),24);assert_eq!(b.indices.len(),36);assert_eq!(b.bounds,Some(([0.;3],[1.;3])));
        for surface in &b.surfaces{
            let vertex=b.vertices[b.indices[surface.first_index]as usize];
            assert_eq!(vertex.normal,surface.direction.normal());
            assert!(surface.texture.is_some());assert!(surface.shade);assert_eq!(surface.element,0);
        }
        assert!(b.indices.iter().all(|i|(*i as usize)<b.vertices.len()));
    }
    #[test]fn partial_face_default_uv_and_metadata(){
        let m=model(json!({"from":[2,4,6],"to":[10,12,14],"shade":false,"faces":{"north":{"tintindex":2,"cullface":"north"}}}));
        let b=bake(&m,&AtomicBool::new(false)).unwrap();
        assert_eq!(b.surfaces.len(),1);assert_eq!(b.vertices[0].uv,[6./16.,4./16.]);assert_eq!(b.vertices[2].uv,[14./16.,12./16.]);
        let f=&b.surfaces[0];assert_eq!(f.tint_index,Some(2));assert_eq!(f.cull_face,Some(Direction::North));assert!(!f.shade);
    }
    #[test]fn explicit_uv_rotation_and_mirror(){
        let m=model(json!({"from":[0,0,0],"to":[16,16,16],"faces":{"south":{"uv":[12,2,4,10],"rotation":90}}}));
        let b=bake(&m,&AtomicBool::new(false)).unwrap();
        assert_eq!(b.vertices[0].uv,[12./16.,10./16.]);assert_eq!(b.vertices[1].uv,[4./16.,10./16.]);
    }
    #[test]fn rotation_about_origin_and_rescale(){
        let r=Rotation::parse(&json!({"origin":[8,8,8],"axis":"y","angle":45,"rescale":true})).unwrap();
        let p=r.apply([16.,8.,8.]);close(p[0],16.);close(p[1],8.);close(p[2],0.);
        let m=model(json!({"from":[0,0,0],"to":[16,16,16],"rotation":{"origin":[8,8,8],"axis":"y","angle":45},"faces":{"south":{}}}));
        let b=bake(&m,&AtomicBool::new(false)).unwrap();
        close(b.vertices[0].normal[0],std::f32::consts::FRAC_1_SQRT_2);close(b.vertices[0].normal[2],std::f32::consts::FRAC_1_SQRT_2);
    }
    #[test]fn flat_geometry_keeps_non_degenerate_faces(){
        let m=model(json!({"from":[0,0,8],"to":[16,16,8],"faces":{"north":{},"south":{},"east":{}}}));
        let b=bake(&m,&AtomicBool::new(false)).unwrap();
        assert_eq!(b.surfaces.len(),2);assert!(!b.complete);
    }
    #[test]fn missing_texture_and_invalid_input_are_partial(){
        let mut m=model(json!({"from":[0,0,0],"to":[16,16,16],"faces":{"up":{},"north":{"rotation":45}}}));
        m.faces.clear();let b=bake(&m,&AtomicBool::new(false)).unwrap();
        assert_eq!(b.surfaces.len(),1);assert!(b.surfaces[0].texture.is_none());assert!(!b.complete);
        assert!(bake(&m,&AtomicBool::new(true)).is_err());
    }
    #[test]fn builtin_is_not_claimed_as_baked(){
        let m=Resolved{complete:true,builtin:Some("builtin/generated".into()),..Default::default()};
        let b=bake(&m,&AtomicBool::new(false)).unwrap();assert!(!b.complete);assert!(b.vertices.is_empty());
    }
}
