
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
