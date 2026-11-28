//! Native Glow callback: depth-tested orthographic triangles with alpha cutout.
//! The existing painter owns texture objects and restores egui state after callbacks.
use crate::mesh::Mesh;
use eframe::{egui,egui_glow,glow::{self,HasContext}};
use std::sync::{Arc,Mutex};

const STRIDE:usize=9;
#[derive(Debug)]
struct Batch{texture:egui::TextureId,first:i32,count:i32}
#[derive(Default,Debug)]
pub struct Packet{data:Vec<f32>,batches:Vec<Batch>}
pub fn packet(mesh:&Mesh,center:[f32;3],diameter:f32,scale:[f32;2],rotate:impl Fn([f32;3])->[f32;3],
    two_sided:bool,unlit:bool,texture:impl Fn(Option<&str>)->Option<egui::TextureId>)->Packet{
    let mut grouped=std::collections::BTreeMap::<egui::TextureId,Vec<f32>>::new();
    for surface in &mesh.surfaces{
        let Some(ids)=mesh.indices.get(surface.first_index..surface.first_index+6)else{continue;};
        if ids.iter().any(|&i|i as usize>=mesh.vertices.len()){continue;}
        let n=rotate(mesh.vertices[ids[0]as usize].normal);
        if !two_sided&&n[2]<=0.00001{continue;}
        let Some(tex)=texture(surface.texture.as_deref())else{continue;};
        let shade=if unlit||!surface.shade{1.}else{(0.55+0.45*(n[0]*0.3+n[1]*0.7+n[2]*0.6).abs()).clamp(0.,1.)};
        let dst=grouped.entry(tex).or_default();
        for (i,&id) in ids.iter().enumerate(){
            let v=mesh.vertices[id as usize];
            let p=rotate(std::array::from_fn(|k|v.position[k]-center[k]));
            // Camera faces +Z; nearer vertices have smaller OpenGL NDC depth.
            let mut bary=[0.;3];bary[i%3]=1.;
            dst.extend([p[0]*scale[0],p[1]*scale[1],-p[2]/diameter,
                v.uv[0].clamp(0.,1.),v.uv[1].clamp(0.,1.),shade,bary[0],bary[1],bary[2]]);
        }
    }
    let mut packet=Packet::default();
    for (texture,data) in grouped{
        let first=(packet.data.len()/STRIDE)as i32;
        let count=(data.len()/STRIDE)as i32;
        packet.data.extend(data);packet.batches.push(Batch{texture,first,count});
    }
    packet
}
const VERTEX:&str=r#"
layout(location=0) in vec3 pos;
layout(location=1) in vec2 uv;
layout(location=2) in float shade;
layout(location=3) in vec3 bary;
out vec2 v_uv;
out float v_shade;
out vec3 v_bary;
void main(){gl_Position=vec4(pos,1.0);v_uv=uv;v_shade=shade;v_bary=bary;}
"#;
const FRAGMENT:&str=r#"
in vec2 v_uv;
in float v_shade;
in vec3 v_bary;
uniform sampler2D tex;
uniform int wire;
out vec4 color;
void main(){
    vec4 t=texture(tex,v_uv);
    if(t.a<0.5) discard;
    vec3 rgb=clamp(t.rgb/max(t.a,0.001),0.0,1.0)*v_shade;
    if(wire!=0){
        vec3 d=smoothstep(vec3(0.0),max(fwidth(v_bary)*1.3,vec3(0.00001)),v_bary);
        float edge=1.0-min(min(d.x,d.y),d.z);
        rgb=mix(rgb,vec3(0.85,0.96,1.0),edge*0.85);
    }
    color=vec4(rgb,1.0);
}
"#;
struct Gpu{program:glow::Program,vao:glow::VertexArray,vbo:glow::Buffer}
impl Gpu{
    unsafe fn program(gl:&glow::Context,prefix:&str)->Result<glow::Program,String>{
        let program=gl.create_program()?;
        let mut shaders=Vec::new();
        let result=(||->Result<(),String>{
            for(kind,source)in[(glow::VERTEX_SHADER,VERTEX),(glow::FRAGMENT_SHADER,FRAGMENT)]{
                let sh=gl.create_shader(kind)?;shaders.push(sh);
                gl.shader_source(sh,&format!("{prefix}\n{source}"));gl.compile_shader(sh);
                if !gl.get_shader_compile_status(sh){return Err(gl.get_shader_info_log(sh));}
                gl.attach_shader(program,sh);
            }
            gl.link_program(program);
            if !gl.get_program_link_status(program){return Err(gl.get_program_info_log(program));}
            Ok(())
        })();
        for sh in shaders{gl.delete_shader(sh);}
        if let Err(e)=result{gl.delete_program(program);return Err(e);}
        Ok(program)
    }
    unsafe fn new(gl:&glow::Context)->Result<Self,String>{
        if gl.get_parameter_i32(glow::DEPTH_BITS)<16{return Err("No usable framebuffer depth buffer".into());}
        let program=Self::program(gl,"#version 330 core").or_else(|first|
            Self::program(gl,"#version 300 es\nprecision highp float;").map_err(|second|format!("{first}; {second}")))?;
        let vao=match gl.create_vertex_array(){Ok(x)=>x,Err(e)=>{gl.delete_program(program);return Err(e)}};
        let vbo=match gl.create_buffer(){Ok(x)=>x,Err(e)=>{gl.delete_vertex_array(vao);gl.delete_program(program);return Err(e)}};
        gl.bind_vertex_array(Some(vao));gl.bind_buffer(glow::ARRAY_BUFFER,Some(vbo));
        for (loc,n,offset) in [(0,3,0),(1,2,12),(2,1,20),(3,3,24)]{
            gl.enable_vertex_attrib_array(loc);
            gl.vertex_attrib_pointer_f32(loc,n,glow::FLOAT,false,(STRIDE*4)as i32,offset);
        }
        gl.bind_vertex_array(None);
        Ok(Self{program,vao,vbo})
    }
    unsafe fn draw(&self,painter:&egui_glow::Painter,packet:&Packet,wire:bool){
        let gl=painter.gl();
        // The callback is clipped to the viewport by egui; do not clear color or other UI.
        let old_mask=gl.get_parameter_i32(glow::DEPTH_WRITEMASK)!=0;
        let old_func=gl.get_parameter_i32(glow::DEPTH_FUNC)as u32;
        gl.enable(glow::DEPTH_TEST);gl.depth_mask(true);gl.depth_func(glow::LEQUAL);
        gl.clear_depth_f32(1.);gl.clear(glow::DEPTH_BUFFER_BIT);
        gl.disable(glow::BLEND);gl.disable(glow::CULL_FACE);
        gl.use_program(Some(self.program));gl.bind_vertex_array(Some(self.vao));
        gl.bind_buffer(glow::ARRAY_BUFFER,Some(self.vbo));
        let mut bytes=Vec::with_capacity(packet.data.len()*4);
        for value in &packet.data{bytes.extend_from_slice(&value.to_ne_bytes());}
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER,&bytes,glow::STREAM_DRAW);
        gl.uniform_1_i32(gl.get_uniform_location(self.program,"tex").as_ref(),0);
        gl.uniform_1_i32(gl.get_uniform_location(self.program,"wire").as_ref(),i32::from(wire));
        gl.active_texture(glow::TEXTURE0);
        for batch in &packet.batches{
            if let Some(tex)=painter.texture(batch.texture){
                gl.bind_texture(glow::TEXTURE_2D,Some(tex));gl.draw_arrays(glow::TRIANGLES,batch.first,batch.count);
            }
        }
        gl.depth_mask(old_mask);gl.depth_func(old_func);
        gl.disable(glow::DEPTH_TEST);gl.bind_vertex_array(None);
        // egui_glow prepares its own program, viewport, VAO and blend state next.
    }
    unsafe fn destroy(self,gl:&glow::Context){gl.delete_buffer(self.vbo);gl.delete_vertex_array(self.vao);gl.delete_program(self.program);}
}
#[derive(Default)]
struct State{gpu:Option<Gpu>,error:Option<String>}
#[derive(Clone,Default)]
pub struct Depth{state:Arc<Mutex<State>>}
impl Depth{
    pub fn error(&self)->Option<String>{self.state.lock().ok().and_then(|s|s.error.clone())}
    pub fn paint(&self,painter:&egui::Painter,rect:egui::Rect,packet:Packet,wire:bool){
        let state=self.state.clone();
        let ctx=painter.ctx().clone();
        painter.with_clip_rect(rect).add(egui::PaintCallback{rect,callback:Arc::new(egui_glow::CallbackFn::new(move|_,painter|{
            let Ok(mut state)=state.lock()else{return;};
            if state.error.is_some(){return;}
            if state.gpu.is_none(){
                match unsafe{Gpu::new(painter.gl())}{
                    Ok(gpu)=>state.gpu=Some(gpu),
                    Err(e)=>{state.error=Some(e);ctx.request_repaint();return;}
                }
            }
            if let Some(gpu)=&state.gpu{unsafe{gpu.draw(painter,&packet,wire);}}
        }))});
    }
    pub fn destroy(&self,gl:&glow::Context){if let Ok(mut s)=self.state.lock(){if let Some(gpu)=s.gpu.take(){unsafe{gpu.destroy(gl);}}}}
}

#[cfg(test)]
mod tests{
    use super::*;use crate::mesh::{Vertex,Surface,Direction};
    fn fixture()->Mesh{
        let mut m=Mesh::default();
        for (i,z) in [0.2,0.8].into_iter().enumerate(){
            let base=m.vertices.len()as u32;
            for (x,y) in [(0.,0.),(1.,0.),(1.,1.),(0.,1.)]{
                m.vertices.push(Vertex{position:[x,y,z],normal:[0.,0.,1.],uv:[x,y]});
            }
            m.surfaces.push(Surface{element:i,direction:Direction::South,first_index:m.indices.len(),texture:Some("tex".into()),tint_index:None,cull_face:None,shade:true});
            m.indices.extend([base,base+1,base+2,base,base+2,base+3]);
        }m
    }
    #[test]fn near_depth_is_smaller_and_texture_batches_merge(){
        let p=packet(&fixture(),[0.;3],1.,[1.;2],|x|x,false,true,|_|Some(egui::TextureId::Managed(0)));
        assert_eq!(p.batches.len(),1);assert_eq!(p.batches[0].count,12);
        assert!(p.data[6*STRIDE+2]<p.data[2]);assert_eq!(p.data[6],1.);
    }
    #[test]fn culling_and_two_sided(){
        let m=fixture();let rotate=|p:[f32;3]|[p[0],-p[1],-p[2]];
        let tex=|_:Option<&str>|Some(egui::TextureId::Managed(0));
        assert!(packet(&m,[0.;3],1.,[1.;2],rotate,false,true,tex).data.is_empty());
        assert!(!packet(&m,[0.;3],1.,[1.;2],rotate,true,true,tex).data.is_empty());
    }
    #[test]fn malformed_indices_are_skipped(){
        let mut m=fixture();m.indices[0]=999;
        let p=packet(&m,[0.;3],1.,[1.;2],|x|x,false,true,|_|Some(egui::TextureId::Managed(0)));
        assert_eq!(p.batches[0].count,6);
    }
}
