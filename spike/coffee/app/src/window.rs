use crate::arguments::Arguments;
use crate::chrome::{Sidebar, StatusBar, TabBar, title_bar};
use crate::editor::{CurrentFile, EditorView};
use crate::palette::Palette;
use crate::unsaved;
use coffee::{Cx, Entity, Menu, Node, View, Window, WindowId, col, row, view};
use editor_text::Document;

const WIDTH: f32 = 1200.0;
const HEIGHT: f32 = 760.0;
const MIN_WIDTH: f32 = 640.0;
const MIN_HEIGHT: f32 = 320.0;
const TRAFFIC_LIGHTS: (f32, f32) = (14.0, 11.0);

struct Shell {
    folder: String,
    sidebar: Entity<Sidebar>,
    tab_bar: Entity<TabBar>,
    editor: Entity<EditorView>,
    status_bar: Entity<StatusBar>,
}

impl View for Shell {
    fn render(&mut self, cx: &mut Cx) -> Node {
        let palette = Palette::of(cx.is_dark());
        let main = col()
            .grow()
            .h_full()
            .child(view(&self.tab_bar))
            .child(col().w_full().grow().child(view(&self.editor)));
        col()
            .size_full()
            .bg(palette.chrome)
            .child(title_bar(&self.folder, palette))
            .child(row().w_full().grow().child(view(&self.sidebar)).child(main))
            .child(view(&self.status_bar))
    }
}

pub fn open(arguments: &Arguments, cx: &mut Cx) -> (Entity<EditorView>, WindowId) {
    let current = cx.new(CurrentFile::default());
    let editor = cx.new(EditorView::new(current));
    let folder = arguments.folder_name();
    let sidebar = cx.new(Sidebar::new(arguments.folder.clone(), folder.clone(), editor, current));
    let tab_bar = cx.new(TabBar { editor });
    let shell =
        Shell { folder: folder.clone(), sidebar, tab_bar, editor, status_bar: cx.new(StatusBar { editor }) };
    let root = cx.new(shell);
    cx.menus(menus(editor, tab_bar));
    let (x, y) = TRAFFIC_LIGHTS;
    let mut window = Window::new(&folder)
        .size(WIDTH, HEIGHT)
        .min_size(MIN_WIDTH, MIN_HEIGHT)
        .transparent_titlebar()
        .traffic_lights(x, y);
    if arguments.bench.is_some() {
        window = window.activate(true);
    }
    let id = cx.window(window, root);
    EditorView::attach(&editor, id, cx);
    unsaved::guard(editor, id, cx);
    sidebar.update(cx, Sidebar::read_root);
    if let Some(file) = arguments.file.as_ref().filter(|_| arguments.bench.is_none()) {
        editor.update(cx, |this, cx| this.open(file.clone(), cx));
    }
    (editor, id)
}

fn menus(editor: Entity<EditorView>, tab_bar: Entity<TabBar>) -> Vec<Menu> {
    let file = Menu::new("File")
        .item("Save", "cmd-s", &editor, |this: &mut EditorView, _, cx| this.save(cx))
        .item("Close Editor", "cmd-w", &tab_bar, |this: &mut TabBar, _, cx| this.close_active(cx));
    let selection = Menu::new("Selection").item(
        "Add Next Occurrence",
        "cmd-d",
        &editor,
        |this: &mut EditorView, _, cx| this.edit(cx, Document::select_next_match),
    );
    let window = Menu::new("Window").standard("Minimize", "cmd-m", "performMiniaturize:").windows_list();
    vec![Menu::app(), file, Menu::edit(), selection, window]
}
