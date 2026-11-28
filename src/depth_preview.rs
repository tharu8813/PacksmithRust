//! Native Glow callback: opaque/cutout depth pass and sorted translucent pass.
//! The existing painter owns texture objects and restores egui state after callbacks.
use crate::mesh::Mesh;
use eframe::{egui,egui_glow,glow::{self,HasContext}};
use std::{sync::{Arc,Mutex},collections::BTreeMap};
const STRIDE:usize=24;
#[derive(Clone,Default,Debug)]
pub struct MaterialMaps{pub normal:Option<Arc<image::RgbaImage>>,pub specular:Option<Arc<image::RgbaImage>>}
impl MaterialMaps{
    fn same(&self,other:&Self)->bool{
        fn eq(a:&Option<Arc<image::RgbaImage>>,b:&Option<Arc<image::RgbaImage>>)->bool{match(a,b){(Some(a),Some(b))=>Arc::ptr_eq(a,b),(None,None)=>true,_=>false}}
        eq(&self.normal,&other.normal)&&eq(&self.specular,&other.specular)
    }
}
#[derive(Clone,Copy,Debug)]
pub struct Lighting{
    pub azimuth:i32,pub elevation:i32,pub intensity:u32,pub ambient:u32,
    pub environment:Environment,pub reflection:u32,pub wetness:u32,pub scattering:u32,
    pub parallax:u32,pub parallax_quality:ParallaxQuality,
}
#[derive(Clone,Copy,Debug,Default,Eq,PartialEq)]
pub enum Environment{#[default] Studio,Outdoor,Neutral}
impl Environment{
    fn uniform(self)->i32{match self{Self::Studio=>0,Self::Outdoor=>1,Self::Neutral=>2}}
}
#[derive(Clone,Copy,Debug,Default,Eq,PartialEq)]
pub enum ParallaxQuality{Low,#[default] Medium,High}
impl ParallaxQuality{fn steps(self)->i32{match self{Self::Low=>8,Self::Medium=>16,Self::High=>24}}}
impl Default for Lighting{fn default()->Self{Self{azimuth:-35,elevation:40,intensity:100,ambient:25,environment:Environment::Studio,reflection:0,wetness:0,scattering:0,parallax:0,parallax_quality:Default::default()}}}
impl Lighting{
    fn parallax_scale(self)->f32{self.parallax.min(100)as f32*0.0008}
    fn effects(self)->[f32;3]{[self.reflection.min(200)as f32/100.,self.wetness.min(100)as f32/100.,self.scattering.min(100)as f32/100.]}
}
type V3=[f32;3];
fn dot(a:V3,b:V3)->f32{a[0]*b[0]+a[1]*b[1]+a[2]*b[2]}
fn unit(a:V3)->Option<V3>{let l=dot(a,a).sqrt();if !l.is_finite()||l<1e-7{None}else{Some(a.map(|x|x/l))}}
fn tangent_frame(p:[V3;3],uv:[[f32;2];3],normal:V3)->Option<(V3,V3,V3)>{
    let n=unit(normal)?;
    let e1:V3=std::array::from_fn(|i|p[1][i]-p[0][i]);let e2:V3=std::array::from_fn(|i|p[2][i]-p[0][i]);
    let du1=uv[1][0]-uv[0][0];let dv1=uv[1][1]-uv[0][1];let du2=uv[2][0]-uv[0][0];let dv2=uv[2][1]-uv[0][1];
    let det=du1*dv2-du2*dv1;if !det.is_finite()||det.abs()<1e-9{return None;}
    let t:V3=std::array::from_fn(|i|(e1[i]*dv2-e2[i]*dv1)/det);
    let b:V3=std::array::from_fn(|i|(e2[i]*du1-e1[i]*du2)/det);
    let t=unit(std::array::from_fn(|i|t[i]-dot(t,n)*n[i]))?;
    let b=unit(std::array::from_fn(|i|b[i]-dot(b,n)*n[i]-dot(b,t)*t[i]))?;
    Some((n,t,b))
}
fn uv_bounds(mesh:&Mesh,ids:&[u32])->[f32;4]{
    let mut bounds:[f32;4]=[1.,1.,0.,0.];
    for &id in ids{
        let uv=mesh.vertices[id as usize].uv.map(|x|x.clamp(0.,1.));
        for i in 0..2{bounds[i]=bounds[i].min(uv[i]);bounds[i+2]=bounds[i+2].max(uv[i]);}
    }
    bounds
}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Ord,PartialOrd)]
pub enum AlphaMode{Opaque,Cutout,Translucent}
impl AlphaMode{
    pub fn classify(image:&egui::ColorImage)->Self{
        let mut holes=false;
        for pixel in &image.pixels{
            match pixel.a(){255=>{},0=>holes=true,_=>return Self::Translucent}
        }
        if holes{Self::Cutout}else{Self::Opaque}
    }
}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Ord,PartialOrd)]
enum Pass{Cutout,OpaquePart,Translucent}
impl Pass{
    fn uniform(self)->i32{match self{Self::Cutout=>0,Self::OpaquePart=>1,Self::Translucent=>2}}
}
#[derive(Debug)]
struct Batch{texture:egui::TextureId,first:i32,count:i32,pass:Pass}
#[derive(Default,Debug)]
pub struct Packet{data:Vec<f32>,batches:Vec<Batch>,materials:BTreeMap<egui::TextureId,MaterialMaps>,lighting:Option<Lighting>}
impl Packet{
    pub fn material_inputs(&mut self,materials:BTreeMap<egui::TextureId,MaterialMaps>,lighting:Lighting){
        self.materials=materials;self.lighting=Some(lighting);
    }
    fn append(&mut self,texture:egui::TextureId,pass:Pass,data:&[f32]){
        let first=(self.data.len()/STRIDE)as i32;
        let count=(data.len()/STRIDE)as i32;
        self.data.extend_from_slice(data);
        if let Some(last)=self.batches.last_mut(){
            if last.texture==texture&&last.pass==pass&&last.first+last.count==first{last.count+=count;return;}
        }
        self.batches.push(Batch{texture,first,count,pass});
    }
}
pub fn packet(mesh:&Mesh,center:[f32;3],diameter:f32,scale:[f32;2],rotate:impl Fn([f32;3])->[f32;3],
    two_sided:bool,unlit:bool,texture:impl Fn(Option<&str>)->Option<(egui::TextureId,AlphaMode)>)->Packet{
    packet_selected(mesh,center,diameter,scale,rotate,two_sided,unlit,texture,None)
}
pub fn packet_selected(mesh:&Mesh,center:[f32;3],diameter:f32,scale:[f32;2],rotate:impl Fn([f32;3])->[f32;3],two_sided:bool,unlit:bool,texture:impl Fn(Option<&str>)->Option<(egui::TextureId,AlphaMode)>,selected:Option<usize>)->Packet{
    let mut grouped=std::collections::BTreeMap::<(egui::TextureId,Pass),Vec<f32>>::new();
    // Triangle-level sorting rather than texture grouping for the blended pass.
    let mut translucent:Vec<(f32,egui::TextureId,[f32;STRIDE*3])>=Vec::new();
    for surface in &mesh.surfaces{
        let Some(ids)=mesh.indices.get(surface.first_index..surface.first_index+6)else{continue;};
        if ids.iter().any(|&i|i as usize>=mesh.vertices.len()){continue;}
        let bounds=uv_bounds(mesh,ids);
        let n=rotate(mesh.vertices[ids[0]as usize].normal);
        if !two_sided&&n[2]<=0.00001{continue;}
        let Some((tex,mode))=texture(surface.texture.as_deref())else{continue;};
        let shade=if unlit||!surface.shade{1.}else{(0.55+0.45*(n[0]*0.3+n[1]*0.7+n[2]*0.6).abs()).clamp(0.,1.)};
        let pass=if mode==AlphaMode::Translucent{Pass::OpaquePart}else{Pass::Cutout};
        let dst=grouped.entry((tex,pass)).or_default();
        for triangle in ids.chunks_exact(3){
            let mut data=[0.;STRIDE*3];
            let positions=std::array::from_fn(|i|rotate(mesh.vertices[triangle[i]as usize].position));
            let uvs=std::array::from_fn(|i|mesh.vertices[triangle[i]as usize].uv);
            let basis=if unlit||!surface.shade{None}else{tangent_frame(positions,uvs,n)};
            for (i,&id) in triangle.iter().enumerate(){
                let v=mesh.vertices[id as usize];
                let p=rotate(std::array::from_fn(|k|v.position[k]-center[k]));
                let mut bary=[0.;3];bary[i]=1.;
                let at=i*STRIDE;
                data[at..at+10].copy_from_slice(&[p[0]*scale[0],p[1]*scale[1],-p[2]/diameter,
                    v.uv[0].clamp(0.,1.),v.uv[1].clamp(0.,1.),shade,bary[0],bary[1],bary[2],if selected==Some(surface.element){1.}else{0.}]);
                if let Some((n,t,b))=basis{
                    data[at+10..at+13].copy_from_slice(&n);data[at+13..at+16].copy_from_slice(&t);data[at+16..at+19].copy_from_slice(&b);data[at+19]=1.;
                }
                data[at+20..at+24].copy_from_slice(&bounds);
            }
            dst.extend_from_slice(&data);
            if mode==AlphaMode::Translucent{
                let depth=(data[2]+data[STRIDE+2]+data[2*STRIDE+2])/3.;
                translucent.push((depth,tex,data));
            }
        }
    }
    let mut packet=Packet::default();
    for ((texture,pass),data) in grouped{packet.append(texture,pass,&data);}
    // Larger NDC Z is farther. Stable sort preserves source order on equal depth.
    translucent.sort_by(|a,b|b.0.total_cmp(&a.0));
    for (_,tex,data) in translucent{packet.append(tex,Pass::Translucent,&data);}
    packet
}
const VERTEX:&str=r#"
layout(location=0) in vec3 pos;
layout(location=1) in vec2 uv;
layout(location=2) in float shade;
layout(location=3) in vec3 bary;
layout(location=4) in float selected;
out vec2 v_uv;
out float v_shade;
out vec3 v_bary;
out float v_selected;
layout(location=5) in vec3 normal;
layout(location=6) in vec3 tangent;
layout(location=7) in vec3 bitangent;
layout(location=8) in float material_enabled;
layout(location=9) in vec4 uv_bounds;
out vec3 v_normal;
out vec3 v_tangent;
out vec3 v_bitangent;
out float v_material_enabled;
flat out vec4 v_uv_bounds;
void main(){gl_Position=vec4(pos,1.0);v_uv=uv;v_shade=shade;v_bary=bary;v_selected=selected;v_normal=normal;v_tangent=tangent;v_bitangent=bitangent;v_material_enabled=material_enabled;v_uv_bounds=uv_bounds;}
"#;
const FRAGMENT:&str=r#"
in vec2 v_uv;
in float v_shade;
in vec3 v_bary;
in float v_selected;
uniform sampler2D tex;
uniform int wire;
uniform int alpha_pass;
out vec4 color;
void main(){
    vec4 t=texture(tex,v_uv);
    if(alpha_pass==0 && t.a<0.5) discard;
    if(alpha_pass==1 && t.a<0.999) discard;
    if(alpha_pass==2 && (t.a<=0.0 || t.a>=0.999)) discard;
    float alpha=alpha_pass==2?t.a:1.0;
    vec3 rgb=clamp(t.rgb/max(t.a,0.001),0.0,1.0)*v_shade;
    if(v_selected>0.5){rgb=mix(rgb,vec3(1.0,0.65,0.12),0.36);}
    if(wire!=0||v_selected>0.5){
        vec3 d=smoothstep(vec3(0.0),max(fwidth(v_bary)*1.3,vec3(0.00001)),v_bary);
        float edge=1.0-min(min(d.x,d.y),d.z);
        rgb=mix(rgb,v_selected>0.5?vec3(1.0,0.72,0.2):vec3(0.85,0.96,1.0),edge*0.85);
    }
    color=vec4(rgb*alpha,alpha);
}
"#;
const PBR_FUNCTIONS:&str=r#"
in vec3 v_normal;
in vec3 v_tangent;
in vec3 v_bitangent;
in float v_material_enabled;
flat in vec4 v_uv_bounds;
uniform sampler2D normal_map;
uniform sampler2D specular_map;
uniform int has_normal;
uniform int has_specular;
uniform vec3 light_direction;
uniform float light_intensity;
uniform float ambient;
uniform int environment_mode;
uniform float environment_strength;
uniform float wetness;
uniform float scattering_strength;
uniform float parallax_scale;
uniform int parallax_steps;
// Analytic studio/sky radiance, not a captured HDR environment or prefiltered IBL.
vec3 environment_radiance(vec3 r,float rough){
    float up=clamp(r.y*0.5+0.5,0.0,1.0);
    vec3 sharp;vec3 blurred;
    if(environment_mode==1){
        sharp=mix(vec3(0.16,0.11,0.075),vec3(0.37,0.58,0.95),up);
        float sun=pow(max(dot(r,normalize(vec3(-0.45,0.8,0.3))),0.0),96.0);
        sharp+=vec3(2.0,1.7,1.2)*sun;
        blurred=vec3(0.30,0.36,0.47);
    }else if(environment_mode==2){
        sharp=vec3(0.35);blurred=sharp;
    }else{
        float key=pow(max(dot(r,normalize(vec3(-0.55,0.65,0.5))),0.0),24.0);
        float fill=pow(max(dot(r,normalize(vec3(0.8,0.2,0.5))),0.0),12.0);
        sharp=vec3(0.07,0.08,0.10)+vec3(1.7,1.5,1.25)*key+vec3(0.55,0.75,1.1)*fill;
        blurred=vec3(0.24,0.25,0.28);
    }
    return mix(sharp,blurred,clamp(rough,0.0,1.0));
}
vec3 to_linear(vec3 c){return mix(c/12.92,pow((c+0.055)/1.055,vec3(2.4)),step(vec3(0.04045),c));}
vec3 to_srgb(vec3 c){c=clamp(c,0.0,1.0);return mix(c*12.92,1.055*pow(c,vec3(1.0/2.4))-0.055,step(vec3(0.0031308),c));}
// A=255 is the highest surface. March from the top plane into the material.
// Bound displacement to the face's UV rectangle, not the entire atlas.
vec2 material_uv(vec2 uv){
    if(v_material_enabled<0.5||has_normal==0||parallax_scale<=0.0)return uv;
    vec2 span=v_uv_bounds.zw-v_uv_bounds.xy;
    if(min(span.x,span.y)<=0.00001||v_normal.z<=0.12)return uv;
    vec2 ray=vec2(v_tangent.z,v_bitangent.z)/max(v_normal.z,0.12);
    float len=length(ray);
    if(len<0.00001)return uv;
    vec2 offset=ray*(min(len,2.0)/len)*parallax_scale*span;
    int steps=clamp(parallax_steps,8,24);
    float dz=1.0/float(steps);
    vec2 delta=offset*dz;
    vec2 pos=uv,previous=uv;
    float depth=0.0;
    float height_depth=1.0-texture(normal_map,pos).a;
    float before=height_depth;
    for(int i=0;i<24;i++){
        if(i>=steps||depth>=height_depth)break;
        before=height_depth-depth;previous=pos;
        pos-=delta;depth+=dz;
        if(any(lessThan(pos,v_uv_bounds.xy))||any(greaterThan(pos,v_uv_bounds.zw)))return uv;
        height_depth=1.0-texture(normal_map,pos).a;
    }
    if(depth<=0.0)return uv;
    float after=depth-height_depth;
    float weight=clamp(before/max(before+after,0.000001),0.0,1.0);
    return clamp(mix(previous,pos,weight),v_uv_bounds.xy,v_uv_bounds.zw);
}
vec3 material_light(vec3 albedo,vec2 sample_uv){
    if(v_material_enabled<0.5||(has_normal==0&&has_specular==0))return albedo*v_shade;
    vec4 nm=has_normal!=0?texture(normal_map,sample_uv):vec4(128.0/255.0,128.0/255.0,1.0,1.0);
    vec4 sm=has_specular!=0?texture(specular_map,sample_uv):vec4(75.0/255.0,10.0/255.0,0.0,1.0);
    vec2 xy=clamp((nm.rg*255.0-128.0)/127.0,-1.0,1.0);
    float z=sqrt(max(0.0,1.0-dot(xy,xy)));
    vec3 n=normalize(v_tangent*xy.x+v_bitangent*xy.y+v_normal*z);
    vec3 view=vec3(0.0,0.0,1.0);
    vec3 l=light_direction;
    vec3 halfv=l+view;vec3 h=length(halfv)>0.0001?normalize(halfv):view;
    float nl=max(dot(n,l),0.0),nv=max(dot(n,view),0.0),nh=max(dot(n,h),0.0),vh=clamp(dot(view,h),0.0,1.0);
    // LabPBR B: 0..64 porosity, 65..255 scattering. Never blend the two meanings.
    float blue=floor(sm.b*255.0+0.5);
    float pore=blue<=64.0?blue/64.0:0.0;
    float scatter=blue>=65.0?(blue-65.0)/190.0:0.0;
    bool metal=sm.g*255.0>=229.5;
    float damp=metal?0.0:pore*wetness;
    float rough=max(pow(1.0-sm.r,2.0)*mix(1.0,0.5,damp),0.08);
    float a2=pow(rough,4.0);
    float d=a2/max(3.14159265*pow(nh*nh*(a2-1.0)+1.0,2.0),0.00000001);
    float k=pow(rough+1.0,2.0)/8.0;
    float g=nl/(nl*(1.0-k)+k)*nv/(nv*(1.0-k)+k);
    vec3 base=to_linear(albedo);
    vec3 material_base=base*mix(1.0,0.55,damp);
    vec3 f0=metal?base:vec3(mix(sm.g,max(sm.g,0.04),damp));
    vec3 f=f0+(1.0-f0)*pow(1.0-vh,5.0);
    vec3 diffuse=metal?vec3(0.0):material_base*(1.0-f)/3.14159265;
    vec3 spec=min(d*g*f/max(4.0*nl*nv,0.00001),vec3(8.0));
    float emission=sm.a*255.0>=254.5?0.0:sm.a*255.0/254.0;
    vec3 reflected=reflect(-view,n);
    vec3 env_f=f0+(1.0-f0)*pow(1.0-nv,5.0);
    vec3 env=vec3(0.0);
    if(environment_strength>0.0){env=environment_radiance(reflected,rough)*env_f*environment_strength*nm.b;}
    // An optional backlight/wrap approximation, not volumetric transmission.
    float back=max(-dot(n,l),0.0);
    float wrap=max(0.0,(dot(n,l)+0.4)/1.4-nl);
    vec3 subsurface=metal?vec3(0.0):material_base*scatter*scattering_strength*(0.30*back+0.20*wrap)*light_intensity;
    return to_srgb((diffuse+spec)*nl*light_intensity+material_base*ambient*nm.b+base*emission+env+subsurface);
}
"#;
fn pbr_fragment()->String{
    FRAGMENT.replace("void main(){",&format!("{PBR_FUNCTIONS}\nvoid main(){{")).replace("vec3 rgb=clamp(t.rgb/max(t.a,0.001),0.0,1.0)*v_shade;",r#"
    // Original albedo determines coverage, alpha pass, and picking.
    // Only fully opaque samples may use displaced color/material coordinates.
    vec2 sample_uv=v_uv;
    vec4 sample_color=t;
    if(t.a>=0.999&&parallax_scale>0.0&&has_normal!=0&&v_material_enabled>=0.5){
        vec2 candidate=material_uv(v_uv);
        vec4 displaced=texture(tex,candidate);
        if(displaced.a>=0.999){sample_uv=candidate;sample_color=displaced;}
    }
    vec3 rgb=material_light(clamp(sample_color.rgb/max(sample_color.a,0.001),0.0,1.0),sample_uv);
    "#)
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
enum MapUpdate{Keep,Create,Remove,SubImage,Resize}
fn map_update(old:Option<&Arc<image::RgbaImage>>,new:Option<&Arc<image::RgbaImage>>)->MapUpdate{
    match(old,new){
        (None,None)=>MapUpdate::Keep,
        (None,Some(_))=>MapUpdate::Create,
        (Some(_),None)=>MapUpdate::Remove,
        (Some(a),Some(b)) if Arc::ptr_eq(a,b)=>MapUpdate::Keep,
        (Some(a),Some(b)) if a.dimensions()==b.dimensions()=>MapUpdate::SubImage,
        (Some(_),Some(_))=>MapUpdate::Resize,
    }
}
struct RawTextures{maps:MaterialMaps,normal:Option<glow::Texture>,specular:Option<glow::Texture>}
impl RawTextures{
    unsafe fn upload(gl:&glow::Context,im:&image::RgbaImage)->Result<glow::Texture,String>{
        let t=gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D,Some(t));
        gl.tex_parameter_i32(glow::TEXTURE_2D,glow::TEXTURE_MIN_FILTER,glow::NEAREST as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D,glow::TEXTURE_MAG_FILTER,glow::NEAREST as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D,glow::TEXTURE_WRAP_S,glow::CLAMP_TO_EDGE as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D,glow::TEXTURE_WRAP_T,glow::CLAMP_TO_EDGE as i32);
        gl.tex_image_2d(glow::TEXTURE_2D,0,glow::RGBA8 as i32,im.width()as i32,im.height()as i32,0,glow::RGBA,glow::UNSIGNED_BYTE,glow::PixelUnpackData::Slice(Some(im.as_raw())));
        let error=gl.get_error();
        if error!=glow::NO_ERROR{gl.delete_texture(t);return Err(format!("PBR texture upload GL error {error:#x}"));}
        Ok(t)
    }
    unsafe fn new(gl:&glow::Context,maps:&MaterialMaps)->Result<Self,String>{
        let mut out=Self{maps:maps.clone(),normal:None,specular:None};
        if let Some(im)=&maps.normal{out.normal=Some(Self::upload(gl,im)?);}
        if let Some(im)=&maps.specular{
            match Self::upload(gl,im){Ok(t)=>out.specular=Some(t),Err(e)=>{out.destroy(gl);return Err(e);}}
        }
        Ok(out)
    }
    unsafe fn sync_map(gl:&glow::Context,texture:&mut Option<glow::Texture>,old:&mut Option<Arc<image::RgbaImage>>,new:&Option<Arc<image::RgbaImage>>)->Result<(),String>{
        match map_update(old.as_ref(),new.as_ref()){
            MapUpdate::Keep=>return Ok(()),
            MapUpdate::Remove=>{if let Some(t)=texture.take(){gl.delete_texture(t);}},
            MapUpdate::Create|MapUpdate::Resize=>{
                let im=new.as_ref().ok_or("Missing new material image")?;
                let t=Self::upload(gl,im)?;
                if let Some(previous)=texture.replace(t){gl.delete_texture(previous);}
            },
            MapUpdate::SubImage=>{
                let im=new.as_ref().ok_or("Missing updated material image")?;
                let t=texture.ok_or("Missing cached material texture")?;
                gl.bind_texture(glow::TEXTURE_2D,Some(t));
                gl.tex_sub_image_2d(glow::TEXTURE_2D,0,0,0,im.width()as i32,im.height()as i32,glow::RGBA,glow::UNSIGNED_BYTE,glow::PixelUnpackData::Slice(Some(im.as_raw())));
                let error=gl.get_error();
                if error!=glow::NO_ERROR{return Err(format!("PBR texture update GL error {error:#x}"));}
            },
        }
        *old=new.clone();Ok(())
    }
    unsafe fn sync(&mut self,gl:&glow::Context,maps:&MaterialMaps)->Result<(),String>{
        if self.maps.same(maps){return Ok(());}
        Self::sync_map(gl,&mut self.normal,&mut self.maps.normal,&maps.normal)?;
        Self::sync_map(gl,&mut self.specular,&mut self.maps.specular,&maps.specular)
    }
    unsafe fn destroy(self,gl:&glow::Context){for t in [self.normal,self.specular].into_iter().flatten(){gl.delete_texture(t);}}
}
struct Gpu{program:glow::Program,pbr_program:Option<glow::Program>,pbr_error:Option<String>,materials:BTreeMap<egui::TextureId,RawTextures>,vao:glow::VertexArray,vbo:glow::Buffer}
impl Gpu{
    unsafe fn program(gl:&glow::Context,prefix:&str,fragment:&str)->Result<glow::Program,String>{
        let program=gl.create_program()?;
        let mut shaders=Vec::new();
        let result=(||->Result<(),String>{
            for(kind,source)in[(glow::VERTEX_SHADER,VERTEX),(glow::FRAGMENT_SHADER,fragment)]{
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
        let program=Self::compile(gl,FRAGMENT)?;
        let vao=match gl.create_vertex_array(){Ok(x)=>x,Err(e)=>{gl.delete_program(program);return Err(e)}};
        let vbo=match gl.create_buffer(){Ok(x)=>x,Err(e)=>{gl.delete_vertex_array(vao);gl.delete_program(program);return Err(e)}};
        gl.bind_vertex_array(Some(vao));gl.bind_buffer(glow::ARRAY_BUFFER,Some(vbo));
        for (loc,n,offset) in [(0,3,0),(1,2,12),(2,1,20),(3,3,24),(4,1,36),(5,3,40),(6,3,52),(7,3,64),(8,1,76),(9,4,80)]{
            gl.enable_vertex_attrib_array(loc);
            gl.vertex_attrib_pointer_f32(loc,n,glow::FLOAT,false,(STRIDE*4)as i32,offset);
        }
        gl.bind_vertex_array(None);
        Ok(Self{program,pbr_program:None,pbr_error:None,materials:BTreeMap::new(),vao,vbo})
    }
    unsafe fn compile(gl:&glow::Context,fragment:&str)->Result<glow::Program,String>{
        Self::program(gl,"#version 330 core",fragment).or_else(|first|Self::program(gl,"#version 300 es\nprecision highp float;",fragment).map_err(|second|format!("{first}; {second}")))
    }
    unsafe fn sync_materials(&mut self,gl:&glow::Context,packet:&Packet)->Result<(),String>{
        let old:Vec<_>=self.materials.keys().filter(|id|!packet.materials.contains_key(id)).copied().collect();
        for id in old{if let Some(t)=self.materials.remove(&id){t.destroy(gl);}}
        if packet.materials.is_empty(){return Ok(());}
        if self.pbr_program.is_none(){self.pbr_program=Some(Self::compile(gl,&pbr_fragment())?);}
        gl.active_texture(glow::TEXTURE1);
        let result=(||->Result<(),String>{
            for (id,maps) in &packet.materials{
                if let Some(cached)=self.materials.get_mut(id){cached.sync(gl,maps)?;}
                else{self.materials.insert(*id,RawTextures::new(gl,maps)?);}
            }
            Ok(())
        })();
        gl.bind_texture(glow::TEXTURE_2D,None);gl.active_texture(glow::TEXTURE0);
        result
    }
    unsafe fn draw(&mut self,painter:&egui_glow::Painter,packet:&Packet,wire:bool){
        let gl=painter.gl();
        if self.pbr_error.is_none(){
            if let Err(e)=self.sync_materials(gl,packet){self.pbr_error=Some(e);for (_,t) in std::mem::take(&mut self.materials){t.destroy(gl);}}
        }
        let active=packet.lighting.filter(|_|self.pbr_error.is_none()&&!self.materials.is_empty()&&self.pbr_program.is_some());
        let program=if active.is_some(){self.pbr_program.unwrap_or(self.program)}else{self.program};
        // The callback is clipped to the viewport by egui; do not clear color or other UI.
        let old_mask=gl.get_parameter_i32(glow::DEPTH_WRITEMASK)!=0;
        let old_func=gl.get_parameter_i32(glow::DEPTH_FUNC)as u32;
        gl.enable(glow::DEPTH_TEST);gl.depth_mask(true);gl.depth_func(glow::LEQUAL);
        gl.clear_depth_f32(1.);gl.clear(glow::DEPTH_BUFFER_BIT);
        gl.disable(glow::BLEND);gl.disable(glow::CULL_FACE);
        gl.use_program(Some(program));gl.bind_vertex_array(Some(self.vao));
        gl.bind_buffer(glow::ARRAY_BUFFER,Some(self.vbo));
        let mut bytes=Vec::with_capacity(packet.data.len()*4);
        for value in &packet.data{bytes.extend_from_slice(&value.to_ne_bytes());}
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER,&bytes,glow::STREAM_DRAW);
        gl.uniform_1_i32(gl.get_uniform_location(program,"tex").as_ref(),0);
        gl.uniform_1_i32(gl.get_uniform_location(program,"wire").as_ref(),i32::from(wire));
        if let Some(s)=active{
            let az=(s.azimuth as f32).to_radians();let el=(s.elevation as f32).to_radians();
            gl.uniform_1_i32(gl.get_uniform_location(program,"normal_map").as_ref(),1);
            gl.uniform_1_i32(gl.get_uniform_location(program,"specular_map").as_ref(),2);
            gl.uniform_3_f32(gl.get_uniform_location(program,"light_direction").as_ref(),az.sin()*el.cos(),el.sin(),az.cos()*el.cos());
            gl.uniform_1_f32(gl.get_uniform_location(program,"light_intensity").as_ref(),s.intensity as f32/100.);
            gl.uniform_1_f32(gl.get_uniform_location(program,"ambient").as_ref(),s.ambient as f32/100.);
            let [reflection,wetness,scattering]=s.effects();
            gl.uniform_1_i32(gl.get_uniform_location(program,"environment_mode").as_ref(),s.environment.uniform());
            gl.uniform_1_f32(gl.get_uniform_location(program,"environment_strength").as_ref(),reflection);
            gl.uniform_1_f32(gl.get_uniform_location(program,"wetness").as_ref(),wetness);
            gl.uniform_1_f32(gl.get_uniform_location(program,"scattering_strength").as_ref(),scattering);
            gl.uniform_1_f32(gl.get_uniform_location(program,"parallax_scale").as_ref(),s.parallax_scale());
            gl.uniform_1_i32(gl.get_uniform_location(program,"parallax_steps").as_ref(),s.parallax_quality.steps());
        }
        gl.active_texture(glow::TEXTURE0);
        let alpha_pass=gl.get_uniform_location(program,"alpha_pass");
        let has_n=gl.get_uniform_location(program,"has_normal");let has_s=gl.get_uniform_location(program,"has_specular");
        let mut blending=false;
        for batch in &packet.batches{
            if batch.pass==Pass::Translucent&&!blending{
                blending=true;
                gl.enable(glow::BLEND);
                gl.blend_equation_separate(glow::FUNC_ADD,glow::FUNC_ADD);
                gl.blend_func_separate(glow::ONE,glow::ONE_MINUS_SRC_ALPHA,glow::ONE,glow::ONE_MINUS_SRC_ALPHA);
                gl.depth_mask(false);
            }
            gl.uniform_1_i32(alpha_pass.as_ref(),batch.pass.uniform());
            if let Some(tex)=painter.texture(batch.texture){
                if active.is_some(){
                    let maps=self.materials.get(&batch.texture);
                    let normal=maps.and_then(|m|m.normal);let spec=maps.and_then(|m|m.specular);
                    gl.uniform_1_i32(has_n.as_ref(),i32::from(normal.is_some()));gl.uniform_1_i32(has_s.as_ref(),i32::from(spec.is_some()));
                    gl.active_texture(glow::TEXTURE1);gl.bind_texture(glow::TEXTURE_2D,normal.or(Some(tex)));
                    gl.active_texture(glow::TEXTURE2);gl.bind_texture(glow::TEXTURE_2D,spec.or(Some(tex)));
                    gl.active_texture(glow::TEXTURE0);
                }
                gl.bind_texture(glow::TEXTURE_2D,Some(tex));gl.draw_arrays(glow::TRIANGLES,batch.first,batch.count);
            }
        }
        if active.is_some(){
            for unit in [glow::TEXTURE1,glow::TEXTURE2]{gl.active_texture(unit);gl.bind_texture(glow::TEXTURE_2D,None);}
            gl.active_texture(glow::TEXTURE0);
        }
        gl.depth_mask(old_mask);gl.depth_func(old_func);
        gl.disable(glow::DEPTH_TEST);gl.bind_vertex_array(None);
        // egui_glow prepares its own program, viewport, VAO and blend state next.
    }
    unsafe fn destroy(self,gl:&glow::Context){
        for (_,t) in self.materials{t.destroy(gl);}
        if let Some(p)=self.pbr_program{gl.delete_program(p);}
        gl.delete_buffer(self.vbo);gl.delete_vertex_array(self.vao);gl.delete_program(self.program);
    }
}
#[derive(Default)]
struct State{gpu:Option<Gpu>,error:Option<String>}
#[derive(Clone,Default)]
pub struct Depth{state:Arc<Mutex<State>>}
impl Depth{
    pub fn error(&self)->Option<String>{self.state.lock().ok().and_then(|s|s.error.clone())}
    pub fn pbr_error(&self)->Option<String>{self.state.lock().ok().and_then(|s|s.gpu.as_ref().and_then(|g|g.pbr_error.clone()))}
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
            if let Some(gpu)=&mut state.gpu{let had_error=gpu.pbr_error.is_some();unsafe{gpu.draw(painter,&packet,wire);}if !had_error&&gpu.pbr_error.is_some(){ctx.request_repaint();}}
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
        let p=packet(&fixture(),[0.;3],1.,[1.;2],|x|x,false,true,|_|Some((egui::TextureId::Managed(0),AlphaMode::Opaque)));
        assert_eq!(p.batches.len(),1);assert_eq!(p.batches[0].count,12);
        assert!(p.data[6*STRIDE+2]<p.data[2]);assert_eq!(p.data[6],1.);
    }
    #[test]fn culling_and_two_sided(){
        let m=fixture();let rotate=|p:[f32;3]|[p[0],-p[1],-p[2]];
        let tex=|_:Option<&str>|Some((egui::TextureId::Managed(0),AlphaMode::Opaque));
        assert!(packet(&m,[0.;3],1.,[1.;2],rotate,false,true,tex).data.is_empty());
        assert!(!packet(&m,[0.;3],1.,[1.;2],rotate,true,true,tex).data.is_empty());
    }
    #[test]fn malformed_indices_are_skipped(){
        let mut m=fixture();m.indices[0]=999;
        let p=packet(&m,[0.;3],1.,[1.;2],|x|x,false,true,|_|Some((egui::TextureId::Managed(0),AlphaMode::Opaque)));
        assert_eq!(p.batches[0].count,6);
    }

    #[test]fn alpha_classification(){
        let make=|a,b|egui::ColorImage::from_rgba_unmultiplied([2,1],&[255,255,255,a,255,255,255,b]);
        assert_eq!(AlphaMode::classify(&make(255,255)),AlphaMode::Opaque);
        assert_eq!(AlphaMode::classify(&make(0,255)),AlphaMode::Cutout);
        assert_eq!(AlphaMode::classify(&make(0,0)),AlphaMode::Cutout);
        assert_eq!(AlphaMode::classify(&make(128,255)),AlphaMode::Translucent);
    }
    #[test]fn mixed_texture_has_opaque_and_blended_passes(){
        let p=packet(&fixture(),[0.;3],1.,[1.;2],|x|x,false,true,|_|Some((egui::TextureId::Managed(0),AlphaMode::Translucent)));
        assert_eq!(p.batches.len(),2);
        assert_eq!(p.batches[0].pass,Pass::OpaquePart);
        assert_eq!(p.batches[1].pass,Pass::Translucent);
        assert_eq!(p.batches[0].count,12);
        assert_eq!(p.batches[1].count,12);
    }
    #[test]fn blended_triangles_order_far_to_near_across_textures(){
        let mut m=fixture();
        m.surfaces[0].texture=Some("far".into());m.surfaces[1].texture=Some("near".into());
        // Reverse source order and assign smaller ID to near, so neither source nor texture order is correct.
        m.surfaces.reverse();
        let p=packet(&m,[0.;3],1.,[1.;2],|x|x,false,true,|n|Some((
            egui::TextureId::Managed(if n==Some("near"){0}else{1}),AlphaMode::Translucent)));
        assert_eq!(p.batches.len(),4);
        assert!(p.batches[..2].iter().all(|b|b.pass==Pass::OpaquePart));
        assert_eq!(p.batches[2].texture,egui::TextureId::Managed(1));
        assert_eq!(p.batches[3].texture,egui::TextureId::Managed(0));
        assert!(p.batches[2..].iter().all(|b|b.pass==Pass::Translucent));
        let far=p.data[p.batches[2].first as usize*STRIDE+2];
        let near=p.data[p.batches[3].first as usize*STRIDE+2];
        assert!(far>near);
    }

    #[test]fn tangent_basis_preserves_mirrored_uv_and_v_down(){
        let p=[[0.,0.,0.],[1.,0.,0.],[0.,-1.,0.]];let uv=[[0.,0.],[1.,0.],[0.,1.]];
        let (n,t,b)=tangent_frame(p,uv,[0.,0.,1.]).unwrap();assert_eq!(n,[0.,0.,1.]);assert_eq!(t,[1.,0.,0.]);assert_eq!(b,[0.,-1.,0.]);
        let (_,t,b)=tangent_frame(p,[[1.,0.],[0.,0.],[1.,1.]],[0.,0.,1.]).unwrap();assert_eq!(t,[-1.,0.,0.]);assert_eq!(b,[0.,-1.,0.]);
        assert!(tangent_frame(p,[[0.,0.];3],[0.,0.,1.]).is_none());
    }
    #[test]fn pbr_packet_preserves_alpha_pass_and_unlit_fallback(){
        let mut m=fixture();m.surfaces[0].shade=false;
        let tex=|_:Option<&str>|Some((egui::TextureId::Managed(0),AlphaMode::Translucent));
        let p=packet(&m,[0.;3],1.,[1.;2],|x|x,false,false,tex);
        assert_eq!(p.batches.len(),2);assert!(p.data.chunks_exact(STRIDE).take(6).all(|v|v[19]==0.));
        assert!(p.data.chunks_exact(STRIDE).skip(6).take(6).all(|v|v[19]==1.));
        let p=packet(&m,[0.;3],1.,[1.;2],|x|x,false,true,tex);assert!(p.data.chunks_exact(STRIDE).all(|v|v[19]==0.));
    }
    #[test]fn shader_variant_retains_alpha_discard_and_selection(){
        let f=pbr_fragment();assert!(f.contains("material_light(clamp("));assert!(f.contains("t.a<0.5"));assert!(f.contains("v_selected>0.5"));
        assert!(f.contains("sm.a*255.0>=254.5"));assert!(!FRAGMENT.contains("normal_map"));
    }
    #[test]fn raw_map_identity_tracks_snapshot_not_pixel_alpha(){
        let im=Arc::new(image::RgbaImage::new(1,1));let a=MaterialMaps{normal:Some(im.clone()),specular:None};
        assert!(a.same(&a.clone()));assert!(!a.same(&MaterialMaps{normal:Some(Arc::new((*im).clone())),specular:None}));
    }
    #[test]fn map_update_uses_subimage_only_for_matching_dimensions(){
        let a=Arc::new(image::RgbaImage::new(2,2));let same=a.clone();
        let changed=Arc::new(image::RgbaImage::from_pixel(2,2,image::Rgba([10,20,30,0])));
        let resized=Arc::new(image::RgbaImage::new(2,4));
        assert_eq!(map_update(None,None),MapUpdate::Keep);
        assert_eq!(map_update(Some(&a),Some(&same)),MapUpdate::Keep);
        assert_eq!(map_update(Some(&a),Some(&changed)),MapUpdate::SubImage);
        assert_eq!(map_update(Some(&a),Some(&resized)),MapUpdate::Resize);
        assert_eq!(map_update(None,Some(&a)),MapUpdate::Create);
        assert_eq!(map_update(Some(&a),None),MapUpdate::Remove);
    }
    #[test]fn changing_one_map_preserves_sibling_upload_identity(){
        let n=Arc::new(image::RgbaImage::new(2,2));let s=Arc::new(image::RgbaImage::new(2,2));
        let old=MaterialMaps{normal:Some(n.clone()),specular:Some(s.clone())};
        let new=MaterialMaps{normal:Some(n),specular:Some(Arc::new(image::RgbaImage::new(2,2)))};
        assert!(!old.same(&new));
        assert_eq!(map_update(old.normal.as_ref(),new.normal.as_ref()),MapUpdate::Keep);
        assert_eq!(map_update(old.specular.as_ref(),new.specular.as_ref()),MapUpdate::SubImage);
    }
    #[test]fn optional_material_effects_default_off_and_clamp(){
        assert_eq!(Lighting::default().effects(),[0.;3]);
        let l=Lighting{reflection:999,wetness:999,scattering:999,..Default::default()};
        assert_eq!(l.effects(),[2.,1.,1.]);
        assert_ne!(Environment::Studio.uniform(),Environment::Outdoor.uniform());
        assert_ne!(Environment::Outdoor.uniform(),Environment::Neutral.uniform());
    }
    #[test]fn shader_effects_stay_in_pbr_variant_and_keep_alpha(){
        let f=pbr_fragment();
        for token in ["environment_radiance(reflected,rough)","blue<=64.0","blue>=65.0","metal?0.0:pore*wetness","base*emission","color=vec4(rgb*alpha,alpha)"]{assert!(f.contains(token),"{token}");}
        assert!(!FRAGMENT.contains("environment_strength"));
        assert!(!FRAGMENT.contains("scattering_strength"));
    }
    #[test]fn parallax_is_opt_in_and_bounded(){
        assert_eq!(Lighting::default().parallax_scale(),0.);
        let l=Lighting{parallax:999,..Default::default()};
        assert!((l.parallax_scale()-0.08).abs()<1e-6);
        assert_eq!([ParallaxQuality::Low.steps(),ParallaxQuality::Medium.steps(),ParallaxQuality::High.steps()],[8,16,24]);
    }
    #[test]fn uv_rectangle_is_shared_by_both_face_triangles(){
        let mut m=fixture();
        for v in &mut m.vertices{v.uv=[0.25+v.uv[0]*0.5,0.125+v.uv[1]*0.25];}
        let p=packet(&m,[0.;3],1.,[1.;2],|x|x,false,false,|_|Some((egui::TextureId::Managed(0),AlphaMode::Opaque)));
        assert!(p.data.chunks_exact(STRIDE).all(|v|v[20..24]==[0.25,0.125,0.75,0.375]));
    }
    #[test]fn parallax_shader_preserves_coverage_and_bounds(){
        let f=pbr_fragment();
        for token in ["1.0-texture(normal_map,pos).a","i<24","v_normal.z<=0.12","lessThan(pos,v_uv_bounds.xy)","if(displaced.a>=0.999)","texture(normal_map,sample_uv)","texture(specular_map,sample_uv)","color=vec4(rgb*alpha,alpha)"]{assert!(f.contains(token),"{token}");}
        assert!(f.find("if(alpha_pass==0").unwrap()<f.find("vec2 candidate=material_uv(v_uv)").unwrap());
        assert!(!FRAGMENT.contains("parallax_scale"));
    }
    #[test]fn selected_element_flag_is_per_vertex(){
        let p=packet_selected(&fixture(),[0.;3],1.,[1.;2],|x|x,false,true,|_|Some((egui::TextureId::Managed(0),AlphaMode::Opaque)),Some(1));
        assert!(p.data.chunks_exact(STRIDE).take(6).all(|v|v[9]==0.));
        assert!(p.data.chunks_exact(STRIDE).skip(6).all(|v|v[9]==1.));
    }
}
