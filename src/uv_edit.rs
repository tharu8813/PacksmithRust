//! Per-face UV draft; source JSON changes only on Apply.
use anyhow::{bail,Result};
use serde_json::{Value,json};
use eframe::egui::{self,Color32,Pos2,Rect,Vec2,Stroke,StrokeKind,TextureHandle};
use crate::{element_edit::{Command,valid_texture},mesh::{Direction,vector}};
pub const DIRECTIONS:[&str;6]=["down","up","north","south","west","east"];
#[derive(Clone,Copy,Debug)]
enum Drag{Move,Resize}
#[derive(Clone,Debug)]
pub struct Draft{
    pub index:usize,pub expected:Value,pub face:String,pub texture:String,
    pub explicit:bool,pub uv:[f32;4],pub default_uv:[f32;4],pub rotation:u64,
    initial_texture:String,initial_explicit:bool,initial_uv:[f32;4],initial_rotation:u64,
    drag:Option<Drag>,
}
impl Draft{
    pub fn new(index:usize,element:&Value,face:&str)->Result<Self>{
        let direction=Direction::parse(face).ok_or_else(||anyhow::anyhow!("Invalid face"))?;
        let f=element.get("faces").and_then(|v|v.get(face)).filter(|v|v.is_object()).ok_or_else(||anyhow::anyhow!("Missing face"))?;
        let a=vector::<3>(&element["from"]).ok_or_else(||anyhow::anyhow!("Invalid from"))?;
        let b=vector::<3>(&element["to"]).ok_or_else(||anyhow::anyhow!("Invalid to"))?;
        let default_uv=direction.default_uv(a,b);
        let explicit=f.get("uv").is_some();
        let uv=if explicit{vector::<4>(&f["uv"]).ok_or_else(||anyhow::anyhow!("Invalid UV"))?}else{default_uv};
        let texture=f["texture"].as_str().unwrap_or("").to_owned();
        let rotation=match f.get("rotation"){None=>0,Some(v)=>v.as_u64().filter(|r|[0,90,180,270].contains(r)).ok_or_else(||anyhow::anyhow!("Invalid UV rotation"))?};
        Ok(Self{index,expected:element.clone(),face:face.into(),initial_texture:texture.clone(),texture,explicit,uv,default_uv,rotation,initial_explicit:explicit,initial_uv:uv,initial_rotation:rotation,drag:None})
    }
    pub fn dirty(&self)->bool{self.texture!=self.initial_texture||self.explicit!=self.initial_explicit||self.rotation!=self.initial_rotation||(self.explicit&&self.uv!=self.initial_uv)}
    pub fn reset_drag(&mut self){self.drag=None;if self.explicit&&!self.initial_explicit{self.uv=self.default_uv;}}
    pub fn command(&self)->Result<Command>{
        if !valid_texture(&self.texture){bail!("Invalid texture ID or alias");}
        if ![0,90,180,270].contains(&self.rotation){bail!("Invalid UV rotation");}
        let changed_uv=self.explicit&&(!self.initial_explicit||self.uv!=self.initial_uv);
        if changed_uv&&!self.uv.iter().all(|x|x.is_finite()&&(0.0..=16.0).contains(x)){bail!("New UV coordinates must be 0..16");}
        let mut replacement=self.expected.clone();
        let f=replacement["faces"][self.face.as_str()].as_object_mut().ok_or_else(||anyhow::anyhow!("Invalid face"))?;
        if self.texture!=self.initial_texture{f.insert("texture".into(),json!(self.texture));}
        if self.rotation!=self.initial_rotation{
            if self.rotation==0{f.remove("rotation");}else{f.insert("rotation".into(),json!(self.rotation));}
        }
        if changed_uv{f.insert("uv".into(),json!(self.uv));}
        if !self.explicit&&self.initial_explicit{f.remove("uv");}
        Ok(Command{index:self.index,expected:self.expected.clone(),replacement})
    }
    pub fn canvas(&mut self,ui:&mut egui::Ui,texture:Option<&TextureHandle>){
        let side=ui.available_width().clamp(140.,240.);
        let (rect,response)=ui.allocate_exact_size(Vec2::splat(side),egui::Sense::click_and_drag());
        let scale=side/16.;
        let at=|u:f32,v:f32|rect.left_top()+Vec2::new(u*scale,v*scale);
        let painter=ui.painter_at(rect);
        for y in 0..8{for x in 0..8{
            painter.rect_filled(Rect::from_min_size(at(x as f32*2.,y as f32*2.),Vec2::splat(side/8.)),0.,if (x+y)%2==0{Color32::from_gray(75)}else{Color32::from_gray(115)});
        }}
        if let Some(tex)=texture{painter.image(tex.id(),rect,Rect::from_min_max(Pos2::ZERO,Pos2::new(1.,1.)),Color32::WHITE);}
        for i in 0..=16{
            let i=i as f32;
            let stroke=Stroke::new(0.5,Color32::from_white_alpha(65));
            painter.line_segment([at(i,0.),at(i,16.)],stroke);painter.line_segment([at(0.,i),at(16.,i)],stroke);
        }
        let raw=if self.explicit{self.uv}else{self.default_uv};
        let region=Rect::from_two_pos(at(raw[0],raw[1]),at(raw[2],raw[3]));
        let handle=region.right_bottom();
        let valid=self.uv.iter().all(|x|x.is_finite()&&(0.0..=16.0).contains(x));
        if self.explicit&&valid&&ui.is_enabled(){
            if response.is_pointer_button_down_on()&&ui.input(|i|i.pointer.button_pressed(egui::PointerButton::Primary)){
                self.drag=response.interact_pointer_pos().and_then(|pos|{
                    if pos.distance(handle)<=9.{Some(Drag::Resize)}else if region.contains(pos){Some(Drag::Move)}else{None}
                });
            }
            if response.dragged_by(egui::PointerButton::Primary){
                let delta=ui.input(|i|i.pointer.delta())/scale;
                match self.drag{
                    Some(Drag::Move)=>move_region(&mut self.uv,[delta.x,delta.y]),
                    Some(Drag::Resize)=>resize_region(&mut self.uv,[delta.x,delta.y]),
                    None=>{}
                }
                ui.ctx().request_repaint();
            }
        }else{self.drag=None;}
        if !ui.input(|i|i.pointer.button_down(egui::PointerButton::Primary)){self.drag=None;}
        let color=if self.explicit{Color32::from_rgb(255,199,76)}else{Color32::LIGHT_BLUE};
        let raw=if self.explicit{self.uv}else{self.default_uv};
        let region=Rect::from_two_pos(at(raw[0],raw[1]),at(raw[2],raw[3]));
        painter.rect_filled(region,0.,Color32::from_rgba_unmultiplied(255,199,76,36));
        painter.rect_stroke(region,0.,Stroke::new(2.,color),StrokeKind::Inside);
        if self.explicit{painter.rect_filled(Rect::from_center_size(region.right_bottom(),Vec2::splat(9.)),1.,color);}
        // Mark ordered endpoints so mirroring is visible.
        painter.circle_filled(at(raw[0],raw[1]),3.,Color32::LIGHT_GREEN);
        painter.circle_filled(at(raw[2],raw[3]),3.,Color32::LIGHT_RED);
    }
}
pub fn move_region(uv:&mut [f32;4],delta:[f32;2]){
    for i in 0..2{
        let lo=uv[i].min(uv[i+2]);let hi=uv[i].max(uv[i+2]);
        if !lo.is_finite()||!hi.is_finite()||lo<0.||hi>16.||!delta[i].is_finite(){continue;}
        let d=delta[i].clamp(-lo,16.-hi);uv[i]+=d;uv[i+2]+=d;
    }
}
pub fn resize_region(uv:&mut [f32;4],delta:[f32;2]){
    for i in 0..2{
        if !delta[i].is_finite(){continue;}
        let (lo,hi)=if uv[i]<=uv[i+2]{(i,i+2)}else{(i+2,i)};
        uv[hi]=(uv[hi]+delta[i]).clamp(uv[lo],16.);
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn fixture()->Value{json!({"from":[2,3,4],"to":[10,11,12],"faces":{"south":{"texture":"#all","tintindex":0,"custom":true},"north":{"texture":"#side"}},"custom":"keep"})}
    #[test]fn implicit_uv_is_preserved_and_default_matches_baker(){
        let e=fixture();let d=Draft::new(0,&e,"south").unwrap();
        assert_eq!(d.default_uv,[2.,5.,10.,13.]);assert_eq!(d.command().unwrap().replacement,e);
        let mut d=d;d.explicit=true;assert_eq!(d.command().unwrap().replacement["faces"]["south"]["uv"],json!([2.,5.,10.,13.]));
    }
    #[test]fn face_changes_preserve_other_fields_and_remove_override(){
        let mut d=Draft::new(0,&fixture(),"south").unwrap();d.explicit=true;d.uv=[12.,1.,2.,10.];d.rotation=90;d.texture="block/stone".into();
        let e=d.command().unwrap().replacement;assert_eq!(e["faces"]["south"]["custom"],true);assert_eq!(e["faces"]["north"],fixture()["faces"]["north"]);
        let mut d=Draft::new(0,&e,"south").unwrap();d.explicit=false;d.rotation=0;
        let e=d.command().unwrap().replacement;assert!(e["faces"]["south"].get("uv").is_none());assert!(e["faces"]["south"].get("rotation").is_none());
    }
    #[test]fn mirrored_move_and_resize_keep_order_and_bounds(){
        let mut uv=[12.,2.,4.,8.];move_region(&mut uv,[20.,-20.]);assert_eq!(uv,[16.,0.,8.,6.]);
        resize_region(&mut uv,[-20.,20.]);assert_eq!(uv,[8.,0.,8.,16.]);
    }
    #[test]fn invalid_uv_and_texture_rejected(){
        let mut d=Draft::new(0,&fixture(),"south").unwrap();d.explicit=true;d.uv[0]=-1.;assert!(d.command().is_err());
        d.uv=[0.,0.,16.,16.];d.texture="../bad".into();assert!(d.command().is_err());
    }
    #[test]fn existing_out_of_range_uv_not_rewritten_for_texture_only(){
        let mut e=fixture();e["faces"]["south"]["uv"]=json!([-2,0,18,16]);
        let mut d=Draft::new(0,&e,"south").unwrap();d.texture="#side".into();
        assert_eq!(d.command().unwrap().replacement["faces"]["south"]["uv"],e["faces"]["south"]["uv"]);
    }
}
