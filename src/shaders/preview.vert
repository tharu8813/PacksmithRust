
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
