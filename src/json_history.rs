//! Bound retained JSON snapshots by count and compact serialized size.
//! This is a logical data budget, not an allocator/RSS measurement.
use serde_json::Value;
use std::io::{self,Write};
const MAX_STEPS:usize=32;
const MAX_BYTES:usize=32*1024*1024;

struct Counter{remaining:usize}
impl Write for Counter{
    fn write(&mut self,bytes:&[u8])->io::Result<usize>{
        self.remaining=self.remaining.checked_sub(bytes.len()).ok_or_else(||io::Error::other("JSON history budget exceeded"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self)->io::Result<()>{Ok(())}
}
fn cost(value:&Value,limit:usize)->Option<usize>{
    let mut counter=Counter{remaining:limit};
    serde_json::to_writer(&mut counter,value).ok()?;
    Some(limit-counter.remaining)
}
pub(crate) fn push(history:&mut Vec<Value>,value:Value){
    push_bounded(history,value,MAX_STEPS,MAX_BYTES);
}
fn push_bounded(history:&mut Vec<Value>,value:Value,steps:usize,bytes:usize){
    // An unretainable newest snapshot breaks history continuity; do not
    // jump over it to an older edit. Keep the live document unchanged.
    let Some(new_cost)=cost(&value,bytes).filter(|_|steps>0)else{history.clear();return;};
    let mut remaining=bytes-new_cost;
    let mut keep=0;
    for old in history.iter().rev().take(steps-1){
        let Some(n)=cost(old,remaining)else{break;};
        remaining-=n;keep+=1;
    }
    let remove=history.len()-keep;
    history.drain(..remove);
    history.push(value);
}

#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    #[test]fn byte_limit_uses_serialized_utf8_and_escapes_without_allocating_output(){
        for value in [json!("돌"),json!("a\n\"\\b"),json!({"a":[1,true,null,"한글"]})]{
            let size=serde_json::to_vec(&value).unwrap().len();
            assert_eq!(cost(&value,size),Some(size));
            assert_eq!(cost(&value,size-1),None);
        }
    }
    #[test]fn retains_only_contiguous_recent_snapshots_and_exact_boundary(){
        let mut history=vec![];
        for i in 0..10{push_bounded(&mut history,json!(i),3,3);}
        assert_eq!(history,vec![json!(7),json!(8),json!(9)]);
        push_bounded(&mut history,json!("123"),3,6);
        assert_eq!(history,vec![json!(9),json!("123")]);
        push_bounded(&mut history,json!("123456"),3,6);
        assert!(history.is_empty());
        push_bounded(&mut history,json!(1),0,6);
        assert!(history.is_empty());
    }
    #[test]fn repeated_edits_and_bidirectional_history_preserve_recent_states(){
        let mut undo=vec![];let mut redo=vec![];let mut value=json!({"seq":0,"payload":"x".repeat(1024)});
        for i in 1..=1000{
            let mut next=value.clone();next["seq"]=json!(i);
            push_bounded(&mut undo,std::mem::replace(&mut value,next),32,16*1024);
            redo.clear();
            assert!(undo.len()<=32&&undo.iter().map(|v|cost(v,16*1024).unwrap()).sum::<usize>()<=16*1024);
        }
        let retained=undo.len();assert!(retained>0&&retained<32);
        for i in 1..=retained{
            let old=undo.pop().unwrap();
            push_bounded(&mut redo,std::mem::replace(&mut value,old),32,16*1024);
            assert_eq!(value["seq"],json!(1000-i));
        }
        assert!(undo.is_empty());
        while let Some(next)=redo.pop(){push_bounded(&mut undo,std::mem::replace(&mut value,next),32,16*1024);}
        assert_eq!(value["seq"],json!(1000));
        assert!(redo.is_empty());
    }
}
