
in vec2 v_uv;
in float v_shade;
in vec3 v_bary;
in float v_selected;
uniform sampler2D tex;
uniform int wire;
uniform int alpha_pass;
out vec4 color;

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

void main(){
    vec4 t=texture(tex,v_uv);
    if(alpha_pass==0 && t.a<0.5) discard;
    if(alpha_pass==1 && t.a<0.999) discard;
    if(alpha_pass==2 && (t.a<=0.0 || t.a>=0.999)) discard;
    float alpha=alpha_pass==2?t.a:1.0;
    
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
    
    if(v_selected>0.5){rgb=mix(rgb,vec3(1.0,0.65,0.12),0.36);}
    if(wire!=0||v_selected>0.5){
        vec3 d=smoothstep(vec3(0.0),max(fwidth(v_bary)*1.3,vec3(0.00001)),v_bary);
        float edge=1.0-min(min(d.x,d.y),d.z);
        rgb=mix(rgb,v_selected>0.5?vec3(1.0,0.72,0.2):vec3(0.85,0.96,1.0),edge*0.85);
    }
    color=vec4(rgb*alpha,alpha);
}
