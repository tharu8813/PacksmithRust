//! Shared catalog texture chooser for model creation, single-face and batch edits.
use crate::{catalog::{Category,Entry},core::Project,model_resolver::Texture,thumbnails::Thumbnails};
use eframe::egui::{self,Color32,Pos2,Rect,Vec2,TextureHandle};
use std::collections::{BTreeMap,BTreeSet};
const PAGE:usize=24;
pub struct Source<'a>{
    pub entries:&'a [Entry],pub project:Option<&'a Project>,pub thumbs:&'a mut Thumbnails,pub aliases:&'a BTreeMap<String,Texture>,
}
impl Source<'_>{
    pub fn thumbnail(&mut self,name:&str)->Option<TextureHandle>{
        if let Some(cached)=self.thumbs.cached(name){return cached;}
        if let Some(path)=self.project.and_then(|p|p.local(name)){self.thumbs.request(name,path);}
        None
    }
}
/// Round-trip through the same resource-ID validator used by the model resolver.
pub fn resource_id(name:&str)->Option<String>{
    let mut p=name.splitn(3,'/');
    if p.next()? !="assets"{return None;}
    let namespace=p.next()?;
    let path=p.next()?.strip_prefix("textures/")?.strip_suffix(".png")?;
    let id=format!("{namespace}:{path}");
    (crate::references::target(&id,"textures","png").as_deref()==Some(name)).then_some(id)
}
fn preferred(name:&str,current:&str,aliases:&BTreeMap<String,Texture>,prefer_alias:bool)->Option<String>{
    let id=resource_id(name)?;
    if prefer_alias{
        if current.strip_prefix('#').and_then(|k|aliases.get(k)).and_then(|x|x.as_ref().ok()).is_some_and(|p|p==name){return Some(current.into());}
        if let Some((key,_))=aliases.iter().find(|(key,t)|t.as_ref().is_ok_and(|p|p==name)&&crate::element_edit::valid_texture(&format!("#{key}"))){
            return Some(format!("#{key}"));
        }
    }
    Some(id)
}
#[derive(Clone,Copy,Debug,Default,Eq,PartialEq)]
enum Filter{#[default] All,Block,Item,Entity,Gui,Other}
impl Filter{
    const ALL:[Self;6]=[Self::All,Self::Block,Self::Item,Self::Entity,Self::Gui,Self::Other];
    fn label(self)->&'static str{match self{Self::All=>"전체",Self::Block=>"블록",Self::Item=>"아이템",Self::Entity=>"엔티티",Self::Gui=>"GUI",Self::Other=>"기타"}}
    fn matches(self,c:Category)->bool{match self{
        Self::All=>true,Self::Block=>c==Category::Block,Self::Item=>c==Category::Item,Self::Entity=>c==Category::Entity,Self::Gui=>c==Category::Gui,
        Self::Other=>!matches!(c,Category::Block|Category::Item|Category::Entity|Category::Gui),
    }}
}
fn matches(entry:&Entry,query:&str,namespace:&str,filter:Filter,modified:bool)->bool{
    if entry.kind!="PNG"||resource_id(&entry.name).is_none()||(!namespace.is_empty()&&entry.namespace!=namespace)||!filter.matches(entry.category)||(modified&&!entry.modified){return false;}
    let name=entry.name.to_lowercase();let title=entry.title.to_lowercase();
    query.split_whitespace().all(|term|name.contains(term)||title.contains(term))
}
pub struct Browser{query:String,namespace:String,filter:Filter,modified:bool,page:usize,prefer_alias:bool}
impl Default for Browser{fn default()->Self{Self{query:String::new(),namespace:String::new(),filter:Filter::All,modified:false,page:0,prefer_alias:true}}}
impl Browser{
    pub fn show(&mut self,ui:&mut egui::Ui,value:&mut String,source:&mut Source<'_>){
        // Each input owns its popup state. Clicking a result only fills that input.
        ui.menu_button("텍스처 찾아보기",|ui|{
            ui.set_min_width(340.);
            let mut reset=false;
            reset|=ui.add(egui::TextEdit::singleline(&mut self.query).hint_text("이름 / ID 검색").desired_width(300.).char_limit(256)).changed();
            let entries=source.entries;
            ui.horizontal_wrapped(|ui|{
                egui::ComboBox::from_id_salt("texture_category").selected_text(self.filter.label()).show_ui(ui,|ui|{
                    for filter in Filter::ALL{reset|=ui.selectable_value(&mut self.filter,filter,filter.label()).changed();}
                });
                egui::ComboBox::from_id_salt("texture_namespace").selected_text(if self.namespace.is_empty(){"모든 네임스페이스"}else{&self.namespace}).show_ui(ui,|ui|{
                    reset|=ui.selectable_value(&mut self.namespace,String::new(),"전체").changed();
                    let names:BTreeSet<_>=entries.iter().filter(|e|e.kind=="PNG"&&e.name.splitn(3,'/').nth(2).is_some_and(|p|p.starts_with("textures/"))).map(|e|e.namespace.as_str()).collect();
                    for ns in names{reset|=ui.selectable_value(&mut self.namespace,ns.to_owned(),ns).changed();}
                });
                reset|=ui.checkbox(&mut self.modified,"수정본").changed();
                if ui.button("필터 초기화").clicked(){self.query.clear();self.namespace.clear();self.filter=Filter::All;self.modified=false;reset=true;}
            });
            ui.checkbox(&mut self.prefer_alias,"기존 모델 별칭 우선");
            if reset{self.page=0;}
            let query=self.query.trim().to_lowercase();
            let results:Vec<_>=entries.iter().filter(|e|matches(e,&query,&self.namespace,self.filter,self.modified)).collect();
            let pages=results.len().div_ceil(PAGE).max(1);
            self.page=self.page.min(pages-1);
            ui.horizontal(|ui|{
                ui.label(format!("{}개 · {}/{}",results.len(),self.page+1,pages));
                if ui.add_enabled(self.page>0,egui::Button::new("이전")).clicked(){self.page-=1;}
                if ui.add_enabled(self.page+1<pages,egui::Button::new("다음")).clicked(){self.page+=1;}
            });
            if results.is_empty(){ui.weak("일치하는 텍스처가 없습니다.");return;}
            let mut picked=None;
            egui::ScrollArea::vertical().id_salt(("texture_results",self.page)).max_height(280.).show(ui,|ui|{
                for entry in results.iter().skip(self.page*PAGE).take(PAGE){
                    let Some(id)=preferred(&entry.name,value,source.aliases,self.prefer_alias)else{continue;};
                    ui.push_id(&entry.name,|ui|{
                        ui.horizontal(|ui|{
                            let (rect,response)=ui.allocate_exact_size(Vec2::splat(42.),egui::Sense::click());
                            let painter=ui.painter_at(rect);
                            for y in 0..4{for x in 0..4{painter.rect_filled(Rect::from_min_size(rect.min+Vec2::new(x as f32*10.5,y as f32*10.5),Vec2::splat(10.5)),0.,Color32::from_gray(if (x+y)%2==0{75}else{105}));}}
                            if let Some(tex)=crate::thumbnails::near_viewport(ui.clip_rect(),rect).then(||source.thumbnail(&entry.name)).flatten(){
                                let size=tex.size_vec2();let scale=(42./size.x).min(42./size.y);
                                painter.image(tex.id(),Rect::from_center_size(rect.center(),size*scale),Rect::from_min_max(Pos2::ZERO,Pos2::new(1.,1.)),Color32::WHITE);
                            }else{
                                painter.text(rect.center(),egui::Align2::CENTER_CENTER,"PNG",egui::FontId::monospace(10.),Color32::LIGHT_GRAY);
                            }
                            let clicked=response.on_hover_text(&entry.name).clicked();
                            let mut clicked_text=false;
                            ui.vertical(|ui|{
                                let title:String=entry.title.chars().take(38).collect();
                                clicked_text|=ui.selectable_label(*value==id,title).on_hover_text(&entry.name).clicked();
                                let label:String=id.chars().take(48).collect();
                                clicked_text|=ui.small_button(label).on_hover_text(&id).clicked();
                                if entry.modified{ui.weak("수정됨");}
                            });
                            if clicked||clicked_text{picked=Some(id);}
                        });
                    });
                }
            });
            if let Some(id)=picked{*value=id;ui.close_menu();}
            ui.weak("저장된 텍스처 썸네일 · 선택은 입력만 변경하며 적용/추가 버튼에서 확정합니다.");
        });
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn entry(path:&str,title:&str,category:Category,modified:bool)->Entry{
        Entry{name:path.into(),title:title.into(),namespace:path.split('/').nth(1).unwrap_or("").into(),category,modified,kind:if path.ends_with(".png"){"PNG"}else{"JSON"},group:"test".into()}
    }
    #[test]fn resource_ids_round_trip_and_reject_nontextures(){
        assert_eq!(resource_id("assets/modid/textures/block/nested/a.png").as_deref(),Some("modid:block/nested/a"));
        for p in ["pack.png","assets/minecraft/models/block/a.png","assets/minecraft/textures/../a.png","assets/UP/textures/block/a.png","assets/minecraft/textures/a.png.mcmeta"]{assert!(resource_id(p).is_none(),"{p}");}
    }
    #[test]fn aliases_prefer_current_and_valid_existing(){
        let p="assets/minecraft/textures/block/stone.png";
        let aliases=BTreeMap::from([("all".into(),Ok(p.into())),("side".into(),Ok(p.into())),("bad".into(),Err("missing".into()))]);
        assert_eq!(preferred(p,"#side",&aliases,true).as_deref(),Some("#side"));
        assert_eq!(preferred(p,"#unknown",&aliases,true).as_deref(),Some("#all"));
        assert_eq!(preferred(p,"#all",&aliases,false).as_deref(),Some("minecraft:block/stone"));
    }
    #[test]fn combined_search_filters_and_localized_names(){
        let a=entry("assets/minecraft/textures/block/stone.png","돌",Category::Block,true);
        assert!(matches(&a,"돌 stone","minecraft",Filter::Block,true));
        assert!(!matches(&a,"stone","custom",Filter::All,false));
        assert!(!matches(&a,"stone","",Filter::Item,false));
        assert!(!matches(&a,"dirt","",Filter::All,false));
        assert!(!matches(&entry("assets/minecraft/textures/block/dirt.png","흙",Category::Block,false),"","",Filter::All,true));
        assert!(!matches(&entry("assets/minecraft/models/block/stone.json","돌",Category::Block,true),"","",Filter::All,false));
    }
}
