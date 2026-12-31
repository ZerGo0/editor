use crate::editor::EditorView;
use coffee::{Alert, Cx, Entity, Quit, WindowId};

const SAVE: usize = 0;
const CANCEL: usize = 1;

fn question(title: &str) -> Alert {
    Alert::new(title)
        .message("Your changes are lost if you do not save them.")
        .button("Save")
        .button("Cancel")
        .destructive_button("Don't Save")
}

pub fn close_tab(editor: Entity<EditorView>, index: usize, cx: &mut Cx) {
    editor.update(cx, EditorView::end_composition);
    let state = editor.read(cx).state().borrow();
    let Some(tab) = state.tabs.get(index) else { return };
    let (path, name, is_modified) = (tab.path.clone(), tab.name(), tab.doc.is_modified());
    drop(state);
    if !is_modified {
        editor.update(cx, |this, cx| this.close(index, cx));
        return;
    }
    let alert = question(&format!("Do you want to save the changes to {name}?"));
    cx.alert(alert, &editor, move |this: &mut EditorView, e, cx| {
        let at = this.state().borrow().tabs.iter().position(|t| t.path == path);
        let Some(at) = at.filter(|_| e.button != CANCEL) else { return };
        if e.button != SAVE || this.save_all(cx) {
            this.close(at, cx);
        }
    });
}

pub fn guard(editor: Entity<EditorView>, window: WindowId, cx: &mut Cx) {
    cx.on_should_close(window, &editor, move |this: &mut EditorView, cx| {
        this.end_composition(cx);
        if !this.is_modified() {
            return true;
        }
        let alert = question("Do you want to save your changes?");
        cx.alert(alert, &cx.entity(), move |this: &mut EditorView, e, cx| {
            if e.button != CANCEL && (e.button != SAVE || this.save_all(cx)) {
                cx.close_window(window);
            }
        });
        false
    });
    cx.on_should_quit(&editor, |this: &mut EditorView, cx| {
        this.end_composition(cx);
        if !this.is_modified() {
            return Quit::Yes;
        }
        let alert = question("Do you want to save your changes?");
        cx.alert(alert, &cx.entity(), |this: &mut EditorView, e, cx| {
            let quits = e.button != CANCEL && (e.button != SAVE || this.save_all(cx));
            cx.reply_to_quit(quits);
        });
        Quit::Later
    });
}
