//! Read-only state mesh composition from bounded snapshots.
use crate::{blockstate::{Plan,Part},core::Project,live_preview::Inputs,mesh::{Mesh,Direction},model_resolver,viewport};
use anyhow::{bail,Context,Result};
use std::{io::Read,sync::atomic::{AtomicBool,Ordering}};
const MAX_SURFACES:usize=4096;
const MAX_ELEMENTS:usize=4096;
const MAX_JSON:u64=2*1024*1024;
pub struct Output{pub plan:Plan,pub mesh:Mesh,pub prepared:viewport::Prepared}
fn rotate(mut p:[f32;3],x:u64,y:u64)->[f32;3]{
    // Conventional Java blockstate negative quarter turns, X then Y.
    for _ in 0..x/90{p=[p[0],p[2],-p[1]];}
    for _ in 0..y/90{p=[-p[2],p[1],p[0]];}
    p
}
fn direction(d:Direction,x:u64,y:u64)->Direction{
    let n=match d{Direction::Down=>[0.,-1.,0.],Direction::Up=>[0.,1.,0.],Direction::North=>[0.,0.,-1.],Direction::South=>[0.,0.,1.],Direction::West=>[-1.,0.,0.],Direction::East=>[1.,0.,0.]};
    let n=rotate(n,x,y);
    if n[0]>0.5{Direction::East}else if n[0]< -0.5{Direction::West}else if n[1]>0.5{Direction::Up}else if n[1]< -0.5{Direction::Down}else if n[2]>0.5{Direction::South}else{Direction::North}
}
/// Texture-space tangent basis matching the cuboid baker's corner convention.
/// U follows top-left -> top-right; V follows top-left -> bottom-left.
fn basis(d:Direction)->([f32;3],[f32;3]){
    let c=d.corners([0.;3],[1.;3]);
    (std::array::from_fn(|i|c[3][i]-c[0][i]),std::array::from_fn(|i|c[1][i]-c[0][i]))
}
fn dot(a:[f32;3],b:[f32;3])->f32{a[0]*b[0]+a[1]*b[1]+a[2]*b[2]}
/// Convert the old face's UV plane to the rotated face's canonical UV plane.
/// The pivot is the texture center, not the center of a cropped UV rectangle.
/// Use the nominal face direction even for locally rotated cuboids.
fn locked_uv(uv:[f32;2],face:Direction,x:u64,y:u64)->[f32;2]{
    let (u,v)=basis(face);
    let (new_u,new_v)=basis(direction(face,x,y));
    let ru=rotate(u,x,y);let rv=rotate(v,x,y);
    let a=uv[0]-0.5;let b=uv[1]-0.5;
    [0.5+dot(new_u,ru)*a+dot(new_u,rv)*b,0.5+dot(new_v,ru)*a+dot(new_v,rv)*b]
}
fn apply_uv_lock(mesh:&mut Mesh,x:u64,y:u64)->Result<()>{
    if x==0&&y==0{return Ok(());}
    // Each baked surface owns exactly four vertices and six indices.
    // Reject malformed or shared vertices rather than transform a vertex twice.
    let mut seen=vec![false;mesh.vertices.len()];
    for s in &mesh.surfaces{
        let end=s.first_index.checked_add(6).context("Invalid face index range")?;
        let idx=mesh.indices.get(s.first_index..end).context("Invalid face index range")?;
        if idx[0]!=idx[3]||idx[2]!=idx[4]{bail!("Invalid baked quad");}
        for j in [idx[0],idx[1],idx[2],idx[5]]{
            let j=j as usize;
            let used=seen.get_mut(j).context("Invalid face vertex index")?;
            if *used{bail!("Shared or repeated vertex in baked quad");}
            *used=true;
            let vertex=&mut mesh.vertices[j];
            vertex.uv=locked_uv(vertex.uv,s.direction,x,y);
        }
    }
    Ok(())
}
pub(crate) fn append(out:&mut Mesh,mut part:Mesh,p:&Part,element_offset:usize)->Result<()>{
    if out.surfaces.len()+part.surfaces.len()>MAX_SURFACES{bail!("Composite surface limit exceeded");}
    if ![0,90,180,270].contains(&p.x)||![0,90,180,270].contains(&p.y){bail!("Invalid state rotation");}
    if p.uvlock{apply_uv_lock(&mut part,p.x,p.y)?;}
    let vertex_offset=u32::try_from(out.vertices.len())?;
    let index_offset=out.indices.len();
    for v in &mut part.vertices{
        v.position=rotate(v.position.map(|n|n-0.5),p.x,p.y).map(|n|n+0.5);
        v.normal=rotate(v.normal,p.x,p.y);
        match &mut out.bounds{
            None=>out.bounds=Some((v.position,v.position)),
            Some((lo,hi))=>for i in 0..3{lo[i]=lo[i].min(v.position[i]);hi[i]=hi[i].max(v.position[i]);}
        }
    }
    for s in &mut part.surfaces{
        s.element+=element_offset;s.first_index+=index_offset;
        s.direction=direction(s.direction,p.x,p.y);
        s.cull_face=s.cull_face.map(|d|direction(d,p.x,p.y));
    }
    out.complete&=part.complete;
    for issue in part.issues.into_iter().take(128usize.saturating_sub(out.issues.len())){out.issues.push(format!("{}: {issue}",p.path));}
    out.vertices.extend(part.vertices);out.indices.extend(part.indices.into_iter().map(|i|i+vertex_offset));out.surfaces.extend(part.surfaces);
    Ok(())
}
pub(crate) fn load_model(project:&Project,name:&str,inputs:&Inputs)->Result<serde_json::Value>{
    let value=if let Some(v)=inputs.models.get(name){v.clone()}else{
        let path=project.local(name).with_context(||format!("Model unavailable locally: {name}"))?;
        let mut bytes=Vec::new();std::fs::File::open(path)?.take(MAX_JSON+1).read_to_end(&mut bytes)?;
        if bytes.len() as u64>MAX_JSON{bail!("Model exceeds 2 MiB: {name}");}
        serde_json::from_slice(bytes.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&bytes))?
    };Ok(value)
}
pub fn build(project:&Project,plan:Plan,mut inputs:Inputs,cancel:&AtomicBool)->Result<Output>{
    let mut mesh=Mesh{complete:true,..Default::default()};let mut offset=0;
    for p in &plan.parts{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        let value=load_model(project,&p.path,&inputs)?;
        let resolved=model_resolver::resolve_with_overlays(project,&p.path,&value,&inputs.models,cancel)?;
        let count=if crate::generated_item::supported(&resolved){1}else{resolved.elements.len()};
        if offset+count>MAX_ELEMENTS{bail!("Composite element limit exceeded");}
        for issue in resolved.issues.iter().take(128usize.saturating_sub(mesh.issues.len())){mesh.issues.push(format!("{}: {issue}",p.path));}
        let baked=crate::generated_item::bake_preview(project,&p.path,&resolved,&mut inputs.textures,cancel)?;
        append(&mut mesh,baked,p,offset)?;
        offset+=count;
    }
    let mut prepared=viewport::prepare_animated(project,&mesh,&inputs.textures,&inputs.models,cancel)?;
    if inputs.omitted>0{mesh.complete=false;prepared.add_issue(format!("{} unsaved inputs exceeded snapshot limits; saved files may be shown",inputs.omitted));}
    Ok(Output{plan,mesh,prepared})
}
#[cfg(test)]
mod tests{
    use super::*;use crate::mesh::{Vertex,Surface};
    fn fixture()->Mesh{
        Mesh{complete:true,vertices:vec![Vertex{position:[0.,0.,0.],normal:[0.,0.,-1.],uv:[0.,0.]};4],indices:vec![0,1,2,0,2,3],surfaces:vec![Surface{element:0,direction:Direction::North,first_index:0,texture:Some("stone".into()),tint_index:None,cull_face:Some(Direction::North),shade:true}],..Default::default()}
    }
    fn part(x:u64,y:u64,uvlock:bool)->Part{Part{path:"test".into(),x,y,uvlock}}
    #[test]fn quarter_turns_and_order(){
        assert_eq!(rotate([0.,0.,-1.],0,90),[1.,0.,0.]);
        assert_eq!(rotate([0.,1.,0.],90,90),[1.,0.,0.]);
        assert_eq!(rotate([1.,2.,3.],0,270),[3.,2.,-1.]);
    }
    #[test]fn composition_remaps_indices_elements_bounds_and_normals(){
        let mut out=Mesh{complete:true,..Default::default()};
        append(&mut out,fixture(),&part(0,0,false),0).unwrap();
        append(&mut out,fixture(),&part(0,90,false),1).unwrap();
        assert_eq!(out.indices[6..], [4,5,6,4,6,7]);
        assert_eq!(out.surfaces[1].first_index,6);assert_eq!(out.surfaces[1].element,1);
        assert_eq!(out.surfaces[1].direction,Direction::East);
        assert_eq!(out.vertices[4].position,[1.,0.,0.]);
        assert_eq!(out.bounds,Some(([0.,0.,0.],[1.,0.,0.])));
        assert_eq!(out.vertices[4].normal,[1.,0.,0.]);
    }
    #[test]fn unlocked_and_locked_uv_are_independent_of_geometry(){
        let mut f=fixture();f.surfaces[0].direction=Direction::Up;
        f.vertices[0].uv=[0.125,0.25];f.vertices[1].uv=[0.125,0.75];
        f.vertices[2].uv=[0.5,0.75];f.vertices[3].uv=[0.5,0.25];
        let mut locked=Mesh{complete:true,..Default::default()};
        append(&mut locked,f,&part(0,90,true),0).unwrap();
        let mut f=fixture();f.surfaces[0].direction=Direction::Up;
        f.vertices[0].uv=[0.125,0.25];
        let mut unlocked=Mesh{complete:true,..Default::default()};
        append(&mut unlocked,f,&part(0,90,false),0).unwrap();
        assert!(locked.complete);assert!(locked.issues.is_empty());
        assert_eq!(locked.vertices[0].uv,[0.75,0.125]);
        assert_eq!(locked.vertices[1].uv,[0.25,0.125]);
        assert_eq!(locked.vertices[2].uv,[0.25,0.5]);
        assert_eq!(unlocked.vertices[0].uv,[0.125,0.25]);
        assert_eq!(locked.vertices[0].position,unlocked.vertices[0].position);
    }
    #[test]fn uv_lock_all_faces_and_quarter_turns_match_canonical_corners(){
        let corners_uv=[[0.,0.],[0.,1.],[1.,1.],[1.,0.]];
        for face in [Direction::Down,Direction::Up,Direction::North,Direction::South,Direction::West,Direction::East]{
            for x in [0,90,180,270]{for y in [0,90,180,270]{
                let before=face.corners([0.;3],[1.;3]);
                let after=direction(face,x,y).corners([0.;3],[1.;3]);
                for (j,point) in before.into_iter().enumerate(){
                    let target=rotate(point.map(|n|n-0.5),x,y).map(|n|n+0.5);
                    let k=after.iter().position(|p|*p==target).unwrap();
                    assert_eq!(locked_uv(corners_uv[j],face,x,y),corners_uv[k],"{face:?}, {x}, {y}");
                }
            }}
        }
    }
    #[test]fn side_y_rotation_does_not_twist_texture(){
        for face in [Direction::North,Direction::South,Direction::East,Direction::West]{
            assert_eq!(locked_uv([0.125,0.625],face,0,90),[0.125,0.625]);
        }
        assert_eq!(locked_uv([0.125,0.625],Direction::Down,0,90),[0.625,0.875]);
    }
    #[test]fn mirrored_rotated_and_out_of_range_uv_stay_unclamped(){
        let mut mesh=fixture();mesh.surfaces[0].direction=Direction::Up;
        // Already rotated/mirrored vertex assignments from the baker.
        let uv=[[0.75,0.25],[-0.25,0.25],[-0.25,1.25],[0.75,1.25]];
        for (v,uv) in mesh.vertices.iter_mut().zip(uv){v.uv=uv;}
        apply_uv_lock(&mut mesh,0,90).unwrap();
        assert_eq!(mesh.vertices.iter().map(|v|v.uv).collect::<Vec<_>>(),vec![[0.75,0.75],[0.75,-0.25],[-0.25,-0.25],[-0.25,0.75]]);
    }
    #[test]fn malformed_quad_is_rejected(){
        let mut mesh=fixture();mesh.indices[5]=0;
        assert!(apply_uv_lock(&mut mesh,0,90).is_err());
        let mut mesh=fixture();mesh.surfaces[0].first_index=usize::MAX;
        assert!(apply_uv_lock(&mut mesh,0,90).is_err());
    }
}
