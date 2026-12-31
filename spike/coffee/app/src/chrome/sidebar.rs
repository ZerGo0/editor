use super::{ICON_SIZE, ROW_HEIGHT, SMALL_TEXT_SIZE, TEXT_SIZE};
use crate::editor::{CurrentFile, EditorView};
use crate::palette::Palette;
use coffee::{Cx, Entity, Node, Role, View, col, list, row, spacer, symbol, text};
use editor_text::{Entry, Tree, read_folder};
use std::io;
use std::path::{Path, PathBuf};

const WIDTH: f32 = 230.0;
const INDENT: f32 = 12.0;
const CHEVRON_SIZE: f32 = 9.0;
const CHEVRON_WIDTH: f32 = 12.0;

pub struct Sidebar {
    tree: Tree,
    title: String,
    editor: Entity<EditorView>,
    current: Entity<CurrentFile>,
    active: Option<PathBuf>,
    error: Option<String>,
    loading: bool,
    palette: &'static Palette,
}

impl Sidebar {
    pub fn new(
        root: PathBuf,
        title: String,
        editor: Entity<EditorView>,
        current: Entity<CurrentFile>,
    ) -> Self {
        Self {
            tree: Tree::new(root),
            title,
            editor,
            current,
            active: None,
            error: None,
            loading: true,
            palette: Palette::of(true),
        }
    }

    pub fn read_root(&mut self, cx: &mut Cx) {
        self.read(self.tree.root().to_owned(), cx);
    }

    fn read(&mut self, folder: PathBuf, cx: &mut Cx) {
        let target = folder.clone();
        cx.spawn(
            &cx.entity(),
            move || read_folder(&target),
            move |this: &mut Self, entries, _| {
                this.show(folder, entries);
            },
        );
    }

    fn show(&mut self, folder: PathBuf, entries: io::Result<Vec<Entry>>) {
        self.loading = false;
        match entries {
            Ok(entries) => {
                self.error = None;
                self.tree.open(folder, entries);
            }
            Err(error) => self.error = Some(format!("Could not read {}: {error}", folder.display())),
        }
    }

    fn choose(&mut self, path: &Path, cx: &mut Cx) {
        let Some(row) = self.tree.rows().iter().find(|r| r.entry.path == path) else { return };
        if row.is_open {
            self.tree.close(path);
        } else if row.entry.is_folder {
            self.read(path.to_owned(), cx);
        } else {
            self.editor.update(cx, |editor, cx| editor.open(path.to_owned(), cx));
        }
    }

    fn row(&self, index: usize) -> Node {
        let palette = self.palette;
        let item = &self.tree.rows()[index];
        let is_active = self.active.as_ref() == Some(&item.entry.path);
        let is_go = item.entry.name.ends_with(".go");
        let (icon, tint) = match (item.entry.is_folder, is_go) {
            (true, _) => ("folder.fill", palette.folder),
            (false, true) => ("chevron.left.forwardslash.chevron.right", palette.go),
            (false, false) => ("doc", palette.muted),
        };
        let chevron = if item.is_open { "chevron.down" } else { "chevron.right" };
        let path = item.entry.path.clone();
        row()
            .key(format!("file:{}", item.entry.path.display()))
            .w_full()
            .h(ROW_HEIGHT)
            .pl(8.0 + item.depth as f32 * INDENT)
            .pr(8)
            .gap(4)
            .items_center()
            .when(is_active, |n| n.bg(palette.row))
            .when(!is_active, |n| n.hover(|n| n.bg(palette.hover)))
            .ax(Role::Other("AXRow"))
            .ax_level(item.depth)
            .ax_selected(is_active)
            .label(&item.entry.name)
            .on_click(move |this: &mut Self, _, cx| this.choose(&path, cx))
            .child(row().w(CHEVRON_WIDTH).justify_center().children(
                item.entry.is_folder.then(|| symbol(chevron).size(CHEVRON_SIZE).color(palette.muted)),
            ))
            .child(symbol(icon).size(ICON_SIZE - 1.0).color(tint))
            .child(text(&item.entry.name).size(TEXT_SIZE).color(palette.text).truncate())
    }

    fn message(&self) -> Option<Node> {
        let (message, color) = if let Some(error) = &self.error {
            (error.as_str(), self.palette.error)
        } else if self.loading {
            ("Reading folder...", self.palette.muted)
        } else if self.tree.rows().is_empty() {
            ("The folder is empty", self.palette.muted)
        } else {
            return None;
        };
        Some(col().px(20).py(8).child(text(message).size(TEXT_SIZE).color(color)))
    }
}

impl View for Sidebar {
    fn render(&mut self, cx: &mut Cx) -> Node {
        self.palette = Palette::of(cx.is_dark());
        self.active = self.current.read(cx).0.clone();
        let palette = self.palette;
        let title =
            text(self.title.to_uppercase()).size(SMALL_TEXT_SIZE).bold().color(palette.text).truncate();
        col()
            .w(WIDTH)
            .h_full()
            .shrink(0.0)
            .bg(palette.chrome)
            .border_r(1, palette.border)
            .child(row().w_full().h(ROW_HEIGHT).mt(6).px(12).items_center().child(title).child(spacer()))
            .child(self.message())
            .child(
                list(self.tree.rows().len())
                    .key("tree")
                    .grow()
                    .indicators()
                    .item_height(ROW_HEIGHT)
                    .item(|this: &Self, i| this.row(i)),
            )
    }
}
