//! Exact resource ID groups. No guessed underscore-prefix relationships.
use crate::catalog::{Category, Entry};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Key { pub namespace: String, pub id: String, item: bool }
impl Key {
    pub fn category(&self) -> Category { if self.item { Category::Item } else { Category::Block } }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Role { Texture, Model, BlockState, ItemDefinition, Animation }
impl Role {
    pub fn label(self) -> &'static str {
        match self { Self::Texture => "텍스처", Self::Model => "모델", Self::BlockState => "블록 상태",
            Self::ItemDefinition => "아이템 정의", Self::Animation => "텍스처 애니메이션" }
    }
}
#[derive(Clone, Debug)]
pub struct Member { pub role: Role, pub entry: Entry }
#[derive(Clone, Debug)]
pub struct Group { pub key: Key, pub title: String, pub members: Vec<Member> }
impl Group {
    pub fn matches(&self, query: &str, kind: &str) -> bool {
        (kind == "ALL" || self.members.iter().any(|m| m.entry.kind == kind)) &&
        (query.is_empty() || self.key.id.to_lowercase().contains(query) ||
         self.key.namespace.to_lowercase().contains(query) ||
         self.title.to_lowercase().contains(query) ||
         self.members.iter().any(|m| m.entry.name.to_lowercase().contains(query) ||
             m.entry.title.to_lowercase().contains(query)))
    }
}
fn identify(name: &str) -> Option<(Key, Role)> {
    let mut parts = name.splitn(3, '/');
    if parts.next()? != "assets" { return None; }
    let namespace = parts.next()?;
    let tail = parts.next()?;
    for (prefix, item, role, suffix) in [
        ("textures/block/", false, Role::Animation, ".png.mcmeta"),
        ("textures/blocks/", false, Role::Animation, ".png.mcmeta"),
        ("textures/item/", true, Role::Animation, ".png.mcmeta"),
        ("textures/items/", true, Role::Animation, ".png.mcmeta"),
        ("textures/block/", false, Role::Texture, ".png"),
        ("textures/blocks/", false, Role::Texture, ".png"),
        ("textures/item/", true, Role::Texture, ".png"),
        ("textures/items/", true, Role::Texture, ".png"),
        ("models/block/", false, Role::Model, ".json"),
        ("models/item/", true, Role::Model, ".json"),
        ("blockstates/", false, Role::BlockState, ".json"),
        ("items/", true, Role::ItemDefinition, ".json"),
    ] {
        if let Some(id) = tail.strip_prefix(prefix).and_then(|x| x.strip_suffix(suffix)) {
            if !id.is_empty() {
                return Some((Key { namespace: namespace.into(), id: id.into(), item }, role));
            }
        }
    }
    None
}
pub fn build(entries: &[Entry]) -> Vec<Group> {
    let mut map: BTreeMap<Key, Vec<Member>> = BTreeMap::new();
    for entry in entries {
        if let Some((key, role)) = identify(&entry.name) {
            map.entry(key).or_default().push(Member { role, entry: entry.clone() });
        }
    }
    map.into_iter().map(|(key, mut members)| {
        members.sort_by(|a, b| a.role.cmp(&b.role).then(a.entry.name.cmp(&b.entry.name)));
        let title = members.iter().find(|m| matches!(m.role, Role::BlockState | Role::ItemDefinition))
            .or_else(|| members.iter().find(|m| m.role == Role::Model))
            .unwrap_or(&members[0]).entry.title.clone();
        Group { key, title, members }
    }).collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    fn entry(n: &str) -> Entry {
        Entry { name:n.into(), title:n.into(), namespace:String::new(),
            category:crate::catalog::classify(n), modified:false, kind:crate::catalog::kind(n), group:String::new() }
    }
    #[test]
    fn exact_ids_group_and_animation_is_included() {
        let entries = [
            "assets/minecraft/textures/block/stone.png",
            "assets/minecraft/textures/block/stone.png.mcmeta",
            "assets/minecraft/models/block/stone.json",
            "assets/minecraft/blockstates/stone.json",
            "assets/minecraft/models/block/stone_bricks.json",
        ].map(entry);
        let groups = build(&entries);
        assert_eq!(groups.len(), 2);
        let stone = groups.iter().find(|g| g.key.id == "stone").unwrap();
        assert_eq!(stone.members.len(), 4);
        assert!(stone.members.iter().any(|m| m.role == Role::Animation));
    }
    #[test]
    fn namespaces_kinds_and_nested_ids_do_not_collide() {
        let entries = [
            "assets/a/models/block/x/stone.json", "assets/a/models/block/y/stone.json",
            "assets/b/models/block/x/stone.json", "assets/a/models/item/x/stone.json",
        ].map(entry);
        assert_eq!(build(&entries).len(), 4);
    }
    #[test]
    fn item_definition_and_legacy_texture_group() {
        let entries = ["assets/a/items/test.json","assets/a/textures/items/test.png",
            "assets/a/models/item/test.json","assets/a/shaders/core/test.fsh"].map(entry);
        let groups = build(&entries);
        assert_eq!(groups.len(),1);
        assert_eq!(groups[0].key.category(),Category::Item);
        assert_eq!(groups[0].members.len(),3);
        assert!(groups[0].matches("test","PNG"));
        assert!(!groups[0].matches("test","GLSL"));
    }
}
