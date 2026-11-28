//! Orthographic picking with interpolated depth and nearest texture alpha.
use crate::mesh::{Mesh,Direction};
use eframe::egui::ColorImage;
pub struct AlphaMask{width:usize,height:usize,alpha:Vec<u8>}
impl AlphaMask{
    pub fn new(image:&ColorImage)->Self{Self{width:image.size[0],height:image.size[1],alpha:image.pixels.iter().map(|p|p.a()).collect()}}
    pub fn sample(&self,uv:[f32;2])->u8{
        if self.width==0||self.height==0{return 0;}
        let x=((uv[0].clamp(0.,1.)*self.width as f32).floor()as usize).min(self.width-1);
        let y=((uv[1].clamp(0.,1.)*self.height as f32).floor()as usize).min(self.height-1);
        self.alpha.get(y*self.width+x).copied().unwrap_or(0)
    }
}
#[derive(Clone,Copy,Debug,PartialEq)]
pub struct Hit{pub element:usize,pub direction:Direction,pub depth:f32}
fn barycentric(p:[f32;2],a:[f32;3],b:[f32;3],c:[f32;3])->Option<[f32;3]>{
    let u=[b[0]-a[0],b[1]-a[1]];let v=[c[0]-a[0],c[1]-a[1]];let w=[p[0]-a[0],p[1]-a[1]];
    let det=u[0]*v[1]-u[1]*v[0];
    if !det.is_finite()||det.abs()<1e-12{return None;}
    let t=(w[0]*v[1]-w[1]*v[0])/det;let s=(u[0]*w[1]-u[1]*w[0])/det;let q=1.-t-s;
    if [q,t,s].iter().all(|&x|(-0.00001..=1.00001).contains(&x)){Some([q,t,s])}else{None}
}
pub fn pick(mesh:&Mesh,point:[f32;2],project:impl Fn([f32;3])->[f32;3],normal:impl Fn([f32;3])->[f32;3],two_sided:bool,visible:impl Fn(Option<&str>,[f32;2])->bool)->Option<Hit>{
    let projected:Vec<_>=mesh.vertices.iter().map(|v|project(v.position)).collect();
    let mut best:Option<Hit>=None;
    for surface in &mesh.surfaces{
        let Some(ids)=mesh.indices.get(surface.first_index..surface.first_index+6)else{continue;};
        if ids.iter().any(|&id|id as usize>=mesh.vertices.len()){continue;}
        if !two_sided&&normal(mesh.vertices[ids[0]as usize].normal)[2]<=0.00001{continue;}
        for tri in ids.chunks_exact(3){
            let ids=[tri[0]as usize,tri[1]as usize,tri[2]as usize];
            let Some(w)=barycentric(point,projected[ids[0]],projected[ids[1]],projected[ids[2]])else{continue;};
            let depth=(0..3).map(|i|w[i]*projected[ids[i]][2]).sum::<f32>();
            if !depth.is_finite()||best.is_some_and(|h|h.depth>=depth){continue;}
            let uv=std::array::from_fn(|axis|(0..3).map(|i|w[i]*mesh.vertices[ids[i]].uv[axis].clamp(0.,1.)).sum());
            if visible(surface.texture.as_deref(),uv){best=Some(Hit{element:surface.element,direction:surface.direction,depth});}
        }
    }
    best
}
#[cfg(test)]
mod tests{
    use super::*;use crate::mesh::{Surface,Vertex};
    fn fixture()->Mesh{
        let mut m=Mesh::default();
        for (i,z) in [0.2,0.8].into_iter().enumerate(){
            let base=m.vertices.len()as u32;
            for (x,y) in [(0.,0.),(1.,0.),(1.,1.),(0.,1.)]{m.vertices.push(Vertex{position:[x,y,z],normal:[0.,0.,1.],uv:[x,y]});}
            m.surfaces.push(Surface{element:i,direction:Direction::South,first_index:m.indices.len(),texture:Some(if i==0{"far"}else{"near"}.into()),tint_index:None,cull_face:None,shade:true});
            m.indices.extend([base,base+1,base+2,base,base+2,base+3]);
        }m
    }
    #[test]fn nearest_and_empty(){
        let m=fixture();assert_eq!(pick(&m,[0.2,0.4],|p|p,|n|n,false,|_,_|true).unwrap().element,1);
        assert!(pick(&m,[2.,2.],|p|p,|n|n,false,|_,_|true).is_none());
    }
    #[test]fn transparent_front_passes_through(){
        let m=fixture();let hit=pick(&m,[0.2,0.4],|p|p,|n|n,false,|name,uv|{
            assert!((uv[0]-0.2).abs()<1e-5);assert!((uv[1]-0.4).abs()<1e-5);name!=Some("near")
        }).unwrap();assert_eq!(hit.element,0);
    }
    #[test]fn backface_and_bad_indices(){
        let mut m=fixture();assert!(pick(&m,[0.2,0.4],|p|p,|_|[0.,0.,-1.],false,|_,_|true).is_none());
        m.indices[6]=999;assert_eq!(pick(&m,[0.2,0.4],|p|p,|_|[0.,0.,-1.],true,|_,_|true).unwrap().element,0);
    }
    #[test]fn sample_alpha(){
        let mask=AlphaMask::new(&ColorImage::from_rgba_unmultiplied([2,2],&[255,255,255,0,255,255,255,128,255,255,255,255,255,255,255,64]));
        assert_eq!(mask.sample([0.1,0.1]),0);assert_eq!(mask.sample([1.2,-1.]),128);
        assert_eq!(mask.sample([0.1,0.9]),255);assert_eq!(mask.sample([1.,1.]),64);
    }
}
