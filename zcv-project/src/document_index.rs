//! 项目私有的文档路径弱索引；不拥有文件内容或加载生命周期。
use gpui::{Entity, EntityId, WeakEntity};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};
use zcv_path::AbsolutePathBuf;

pub(crate) struct DocumentIndex<T: 'static> {
    entries: HashMap<AbsolutePathBuf, WeakEntity<T>>,
}
impl<T: 'static> DocumentIndex<T> {
    pub(crate) fn new() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }
    pub(crate) fn get(&self, path: &AbsolutePathBuf) -> Option<Entity<T>> {
        self.entries.get(path).and_then(WeakEntity::upgrade)
    }
    pub(crate) fn insert(&mut self, path: AbsolutePathBuf, document: &Entity<T>) {
        self.entries.insert(path, document.downgrade());
    }
    pub(crate) fn living(&self) -> impl Iterator<Item = (&AbsolutePathBuf, Entity<T>)> {
        self.entries
            .iter()
            .filter_map(|(path, weak)| Some((path, weak.upgrade()?)))
    }
    pub(crate) fn under_path(&self, path: &Path) -> Vec<Entity<T>> {
        self.living()
            .filter(|(opened, _)| opened.as_path().starts_with(path))
            .map(|(_, document)| document)
            .collect()
    }
    pub(crate) fn path_for(&self, document: &Entity<T>) -> Option<AbsolutePathBuf> {
        self.living()
            .find_map(|(path, living)| (living == *document).then(|| path.clone()))
    }
    pub(crate) fn release(&mut self, id: EntityId) {
        self.entries.retain(|_, weak| {
            weak.upgrade()
                .is_some_and(|document| document.entity_id() != id)
        });
    }
    pub(crate) fn validate_relocation(&self, from: &Path, to: &Path) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.living().any(
                |(path, _)| path.as_path().starts_with(to) && !path.as_path().starts_with(from)
            ),
            "移动目标包含已打开的文档，请先关闭目标文档：{}",
            to.display()
        );
        Ok(())
    }
    pub(crate) fn relocate(&mut self, from: &Path, to: &Path) -> Vec<(Entity<T>, PathBuf)> {
        let mut updates = Vec::new();
        let mut entries = HashMap::with_capacity(self.entries.len());
        for (path, weak) in self.entries.drain() {
            let Some(document) = weak.upgrade() else {
                continue;
            };
            let target = crate::translate_path(path.as_path(), from, to);
            if target != path.as_path() {
                updates.push((document, target.clone()));
            }
            entries.insert(
                AbsolutePathBuf::new(target).expect("绝对路径迁移仍然是绝对路径"),
                weak,
            );
        }
        self.entries = entries;
        updates
    }
}
