//! 项目根独立持有磁盘版本和运行态锚点。只有显式修改才写回规范化结果。
use super::{PathEvent, Project, ProjectEvent};
use crate::translate_path;
use anyhow::{Context as _, Result, ensure};
use gpui::{Context, Entity, EntityId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    ops::Range,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
use zcv_language::LanguageBuffer;
use zcv_text::{Anchor, Line, Snapshot, TextRange, TextRead};

const FILE: &str = ".zcv/annotations.json";
pub type AnnotationId = String;
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn unique() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "ann_{:x}_{:x}_{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}
fn hash(text: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(64);
    for b in Sha256::digest(text.as_bytes()) {
        write!(out, "{b:02x}").expect("写入字符串");
    }
    out
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AnnotationStatus {
    Pending,
    Note,
    Resolved,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Attachment {
    #[default]
    Detached,
    Attached,
    NeedsReview,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CodeAnchor {
    pub start_line: usize,
    pub end_line: usize,
    pub quote: Option<String>,
    pub before: Option<String>,
    pub after: Option<String>,
    pub quote_hash: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Annotation {
    #[serde(default = "unique")]
    pub id: AnnotationId,
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    pub status: AnnotationStatus,
    pub body: String,
    pub anchor: CodeAnchor,
    #[serde(default = "now")]
    pub created_at: u64,
    #[serde(default = "now")]
    pub updated_at: u64,
    #[serde(skip)]
    binding: Option<(EntityId, Range<Anchor>)>,
    #[serde(skip)]
    pub attachment: Attachment,
}
#[derive(Default)]
pub(super) struct AnnotationStore {
    roots: HashMap<PathBuf, Root>,
    author_names: HashMap<PathBuf, Option<String>>,
    startup_errors: Vec<String>,
}
#[derive(Default, Clone)]
struct Root {
    disk: Option<Vec<u8>>,
    items: Vec<Annotation>,
}
impl AnnotationStore {
    pub(super) fn open<'a>(roots: impl Iterator<Item = &'a Path>) -> Self {
        let mut store = Self::default();
        for root in roots {
            match read(root).and_then(|disk| {
                let items = disk.as_deref().map(parse).transpose()?.unwrap_or_default();
                Ok(Root { disk, items })
            }) {
                Ok(data) => {
                    store.roots.insert(root.to_owned(), data);
                }
                Err(error) => store.startup_errors.push(format!(
                    "加载项目标注失败（{}）：{error:#}",
                    root.join(FILE).display()
                )),
            }
        }
        store
    }

    pub(super) fn release(&mut self, id: EntityId) {
        for a in self.roots.values_mut().flat_map(|r| &mut r.items) {
            if a.binding.as_ref().is_some_and(|b| b.0 == id) {
                a.binding = None;
                a.attachment = Attachment::Detached;
            }
        }
    }
}
#[derive(Deserialize, Serialize)]
struct Document<T> {
    version: u32,
    annotations: Vec<T>,
}
fn parse(bytes: &[u8]) -> Result<Vec<Annotation>> {
    let doc: Document<serde_json::Value> = serde_json::from_slice(bytes)
        .map_err(|e| anyhow::anyhow!("JSON 格式错误（第 {} 行第 {} 列）", e.line(), e.column()))?;
    ensure!(doc.version == 1, "不支持的标注格式版本");
    let mut ids = HashSet::new();
    let mut items = vec![];
    for mut v in doc.annotations {
        ensure!(v.is_object() && v["anchor"].is_object(), "标注结构无效");
        if v.get("status").is_none() {
            v["status"] = "note".into();
        }
        if v["anchor"].get("end_line").is_none() {
            v["anchor"]["end_line"] = v["anchor"]["start_line"].clone();
        }
        let mut a: Annotation = serde_json::from_value(v)
            .map_err(|_| anyhow::anyhow!("第 {} 条标注字段无效", items.len() + 1))?;
        a.author = a
            .author
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty());
        ensure!(
            !a.id.is_empty()
                && ids.insert(a.id.clone())
                && !a.body.trim().is_empty()
                && a.anchor.start_line > 0
                && a.anchor.end_line >= a.anchor.start_line,
            "标注 ID、正文或行号无效"
        );
        ensure!(
            !a.file.is_empty()
                && !a.file.contains('\\')
                && Path::new(&a.file)
                    .components()
                    .all(|c| matches!(c, Component::Normal(_)))
                && !a.file.split('/').any(|s| s.is_empty() || s == "."),
            "标注路径必须为项目相对路径"
        );
        if let (Some(q), Some(h)) = (&a.anchor.quote, &a.anchor.quote_hash) {
            ensure!(hash(q) == *h, "标注原文校验失败");
        }
        items.push(a);
    }
    items.sort_by(|a, b| a.file.cmp(&b.file));
    Ok(items)
}
fn read(root: &Path) -> Result<Option<Vec<u8>>> {
    let dir = root.join(".zcv");
    ensure!(!dir.is_symlink(), "标注目录不能是符号链接");
    match fs::read(root.join(FILE)) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
impl Root {
    fn save(&mut self, root: &Path) -> Result<()> {
        ensure!(
            read(root)? == self.disk,
            "标注文件已被外部修改，请检查文件后重试"
        );
        let path = root.join(FILE);
        let dir = root.join(".zcv");
        if self.items.is_empty() {
            if self.disk.is_some() {
                fs::remove_file(path)?;
                if let Err(e) = fs::remove_dir(dir)
                    && e.kind() != ErrorKind::DirectoryNotEmpty
                {
                    return Err(e.into());
                }
            }
            self.disk = None;
        } else {
            self.items.sort_by(|a, b| {
                (&a.file, a.anchor.start_line, &a.id).cmp(&(&b.file, b.anchor.start_line, &b.id))
            });
            let mut bytes = serde_json::to_vec_pretty(&Document {
                version: 1,
                annotations: self.items.iter().collect(),
            })?;
            bytes.push(b'\n');
            fs::create_dir_all(&dir)?;
            let tmp = dir.join(unique());
            let mut file = OpenOptions::new().create_new(true).write(true).open(&tmp)?;
            let result = (|| {
                file.write_all(&bytes)?;
                file.sync_all()?;
                drop(file);
                fs::rename(&tmp, path)
            })();
            if let Err(e) = result {
                fs::remove_file(tmp).context("清理标注临时文件失败")?;
                return Err(e.into());
            }
            self.disk = Some(bytes);
        }
        Ok(())
    }
}

fn line_range(s: &Snapshot, start: usize, end: usize) -> Option<TextRange> {
    if start == 0 || start > end || end > s.line_count() {
        return None;
    }
    let a = s.line_start(Line::new(start - 1)).ok()?;
    let b = s
        .line_start(Line::new(end))
        .ok()
        .and_then(|p| p.checked_sub(1))
        .unwrap_or(s.len_bytes());
    TextRange::new(a, b).ok()
}
fn context(s: &Snapshot, line: usize) -> String {
    if line == 0 {
        return String::new();
    }
    line_range(s, line, line)
        .and_then(|r| s.slice_text(r).ok())
        .map(|t| t.to_string())
        .unwrap_or_default()
}
impl CodeAnchor {
    fn capture(s: &Snapshot, r: TextRange) -> Result<Self> {
        let start_line = s.byte_to_point(r.start())?.0.get() + 1;
        let end_line = s.byte_to_point(r.end())?.0.get() + 1;
        let q = s.slice_text(r)?.to_string();
        Ok(Self {
            start_line,
            end_line,
            before: Some(context(s, start_line - 1)),
            after: Some(context(s, end_line + 1)),
            quote_hash: Some(hash(&q)),
            quote: Some(q),
        })
    }
    fn locate(&self, s: &Snapshot) -> Option<TextRange> {
        let original = line_range(s, self.start_line, self.end_line);
        let Some(q) = &self.quote else {
            return original;
        };
        if let Some(r) = original
            && s.slice_text(r).ok()?.to_string() == *q
        {
            return Some(r);
        }
        // 部分行选区没有持久化列号。仅在原行区间内唯一出现时采用该位置。
        if let Some(r) = original
            && !q.is_empty()
        {
            let text = s.slice_text(r).ok()?;
            let text = text.as_ref();
            if let Some(index) = text.find(q)
                && text.rfind(q) == Some(index)
            {
                let a = r.start().checked_add(index)?;
                return TextRange::new(a, a.checked_add(q.len())?).ok();
            }
        }
        if q.is_empty() {
            return None;
        }
        let matches_context = |expected: &str, first: usize, last: usize| {
            !expected.is_empty()
                && line_range(s, first, last)
                    .and_then(|r| s.slice_text(r).ok())
                    .is_some_and(|t| t.as_ref() == expected)
        };
        let step = q.chars().next()?.len_utf8();
        let find = |lo: usize, hi: usize| -> Option<TextRange> {
            let area = line_range(s, lo, hi)?;
            let text = s.slice_text(area).ok()?.to_string();
            let mut best = None;
            let mut score = None;
            let mut offset = 0;
            while let Some(index) = text[offset..].find(q) {
                let pos = offset + index;
                offset = pos + step;
                let a = area.start().checked_add(pos)?;
                let b = a.checked_add(q.len())?;
                let start = s.byte_to_point(a).ok()?.0.get() + 1;
                let end = s.byte_to_point(b).ok()?.0.get() + 1;
                let rank = u8::from(self.before.as_ref().is_some_and(|v| {
                    matches_context(v, start.saturating_sub(v.split('\n').count()), start - 1)
                })) + u8::from(
                    self.after
                        .as_ref()
                        .is_some_and(|v| matches_context(v, end + 1, end + v.split('\n').count())),
                );
                if score == Some(rank) {
                    best = None
                } else if score.is_none_or(|old| rank > old) {
                    score = Some(rank);
                    best = TextRange::new(a, b).ok();
                }
            }
            best
        };
        let count = s.line_count();
        find(
            self.start_line.saturating_sub(50).max(1),
            self.end_line.saturating_add(50).min(count),
        )
        .or_else(|| find(1, count))
    }
}
impl Annotation {
    pub fn source_anchors(&self) -> Option<&(EntityId, Range<Anchor>)> {
        self.binding.as_ref()
    }
    pub fn range(&self, id: EntityId, s: &Snapshot) -> Option<TextRange> {
        let (owner, r) = self.binding.as_ref()?;
        if *owner != id {
            return None;
        }
        TextRange::new(r.start.resolve_in(s).ok()?, r.end.resolve_in(s).ok()?).ok()
    }
    fn bind(&mut self, id: EntityId, s: &Snapshot) {
        self.binding = None;
        self.attachment = Attachment::Detached;
        if let Some(r) = self.anchor.locate(s)
            && let Ok(anchor) = CodeAnchor::capture(s, r)
        {
            if self
                .anchor
                .quote_hash
                .as_ref()
                .is_some_and(|h| Some(h) != anchor.quote_hash.as_ref())
            {
                return;
            }
            self.anchor = anchor;
            self.attach(id, s, r);
        }
    }
    fn attach(&mut self, id: EntityId, s: &Snapshot, r: TextRange) {
        let range = if r.is_empty() {
            let p = s.anchor_before(r.start());
            p..p
        } else {
            s.anchor_range_inside(r)
        };
        self.binding = Some((id, range));
        self.attachment = Attachment::Attached;
    }
    fn refresh(&mut self, id: EntityId, s: &Snapshot) {
        let mut current = self.range(id, s);
        // 整段替换会让 inside 端点交错。只有编辑记录精确覆盖旧区间才能继承新文本。
        if current.is_none_or(|r| r.is_empty())
            && self.attachment != Attachment::Detached
            && let Some((owner, anchors)) = &self.binding
            && *owner == id
            && anchors.start.offset() != anchors.end.offset()
            && let Some(batch) = s.coordinate_edits_since(anchors.start.version())
            && let Some(edit) = batch.patch().edits().iter().find(|edit| {
                let old = edit.old_range();
                old.start() == anchors.start.offset()
                    && old.end() == anchors.end.offset()
                    && !edit.new_range().is_empty()
            })
        {
            current = Some(edit.new_range());
        }
        let Some(r) = current.filter(|r| !r.is_empty() || self.anchor.quote.as_deref() == Some(""))
        else {
            self.attachment = Attachment::Detached;
            return;
        };
        self.attach(id, s, r);
        if self.status == AnnotationStatus::Pending
            && s.slice_text(r)
                .is_ok_and(|t| Some(hash(t.as_ref())) != self.anchor.quote_hash)
        {
            self.attachment = Attachment::NeedsReview;
        }
    }
}
impl Project {
    pub fn take_annotation_startup_errors(&mut self) -> Vec<String> {
        std::mem::take(&mut self.annotations.startup_errors)
    }
    pub fn has_annotations(&self) -> bool {
        self.annotations
            .roots
            .values()
            .any(|root| !root.items.is_empty())
    }

    pub fn annotations_for_path<'a>(
        &'a self,
        path: &'a Path,
    ) -> impl Iterator<Item = &'a Annotation> {
        self.root_for_path(path).into_iter().flat_map(move |root| {
            self.annotations
                .roots
                .get(root)
                .into_iter()
                .flat_map(move |r| {
                    let file = path.strip_prefix(root).expect("路径属于当前项目根");
                    let file = file
                        .to_string_lossy()
                        .replace(std::path::MAIN_SEPARATOR, "/");
                    let start = r.items.partition_point(|a| a.file < file);
                    r.items[start..].iter().take_while(move |a| a.file == file)
                })
        })
    }
    fn report_annotations(result: Result<()>, cx: &mut Context<Self>) -> bool {
        match result {
            Ok(()) => {
                cx.emit(ProjectEvent::AnnotationsChanged);
                true
            }
            Err(e) => {
                cx.emit(ProjectEvent::AnnotationError(format!(
                    "处理项目标注失败：{e:#}"
                )));
                false
            }
        }
    }
    pub(super) fn annotation_event(&mut self, event: &ProjectEvent, cx: &mut Context<Self>) {
        match event {
            ProjectEvent::WorktreeAdded { .. }
            | ProjectEvent::WorktreeRemoved { .. }
            | ProjectEvent::WorktreeRootChanged { .. } => self.load_annotations(cx),
            ProjectEvent::PathChanged { from, to } => {
                let Some(root) = self.root_for_path(from).map(Path::to_owned) else {
                    return;
                };
                if !self
                    .annotations
                    .roots
                    .get(&root)
                    .is_some_and(|r| r.items.iter().any(|a| root.join(&a.file).starts_with(from)))
                {
                    return;
                }
                let result = (|| {
                    let mut source = self.annotations.roots[&root].clone();
                    let dest = self
                        .root_for_path(to)
                        .context("目标文件不在项目中")?
                        .to_owned();
                    let mut moved = vec![];
                    for a in &mut source.items {
                        let path = root.join(&a.file);
                        if path.starts_with(from) {
                            a.file = relative(&dest, &translate_path(&path, from, to))?;
                            moved.push(a.clone());
                        }
                    }
                    if dest != root {
                        let mut target = self
                            .annotations
                            .roots
                            .get(&dest)
                            .context("目标项目标注尚未成功加载")?
                            .clone();
                        for a in moved {
                            ensure!(
                                !target.items.iter().any(|b| b.id == a.id),
                                "目标项目存在同名标注"
                            );
                            source.items.retain(|b| b.id != a.id);
                            target.items.push(a);
                        }
                        target.save(&dest)?;
                        self.annotations.roots.insert(dest, target);
                    }
                    source.save(&root)?;
                    self.annotations.roots.insert(root, source);
                    Ok(())
                })();
                Self::report_annotations(result, cx);
            }
            _ => {}
        }
    }
    pub(super) fn load_annotations(&mut self, cx: &mut Context<Self>) {
        let roots = self.roots().map(Path::to_owned).collect::<Vec<_>>();
        self.annotations.roots.retain(|p, _| roots.contains(p));
        self.annotations
            .author_names
            .retain(|p, _| roots.contains(p));
        for root in roots {
            self.reload_annotations(root, cx);
        }
    }
    pub(super) fn watch_annotations(&mut self, events: &[PathEvent], cx: &mut Context<Self>) {
        let roots = self
            .roots()
            .filter(|root| events.iter().any(|e| root.join(FILE).starts_with(&e.path)))
            .map(Path::to_owned)
            .collect::<Vec<_>>();
        for root in roots {
            self.reload_annotations(root, cx);
        }
    }
    fn reload_annotations(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        let result: Result<bool> = (|| {
            let disk = read(&root)?;
            let old = self.annotations.roots.get(&root);
            if old.is_some_and(|r| r.disk == disk) {
                return Ok(false);
            }
            let mut items = disk.as_deref().map(parse).transpose()?.unwrap_or_default();
            for (buffer, path) in self.buffer_store.opened_file_buffers() {
                let s = buffer.read(cx).text_snapshot();
                for a in items.iter_mut().filter(|a| root.join(&a.file) == path) {
                    if let Some(prev) = old.and_then(|r| {
                        r.items.iter().find(|b| {
                            b.id == a.id
                                && b.file == a.file
                                && b.anchor.quote == a.anchor.quote
                                && b.anchor.start_line == a.anchor.start_line
                                && b.anchor.end_line == a.anchor.end_line
                                && b.binding.is_some()
                        })
                    }) {
                        a.binding = prev.binding.clone();
                        a.anchor = prev.anchor.clone();
                        a.refresh(buffer.entity_id(), &s);
                    } else {
                        a.bind(buffer.entity_id(), &s);
                    }
                }
            }
            let changed = !items.is_empty() || old.is_some_and(|r| !r.items.is_empty());
            self.annotations
                .roots
                .insert(root.clone(), Root { disk, items });
            Ok(changed)
        })();
        match result {
            Ok(false) => {}
            other => {
                Self::report_annotations(
                    other
                        .map(|_| ())
                        .with_context(|| format!("加载 {}", root.join(FILE).display())),
                    cx,
                );
            }
        }
    }
    pub(super) fn bind_annotations(
        &mut self,
        path: &Path,
        buffer: &Entity<LanguageBuffer>,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.root_for_path(path).map(Path::to_owned) else {
            return;
        };
        if let Some(data) = self.annotations.roots.get_mut(&root) {
            for a in data.items.iter_mut().filter(|a| root.join(&a.file) == path) {
                if !a
                    .binding
                    .as_ref()
                    .is_some_and(|b| b.0 == buffer.entity_id())
                {
                    a.bind(buffer.entity_id(), &buffer.read(cx).text_snapshot());
                }
            }
        }
    }
    pub(super) fn refresh_annotations(
        &mut self,
        buffer: &Entity<LanguageBuffer>,
        cx: &mut Context<Self>,
    ) {
        let id = buffer.entity_id();
        let mut changed = false;
        for a in self
            .annotations
            .roots
            .values_mut()
            .flat_map(|r| &mut r.items)
            .filter(|a| a.binding.as_ref().is_some_and(|b| b.0 == id))
        {
            a.refresh(id, &buffer.read(cx).text_snapshot());
            changed = true;
        }
        if changed {
            cx.emit(ProjectEvent::AnnotationsChanged);
        }
    }
    fn modify_annotations(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Vec<Annotation>, String, Option<(EntityId, Snapshot)>) -> Result<()>,
    ) -> bool {
        let result = (|| {
            let root = self
                .root_for_path(path)
                .context("文件不在项目中")?
                .to_owned();
            let mut data = self
                .annotations
                .roots
                .get(&root)
                .context("项目标注尚未成功加载")?
                .clone();
            let snapshot = self
                .buffer_store
                .opened_file_buffers()
                .into_iter()
                .find(|(_, p)| p == path)
                .map(|(b, _)| (b.entity_id(), b.read(cx).text_snapshot()));
            change(&mut data.items, relative(&root, path)?, snapshot)?;
            data.save(&root)?;
            self.annotations.roots.insert(root, data);
            Ok(())
        })();
        Self::report_annotations(result, cx)
    }
    fn annotation_author_name(&mut self, path: &Path) -> Option<String> {
        let root = self.root_for_path(path)?.to_owned();
        self.annotations
            .author_names
            .entry(root.clone())
            .or_insert_with(|| zcv_git::configured_user_name(&root))
            .clone()
    }
    pub fn create_annotation(
        &mut self,
        path: &Path,
        range: TextRange,
        body: String,
        cx: &mut Context<Self>,
    ) -> Option<AnnotationId> {
        let id = unique();
        let author_name = self.annotation_author_name(path);
        self.modify_annotations(path, cx, |items, file, snapshot| {
            ensure!(!body.trim().is_empty(), "标注正文不能为空");
            let (owner, s) = snapshot.context("文档未打开")?;
            let mut a = Annotation {
                id: id.clone(),
                file,
                author: author_name,
                status: AnnotationStatus::Pending,
                body,
                anchor: CodeAnchor::capture(&s, range)?,
                created_at: now(),
                updated_at: now(),
                binding: None,
                attachment: Attachment::Attached,
            };
            a.attach(owner, &s, range);
            items.push(a);
            Ok(())
        })
        .then_some(id)
    }
    fn edit_annotation(
        &mut self,
        path: &Path,
        id: &str,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Annotation, Option<(EntityId, Snapshot)>) -> Result<()>,
    ) -> bool {
        self.modify_annotations(path, cx, |items, file, snapshot| {
            let a = items
                .iter_mut()
                .find(|a| a.file == file && a.id == id)
                .context("标注已不存在")?;
            edit(a, snapshot)?;
            a.updated_at = now();
            Ok(())
        })
    }
    pub fn update_annotation_body(
        &mut self,
        path: &Path,
        id: &str,
        body: String,
        cx: &mut Context<Self>,
    ) -> bool {
        self.edit_annotation(path, id, cx, |a, _| {
            ensure!(!body.trim().is_empty(), "标注正文不能为空");
            a.body = body;
            Ok(())
        })
    }
    pub fn set_annotation_status(
        &mut self,
        path: &Path,
        id: &str,
        status: AnnotationStatus,
        cx: &mut Context<Self>,
    ) -> bool {
        self.edit_annotation(path, id, cx, |a, s| {
            a.status = status;
            if let Some((owner, s)) = s {
                a.refresh(owner, &s)
            }
            Ok(())
        })
    }
    pub fn accept_updated_code(&mut self, path: &Path, id: &str, cx: &mut Context<Self>) -> bool {
        self.edit_annotation(path, id, cx, |a, s| {
            let (owner, s) = s.context("文档未打开")?;
            ensure!(a.attachment == Attachment::NeedsReview, "标注当前不可验收");
            let r = a.range(owner, &s).context("无法定位标注")?;
            a.anchor = CodeAnchor::capture(&s, r)?;
            a.attach(owner, &s, r);
            a.status = AnnotationStatus::Resolved;
            Ok(())
        })
    }
    pub fn delete_annotation(&mut self, path: &Path, id: &str, cx: &mut Context<Self>) -> bool {
        self.modify_annotations(path, cx, |items, file, _| {
            let len = items.len();
            items.retain(|a| a.id != id || a.file != file);
            ensure!(items.len() != len, "标注已不存在");
            Ok(())
        })
    }
}
fn relative(root: &Path, path: &Path) -> Result<String> {
    let file = path
        .strip_prefix(root)?
        .to_str()
        .context("标注路径不是 UTF-8")?
        .replace(std::path::MAIN_SEPARATOR, "/");
    ensure!(!file.is_empty() && !file.contains('\\'), "无效的标注路径");
    Ok(file)
}

#[cfg(test)]
#[path = "tests/annotation_store.rs"]
mod tests;
