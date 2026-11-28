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
#[derive(Clone,Debug)]
pub struct Draft{
    pub index:usize,pub expected:Value,pub position:[f64;3],pub size:[f64;3],
    start:[f64;3],end:[f64;3],
}
impl Draft{
    pub fn new(index:usize,element:&Value)->Result<Self>{
        let Some(start)=vec3(&element["from"])else{bail!("Invalid from");};
        let Some(end)=vec3(&element["to"])else{bail!("Invalid to");};
        if (0..3).any(|i|start[i]>end[i]){bail!("Reversed element bounds");}
        Ok(Self{index,expected:element.clone(),position:start,size:std::array::from_fn(|i|end[i]-start[i]),start,end})
    }
    pub fn offset(&self)->[f64;3]{std::array::from_fn(|i|self.position[i]-self.start[i])}
    pub fn command(&self)->Result<Command>{
        let to:[f64;3]=std::array::from_fn(|i|self.position[i]+self.size[i]);
        if (0..3).any(|i|!self.size[i].is_finite()||self.size[i]<0.||!(MIN..=MAX).contains(&self.position[i])||!(MIN..=MAX).contains(&to[i])){
            bail!("Coordinates must be -16..32 and size nonnegative");
        }
        let mut replacement=self.expected.clone();
        if self.position!=self.start{replacement["from"]=json!(self.position);}
        if to!=self.end{replacement["to"]=json!(to);}
        let offset=self.offset();
        if offset!=[0.;3]{
            if let Some(rotation)=replacement.get_mut("rotation"){
                let Some(origin)=vec3(&rotation["origin"])else{bail!("Invalid rotation origin");};
                let next:[f64;3]=std::array::from_fn(|i|origin[i]+offset[i]);
                if !next.iter().all(|x|x.is_finite()){bail!("Invalid translated origin");}
                rotation["origin"]=json!(next);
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
}
