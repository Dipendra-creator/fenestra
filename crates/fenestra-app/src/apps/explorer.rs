//! File Explorer: browse, open, rename, copy, move, delete, upload and
//! download the server's files over SFTP.

use std::collections::HashSet;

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortBy {
    Name,
    Modified,
    Type,
    Size,
}

pub struct Explorer {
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
            anchor: None,
            search,
            address: None,
            renaming: None,
            sort: (SortBy::Name, true),
            focus,
            status: None,
            mounts: Vec::new(),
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
                        .map(|d| (d.mount.clone(), format!("{} ({})", d.mount, d.device)))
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
        self.path = path.clone();
        self.renaming = None;
        self.ctx.set_title(
            if path == "/" {
                "/".to_string()
            } else {
                file_name(&path).to_string()
            },
            cx,
        );
        let session = self.ctx.server.session.clone();
        let fut = io(cx, async move { session.list_dir(&path).await });
        self._task = Some(cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |e, cx| {
                e.loading = false;
                match res {
                    Ok(Ok(list)) => {
                        e.entries = list;
                        e.selected
                            .retain(|p| e.entries.iter().any(|x| &x.path == p));
                    }
                    Ok(Err(err)) | Err(err) => {
                        e.entries.clear();
                        e.error = Some(friendly(&err.to_string()));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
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
        if let Some(p) = parent(&self.path) {
            self.navigate(p, cx);
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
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
        if e.is_dir() {
            self.navigate(e.path.clone(), cx);
        } else if paths::is_image(&e.name) {
            self.ctx.open(Launch::Photos(e.path.clone()), window, cx);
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
        let dir = self.path.clone();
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
            "This deletes them from the server for good. Linux servers have no Recycle Bin.",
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

    fn clip(&mut self, cut: bool, cx: &mut Context<Self>) {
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
        let dest = self.path.clone();
        let s = self.ctx.server.session.clone();
        let fut = io(cx, async move {
            if clip.cut {
                s.move_into(&clip.paths, &dest).await
            } else {
                s.copy_into(&clip.paths, &dest).await
            }
        });
        let ctx = self.ctx.clone();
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
        let dest = self.path.clone();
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
        self.ctx.open(
            Launch::Terminal {
                dir: Some(self.path.clone()),
                command: None,
            },
            window,
            cx,
        );
    }

    fn properties(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let p = self
            .selected_paths()
            .into_iter()
            .next()
            .unwrap_or_else(|| self.path.clone());
        self.ctx.open(Launch::Properties(p), window, cx);
    }

    fn edit_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| TextInput::new(cx).with_text(self.path.clone()));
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
                if p.starts_with('/') {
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
            "delete" => self.delete(window, cx),
            "f2" => self.start_rename(window, cx),
            "f5" => self.refresh(cx),
            "backspace" => self.go_up(cx),
            "left" if k.modifiers.alt => self.go_back(cx),
            "right" if k.modifiers.alt => self.go_forward(cx),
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
            MenuItem::new("Cut", "cut", w(|e, _, cx| e.clip(true, cx))).shortcut("Ctrl+X"),
            MenuItem::new("Copy", "copy", w(|e, _, cx| e.clip(false, cx))).shortcut("Ctrl+C"),
            MenuItem::new("Rename", "rename", w(|e, w, cx| e.start_rename(w, cx)))
                .shortcut("F2")
                .enabled(one),
            MenuItem::new("Delete", "delete", w(|e, w, cx| e.delete(w, cx)))
                .shortcut("Del")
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
                .child(icon("server", 16.))
                .child(glyph("chevron-right", 12., t.text_muted))
                .on_click(cx.listener(|this, _, w, cx| this.edit_address(w, cx)));
            let all = crumbs(&self.path);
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
                nav("nav-up", "up", self.path != "/")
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

        // Command bar.
        let sep = || div().w(px(1.)).h(px(20.)).mx(px(4.)).bg(t.stroke_strong);
        let commands = div()
            .h(px(48.))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(2.))
            .bg(t.layer)
            .border_b_1()
            .border_color(t.stroke)
            .child(
                tool_button("cmd-new", "new-folder", "New folder", &t, true)
                    .on_click(cx.listener(|this, _, w, cx| this.new_folder(w, cx))),
            )
            .child(
                tool_button("cmd-new-file", "new-file", "New file", &t, true)
                    .on_click(cx.listener(|this, _, w, cx| this.create(false, w, cx))),
            )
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
                tool_button("cmd-delete", "delete", "", &t, has_sel)
                    .on_click(cx.listener(|this, _, w, cx| this.delete(w, cx))),
            )
            .child(sep())
            .child(
                tool_button("cmd-up", "upload", "Upload", &t, true)
                    .on_click(cx.listener(|this, _, _, cx| this.upload_dialog(cx))),
            )
            .child(
                tool_button("cmd-down", "download", "Download", &t, has_sel).on_click(cx.listener(
                    |this, _, _, cx| {
                        let paths = this.selected_paths();
                        if !paths.is_empty() {
                            download(this.ctx.clone(), paths, cx);
                        }
                    },
                )),
            )
            .child(sep())
            .child(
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
            .child(
                tool_button("cmd-term", "terminal", "Open in Terminal", &t, true)
                    .on_click(cx.listener(|this, _, w, cx| this.open_terminal_here(w, cx))),
            )
            .child(div().flex_1())
            .child(
                tool_button("cmd-props", "info", "Details", &t, true)
                    .on_click(cx.listener(|this, _, w, cx| this.properties(w, cx))),
            );

        // Navigation pane.
        let home = self.ctx.server.home.clone();
        let mut places: Vec<(String, &'static str, String)> = vec![
            ("Home".into(), "home", home),
            (self.ctx.server.info.hostname.clone(), "server", "/".into()),
            ("etc".into(), "folder", "/etc".into()),
            ("Logs".into(), "file-log", "/var/log".into()),
            ("www".into(), "folder", "/var/www".into()),
            ("tmp".into(), "folder", "/tmp".into()),
        ];
        for (mount, label) in &self.mounts {
            if mount != "/" {
                places.push((label.clone(), "drive", mount.clone()));
            }
        }
        let current = self.path.clone();
        let nav_pane = div()
            .id("nav-pane")
            .w(px(220.))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .p(px(6.))
            .bg(t.layer)
            .border_r_1()
            .border_color(t.stroke)
            .children(places.into_iter().enumerate().map(|(i, (label, ic, p))| {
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
                    .child(icon(ic, 18.))
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(label),
                    )
                    .when(i == 1, |d| d.mt(px(10.)))
                    .on_click(cx.listener(move |this, _, _, cx| this.navigate(p.clone(), cx)))
            }));

        // Content.
        let renaming = self.renaming.as_ref().map(|(p, i)| (p.clone(), i.clone()));
        let clip = cx.global::<FileClipboard>().clone();
        let content = if let Some(err) = &self.error {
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
            let head = div()
                .flex()
                .px(px(8.))
                .border_b_1()
                .border_color(t.stroke)
                .child(header("h-name", "Name", SortBy::Name, None))
                .child(header(
                    "h-mod",
                    "Date modified",
                    SortBy::Modified,
                    Some(170.),
                ))
                .child(header("h-type", "Type", SortBy::Type, Some(150.)))
                .child(header("h-size", "Size", SortBy::Size, Some(100.)));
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
                        .child(
                            div()
                                .w(px(170.))
                                .px(px(8.))
                                .text_color(t.text_muted)
                                .child(format_time(e.modified)),
                        )
                        .child(
                            div()
                                .w(px(150.))
                                .px(px(8.))
                                .text_color(t.text_muted)
                                .child(paths::kind_label(&e.name, e.is_dir())),
                        )
                        .child(
                            div()
                                .w(px(100.))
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
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(head)
                .child(list)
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
