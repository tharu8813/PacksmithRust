use crate::core::Project;
use anyhow::Result;
use std::collections::{BTreeMap,BTreeSet};
#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub enum Category{All,Block,Item,Entity,Gui,Environment,Model,Shader,Sound,Language,Font,Animation,Pack,Other,Modified,Recent}
impl Category {pub const ALL:[Self;16]=[Self::All,Self::Block,Self::Item,Self::Entity,Self::Gui,Self::Environment,Self::Model,Self::Shader,Self::Sound,Self::Language,Self::Font,Self::Animation,Self::Pack,Self::Other,Self::Modified,Self::Recent];pub fn label(self)->&'static str{match self{Self::All=>"전체 리소스",Self::Block=>"블록",Self::Item=>"아이템",Self::Entity=>"엔티티",Self::Gui=>"GUI / HUD",Self::Environment=>"환경 / 파티클",Self::Model=>"모델",Self::Shader=>"셰이더",Self::Sound=>"사운드",Self::Language=>"언어",Self::Font=>"폰트",Self::Animation=>"애니메이션",Self::Pack=>"팩 설정",Self::Other=>"기타",Self::Modified=>"수정됨",Self::Recent=>"최근 작업"}}}
#[derive(Clone,Debug)]pub struct Entry{pub name:String,pub title:String,pub namespace:String,pub category:Category,pub modified:bool,pub kind:&'static str,pub group:String}
pub fn classify(n:&str)->Category{use Category::*;if !n.starts_with("assets/"){return Pack}let p=n.splitn(3,'/').nth(2).unwrap_or("");if p.starts_with("shaders/"){Shader}else if p.ends_with(".png.mcmeta"){Animation}else if p.starts_with("textures/block/")||p.starts_with("textures/blocks/")||p.starts_with("models/block/")||p.starts_with("blockstates/"){Block}else if p.starts_with("textures/item/")||p.starts_with("textures/items/")||p.starts_with("models/item/")||p.starts_with("items/"){Item}else if p.starts_with("textures/entity/"){Entity}else if p.starts_with("textures/gui/"){Gui}else if p.starts_with("textures/environment/")||p.starts_with("textures/particle/")||p.starts_with("particles/"){Environment}else if p.starts_with("models/"){Model}else if p.starts_with("sounds/")||p=="sounds.json"{Sound}else if p.starts_with("lang/"){Language}else if p.starts_with("font/")||p.starts_with("textures/font/"){Font}else{Other}}
pub fn kind(n:&str)->&'static str{if n.ends_with(".png"){"PNG"}else if n.ends_with(".json")||n.ends_with(".mcmeta"){"JSON"}else if [".vsh",".fsh",".glsl",".vert",".frag"].iter().any(|x|n.ends_with(*x)){"GLSL"}else if n.ends_with(".ogg"){"OGG"}else{"FILE"}}
fn stem(n:&str)->String{let p=n.rsplit('/').next().unwrap_or(n);p.strip_suffix(".png.mcmeta").or_else(||p.rsplit_once('.').map(|(s,_)|s)).unwrap_or(p).to_owned()}
pub fn build(p:&Project)->Result<Vec<Entry>>{let overrides=p.overrides()?;let names:BTreeSet<_>=p.vanilla.ready.files.union(&overrides).cloned().collect();let mut labels=BTreeMap::new();if let Some(path)=p.local("assets/minecraft/lang/ko_kr.json"){if let Ok(b)=std::fs::read(path){if let Ok(v)=serde_json::from_slice::<BTreeMap<String,String>>(&b){labels=v;}}}Ok(names.into_iter().map(|name|{let category=classify(&name);let namespace=name.split('/').nth(1).filter(|_|name.starts_with("assets/")).unwrap_or("pack").to_owned();let group=stem(&name);let prefix=match category{Category::Block=>"block",Category::Item=>"item",_=>""};let title=labels.get(&format!("{prefix}.{namespace}.{group}")).cloned().unwrap_or_else(||group.replace('_'," "));Entry{kind:kind(&name),modified:overrides.contains(&name),name,title,namespace,category,group}}).collect())}
#[cfg(test)]mod tests{use super::*;#[test]fn types(){assert_eq!(classify("assets/minecraft/shaders/core/test.fsh"),Category::Shader);assert_eq!(classify("assets/minecraft/textures/block/x.png"),Category::Block);assert_eq!(classify("assets/minecraft/textures/block/x.png.mcmeta"),Category::Animation);}}

/// One cached query for the active library view. Indices are invalidated
/// whenever App::refresh rebuilds entries/groups, including same-length edits.
#[derive(Clone,Debug,PartialEq,Eq)]
struct Query{category:Category,search:String,kind:String,namespace:String,grouped:bool}
#[derive(Default)]
pub(crate) struct BrowserCache{
    counts:[usize;16],
    pub namespaces:Vec<String>,
    recent:Vec<String>,
    query:Option<Query>,
    pub matches:Vec<usize>,
}
fn in_category(e:&Entry,c:Category,recent:&BTreeSet<&str>)->bool{
    match c{
        Category::All=>true,Category::Modified=>e.modified,
        Category::Recent=>recent.contains(e.name.as_str()),
        Category::Model=>e.name.contains("/models/"),
        x=>e.category==x,
    }
}
impl BrowserCache{
    pub fn rebuild(&mut self,entries:&[Entry]){
        *self=Self::default();
        let mut namespaces=BTreeSet::new();
        self.counts[Category::All as usize]=entries.len();
        for e in entries{
            namespaces.insert(e.namespace.as_str());
            if !matches!(e.category,Category::All|Category::Recent|Category::Modified|Category::Model){
                self.counts[e.category as usize]+=1;
            }
            if e.name.contains("/models/"){self.counts[Category::Model as usize]+=1;}
            if e.modified{self.counts[Category::Modified as usize]+=1;}
        }
        self.namespaces=namespaces.into_iter().map(str::to_owned).collect();
    }
    pub fn count(&self,c:Category)->usize{self.counts[c as usize]}
    pub fn sync_recent(&mut self,entries:&[Entry],recent:&[String]){
        if self.recent==recent{return;}
        self.recent=recent.to_vec();
        let names:BTreeSet<&str>=recent.iter().map(String::as_str).collect();
        self.counts[Category::Recent as usize]=entries.iter().filter(|e|names.contains(e.name.as_str())).count();
        if self.query.as_ref().is_some_and(|q|q.category==Category::Recent){self.query=None;}
    }
    /// Return true only when a new scan was required; page and grid/list
    /// changes deliberately do not invalidate the single cached query.
    pub fn filter(&mut self,entries:&[Entry],groups:&[crate::groups::Group],category:Category,search:&str,kind:&str,namespace:&str,grouped:bool)->bool{
        let search=search.to_lowercase();
        if self.query.as_ref().is_some_and(|q|q.category==category&&q.search==search&&q.kind==kind&&q.namespace==namespace&&q.grouped==grouped){return false;}
        self.matches.clear();
        if grouped{
            self.matches.extend(groups.iter().enumerate().filter(|(_,g)|g.key.category()==category&&(namespace=="ALL"||namespace==g.key.namespace)&&g.matches(&search,kind)).map(|(i,_)|i));
        }else{
            let recent:BTreeSet<&str>=self.recent.iter().map(String::as_str).collect();
            self.matches.extend(entries.iter().enumerate().filter(|(_,e)|in_category(e,category,&recent)&&(kind=="ALL"||kind==e.kind)&&(namespace=="ALL"||namespace==e.namespace)&&(search.is_empty()||e.name.to_lowercase().contains(&search)||e.title.to_lowercase().contains(&search))).map(|(i,_)|i));
        }
        self.query=Some(Query{category,search,kind:kind.into(),namespace:namespace.into(),grouped});
        true
    }
}
#[cfg(test)]
mod browser_tests{
    use super::*;
    fn entry(name:String,title:String,modified:bool)->Entry{
        Entry{category:classify(&name),kind:kind(&name),namespace:name.split('/').nth(1).unwrap_or("pack").into(),name,title,modified,group:String::new()}
    }
    #[test]
    fn large_catalog_reuses_query_and_preserves_order_and_counts(){
        let entries:Vec<_>=(0..50_000).map(|i|entry(format!("assets/minecraft/textures/block/test_{i:05}.png"),format!("돌 {i:05}"),i%10==0)).collect();
        let mut cache=BrowserCache::default();cache.rebuild(&entries);
        assert_eq!(cache.count(Category::All),50_000);assert_eq!(cache.count(Category::Block),50_000);assert_eq!(cache.count(Category::Modified),5000);
        assert!(cache.filter(&entries,&[],Category::Block,"TEST_012","PNG","minecraft",false));
        assert_eq!(cache.matches,(1200..1300).collect::<Vec<_>>());
        for _ in 0..100{assert!(!cache.filter(&entries,&[],Category::Block,"test_012","PNG","minecraft",false));}
        assert!(cache.filter(&entries,&[],Category::All,"돌 012","ALL","ALL",false));
        assert_eq!(cache.matches,(1200..1300).collect::<Vec<_>>());
        assert!(cache.filter(&entries,&[],Category::All,"","JSON","ALL",false));assert!(cache.matches.is_empty());
    }
    #[test]
    #[ignore = "diagnostic benchmark; run explicitly in release mode"]
    fn perf_benchmark_catalog_repeated_search(){
        use std::hint::black_box;
        let entries:Vec<_>=(0..50_000).map(|i|entry(format!("assets/minecraft/textures/block/test_{i:05}.png"),format!("돌 {i:05}"),i%10==0)).collect();
        let recent=BTreeSet::new();
        let mut cache=BrowserCache::default();cache.rebuild(&entries);
        let old=||{
            let counts=Category::ALL.map(|c|entries.iter().filter(|e|in_category(e,c,&recent)).count());
            let results:Vec<_>=entries.iter().filter(|e|in_category(e,Category::Block,&recent)&&e.kind=="PNG"&&e.namespace=="minecraft"&&(e.name.to_lowercase().contains("test_0")||e.title.to_lowercase().contains("test_0"))).cloned().collect();
            let len=results.len();let page:Vec<_>=results.into_iter().take(crate::PAGE).collect();
            (counts,len,page)
        };
        let new=|cache:&mut BrowserCache|{
            let counts=Category::ALL.map(|c|cache.count(c));
            cache.filter(&entries,&[],Category::Block,"test_0","PNG","minecraft",false);
            let len=cache.matches.len();
            let page:Vec<_>=cache.matches.iter().take(crate::PAGE).map(|&i|entries[i].clone()).collect();
            (counts,len,page)
        };
        let a=old();let b=new(&mut cache);
        assert_eq!(a.0,b.0);assert_eq!(a.1,10_000);assert_eq!(a.1,b.1);
        assert_eq!(a.2.iter().map(|e|&e.name).collect::<Vec<_>>(),b.2.iter().map(|e|&e.name).collect::<Vec<_>>());
        crate::perf_bench::compare("catalog_50000_repeated_search",10,||{black_box(old());},||{black_box(new(&mut cache));});
    }
    #[test]
    fn refresh_recent_and_group_filters_invalidate_without_changing_semantics(){
        let mut entries=vec![
            entry("assets/a/models/block/stone.json".into(),"돌".into(),true),
            entry("assets/a/textures/block/stone.png".into(),"돌".into(),false),
            entry("assets/b/textures/item/apple.png".into(),"사과".into(),false),
        ];
        let groups=crate::groups::build(&entries);let mut cache=BrowserCache::default();cache.rebuild(&entries);
        assert_eq!(cache.namespaces,vec!["a","b"]);assert_eq!(cache.count(Category::Model),1);assert_eq!(cache.count(Category::Block),2);
        assert!(cache.filter(&entries,&groups,Category::Block,"돌","PNG","a",true));assert_eq!(cache.matches,vec![0]);
        assert!(!cache.filter(&entries,&groups,Category::Block,"돌","PNG","a",true));
        assert!(cache.filter(&entries,&groups,Category::Block,"돌","PNG","a",false));assert_eq!(cache.matches,vec![1]);
        cache.sync_recent(&entries,&[entries[0].name.clone(),"missing".into()]);
        assert_eq!(cache.count(Category::Recent),1);
        assert!(cache.filter(&entries,&groups,Category::Recent,"","ALL","ALL",false));assert_eq!(cache.matches,vec![0]);
        cache.sync_recent(&entries,&[entries[1].name.clone()]);
        assert!(cache.filter(&entries,&groups,Category::Recent,"","ALL","ALL",false));assert_eq!(cache.matches,vec![1]);
        entries[0].modified=false;cache.rebuild(&entries);assert_eq!(cache.count(Category::Modified),0);
        cache.sync_recent(&entries,&[entries[1].name.clone()]);
        assert!(cache.filter(&entries,&groups,Category::Recent,"","ALL","ALL",false));assert_eq!(cache.matches,vec![1]);
    }
}
