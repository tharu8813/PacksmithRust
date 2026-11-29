//! Generate a standard Win32 .res directly, with no extra build dependency.
//! MSVC's linker accepts .res files; other platforms use the shared window icon.
#[path="src/brand_icon.rs"] mod brand_icon;
use std::{env,fs,path::PathBuf};
fn u16le(b:&mut Vec<u8>,n:u16){b.extend(n.to_le_bytes());}
fn u32le(b:&mut Vec<u8>,n:u32){b.extend(n.to_le_bytes());}
fn wide(b:&mut Vec<u8>,s:&str){for c in s.encode_utf16(){u16le(b,c);}u16le(b,0);}
fn align(b:&mut Vec<u8>){while b.len()%4!=0{b.push(0);}}
fn patch16(b:&mut [u8],offset:usize,value:usize){b[offset..offset+2].copy_from_slice(&u16::try_from(value).expect("version block length").to_le_bytes());}
// Version resource blocks: length, value length, type, UTF-16 key, padding.
fn block(key:&str,kind:u16,value_len:u16,value:&[u8],children:&[Vec<u8>])->Vec<u8>{
    let mut b=vec![0,0];u16le(&mut b,value_len);u16le(&mut b,kind);wide(&mut b,key);align(&mut b);
    b.extend_from_slice(value);
    for child in children{align(&mut b);b.extend_from_slice(child);}
    let len=b.len();patch16(&mut b,0,len);b
}
fn string(key:&str,value:&str)->Vec<u8>{
    let mut v=Vec::new();wide(&mut v,value);block(key,1,(v.len()/2)as u16,&v,&[])
}
fn version_resource(version:&str,parts:[u16;4])->Vec<u8>{
    let hi=(parts[0]as u32)<<16|parts[1]as u32;
    let lo=(parts[2]as u32)<<16|parts[3]as u32;
    let mut fixed=Vec::new();
    // VS_FIXEDFILEINFO, Windows NT application, no claimed signature.
    for n in [0xFEEF04BD,0x00010000,hi,lo,hi,lo,0x3f,0,0x00040004,1,0,0,0]{u32le(&mut fixed,n);}
    let file_version=format!("{}.{}.{}.{}",parts[0],parts[1],parts[2],parts[3]);
    let strings=[
        string("FileDescription","Packsmith Studio"),
        string("ProductName","Packsmith Studio"),
        string("FileVersion",&file_version),
        string("ProductVersion",version),
        string("InternalName","packsmith-studio"),
        string("OriginalFilename","packsmith-studio.exe"),
        string("Comments","Minecraft Java Edition resource pack editor"),
    ];
    let table=block("040904B0",1,0,&[],&strings);
    let strings=block("StringFileInfo",1,0,&[],&[table]);
    let mut translation=Vec::new();u16le(&mut translation,0x0409);u16le(&mut translation,1200);
    let var=block("Translation",0,4,&translation,&[]);
    let vars=block("VarFileInfo",1,0,&[],&[var]);
    block("VS_VERSION_INFO",0,fixed.len()as u16,&fixed,&[strings,vars])
}
fn resource(out:&mut Vec<u8>,ty:u16,id:u16,lang:u16,flags:u16,data:&[u8]){
    align(out);u32le(out,data.len()as u32);u32le(out,32);
    u16le(out,0xffff);u16le(out,ty);u16le(out,0xffff);u16le(out,id);
    u32le(out,0);u16le(out,flags);u16le(out,lang);u32le(out,0);u32le(out,0);
    out.extend_from_slice(data);align(out);
}
// RT_ICON image: BITMAPINFOHEADER, bottom-up BGRA pixels, 1-bit AND mask.
fn icon_dib(size:u32)->Vec<u8>{
    let rgba=brand_icon::rgba(size);let stride=size.div_ceil(32)*4;
    let mut b=Vec::new();
    for n in [40,size,size*2]{u32le(&mut b,n);}
    u16le(&mut b,1);u16le(&mut b,32);
    for n in [0,size*size*4,0,0,0,0]{u32le(&mut b,n);}
    for y in (0..size).rev(){for x in 0..size{
        let i=((y*size+x)*4)as usize;b.extend([rgba[i+2],rgba[i+1],rgba[i],rgba[i+3]]);
    }}
    for y in (0..size).rev(){
        let mut row=vec![0u8;stride as usize];
        for x in 0..size{if rgba[((y*size+x)*4+3)as usize]==0{row[(x/8)as usize]|=0x80>>(x%8);}}
        b.extend(row);
    }
    b
}
fn main(){
    println!("cargo:rerun-if-changed=build.rs");println!("cargo:rerun-if-changed=src/brand_icon.rs");println!("cargo:rerun-if-changed=Cargo.toml");
    if env::var("CARGO_CFG_TARGET_OS").as_deref()!=Ok("windows")||env::var("CARGO_CFG_TARGET_ENV").as_deref()!=Ok("msvc"){return;}
    let version=env::var("CARGO_PKG_VERSION").unwrap();
    let part=|name:&str|env::var(name).unwrap().parse::<u16>().expect("Windows version components must fit u16");
    let parts=[part("CARGO_PKG_VERSION_MAJOR"),part("CARGO_PKG_VERSION_MINOR"),part("CARGO_PKG_VERSION_PATCH"),0];
    let mut out=Vec::new();resource(&mut out,0,0,0,0,&[]);
    resource(&mut out,16,1,0x0409,0x30,&version_resource(&version,parts));
    let sizes=[16u32,32,48,64,128];let mut group=Vec::new();u16le(&mut group,0);u16le(&mut group,1);u16le(&mut group,sizes.len()as u16);
    for (i,size) in sizes.into_iter().enumerate(){
        let id=(i+1)as u16;let data=icon_dib(size);
        resource(&mut out,3,id,0x0409,0x30,&data);
        group.extend([size as u8,size as u8,0,0]);u16le(&mut group,1);u16le(&mut group,32);u32le(&mut group,data.len()as u32);u16le(&mut group,id);
    }
    resource(&mut out,14,1,0x0409,0x30,&group);
    let path=PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("packsmith.res");fs::write(&path,out).expect("write Windows resources");
    println!("cargo:rustc-link-arg-bin=packsmith-studio={}",path.display());
}
