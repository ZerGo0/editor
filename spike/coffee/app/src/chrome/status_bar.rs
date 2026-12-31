use super::{ROW_HEIGHT, SMALL_TEXT_SIZE};
use crate::editor::EditorView;
use crate::palette::Palette;
use coffee::{Color, Cx, Entity, Node, View, row, spacer, text};
use editor_text::{Document, TAB_COLUMNS};

pub struct StatusBar {
    pub editor: Entity<EditorView>,
}

fn caret(doc: &Document) -> String {
    let head = doc.primary().head;
    match doc.selections().len() {
        1 => format!("Ln {}, Col {}", doc.line_of(head) + 1, doc.column(head) + 1),
        many => format!("{many} selections"),
    }
}

fn item(value: impl ToString, color: Color) -> Node {
    text(value.to_string()).size(SMALL_TEXT_SIZE).color(color).truncate()
}

impl View for StatusBar {
    fn render(&mut self, cx: &mut Cx) -> Node {
        let palette = Palette::of(cx.is_dark());
        let editor = self.editor.read(cx);
        let message = match editor.error() {
            Some(error) => Some(item(error, palette.error)),
            None => editor.is_loading().then(|| item("Opening...", palette.muted)),
        };
        let state = editor.state().borrow();
        let details = state.tab().map(|tab| {
            [
                caret(&tab.doc),
                format!("Tab Size: {TAB_COLUMNS}"),
                "UTF-8".to_owned(),
                tab.doc.eol_name().to_owned(),
                tab.doc.language().name().to_owned(),
            ]
        });
        row()
            .w_full()
            .h(ROW_HEIGHT)
            .shrink(0.0)
            .px(12)
            .gap(16)
            .items_center()
            .bg(palette.chrome)
            .border_t(1, palette.border)
            .child(message)
            .child(spacer())
            .children(details.into_iter().flatten().map(|d| item(d, palette.text)))
    }
}
