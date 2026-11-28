"""Compile production shaders and exercise their pixel output on headless Mesa.
Run with Python 3.12, moderngl 5.12, glcontext 3 and glslangValidator.
No game assets, screenshots, external services, or physical GPU required.
"""
from pathlib import Path
import struct
import subprocess
import tempfile
import time

import moderngl

ROOT = Path(__file__).resolve().parents[1] / "src" / "shaders"
VERT = (ROOT / "preview.vert").read_text(encoding="utf-8")
LEGACY = (ROOT / "preview.frag").read_text(encoding="utf-8")
PBR = (ROOT / "preview_pbr.frag").read_text(encoding="utf-8")
SIZE = 16


def validate_es_and_desktop():
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        for prefix in ("#version 330 core\n", "#version 300 es\nprecision highp float;\n"):
            for fragment in (LEGACY, PBR):
                vert = tmp / "test.vert"
                frag = tmp / "test.frag"
                vert.write_text(prefix + VERT, encoding="utf-8")
                frag.write_text(prefix + fragment, encoding="utf-8")
                subprocess.run(["glslangValidator", "-l", str(vert), str(frag)], check=True)


def vertices(enabled=1.0, tilted=False):
    n = (0.6, 0.0, 0.8) if tilted else (0.0, 0.0, 1.0)
    t = (0.8, 0.0, -0.6) if tilted else (1.0, 0.0, 0.0)
    result = []
    for i, (x, y, u, v) in enumerate(((-1,-1,0,0),(3,-1,2,0),(-1,3,0,2))):
        bary = [float(i == j) for j in range(3)]
        result.extend([x,y,0,u,v,1,*bary,0,*n,*t,0,1,0,enabled,0,0,1,1])
    return struct.pack("=72f", *result)


def main():
    validate_es_and_desktop()
    ctx = moderngl.create_standalone_context(require=330, backend="egl")
    print("GL:", ctx.info["GL_VERSION"], ctx.info["GL_RENDERER"])
    legacy = ctx.program(vertex_shader="#version 330 core\n" + VERT, fragment_shader="#version 330 core\n" + LEGACY)
    pbr = ctx.program(vertex_shader="#version 330 core\n" + VERT, fragment_shader="#version 330 core\n" + PBR)
    vbo = ctx.buffer(vertices())
    vao_legacy = ctx.vertex_array(legacy, [(vbo, "3f 2f 1f 3f 1f 56x", "pos","uv","shade","bary","selected")])
    vao_pbr = ctx.vertex_array(pbr, [(vbo, "3f 2f 1f 3f 1f 3f 3f 3f 1f 4f", "pos","uv","shade","bary","selected","normal","tangent","bitangent","material_enabled","uv_bounds")])
    fbo = ctx.simple_framebuffer((SIZE,SIZE), components=4, dtype="f1")
    textures = [ctx.texture((SIZE, SIZE), 4) for _ in range(3)]
    for unit, tex in enumerate(textures):
        tex.filter = (moderngl.NEAREST, moderngl.NEAREST)
        tex.repeat_x = tex.repeat_y = False
        tex.use(location=unit)
    base, normal, spec = textures

    def write(tex, rgba):
        tex.write(bytes(rgba) * (SIZE * SIZE))

    def defaults():
        write(base, (100,70,40,255))
        write(normal, (128,128,255,255))
        write(spec, (100,10,0,255))
        vbo.write(vertices())
        for program in (legacy,pbr):
            program["tex"].value=0
            program["wire"].value=0
            program["alpha_pass"].value=0
        for key,value in {
            "normal_map":1,"specular_map":2,"has_normal":1,"has_specular":1,
            "light_direction":(0.0,0.0,1.0),"light_intensity":0.0,"ambient":0.0,
            "environment_mode":0,"environment_strength":0.0,"wetness":0.0,
            "scattering_strength":0.0,"parallax_scale":0.0,"parallax_steps":16,
        }.items():
            pbr[key].value=value

    def draw(vao=vao_pbr):
        fbo.use()
        fbo.clear(0,0,0,0)
        vao.render(moderngl.TRIANGLES, vertices=3)
        error = ctx.error
        assert error == "GL_NO_ERROR", error
        return fbo.read(components=4, alignment=1)

    def pixel(data,x=SIZE//2,y=SIZE//2):
        i=(y*SIZE+x)*4
        return tuple(data[i:i+4])

    def near(a,b,tolerance=2):
        assert all(abs(x-y)<=tolerance for x,y in zip(a,b)), (a,b)

    try:
        defaults()
        near(pixel(draw(vao_legacy)),(100,70,40,255))
        pbr["has_normal"].value=0
        pbr["has_specular"].value=0
        near(pixel(draw()),(100,70,40,255))
        defaults()
        vbo.write(vertices(enabled=0))
        near(pixel(draw()),(100,70,40,255))
        defaults()
        near(pixel(draw()),(0,0,0,255))
        # Same allocation, in-place raw RGBA update. A=254 enables full emission.
        write(spec,(100,10,0,254))
        near(pixel(draw()),(100,70,40,255))
        assert spec.read()[:4] == bytes((100,10,0,254))
        write(spec,(100,10,0,255))
        pbr["ambient"].value=0.5
        bright=pixel(draw())
        write(normal,(128,128,0,0))
        near(pixel(draw()),(0,0,0,255))
        assert bright[0]>0 and normal.read()[:4]==bytes((128,128,0,0))
        # PBR alpha/coverage is determined by the original premultiplied albedo.
        defaults()
        write(base,(0,0,0,0))
        write(spec,(100,10,0,254))
        near(pixel(draw()),(0,0,0,0))
        write(base,(50,35,20,128))
        pbr["alpha_pass"].value=1
        near(pixel(draw()),(0,0,0,0))
        pbr["alpha_pass"].value=2
        near(pixel(draw()),(50,35,20,128))
        # Metal needs an environment response even with no direct or ambient light.
        defaults()
        write(spec,(180,230,0,255))
        dark=pixel(draw())
        pbr["environment_strength"].value=1.0
        pbr["environment_mode"].value=2
        assert pixel(draw())[0]>dark[0]
        # Height preview changes sample coordinates but not silhouette.
        defaults()
        base.write(bytes(c for y in range(SIZE) for x in range(SIZE) for c in (x*12,70,40,255)))
        write(normal,(128,128,255,0))
        write(spec,(100,10,0,254))
        vbo.write(vertices(tilted=True))
        before=draw()
        for steps in (8,16,24):
            pbr["parallax_steps"].value=steps
            pbr["parallax_scale"].value=0.08
            after=draw()
            assert before[3::4]==after[3::4]
            assert any(a!=b for a,b in zip(before,after)), "POM did not shift opaque samples"
        # Diagnostic software-render timing, not a hardware FPS benchmark.
        start=time.perf_counter()
        for _ in range(30):
            vao_pbr.render(moderngl.TRIANGLES,vertices=3)
        ctx.finish()
        print(f"30 small software draws: {(time.perf_counter()-start)*1000:.2f} ms (diagnostic only)")
        print("PBR GL smoke passed: programs, fallback, raw update, AO, emission, alpha, reflection, POM")
    finally:
        for resource in (vao_legacy,vao_pbr,vbo,*textures,fbo,legacy,pbr):
            resource.release()
        ctx.release()


if __name__ == "__main__":
    main()
