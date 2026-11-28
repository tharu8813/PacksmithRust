//! Compose selected item leaves in their shared item coordinate space.
use crate::{blockstate::Part,core::Project,display_edit,item_definition::Plan,live_preview::Inputs,mesh::Mesh,model_resolver,state_preview,viewport};
use anyhow::{bail,Result};
use std::sync::atomic::{AtomicBool,Ordering};
const MAX_ELEMENTS:usize=4096;
pub struct Output{pub plan:Plan,pub mesh:Mesh,pub prepared:viewport::Prepared}
pub fn build(project:&Project,plan:Plan,mut inputs:Inputs,cancel:&AtomicBool)->Result<Output>{
    let mut mesh=Mesh{complete:true,..Default::default()};let mut offset=0;
    for issue in &plan.issues{mesh.issue(issue.clone());}
    for (index,path) in plan.paths.iter().enumerate(){
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        let value=match state_preview::load_model(project,path,&inputs){
            Ok(v)=>v,Err(e)=>{mesh.issue(format!("{path}: {e:#}"));continue;}
        };
        let resolved=match model_resolver::resolve_with_overlays(project,path,&value,&inputs.models,cancel){
            Ok(v)=>v,Err(e)=>{if cancel.load(Ordering::Relaxed){bail!("Cancelled");}mesh.issue(format!("{path}: {e:#}"));continue;}
        };
        let count=if crate::generated_item::supported(&resolved){1}else{resolved.elements.len()};
        if offset+count>MAX_ELEMENTS{bail!("Composite element limit exceeded");}
        for issue in &resolved.issues{mesh.issue(format!("{path}: {issue}"));}
        let colors=plan.tints.get(index).map(Vec::as_slice).unwrap_or(&[]);
        let mut part=if crate::generated_item::supported(&resolved){
            // Repeated leaves may use different colors even for the same model.
            crate::generated_item::bake_tinted(project,&format!("{index}:{path}"),&resolved,&mut inputs.textures,colors,cancel)?
        }else{
            let mut mesh=crate::mesh::bake(&resolved,cancel)?;
            crate::item_tint::apply_faces(project,&mut mesh,&mut inputs.textures,colors,cancel)?;
            mesh
        };
        if let Some(c)=plan.context{
            match display_edit::effective(&resolved,c){
                Ok(t)=>part=display_edit::transform_mesh(&part,t,c),
                Err(e)=>{mesh.issue(format!("{path}: invalid display transform: {e:#}"));continue;}
            }
        }
        state_preview::append(&mut mesh,part,&Part{path:path.clone(),x:0,y:0,uvlock:false},offset)?;
        offset+=count;
    }
    if plan.context.is_some()&&!mesh.vertices.is_empty(){mesh.bounds=Some(([0.;3],[1.;3]));}
    let mut prepared=viewport::prepare_animated(project,&mesh,&inputs.textures,&inputs.models,cancel)?;
    if inputs.omitted>0{mesh.complete=false;prepared.add_issue(format!("{} unsaved inputs exceeded snapshot limits; saved files may be shown",inputs.omitted));}
    Ok(Output{plan,mesh,prepared})
}
