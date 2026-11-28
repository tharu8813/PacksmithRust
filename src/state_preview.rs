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
fn append(out:&mut Mesh,mut part:Mesh,p:&Part,element_offset:usize)->Result<()>{
    if out.surfaces.len()+part.surfaces.len()>MAX_SURFACES{bail!("Composite surface limit exceeded");}
    if ![0,90,180,270].contains(&p.x)||![0,90,180,270].contains(&p.y){bail!("Invalid state rotation");}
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
    if p.uvlock&&(p.x!=0||p.y!=0){
        out.complete=false;if out.issues.len()<128{out.issues.push(format!("{}: UV lock correction not implemented",p.path));}
    }
    out.vertices.extend(part.vertices);out.indices.extend(part.indices.into_iter().map(|i|i+vertex_offset));out.surfaces.extend(part.surfaces);
    Ok(())
}
pub fn build(project:&Project,plan:Plan,inputs:Inputs,cancel:&AtomicBool)->Result<Output>{
    let mut mesh=Mesh{complete:true,..Default::default()};let mut offset=0;
    for p in &plan.parts{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        let value=if let Some(v)=inputs.models.get(&p.path){v.clone()}else{
            let path=project.local(&p.path).with_context(||format!("Model unavailable locally: {}",p.path))?;
            let mut bytes=Vec::new();std::fs::File::open(path)?.take(MAX_JSON+1).read_to_end(&mut bytes)?;
            if bytes.len() as u64>MAX_JSON{bail!("Model exceeds 2 MiB: {}",p.path);}
            serde_json::from_slice(bytes.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&bytes))?
        };
        let resolved=model_resolver::resolve_with_overlays(project,&p.path,&value,&inputs.models,cancel)?;
        if offset+resolved.elements.len()>MAX_ELEMENTS{bail!("Composite element limit exceeded");}
        for issue in resolved.issues.iter().take(128usize.saturating_sub(mesh.issues.len())){mesh.issues.push(format!("{}: {issue}",p.path));}
        let baked=crate::mesh::bake(&resolved,cancel)?;
        append(&mut mesh,baked,p,offset)?;
        offset+=resolved.elements.len();
    }
    let mut prepared=viewport::prepare_with_overlays(project,&mesh,&inputs.textures,cancel)?;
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
    #[test]fn uvlock_is_explicit_partial_and_preserves_uv(){
        let mut out=Mesh{complete:true,..Default::default()};
        append(&mut out,fixture(),&part(90,0,true),0).unwrap();
        assert!(!out.complete);assert_eq!(out.vertices[0].uv,[0.,0.]);assert!(!out.issues.is_empty());
    }
}
