//! Actual output-byte comparison against the saved source snapshot.
use anyhow::{bail,Result};
use serde::Serialize;
use std::{collections::{BTreeMap,BTreeSet},sync::atomic::{AtomicBool,Ordering}};
use eframe::egui::{self,Ui};
const PAGE:usize=64;
pub(crate) const SAVED_ROWS:usize=4096;
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="snake_case")]
pub(crate) enum Change{Added,Changed,Unchanged}
impl Change{
    fn index(self)->usize{match self{Self::Added=>0,Self::Changed=>1,Self::Unchanged=>2}}
    fn label(self)->&'static str{match self{Self::Added=>"추가",Self::Changed=>"변경",Self::Unchanged=>"유지"}}
}
#[derive(Serialize)]
pub(crate) struct Row{
    path:String,source:Option<String>,converter:Option<&'static str>,change:Change,before_bytes:Option<usize>,after_bytes:usize,
}
#[derive(Default)]
pub(crate) struct Diff{
    rows:BTreeMap<String,Row>,pub counts:[usize;3],pub before_bytes:u64,pub after_bytes:u64,
}
impl Diff{
    pub(crate) fn record(&mut self,path:&str,source:&str,converter:Option<&'static str>,before:&[u8],after:&[u8])->Result<()>{
        let change=if path!=source{Change::Added}else if before==after{Change::Unchanged}else{Change::Changed};
        if self.rows.contains_key(path){bail!("Duplicate actual migration output: {path}");}
        self.counts[change.index()]+=1;
        let same=path==source;
        if same{self.before_bytes+=before.len()as u64;}
        self.after_bytes+=after.len()as u64;
        self.rows.insert(path.into(),Row{path:path.into(),source:converter.map(|_|source.into()),converter,change,before_bytes:same.then_some(before.len()),after_bytes:after.len()});
        Ok(())
    }
    pub(crate) fn verify(&self,source:&BTreeSet<String>,output:&BTreeSet<String>,read:u64,written:u64,cancel:&AtomicBool)->Result<()>{
        if self.rows.len()!=output.len()||self.before_bytes!=read||self.after_bytes!=written||self.counts[1]+self.counts[2]!=source.len(){bail!("Actual migration output summary mismatch");}
        for (path,row) in &self.rows{
            if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
            if !output.contains(path)||source.contains(path)!=(row.change!=Change::Added){bail!("Unexpected migration output: {path}");}
        }
        Ok(())
    }
    // Bound external report size, prioritize changed and added rows. The UI
    // retains all rows; this exported sample explicitly states the omitted count.
    pub(crate) fn sample(&self)->Vec<&Row>{
        [Change::Changed,Change::Added,Change::Unchanged].into_iter()
            .flat_map(|c|self.rows.values().filter(move|r|r.change==c)).take(SAVED_ROWS).collect()
    }
    pub(crate) fn len(&self)->usize{self.rows.len()}
}
#[derive(Default)]
pub(crate) struct View{filter:Option<Change>,query:String,page:usize}
impl View{
    pub(crate) fn show(&mut self,ui:&mut Ui,d:&Diff){
        ui.label(format!("추가 {}개 · 변경 {}개 · 유지 {}개 · 제거 0개",d.counts[0],d.counts[1],d.counts[2]));
        ui.label(format!("저장된 원본 {} bytes → 출력 {} bytes (압축 전)",d.before_bytes,d.after_bytes));
        ui.weak("생성 시점 바이트 비교 · 새 경로는 복사/변환 원본과 같아도 추가로 분류 · 원본 자동 제거 없음");
        let old=self.filter;
        ui.horizontal_wrapped(|ui|{
            ui.selectable_value(&mut self.filter,None,"전체");
            for c in [Change::Added,Change::Changed,Change::Unchanged]{ui.selectable_value(&mut self.filter,Some(c),c.label());}
        });
        if ui.add(egui::TextEdit::singleline(&mut self.query).hint_text("출력/원본 경로 검색")).changed()||old!=self.filter{self.page=0;}
        let q=self.query.trim().to_lowercase();
        let matches=|r:&&Row|self.filter.is_none_or(|c|c==r.change)&&(q.is_empty()||r.path.to_lowercase().contains(&q)||r.source.as_ref().is_some_and(|s|s.to_lowercase().contains(&q)));
        let total=d.rows.values().filter(matches).count();
        let last=total.saturating_sub(1)/PAGE;self.page=self.page.min(last);
        ui.horizontal(|ui|{
            if ui.add_enabled(self.page>0,egui::Button::new("이전")).clicked(){self.page-=1;}
            ui.label(format!("{} / {} 페이지 · {}개",self.page+1,last+1,total));
            if ui.add_enabled(self.page<last,egui::Button::new("다음")).clicked(){self.page+=1;}
        });
        let q=self.query.trim().to_lowercase();let filter=self.filter;
        egui::ScrollArea::vertical().id_salt("migration-output-diff").max_height(280.).show(ui,|ui|{
            for r in d.rows.values().filter(|r|filter.is_none_or(|c|c==r.change)&&(q.is_empty()||r.path.to_lowercase().contains(&q)||r.source.as_ref().is_some_and(|s|s.to_lowercase().contains(&q)))).skip(self.page*PAGE).take(PAGE){
                ui.label(format!("{} · {}",r.change.label(),r.path));
                ui.weak(format!("{} → {} bytes · {}",r.before_bytes.map(|n|n.to_string()).unwrap_or_else(||"새 경로".into()),r.after_bytes,r.converter.unwrap_or("원본 그대로")));
                if let Some(s)=&r.source{if s!=&r.path{ui.weak(format!("원본: {s}"));}}
                ui.separator();
            }
        });
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn set(s:&[&str])->BTreeSet<String>{s.iter().map(|s|s.to_string()).collect()}
    #[test]fn exact_bytes_and_new_path_classification(){
        let mut d=Diff::default();
        d.record("a","a",Some("rewrite"),b"a",b"b").unwrap();
        d.record("b","b",Some("rewrite"),b"same",b"same").unwrap();
        d.record("c","b",Some("copy"),b"same",b"same").unwrap();
        assert_eq!(d.counts,[1,1,1]);
        d.verify(&set(&["a","b"]),&set(&["a","b","c"]),5,9,&AtomicBool::new(false)).unwrap();
        assert!(d.record("a","a",None,b"a",b"a").is_err());
        assert!(d.verify(&set(&["a","b"]),&set(&["a","b","d"]),5,9,&AtomicBool::new(false)).is_err());
        assert_eq!(d.sample()[0].change,Change::Changed);
    }
}
