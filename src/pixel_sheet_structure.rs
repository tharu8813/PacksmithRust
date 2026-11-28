//! Structural sprite-sheet changes are planned without mutating either document.
use super::{Pixel,Stack};
use crate::animation::Animation;
use anyhow::{bail,Context,Result};
use eframe::egui::{self,Color32,Ui};
use image::RgbaImage;
use serde_json::{json,Value};
use std::{path::Path,sync::Arc};
const MAX_SLOTS:u32=4096;
const MAX_LAYER_PIXELS:u64=4*1024*1024;
const MAX_META:usize=1024*1024;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum Operation{Blank,Duplicate,Delete}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct Request{op:Operation,index:u32}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum Action{Edit(Request),Undo,Redo}
#[derive(Clone,Debug)]
struct Plan{slots:Vec<Option<u32>>,cols:u32,rows:u32,meta:Value}
fn layout(count:u32,w:u32,h:u32,preferred:u32)->Result<(u32,u32)>{
    (1..=count).filter(|c|count%c==0&&w.checked_mul(*c).is_some_and(|n|n<=4096)&&h.checked_mul(count/c).is_some_and(|n|n<=4096))
        .min_by_key(|c|(c.abs_diff(preferred),*c))
        .map(|c|(c,count/c)).context("No rectangular frame grid fits 4096 × 4096")
}
fn plan(root:&Value,a:&Animation,request:Request)->Result<Plan>{
    if serde_json::to_vec(root)?.len()>MAX_META{bail!("Metadata exceeds 1 MiB");}
    let count=a.columns*a.rows;
    if request.index>=count{bail!("Invalid frame index");}
    let mut slots=(0..count).map(Some).collect::<Vec<_>>();
    let insert=request.index+1;
    match request.op{
        Operation::Blank|Operation::Duplicate=>{
            if count>=MAX_SLOTS{bail!("Frame slot limit reached");}
            slots.insert(insert as usize,if request.op==Operation::Duplicate{Some(request.index)}else{None});
        },
        Operation::Delete=>{if count<=1{bail!("Cannot remove the last slot");}slots.remove(request.index as usize);}
    }
    let (cols,rows)=layout(slots.len()as u32,a.width,a.height,a.columns)?;
    let mut root=root.clone();
    let frames=root["animation"].get("frames").and_then(Value::as_array).filter(|v|!v.is_empty()).cloned()
        .unwrap_or_else(||a.frames.iter().map(|f|json!(f.index)).collect());
    let mut remapped=Vec::with_capacity(frames.len()+1);
    for(mut value,frame)in frames.into_iter().zip(&a.frames){
        let old=frame.index;
        let new=match request.op{
            Operation::Delete if old==request.index=>continue,
            Operation::Delete if old>request.index=>old-1,
            Operation::Blank|Operation::Duplicate if old>=insert=>old+1,
            _=>old
        };
        if value.is_object(){value["index"]=json!(new);}else{value=json!(new);}
        remapped.push(value);
    }
    if request.op!=Operation::Delete{remapped.push(json!(insert));}
    if remapped.is_empty(){bail!("Deleting this slot would remove every playback entry");}
    if remapped.len()>MAX_SLOTS as usize{bail!("Playback entry limit reached");}
    root["animation"]["width"]=json!(a.width);root["animation"]["height"]=json!(a.height);
    root["animation"]["frames"]=Value::Array(remapped);
    if serde_json::to_vec(&root)?.len()>MAX_META{bail!("Metadata exceeds 1 MiB");}
    Animation::parse(&root,a.width*cols,a.height*rows)?.context("Missing animation")?;
    Ok(Plan{slots,cols,rows,meta:root})
}
fn budget(stack:&Stack,a:&Animation,plan:&Plan)->bool{
    let(w,h)=(a.width*plan.cols,a.height*plan.rows);
    let n=stack.layers.len();
    !stack.layers.iter().any(|l|l.locked)&&Stack::allowed(w,h,n)&&
        (stack.dims().0 as u64*stack.dims().1 as u64).max(w as u64*h as u64)*n as u64<=MAX_LAYER_PIXELS
}
fn rebuild(im:&RgbaImage,a:&Animation,plan:&Plan)->RgbaImage{
    let mut out=RgbaImage::new(a.width*plan.cols,a.height*plan.rows);
    for (new,old) in plan.slots.iter().enumerate(){
        let Some(old)=*old else{continue;};
        let new=new as u32;
        let(sx,sy)=(old%a.columns*a.width,old/a.columns*a.height);
        let(dx,dy)=(new%plan.cols*a.width,new/plan.cols*a.height);
        for y in 0..a.height{for x in 0..a.width{out.put_pixel(dx+x,dy+y,*im.get_pixel(sx+x,sy+y));}}
    }
    out
}
const HISTORY_STEPS:usize=8;
const HISTORY_BYTES:usize=64*1024*1024;
#[derive(Clone)]
struct State{stack:Stack,meta:Arc<Value>,bytes:usize}
impl State{
    fn capture(stack:&Stack,root:&Value)->Result<Self>{
        let size=serde_json::to_vec(root)?.len();
        if size>MAX_META{bail!("Metadata exceeds 1 MiB");}
        Ok(Self{stack:stack.clone(),meta:Arc::new(root.clone()),bytes:stack.bytes()+size})
    }
    fn matches(&self,stack:&Stack,root:&Value)->bool{
        // Cheap conservative identity check: edits use copy-on-write.
        // Active-layer selection is not a content change.
        self.meta.as_ref()==root&&self.stack.layers.len()==stack.layers.len()&&
            self.stack.layers.iter().zip(&stack.layers).all(|(a,b)|
                a.name==b.name&&a.visible==b.visible&&a.locked==b.locked&&a.opacity==b.opacity&&Arc::ptr_eq(&a.pixels,&b.pixels))
    }
}
#[derive(Clone,Default)]
pub(super) struct History{past:Vec<State>,future:Vec<State>,expected:Option<State>}
impl History{
    fn matches(&self,stack:&Stack,root:&Value)->bool{self.expected.as_ref().is_some_and(|s|s.matches(stack,root))}
    fn bytes(&self)->usize{
        self.past.iter().chain(&self.future).map(|s|s.bytes).sum::<usize>()+self.expected.as_ref().map_or(0,|s|s.bytes)
    }
    fn trim(&mut self){
        while self.past.len()+self.future.len()>HISTORY_STEPS||self.bytes()>HISTORY_BYTES{
            if !self.past.is_empty(){self.past.remove(0);}
            else if !self.future.is_empty(){self.future.remove(0);}
            else{break;}
        }
    }
    fn record(&mut self,old:State,new:State){
        self.past.push(old);self.future.clear();self.expected=Some(new);self.trim();
    }
    fn step(&mut self,current:State,redo:bool)->Result<State>{
        let target=if redo{self.future.pop()}else{self.past.pop()}.context("No structural history entry")?;
        if redo{self.past.push(current);}else{self.future.push(current);}
        self.expected=Some(target.clone());self.trim();Ok(target)
    }
}
#[derive(Clone)]
struct Control{index:u32,op:Operation,confirm:bool}
impl Default for Control{fn default()->Self{Self{index:0,op:Operation::Blank,confirm:false}}}
impl Pixel{
    pub(crate) fn structural_draft(&self,root:&Value,request:Request)->Result<(Pixel,Value)>{
        let a=Animation::parse(root,self.image.width(),self.image.height())?.context("Missing animation section")?;
        let plan=plan(root,&a,request)?;
        if !budget(&self.stack,&a,&plan){bail!("Locked layer or structural edit exceeds pixel budget");}
        let mut stack=self.stack.clone();
        for l in &mut stack.layers{l.pixels=Arc::new(rebuild(&l.pixels,&a,&plan));}
        Ok((self.from_structural_stack(stack),plan.meta))
    }
    fn from_structural_stack(&self,mut stack:Stack)->Pixel{
        stack.revision=0;
        let mut draft=Pixel::new(stack.composite());draft.stack=stack;
        draft.tool=self.tool;draft.color=self.color;draft.zoom=self.zoom;draft.brush=self.brush;draft.grid=self.grid;draft.outline_width=self.outline_width;
        draft
    }
    pub(crate) fn structural_history_draft(&self,root:&Value,action:Action)->Result<(Pixel,Value)>{
        let valid=self.structural_history.matches(&self.stack,root);
        let mut history=if valid{self.structural_history.clone()}else{History::default()};
        let current=State::capture(&self.stack,root)?;
        let(mut draft,meta)=match action{
            Action::Edit(request)=>{
                let(draft,meta)=self.structural_draft(root,request)?;
                history.record(current,State::capture(&draft.stack,&meta)?);
                (draft,meta)
            },
            Action::Undo|Action::Redo=>{
                if !valid||self.stack.layers.iter().any(|l|l.locked){bail!("Structural history no longer matches the current pair");}
                let target=history.step(current,action==Action::Redo)?;
                let(w,h)=target.stack.dims();
                Animation::parse(target.meta.as_ref(),w,h)?.context("Missing animation")?;
                (self.from_structural_stack(target.stack),target.meta.as_ref().clone())
            }
        };
        draft.structural_history=history;Ok((draft,meta))
    }
    pub(crate) fn structural_ui(&self,ui:&mut Ui,project:&Path,name:&str,root:Option<&Value>,clean:bool)->Option<Action>{
        let mut result=None;
        egui::CollapsingHeader::new("프레임 슬롯 추가 / 삭제").default_open(false).show(ui,|ui|{
            let Some(root)=root else{ui.weak(".mcmeta 탭을 먼저 여세요.");return;};
            let a=match Animation::parse(root,self.image.width(),self.image.height()){
                Ok(Some(a))=>a,Ok(None)=>{ui.weak("animation 설정이 없습니다.");return;},Err(e)=>{ui.colored_label(Color32::YELLOW,e.to_string());return;}
            };
            let id=ui.id().with((project,name,"structural-sheet"));
            let mut state=ui.data_mut(|d|d.get_temp::<Control>(id)).unwrap_or_default();
            let count=a.columns*a.rows;
            state.index=state.index.min(count-1);
            let prev=(state.index,state.op);
            ui.horizontal_wrapped(|ui|{
                ui.label("기준 슬롯");ui.add(egui::DragValue::new(&mut state.index).range(0..=count-1));
                for(op,label)in[(Operation::Blank,"뒤에 빈 슬롯 삽입"),(Operation::Duplicate,"뒤에 복제 삽입"),(Operation::Delete,"슬롯 삭제")]{ui.selectable_value(&mut state.op,op,label);}
            });
            if prev!=(state.index,state.op)||!clean{state.confirm=false;}
            let request=Request{op:state.op,index:state.index};
            match plan(root,&a,request){
                Ok(p)=>{
                    ui.label(format!("{} × {} → {} × {} px · {} → {} 슬롯",self.image.width(),self.image.height(),a.width*p.cols,a.height*p.rows,count,p.slots.len()));
                    ui.weak("기존 재생 순서/시간 유지 · 삽입 슬롯은 재생 목록 끝에 추가 · 삭제 슬롯 참조는 제거");
                    ui.weak("모든 레이어 재배치(숨김 포함) · 잠긴 레이어가 있으면 차단");
                    let can=clean&&budget(&self.stack,&a,&p);
                    if !clean{ui.colored_label(Color32::YELLOW,"PNG와 mcmeta를 먼저 저장하세요.");}
                    else if !can{ui.colored_label(Color32::YELLOW,"잠금 또는 작업 크기 제한으로 적용할 수 없습니다.");}
                    ui.weak("즉시 두 파일 저장 · 일반 PNG/JSON 실행 취소 기록 초기화 · 구조 변경 전용 기록 사용");
                    ui.add_enabled_ui(can,|ui|{
                        ui.checkbox(&mut state.confirm,"구조 변경 및 즉시 저장 확인");
                        if ui.add_enabled(state.confirm,egui::Button::new("슬롯 변경 및 저장")).clicked(){result=Some(Action::Edit(request));state.confirm=false;}
                    });
                },
                Err(e)=>{state.confirm=false;ui.colored_label(Color32::YELLOW,e.to_string());}
            }
            ui.separator();
            let history=&self.structural_history;
            let valid=history.matches(&self.stack,root);
            ui.label(format!("구조 변경 기록 · 이전 {} / 이후 {}",history.past.len(),history.future.len()));
            ui.weak("최대 8단계 / 64 MiB · PNG 탭을 닫으면 사라짐 · 일반 편집으로 내용이 달라지면 복원 차단");
            if history.expected.is_some()&&!valid{ui.colored_label(Color32::YELLOW,"현재 파일이 구조 변경 기록과 다릅니다. 새 구조 변경 시 이전 기록을 폐기합니다.");}
            let can=valid&&clean&&!self.stack.layers.iter().any(|l|l.locked);
            ui.horizontal_wrapped(|ui|{
                if ui.add_enabled(can&&!history.past.is_empty(),egui::Button::new("구조 실행 취소 및 저장")).on_hover_text("두 파일을 이전 구조로 복원하고 즉시 저장").clicked(){result=Some(Action::Undo);state.confirm=false;}
                if ui.add_enabled(can&&!history.future.is_empty(),egui::Button::new("구조 다시 실행 및 저장")).on_hover_text("두 파일을 다음 구조로 복원하고 즉시 저장").clicked(){result=Some(Action::Redo);state.confirm=false;}
            });
            ui.data_mut(|d|d.insert_temp(id,state));
        });
        result
    }
}
#[cfg(test)]
mod tests{
    use super::*;use image::Rgba;use crate::pixel::Layer;
    fn meta()->Value{json!({"animation":{"width":2,"height":1,"frametime":3,"interpolate":true,"frames":[{"index":3,"time":5,"extra":7},0,3,1]},"custom":{"x":1}})}
    fn fixture()->Pixel{Pixel::new(RgbaImage::from_fn(4,2,|x,y|Rgba([x as u8,y as u8,9,if x==1{0}else{255}])))}
    fn request(op:Operation,index:u32)->Request{Request{op,index}}
    #[test]fn insert_remaps_indices_and_preserves_extensions(){
        let root=meta();let a=Animation::parse(&root,4,2).unwrap().unwrap();
        let p=plan(&root,&a,request(Operation::Blank,1)).unwrap();
        assert_eq!(p.slots,vec![Some(0),Some(1),None,Some(2),Some(3)]);
        assert_eq!(p.meta["animation"]["frames"],json!([{"index":4,"time":5,"extra":7},0,4,1,2]));
        assert_eq!(p.meta["custom"],root["custom"]);assert_eq!(p.meta["animation"]["interpolate"],true);
    }
    #[test]fn duplicate_all_layers_preserves_hidden_rgba_and_original(){
        let mut p=fixture();let mut layer=Layer::new("hidden".into(),RgbaImage::from_fn(4,2,|x,y|Rgba([99,x as u8,y as u8,0])));layer.visible=false;p.stack.layers.push(layer);
        let root=meta();let before=p.stack.layers[1].pixels.clone();
        let(draft,m)=p.structural_draft(&root,request(Operation::Duplicate,0)).unwrap();
        let a=Animation::parse(&m,draft.image.width(),draft.image.height()).unwrap().unwrap();
        let q=&draft.stack.layers[1].pixels;let (x,y)=(a.width*(1%a.columns),a.height*(1/a.columns));
        assert_eq!(q.get_pixel(x+1,y),before.get_pixel(1,0));assert!(!draft.stack.layers[1].visible);
        assert_eq!(p.image.dimensions(),(4,2));assert!(p.undo.is_empty());assert_eq!(p.stack.layers[1].pixels,before);
    }
    #[test]fn delete_references_and_remap(){
        let root=meta();let a=Animation::parse(&root,4,2).unwrap().unwrap();let p=plan(&root,&a,request(Operation::Delete,1)).unwrap();
        assert_eq!(p.slots,vec![Some(0),Some(2),Some(3)]);
        assert_eq!(p.meta["animation"]["frames"],json!([{"index":2,"time":5,"extra":7},0,2]));
    }
    #[test]fn implicit_sequence_materialized_and_blank_pixels(){
        let p=fixture();let root=json!({"animation":{"width":2,"height":1}});
        let(draft,m)=p.structural_draft(&root,request(Operation::Blank,0)).unwrap();
        let a=Animation::parse(&m,draft.image.width(),draft.image.height()).unwrap().unwrap();
        assert_eq!(a.frames.iter().map(|f|f.index).collect::<Vec<_>>(),vec![0,2,3,4,1]);
        let(x,y)=(a.width*(1%a.columns),a.height*(1/a.columns));assert_eq!(draft.image.get_pixel(x,y).0,[0;4]);
    }
    #[test]fn reject_lock_and_empty_playback(){
        let mut p=fixture();p.stack.layers[0].locked=true;assert!(p.structural_draft(&meta(),request(Operation::Duplicate,0)).is_err());
        p.stack.layers[0].locked=false;
        assert!(p.structural_draft(&json!({"animation":{"width":2,"height":1,"frames":[1,1]}}),request(Operation::Delete,1)).is_err());
        assert!(p.structural_draft(&meta(),request(Operation::Delete,4)).is_err());
    }
    #[test]fn layout_exact_and_bounds(){
        assert_eq!(layout(6,16,16,2).unwrap(),(2,3));assert_eq!(layout(5,16,16,2).unwrap(),(1,5));
        assert!(layout(5,4096,4096,1).is_err());
        let p=Pixel::new(RgbaImage::new(2,1));assert!(p.structural_draft(&json!({"animation":{"width":2,"height":1}}),request(Operation::Delete,0)).is_err());
    }

    #[test]fn history_roundtrip_two_files_and_layer_data(){
        let mut p=fixture();let mut layer=Layer::new("hidden".into(),RgbaImage::from_pixel(4,2,Rgba([1,2,3,0])));layer.visible=false;layer.opacity=99;p.stack.layers.push(layer);
        let root=meta();let old=p.stack.layers[1].pixels.clone();
        let(q,m)=p.structural_history_draft(&root,Action::Edit(request(Operation::Duplicate,0))).unwrap();
        assert_eq!(q.structural_history.past.len(),1);assert!(p.structural_history.past.is_empty());
        let after=q.image.clone();
        let(back,bm)=q.structural_history_draft(&m,Action::Undo).unwrap();
        assert_eq!(bm,root);assert_eq!(back.image,p.image);assert_eq!(back.stack.layers[1].pixels,old);assert_eq!(back.stack.layers[1].opacity,99);
        let(forward,fm)=back.structural_history_draft(&bm,Action::Redo).unwrap();
        assert_eq!(fm,m);assert_eq!(forward.image,after);
    }
    #[test]fn stale_png_and_metadata_block_restore(){
        let p=fixture();let(q,m)=p.structural_history_draft(&meta(),Action::Edit(request(Operation::Blank,0))).unwrap();
        let mut changed=m.clone();changed["custom"]["x"]=json!(2);
        assert!(q.structural_history_draft(&changed,Action::Undo).is_err());
        let mut q=q;q.snapshot();q.stack.active_mut().put_pixel(0,0,Rgba([255;4]));q.changed();
        assert!(q.structural_history_draft(&m,Action::Undo).is_err());
        let(next,nm)=q.structural_history_draft(&m,Action::Edit(request(Operation::Duplicate,0))).unwrap();
        assert_eq!(next.structural_history.past.len(),1);assert!(next.structural_history.matches(&next.stack,&nm));
    }
    #[test]fn new_edit_after_undo_discards_redo(){
        let p=fixture();let(q,m)=p.structural_history_draft(&meta(),Action::Edit(request(Operation::Blank,0))).unwrap();
        let(b,bm)=q.structural_history_draft(&m,Action::Undo).unwrap();
        assert_eq!(b.structural_history.future.len(),1);
        let(n,nm)=b.structural_history_draft(&bm,Action::Edit(request(Operation::Duplicate,1))).unwrap();
        assert!(n.structural_history.future.is_empty());assert!(n.structural_history_draft(&nm,Action::Redo).is_err());
    }
    #[test]fn history_limits_and_expected_snapshot(){
        let p=fixture();let s=State::capture(&p.stack,&meta()).unwrap();
        let mut h=History::default();for _ in 0..20{h.record(s.clone(),s.clone());}
        assert_eq!(h.past.len(),HISTORY_STEPS);assert!(h.bytes()<=HISTORY_BYTES);
        let big=State{bytes:HISTORY_BYTES/2,..s.clone()};
        h.record(big.clone(),big.clone());assert_eq!(h.past.len(),1);assert!(h.bytes()<=HISTORY_BYTES);
        assert!(h.expected.is_some());
    }
    #[test]fn ordinary_undo_can_return_to_exact_structural_baseline(){
        let p=fixture();let(mut q,m)=p.structural_history_draft(&meta(),Action::Edit(request(Operation::Blank,0))).unwrap();
        q.snapshot();q.stack.active_mut().put_pixel(0,0,Rgba([255;4]));q.changed();
        assert!(!q.structural_history.matches(&q.stack,&m));
        assert!(q.restore(false));assert!(q.structural_history.matches(&q.stack,&m));
        assert!(q.structural_history_draft(&m,Action::Undo).is_ok());
    }
    #[test]fn failed_draft_keeps_original_history_untouched(){
        let p=fixture();let(q,m)=p.structural_history_draft(&meta(),Action::Edit(request(Operation::Blank,0))).unwrap();
        assert!(q.structural_history_draft(&m,Action::Edit(request(Operation::Delete,999))).is_err());
        assert_eq!(q.structural_history.past.len(),1);assert!(q.structural_history.matches(&q.stack,&m));
    }
}
