//! File Explorer: browse, open, rename, copy, move, delete, upload and
//! download the server's files over SFTP.

use std::collections::HashSet;

use fenestra_core::archive::{self, ArchiveEntry, Format, MissingTool};
use fenestra_core::extras::TrashItem;
use fenestra_core::paths::{self, crumbs, file_name, join, parent};
use fenestra_core::{Entry, EntryKind};
use gpui::{
    div, prelude::*, px, App, ClipboardItem, Context, Entity, ExternalPaths, FocusHandle,
    Focusable, FontWeight, Global, KeyDownEvent, MouseButton, MouseDownEvent, SharedString, Task,
    Window,
};

use crate::assets::file_icon;
use crate::desktop::{AppCtx, Dialog, Launch, MenuItem, ToastKind};
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{AppSettings, Theme};
use crate::ui::{self, format_time, glyph, icon, io, size_kb, theme, tool_button};

/// Cut or copied files, shared by every File Explorer window.
#[derive(Default, Clone)]
pub struct FileClipboard {
    pub paths: Vec<String>,
    pub cut: bool,
}

impl Global for FileClipboard {}

/// The Recycle Bin's place in the history and the address bar.
pub const RECYCLE: &str = "\u{1}recycle";

/// A folder inside an archive, as a path Explorer can keep in its history.
pub fn zip_path(file: &str, inner: &str) -> String {
    format!("\u{2}{file}\u{2}{inner}")
}

/// Where a path points: a real folder, a folder inside an archive, or the bin.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Loc {
    Folder(String),
    Archive { file: String, inner: String },
    Recycle,
}

fn loc(path: &str) -> Loc {
    if path == RECYCLE || path.starts_with(&format!("{RECYCLE}/")) {
        Loc::Recycle
    } else if let Some(rest) = path.strip_prefix('\u{2}') {
        let (file, inner) = rest.split_once('\u{2}').unwrap_or((rest, ""));
        Loc::Archive {
            file: file.to_string(),
            inner: inner.to_string(),
        }
    } else {
        Loc::Folder(path.to_string())
    }
}

/// Whether a file name is an archive Explorer opens like a folder.
/// Where a command bar's menu opens: just under the button that was
/// pressed, as in Windows 11.
fn below(p: gpui::Point<gpui::Pixels>) -> gpui::Point<gpui::Pixels> {
    gpui::point(p.x - gpui::px(14.), p.y + gpui::px(20.))
}

/// Files Windows would run: they open with Wine.
fn is_windows_program(name: &str) -> bool {
    name.to_lowercase().ends_with(".exe")
}

fn is_archive(name: &str) -> bool {
    Format::detect(name).is_some()
}

/// Reads the dates archive tools and the bin print.
fn parse_when(s: &str) -> u64 {
    use chrono::{NaiveDateTime, TimeZone};
    let s = s.trim().replace('T', " ");
    for f in [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%m-%d-%Y %H:%M",
        "%d-%m-%Y %H:%M",
    ] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(&s, f) {
            if let Some(t) = chrono::Local.from_local_datetime(&dt).earliest() {
                return t.timestamp().max(0) as u64;
            }
        }
    }
    0
}

fn virtual_entry(name: String, path: String, is_dir: bool, size: u64, modified: u64) -> Entry {
    Entry {
        name,
        path,
        kind: if is_dir {
            EntryKind::Dir
        } else {
            EntryKind::File
        },
        link_to_dir: false,
        size,
        modified,
        mode: 0,
        uid: 0,
        gid: 0,
        owner: String::new(),
        group: String::new(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortBy {
    Name,
    Modified,
    Type,
    Size,
}

pub struct Explorer {
    /// How wide the file list was last drawn, so narrow windows can drop
    /// columns the way Windows does.
    list_width: std::rc::Rc<std::cell::Cell<f32>>,
    ctx: AppCtx,
    path: String,
    back: Vec<String>,
    forward: Vec<String>,
    entries: Vec<Entry>,
    loading: bool,
    error: Option<String>,
    selected: HashSet<String>,
    anchor: Option<usize>,
    search: Entity<TextInput>,
    address: Option<Entity<TextInput>>,
    renaming: Option<(String, Entity<TextInput>)>,
    sort: (SortBy, bool),
    focus: FocusHandle,
    status: Option<String>,
    mounts: Vec<(String, String)>,
    /// The archive open now, with everything in it.
    archive: Option<(String, Vec<ArchiveEntry>)>,
    /// The bin's items, when the bin is open.
    trash: Vec<TrashItem>,
    /// A program the open archive needs and the server lacks.
    missing: Option<MissingTool>,
    _subs: Vec<gpui::Subscription>,
    _task: Option<Task<()>>,
}

impl Explorer {
    pub fn new(
        ctx: AppCtx,
        path: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if !cx.has_global::<FileClipboard>() {
            cx.set_global(FileClipboard::default());
        }
        let search = cx.new(|cx| TextInput::new(cx).placeholder("Search"));
        let subs = vec![cx.subscribe(&search, |_, _, ev, cx| {
            if let InputEvent::Changed = ev {
                cx.notify();
            }
        })];
        let focus = cx.focus_handle();
        focus.focus(window);
        let start = path.unwrap_or_else(|| ctx.server.home.clone());
        let mut this = Self {
            ctx,
            path: start.clone(),
            back: Vec::new(),
            forward: Vec::new(),
            entries: Vec::new(),
            loading: false,
            error: None,
            selected: HashSet::new(),
            list_width: Default::default(),
            anchor: None,
            search,
            address: None,
            renaming: None,
            sort: (SortBy::Name, true),
            focus,
            status: None,
            mounts: Vec::new(),
            archive: None,
            trash: Vec::new(),
            missing: None,
            _subs: subs,
            _task: None,
        };
        this.load(start, cx);
        let server = this.ctx.server.clone();
        let fut = io(cx, async move { server.disks().await });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(disks)) = fut.await {
                let _ = this.update(cx, |e, cx| {
                    e.mounts = disks
                        .into_iter()
                        .filter(|d| !d.mount.starts_with("/boot") && !d.mount.starts_with("/snap"))
                        .map(|d| {
                            let name = if d.mount == "/" {
                                "System".to_string()
                            } else {
                                let n = file_name(&d.mount).to_string();
                                let mut c = n.chars();
                                match c.next() {
                                    Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                                    None => n,
                                }
                            };
                            let free = d.available;
                            (
                                d.mount.clone(),
                                format!(
                                    "{name} ({}) · {} free",
                                    d.mount,
                                    fenestra_core::parse::human_bytes(free)
                                ),
                            )
                        })
                        .collect();
                    cx.notify();
                });
            }
        })
        .detach();
        this
    }

    fn load(&mut self, path: String, cx: &mut Context<Self>) {
        self.loading = true;
        self.error = None;
        self.missing = None;
        self.path = path.clone();
        self.renaming = None;
        let title = match loc(&path) {
            Loc::Recycle => "Recycle Bin".to_string(),
            Loc::Archive { file, inner } if inner.is_empty() => file_name(&file).to_string(),
            Loc::Archive { inner, .. } => file_name(&inner).to_string(),
            Loc::Folder(p) if p == "/" => "/".to_string(),
            Loc::Folder(p) => file_name(&p).to_string(),
        };
        let hint = format!("Search {title}");
        self.search.update(cx, |s, cx| s.set_placeholder(hint, cx));
        self.ctx.set_title(title, cx);
        match loc(&path) {
            Loc::Folder(path) => {
                let session = self.ctx.server.session.clone();
                let fut = io(cx, async move { session.list_dir(&path).await });
                self._task = Some(cx.spawn(async move |this, cx| {
                    let res = fut.await;
                    let _ = this.update(cx, |e, cx| {
                        e.loading = false;
                        match res {
                            Ok(Ok(list)) => e.set_entries(list),
                            Ok(Err(err)) | Err(err) => {
                                e.entries.clear();
                                e.error = Some(friendly(&err.to_string()));
                            }
                        }
                        cx.notify();
                    });
                }));
            }
            Loc::Recycle => {
                let server = self.ctx.server.clone();
                let fut = io(cx, async move { server.list_trash().await });
                self._task = Some(cx.spawn(async move |this, cx| {
                    let res = fut.await;
                    let _ = this.update(cx, |e, cx| {
                        e.loading = false;
                        match res {
                            Ok(Ok(items)) => {
                                let list = items
                                    .iter()
                                    .map(|i| {
                                        virtual_entry(
                                            i.name(),
                                            format!("{RECYCLE}/{}", i.id),
                                            i.is_dir,
                                            i.size,
                                            parse_when(&i.deleted),
                                        )
                                    })
                                    .collect();
                                e.trash = items;
                                e.set_entries(list);
                            }
                            Ok(Err(err)) | Err(err) => {
                                e.entries.clear();
                                e.error = Some(friendly(&err.to_string()));
                            }
                        }
                        cx.notify();
                    });
                }));
            }
            Loc::Archive { file, inner } => {
                if let Some((f, all)) = &self.archive {
                    if f == &file {
                        let list = archive_rows(&file, all, &inner);
                        self.loading = false;
                        self.set_entries(list);
                        cx.notify();
                        return;
                    }
                }
                let server = self.ctx.server.clone();
                let tools = self.ctx.tools.clone();
                let f2 = file.clone();
                let fut = io(cx, async move { server.list_archive(&tools, &f2).await });
                self._task = Some(cx.spawn(async move |this, cx| {
                    let res = fut.await;
                    let _ = this.update(cx, |e, cx| {
                        e.loading = false;
                        match res {
                            Ok(Ok(all)) => {
                                let list = archive_rows(&file, &all, &inner);
                                e.archive = Some((file.clone(), all));
                                e.set_entries(list);
                            }
                            Ok(Err(err)) | Err(err) => {
                                e.entries.clear();
                                if let Some(m) = err.downcast_ref::<MissingTool>() {
                                    e.missing = Some(m.clone());
                                    e.error = Some(format!(
                                        "Opening {} needs {}, which isn't on the server yet.",
                                        file_name(&file),
                                        m.program
                                    ));
                                } else {
                                    e.error = Some(friendly(&err.to_string()));
                                }
                            }
                        }
                        cx.notify();
                    });
                }));
            }
        }
        cx.notify();
    }

    fn set_entries(&mut self, list: Vec<Entry>) {
        self.entries = list;
        let entries = &self.entries;
        self.selected
            .retain(|p| entries.iter().any(|x| &x.path == p));
    }

    fn here(&self) -> Loc {
        loc(&self.path)
    }

    /// The real folder shown, if this isn't an archive or the bin.
    fn folder(&self) -> Option<String> {
        match self.here() {
            Loc::Folder(p) => Some(p),
            _ => None,
        }
    }

    fn navigate(&mut self, path: String, cx: &mut Context<Self>) {
        if path != self.path {
            self.back.push(self.path.clone());
            self.forward.clear();
            self.selected.clear();
            self.anchor = None;
            self.search.update(cx, |s, cx| s.set_text("", cx));
            self.load(path, cx);
        }
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.back.pop() {
            self.forward.push(self.path.clone());
            self.selected.clear();
            self.load(p, cx);
        }
    }

    fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.forward.pop() {
            self.back.push(self.path.clone());
            self.selected.clear();
            self.load(p, cx);
        }
    }

    fn go_up(&mut self, cx: &mut Context<Self>) {
        let up = match self.here() {
            Loc::Folder(p) => parent(&p),
            Loc::Recycle => Some(self.ctx.server.home.clone()),
            Loc::Archive { file, inner } if inner.is_empty() => parent(&file),
            Loc::Archive { file, inner } => Some(zip_path(
                &file,
                &inner
                    .rsplit_once('/')
                    .map(|(a, _)| a.to_string())
                    .unwrap_or_default(),
            )),
        };
        if let Some(p) = up {
            self.navigate(p, cx);
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        // Read archives again, in case they changed on the server.
        if let Loc::Archive { file, .. } = self.here() {
            if self.archive.as_ref().is_some_and(|(f, _)| f == &file) {
                self.archive = None;
            }
        }
        let p = self.path.clone();
        self.load(p, cx);
    }

    fn visible(&self, cx: &App) -> Vec<Entry> {
        let q = self.search.read(cx).text().to_lowercase();
        let show_hidden = cx.global::<AppSettings>().show_hidden;
        let mut v: Vec<Entry> = self
            .entries
            .iter()
            .filter(|e| show_hidden || !e.is_hidden())
            .filter(|e| q.is_empty() || e.name.to_lowercase().contains(&q))
            .cloned()
            .collect();
        let (by, asc) = self.sort;
        v.sort_by(|a, b| {
            let dirs = b.is_dir().cmp(&a.is_dir());
            let o = match by {
                SortBy::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                SortBy::Modified => a.modified.cmp(&b.modified),
                SortBy::Type => paths::kind_label(&a.name, a.is_dir())
                    .cmp(&paths::kind_label(&b.name, b.is_dir())),
                SortBy::Size => a.size.cmp(&b.size),
            };
            dirs.then(if asc { o } else { o.reverse() })
        });
        v
    }

    fn selected_paths(&self) -> Vec<String> {
        let mut v: Vec<String> = self.selected.iter().cloned().collect();
        v.sort();
        v
    }

    fn open_entry(&mut self, e: &Entry, window: &mut Window, cx: &mut Context<Self>) {
        match loc(&e.path) {
            Loc::Recycle => {
                self.restore(window, cx);
                return;
            }
            Loc::Archive { file, inner } => {
                if e.is_dir() {
                    self.navigate(e.path.clone(), cx);
                } else {
                    self.open_from_archive(file, inner, window, cx);
                }
                return;
            }
            Loc::Folder(_) => {}
        }
        if e.is_dir() {
            self.navigate(e.path.clone(), cx);
        } else if is_archive(&e.name) {
            self.navigate(zip_path(&e.path, ""), cx);
        } else if paths::is_image(&e.name) {
            self.ctx.open(Launch::Photos(e.path.clone()), window, cx);
        } else if is_windows_program(&e.name) {
            self.ctx.open(Launch::Exe(e.path.clone()), window, cx);
        } else if paths::is_text_like(&e.name) || e.size < 2 * 1024 * 1024 {
            self.ctx
                .open(Launch::Notepad(Some(e.path.clone())), window, cx);
        } else {
            let ctx = self.ctx.clone();
            let path = e.path.clone();
            let d = Dialog::confirm(
                format!("Open {}?", e.name),
                "Fenestra can't show this kind of file. You can download it to this computer instead.",
                "Download",
                move |_, cx| download(ctx.clone(), vec![path.clone()], cx),
            );
            self.ctx.dialog(d, window, cx);
        }
    }

    fn click_row(
        &mut self,
        i: usize,
        e: &Entry,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window);
        let rows = self.visible(cx);
        let m = ev.modifiers;
        if m.shift {
            let a = self.anchor.unwrap_or(i);
            let (lo, hi) = (a.min(i), a.max(i));
            if !(m.control || m.platform) {
                self.selected.clear();
            }
            for r in &rows[lo..=hi.min(rows.len().saturating_sub(1))] {
                self.selected.insert(r.path.clone());
            }
        } else if m.control || m.platform {
            if !self.selected.remove(&e.path) {
                self.selected.insert(e.path.clone());
            }
            self.anchor = Some(i);
        } else {
            if ev.button == MouseButton::Right && self.selected.contains(&e.path) {
                // Right-click on a selection keeps it.
            } else {
                self.selected.clear();
                self.selected.insert(e.path.clone());
            }
            self.anchor = Some(i);
        }
        if ev.button == MouseButton::Left && ev.click_count == 2 {
            let e = e.clone();
            self.open_entry(&e, window, cx);
        }
        cx.notify();
    }

    // ----- commands -----

    fn new_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.create(true, window, cx)
    }

    fn create(&mut self, folder: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = self.folder() else { return };
        let ctx = self.ctx.clone();
        let this = cx.entity().downgrade();
        let (title, initial) = if folder {
            ("New folder", "New folder")
        } else {
            ("New text document", "New text document.txt")
        };
        let d = Dialog::prompt(
            title,
            format!("It goes in {dir}."),
            initial,
            "Create",
            cx,
            move |name, _, cx| {
                let name = name.trim().to_string();
                if name.is_empty() || name.contains('/') {
                    ctx.toast(
                        ToastKind::Error,
                        "That name won't work",
                        "A name can't be empty or have a / in it.",
                        cx,
                    );
                    return;
                }
                let path = join(&dir, &name);
                let s = ctx.server.session.clone();
                let p2 = path.clone();
                let fut = io(cx, async move {
                    if s.exists(&p2).await? {
                        anyhow::bail!("Something called {} is already here.", file_name(&p2));
                    }
                    if folder {
                        s.mkdir(&p2).await
                    } else {
                        s.write_file(&p2, b"").await
                    }
                });
                let this = this.clone();
                let ctx = ctx.clone();
                cx.spawn(async move |cx| {
                    let res = fut.await;
                    let _ = this.update(cx, |e, cx| match res {
                        Ok(Ok(())) => {
                            e.selected = [path.clone()].into();
                            e.refresh(cx);
                        }
                        Ok(Err(err)) | Err(err) => ctx.toast(
                            ToastKind::Error,
                            "Couldn't create it",
                            friendly(&err.to_string()),
                            cx,
                        ),
                    });
                })
                .detach();
            },
        );
        self.ctx.dialog(d, window, cx);
    }

    fn start_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.folder().is_none() {
            return;
        }
        let Some(path) = self.selected_paths().into_iter().next() else {
            return;
        };
        let name = file_name(&path).to_string();
        let input = cx.new(|cx| TextInput::new(cx).with_text(name.clone()));
        // Select the name without its extension, like Windows does.
        input.update(cx, |i, cx| i.select_all_text(cx));
        input.focus_handle(cx).focus(window);
        let sub = cx.subscribe_in(&input, window, |this, _, ev, window, cx| match ev {
            InputEvent::Submit => this.finish_rename(window, cx),
            InputEvent::Blur => this.finish_rename(window, cx),
            _ => {}
        });
        self._subs.push(sub);
        self.renaming = Some((path, input));
        cx.notify();
    }

    fn finish_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, input)) = self.renaming.take() else {
            return;
        };
        self.focus.focus(window);
        let new_name = input.read(cx).text().trim().to_string();
        if new_name.is_empty() || new_name == file_name(&path) || new_name.contains('/') {
            cx.notify();
            return;
        }
        let to = join(&parent(&path).unwrap_or_else(|| "/".into()), &new_name);
        let s = self.ctx.server.session.clone();
        let (from, to2) = (path.clone(), to.clone());
        let fut = io(cx, async move { s.rename(&from, &to2).await });
        let ctx = self.ctx.clone();
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |e, cx| match res {
                Ok(Ok(())) => {
                    e.selected = [to.clone()].into();
                    e.refresh(cx);
                }
                Ok(Err(err)) | Err(err) => ctx.toast(
                    ToastKind::Error,
                    "Couldn't rename it",
                    friendly(&err.to_string()),
                    cx,
                ),
            });
        })
        .detach();
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let what = if paths.len() == 1 {
            format!("\"{}\"", file_name(&paths[0]))
        } else {
            format!("these {} items", paths.len())
        };
        let ctx = self.ctx.clone();
        let this = cx.entity().downgrade();
        let d = Dialog::confirm(
            format!("Delete {what}?"),
            "This deletes them from the server for good. They don't go to the Recycle Bin.",
            "Delete",
            move |_, cx| {
                let s = ctx.server.session.clone();
                let p = paths.clone();
                let fut = io(cx, async move { s.remove(&p).await });
                let this = this.clone();
                let ctx = ctx.clone();
                cx.spawn(async move |cx| {
                    let res = fut.await;
                    let _ = this.update(cx, |e, cx| {
                        if let Ok(Err(err)) | Err(err) = res {
                            ctx.toast(
                                ToastKind::Error,
                                "Couldn't delete everything",
                                friendly(&err.to_string()),
                                cx,
                            );
                        }
                        e.selected.clear();
                        e.refresh(cx);
                    });
                })
                .detach();
            },
        )
        .danger();
        self.ctx.dialog(d, window, cx);
    }

    // ----- archives -----

    /// Opens a file from inside an archive: copies it out to a scratch
    /// folder on the server and opens that copy, as Windows does.
    fn open_from_archive(
        &mut self,
        file: String,
        inner: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let server = self.ctx.server.clone();
        let tools = self.ctx.tools.clone();
        let name = file_name(&inner).to_string();
        let ctx = self.ctx.clone();
        self.status = Some(format!("Opening {name}…"));
        let fut = io(cx, async move {
            let dir = server
                .session
                .exec("d=$(mktemp -d /tmp/fenestra-open.XXXXXX) && echo \"$d\"")
                .await?
                .into_result()?;
            let dir = dir.trim().to_string();
            server
                .extract_items(&tools, &file, &[(inner.clone(), false)], &dir)
                .await?;
            anyhow::Ok(join(&dir, file_name(&inner)))
        });
        let weak = window.window_handle();
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |e, cx| {
                e.status = None;
                match res {
                    Ok(Ok(path)) => {
                        let ctx = e.ctx.clone();
                        let _ = weak.update(cx, |_, window, cx| {
                            let launch = if paths::is_image(&name) {
                                Launch::Photos(path)
                            } else {
                                Launch::Notepad(Some(path))
                            };
                            ctx.open(launch, window, cx);
                        });
                    }
                    Ok(Err(err)) | Err(err) => ctx.toast(
                        ToastKind::Error,
                        format!("Couldn't open {name}"),
                        friendly(&err.to_string()),
                        cx,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Extract all: unpacks the archive into a new folder next to it and
    /// opens that folder.
    fn extract_all(&mut self, file: String, cx: &mut Context<Self>) {
        let server = self.ctx.server.clone();
        let tools = self.ctx.tools.clone();
        let ctx = self.ctx.clone();
        let name = file_name(&file).to_string();
        self.status = Some(format!("Extracting {name}…"));
        let f2 = file.clone();
        let fut = io(cx, async move { server.extract_all(&tools, &f2).await });
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |e, cx| {
                e.status = None;
                match res {
                    Ok(Ok(dest)) => {
                        ctx.toast(
                            ToastKind::Success,
                            format!("Extracted {name}"),
                            format!("Everything is in {dest}."),
                            cx,
                        );
                        e.navigate(dest, cx);
                    }
                    Ok(Err(err)) | Err(err) => e.archive_failed(err, "Couldn't extract it", cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Packs the selected items into a new archive in this folder.
    fn compress(&mut self, format: Format, cx: &mut Context<Self>) {
        let Some(dir) = self.folder() else { return };
        let names: Vec<String> = self
            .selected_paths()
            .iter()
            .map(|p| file_name(p).to_string())
            .collect();
        if names.is_empty() {
            return;
        }
        let base = if names.len() == 1 {
            let n = &names[0];
            match Format::detect(n) {
                Some(f) => f.stem(n),
                None => match n.rfind('.') {
                    Some(i)
                        if i > 0 && !self.entries.iter().any(|e| e.name == *n && e.is_dir()) =>
                    {
                        n[..i].to_string()
                    }
                    _ => n.clone(),
                },
            }
        } else if dir == "/" {
            "Archive".to_string()
        } else {
            file_name(&dir).to_string()
        };
        let server = self.ctx.server.clone();
        let tools = self.ctx.tools.clone();
        self.status = Some(format!("Compressing to {}…", format.short()));
        let fut = io(cx, async move {
            server.compress(&tools, &dir, &names, &base, format).await
        });
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |e, cx| {
                e.status = None;
                match res {
                    Ok(Ok(out)) => {
                        e.selected = [out].into();
                        e.refresh(cx);
                    }
                    Ok(Err(err)) | Err(err) => e.archive_failed(err, "Couldn't compress it", cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Shows why an archive job failed. A missing program gets an offer to
    /// install it.
    fn archive_failed(&mut self, err: anyhow::Error, title: &str, cx: &mut Context<Self>) {
        if let Some(m) = err.downcast_ref::<MissingTool>() {
            self.missing = Some(m.clone());
            self.offer_install(m.clone(), cx);
        } else {
            self.ctx.toast(
                ToastKind::Error,
                title.to_string(),
                friendly(&err.to_string()),
                cx,
            );
        }
    }

    fn offer_install(&mut self, tool: MissingTool, cx: &mut Context<Self>) {
        let ctx = self.ctx.clone();
        let this = cx.entity().downgrade();
        let d = Dialog::confirm(
            format!("Install {} on the server?", tool.program),
            format!(
                "{} isn't on the server yet. Fenestra can install the {} package with apt. It asks for admin permission first.",
                tool.program, tool.package
            ),
            "Install",
            move |_, cx| {
                let (ctx, this, tool) = (ctx.clone(), this.clone(), tool.clone());
                let server = ctx.server.clone();
                let tools = ctx.tools.clone();
                ctx.toast(
                    ToastKind::Info,
                    format!("Installing {}…", tool.program),
                    "This can take a minute.",
                    cx,
                );
                cx.spawn(async move |cx| {
                    let reason = format!("Install {} with apt", tool.package);
                    let res = ui::admin(&ctx, &reason, cx, || {
                        let (server, tools, tool) = (server.clone(), tools.clone(), tool.clone());
                        async move { server.install_tool(&tools, &tool).await }
                    })
                    .await;
                    let _ = this.update(cx, |e, cx| match res {
                        Ok(()) => {
                            ctx.toast(
                                ToastKind::Success,
                                format!("{} is installed", tool.program),
                                "Try that again now.",
                                cx,
                            );
                            e.missing = None;
                            e.refresh(cx);
                        }
                        Err(err) if ui::is_cancelled(&err) => {}
                        Err(err) => ctx.toast(
                            ToastKind::Error,
                            format!("Couldn't install {}", tool.program),
                            err.to_string(),
                            cx,
                        ),
                    });
                })
                .detach();
            },
        );
        self.ctx.dialog_app(d, cx);
    }

    // ----- recycle bin -----

    fn selected_trash(&self) -> Vec<TrashItem> {
        let sel = self.selected_paths();
        self.trash
            .iter()
            .filter(|i| sel.contains(&format!("{RECYCLE}/{}", i.id)))
            .cloned()
            .collect()
    }

    fn restore(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let items = self.selected_trash();
        self.restore_items(items, cx);
    }

    fn restore_items(&mut self, items: Vec<TrashItem>, cx: &mut Context<Self>) {
        if items.is_empty() {
            return;
        }
        let server = self.ctx.server.clone();
        let ctx = self.ctx.clone();
        let n = items.len();
        let fut = io(cx, async move { server.restore(&items).await });
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |e, cx| {
                match res {
                    Ok(Ok(())) => ctx.toast(
                        ToastKind::Success,
                        if n == 1 {
                            "Restored 1 item".to_string()
                        } else {
                            format!("Restored {n} items")
                        },
                        "They're back where they were.",
                        cx,
                    ),
                    Ok(Err(err)) | Err(err) => ctx.toast(
                        ToastKind::Error,
                        "Couldn't restore everything",
                        friendly(&err.to_string()),
                        cx,
                    ),
                }
                e.selected.clear();
                e.refresh(cx);
            });
        })
        .detach();
    }

    fn empty_bin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ctx = self.ctx.clone();
        let this = cx.entity().downgrade();
        let d = Dialog::confirm(
            "Empty the Recycle Bin?",
            "Everything in it is deleted for good.",
            "Empty Recycle Bin",
            move |_, cx| {
                let server = ctx.server.clone();
                let fut = io(cx, async move { server.delete_from_trash(&[]).await });
                let (this, ctx) = (this.clone(), ctx.clone());
                cx.spawn(async move |cx| {
                    let res = fut.await;
                    let _ = this.update(cx, |e, cx| {
                        if let Ok(Err(err)) | Err(err) = res {
                            ctx.toast(
                                ToastKind::Error,
                                "Couldn't empty it",
                                friendly(&err.to_string()),
                                cx,
                            );
                        }
                        e.refresh(cx);
                    });
                })
                .detach();
            },
        )
        .danger();
        self.ctx.dialog(d, window, cx);
    }

    /// Delete key: to the Recycle Bin. Shift+Delete, or Delete inside the
    /// bin: gone for good, after a question.
    fn delete_or_trash(&mut self, permanent: bool, window: &mut Window, cx: &mut Context<Self>) {
        match self.here() {
            Loc::Archive { .. } => {
                self.ctx.toast(
                    ToastKind::Info,
                    "Archives are read-only here",
                    "Extract it first to change what's inside.",
                    cx,
                );
            }
            Loc::Recycle => {
                let items = self.selected_trash();
                if items.is_empty() {
                    return;
                }
                let ids: Vec<String> = items.iter().map(|i| i.id.clone()).collect();
                let what = if ids.len() == 1 {
                    format!("\"{}\"", items[0].name())
                } else {
                    format!("these {} items", ids.len())
                };
                let ctx = self.ctx.clone();
                let this = cx.entity().downgrade();
                let d = Dialog::confirm(
                    format!("Delete {what} for good?"),
                    "They can't be restored after this.",
                    "Delete",
                    move |_, cx| {
                        let server = ctx.server.clone();
                        let ids = ids.clone();
                        let fut = io(cx, async move { server.delete_from_trash(&ids).await });
                        let (this, ctx) = (this.clone(), ctx.clone());
                        cx.spawn(async move |cx| {
                            let res = fut.await;
                            let _ = this.update(cx, |e, cx| {
                                if let Ok(Err(err)) | Err(err) = res {
                                    ctx.toast(
                                        ToastKind::Error,
                                        "Couldn't delete it",
                                        friendly(&err.to_string()),
                                        cx,
                                    );
                                }
                                e.selected.clear();
                                e.refresh(cx);
                            });
                        })
                        .detach();
                    },
                )
                .danger();
                self.ctx.dialog(d, window, cx);
            }
            Loc::Folder(_) if permanent => self.delete(window, cx),
            Loc::Folder(_) => {
                let paths = self.selected_paths();
                if paths.is_empty() {
                    return;
                }
                let server = self.ctx.server.clone();
                let ctx = self.ctx.clone();
                let p2 = paths.clone();
                let fut = io(cx, async move { server.trash(&p2).await });
                cx.spawn_in(window, async move |this, cx| {
                    let res = fut.await;
                    let _ = this.update_in(cx, |e, window, cx| {
                        match res {
                            Ok(Ok(())) => {
                                e.selected.clear();
                                ctx.bin_changed(cx);
                            }
                            Ok(Err(err)) | Err(err) => {
                                // Some places can't be moved to the bin (no
                                // permission, another disk). Offer the real delete.
                                let reason = friendly(&err.to_string());
                                let this = cx.entity().downgrade();
                                let ctx2 = ctx.clone();
                                let d = Dialog::confirm(
                                    "Delete for good instead?",
                                    format!("This couldn't go to the Recycle Bin. {reason}"),
                                    "Delete for good",
                                    move |_, cx| {
                                        let s = ctx2.server.session.clone();
                                        let p = paths.clone();
                                        let fut = io(cx, async move { s.remove(&p).await });
                                        let (this, ctx2) = (this.clone(), ctx2.clone());
                                        cx.spawn(async move |cx| {
                                            let res = fut.await;
                                            let _ = this.update(cx, |e, cx| {
                                                if let Ok(Err(err)) | Err(err) = res {
                                                    ctx2.toast(
                                                        ToastKind::Error,
                                                        "Couldn't delete everything",
                                                        friendly(&err.to_string()),
                                                        cx,
                                                    );
                                                }
                                                e.selected.clear();
                                                e.refresh(cx);
                                            });
                                        })
                                        .detach();
                                    },
                                )
                                .danger();
                                ctx.dialog(d, window, cx);
                            }
                        }
                        e.refresh(cx);
                    });
                })
                .detach();
            }
        }
    }

    fn clip(&mut self, cut: bool, cx: &mut Context<Self>) {
        match self.here() {
            Loc::Recycle => return,
            Loc::Archive { .. } if cut => return,
            _ => {}
        }
        let paths = self.selected_paths();
        if !paths.is_empty() {
            cx.set_global(FileClipboard { paths, cut });
            cx.notify();
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let clip = cx.global::<FileClipboard>().clone();
        if clip.paths.is_empty() {
            return;
        }
        let Some(dest) = self.folder() else {
            self.ctx.toast(
                ToastKind::Info,
                "Can't paste here",
                "Paste into a folder. Archives here are read-only.",
                cx,
            );
            return;
        };
        let ctx = self.ctx.clone();
        // Items copied from inside an archive come out of it on paste.
        if let Some(Loc::Archive { file, .. }) = clip.paths.first().map(|p| loc(p)) {
            let all = self
                .archive
                .as_ref()
                .filter(|(f, _)| f == &file)
                .map(|(_, a)| a.clone());
            let items: Vec<(String, bool)> = clip
                .paths
                .iter()
                .filter_map(|p| match loc(p) {
                    Loc::Archive { inner, .. } => {
                        let is_dir = all.as_ref().is_some_and(|a| {
                            a.iter().any(|e| {
                                (e.path == inner && e.is_dir)
                                    || e.path.starts_with(&format!("{inner}/"))
                            })
                        });
                        Some((inner, is_dir))
                    }
                    _ => None,
                })
                .collect();
            let server = self.ctx.server.clone();
            let tools = self.ctx.tools.clone();
            self.status = Some("Extracting…".into());
            let fut = io(cx, async move {
                server.extract_items(&tools, &file, &items, &dest).await
            });
            cx.spawn(async move |this, cx| {
                let res = fut.await;
                let _ = this.update(cx, |e, cx| {
                    e.status = None;
                    if let Ok(Err(err)) | Err(err) = res {
                        e.archive_failed(err, "Couldn't copy it out", cx);
                    }
                    e.refresh(cx);
                });
            })
            .detach();
            cx.notify();
            return;
        }
        let s = self.ctx.server.session.clone();
        let fut = io(cx, async move {
            if clip.cut {
                s.move_into(&clip.paths, &dest).await
            } else {
                s.copy_into(&clip.paths, &dest).await
            }
        });
        let cut = cx.global::<FileClipboard>().cut;
        self.status = Some(if cut {
            "Moving…".into()
        } else {
            "Copying…".into()
        });
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |e, cx| {
                e.status = None;
                match res {
                    Ok(Ok(())) => {
                        if cut {
                            cx.set_global(FileClipboard::default());
                        }
                    }
                    Ok(Err(err)) | Err(err) => ctx.toast(
                        ToastKind::Error,
                        "Couldn't paste",
                        friendly(&err.to_string()),
                        cx,
                    ),
                }
                e.refresh(cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn upload_dialog(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |e, cx| e.upload(paths, cx));
            }
        })
        .detach();
    }

    fn upload(&mut self, files: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        let Some(dest) = self.folder() else { return };
        let s = self.ctx.server.session.clone();
        let count = files.len();
        let ctx = self.ctx.clone();
        self.status = Some(format!(
            "Uploading {count} file{}…",
            if count == 1 { "" } else { "s" }
        ));
        let fut = io(cx, async move {
            let mut done = 0;
            for f in files {
                if f.is_dir() {
                    continue;
                }
                let name = f
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                s.upload(&f, &join(&dest, &name), |_, _| {}).await?;
                done += 1;
            }
            anyhow::Ok(done)
        });
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |e, cx| {
                e.status = None;
                match res {
                    Ok(Ok(n)) => ctx.toast(
                        ToastKind::Success,
                        "Upload finished",
                        format!("{n} file(s) are on the server."),
                        cx,
                    ),
                    Ok(Err(err)) | Err(err) => ctx.toast(
                        ToastKind::Error,
                        "Upload stopped",
                        friendly(&err.to_string()),
                        cx,
                    ),
                }
                e.refresh(cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn open_terminal_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = match self.here() {
            Loc::Folder(p) => p,
            Loc::Archive { file, .. } => parent(&file).unwrap_or_else(|| "/".into()),
            Loc::Recycle => self.ctx.server.home.clone(),
        };
        self.ctx.open(
            Launch::Terminal {
                dir: Some(dir),
                command: None,
            },
            window,
            cx,
        );
    }

    fn properties(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(here) = self.folder().or_else(|| match self.here() {
            Loc::Archive { file, .. } => Some(file),
            _ => None,
        }) else {
            return;
        };
        let p = self
            .selected_paths()
            .into_iter()
            .next()
            .filter(|p| matches!(loc(p), Loc::Folder(_)))
            .unwrap_or(here);
        self.ctx.open(Launch::Properties(p), window, cx);
    }

    fn edit_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start = match self.here() {
            Loc::Folder(p) => p,
            Loc::Archive { file, .. } => file,
            Loc::Recycle => "Recycle Bin".into(),
        };
        let input = cx.new(|cx| TextInput::new(cx).with_text(start));
        input.update(cx, |i, cx| i.select_all_text(cx));
        input.focus_handle(cx).focus(window);
        let sub = cx.subscribe_in(&input, window, |this, input, ev, window, cx| match ev {
            InputEvent::Submit => {
                let mut p = input.read(cx).text().trim().to_string();
                if let Some(rest) = p.strip_prefix('~') {
                    p = format!("{}{}", this.ctx.server.home, rest);
                }
                this.address = None;
                this.focus.focus(window);
                if p.eq_ignore_ascii_case("recycle bin") || p.eq_ignore_ascii_case("trash") {
                    this.navigate(RECYCLE.into(), cx);
                } else if p.starts_with('/') {
                    this.navigate(p, cx);
                }
                cx.notify();
            }
            InputEvent::Blur => {
                this.address = None;
                cx.notify();
            }
            _ => {}
        });
        self._subs.push(sub);
        self.address = Some(input);
        cx.notify();
    }

    fn icons_view(&self, cx: &App) -> bool {
        cx.global::<AppSettings>().explorer_icons
    }

    /// Arrow keys, Home and End move the selection through the files, and
    /// Shift extends it, as in Windows' File Explorer.
    fn move_selection(&mut self, key: &str, extend: bool, cx: &mut Context<Self>) {
        let rows = self.visible(cx);
        if rows.is_empty() {
            return;
        }
        let last = rows.len() - 1;
        let current = rows
            .iter()
            .rposition(|r| self.selected.contains(&r.path))
            .or(self.anchor);
        let next = match (key, current) {
            ("home", _) => 0,
            ("end", _) => last,
            (_, None) => 0,
            ("up" | "left", Some(i)) => i.saturating_sub(1),
            (_, Some(i)) => (i + 1).min(last),
        };
        if extend {
            let a = self.anchor.unwrap_or(current.unwrap_or(next));
            let (lo, hi) = (a.min(next), a.max(next));
            self.selected = rows[lo..=hi].iter().map(|r| r.path.clone()).collect();
        } else {
            self.selected.clear();
            self.selected.insert(rows[next].path.clone());
            self.anchor = Some(next);
        }
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming.is_some()
            || self.address.is_some()
            || self.search.read(cx).is_focused(window)
        {
            return;
        }
        let k = &e.keystroke;
        let cmd = k.modifiers.control || k.modifiers.platform;
        match k.key.as_str() {
            "delete" => self.delete_or_trash(k.modifiers.shift, window, cx),
            "f2" => self.start_rename(window, cx),
            "f5" => self.refresh(cx),
            // Windows 11: Backspace goes back, Alt+Up goes up a folder.
            "backspace" => self.go_back(cx),
            "up" if k.modifiers.alt => self.go_up(cx),
            "up" | "down" | "home" | "end" if !k.modifiers.alt => {
                self.move_selection(&k.key, k.modifiers.shift, cx)
            }
            "left" | "right" if !k.modifiers.alt && self.icons_view(cx) => {
                self.move_selection(&k.key, k.modifiers.shift, cx)
            }
            "left" if k.modifiers.alt => self.go_back(cx),
            "right" if k.modifiers.alt => self.go_forward(cx),
            "z" if cmd && matches!(self.here(), Loc::Recycle) => self.restore(window, cx),
            "enter" => {
                if let Some(p) = self.selected_paths().into_iter().next() {
                    if let Some(entry) = self.entries.iter().find(|x| x.path == p).cloned() {
                        self.open_entry(&entry, window, cx);
                    }
                }
            }
            "a" if cmd => {
                self.selected = self.visible(cx).into_iter().map(|e| e.path).collect();
                cx.notify();
            }
            "c" if cmd => self.clip(false, cx),
            "x" if cmd => self.clip(true, cx),
            "v" if cmd => self.paste(cx),
            "n" if cmd && k.modifiers.shift => self.new_folder(window, cx),
            "l" if cmd => self.edit_address(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn item_menu(&mut self, pos: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let w = |f: fn(&mut Explorer, &mut Window, &mut Context<Explorer>)| {
            let this = this.clone();
            move |window: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |e, cx| f(e, window, cx));
            }
        };
        let sel = self.selected_paths();
        let one = sel.len() == 1;
        let first = sel.first().cloned().unwrap_or_default();
        let is_dir = self.entries.iter().any(|e| e.path == first && e.is_dir());
        match self.here() {
            Loc::Recycle => {
                let items = vec![
                    MenuItem::new("Restore", "undo", w(|e, w, cx| e.restore(w, cx))),
                    MenuItem::separator(),
                    MenuItem::new(
                        "Delete for good",
                        "delete",
                        w(|e, w, cx| e.delete_or_trash(true, w, cx)),
                    )
                    .shortcut("Del")
                    .danger(),
                ];
                self.ctx.menu(pos, items, cx);
                return;
            }
            Loc::Archive { file, .. } => {
                let f = file.clone();
                let items = vec![
                    MenuItem::new(
                        "Open",
                        if is_dir { "folder" } else { "note" },
                        w(|e, w, cx| {
                            if let Some(p) = e.selected_paths().into_iter().next() {
                                if let Some(entry) = e.entries.iter().find(|x| x.path == p).cloned()
                                {
                                    e.open_entry(&entry, w, cx);
                                }
                            }
                        }),
                    )
                    .enabled(one),
                    MenuItem::new("Copy", "copy", w(|e, _, cx| e.clip(false, cx)))
                        .shortcut("Ctrl+C"),
                    MenuItem::separator(),
                    MenuItem::new("Extract all…", "extract", {
                        let this = this.clone();
                        move |_, cx| {
                            let f = f.clone();
                            let _ = this.update(cx, |e, cx| e.extract_all(f, cx));
                        }
                    }),
                ];
                self.ctx.menu(pos, items, cx);
                return;
            }
            Loc::Folder(_) => {}
        }
        let archive_one = one && !is_dir && is_archive(file_name(&first));
        let ctx = self.ctx.clone();
        let (c1, c2, c3) = (ctx.clone(), ctx.clone(), ctx.clone());
        let (f1, f2, f3) = (first.clone(), first.clone(), first.clone());
        let sel2 = sel.clone();
        let items = vec![
            MenuItem::new(
                "Open",
                if is_dir { "folder" } else { "note" },
                w(|e, w, cx| {
                    if let Some(p) = e.selected_paths().into_iter().next() {
                        if let Some(entry) = e.entries.iter().find(|x| x.path == p).cloned() {
                            e.open_entry(&entry, w, cx);
                        }
                    }
                }),
            )
            .enabled(one),
            MenuItem::new("Open with Notepad", "note", move |w, cx| {
                c1.open(Launch::Notepad(Some(f1.clone())), w, cx)
            })
            .enabled(one && !is_dir),
            MenuItem::new("Open in Terminal", "terminal", move |w, cx| {
                let dir = if is_dir {
                    f2.clone()
                } else {
                    parent(&f2).unwrap_or_else(|| "/".into())
                };
                c2.open(
                    Launch::Terminal {
                        dir: Some(dir),
                        command: None,
                    },
                    w,
                    cx,
                )
            })
            .enabled(one),
            MenuItem::separator(),
            MenuItem::new("Extract all…", "extract", {
                let this = this.clone();
                let f = first.clone();
                move |_, cx| {
                    let f = f.clone();
                    let _ = this.update(cx, |e, cx| e.extract_all(f, cx));
                }
            })
            .enabled(archive_one),
            MenuItem::new(
                "Compress to ZIP file",
                "compress",
                w(|e, _, cx| e.compress(Format::Zip, cx)),
            ),
            MenuItem::new(
                "Compress to 7z file",
                "compress",
                w(|e, _, cx| e.compress(Format::SevenZip, cx)),
            ),
            MenuItem::new(
                "Compress to TAR.GZ file",
                "compress",
                w(|e, _, cx| e.compress(Format::TarGz, cx)),
            ),
            MenuItem::separator(),
            MenuItem::new("Cut", "cut", w(|e, _, cx| e.clip(true, cx))).shortcut("Ctrl+X"),
            MenuItem::new("Copy", "copy", w(|e, _, cx| e.clip(false, cx))).shortcut("Ctrl+C"),
            MenuItem::new("Rename", "rename", w(|e, w, cx| e.start_rename(w, cx)))
                .shortcut("F2")
                .enabled(one),
            MenuItem::new(
                "Delete",
                "bin",
                w(|e, w, cx| e.delete_or_trash(false, w, cx)),
            )
            .shortcut("Del"),
            MenuItem::new("Delete for good", "delete", w(|e, w, cx| e.delete(w, cx)))
                .shortcut("Shift+Del")
                .danger(),
            MenuItem::separator(),
            MenuItem::new("Download", "download", move |_, cx| {
                download(c3.clone(), sel2.clone(), cx)
            }),
            MenuItem::new("Copy path", "link", move |_, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(f3.clone()))
            })
            .enabled(one),
            MenuItem::new("Properties", "info", w(|e, w, cx| e.properties(w, cx))),
        ];
        self.ctx.menu(pos, items, cx);
    }

    fn background_menu(&mut self, pos: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let w = |f: fn(&mut Explorer, &mut Window, &mut Context<Explorer>)| {
            let this = this.clone();
            move |window: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |e, cx| f(e, window, cx));
            }
        };
        let can_paste = !cx.global::<FileClipboard>().paths.is_empty();
        match self.here() {
            Loc::Recycle => {
                let items = vec![
                    MenuItem::new("Refresh", "refresh", w(|e, _, cx| e.refresh(cx))).shortcut("F5"),
                    MenuItem::separator(),
                    MenuItem::new(
                        "Restore all items",
                        "undo",
                        w(|e, _, cx| {
                            let all = e.trash.clone();
                            e.restore_items(all, cx)
                        }),
                    )
                    .enabled(!self.trash.is_empty()),
                    MenuItem::new("Empty Recycle Bin", "bin", w(|e, w, cx| e.empty_bin(w, cx)))
                        .enabled(!self.trash.is_empty())
                        .danger(),
                ];
                self.ctx.menu(pos, items, cx);
                return;
            }
            Loc::Archive { file, .. } => {
                let items = vec![
                    MenuItem::new("Refresh", "refresh", w(|e, _, cx| e.refresh(cx))).shortcut("F5"),
                    MenuItem::new("Extract all…", "extract", {
                        let this = this.clone();
                        move |_, cx| {
                            let f = file.clone();
                            let _ = this.update(cx, |e, cx| e.extract_all(f, cx));
                        }
                    }),
                ];
                self.ctx.menu(pos, items, cx);
                return;
            }
            Loc::Folder(_) => {}
        }
        let items = vec![
            MenuItem::new("Refresh", "refresh", w(|e, _, cx| e.refresh(cx))).shortcut("F5"),
            MenuItem::separator(),
            MenuItem::new(
                "New folder",
                "new-folder",
                w(|e, w, cx| e.new_folder(w, cx)),
            )
            .shortcut("Ctrl+Shift+N"),
            MenuItem::new(
                "New text document",
                "new-file",
                w(|e, w, cx| e.create(false, w, cx)),
            ),
            MenuItem::new("Paste", "paste", w(|e, _, cx| e.paste(cx)))
                .shortcut("Ctrl+V")
                .enabled(can_paste),
            MenuItem::separator(),
            MenuItem::new(
                "Upload files here",
                "upload",
                w(|e, _, cx| e.upload_dialog(cx)),
            ),
            MenuItem::new(
                "Open in Terminal",
                "terminal",
                w(|e, w, cx| e.open_terminal_here(w, cx)),
            ),
            MenuItem::new(
                "Properties",
                "info",
                w(|e, w, cx| {
                    e.selected.clear();
                    e.properties(w, cx)
                }),
            ),
        ];
        self.ctx.menu(pos, items, cx);
    }
}

fn archive_rows(file: &str, all: &[ArchiveEntry], inner: &str) -> Vec<Entry> {
    archive::children(all, inner)
        .into_iter()
        .map(|c| {
            virtual_entry(
                c.name().to_string(),
                zip_path(file, &c.path),
                c.is_dir,
                c.size,
                c.modified.as_deref().map(parse_when).unwrap_or(0),
            )
        })
        .collect()
}

fn download(ctx: AppCtx, paths: Vec<String>, cx: &mut App) {
    let Some(dir) = dirs_download() else {
        ctx.toast(
            ToastKind::Error,
            "No Downloads folder",
            "Fenestra couldn't find a Downloads folder on this computer.",
            cx,
        );
        return;
    };
    let s = ctx.server.session.clone();
    let d2 = dir.clone();
    let fut = io(cx, async move {
        let mut n = 0;
        for p in paths {
            let meta = s.stat(&p).await?;
            if meta.is_dir() {
                continue;
            }
            s.download(&p, &d2.join(file_name(&p)), |_, _| {}).await?;
            n += 1;
        }
        anyhow::Ok(n)
    });
    cx.spawn(async move |cx| {
        let res = fut.await;
        let _ = cx.update(|cx| match res {
            Ok(Ok(0)) => ctx.toast(
                ToastKind::Info,
                "Nothing to download",
                "Folders can't be downloaded yet; pick files inside them.",
                cx,
            ),
            Ok(Ok(n)) => ctx.toast(
                ToastKind::Success,
                "Download finished",
                format!("{n} file(s) saved in {}.", dir.display()),
                cx,
            ),
            Ok(Err(e)) | Err(e) => ctx.toast(
                ToastKind::Error,
                "Download stopped",
                friendly(&e.to_string()),
                cx,
            ),
        });
    })
    .detach();
}

fn dirs_download() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    let d = std::path::PathBuf::from(home).join("Downloads");
    std::fs::create_dir_all(&d).ok()?;
    Some(d)
}

/// SFTP errors are terse; say what they mean.
pub fn friendly(e: &str) -> String {
    let l = e.to_lowercase();
    if l.contains("permission denied") {
        "You don't have permission for that. Sign in as root, or use Terminal with sudo.".into()
    } else if l.contains("no such file") {
        "That isn't there any more. It may have been moved or deleted.".into()
    } else {
        e.to_string()
    }
}

impl Focusable for Explorer {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Explorer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let rows = self.visible(cx);
        let icons_view = cx.global::<AppSettings>().explorer_icons;
        let has_sel = !self.selected.is_empty();
        let one = self.selected.len() == 1;
        let can_paste = !cx.global::<FileClipboard>().paths.is_empty();
        let hover = t.hover;

        // Address row: back, forward, up, refresh, breadcrumbs, search.
        let nav = |id: &'static str, g: &'static str, enabled: bool| {
            let c = if enabled { t.text } else { t.text_disabled };
            div()
                .id(id)
                .size(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .when(enabled, |d| d.hover(move |s| s.bg(hover)))
                .child(glyph(g, 16., c))
        };
        let address: gpui::AnyElement = if let Some(input) = &self.address {
            div()
                .flex_1()
                .child(ui::text_box(input, window, cx))
                .into_any_element()
        } else {
            let mut bc = div()
                .id("crumbs")
                .flex_1()
                .h(px(32.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(2.))
                .rounded(px(4.))
                .bg(t.input)
                .border_1()
                .border_color(t.control_border)
                .overflow_hidden()
                .text_size(px(13.))
                .child(icon(
                    match self.here() {
                        Loc::Recycle => "recycle-empty",
                        Loc::Archive { .. } => "file-zip",
                        Loc::Folder(_) => "server",
                    },
                    16.,
                ))
                .child(glyph("chevron-right", 12., t.text_muted))
                .on_click(cx.listener(|this, _, w, cx| this.edit_address(w, cx)));
            let all: Vec<(String, String)> = match self.here() {
                Loc::Folder(p) => crumbs(&p),
                Loc::Recycle => vec![("Recycle Bin".to_string(), RECYCLE.to_string())],
                Loc::Archive { file, inner } => {
                    let mut v = crumbs(&file);
                    if let Some(last) = v.last_mut() {
                        last.1 = zip_path(&file, "");
                    }
                    let mut acc = String::new();
                    for part in inner.split('/').filter(|x| !x.is_empty()) {
                        if !acc.is_empty() {
                            acc.push('/');
                        }
                        acc.push_str(part);
                        v.push((part.to_string(), zip_path(&file, &acc)));
                    }
                    v
                }
            };
            let skip = all.len().saturating_sub(6);
            for (i, (name, p)) in all.into_iter().enumerate().skip(skip) {
                let label = if name == "/" {
                    self.ctx.server.info.hostname.clone()
                } else {
                    name
                };
                bc = bc
                    .child(
                        div()
                            .id(("crumb", i))
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(4.))
                            .hover(move |s| s.bg(hover))
                            .whitespace_nowrap()
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.navigate(p.clone(), cx)
                            })),
                    )
                    .child(glyph("chevron-right", 12., t.text_muted));
            }
            bc.into_any_element()
        };
        let address_row = div()
            .h(px(48.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(4.))
            .bg(t.layer)
            .child(
                nav("nav-back", "back", !self.back.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.go_back(cx))),
            )
            .child(
                nav("nav-fwd", "forward", !self.forward.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.go_forward(cx))),
            )
            .child(
                nav("nav-up", "up", self.path != "/" && self.path != RECYCLE)
                    .on_click(cx.listener(|this, _, _, cx| this.go_up(cx))),
            )
            .child(
                nav("nav-refresh", "refresh", true)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
            .child(address)
            .child(
                div()
                    .w(px(240.))
                    .flex()
                    .items_center()
                    .child(ui::text_box(&self.search, window, cx).w_full()),
            );

        // Command bar: what you can do depends on where you are.
        let sep = || div().w(px(1.)).h(px(20.)).mx(px(4.)).bg(t.stroke_strong);
        let here = self.here();
        let first_sel = self.selected_paths().into_iter().next();
        let sel_archive = one
            && first_sel.as_ref().is_some_and(|p| {
                self.entries
                    .iter()
                    .any(|e| &e.path == p && !e.is_dir() && is_archive(&e.name))
            });
        let mut commands = div()
            .h(px(48.))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(2.))
            .bg(t.layer)
            .border_b_1()
            .border_color(t.stroke);
        commands = match &here {
            Loc::Recycle => commands
                .child(
                    tool_button(
                        "cmd-empty",
                        "bin",
                        "Empty Recycle Bin",
                        &t,
                        !self.trash.is_empty(),
                    )
                    .on_click(cx.listener(|this, _, w, cx| this.empty_bin(w, cx))),
                )
                .child(sep())
                .child(
                    tool_button("cmd-restore", "undo", "Restore", &t, has_sel)
                        .on_click(cx.listener(|this, _, w, cx| this.restore(w, cx))),
                )
                .child(
                    tool_button(
                        "cmd-restore-all",
                        "undo",
                        "Restore all",
                        &t,
                        !self.trash.is_empty(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        let all = this.trash.clone();
                        this.restore_items(all, cx)
                    })),
                )
                .child(
                    tool_button("cmd-delete", "delete", "Delete", &t, has_sel)
                        .on_click(cx.listener(|this, _, w, cx| this.delete_or_trash(true, w, cx))),
                ),
            Loc::Archive { file, .. } => {
                let f = file.clone();
                commands
                    .child(
                        tool_button("cmd-extract", "extract", "Extract all", &t, true).on_click(
                            cx.listener(move |this, _, _, cx| this.extract_all(f.clone(), cx)),
                        ),
                    )
                    .child(sep())
                    .child(
                        tool_button("cmd-copy", "copy", "Copy", &t, has_sel)
                            .on_click(cx.listener(|this, _, _, cx| this.clip(false, cx))),
                    )
                    .child(
                        div()
                            .ml(px(8.))
                            .text_size(px(12.))
                            .text_color(t.text_muted)
                            .child("Copy items, then paste them into any folder to take them out."),
                    )
            }
            Loc::Folder(_) => {
                // Laid out like Windows 11's command bar: New, the clipboard
                // icons, Sort, View, and everything else under "…".
                let drop = |id: &'static str, g: &'static str, label: &'static str| {
                    tool_button(id, g, label, &t, true).child(glyph(
                        "chevron-down",
                        10.,
                        t.text_muted,
                    ))
                };
                let sort = self.sort;
                commands
                    .child(drop("cmd-new", "plus", "New").on_click(cx.listener(
                        |this, ev: &gpui::ClickEvent, _, cx| {
                            let me = cx.entity().downgrade();
                            let m2 = me.clone();
                            let items = vec![
                                MenuItem::new("Folder", "new-folder", move |w, cx| {
                                    let _ = me.update(cx, |e, cx| e.new_folder(w, cx));
                                })
                                .shortcut("Ctrl+Shift+N"),
                                MenuItem::new("Text document", "new-file", move |w, cx| {
                                    let _ = m2.update(cx, |e, cx| e.create(false, w, cx));
                                }),
                            ];
                            this.ctx.menu(below(ev.position()), items, cx);
                        },
                    )))
                    .child(sep())
                    .child(
                        tool_button("cmd-cut", "cut", "", &t, has_sel)
                            .on_click(cx.listener(|this, _, _, cx| this.clip(true, cx))),
                    )
                    .child(
                        tool_button("cmd-copy", "copy", "", &t, has_sel)
                            .on_click(cx.listener(|this, _, _, cx| this.clip(false, cx))),
                    )
                    .child(
                        tool_button("cmd-paste", "paste", "", &t, can_paste)
                            .on_click(cx.listener(|this, _, _, cx| this.paste(cx))),
                    )
                    .child(
                        tool_button("cmd-rename", "rename", "", &t, one)
                            .on_click(cx.listener(|this, _, w, cx| this.start_rename(w, cx))),
                    )
                    .child(
                        tool_button("cmd-delete", "bin", "", &t, has_sel).on_click(
                            cx.listener(|this, _, w, cx| this.delete_or_trash(false, w, cx)),
                        ),
                    )
                    .child(sep())
                    .child(drop("cmd-sort", "sort", "Sort").on_click(cx.listener(
                        move |this, ev: &gpui::ClickEvent, _, cx| {
                            let me = cx.entity().downgrade();
                            let by_item = |label: &'static str, by: SortBy| {
                                let me = me.clone();
                                MenuItem::new(
                                    label,
                                    if sort.0 == by { "check" } else { "" },
                                    move |_, cx| {
                                        let _ = me.update(cx, |e, cx| {
                                            e.sort = (by, e.sort.1);
                                            cx.notify();
                                        });
                                    },
                                )
                            };
                            let dir_item = |label: &'static str, asc: bool| {
                                let me = me.clone();
                                MenuItem::new(
                                    label,
                                    if sort.1 == asc { "check" } else { "" },
                                    move |_, cx| {
                                        let _ = me.update(cx, |e, cx| {
                                            e.sort = (e.sort.0, asc);
                                            cx.notify();
                                        });
                                    },
                                )
                            };
                            let items = vec![
                                by_item("Name", SortBy::Name),
                                by_item("Date modified", SortBy::Modified),
                                by_item("Type", SortBy::Type),
                                by_item("Size", SortBy::Size),
                                MenuItem::separator(),
                                dir_item("Ascending", true),
                                dir_item("Descending", false),
                            ];
                            this.ctx.menu(below(ev.position()), items, cx);
                        },
                    )))
                    .child(drop("cmd-view", "view", "View").on_click(cx.listener(
                        move |this, ev: &gpui::ClickEvent, _, cx| {
                            let item = |label: &'static str, icons: bool| {
                                MenuItem::new(
                                    label,
                                    if icons_view == icons { "check" } else { "" },
                                    move |_, cx| {
                                        crate::app::update_settings(cx, |s| {
                                            s.explorer_icons = icons
                                        })
                                    },
                                )
                            };
                            let items = vec![item("Large icons", true), item("Details", false)];
                            this.ctx.menu(below(ev.position()), items, cx);
                        },
                    )))
                    .child(sep())
                    .child(
                        tool_button("cmd-more", "more", "", &t, true).on_click(cx.listener(
                            move |this, ev: &gpui::ClickEvent, _, cx| {
                                let me = cx.entity().downgrade();
                                let mut items = Vec::new();
                                if sel_archive {
                                    let f = first_sel.clone().unwrap_or_default();
                                    let m = me.clone();
                                    items.push(MenuItem::new(
                                        "Extract all",
                                        "extract",
                                        move |_, cx| {
                                            let _ =
                                                m.update(cx, |e, cx| e.extract_all(f.clone(), cx));
                                        },
                                    ));
                                } else {
                                    for (label, f) in [
                                        ("Compress to ZIP file", Format::Zip),
                                        ("Compress to 7z file", Format::SevenZip),
                                        ("Compress to TAR.GZ file", Format::TarGz),
                                    ] {
                                        let m = me.clone();
                                        items.push(
                                            MenuItem::new(label, "compress", move |_, cx| {
                                                let _ = m.update(cx, |e, cx| e.compress(f, cx));
                                            })
                                            .enabled(has_sel),
                                        );
                                    }
                                }
                                items.push(MenuItem::separator());
                                let m = me.clone();
                                items.push(MenuItem::new(
                                    "Upload files",
                                    "upload",
                                    move |_, cx| {
                                        let _ = m.update(cx, |e, cx| e.upload_dialog(cx));
                                    },
                                ));
                                let m = me.clone();
                                items.push(
                                    MenuItem::new("Download", "download", move |_, cx| {
                                        let _ = m.update(cx, |e, cx| {
                                            let paths = e.selected_paths();
                                            if !paths.is_empty() {
                                                download(e.ctx.clone(), paths, cx);
                                            }
                                        });
                                    })
                                    .enabled(has_sel),
                                );
                                items.push(MenuItem::separator());
                                let m = me.clone();
                                items.push(MenuItem::new(
                                    "Open in Terminal",
                                    "terminal",
                                    move |w, cx| {
                                        let _ = m.update(cx, |e, cx| e.open_terminal_here(w, cx));
                                    },
                                ));
                                let m = me;
                                items.push(
                                    MenuItem::new("Properties", "info", move |w, cx| {
                                        let _ = m.update(cx, |e, cx| e.properties(w, cx));
                                    })
                                    .shortcut("Alt+Enter"),
                                );
                                this.ctx.menu(below(ev.position()), items, cx);
                            },
                        )),
                    )
            }
        };
        let in_folder = matches!(here, Loc::Folder(_));
        let commands = commands
            .when(!in_folder, |d| {
                d.child(sep()).child(
                    tool_button(
                        "cmd-view",
                        if icons_view { "details" } else { "tiles" },
                        if icons_view { "Details" } else { "Large icons" },
                        &t,
                        true,
                    )
                    .on_click(cx.listener(|_, _, _, cx| {
                        crate::app::update_settings(cx, |s| s.explorer_icons = !s.explorer_icons)
                    })),
                )
            })
            .child(div().flex_1())
            .when(!matches!(here, Loc::Recycle), |d| {
                d.child(
                    tool_button("cmd-props", "info", "Details", &t, true)
                        .on_click(cx.listener(|this, _, w, cx| this.properties(w, cx))),
                )
            });

        // Navigation pane: quick places, the server's folders, its drives.
        let home = self.ctx.server.home.clone();
        enum Nav {
            Head(&'static str),
            Place(String, &'static str, String),
        }
        let mut places: Vec<Nav> = vec![
            Nav::Place("Home".into(), "home", home.clone()),
            Nav::Place("Desktop".into(), "desktop-folder", join(&home, "Desktop")),
            Nav::Place("Recycle Bin".into(), "recycle-empty", RECYCLE.into()),
            Nav::Head("This server"),
            Nav::Place(self.ctx.server.info.hostname.clone(), "server", "/".into()),
            Nav::Place("Websites".into(), "folder", "/var/www".into()),
            Nav::Place("Logs".into(), "file-log", "/var/log".into()),
            Nav::Place("Settings files".into(), "file-config", "/etc".into()),
            Nav::Place("Temporary files".into(), "folder", "/tmp".into()),
        ];
        if !self.mounts.is_empty() {
            places.push(Nav::Head("Drives"));
            for (mount, label) in &self.mounts {
                places.push(Nav::Place(label.clone(), "drive", mount.clone()));
            }
        }
        let current = match self.here() {
            Loc::Recycle => RECYCLE.to_string(),
            _ => self.path.clone(),
        };
        let nav_pane = div()
            .id("nav-pane")
            .w(px(230.))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .p(px(6.))
            .bg(t.layer)
            .border_r_1()
            .border_color(t.stroke)
            .children(places.into_iter().enumerate().map(|(i, n)| {
                match n {
                    Nav::Head(h) => div()
                        .id(("nav-head", i))
                        .pt(px(14.))
                        .pb(px(4.))
                        .px(px(10.))
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_muted)
                        .child(h),
                    Nav::Place(label, ic, p) => {
                        let active = current == p;
                        div()
                            .id(("place", i))
                            .h(px(32.))
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .rounded(px(4.))
                            .text_size(px(13.))
                            .when(active, |d| d.bg(t.selected))
                            .hover(move |s| s.bg(hover))
                            .child(icon(
                                if ic == "desktop-folder" { "folder" } else { ic },
                                18.,
                            ))
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(label),
                            )
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.navigate(p.clone(), cx)),
                            )
                    }
                }
            }));

        // Content.
        let renaming = self.renaming.as_ref().map(|(p, i)| (p.clone(), i.clone()));
        let clip = cx.global::<FileClipboard>().clone();
        let content =
            if let Some(err) = &self.error {
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(10.))
                    .child(glyph("warning", 32., t.warning))
                    .child(
                        div()
                            .text_size(px(14.))
                            .max_w(px(420.))
                            .text_center()
                            .child(err.clone()),
                    )
                    .when_some(self.missing.clone(), |d, m| {
                        d.child(
                            ui::accent_button("install-tool", format!("Install {}", m.package), &t)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.offer_install(m.clone(), cx)
                                })),
                        )
                    })
                    .into_any_element()
            } else if rows.is_empty() && !self.loading {
                let (g, msg) = match self.here() {
                    Loc::Recycle => ("recycle-empty", "The Recycle Bin is empty."),
                    Loc::Archive { .. } => ("file-zip", "This folder in the archive is empty."),
                    Loc::Folder(_) if !self.search.read(cx).text().is_empty() => {
                        ("folder", "No items match your search.")
                    }
                    Loc::Folder(_) => ("folder", "This folder is empty."),
                };
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(12.))
                    .child(icon(g, 64.).opacity(0.8))
                    .child(div().text_size(px(14.)).text_color(t.text_muted).child(msg))
                    .into_any_element()
            } else if icons_view {
                div()
                    .id("tiles")
                    .flex_1()
                    .overflow_y_scroll()
                    .p(px(8.))
                    .flex()
                    .flex_wrap()
                    .content_start()
                    .children(rows.iter().enumerate().map(|(i, e)| {
                        let sel = self.selected.contains(&e.path);
                        let faded = clip.cut && clip.paths.contains(&e.path);
                        let e1 = e.clone();
                        let e2 = e.clone();
                        let name: gpui::AnyElement = match &renaming {
                            Some((p, input)) if p == &e.path => div()
                                .w_full()
                                .child(ui::text_box(input, window, cx))
                                .into_any_element(),
                            _ => div()
                                .text_size(px(12.))
                                .text_center()
                                .max_h(px(32.))
                                .overflow_hidden()
                                .child(e.name.clone())
                                .into_any_element(),
                        };
                        div()
                            .id(("tile", i))
                            .w(px(104.))
                            .p(px(6.))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(4.))
                            .rounded(px(4.))
                            .when(sel, |d| d.bg(t.accent_soft))
                            .when(faded, |d| d.opacity(0.5))
                            .hover(move |s| s.bg(hover))
                            .child(icon(
                                file_icon(&e.name, e.is_dir(), e.kind == EntryKind::Link),
                                56.,
                            ))
                            .child(name)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                                    cx.stop_propagation();
                                    this.click_row(i, &e1, ev, w, cx)
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                                    cx.stop_propagation();
                                    this.click_row(i, &e2, ev, w, cx);
                                    this.item_menu(ev.position, cx);
                                }),
                            )
                    }))
                    .into_any_element()
            } else {
                let in_bin = matches!(self.here(), Loc::Recycle);
                let originals: std::collections::HashMap<String, String> = self
                    .trash
                    .iter()
                    .map(|i| {
                        (
                            format!("{RECYCLE}/{}", i.id),
                            parent(&i.original).unwrap_or_else(|| "/".into()),
                        )
                    })
                    .collect();
                let header = |id: &'static str, label: &'static str, by: SortBy, w: Option<f32>| {
                    let arrow = (self.sort.0 == by).then_some(if self.sort.1 {
                        "chevron-up"
                    } else {
                        "chevron-down"
                    });
                    let mut d = div()
                        .id(id)
                        .h(px(30.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .text_color(t.text_muted)
                        .border_r_1()
                        .border_color(t.stroke)
                        .hover(move |s| s.bg(hover))
                        .child(label)
                        .when_some(arrow, |d, a| d.child(glyph(a, 10., t.text_muted)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.sort = if this.sort.0 == by {
                                (by, !this.sort.1)
                            } else {
                                (by, true)
                            };
                            cx.notify();
                        }));
                    d = match w {
                        Some(w) => d.w(px(w)).flex_none(),
                        None => d.flex_1().min_w_0(),
                    };
                    d
                };
                let lw = self.list_width.get();
                let show_date = lw == 0. || lw >= 470.;
                let show_type = lw == 0. || lw >= 640.;
                let show_size = lw == 0. || lw >= 330.;
                let head = div()
                    .flex()
                    .px(px(8.))
                    .border_b_1()
                    .border_color(t.stroke)
                    .child(header("h-name", "Name", SortBy::Name, None))
                    .when(show_date, |d| {
                        d.child(header(
                            "h-mod",
                            if in_bin {
                                "Date deleted"
                            } else {
                                "Date modified"
                            },
                            SortBy::Modified,
                            Some(170.),
                        ))
                    })
                    .when(show_type, |d| {
                        d.child(header(
                            "h-type",
                            if in_bin { "Original location" } else { "Type" },
                            SortBy::Type,
                            Some(if in_bin { 220. } else { 150. }),
                        ))
                    })
                    .when(show_size, |d| {
                        d.child(header("h-size", "Size", SortBy::Size, Some(100.)))
                    });
                let list = div()
                    .id("rows")
                    .flex_1()
                    .overflow_y_scroll()
                    .px(px(8.))
                    .py(px(4.))
                    .children(rows.iter().enumerate().map(|(i, e)| {
                        let sel = self.selected.contains(&e.path);
                        let faded = clip.cut && clip.paths.contains(&e.path);
                        let e1 = e.clone();
                        let e2 = e.clone();
                        let name: gpui::AnyElement = match &renaming {
                            Some((p, input)) if p == &e.path => div()
                                .flex_1()
                                .child(ui::text_box(input, window, cx))
                                .into_any_element(),
                            _ => div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(e.name.clone())
                                .into_any_element(),
                        };
                        div()
                            .id(("row", i))
                            .h(px(32.))
                            .flex()
                            .items_center()
                            .rounded(px(4.))
                            .text_size(px(13.))
                            .when(sel, |d| d.bg(t.accent_soft))
                            .when(faded, |d| d.opacity(0.5))
                            .hover(move |s| s.bg(hover))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .px(px(8.))
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .child(icon(
                                        file_icon(&e.name, e.is_dir(), e.kind == EntryKind::Link),
                                        20.,
                                    ))
                                    .child(name),
                            )
                            .when(show_date, |d| {
                                d.child(
                                    div()
                                        .w(px(170.))
                                        .flex_none()
                                        .px(px(8.))
                                        .text_color(t.text_muted)
                                        .child(format_time(e.modified)),
                                )
                            })
                            .when(show_type, |d| {
                                d.child(
                                    div()
                                        .w(px(if in_bin { 220. } else { 150. }))
                                        .flex_none()
                                        .px(px(8.))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_color(t.text_muted)
                                        .child(if in_bin {
                                            originals.get(&e.path).cloned().unwrap_or_default()
                                        } else {
                                            paths::kind_label(&e.name, e.is_dir()).to_string()
                                        }),
                                )
                            })
                            .when(show_size, |d| {
                                d.child(
                                    div()
                                        .w(px(100.))
                                        .flex_none()
                                        .px(px(8.))
                                        .flex()
                                        .justify_end()
                                        .text_color(t.text_muted)
                                        .child(if e.is_dir() {
                                            String::new()
                                        } else {
                                            size_kb(e.size)
                                        }),
                                )
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                                    cx.stop_propagation();
                                    this.click_row(i, &e1, ev, w, cx)
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                                    cx.stop_propagation();
                                    this.click_row(i, &e2, ev, w, cx);
                                    this.item_menu(ev.position, cx);
                                }),
                            )
                    }));
                let cell = self.list_width.clone();
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(head)
                    .child(list)
                    .child(
                        gpui::canvas(
                            move |bounds, window, _| {
                                let w = f32::from(bounds.size.width);
                                if (cell.get() - w).abs() > 1. {
                                    cell.set(w);
                                    window.refresh();
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .into_any_element()
            };

        let total: u64 = rows
            .iter()
            .filter(|e| self.selected.contains(&e.path) && !e.is_dir())
            .map(|e| e.size)
            .sum();
        let status = div()
            .h(px(26.))
            .px(px(14.))
            .flex()
            .items_center()
            .gap(px(16.))
            .text_size(px(12.))
            .text_color(t.text_muted)
            .bg(t.layer)
            .border_t_1()
            .border_color(t.stroke)
            .child(format!(
                "{} {}",
                rows.len(),
                if rows.len() == 1 { "item" } else { "items" }
            ))
            .when(has_sel, |d| {
                d.child(format!(
                    "{} selected{}",
                    self.selected.len(),
                    if total > 0 {
                        format!("  {}", fenestra_core::parse::human_bytes(total))
                    } else {
                        String::new()
                    }
                ))
            })
            .when(self.loading, |d| d.child("Loading…"))
            .when_some(self.status.clone(), |d, s| d.child(s));

        div()
            .id("explorer")
            .key_context("Explorer")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(t.layer)
            .on_key_down(cx.listener(Self::on_key))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.upload(paths.paths().to_vec(), cx)
            }))
            .child(address_row)
            .child(commands)
            .child(
                div().flex_1().min_h_0().flex().child(nav_pane).child(
                    div()
                        .id("content")
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .bg(t.layer)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, w, cx| {
                                this.focus.focus(w);
                                this.selected.clear();
                                cx.notify();
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                this.background_menu(ev.position, cx);
                            }),
                        )
                        .child(content),
                ),
            )
            .child(status)
            .when(
                self.entries.is_empty() && !self.loading && self.error.is_none(),
                |d| d,
            )
    }
}

#[allow(dead_code)]
fn _t(_: &Theme, _: SharedString, _: FontWeight) {}
