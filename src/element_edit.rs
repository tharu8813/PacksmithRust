//! Transactional editing of locally defined cuboid elements.
use anyhow::{bail,Result};
use serde_json::{Value,json};
const MIN:f64=-16.;
const MAX:f64=32.;
fn vec3(v:&Value)->Option<[f64;3]>{
    let a=v.as_array()?;if a.len()!=3{return None;}
    let p=[a[0].as_f64()?,a[1].as_f64()?,a[2].as_f64()?];
    p.iter().all(|x|x.is_finite()).then_some(p)
}
pub fn editable<'a>(root:&'a Value,resolved:&[Value])->Option<&'a [Value]>{
    let local=root.get("elements")?.as_array()?;
    (local.as_slice()==resolved).then_some(local.as_slice())
}
#[derive(Clone,Debug)]
pub struct Command{pub index:usize,pub expected:Value,pub replacement:Value}
pub const ANGLES:[f64;5]=[-45.,-22.5,0.,22.5,45.];
#[derive(Clone,Debug,PartialEq)]
pub struct RotationDraft{pub axis:usize,pub angle:f64,pub origin:[f64;3],pub rescale:bool}
impl RotationDraft{
    fn parse(value:&Value,start:[f64;3])->Result<Self>{
        let axis=match value["axis"].as_str(){Some("x")=>0,Some("y")=>1,Some("z")=>2,_=>bail!("Invalid rotation axis")};
        let angle=value["angle"].as_f64().filter(|a|ANGLES.contains(a)).ok_or_else(||anyhow::anyhow!("Unsupported rotation angle"))?;
        let origin=vec3(&value["origin"]).ok_or_else(||anyhow::anyhow!("Invalid rotation origin"))?;
        let rescale=match value.get("rescale"){None=>false,Some(v)=>v.as_bool().ok_or_else(||anyhow::anyhow!("Invalid rescale"))?};
        Ok(Self{axis,angle,origin:std::array::from_fn(|i|origin[i]-start[i]),rescale})
    }
}
#[derive(Clone,Debug)]
pub struct Draft{
    pub index:usize,pub expected:Value,pub position:[f64;3],pub size:[f64;3],
    pub rotation:Option<RotationDraft>,
    initial_rotation:Option<RotationDraft>,
    start:[f64;3],end:[f64;3],
}
impl Draft{
    pub fn new(index:usize,element:&Value)->Result<Self>{
        let Some(start)=vec3(&element["from"])else{bail!("Invalid from");};
        let Some(end)=vec3(&element["to"])else{bail!("Invalid to");};
        if (0..3).any(|i|start[i]>end[i]){bail!("Reversed element bounds");}
        let rotation=element.get("rotation").map(|v|RotationDraft::parse(v,start)).transpose()?;
        Ok(Self{index,expected:element.clone(),position:start,size:std::array::from_fn(|i|end[i]-start[i]),initial_rotation:rotation.clone(),rotation,start,end})
    }
    pub fn offset(&self)->[f64;3]{std::array::from_fn(|i|self.position[i]-self.start[i])}
    pub fn enable_rotation(&mut self){if self.rotation.is_none(){self.rotation=Some(RotationDraft{axis:1,angle:0.,origin:self.size.map(|x|x/2.),rescale:false});}}
    pub fn command(&self)->Result<Command>{
        let to:[f64;3]=std::array::from_fn(|i|self.position[i]+self.size[i]);
        if (0..3).any(|i|!self.size[i].is_finite()||self.size[i]<0.||!(MIN..=MAX).contains(&self.position[i])||!(MIN..=MAX).contains(&to[i])){
            bail!("Coordinates must be -16..32 and size nonnegative");
        }
        let mut replacement=self.expected.clone();
        if self.position!=self.start{replacement["from"]=json!(self.position);}
        if to!=self.end{replacement["to"]=json!(to);}
        if self.rotation!=self.initial_rotation||self.offset()!=[0.;3]{
            match &self.rotation{
                None=>{if let Some(o)=replacement.as_object_mut(){o.remove("rotation");}},
                Some(r)=>{
                    if r.axis>=3||!ANGLES.contains(&r.angle){bail!("Unsupported rotation");}
                    let origin:[f64;3]=std::array::from_fn(|i|self.position[i]+r.origin[i]);
                    if !origin.iter().all(|x|x.is_finite()&&x.abs()<=1_000_000.){bail!("Invalid rotation origin");}
                    let mut value=self.expected.get("rotation").cloned().unwrap_or_else(||json!({}));
                    // Preserve original representation and unrecognized fields where unchanged.
                    if self.initial_rotation.as_ref().is_none_or(|old|old.axis!=r.axis){value["axis"]=json!(["x","y","z"][r.axis]);}
                    if self.initial_rotation.as_ref().is_none_or(|old|old.angle!=r.angle){value["angle"]=json!(r.angle);}
                    if self.initial_rotation.as_ref().is_none_or(|old|old.origin!=r.origin)||self.offset()!=[0.;3]{value["origin"]=json!(origin);}
                    if self.initial_rotation.as_ref().is_none_or(|old|old.rescale!=r.rescale){value["rescale"]=json!(r.rescale);}
                    replacement["rotation"]=value;
                }
            }
        }
        Ok(Command{index:self.index,expected:self.expected.clone(),replacement})
    }
}
pub fn apply(root:&mut Value,command:&Command)->Result<bool>{
    let Some(element)=root.get_mut("elements").and_then(Value::as_array_mut).and_then(|a|a.get_mut(command.index))else{bail!("Element is no longer locally defined");};
    if *element!=command.expected{bail!("Element changed; select it again");}
    if *element==command.replacement{return Ok(false);}
    *element=command.replacement.clone();Ok(true)
}
pub fn axis_delta(delta:[f32;2],projected:[f32;2],scale:f32)->Option<f64>{
    let len2=projected[0]*projected[0]+projected[1]*projected[1];
    if len2<0.04||!scale.is_finite()||scale<=0.{return None;}
    let amount=(delta[0]*projected[0]+delta[1]*projected[1])/(scale*len2)*16.;
    amount.is_finite().then_some(amount as f64)
}
/// Screen-space hit test against the outer portion of each projected handle.
/// Excluding the shared center prevents accidental selection of the wrong axis.
pub fn hit_axis(point:[f32;2],origin:[f32;2],tips:[[f32;2];3])->Option<usize>{
    let mut best:Option<(f32,usize)>=None;
    for (i,tip) in tips.iter().enumerate(){
        let d=[tip[0]-origin[0],tip[1]-origin[1]];
        let len2=d[0]*d[0]+d[1]*d[1];
        if len2<81.{continue;}
        let w=[point[0]-origin[0],point[1]-origin[1]];
        let t=((w[0]*d[0]+w[1]*d[1])/len2).clamp(0.3,1.);
        if w[0]*w[0]+w[1]*w[1]<64.{continue;}
        let dist=(w[0]-t*d[0]).powi(2)+(w[1]-t*d[1]).powi(2);
        if dist<=49.&&best.is_none_or(|(old,_)|dist<old){best=Some((dist,i));}
    }
    best.map(|(_,i)|i)
}
/// Resize the positive bound, keeping from and the existing pivot fixed.
pub fn resize_axis(draft:&mut Draft,axis:usize,delta:f64){
    if axis>=3||!delta.is_finite(){return;}
    let max=MAX-draft.position[axis];
    if max.is_finite()&&max>=0.&&draft.position[axis]>=MIN&&draft.size[axis].is_finite(){
        draft.size[axis]=(draft.size[axis]+delta).clamp(0.,max);
    }
}
/// Recover angle on an orthographically projected unit circle.
/// Reject edge-on circles (small determinant) rather than amplify pointer noise.
pub fn ring_angle(point:[f32;2],origin:[f32;2],u:[f32;2],v:[f32;2])->Option<f64>{
    let det=u[0]*v[1]-u[1]*v[0];
    if !det.is_finite()||det.abs()<0.12{return None;}
    let w=[point[0]-origin[0],point[1]-origin[1]];
    let x=(w[0]*v[1]-w[1]*v[0])/det;
    let y=(u[0]*w[1]-u[1]*w[0])/det;
    if !x.is_finite()||!y.is_finite()||x*x+y*y<0.01{return None;}
    Some((y as f64).atan2(x as f64))
}
pub fn ring_hit(point:[f32;2],origin:[f32;2],u:[f32;2],v:[f32;2],radius:f32)->Option<f64>{
    let angle=ring_angle(point,origin,u,v)?;
    let (s,c)=angle.sin_cos();
    let target=[origin[0]+radius*(u[0]*c as f32+v[0]*s as f32),origin[1]+radius*(u[1]*c as f32+v[1]*s as f32)];
    let distance=(point[0]-target[0]).powi(2)+(point[1]-target[1]).powi(2);
    (distance<=64.).then_some(angle)
}
pub fn angle_delta(previous:f64,next:f64)->f64{
    (next-previous+std::f64::consts::PI).rem_euclid(std::f64::consts::TAU)-std::f64::consts::PI
}
pub fn snap_angle(angle:f64)->f64{
    if !angle.is_finite(){return 0.;}
    (angle/22.5).round().clamp(-2.,2.)*22.5
}
#[cfg(test)]
mod tests{
    use super::*;
    fn fixture()->Value{json!({"from":[0,0,0],"to":[16,16,16],"rotation":{"origin":[8,8,8],"axis":"y","angle":22.5},"faces":{"north":{"texture":"#all"}},"custom":true})}
    #[test]fn translation_moves_bounds_and_origin_but_keeps_faces(){
        let e=fixture();let mut d=Draft::new(0,&e).unwrap();d.position=[2.,-1.,3.];
        let c=d.command().unwrap();assert_eq!(vec3(&c.replacement["from"]),Some([2.,-1.,3.]));
        assert_eq!(vec3(&c.replacement["to"]),Some([18.,15.,19.]));
        assert_eq!(vec3(&c.replacement["rotation"]["origin"]),Some([10.,7.,11.]));
        assert_eq!(c.replacement["faces"],e["faces"]);assert_eq!(c.replacement["custom"],true);
    }
    #[test]fn resize_anchors_from_and_preserves_origin(){
        let e=fixture();let mut d=Draft::new(0,&e).unwrap();d.size=[8.,16.,0.];
        let c=d.command().unwrap();assert_eq!(vec3(&c.replacement["to"]),Some([8.,16.,0.]));
        assert_eq!(c.replacement["from"],e["from"]);assert_eq!(c.replacement["rotation"],e["rotation"]);
    }
    #[test]fn invalid_ranges_are_rejected(){
        let mut d=Draft::new(0,&fixture()).unwrap();d.size[0]=-1.;assert!(d.command().is_err());
        d.size[0]=16.;d.position[0]=20.;assert!(d.command().is_err());
        d.position[0]=f64::NAN;assert!(d.command().is_err());
    }
    #[test]fn stale_or_inherited_is_not_mutated(){
        let e=fixture();let mut d=Draft::new(0,&e).unwrap();d.position[0]=2.;let c=d.command().unwrap();
        let mut inherited=json!({"parent":"block/cube"});assert!(editable(&inherited,&[e.clone()]).is_none());assert!(apply(&mut inherited,&c).is_err());
        let mut root=json!({"elements":[e.clone()]});assert!(editable(&root,&[e.clone()]).is_some());
        assert!(apply(&mut root,&c).unwrap());assert!(apply(&mut root,&c).is_err());
    }
    #[test]fn unchanged_preserves_original_json_and_axis_projection(){
        let e=fixture();assert_eq!(Draft::new(0,&e).unwrap().command().unwrap().replacement,e);
        assert_eq!(axis_delta([10.,0.],[1.,0.],160.),Some(1.));
        assert!(axis_delta([10.,0.],[0.,0.],160.).is_none());
    }

    #[test]fn rotation_creation_preservation_and_removal(){
        let mut d=Draft::new(0,&json!({"from":[0,0,0],"to":[16,8,4],"faces":{}})).unwrap();
        d.enable_rotation();let r=d.rotation.as_mut().unwrap();r.axis=2;r.angle=-45.;r.rescale=true;
        let c=d.command().unwrap();assert_eq!(c.replacement["rotation"]["axis"],"z");
        assert_eq!(vec3(&c.replacement["rotation"]["origin"]),Some([8.,4.,2.]));
        let mut e=fixture();e["rotation"]["extra"]=json!("keep");
        let mut d=Draft::new(0,&e).unwrap();d.rotation.as_mut().unwrap().angle=45.;
        assert_eq!(d.command().unwrap().replacement["rotation"]["extra"],"keep");
        d.rotation=None;assert!(d.command().unwrap().replacement.get("rotation").is_none());
    }
    #[test]fn rotation_rejects_invalid_angle_and_origin(){
        let mut d=Draft::new(0,&fixture()).unwrap();d.rotation.as_mut().unwrap().angle=15.;
        assert!(d.command().is_err());d.rotation.as_mut().unwrap().angle=0.;d.rotation.as_mut().unwrap().origin[1]=f64::NAN;
        assert!(d.command().is_err());
    }
    #[test]fn handles_ignore_center_and_end_on_axis(){
        let tips=[[45.,0.],[0.,45.],[1.,1.]];
        assert_eq!(hit_axis([40.,2.],[0.,0.],tips),Some(0));
        assert_eq!(hit_axis([1.,42.],[0.,0.],tips),Some(1));
        assert_eq!(hit_axis([0.,0.],[0.,0.],tips),None);
        assert_eq!(hit_axis([-20.,-20.],[0.,0.],tips),None);
    }

    #[test]fn resize_keeps_from_and_clamps_positive_bound(){
        let mut d=Draft::new(0,&fixture()).unwrap();let old=d.position;
        resize_axis(&mut d,0,100.);assert_eq!(d.size[0],32.);
        resize_axis(&mut d,1,-100.);assert_eq!(d.size[1],0.);
        assert_eq!(d.position,old);assert_eq!(d.command().unwrap().replacement["rotation"],fixture()["rotation"]);
    }
    #[test]fn projected_ring_hit_and_edge_on_rejection(){
        let u=[1.,0.];let v=[0.,0.5];let o=[10.,20.];
        let a=ring_hit([10.,46.],o,u,v,52.).unwrap();assert!((a-std::f64::consts::FRAC_PI_2).abs()<1e-6);
        assert!(ring_hit(o,o,u,v,52.).is_none());
        assert!(ring_hit([10.,46.],o,u,[1.,0.01],52.).is_none());
        assert!(ring_hit([10.,90.],o,u,v,52.).is_none());
    }
    #[test]fn ring_wrap_and_snap_are_bounded(){
        assert!((angle_delta(179f64.to_radians(),(-179f64).to_radians()).to_degrees()-2.).abs()<1e-8);
        assert_eq!(snap_angle(10.),0.);assert_eq!(snap_angle(-14.),-22.5);
        assert_eq!(snap_angle(100.),45.);assert_eq!(snap_angle(-100.),-45.);
    }
}
