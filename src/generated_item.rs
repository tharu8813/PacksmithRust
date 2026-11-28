//! Preview-only extrusion for conventional builtin/generated item models.
//! Texture layers are flattened before outlining to avoid coincident depth planes.
use crate::{core::Project,mesh::{self,Mesh,Vertex,Surface,Direction},model_resolver::Resolved};
use anyhow::{bail,Context,Result};
use image::{RgbaImage,Pixel};
use std::{collections::BTreeMap,path::Path,sync::atomic::{AtomicBool,Ordering}};
const MAX_LAYERS:usize=5;
const MAX_SIDE:u32=512;
const MAX_SOURCE_SIDE:u32=4096;
const MAX_SOURCE_BYTES:u64=32*1024*1024;
const MAX_SURFACES:usize=4096;
const Z0:f32=7.5/16.;
const Z1:f32=8.5/16.;
pub fn supported(model:&Resolved)->bool{
    model.builtin.as_deref().is_some_and(|v|v.strip_prefix("minecraft:").unwrap_or(v)=="builtin/generated")
}
fn check(cancel:&AtomicBool)->Result<()>{
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}Ok(())
}
pub(crate) fn read_png(path:&Path)->Result<RgbaImage>{
    if std::fs::metadata(path)?.len()>MAX_SOURCE_BYTES{bail!("Generated texture exceeds byte limit");}
    let(w,h)=image::ImageReader::open(path)?.into_dimensions()?;
    if w==0||h==0||w>MAX_SOURCE_SIDE||h>MAX_SOURCE_SIDE{bail!("Generated texture exceeds dimension limit");}
    Ok(image::ImageReader::open(path)?.decode()?.to_rgba8())
}
pub(crate) fn bounded(image:&RgbaImage)->Result<(RgbaImage,bool)>{
    let(w,h)=image.dimensions();
    if w==0||h==0||w>MAX_SOURCE_SIDE||h>MAX_SOURCE_SIDE{bail!("Invalid source image dimensions");}
    if w.max(h)<=MAX_SIDE{return Ok((image.clone(),false));}
    let scale=MAX_SIDE as f64/w.max(h) as f64;
    Ok((image::imageops::resize(image,((w as f64*scale).round()as u32).max(1),((h as f64*scale).round()as u32).max(1),image::imageops::FilterType::Nearest),true))
}
fn flatten(layers:&[RgbaImage],cancel:&AtomicBool)->Result<RgbaImage>{
    let w=layers.iter().map(RgbaImage::width).max().context("No item texture layers")?;
    let h=layers.iter().map(RgbaImage::height).max().context("No item texture layers")?;
    if w==0||h==0||w>MAX_SIDE||h>MAX_SIDE{bail!("Invalid composite dimensions");}
    let mut out=RgbaImage::new(w,h);
    for layer in layers{
        check(cancel)?;
        if layer.width()==0||layer.height()==0{bail!("Empty item layer");}
        // Nearest sampling in normalized sprite coordinates.
        for y in 0..h{
            check(cancel)?;
            for x in 0..w{
                let sx=(x as u64*layer.width()as u64/w as u64)as u32;
                let sy=(y as u64*layer.height()as u64/h as u64)as u32;
                out.get_pixel_mut(x,y).blend(layer.get_pixel(sx,sy));
            }
        }
    }
    Ok(out)
}
fn quad(mesh:&mut Mesh,key:&str,d:Direction,a:[f32;3],b:[f32;3],fixed_u:Option<f32>,fixed_v:Option<f32>){
    let first_index=mesh.indices.len();let start=mesh.vertices.len()as u32;
    // Both large faces map the same physical X/Y to UV; north is mirrored
    // when viewed from outside. Side strips sample the adjacent solid texel.
    for position in d.corners(a,b){
        mesh.vertex(Vertex{position,normal:d.normal(),uv:[fixed_u.unwrap_or(position[0]),fixed_v.unwrap_or(1.-position[1])]});
    }
    mesh.indices.extend([start,start+1,start+2,start,start+2,start+3]);
    mesh.surfaces.push(Surface{element:0,direction:d,first_index,texture:Some(key.into()),tint_index:None,cull_face:None,shade:false});
}
fn solid(image:&RgbaImage,x:i64,y:i64)->bool{
    x>=0&&y>=0&&x<image.width()as i64&&y<image.height()as i64&&image.get_pixel(x as u32,y as u32)[3]!=0
}
/// Scan contiguous exposed edges, including holes. Keep disjoint runs separate.
fn extrude(image:&RgbaImage,key:&str,cancel:&AtomicBool)->Result<Mesh>{
    check(cancel)?;
    let(w,h)=image.dimensions();
    if w==0||h==0||w>MAX_SIDE||h>MAX_SIDE{bail!("Invalid extrusion dimensions");}
    let mut mesh=Mesh{complete:true,..Default::default()};
    if !image.pixels().any(|p|p[3]!=0){return Ok(mesh);}
    quad(&mut mesh,key,Direction::North,[0.,0.,Z0],[1.,1.,Z0],None,None);
    quad(&mut mesh,key,Direction::South,[0.,0.,Z1],[1.,1.,Z1],None,None);
    let faces_only=mesh.bounds;
    let wf=w as f32;let hf=h as f32;
    // Direction-specific scanline; u/v fixed at the center of the solid row/column.
    'edges: for d in [Direction::Up,Direction::Down,Direction::West,Direction::East]{
        let horizontal=matches!(d,Direction::Up|Direction::Down);
        let (lines,along)=if horizontal{(h,w)}else{(w,h)};
        let (dx,dy)=match d{Direction::Up=>(0,-1),Direction::Down=>(0,1),Direction::West=>(-1,0),_=>(1,0)};
        for line in 0..lines{
            check(cancel)?;
            let exposed=|t:u32|{
                let(x,y)=if horizontal{(t as i64,line as i64)}else{(line as i64,t as i64)};
                solid(image,x,y)&&!solid(image,x+dx,y+dy)
            };
            let mut t=0;
            while t<along{
                if !exposed(t){t+=1;continue;}
                let start=t;t+=1;while t<along&&exposed(t){t+=1;}
                if mesh.surfaces.len()>=MAX_SURFACES{
                    // Avoid a misleading arbitrarily truncated outline: use the two planes.
                    mesh.surfaces.truncate(2);mesh.indices.truncate(12);mesh.vertices.truncate(8);mesh.bounds=faces_only;
                    mesh.issue("Generated outline exceeds 4096 surfaces; flat preview only".into());break 'edges;
                }
                if horizontal{
                    let y=1.-(line+u32::from(d==Direction::Down))as f32/hf;
                    quad(&mut mesh,key,d,[start as f32/wf,y,Z0],[t as f32/wf,y,Z1],None,Some((line as f32+0.5)/hf));
                }else{
                    let x=(line+u32::from(d==Direction::East))as f32/wf;
                    quad(&mut mesh,key,d,[x,1.-t as f32/hf,Z0],[x,1.-start as f32/hf,Z1],Some((line as f32+0.5)/wf),None);
                }
            }
        }
    }
    Ok(mesh)
}
pub fn bake_preview(project:&Project,name:&str,model:&Resolved,overlays:&mut BTreeMap<String,RgbaImage>,cancel:&AtomicBool)->Result<Mesh>{
    bake_tinted(project,name,model,overlays,&[],cancel)
}
pub fn bake_tinted(project:&Project,name:&str,model:&Resolved,overlays:&mut BTreeMap<String,RgbaImage>,colors:&[Option<[u8;3]>],cancel:&AtomicBool)->Result<Mesh>{
    if !supported(model){return mesh::bake(model,cancel);}
    let mut issues=Vec::new();let mut layers=Vec::new();
    for i in 0..MAX_LAYERS{
        check(cancel)?;
        let key=format!("layer{i}");
        let Some(texture)=model.textures.get(&key)else{
            if (i+1..MAX_LAYERS).any(|j|model.textures.contains_key(&format!("layer{j}"))){issues.push(format!("Missing {key}; later layers ignored"));}
            break;
        };
        let path=match texture{Ok(path)=>path,Err(e)=>{issues.push(format!("{key}: {e}"));break;}};
        let result=if let Some(image)=overlays.get(path){bounded(image)}else{
            project.local(path).context("Generated texture not available locally").and_then(|p|read_png(&p)).and_then(|image|bounded(&image))
        };
        match result{
            Ok((mut image,scaled))=>{
                if let Some(Some(rgb))=colors.get(i){crate::item_tint::multiply(&mut image,*rgb,cancel)?;}
                if scaled{issues.push(format!("{key}: downsampled to 512px preview limit"));}
                if project.local(&format!("{path}.mcmeta")).is_some(){issues.push(format!("{key}: animation metadata not interpreted; full image used"));}
                layers.push(image);
            },
            Err(e)=>{issues.push(format!("{key}: {e:#}"));break;}
        }
    }
    if model.textures.contains_key("layer5"){issues.push("Layers beyond layer4 are not supported".into());}
    if layers.is_empty(){
        let mut mesh=Mesh::default();mesh.issue("No usable generated item layer0".into());
        for issue in issues{mesh.issue(issue);}return Ok(mesh);
    }
    let sprite=flatten(&layers,cancel)?;
    // Synthetic key cannot collide with a valid assets/... resource path.
    let key=format!("generated-preview:{name}");
    let mut mesh=extrude(&sprite,&key,cancel)?;
    mesh.complete&=model.complete;
    for issue in issues{mesh.issue(issue);}
    if !model.elements.is_empty(){mesh.issue("Explicit elements ignored for builtin/generated preview".into());}
    overlays.insert(key,sprite);
    Ok(mesh)
}
#[cfg(test)]
mod tests{
    use super::*;use image::Rgba;
    fn opaque(w:u32,h:u32)->RgbaImage{RgbaImage::from_pixel(w,h,Rgba([255,0,0,255]))}
    fn run(img:&RgbaImage)->Mesh{extrude(img,"test",&AtomicBool::new(false)).unwrap()}
    #[test]fn full_rectangle_has_six_quads_and_one_pixel_thickness(){
        let m=run(&opaque(3,5));
        assert_eq!(m.surfaces.len(),6);assert_eq!(m.indices.len(),36);assert_eq!(m.bounds,Some(([0.,0.,Z0],[1.,1.,Z1])));
        for s in &m.surfaces{
            let i=s.first_index;let a=m.vertices[m.indices[i]as usize];let b=m.vertices[m.indices[i+1]as usize];let c=m.vertices[m.indices[i+2]as usize];
            let u: [f32;3]=std::array::from_fn(|k|b.position[k]-a.position[k]);let v:[f32;3]=std::array::from_fn(|k|c.position[k]-a.position[k]);
            let cross=[u[1]*v[2]-u[2]*v[1],u[2]*v[0]-u[0]*v[2],u[0]*v[1]-u[1]*v[0]];
            assert!(cross.iter().zip(a.normal).map(|(x,y)|x*y).sum::<f32>()>0.);
        }
    }
    #[test]fn transparent_hole_and_disjoint_edges_are_preserved(){
        let mut img=opaque(3,3);img.put_pixel(1,1,Rgba([0;4]));
        let m=run(&img);assert_eq!(m.surfaces.len(),10);
        let mut img=RgbaImage::new(3,1);for x in [0,2]{img.put_pixel(x,0,Rgba([255,0,0,255]));}
        assert_eq!(run(&img).surfaces.len(),10);
        assert!(run(&RgbaImage::new(2,2)).surfaces.is_empty());
    }
    #[test]fn adjacent_solid_texel_centers_and_back_uv(){
        let mut img=RgbaImage::new(4,2);img.put_pixel(1,0,Rgba([255,0,0,255]));
        let m=run(&img);
        for s in &m.surfaces{
            let vertices=&m.vertices[(s.first_index/6)*4..(s.first_index/6)*4+4];
            match s.direction{
                Direction::West|Direction::East=>assert!(vertices.iter().all(|v|v.uv[0]==0.375)),
                Direction::Up|Direction::Down=>assert!(vertices.iter().all(|v|v.uv[1]==0.25)),
                _=>assert!(vertices.iter().all(|v|v.uv==[v.position[0],1.-v.position[1]])),
            }
        }
    }
    #[test]fn source_over_layers_and_nearest_resize(){
        let base=opaque(2,1);let top=RgbaImage::from_pixel(1,1,Rgba([0,0,255,255]));
        let m=flatten(&[base.clone(),top],&AtomicBool::new(false)).unwrap();
        assert_eq!(m.dimensions(),(2,1));assert!(m.pixels().all(|p|*p==Rgba([0,0,255,255])));
        let m=flatten(&[base,RgbaImage::new(1,1)],&AtomicBool::new(false)).unwrap();assert!(m.pixels().all(|p|*p==Rgba([255,0,0,255])));
    }
    #[test]fn outline_budget_falls_back_and_cancel_is_respected(){
        let img=RgbaImage::from_fn(128,128,|x,y|if (x+y)%2==0{Rgba([255,255,255,255])}else{Rgba([0;4])});
        let m=run(&img);assert_eq!(m.surfaces.len(),2);assert!(!m.complete);assert!(!m.issues.is_empty());
        assert!(extrude(&img,"x",&AtomicBool::new(true)).is_err());
        assert!(flatten(&[img],&AtomicBool::new(true)).is_err());
    }
    #[test]fn recognizes_generated_only_and_bounds_large_sources(){
        let mut model=Resolved{builtin:Some("minecraft:builtin/generated".into()),..Default::default()};assert!(supported(&model));
        model.builtin=Some("builtin/entity".into());assert!(!supported(&model));
        let (img,scaled)=bounded(&opaque(1024,256)).unwrap();assert!(scaled);assert_eq!(img.dimensions(),(512,128));
    }
}
