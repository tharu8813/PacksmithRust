//! Shared procedural Packsmith icon for native window and Windows resources.
//! Original, deterministic geometry; no external assets.
fn inside(x:f32,y:f32,poly:&[(f32,f32)])->bool{
    let mut positive=false;let mut negative=false;
    for i in 0..poly.len(){
        let (ax,ay)=poly[i];let (bx,by)=poly[(i+1)%poly.len()];
        let c=(bx-ax)*(y-ay)-(by-ay)*(x-ax);
        positive|=c>0.0;negative|=c<0.0;
    }
    !(positive&&negative)
}
fn color(x:f32,y:f32)->[u8;4]{
    // Rounded slate tile, then three isometric cube faces.
    let dx=(x-50.).abs().max(33.)-33.;
    let dy=(y-50.).abs().max(33.)-33.;
    if dx*dx+dy*dy>14.*14.{return [0,0,0,0];}
    if inside(x,y,&[(50.,16.),(79.,33.),(50.,50.),(21.,33.)]){return [130,239,202,255];}
    if inside(x,y,&[(21.,36.),(48.,52.),(48.,83.),(21.,67.)]){return [46,161,137,255];}
    if inside(x,y,&[(52.,52.),(79.,36.),(79.,67.),(52.,83.)]){return [28,108,119,255];}
    [23,32,44,255]
}
pub fn rgba(size:u32)->Vec<u8>{
    let mut out=Vec::with_capacity((size*size*4)as usize);
    for y in 0..size{for x in 0..size{
        let mut sum=[0u32;4];
        for sy in 0..4{for sx in 0..4{
            let c=color((x as f32+(sx as f32+0.5)/4.)*100./size as f32,(y as f32+(sy as f32+0.5)/4.)*100./size as f32);
            for i in 0..3{sum[i]+=c[i]as u32*c[3]as u32;}sum[3]+=c[3]as u32;
        }}
        if sum[3]==0{out.extend([0,0,0,0]);}
        else{out.extend([(sum[0]/sum[3])as u8,(sum[1]/sum[3])as u8,(sum[2]/sum[3])as u8,(sum[3]/16)as u8]);}
    }}
    out
}
#[cfg(test)]
mod tests{
    #[test]fn icon_has_transparency_and_cube(){
        for size in [16,32,48,64,128]{
            let b=super::rgba(size);
            assert_eq!(b.len(),(size*size*4)as usize);
            assert_eq!(b[3],0);
            assert!(b.chunks_exact(4).any(|c|c==[130,239,202,255]));
            assert!(b.chunks_exact(4).any(|c|c==[28,108,119,255]));
        }
    }
}
