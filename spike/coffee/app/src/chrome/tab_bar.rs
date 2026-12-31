use super::{BAR_HEIGHT, ICON_SIZE, TEXT_SIZE};
use crate::editor::{EditorView, Tab};
use crate::palette::Palette;
use crate::unsaved;
use coffee::{Cx, Entity, Node, Role, View, button, row, symbol, text};

const TAB_HEIGHT: f32 = 26.0;
const CLOSE_SIZE: f32 = 18.0;
const CLOSE_ICON_SIZE: f32 = 9.0;

pub struct TabBar {
    pub editor: Entity<EditorView>,
}

impl TabBar {
    pub fn close_active(&mut self, cx: &mut Cx) {
        let active = self.editor.read(cx).state().borrow().active;
        unsaved::close_tab(self.editor, active, cx);
    }

    fn tab(&self, index: usize, tab: &Tab, is_active: bool, palette: &'static Palette) -> Node {
        let name = tab.name();
        let is_modified = tab.doc.is_modified();
        let icon = if is_modified { "circle.fill" } else { "xmark" };
        let close = button(symbol(icon).size(CLOSE_ICON_SIZE).color(palette.muted))
            .w(CLOSE_SIZE)
            .h(CLOSE_SIZE)
            .rounded(4)
            .items_center()
            .justify_center()
            .hover(|n| n.bg(palette.hover))
            .label(format!("Close {name}"))
            .tooltip("Close (⌘W)")
            .on_click(move |this: &mut Self, _, cx| unsaved::close_tab(this.editor, index, cx));
        row()
            .key(format!("tab:{}", tab.path.display()))
            .h(TAB_HEIGHT)
            .pl(10)
            .pr(4)
            .gap(6)
            .items_center()
            .rounded(6)
            .when(is_active, |n| n.bg(palette.tab))
            .when(!is_active, |n| n.hover(|n| n.bg(palette.hover)))
            .ax(Role::Other("AXRadioButton"))
            .ax_selected(is_active)
            .label(&name)
            .on_press(move |this: &mut Self, _, cx| {
                this.editor.update(cx, |editor, cx| editor.activate(index, cx));
            })
            .child(symbol("doc.text").size(ICON_SIZE - 2.0).color(palette.go))
            .child(text(name).size(TEXT_SIZE).color(if is_active { palette.strong } else { palette.muted }))
            .child(close)
    }
}

impl View for TabBar {
    fn render(&mut self, cx: &mut Cx) -> Node {
        let palette = Palette::of(cx.is_dark());
        let state = self.editor.read(cx).state().borrow();
        let tabs = state.tabs.iter().enumerate().map(|(i, t)| self.tab(i, t, i == state.active, palette));
        row()
            .key("tabs")
            .w_full()
            .h(BAR_HEIGHT)
            .shrink(0.0)
            .px(4)
            .gap(4)
            .items_center()
            .scroll_x()
            .bg(palette.chrome)
            .children(tabs)
    }
}
