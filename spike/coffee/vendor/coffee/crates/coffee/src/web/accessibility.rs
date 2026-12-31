//! Browser accessibility follows the painted tree, including virtual list items. Only changed
//! snapshots cross into JavaScript, where the corresponding DOM elements are kept by node id.

use crate::app::Cx;
use crate::event::Event;
use crate::geom::{Rect, pt};
use crate::input::FrameNode;
use crate::node::{HandlerKind, Kind, NONE, Role, Tree};
use crate::sys::web;
use std::cell::RefCell;
use std::fmt::Write;

#[derive(Default, PartialEq)]
struct Element {
    id: u64,
    role: &'static str,
    label: String,
    value: Option<String>,
    selected: Option<bool>,
    pressable: bool,
    rect: Rect,
    ax_id: String,
}

/// Inherited through frame parents, even across a view or list item's tree boundary.
#[derive(Clone, Copy, Default)]
struct Below {
    hidden: bool,
    control: bool,
    /// Collect painted text into this unnamed control instead of exposing it twice.
    label_for: Option<usize>,
}

#[derive(Default)]
struct Mirror {
    sent: Vec<Element>,
    next: Vec<Element>,
    below: Vec<Below>,
    json: String,
}

thread_local! {
    static MIRROR: RefCell<Mirror> = RefCell::default();
}

impl Cx {
    pub(crate) fn web_semantics(&self, window: usize) {
        let Some(w) = self.windows.get(window) else {
            return;
        };
        MIRROR.with_borrow_mut(|mirror| {
            mirror.below.clear();
            let mut count = 0;
            for (i, n) in w.input.nodes.iter().enumerate() {
                let parent = w.input.nodes.parent_at(i as u32);
                let mut here = if parent == NONE {
                    Below::default()
                } else {
                    mirror.below[parent as usize]
                };
                if !here.hidden {
                    if let Some(tree) = self.tree_of(window, n) {
                        if mirror.collect(n, w.input.nodes.clip(n), tree, &mut here, count) {
                            count += 1;
                        }
                    } else {
                        here.hidden = true;
                    }
                }
                mirror.below.push(here);
            }
            mirror.next.truncate(count);
            mirror.publish();
        });
    }
}

impl Mirror {
    /// A control speaks the text inside it, but an explicitly described descendant (in
    /// particular, anything with an ax_id) still gets an element of its own.
    fn collect(&mut self, n: &FrameNode, clip: &Rect, tree: &Tree, here: &mut Below, index: usize) -> bool {
        let d = &tree.nodes[n.idx() as usize];
        let ax = tree.ax(d);
        if ax.hidden {
            here.hidden = true;
            return false;
        }
        let rect = n.rect.intersect(clip);
        if rect.is_empty()
            || ![rect.x, rect.y, rect.w, rect.h]
                .iter()
                .all(|v| v.is_finite())
        {
            return false;
        }
        let (text, value) = match d.kind(tree) {
            Kind::Text(s) => (tree.str(s), Some(s)),
            Kind::Input {
                placeholder, value, ..
            } => (tree.str(placeholder), Some(value)),
            _ => ("", None),
        };
        if let Some(i) = here.label_for
            && matches!(d.kind(tree), Kind::Text(_))
            && !text.is_empty()
        {
            let label = &mut self.next[i].label;
            if !label.is_empty() {
                label.push(' ');
            }
            label.push_str(text);
        }
        let pressable = tree.has_handler(n.idx(), HandlerKind::Click);
        let named = ax.label.len != 0 || d.extra(tree).ax != NONE;
        let role = tree.role(n.idx());
        let role = match d.kind(tree) {
            _ if role != Role::Auto => role,
            Kind::Input { .. } => Role::TextField,
            _ if pressable => Role::Button,
            _ if here.control && !named => return false,
            Kind::Text(_) => Role::StaticText,
            Kind::Image(_) if named => Role::Image,
            Kind::Items { .. } => Role::List,
            _ if named => Role::Group,
            _ => return false,
        };
        if index == self.next.len() {
            self.next.push(Element::default());
        }
        let el = &mut self.next[index];
        el.id = n.id;
        el.role = aria_role(role, ax.subrole);
        let label = if ax.label.len != 0 {
            tree.str(ax.label)
        } else {
            text
        };
        label.clone_into(&mut el.label);
        tree.str(ax.id).clone_into(&mut el.ax_id);
        if let Some(v) = ax.value.or(value) {
            tree.str(v)
                .clone_into(el.value.get_or_insert_with(String::new));
        } else {
            el.value = None;
        }
        el.selected = ax.selected;
        el.pressable = pressable;
        el.rect = rect;
        if role.is_control() || pressable {
            here.control = true;
            here.label_for = label.is_empty().then_some(index);
        }
        true
    }

    fn publish(&mut self) {
        if self.next == self.sent {
            return;
        }
        self.json.clear();
        self.json.push('[');
        for (i, el) in self.next.iter().enumerate() {
            if i != 0 {
                self.json.push(',');
            }
            el.write_json(&mut self.json);
        }
        self.json.push(']');
        web::semantics(&self.json);
        std::mem::swap(&mut self.sent, &mut self.next);
    }
}

fn aria_role(role: Role, subrole: &str) -> &'static str {
    match role {
        Role::Button
        | Role::PopUpButton
        | Role::MenuButton
        | Role::ColorWell
        | Role::DisclosureTriangle => "button",
        Role::Checkbox => "checkbox",
        Role::Radio => "radio",
        Role::TextField if subrole == "AXSearchField" => "searchbox",
        Role::TextField => "textbox",
        Role::StaticText => "paragraph",
        Role::Image => "img",
        Role::ScrollArea => "region",
        Role::List => "list",
        Role::Outline => "tree",
        Role::Table => "table",
        Role::Row if subrole == "AXOutlineRow" => "treeitem",
        Role::Row => "row",
        Role::Column => "columnheader",
        Role::Cell => "cell",
        Role::Slider => "slider",
        Role::Incrementor => "spinbutton",
        Role::TabGroup => "tablist",
        Role::Toolbar => "toolbar",
        Role::Splitter => "separator",
        Role::ScrollBar => "scrollbar",
        Role::ProgressIndicator => "progressbar",
        Role::ComboBox => "combobox",
        Role::Link => "link",
        Role::Other("AXSheet" | "AXDialog") => "dialog",
        Role::Other("AXHeading") => "heading",
        Role::Other("AXTab") => "tab",
        Role::Auto | Role::Group | Role::SplitGroup | Role::Other(_) => "group",
    }
}

impl Element {
    fn write_json(&self, out: &mut String) {
        write!(
            out,
            r#"{{"id":"{}","role":"{}","label":"#,
            self.id, self.role
        )
        .unwrap();
        quoted(out, &self.label);
        if let Some(value) = &self.value {
            out.push_str(",\"value\":");
            quoted(out, value);
        }
        if let Some(on) = self.selected {
            write!(out, ",\"selected\":{on}").unwrap();
        }
        let Rect { x, y, w, h } = self.rect;
        write!(
            out,
            r#", "pressable":{},"x":{x},"y":{y},"w":{w},"h":{h},"axId":"#,
            self.pressable
        )
        .unwrap();
        quoted(out, &self.ax_id);
        out.push('}');
    }
}

fn quoted(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\0'..='\u{1f}' => write!(out, "\\u{:04x}", c as u32).unwrap(),
            _ => out.push(c),
        }
    }
    out.push('"');
}

/// Activates the painted node an assistive client picked, not a child at the same location.
#[unsafe(no_mangle)]
pub extern "C" fn coffee_action(lo: u32, hi: u32) {
    let id = (u64::from(hi) << 32) | u64::from(lo);
    crate::task::with_cx(move |cx| {
        let Some(w) = cx.windows.get(0).filter(|w| !w.closing) else {
            return;
        };
        let Some(fi) = w.input.find(id) else { return };
        let n = &w.input.nodes[fi as usize];
        let Some(tree) = cx.tree_of(0, n) else { return };
        let field = matches!(tree.nodes[n.idx() as usize].kind(tree), Kind::Input { .. });
        let click = tree.has_handler(n.idx(), HandlerKind::Click);
        if !(field || click) || !MIRROR.with_borrow(|m| m.sent.iter().any(|el| el.id == id)) {
            return;
        }
        let rect = n.rect.intersect(w.input.nodes.clip(n));
        let pos = pt(rect.x + rect.w * 0.5, rect.y + rect.h * 0.5);
        if !w.input.hit(pos).any(|i| i == fi) {
            return;
        }
        cx.set_focus(0, field.then_some(id));
        if click {
            let event = Event {
                window_pos: pos,
                clicks: 1,
                ..Event::default()
            };
            cx.fire(0, fi, HandlerKind::Click, "", &event);
        }
    });
}
