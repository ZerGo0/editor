//! The app's menus: native `NSMenu`s on macOS, and on iOS real `UIMenu`s and action sheets built
//! from the same rows, which the app's ⌘ shortcuts and the inspector still find. Standard menus
//! come ready-made.
//!
//! iOS has no menu bar of the system's: an app's menus are its shortcuts, a long press's context
//! menu is the `UIMenu` a `UIContextMenuInteraction` shows over it, and `cx.pop_up_menu(..)` hangs an
//! action sheet off the control that popped it up. Both are kept here as the `Menu` values the app
//! built, so `perform_shortcut`, `coffee menubar` and `coffee menu` read and run exactly the rows
//! the native menu on screen shows, and a menu opened in a window that isn't on screen is listed and
//! picked from the terminal as a shown one is.

use crate::app::{Cx, Entity};
use crate::event::Event;
use crate::geom::Rect;
use crate::image::Pixels;
use crate::sys::objc::{send, Id, Sel};
use std::any::Any;
use std::borrow::Cow;
use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::Rc;

type MenuFn = Box<dyn Fn(&mut Cx, &str)>;
/// Reads whether an item is enabled or visible, as its menu opens.
type Check = Rc<dyn Fn(&mut Cx) -> bool>;
/// Reads an item's mark (a check, a dash, none), as its menu opens.
type Marker = Rc<dyn Fn(&mut Cx) -> Mark>;
/// Reads an item's title as its menu opens; None keeps the title it shows.
type Title = Rc<dyn Fn(&mut Cx) -> Option<String>>;
type ViewHandler = Rc<dyn Fn(&mut dyn Any, &Event, &mut Cx)>;
type ViewFn = (std::any::TypeId, &'static str, ViewHandler);
/// What runs when a popped-up menu ends: whether a row was picked.
type Closed = Rc<dyn Fn(&mut Cx, bool)>;

/// What an item's state column shows: nothing, a check mark, or a dash (`NSControlStateValueMixed`), which a pop-up of several values marks the values in use with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mark {
    #[default]
    Off,
    On,
    Mixed,
}

impl From<bool> for Mark {
    fn from(on: bool) -> Mark {
        if on { Mark::On } else { Mark::Off }
    }
}

impl Mark {
    /// The `NSMenuItem` state: 0 off, 1 on, -1 mixed.
    #[cfg_attr(target_os = "ios", allow(dead_code))]
    fn state(self) -> isize {
        match self {
            Mark::Off => 0,
            Mark::On => 1,
            Mark::Mixed => -1,
        }
    }
}

/// A menu in the menu bar. Build with `Menu::new("File").item(..)`, or use a standard one.
pub struct Menu {
    title: String,
    entries: Vec<Entry>,
    role: Role,
    /// Builds the rows again each time the menu opens (`rows_from`).
    rows: Option<Rows>,
    /// Runs once when a context or pop-up menu ends (`on_close`).
    closed: Option<Closed>,
    /// The size of the rows' system font (`font_size`); AppKit's menu font when None.
    font: Option<f32>,
    /// The menu is presented through a pop-up button (`as_pop_up_button`).
    pop_up: bool,
}

/// Builds a menu whose rows replace a dynamic menu's, as it opens; None when the app can't answer.
type Rows = Rc<dyn Fn(&mut Cx) -> Option<Menu>>;

/// What AppKit is told a menu is for, so it adds its own rows there.
#[derive(Clone, Copy, PartialEq)]
enum Role {
    Plain,
    /// The window list and AppKit's window rows.
    Window,
    /// The help search field.
    Help,
}

enum Entry {
    Item { title: Cow<'static, str>, chord: Cow<'static, str>, action: Action, checked: Option<Marker>, enabled: Option<Check>, look: Look, stock: bool },
    Separator,
    /// A heading over the rows that follow it (`NSMenuItem.sectionHeader`).
    Header(String),
    Submenu { menu: Menu, checked: Option<Marker>, enabled: Option<Check>, look: Look },
    View { title: String, view: OwnedView },
    /// AppKit's Services submenu.
    Services,
}

/// How a row looks and behaves beyond its title and shortcut; the closures are read as its menu opens.
#[derive(Default)]
struct Look {
    title: Option<Title>,
    visible: Option<Check>,
    icon: Option<Icon>,
    /// The icon is a template: the menu draws it in the text colour, tinted when selected.
    template: bool,
    /// Shown in place of the row before it while ⌥ is held.
    alternate: bool,
    indent: u8,
    /// What the row's handler reads as `e.text`, and `coffee menubar` lists as `#id`.
    id: Option<String>,
}

/// A row's picture.
enum Icon {
    Symbol(String),
    File(String),
    Pixels(Pixels),
}

/// A +1 `NSView` a view item hands to its `NSMenuItem`, released if the menu is never built.
struct OwnedView(usize);

impl Drop for OwnedView {
    fn drop(&mut self) {
        // SAFETY: the app passed a view it owned (+1), which this is the last owner of.
        unsafe {
            let _: () = send(self.0 as Id, sel!("release"), ());
        }
    }
}

enum Action {
    Handler(MenuFn),
    /// Runs on the view whose handler opened this context menu.
    ForView(ViewFn),
    /// A standard AppKit action sent up the responder chain, e.g. "terminate:".
    Selector(Sel),
}

/// Built-in rows are data, so every menu shares one constructor and selector lookup.
enum Stock {
    Item(&'static str, &'static str, &'static str),
    WithAppName(&'static str, &'static str, &'static str),
    Separator,
    Services,
}

impl Menu {
    /// A menu titled `title`: add rows with `.item(..)`, `.separator()`, `.submenu(..)`.
    pub fn new(title: &str) -> Menu {
        Self::with_capacity(title.to_owned(), 0)
    }

    fn with_capacity(title: String, rows: usize) -> Menu {
        Menu { title, entries: Vec::with_capacity(rows), role: Role::Plain, rows: None, closed: None, font: None, pop_up: false }
    }

    /// Draws the rows in the system font at `points` instead of AppKit's menu font (13), which also sizes the menu: a pop-up button of an 11 pt control lists 11 pt rows.
    pub fn font_size(mut self, points: f32) -> Menu {
        self.font = Some(points);
        self
    }

    /// Presents the menu through a pop-up button, as AppKit presents the menu of a real one: for `cx.pop_up_menu(..)` over a control, a zero-alpha `NSPopUpButton` is laid over the control's rect for
    /// the length of the menu, holds the menu with the row `selected` as its title row (the row it puts over the control), and is asked to perform its click. AppKit then lays the rows out
    /// and positions the menu as it does for a real pop-up button, which a positioning call does not.
    /// The rows, check marks, headers, indentation, images, `Menu::item` handlers, `coffee menu` and its picks are the same as in the plain route;
    /// only the presentation differs. The plain route stays for context menus and pull-down menus, and is what a menu gets without this call (and what `cx.context_menu(..)` always does). In a window
    /// that is not on screen the button is built, holds the menu, and is not clicked; `coffee menu` still lists it.
    pub fn as_pop_up_button(mut self) -> Menu {
        self.pop_up = true;
        self
    }

    #[inline(never)]
    fn stock(title: String, rows: &[Stock]) -> Menu {
        let mut menu = Menu::with_capacity(title, rows.len());
        for row in rows {
            match *row {
                Stock::Item(label, chord, action) => menu.push_stock(label.into(), chord, Sel::named(action)),
                Stock::WithAppName(prefix, chord, action) => {
                    let label = [prefix, &menu.title].concat();
                    menu.push_stock(label.into(), chord, Sel::named(action));
                }
                Stock::Separator => menu.entries.push(Entry::Separator),
                Stock::Services => menu.entries.push(Entry::Services),
            }
        }
        menu
    }

    /// The application menu: About, Services, Hide, Hide Others, Show All, Quit.
    pub fn app() -> Menu {
        Self::stock(app_name(), &[
            Stock::WithAppName("About ", "", "orderFrontStandardAboutPanel:"),
            Stock::Separator,
            Stock::Services,
            Stock::Separator,
            Stock::WithAppName("Hide ", "cmd-h", "hide:"),
            Stock::Item("Hide Others", "alt-cmd-h", "hideOtherApplications:"),
            Stock::Item("Show All", "", "unhideAllApplications:"),
            Stock::Separator,
            Stock::WithAppName("Quit ", "cmd-q", "terminate:"),
        ])
    }

    /// Edit: Undo, Redo, Cut, Copy, Paste, Paste and Match Style, Delete, Select All, routed to
    /// the focused text field.
    pub fn edit() -> Menu {
        Self::stock("Edit".into(), &[
            Stock::Item("Undo", "cmd-z", "undo:"),
            Stock::Item("Redo", "shift-cmd-z", "redo:"),
            Stock::Separator,
            Stock::Item("Cut", "cmd-x", "cut:"),
            Stock::Item("Copy", "cmd-c", "copy:"),
            Stock::Item("Paste", "cmd-v", "paste:"),
            Stock::Item("Paste and Match Style", "alt-shift-cmd-v", "pasteAsPlainText:"),
            Stock::Item("Delete", "", "delete:"),
            Stock::Item("Select All", "cmd-a", "selectAll:"),
        ])
    }

    /// File: New Tab (⌘T, AppKit's `newWindowForTab:`, greyed out unless something in the
    /// responder chain answers it) and Close (⌘W). With it in the bar, the Window menu leaves its
    /// own Close out.
    pub fn file() -> Menu {
        Self::stock("File".into(), &[
            Stock::Item("New Tab", "cmd-t", "newWindowForTab:"),
            Stock::Item("Close", "cmd-w", "performClose:"),
        ])
    }

    /// Window: Minimize, Zoom, Close (unless File has it), Bring All to Front, and the window
    /// list AppKit keeps.
    pub fn window() -> Menu {
        Self::stock("Window".into(), &[
            Stock::Item("Minimize", "cmd-m", "performMiniaturize:"),
            Stock::Item("Zoom", "", "performZoom:"),
            Stock::Separator,
            Stock::Item("Close", "cmd-w", "performClose:"),
            Stock::Separator,
            Stock::Item("Bring All to Front", "", "arrangeInFront:"),
        ]).windows_list()
    }

    /// Makes this menu the one AppKit keeps its window list in (`NSApp.windowsMenu`), for a Window menu built row by row from a table instead of `Menu::window()`.
    pub fn windows_list(mut self) -> Menu {
        self.role = Role::Window;
        self
    }

    /// Makes this menu's rows come from `f`, asked again each time the menu opens (and when `coffee menubar` reads
    /// it): the rows of the menu it returns replace the ones given here, which show until then. For a list that
    /// changes with the app, such as File ▸ Open Recent or a Print submenu of the document's frames. `f` builds rows
    /// with `.item(..)` on the entity it is given, like any menu; its title is ignored. In a context menu or pop-up,
    /// build the menu when you pop it up instead.
    pub fn rows_from<V: 'static>(mut self, entity: &Entity<V>, f: impl Fn(&Entity<V>, &mut Cx) -> Menu + 'static) -> Menu {
        let entity = *entity;
        self.rows = Some(Rc::new(move |cx| entity.is_alive(cx).then(|| f(&entity, cx))));
        self
    }

    /// Makes this menu the Help menu AppKit puts its search field in (`NSApp.helpMenu`), for a Help menu built row by row instead of `Menu::help()`.
    pub fn help_search(mut self) -> Menu {
        self.role = Role::Help;
        self
    }

    /// Help: "{app} Help" (⌘?), with AppKit's menu search field.
    pub fn help() -> Menu {
        let name = app_name();
        let mut menu = Menu::with_capacity("Help".into(), 1);
        menu.push_stock([&name, " Help"].concat().into(), "cmd-?", sel!("showHelp:"));
        menu.role = Role::Help;
        menu
    }

    /// AppKit's Enter Full Screen row (⌃⌘F), which it retitles Exit Full Screen; it goes last in
    /// a View menu.
    pub fn enter_full_screen(mut self) -> Menu {
        self.push_stock("Enter Full Screen".into(), "ctrl-cmd-f", sel!("toggleFullScreen:"));
        self
    }

    /// Runs `f(&mut V, picked, cx)` on `entity` once when this context or pop-up menu ends: `picked` is true if a row was chosen, false for Escape, a click
    /// elsewhere, or another menu replacing it. It runs after the chosen row's action, and exactly once. In a window that isn't on screen, Escape or a click
    /// dismisses the open menu as it does a shown one (the click goes no further), `coffee menu N` picks and `coffee menu close` dismisses it.
    pub fn on_close<V: 'static>(mut self, entity: &Entity<V>, f: impl Fn(&mut V, bool, &mut Cx) + 'static) -> Menu {
        let entity = *entity;
        self.closed = Some(Rc::new(move |cx, picked| {
            if entity.is_alive(cx) {
                entity.update(cx, |v, cx| f(v, picked, cx));
            }
        }));
        self
    }

    /// An item that runs `f` on `entity`. `chord` is a shortcut like "cmd-o" or "" for none. Bare
    /// keys and the keys `home end pageup pagedown f1`–`f12` are shortcuts too: `"r"`, `"f5"`.
    pub fn item<V: 'static>(
        mut self,
        title: &str,
        chord: &str,
        entity: &Entity<V>,
        f: impl Fn(&mut V, &Event, &mut Cx) + 'static,
    ) -> Menu {
        let entity = *entity;
        let chord_owned = chord.to_string();
        let handler: MenuFn = Box::new(move |cx, id| {
            let e = Event { key: &chord_owned, text: id, ..Event::default() };
            if entity.is_alive(cx) {
                entity.update(cx, |v, cx| f(v, &e, cx));
            }
        });
        self.push_item(title, chord, Action::Handler(handler));
        self
    }

    /// A context-menu item that runs `f` on the view whose handler opened the menu with
    /// `cx.context_menu(..)` or `cx.pop_up_menu(..)`.
    pub fn action<V: 'static>(mut self, title: &str, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Menu {
        let erased: ViewHandler = Rc::new(move |v, e, cx| {
            f(v.downcast_mut::<V>().expect("context menu view type checked at open"), e, cx)
        });
        let action = Action::ForView((std::any::TypeId::of::<V>(), std::any::type_name::<V>(), erased));
        self.push_item(title, "", action);
        self
    }

    /// A row that sends the AppKit action `selector` (`"toggleRuler:"`, `"orderFrontStandardAboutPanel:"`)
    /// up the responder chain: AppKit validates it, so it's greyed out unless something answers it, and the
    /// first responder that does runs it. `chord` is a shortcut or "". `.checked(..)`, `.title(..)`,
    /// `.visible(..)` and the look methods apply; `.enabled(..)` doesn't, since AppKit decides that.
    pub fn standard(mut self, title: &str, chord: &str, selector: &str) -> Menu {
        assert!(
            selector.ends_with(':') && selector.len() > 1,
            "Menu::standard({title:?}, .., {selector:?}): a menu action takes the sender, so its selector ends in a colon, like \"toggleRuler:\""
        );
        self.push_item(title, chord, Action::Selector(Sel::named(selector)));
        self
    }

    /// AppKit's Services submenu, titled "Services": what other apps offer for the selection.
    /// One per app; the app menu has it already.
    pub fn services(mut self) -> Menu {
        self.entries.push(Entry::Services);
        self
    }

    /// A heading over the rows after it, in the menu's small grey type (`NSMenuItem.sectionHeader`).
    pub fn section_header(mut self, title: &str) -> Menu {
        self.entries.push(Entry::Header(title.to_string()));
        self
    }

    /// Checks the item or submenu added last while `f` says so, read from `entity` each time
    /// its menu opens or its shortcut is pressed. `.mark(..)` is the same with a dash as a third answer.
    pub fn checked<V: 'static>(self, entity: &Entity<V>, f: impl Fn(&V) -> bool + 'static) -> Menu {
        self.marked(entity, move |v| Mark::from(f(v)), "checked")
    }

    /// Marks the item or submenu added last with what `f` says, read from `entity` each time its menu opens or its shortcut is pressed: `Mark::On` is the check mark, `Mark::Mixed` a
    /// dash (what a pop-up of several selected values puts on every value that is in use), `Mark::Off` nothing. The last of `.checked(..)` and `.mark(..)` wins. A menu presented through
    /// a pop-up button (`as_pop_up_button`) keeps the marks as it keeps `checked`'s: they are read again as the menu is shown.
    pub fn mark<V: 'static>(self, entity: &Entity<V>, f: impl Fn(&V) -> Mark + 'static) -> Menu {
        self.marked(entity, f, "mark")
    }

    fn marked<V: 'static>(mut self, entity: &Entity<V>, f: impl Fn(&V) -> Mark + 'static, what: &str) -> Menu {
        let mark = read_mark(entity, f);
        match self.entries.last_mut() {
            Some(Entry::Item { checked, .. } | Entry::Submenu { checked, .. }) => *checked = Some(mark),
            _ => panic!("`.{what}(..)` applies to the item added just before it; call it right after `.item(..)`, `.action(..)`, `.standard(..)` or `.submenu(..)`"),
        }
        self
    }

    /// Enables the item added last only while `f` says so, read from `entity` each time its menu
    /// opens or its shortcut is pressed; a disabled item's ⌘ shortcut does nothing, and its shortcut
    /// without ⌘ goes on to the views.
    pub fn enabled<V: 'static>(mut self, entity: &Entity<V>, f: impl Fn(&V) -> bool + 'static) -> Menu {
        let check = read(entity, f);
        match self.entries.last_mut() {
            Some(Entry::Item { action: Action::Selector(_), .. }) => {
                panic!("`.enabled(..)` doesn't apply to a `.standard(..)` row: AppKit enables it by asking the responder chain; use `.item(..)` to decide yourself")
            }
            Some(Entry::Item { enabled, .. } | Entry::Submenu { enabled, .. }) => *enabled = Some(check),
            _ => panic!("`.enabled(..)` applies to the item added just before it; call it right after `.item(..)`, `.action(..)` or `.submenu(..)`"),
        }
        self
    }

    /// Sets the title of the item added last from `f`, read from `entity` each time its menu
    /// opens: "Undo Move", "Hide Rulers". The title given to `.item(..)` shows until then.
    pub fn title<V: 'static>(mut self, entity: &Entity<V>, f: impl Fn(&V) -> String + 'static) -> Menu {
        let entity = *entity;
        self.look_mut("title").title = Some(Rc::new(move |cx| entity.is_alive(cx).then(|| f(entity.read(cx)))));
        self
    }

    /// Hides the item added last while `f` says false, read from `entity` each time its menu opens.
    pub fn visible<V: 'static>(mut self, entity: &Entity<V>, f: impl Fn(&V) -> bool + 'static) -> Menu {
        self.look_mut("visible").visible = Some(read(entity, f));
        self
    }

    /// Puts the SF Symbol `name` beside the item added last. Symbols are templates: the menu tints them.
    pub fn icon(mut self, name: &str) -> Menu {
        self.look_mut("icon").icon = Some(Icon::Symbol(name.to_string()));
        self
    }

    /// Puts an image file beside the item added last: a PNG, a PDF (drawn as a vector at the size
    /// of its page), anything `NSImage` opens. `~/` is expanded. Add `.template()` for a one-colour
    /// glyph the menu should tint.
    pub fn icon_file(mut self, path: &str) -> Menu {
        self.look_mut("icon_file").icon = Some(Icon::File(path.to_string()));
        self
    }

    /// Puts pixels you made beside the item added last, at their size in points (`Pixels::new`'s
    /// `scale`). Add `.template()` for a one-colour glyph the menu should tint. Only whole BGRA pixels: a
    /// part, a `sized` or an ASTC picture leaves the row without an icon and prints a line.
    pub fn icon_pixels(mut self, pixels: &Pixels) -> Menu {
        self.look_mut("icon_pixels").icon = Some(Icon::Pixels(pixels.clone()));
        self
    }

    /// Makes the icon set just before a template: the menu draws it in the text colour, white when
    /// selected, using only its alpha.
    pub fn template(mut self) -> Menu {
        let look = self.look_mut("template");
        assert!(look.icon.is_some(), "`.template()` applies to the icon set just before it; call it right after `.icon(..)`, `.icon_file(..)` or `.icon_pixels(..)`");
        look.template = true;
        self
    }

    /// Makes the item added last the ⌥ variant of the item before it: it shows in that item's place
    /// while ⌥ is held. It takes the same shortcut with the modifiers that tell them apart (`"cmd-w"`
    /// then `"alt-cmd-w"`); with no shortcut it gets plain ⌥.
    pub fn alternate(mut self) -> Menu {
        let n = self.entries.len();
        assert!(
            n >= 2 && matches!(self.entries[n - 2], Entry::Item { .. } | Entry::Submenu { .. }),
            "`.alternate()` marks the item added just before it as the ⌥ variant of the item before that; put it right after the item it replaces"
        );
        self.look_mut("alternate").alternate = true;
        self
    }

    /// Indents the item added last `level` steps (0 to 15), for rows that belong to the one above.
    pub fn indent(mut self, level: usize) -> Menu {
        assert!(level <= 15, "`.indent({level})`: a menu indents 0 to 15 levels");
        self.look_mut("indent").indent = level as u8;
        self
    }

    /// Names the item added last for its handler, which reads it as `e.text`, so one function can
    /// serve a table of rows; `coffee menubar` lists it as `#id`.
    pub fn id(mut self, id: &str) -> Menu {
        self.look_mut("id").id = Some(id.to_string());
        self
    }

    /// The look of the item or submenu added last.
    fn look_mut(&mut self, call: &str) -> &mut Look {
        match self.entries.last_mut() {
            Some(Entry::Item { look, .. } | Entry::Submenu { look, .. }) => look,
            _ => panic!("`.{call}(..)` applies to the item added just before it; call it right after `.item(..)`, `.action(..)`, `.standard(..)` or `.submenu(..)`"),
        }
    }

    /// An item drawn by your own `NSView` (a +1 reference Coffee takes), sized by its frame. It
    /// takes its own clicks, so a control in it can change things without closing the menu.
    /// `title` is what `coffee menu` and type-to-select go by.
    ///
    /// # Safety
    /// `view` is an `NSView *` you own, as `native::keyed`'s `make` returns.
    pub unsafe fn view(mut self, title: &str, view: *mut c_void) -> Menu {
        assert!(!view.is_null(), "Menu::view(..) got a null view; pass the NSView * your code made (+1)");
        self.entries.push(Entry::View { title: title.to_string(), view: OwnedView(view as usize) });
        self
    }

    /// A line between groups of rows.
    pub fn separator(mut self) -> Menu {
        self.entries.push(Entry::Separator);
        self
    }

    /// A row that opens `menu`, titled with its title.
    pub fn submenu(mut self, menu: Menu) -> Menu {
        self.entries.push(Entry::Submenu { menu, checked: None, enabled: None, look: Look::default() });
        self
    }

    /// One of the stock rows: like `.standard(..)`, and left out of a later menu in the bar that has
    /// the same action (Close in File and in Window).
    #[inline(never)]
    fn push_stock(&mut self, title: Cow<'static, str>, chord: &'static str, sel: Sel) {
        self.entries.push(Entry::Item {
            title,
            chord: Cow::Borrowed(chord),
            action: Action::Selector(sel),
            checked: None,
            enabled: None,
            look: Look::default(),
            stock: true,
        });
    }

    fn push_item(&mut self, title: &str, chord: &str, action: Action) {
        self.entries.push(Entry::Item {
            title: Cow::Owned(title.to_owned()),
            chord: Cow::Owned(chord.to_owned()),
            action,
            checked: None,
            enabled: None,
            look: Look::default(),
            stock: false,
        });
    }
}

fn read<V: 'static>(entity: &Entity<V>, f: impl Fn(&V) -> bool + 'static) -> Check {
    let entity = *entity;
    Rc::new(move |cx| entity.is_alive(cx) && f(entity.read(cx)))
}

fn read_mark<V: 'static>(entity: &Entity<V>, f: impl Fn(&V) -> Mark + 'static) -> Marker {
    let entity = *entity;
    Rc::new(move |cx| if entity.is_alive(cx) { f(entity.read(cx)) } else { Mark::Off })
}

/// What an item's closures ask of the app as its menu opens.
#[derive(Clone, Default)]
struct Probes {
    checked: Option<Marker>,
    enabled: Option<Check>,
    title: Option<Title>,
    visible: Option<Check>,
}

/// What `Probes` read, all at once so each row asks the app once.
struct Read {
    checked: Option<Mark>,
    enabled: Option<bool>,
    title: Option<String>,
    visible: Option<bool>,
}

impl Probes {
    #[cfg_attr(target_os = "ios", allow(dead_code))]
    fn any(&self) -> bool {
        self.checked.is_some() || self.enabled.is_some() || self.title.is_some() || self.visible.is_some()
    }

    fn read(&self, cx: &mut Cx) -> Read {
        Read {
            checked: self.checked.as_ref().map(|f| f(cx)),
            enabled: self.enabled.as_ref().map(|f| f(cx)),
            title: self.title.as_ref().and_then(|f| f(cx)),
            visible: self.visible.as_ref().map(|f| f(cx)),
        }
    }
}

thread_local! {
    static GENERATION: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// The `rows_from` builders of the menu bar's menus.
    static DYNAMIC: RefCell<Vec<Rows>> = const { RefCell::new(Vec::new()) };
}

#[cfg_attr(target_os = "ios", allow(dead_code))]
pub(crate) struct Placement {
    /// In the window's points, from its top-left.
    at: crate::geom::Point,
    /// The least width the menu takes: a control's, for a pop-up button's look.
    min_width: f32,
    /// The row to put over `at`, as a pop-up button puts the selected row over its title.
    row: Option<usize>,
    /// The control the menu pops up over, in the window's points from its top-left: where a pop-up button is laid for `Menu::as_pop_up_button`.
    anchor: Option<Rect>,
    /// What `coffee menu` says about it.
    note: String,
}

impl Cx {
    /// Replaces the menu bar. Without a call, Coffee installs `[Menu::app(), Menu::edit(), Menu::window()]`.
    pub fn menus(&mut self, menus: Vec<Menu>) {
        REBUILT.with_borrow_mut(|r| r.retain(|r| !matches!(r, Rebuilt::Menus { .. })));
        install(menus);
    }

    /// Builds the menu bar with `f` from `entity`, and again with the new code after each
    /// `coffee dev` patch, so an edit to the menus shows. `f` is a fn, or a closure that captures
    /// nothing: reach state through the entity.
    pub fn menus_from<V: 'static, F: Fn(&Entity<V>, &mut Cx) -> Vec<Menu> + 'static>(&mut self, entity: &Entity<V>, f: F) {
        drop(f);
        set_menus(self, (entity.id, entity.generation), menus_shim::<V, F>);
    }

    /// Pops up `menu` at the pointer, after the current handler returns. Call it from
    /// `on_right_click`. `Menu::action` items run on the view that called this.
    pub fn context_menu(&mut self, menu: Menu) {
        #[cfg(target_os = "ios")]
        if crate::platform::host_presents("context_menu") { return; }
        let Some((window, _)) = self.dispatching else {
            panic!("cx.context_menu(..) only works inside an event handler, e.g. `.on_right_click(..)`");
        };
        let at = self.windows[window].input.pointer.unwrap_or_default();
        show(self, window, menu, Placement { at, min_width: 0.0, row: None, anchor: None, note: String::new() });
    }

    /// Where the node with `.key(key)` is on screen now in `this_window`, in window points, scroll
    /// applied: the rect to hang a `cx.pop_up_menu(..)` or a popover on, from any handler. `None` if
    /// it wasn't painted last frame (it's scrolled out of a list, or not in the tree).
    /// `cx.rect(key)` is another thing: where layout put it before scrolling, for a render to size by.
    pub fn anchor(&self, key: &str) -> Option<Rect> {
        let window = self.this_index()?;
        let id = crate::node::key_hash(key);
        let input = &self.windows[window].input;
        input.find(id).map(|i| input.nodes[i as usize].rect)
    }

    /// Pops up `menu` over a control, as a pop-up button does: `anchor` is the control's rect in
    /// `this_window`'s points (`cx.anchor(key)`, `cx.toolbar_item_frame(..)`), the menu is at least
    /// as wide, and row `selected` sits on the control. With `None` the menu hangs from the
    /// control's top-left. It appears after the current turn without stopping the app, so frames
    /// go on while it tracks. `Menu::action` items run on the view whose handler called this; from a
    /// timer or a panel, use `Menu::item`. In a window that isn't on screen the menu isn't shown: it
    /// stays open for `coffee menu` to list and pick from.
    pub fn pop_up_menu(&mut self, menu: Menu, anchor: Rect, selected: Option<usize>) {
        #[cfg(target_os = "ios")]
        if crate::platform::host_presents("pop_up_menu") { return; }
        let window = self.this_window().0 as usize;
        assert!(self.windows.get(window).is_some(), "cx.pop_up_menu(..) needs an open window to pop up over");
        if let Some(row) = selected {
            assert!(
                row < menu.entries.len(),
                "cx.pop_up_menu(.., selected: Some({row})): the menu has {} rows; pass a row below that, or None",
                menu.entries.len()
            );
        }
        let note = format!(
            "popped up over {}×{} at ({}, {}){}{}\n",
            anchor.w,
            anchor.h,
            anchor.x,
            anchor.y,
            selected.map_or(String::new(), |row| format!(", row {row} on it")),
            note_for(menu.pop_up)
        );
        let placement = Placement { at: crate::geom::Point { x: anchor.x + anchor_offset(), y: anchor.y }, min_width: anchor.w, row: selected, anchor: Some(anchor), note };
        show(self, window, menu, placement);
    }
}

/// Tells `on_close` whether a row was picked.
fn ended(closed: Option<Closed>, picked: bool) {
    if let Some(f) = closed {
        crate::task::with_cx(move |cx| f(cx, picked));
    }
}

/// Turns `Menu::action` items into handlers bound to view slot `view`.
fn bind(menu: &mut Menu, view: u32, cx: &Cx) {
    for entry in &mut menu.entries {
        match entry {
            Entry::Submenu { menu, .. } => bind(menu, view, cx),
            Entry::Item { action: action @ Action::ForView(_), .. } => {
                let Action::ForView((type_id, name, f)) = std::mem::replace(action, Action::Selector(sel!("self")))
                else {
                    unreachable!()
                };
                let actual = cx.slots[view as usize].type_name;
                let actual_id = cx.slots[view as usize].value.as_ref().map(|v| (**v).type_id());
                crate::node::check_view_type((type_id, name), (actual_id.unwrap_or(type_id), actual), "a context menu action");
                let generation = cx.slots[view as usize].generation;
                *action = Action::Handler(Box::new(move |cx, id| {
                    cx.update_view_raw(view, generation, &mut |v, cx| f(v, &Event { text: id, ..Event::default() }, cx))
                }));
            }
            _ => {}
        }
    }
}

pub(crate) type MenusShim = fn(u32, u32, &mut Cx) -> Vec<Menu>;
/// Builds a toolbar the same way.
pub(crate) type ToolbarShim = fn(u32, u32, &mut Cx) -> crate::toolbar::Toolbar;

/// A menu bar or toolbar the app gave as a function (`cx.menus_from`, `cx.toolbar_from`), which a
/// `coffee dev` patch builds again with the new code: the host finds each shim's function in the
/// new build by symbol name, as it does render functions. A shim is monomorphized over the app's
/// fn type, so the name pins which function it calls and the signature is always the shim's.
#[cfg_attr(target_os = "ios", allow(dead_code))]
pub(crate) enum Rebuilt {
    Menus { entity: (u32, u32), build: MenusShim },
    Toolbar { window: crate::app::WindowId, entity: (u32, u32), build: ToolbarShim },
}

thread_local! {
    pub(crate) static REBUILT: RefCell<Vec<Rebuilt>> = const { RefCell::new(Vec::new()) };
}

/// The one value of a zero-sized `F`: a fn item, or a closure that captures nothing.
pub(crate) fn conjure<F>() -> F {
    const {
        assert!(
            std::mem::size_of::<F>() == 0,
            "cx.menus_from and cx.toolbar_from take a fn, or a closure that captures nothing: they run it again \
             after a `coffee dev` patch, so reach state through the entity they hand it"
        )
    };
    // SAFETY: F has no bytes, and a fn item's or closure's type is its only invariant.
    unsafe { std::mem::transmute_copy::<(), F>(&()) }
}

fn menus_shim<V: 'static, F: Fn(&Entity<V>, &mut Cx) -> Vec<Menu> + 'static>(id: u32, generation: u32, cx: &mut Cx) -> Vec<Menu> {
    conjure::<F>()(&Entity { id, generation, _type: std::marker::PhantomData }, cx)
}

/// Installs the menus `build` makes, and keeps it to build them again after a patch.
fn set_menus(cx: &mut Cx, entity: (u32, u32), build: MenusShim) {
    let menus = build(entity.0, entity.1, cx);
    cx.menus(menus);
    REBUILT.with_borrow_mut(|r| r.push(Rebuilt::Menus { entity, build }));
}

/// After a `coffee dev` patch: builds each menu bar and toolbar the app gave as a function again,
/// with `translate`'s function of the same name in the new build (or the old one if it has none).
#[cfg_attr(target_os = "ios", allow(dead_code))]
pub(crate) fn rebuild(cx: &mut Cx, translate: &dyn Fn(usize) -> Option<usize>) {
    for r in REBUILT.with_borrow_mut(std::mem::take) {
        let alive = |(id, generation): (u32, u32)| cx.slots.get(id as usize).is_some_and(|s| s.generation == generation);
        match r {
            Rebuilt::Menus { entity, build } if alive(entity) => {
                // SAFETY: the new build's function with this shim's symbol name: the same shim, so
                // the same signature; its image is never unloaded.
                let build = translate(build as usize).map_or(build, |p| unsafe { std::mem::transmute::<usize, MenusShim>(p) });
                set_menus(cx, entity, build);
            }
            Rebuilt::Toolbar { window, entity, build } if alive(entity) => {
                // SAFETY: as above.
                let build = translate(build as usize).map_or(build, |p| unsafe { std::mem::transmute::<usize, ToolbarShim>(p) });
                crate::toolbar::set_toolbar(cx, window, entity, build);
            }
            _ => {}
        }
    }
}

pub(crate) fn install_default() {
    let menus = vec![Menu::app(), Menu::edit(), Menu::window()];
    #[cfg(target_os = "macos")]
    if crate::platform::DRAWING_FIRST_FRAMES.get() {
        PENDING_DEFAULT.set(Some(menus));
        return;
    }
    install(menus);
}

#[cfg(target_os = "macos")]
thread_local! {
    static PENDING_DEFAULT: std::cell::Cell<Option<Vec<Menu>>> = const { std::cell::Cell::new(None) };
}

/// A shortcut or inspector command during setup needs the real responder chain already.
#[cfg(target_os = "macos")]
pub(crate) fn finish_default() {
    if let Some(menus) = PENDING_DEFAULT.take() {
        install(menus);
    }
}

/// Leave out stock rows already in an earlier menu (File's Close before Window's),
/// and separators left doubled or trailing. Keep every row when nothing was dropped.
fn drop_repeated_standard_rows(menus: &mut [Menu]) {
    let mut seen = Vec::new();
    for menu in menus {
        let earlier = seen.len();
        let mut dropped = false;
        let mut after_separator = true;
        menu.entries.retain(|entry| {
            if let Entry::Item { action: Action::Selector(sel), stock: true, .. } = entry {
                if seen[..earlier].contains(sel) {
                    dropped = true;
                    return false;
                }
                seen.push(*sel);
            }
            let separator = matches!(entry, Entry::Separator);
            if dropped && after_separator && separator {
                return false;
            }
            after_separator = separator;
            true
        });
        if dropped && after_separator {
            menu.entries.pop();
        }
    }
}

/// \u{2325} in an NSEvent's modifier mask: the Option key's bit, which a chord names `alt`.
const OPTION: usize = 1 << 19;

const NAMED_KEYS: [(&str, &str); 26] = [
    ("enter", "\r"),
    ("escape", "\u{1b}"),
    ("tab", "\t"),
    ("space", " "),
    ("backspace", "\u{8}"),
    ("delete", "\u{7f}"),
    ("left", "\u{f702}"),
    ("right", "\u{f703}"),
    ("up", "\u{f700}"),
    ("down", "\u{f701}"),
    ("home", "\u{f729}"),
    ("end", "\u{f72b}"),
    ("pageup", "\u{f72c}"),
    ("pagedown", "\u{f72d}"),
    ("f1", "\u{f704}"),
    ("f2", "\u{f705}"),
    ("f3", "\u{f706}"),
    ("f4", "\u{f707}"),
    ("f5", "\u{f708}"),
    ("f6", "\u{f709}"),
    ("f7", "\u{f70a}"),
    ("f8", "\u{f70b}"),
    ("f9", "\u{f70c}"),
    ("f10", "\u{f70d}"),
    ("f11", "\u{f70e}"),
    ("f12", "\u{f70f}"),
];

/// The modifier flags of a menu item's key equivalent, in the order a chord writes them. Only AppKit
/// sets `fn` (🌐, on Enter Full Screen); a chord of ours can't name it.
const CMD: usize = 1 << 20;
const CTRL: usize = 1 << 18;
const SHIFT: usize = 1 << 17;
const MODIFIERS: [(&str, usize); 5] = [("fn-", 1 << 23), ("ctrl-", CTRL), ("alt-", OPTION), ("shift-", SHIFT), ("cmd-", CMD)];

/// "shift-cmd-o" → ("o", shift|cmd mask). Named keys map to their AppKit characters.
fn key_equivalent(chord: &str) -> (&str, usize) {
    if chord.is_empty() {
        return ("", 0);
    }
    let (mods, last) = crate::input::split_chord(chord);
    let mut mask = 0usize;
    for m in mods.split('-') {
        mask |= match m {
            "" => continue,
            "cmd" => CMD,
            "alt" | "opt" => OPTION,
            "shift" => SHIFT,
            "ctrl" => CTRL,
            _ => return checked_key(chord, last, mask),
        };
    }
    if last.len() == 1 || (!last.is_ascii() && last.chars().flat_map(char::to_lowercase).count() == 1) {
        return (last, mask);
    }
    if let Some((name, key)) = NAMED_KEYS.iter().find(|(name, _)| name.eq_ignore_ascii_case(last)) {
        return (if last == *name { key } else { last }, mask);
    }
    checked_key(chord, last, mask)
}

#[cold]
fn checked_key<'a>(chord: &str, key: &'a str, mask: usize) -> (&'a str, usize) {
    if let Err(e) = crate::input::check_chord(chord) {
        panic!("menu shortcut {e}");
    }
    (key, mask)
}

/// The chord for a key equivalent, written as `key_equivalent` reads it: `("o", cmd)` is "cmd-o".
/// Empty for a row with no key, such as an alternate that is only ⌥.
#[cfg(target_os = "ios")]
fn chord_of(key: &str, mask: usize) -> String {
    let mut chord = String::new();
    append_chord(&mut chord, key, mask);
    chord
}

#[inline(never)]
fn append(out: &mut String, text: &str) {
    out.push_str(text);
}

#[cold]
fn append_chord(chord: &mut String, key: &str, mask: usize) {
    if key.is_empty() {
        return;
    }
    let named = NAMED_KEYS.iter().find(|(_, ch)| *ch == key).map(|(name, _)| *name);
    let capital = named.is_none() && key.chars().next().is_some_and(|c| c.len_utf8() == key.len() && c.is_uppercase());
    let mask = if capital { mask | SHIFT } else { mask };
    for (prefix, flag) in MODIFIERS {
        if mask & flag != 0 {
            append(chord, prefix);
        }
    }
    if let Some(name) = named {
        append(chord, name);
    } else if key.len() == 1 {
        chord.push((key.as_bytes()[0] as char).to_ascii_lowercase());
    } else {
        append(chord, &key.to_lowercase());
    }
}

fn app_name() -> String {
    unsafe {
        let info: Id = class!("NSProcessInfo").send(sel!("processInfo"), ());
        crate::sys::string_from(send(info, sel!("processName"), ()))
    }
}

/// The Edit action a row of the app's own stands for by its shortcut (⌘X cut, ⌘C copy, ⌘V paste, ⌘A select all, ⌘Z undo, ⇧⌘Z redo), and the focused Coffee text input, or the
/// field editor of a hosted AppKit text field, that answers it instead of the row's handler. None for any other row, while no field is being edited, and for undo and redo while it has
/// nothing to undo or redo (a field editor's are always the document's): the row's are then the document's, as in a native field whose editor has none of its own (Tab into a field
/// leaves ⌘Z to the document).
#[cfg(target_os = "macos")]
mod appkit {
    use super::*;
    use crate::sys::objc::{self, send, Class, ClassBuilder, Id, Strong, NIL};
    use crate::sys::{nsstring, string_from};
    use std::collections::BTreeMap;
    use std::fmt::Write;
    use std::sync::OnceLock;

    thread_local! {
        /// Every row handler of the menu bar and the menus it opened: what each runs, what it asks as
        /// its menu opens, and the id it was given.
        static HANDLERS: RefCell<Vec<Slot>> = const { RefCell::new(Vec::new()) };
        /// The same for the menus of status items, which outlive the menu bar being replaced and other menus closing: numbered from `KEPT` up, each gone when its row is.
        static KEPT_HANDLERS: RefCell<BTreeMap<usize, Slot>> = const { RefCell::new(BTreeMap::new()) };
        /// The `rows_from` builders of the menus of status items, numbered likewise.
        static KEPT_ROWS: RefCell<BTreeMap<usize, Rows>> = const { RefCell::new(BTreeMap::new()) };
        /// The next number of either.
        static NEXT_KEPT: std::cell::Cell<usize> = const { std::cell::Cell::new(KEPT) };
        /// The rows being made belong to a status item's menu.
        static KEEPING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// The first number of a status item's rows; the menu bar's and the popped-up menus' count from 0.
    const KEPT: usize = 1 << 32;

    /// The next number for a row or builder of a status item's menu.
    fn next_kept() -> usize {
        NEXT_KEPT.with(|n| n.replace(n.get() + 1))
    }

    /// Runs `f` with the slot numbered `at`, if it is still there.
    fn with_slot<R>(at: usize, f: impl FnOnce(&mut Slot) -> R) -> Option<R> {
        if at >= KEPT { KEPT_HANDLERS.with_borrow_mut(|h| h.get_mut(&at).map(f)) } else { HANDLERS.with_borrow_mut(|h| h.get_mut(at).map(f)) }
    }

    /// Runs `f` with the rows it makes a status item's, or not.
    fn keeping<R>(kept: bool, f: impl FnOnce() -> R) -> R {
        let outer = KEEPING.with(|k| k.replace(kept));
        let made = f();
        KEEPING.with(|k| k.set(outer));
        made
    }

    /// The native menu of a status item. What its rows run lives as long as the menu does: neither replacing the menu bar nor closing another menu lets go of it.
    pub(crate) fn build_kept(menu: Menu) -> Strong {
        // SAFETY: the NSMenu is built on the main thread, and retained before the pool drains.
        objc::autoreleasepool(|| keeping(true, || unsafe { Strong::retain(build(menu)) }))
    }

    /// The number a status item's row or menu carries: an object that is freed with it, and takes the entry out of its table then.
    fn kept_number_class() -> Class {
        const AT: &std::ffi::CStr = c"coffeeNumber";
        extern "C" fn value(this: Id, _: Sel) -> usize {
            objc::ivar_get(this, AT) as usize
        }
        extern "C" fn set_value(this: Id, _: Sel, at: usize) {
            objc::ivar_set(this, AT, at as *mut std::ffi::c_void);
        }
        extern "C" fn dealloc(this: Id, _: Sel) {
            let at = objc::ivar_get(this, AT) as usize;
            let _slot = KEPT_HANDLERS.try_with(|h| h.borrow_mut().remove(&at));
            let _rows = KEPT_ROWS.try_with(|r| r.borrow_mut().remove(&at));
            // SAFETY: AppKit's own method, reached through the superclass, as the last thing this object does.
            unsafe { objc::send_super::<_, ()>(this, class!("NSObject"), sel!("dealloc"), ()) };
        }
        static CLASS: OnceLock<usize> = OnceLock::new();
        Class(*CLASS.get_or_init(|| {
            ClassBuilder::new(c"CoffeeKeptMenuNumber", class!("NSObject"))
                .ivar_ptr(AT)
                .method(sel!("unsignedIntegerValue"), value as *const std::ffi::c_void, c"Q@:")
                .method(sel!("setUnsignedIntegerValue:"), set_value as *const std::ffi::c_void, c"v@:Q")
                .method(sel!("dealloc"), dealloc as *const std::ffi::c_void, c"v@:")
                .register()
                .0 as usize
        }) as Id)
    }

    /// Hangs the number `at` on `object`, a menu or a row, under `key`.
    fn number(object: Id, key: &'static u8, at: usize) {
        // SAFETY: a new object holding the number, on the main thread; `object` retains it, and this lets go of its own reference.
        unsafe {
            if at >= KEPT {
                let n = Strong::own(kept_number_class().alloc_init());
                let _: () = send(n.id(), sel!("setUnsignedIntegerValue:"), (at,));
                objc::set_associated(object, key, n.id());
            } else {
                let n: Id = class!("NSNumber").send(sel!("numberWithUnsignedInteger:"), (at,));
                objc::set_associated(object, key, n);
            }
        }
    }

    /// The number `object` carries under `key`, if it does.
    fn number_of(object: Id, key: &'static u8) -> Option<usize> {
        let n = objc::associated(object, key);
        // SAFETY: the object `number` made, on the main thread.
        (n != NIL).then(|| unsafe { send::<_, usize>(n, sel!("unsignedIntegerValue"), ()) })
    }

    /// A menu item's slot: what it runs, what it asks as its menu opens, and the id it was given.
    struct Slot {
        run: MenuFn,
        probes: Probes,
        id: String,
    }

    impl Slot {
        /// A slot that only asks questions: standard rows and submenu rows run nothing of ours.
        fn quiet(probes: Probes) -> Slot {
            Slot { run: Box::new(|_, _| {}), probes, id: String::new() }
        }
    }

thread_local! {
    /// The context menu being tracked right now, so the inspector can read and pick from it.
    static OPEN_MENU: std::cell::Cell<Id> = const { std::cell::Cell::new(NIL) };
    /// A menu popped up in a window that isn't on screen: not shown, but open for the inspector
    /// until it picks a row or closes it.
    static UNSHOWN: RefCell<Option<Unshown>> = const { RefCell::new(None) };
    /// `coffee menu N` picked a row of the menu being tracked: its tracking ends as a cancel, but a row was chosen.
    static PICKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The pop-up button that holds and presents the open menu (`Menu::as_pop_up_button`), NIL when the menu is placed by a positioning call.
    static OPEN_BUTTON: std::cell::Cell<Id> = const { std::cell::Cell::new(NIL) };
    /// A row's action was sent: how a menu presented by a pop-up button's click knows a row was picked (that click returns nothing).
    static ACTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// How `cx.pop_up_menu` placed the menu that is open, for `coffee menu` to say.
    static PLACED: RefCell<String> = const { RefCell::new(String::new()) };
}

/// A menu `OPEN_MENU` holds without tracking it: its +1 reference (and its pop-up button's, NIL for a plain menu), and where its handlers start.
struct Unshown {
    menu: Id,
    button: Id,
    base: usize,
    closed: Option<Closed>,
}

/// Where a popped-up menu goes.
pub(crate) fn show(cx: &mut Cx, window: usize, mut menu: Menu, placement: Placement) {
    finish_default();
    if let Some((_, view)) = cx.dispatching {
        bind(&mut menu, view, cx);
    }
    let ns_view = cx.windows[window].platform.view.clone();
    crate::sys::run_loop_soon(move || {
        // SAFETY: the window's view and the menu built just now, on the main thread.
        unsafe {
            let ns_view = ns_view.id();
            let ns_window: Id = send(ns_view, sel!("window"), ());
            let closed = menu.closed.take();
            if ns_window == NIL {
                ended(closed, false);
                return;
            }
            let on_screen: bool = send(ns_window, sel!("isVisible"), ());
            close_unshown(false);
            let base = HANDLERS.with(|h| h.borrow().len());
            let pop_up = menu.pop_up.then_some(placement.anchor).flatten();
            let font = menu.font;
            let ns = build(menu);
            let button = pop_up.map_or(NIL, |anchor| pop_up_button(ns, ns_view, anchor, font, placement.row));
            if button == NIL && placement.min_width > 0.0 {
                let _: () = send(ns, sel!("setMinimumWidth:"), (placement.min_width as f64,));
            }
            let row = placement.row.map_or(NIL, |row| item_at(ns, row as isize));
            let p = crate::sys::CGPoint { x: placement.at.x as f64, y: placement.at.y as f64 };
            OPEN_MENU.with(|m| m.set(ns));
            OPEN_BUTTON.with(|b| b.set(button));
            PLACED.with_borrow_mut(|n| *n = placement.note);
            if !on_screen {
                let _: Id = send(ns, sel!("retain"), ());
                UNSHOWN.with_borrow_mut(|u| *u = Some(Unshown { menu: ns, button, base, closed }));
                return;
            }
            PICKED.with(|p| p.set(false));
            ACTED.with(|a| a.set(false));
            let picked: bool = if button == NIL {
                send(ns, sel!("popUpMenuPositioningItem:atLocation:inView:"), (row, p, ns_view))
            } else {
                let _: () = send(ns_view, sel!("addSubview:"), (button,));
                let _: () = send(button, sel!("performClick:"), (NIL,));
                let _: () = send(button, sel!("removeFromSuperview"), ());
                ACTED.with(|a| a.get())
            };
            let picked = picked || PICKED.with(|p| p.replace(false));
            OPEN_MENU.with(|m| m.set(NIL));
            OPEN_BUTTON.with(|b| b.set(NIL));
            PLACED.with_borrow_mut(String::clear);
            HANDLERS.with(|h| h.borrow_mut().truncate(base));
            if button != NIL {
                let _: () = send(button, sel!("release"), ());
            }
            ended(closed, picked);
        }
    });
}

/// The pop-up button (+1) that holds `menu` and presents it over `anchor`, as the control it stands for does: it has no visible look (alpha 0), `font` is its cell's, and `selected` is the row it
/// shows as its title, which the menu puts over the control; the menu's marks stay the app's. Not in any view yet: the caller adds it for the click and takes it out after.
unsafe fn pop_up_button(menu: Id, view: Id, anchor: Rect, font: Option<f32>, selected: Option<usize>) -> Id {
    // SAFETY: AppKit messages on the main thread; the view is the window's own.
    unsafe {
        let flipped: bool = send(view, sel!("isFlipped"), ());
        let bounds: crate::sys::CGRect = send(view, sel!("bounds"), ());
        let y = if flipped { f64::from(anchor.y) } else { bounds.size.height - f64::from(anchor.y) - f64::from(anchor.h) };
        let frame = crate::sys::CGRect::new(f64::from(anchor.x), y, f64::from(anchor.w), f64::from(anchor.h));
        let button: Id = send(class!("NSPopUpButton").0, sel!("alloc"), ());
        let button: Id = send(button, sel!("initWithFrame:pullsDown:"), (frame, false));
        let cell: Id = send(button, sel!("cell"), ());
        if let Some(points) = font {
            let font: Id = class!("NSFont").send(sel!("systemFontOfSize:"), (f64::from(points),));
            let _: () = send(cell, sel!("setFont:"), (font,));
        }
        let _: () = send(cell, sel!("setAltersStateOfSelectedItem:"), (true,));
        let _: () = send(button, sel!("setAutoenablesItems:"), (false,));
        let _: () = send(button, sel!("setMenu:"), (menu,));
        let _: () = send(button, sel!("selectItemAtIndex:"), (selected.map_or(-1, |row| row as isize),));
        let count: isize = item_count(menu);
        for i in 0..count {
            let item: Id = item_at(menu, i);
            let _: () = send(item, sel!("setState:"), (0isize,));
        }
        let _: () = send(button, sel!("setAlphaValue:"), (0.0f64,));
        button
    }
}

/// Lets go of a menu that was opened without being shown, and the handlers it made: it ended with a row picked or without.
fn close_unshown(picked: bool) {
    if let Some(Unshown { menu, button, base, closed }) = UNSHOWN.with_borrow_mut(Option::take) {
        OPEN_MENU.with(|m| m.set(NIL));
        OPEN_BUTTON.with(|b| b.set(NIL));
        PLACED.with_borrow_mut(String::clear);
        HANDLERS.with(|h| h.borrow_mut().truncate(base));
        // SAFETY: the +1 `show` took; nothing uses the menu after this.
        unsafe {
            let _: () = send(menu, sel!("release"), ());
            if button != NIL {
                let _: () = send(button, sel!("release"), ());
            }
        }
        ended(closed, picked);
    }
}

/// Dismisses a menu that is open but not shown, as Escape or a click elsewhere dismisses a shown one. False if none is open.
pub(crate) fn dismiss_unshown() -> bool {
    let open = UNSHOWN.with_borrow(|u| u.is_some());
    if open {
        close_unshown(false);
    }
    open
}

    /// What a pop-up's place says for `coffee menu`: how AppKit was asked to show it.
    pub(crate) fn note_for(pop_up: bool) -> &'static str {
        if pop_up { ", through a pop-up button" } else { ", by a positioning call" }
    }

    /// Where a menu a control pops up starts, x from the control's left edge: AppKit's own 12-point
    /// inset, so the rows' titles line up with the control's.
    pub(crate) fn anchor_offset() -> f32 {
        -12.0
    }

#[inline(never)]
unsafe fn item_count(menu: Id) -> isize {
    unsafe { send(menu, sel!("numberOfItems"), ()) }
}

#[inline(never)]
unsafe fn item_at(menu: Id, index: isize) -> Id {
    unsafe { send(menu, sel!("itemAtIndex:"), (index,)) }
}

#[inline(never)]
unsafe fn submenu(item: Id) -> Id {
    unsafe { send(item, sel!("submenu"), ()) }
}

#[inline(never)]
unsafe fn application() -> Id {
    unsafe { class!("NSApplication").send(sel!("sharedApplication"), ()) }
}

#[cold]
fn bad_index(count: isize) -> String {
    format!("error: the menu has {count} items\n")
}

#[cold]
fn no_submenu(n: isize) -> String {
    format!("error: item {n} has no submenu\n")
}

#[inline(never)]
fn item_class() -> Class {
    class!("NSMenuItem")
}

fn main_menu() -> Id {
    finish_default();
    // SAFETY: NSApp lives for the whole process. Only queried on the main thread.
    unsafe {
        let app: Id = application();
        send(app, sel!("mainMenu"), ())
    }
}

pub(crate) fn install(mut menus: Vec<Menu>) {
    PENDING_DEFAULT.set(None);
    HANDLERS.with(|h| h.borrow_mut().clear());
    DYNAMIC.with_borrow_mut(Vec::clear);
    GENERATION.with(|g| g.set(g.get().wrapping_add(1)));
    drop_repeated_standard_rows(&mut menus);
    unsafe {
        let bar = ns_menu("");
        let app: Id = application();
        for m in menus {
            let role = m.role;
            let item: Id = item_class().alloc_init();
            let sub = build(m);
            let _: () = send(item, sel!("setSubmenu:"), (sub,));
            let _: () = send(bar, sel!("addItem:"), (item,));
            let _: () = send(item, sel!("release"), ());
            match role {
                Role::Window => send::<_, ()>(app, sel!("setWindowsMenu:"), (sub,)),
                Role::Help => send::<_, ()>(app, sel!("setHelpMenu:"), (sub,)),
                Role::Plain => {}
            }
        }
        let _: () = send(app, sel!("setMainMenu:"), (bar,));
    }
}

#[inline(never)]
unsafe fn autorelease(object: Id) -> Id {
    // SAFETY: a +1 menu, item or image on the main thread, or nil for a missing image.
    unsafe { send(object, sel!("autorelease"), ()) }
}

/// A native menu with autoreleased ownership.
unsafe fn build(menu: Menu) -> Id {
    unsafe {
        let ns = ns_menu(&menu.title);
        if let Some(points) = menu.font {
            let font: Id = class!("NSFont").send(sel!("systemFontOfSize:"), (f64::from(points),));
            let _: () = send(ns, sel!("setFont:"), (font,));
        }
        let mut delegated = fill(ns, menu.entries);
        if let Some(rows) = menu.rows {
            let at = if KEEPING.with(|k| k.get()) {
                let at = next_kept();
                KEPT_ROWS.with_borrow_mut(|r| r.insert(at, rows));
                at
            } else {
                DYNAMIC.with_borrow_mut(|d| {
                    d.push(rows);
                    d.len() - 1
                })
            };
            number(ns, &DYNAMIC_KEY, at);
            delegated = true;
        }
        if delegated {
            let _: () = send(ns, sel!("setDelegate:"), (target(),));
        }
        ns
    }
}

/// Its address names the dynamic-rows entry a menu carries.
static DYNAMIC_KEY: u8 = 0;

/// The builder `menu` was given with `rows_from`, by the number it carries.
fn dynamic_rows(menu: Id) -> Option<Rows> {
    let at = number_of(menu, &DYNAMIC_KEY)?;
    if at >= KEPT { KEPT_ROWS.with_borrow(|r| r.get(&at).cloned()) } else { DYNAMIC.with_borrow(|d| d.get(at).cloned()) }
}

/// Brings a dynamic menu's rows up to date, as AppKit asks when it opens: the rows `rows_from` builds replace
/// the ones it has. With the app busy (a menu opened from inside a handler) or its entity gone, it keeps them.
pub(crate) unsafe fn refill(menu: Id, cx: &mut Cx) {
    let Some(rows) = dynamic_rows(menu) else { return };
    let Some(fresh) = rows(cx) else { return };
    let kept = number_of(menu, &DYNAMIC_KEY).is_some_and(|at| at >= KEPT);
    // SAFETY: a live NSMenu AppKit is opening, or the inspector walked to, on the main thread.
    unsafe {
        let _: () = send(menu, sel!("removeAllItems"), ());
        keeping(kept, || fill(menu, fresh.entries));
    }
}

/// Adds the rows `entries` describe to `ns`, and says whether any row needs its menu's delegate to be brought up to date.
unsafe fn fill(ns: Id, entries: Vec<Entry>) -> bool {
    unsafe {
        let mut delegated = false;
        for entry in entries {
            let item: Id = match entry {
                Entry::Separator => item_class().send(sel!("separatorItem"), ()),
                Entry::Header(title) => header(&title),
                Entry::Submenu { menu: m, checked, enabled, mut look } => {
                    let item = titled_item(&m.title);
                    let sub = build(m);
                    let _: () = send(item, sel!("setSubmenu:"), (sub,));
                    let probes = Probes { checked, enabled, title: look.title.take(), visible: look.visible.take() };
                    if probes.any() {
                        attach(item, Slot { id: look.id.take().unwrap_or_default(), ..Slot::quiet(probes) });
                        delegated = true;
                    }
                    decorate(item, &look);
                    autorelease(item)
                }
                Entry::Services => {
                    let services = ns_menu("Services");
                    let item = titled_item("Services");
                    let _: () = send(item, sel!("setSubmenu:"), (services,));
                    let app: Id = application();
                    let _: () = send(app, sel!("setServicesMenu:"), (services,));
                    autorelease(item)
                }
                Entry::View { title, view } => {
                    let item = titled_item(&title);
                    let _: () = send(item, sel!("setView:"), (view.0 as Id,));
                    let _: () = send(item, sel!("setAction:"), (sel!("coffeeMenu:"),));
                    let _: () = send(item, sel!("setTarget:"), (target(),));
                    attach(item, Slot::quiet(Probes::default()));
                    autorelease(item)
                }
                Entry::Item { title, chord, action, checked, enabled, mut look, stock: _ } => {
                    let (key, mut mask) = key_equivalent(&chord);
                    if look.alternate && key.is_empty() && mask == 0 {
                        mask = OPTION;
                    }
                    let probes = Probes { checked, enabled, title: look.title.take(), visible: look.visible.take() };
                    let id = look.id.take().unwrap_or_default();
                    delegated |= probes.any();
                    let (sel, target, slot) = match action {
                        Action::Selector(sel) => (sel, NIL, (probes.any() || !id.is_empty()).then(|| Slot { id, ..Slot::quiet(probes) })),
                        Action::ForView(_) => panic!("`Menu::action` items only work in `cx.context_menu(..)` and `cx.pop_up_menu(..)`; use `Menu::item` in the menu bar"),
                        Action::Handler(run) => (sel!("coffeeMenu:"), target(), Some(Slot { run, probes, id })),
                    };
                    let item: Id = send(item_class().0, sel!("alloc"), ());
                    let item: Id = send(
                        item,
                        sel!("initWithTitle:action:keyEquivalent:"),
                        (nsstring(&title), sel, nsstring(key)),
                    );
                    let _: () = send(item, sel!("setKeyEquivalentModifierMask:"), (mask,));
                    if target != NIL {
                        let _: () = send(item, sel!("setTarget:"), (target,));
                    }
                    if let Some(slot) = slot {
                        attach(item, slot);
                    }
                    decorate(item, &look);
                    if look.alternate {
                        let _: () = send(item, sel!("setAlternate:"), (true,));
                    }
                    autorelease(item)
                }
            };
            let _: () = send(ns, sel!("addItem:"), (item,));
        }
        delegated
    }
}

/// A retained menu item for a submenu or custom view.
#[inline(never)]
unsafe fn titled_item(title: &str) -> Id {
    unsafe {
        let item: Id = item_class().alloc_init();
        let _: () = send(item, sel!("setTitle:"), (nsstring(title),));
        item
    }
}

/// A section header row, or a disabled row of that title where AppKit has none (before macOS 14).
unsafe fn header(title: &str) -> Id {
    unsafe {
        let item_class = item_class();
        if send::<_, bool>(item_class.0, sel!("respondsToSelector:"), (sel!("sectionHeaderWithTitle:"),)) {
            return item_class.send(sel!("sectionHeaderWithTitle:"), (nsstring(title),));
        }
        let item: Id = send(item_class.0, sel!("alloc"), ());
        let item: Id = send(item, sel!("initWithTitle:action:keyEquivalent:"), (nsstring(title), NIL, nsstring("")));
        let _: () = send(item, sel!("setEnabled:"), (false,));
        autorelease(item)
    }
}

/// Gives `item` its icon and indentation.
unsafe fn decorate(item: Id, look: &Look) {
    unsafe {
        if look.indent > 0 {
            let _: () = send(item, sel!("setIndentationLevel:"), (look.indent as isize,));
        }
        let image: Id = match &look.icon {
            None => return,
            Some(Icon::Symbol(name)) => class!("NSImage").send(sel!("imageWithSystemSymbolName:accessibilityDescription:"), (nsstring(name), NIL)),
            Some(Icon::File(path)) => {
                let image: Id = send(class!("NSImage").0, sel!("alloc"), ());
                let image: Id = send(image, sel!("initWithContentsOfFile:"), (nsstring(&expand_home(path)),));
                autorelease(image)
            }
            Some(Icon::Pixels(p)) if !p.is_plain() => NIL,
            Some(Icon::Pixels(p)) => {
                crate::sys::symbol::image_from_bgra(p.data(), p.width() as usize, p.height() as usize, p.scale() as f64).unwrap_or(NIL)
            }
        };
        if image == NIL {
            eprintln!("coffee: menu row {:?} has an icon that didn't load; it shows without one", string_from(send(item, sel!("title"), ())));
            return;
        }
        if look.template {
            let _: () = send(image, sel!("setTemplate:"), (true,));
        }
        let _: () = send(item, sel!("setImage:"), (image,));
        if send::<_, bool>(item, sel!("respondsToSelector:"), (sel!("setPreferredImageVisibility:"),)) {
            let _: () = send(item, sel!("setPreferredImageVisibility:"), (1isize,));
        }
    }
}

fn expand_home(path: &str) -> Cow<'_, str> {
    if let Some(rest) = path.strip_prefix("~/") && let Some(home) = std::env::var_os("HOME") {
        Cow::Owned(format!("{}/{rest}", home.to_string_lossy()))
    } else {
        Cow::Borrowed(path)
    }
}

/// ⌥ in an NSEvent's modifier mask.
fn attach(item: Id, slot: Slot) {
    let at = if KEEPING.with(|k| k.get()) {
        let at = next_kept();
        KEPT_HANDLERS.with_borrow_mut(|h| h.insert(at, slot));
        at
    } else {
        HANDLERS.with_borrow_mut(|h| {
            h.push(slot);
            h.len() - 1
        })
    };
    number(item, &SLOT_KEY, at);
}

/// Its address names the slot an item carries.
static SLOT_KEY: u8 = 0;

/// The number of the slot `item` was attached, if it was.
#[inline(never)]
fn slot_of(item: Id) -> Option<usize> {
    number_of(item, &SLOT_KEY)
}

/// Brings `item` up to date from its slot, and says whether it's enabled; true for an item with no
/// closures. With the `Cx` busy (a menu opened from inside a handler), it keeps what it showed.
fn validate(item: Id) -> bool {
    validate_with(item, &mut |p| crate::task::with_cx_now(|cx| p.read(cx)))
}

/// `validate`, asking the app through `ask`, which gives None when it can't.
fn validate_with(item: Id, ask: &mut dyn FnMut(&Probes) -> Option<Read>) -> bool {
    let probes = slot_of(item).and_then(|at| with_slot(at, |s| s.probes.clone()));
    let Some(probes) = probes else { return true };
    let read = ask(&probes);
    // SAFETY: an NSMenuItem AppKit handed us, on the main thread.
    unsafe {
        if let Some(Read { checked, title, visible, .. }) = &read {
            if let Some(mark) = checked {
                let _: () = send(item, sel!("setState:"), (mark.state(),));
            }
            if let Some(title) = title
                && string_from(send(item, sel!("title"), ())) != *title
            {
                let _: () = send(item, sel!("setTitle:"), (nsstring(title),));
            }
            if let Some(shown) = visible {
                let _: () = send(item, sel!("setHidden:"), (!*shown,));
            }
        }
        match (&probes.enabled, read.and_then(|r| r.enabled)) {
            (None, _) => true,
            (Some(_), Some(on)) => on,
            (Some(_), None) => send(item, sel!("isEnabled"), ()),
        }
    }
}

/// AppKit doesn't validate a submenu's row through us, so a `.enabled(..)` on one is applied here, as its menu opens.
unsafe fn apply_submenu_enabling(item: Id, enabled: bool) {
    // SAFETY: an NSMenuItem AppKit handed us, on the main thread.
    unsafe {
        let has_probe = slot_of(item).and_then(|at| with_slot(at, |s| s.probes.enabled.is_some())).unwrap_or(false);
        if has_probe && submenu(item) != NIL {
            let _: () = send(item, sel!("setEnabled:"), (enabled,));
        }
    }
}

unsafe fn ns_menu(title: &str) -> Id {
    unsafe {
        let m: Id = send(class!("NSMenu").0, sel!("alloc"), ());
        let m: Id = send(m, sel!("initWithTitle:"), (nsstring(title),));
        autorelease(m)
    }
}

/// Runs the menu bar's item for `chord` as a real key press in `window` would: a disabled item takes
/// a ⌘ key and does nothing, while a key without ⌘, which AppKit never offers the menu bar, is the
/// views' when its item is disabled. An item with no target of its own (the Edit menu's) goes to the first
/// responder that takes its action, which AppKit looks for from the key window; driven from the
/// terminal while another app is in front, `window` isn't key, so it's looked for from `window`.
///
/// A press from the driver holds the app's `Cx`, so AppKit's own validation below cannot ask the app and would keep what the row showed the last time its menu was read; given the `Cx`, the
/// row's menu is brought up to date through it first, and the press finds the row as the app has it now, as a user's press finds it.
pub(crate) fn perform_shortcut(chord: &str, window: Id, cx: Option<&mut Cx>) -> bool {
    let equivalent = key_equivalent(chord);
    let bare = equivalent.1 & CMD == 0;
    if window != NIL && crate::platform::keeps_chord(window, chord, bare) {
        return false;
    }
    let Some((menu, i, item)) = shortcut_item(equivalent) else { return false };
    if let Some(cx) = cx {
        // SAFETY: `menu` is a live menu of the main menu, found just now on the main thread.
        unsafe { refresh_all(menu, cx) };
    }
    // SAFETY: `menu` and `item` are live items of the main menu, found just now on the main thread;
    // `window` is an open window of the app or nil.
    unsafe {
        let app: Id = application();
        let key: Id = send(app, sel!("keyWindow"), ());
        let target: Id = send(item, sel!("target"), ());
        if target != NIL || window == NIL || key == window {
            let _: () = send(menu, sel!("update"), ());
            let enabled: bool = send(item, sel!("isEnabled"), ());
            if enabled {
                let _: () = send(menu, sel!("performActionForItemAtIndex:"), (i,));
            }
            return enabled || !bare;
        }
        let action: Sel = send(item, sel!("action"), ());
        if let Some(responder) = responder_for(window, app, action)
            && validates(responder, item)
        {
            let _: bool = send(app, sel!("sendAction:to:from:"), (action, responder, item));
            return true;
        }
    }
    !bare
}

/// The first object in `window`'s responder chain, then its delegate, the app and the app's
/// delegate, that responds to `action`: where AppKit sends a menu item with no target.
unsafe fn responder_for(window: Id, app: Id, action: Sel) -> Option<Id> {
    unsafe {
        let responds = |object: Id| object != NIL && send::<_, bool>(object, sel!("respondsToSelector:"), (action,));
        let mut responder: Id = send(window, sel!("firstResponder"), ());
        while responder != NIL {
            if responds(responder) {
                return Some(responder);
            }
            responder = send(responder, sel!("nextResponder"), ());
        }
        let delegate: Id = send(window, sel!("delegate"), ());
        let app_delegate: Id = send(app, sel!("delegate"), ());
        [delegate, app, app_delegate].into_iter().find(|&object| responds(object))
    }
}

/// Whether `responder` enables `item`, as AppKit asks it before a menu item runs.
unsafe fn validates(responder: Id, item: Id) -> bool {
    unsafe {
        let asks = |name: Sel| send::<_, bool>(responder, sel!("respondsToSelector:"), (name,));
        if asks(sel!("validateMenuItem:")) {
            send(responder, sel!("validateMenuItem:"), (item,))
        } else if asks(sel!("validateUserInterfaceItem:")) {
            send(responder, sel!("validateUserInterfaceItem:"), (item,))
        } else {
            true
        }
    }
}

/// Whether the menu bar's item for `chord` is one of the Edit menu's standard actions (Undo,
/// Redo, Cut, Copy, Paste, Paste and Match Style, Delete, Select All), which stand aside for the app's `on_key` with no text
/// field focused.
pub(crate) fn is_edit_shortcut(chord: &str) -> bool {
    const EDIT: [&str; 8] = ["undo:", "redo:", "cut:", "copy:", "paste:", "pasteAsPlainText:", "selectAll:", "delete:"];
    shortcut_item(key_equivalent(chord)).is_some_and(|(_, _, item)| EDIT.contains(&crate::sys::textinput::sel_name(crate::sys::textinput::item_action(item))))
}

/// The main menu's item for this key equivalent: its menu, its index there, and the item.
fn shortcut_item((key, mask): (&str, usize)) -> Option<(Id, isize, Id)> {
    unsafe fn find(menu: Id, key: Id, mask: usize) -> Option<(Id, isize, Id)> {
        // SAFETY: the main menu and its items, walked on the main thread; `key` lives through this call.
        unsafe {
            let count: isize = item_count(menu);
            for i in 0..count {
                let item: Id = item_at(menu, i);
                let sub: Id = submenu(item);
                if sub != NIL {
                    if let Some(found) = find(sub, key, mask) {
                        return Some(found);
                    }
                    continue;
                }
                let m: usize = send(item, sel!("keyEquivalentModifierMask"), ());
                if m & 0xffff_0000 != mask {
                    continue;
                }
                let k: Id = send(item, sel!("keyEquivalent"), ());
                if k == key || send::<_, bool>(k, sel!("isEqualToString:"), (key,)) {
                    return Some((menu, i, item));
                }
            }
            None
        }
    }
    if key.is_empty() {
        return None;
    }
    let menu = main_menu();
    if menu == NIL {
        return None;
    }
    // SAFETY: the main menu is live and `key` is autoreleased on the main thread.
    unsafe { find(menu, nsstring(key), mask) }
}

fn field_for_edit(item: Id) -> Option<(Id, &'static str)> {
    // SAFETY: the live NSMenuItem AppKit is validating or dispatching, on the main thread.
    // Only a single ASCII key can be an Edit shortcut; read it without a UTF-8 copy.
    let (key, mask) = unsafe {
        let mask = send::<_, usize>(item, sel!("keyEquivalentModifierMask"), ()) & 0xffff_0000;
        if mask != CMD && mask != CMD | SHIFT {
            return None;
        }
        let key: Id = send(item, sel!("keyEquivalent"), ());
        if send::<_, usize>(key, sel!("length"), ()) != 1 {
            return None;
        }
        let c: u16 = send(key, sel!("characterAtIndex:"), (0usize,));
        if send::<_, Id>(item, sel!("target"), ()) == NIL {
            return None;
        }
        (u8::try_from(c).ok()?.to_ascii_lowercase(), mask)
    };
    let action = match (key, mask) {
        (b'x', CMD) => "cut:",
        (b'c', CMD) => "copy:",
        (b'v', CMD) => "paste:",
        (b'a', CMD) => "selectAll:",
        (b'z', CMD) => "undo:",
        (b'z', _) => "redo:",
        _ => return None,
    };
    let Some(view) = crate::platform::textinput::focused_view() else {
        return crate::platform::native::editing_field().filter(|_| !matches!(action, "undo:" | "redo:")).map(|editor| (editor, action));
    };
    let has_history = matches!(action, "undo:" | "redo:").then(|| crate::platform::textinput::field_allows(view, action));
    (has_history.is_none() || has_history == Some(Some(true))).then_some((view, action))
}

#[inline(never)]
fn target() -> Id {
    static TARGET: OnceLock<usize> = OnceLock::new();
    *TARGET.get_or_init(|| {
        extern "C" fn on_menu(_: Id, _: Sel, item: Id) {
            ACTED.with(|a| a.set(true));
            if let Some((view, action)) = field_for_edit(item) {
                crate::platform::textinput::edit_menu(view, action);
                return;
            }
            let Some(at) = slot_of(item) else { return };
            let Some((f, id)) = with_slot(at, |s| (std::mem::replace(&mut s.run, Box::new(|_, _| {})), s.id.clone())) else { return };
            let generation = GENERATION.with(|g| g.get());
            crate::task::with_cx(move |cx| {
                f(cx, &id);
                if at >= KEPT || GENERATION.with(|g| g.get()) == generation {
                    with_slot(at, |slot| slot.run = f);
                }
            });
        }
        extern "C" fn validate_item(_: Id, _: Sel, item: Id) -> bool {
            if let Some((view, action)) = field_for_edit(item) {
                return crate::platform::textinput::field_allows(view, action).unwrap_or(true);
            }
            validate(item)
        }
        extern "C" fn needs_update(_: Id, _: Sel, menu: Id) {
            // SAFETY: the NSMenu AppKit is about to show, on the main thread, retained while the app's
            // `rows_from` runs: it can take the menu off a status item, which may be all that holds it.
            unsafe {
                let _menu = Strong::retain(menu);
                if dynamic_rows(menu).is_some() {
                    crate::task::with_cx_now(|cx| refill(menu, cx));
                }
                list_hidden_windows(menu);
                let count: isize = item_count(menu);
                for i in 0..count {
                    let item: Id = item_at(menu, i);
                    let on = validate(item);
                    apply_submenu_enabling(item, on);
                }
            }
        }
        let cls: Class = ClassBuilder::new(c"CoffeeMenuTarget", class!("NSObject"))
            .method(sel!("coffeeMenu:"), on_menu as *const c_void, c"v@:@")
            .method(sel!("validateMenuItem:"), validate_item as *const c_void, c"B@:@")
            .method(sel!("menuNeedsUpdate:"), needs_update as *const c_void, c"v@:@")
            .register();
        cls.alloc_init() as usize
    }) as Id
}

#[inline(never)]
fn inspector_sel(name: &str) -> Sel {
    Sel::named(name)
}

/// One parser for every inspector menu path. The click command also checks empty steps.
struct MenuPath<'a>(std::str::Split<'a, char>);

impl<'a> Iterator for MenuPath<'a> {
    type Item = &'a str;

    #[inline(never)]
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(str::trim)
    }
}

#[inline(never)]
fn menu_reply(text: &str) -> String {
    text.to_owned()
}

#[inline(never)]
fn menu_index(text: &str) -> Option<isize> {
    text.parse().ok()
}

#[inline(never)]
unsafe fn is_enabled(item: Id) -> bool {
    // SAFETY: a live NSMenuItem on the main thread, as for `item_at`.
    unsafe { send(item, inspector_sel("isEnabled"), ()) }
}

/// `coffee menubar [PATH]`: the menu bar's menus, or the items of the one at PATH ("View" or
/// "View > Sort By"), checked and enabled as they'd show if opened now.
#[cold]
pub(crate) fn inspect_menubar(path: &str, cx: &mut Cx) -> String {
    let (menu, suffix) = path.rsplit_once(' ').unwrap_or(("", path));
    let pick = menu_index(suffix);
    let path = if pick.is_some() { menu } else { path };
    // SAFETY: the main menu and its items, walked on the main thread.
    unsafe {
        let mut menu = main_menu();
        for title in MenuPath(path.split('>')).filter(|t| !t.is_empty()) {
            if menu == NIL {
                break;
            }
            refresh_all(menu, cx);
            let count: isize = item_count(menu);
            let by_index = title.strip_prefix('[').and_then(|t| t.strip_suffix(']')).and_then(|n| menu_index(n.trim()));
            let found = match by_index {
                Some(n) if (0..count).contains(&n) => Some(item_at(menu, n)),
                Some(_) => None,
                None => (0..count).map(|i| item_at(menu, i)).find(|&item| title_of(item) == title),
            };
            let Some(item) = found else {
                return format!("error: no menu `{title}` in `{path}`\n");
            };
            menu = submenu(item);
            if menu != NIL {
                refill(menu, cx);
                list_hidden_windows(menu);
            }
        }
        if menu == NIL {
            return menu_reply("error: no menu bar\n");
        }
        refresh_all(menu, cx);
        let count: isize = item_count(menu);
        if let Some(i) = pick {
            if !(0..count).contains(&i) {
                return bad_index(count);
            }
            let item: Id = item_at(menu, i);
            if !is_enabled(item) {
                return menu_reply("error: that item is disabled\n");
            }
            let menu = menu as usize;
            crate::sys::run_loop_soon(move || {
                // SAFETY: the menu bar's menus live as long as the menu bar, on the main thread.
                let _: () = send(menu as Id, inspector_sel("performActionForItemAtIndex:"), (i,));
            });
            return menu_reply("ok\n");
        }
        let autoenables: bool = send(menu, inspector_sel("autoenablesItems"), ());
        let _: () = send(menu, inspector_sel("setAutoenablesItems:"), (false,));
        let out = list(menu);
        let _: () = send(menu, inspector_sel("setAutoenablesItems:"), (autoenables,));
        out
    }
}

/// AppKit lists a window in the Window menu once it is on screen. A window the app opened hidden (a test, a run
/// with nothing on screen) is listed here as it would be on screen, when its menu opens, so the menu reads the same.
unsafe fn list_hidden_windows(menu: Id) {
    // SAFETY: NSApp and its windows, on the main thread.
    unsafe {
        let app: Id = application();
        if menu == NIL || send::<_, Id>(app, sel!("windowsMenu"), ()) != menu {
            return;
        }
        let windows: Id = send(app, sel!("windows"), ());
        let count: usize = send(windows, sel!("count"), ());
        for i in 0..count {
            let window: Id = send(windows, sel!("objectAtIndex:"), (i,));
            let listed = !send::<_, bool>(window, sel!("isVisible"), ())
                && !send::<_, bool>(window, sel!("isMiniaturized"), ())
                && !send::<_, bool>(window, sel!("isExcludedFromWindowsMenu"), ())
                && send::<_, usize>(window, sel!("styleMask"), ()) & 1 != 0
                && !send::<_, bool>(window, sel!("isKindOfClass:"), (class!("NSPanel"),));
            if !listed {
                continue;
            }
            let title: Id = send(window, sel!("title"), ());
            if send::<_, usize>(title, sel!("length"), ()) != 0 {
                let _: () = send(app, sel!("addWindowsItem:title:filename:"), (window, title, false));
            }
        }
    }
}

/// An item's title, or its submenu's: the menu bar's own items carry theirs on the submenu.
#[inline(never)]
unsafe fn title_of(item: Id) -> String {
    unsafe {
        let sub: Id = submenu(item);
        let title = string_from(send(item, inspector_sel("title"), ()));
        if sub != NIL && (title.is_empty() || title == "NSMenuItem") { string_from(send(sub, inspector_sel("title"), ())) } else { title }
    }
}

/// Brings every row of `menu` up to date from the app, as AppKit does when it opens a menu, but
/// through `cx`, which the inspector holds. A row of ours that targets our handler also gets its
/// enabling, since the inspector turns auto-enabling off to list it.
pub(crate) unsafe fn refresh_all(menu: Id, cx: &mut Cx) {
    unsafe {
        let count: isize = item_count(menu);
        for i in 0..count {
            let item: Id = item_at(menu, i);
            if slot_of(item).is_none() {
                continue;
            }
            let enabled = validate_with(item, &mut |p| Some(p.read(cx)));
            apply_submenu_enabling(item, enabled);
            let ours = send::<_, Id>(item, sel!("target"), ()) == target();
            if ours && submenu(item) == NIL {
                let _: () = send(item, sel!("setEnabled:"), (enabled,));
            }
        }
    }
}

/// One line per item, as `describe` writes it; the rows of AppKit's own that are hidden are counted.
unsafe fn list(menu: Id) -> String {
    let mut out = String::new();
    let hidden_rows = unsafe { append_rows(&mut out, menu, item_count(menu)) };
    if hidden_rows > 0 {
        let _ = writeln!(out, "({hidden_rows} hidden rows of AppKit's own not listed)");
    }
    out
}

/// Both menu inspectors write directly into their reply. Keep AppKit's row
/// numbers, including gaps for its hidden duplicates (e.g. Enter Full Screen).
#[cold]
unsafe fn append_rows(out: &mut String, menu: Id, count: isize) -> usize {
    let mut hidden_rows = 0;
    unsafe {
        for i in 0..count {
            let item = item_at(menu, i);
            if send::<_, bool>(item, inspector_sel("isSeparatorItem"), ()) {
                let _ = writeln!(out, "{i}  ───");
                continue;
            }
            let hidden: bool = send(item, inspector_sel("isHidden"), ());
            let slot = slot_of(item);
            if hidden && slot.is_none() {
                hidden_rows += 1;
                continue;
            }
            let _ = write!(out, "{i}  ");
            describe(out, item, hidden, slot);
            out.push('\n');
        }
    }
    hidden_rows
}

/// Title, state, shortcut, submenu indicator and notes, with the id last.
#[cold]
unsafe fn describe(line: &mut String, item: Id, hidden: bool, slot: Option<usize>) {
    unsafe {
        let state: isize = send(item, inspector_sel("state"), ());
        let enabled = is_enabled(item);
        let sub: Id = submenu(item);
        let key = string_from(send(item, inspector_sel("keyEquivalent"), ()));
        let mask: usize = send(item, inspector_sel("keyEquivalentModifierMask"), ());
        append(line, &title_of(item));
        match state {
            1 => append(line, "  ✓"),
            -1 => append(line, "  –"),
            _ => {}
        }
        if !key.is_empty() {
            append(line, "  [");
            append_chord(line, &key, mask & 0xffff_0000);
            line.push(']');
        }
        if sub != NIL {
            append(line, "  ›");
        }
        if !enabled {
            append(line, "  (disabled)");
        }
        if hidden {
            append(line, "  (hidden)");
        }
        if send::<_, bool>(item, inspector_sel("isAlternate"), ()) {
            append(line, "  (alternate, with ⌥)");
        }
        if send::<_, bool>(item, inspector_sel("isSectionHeader"), ()) {
            append(line, "  (section header)");
        }
        let image: Id = send(item, inspector_sel("image"), ());
        if image != NIL {
            append(line, if send::<_, bool>(image, inspector_sel("isTemplate"), ()) { "  (icon, template)" } else { "  (icon)" });
        }
        let indent: isize = send(item, inspector_sel("indentationLevel"), ());
        if indent > 0 {
            let _ = write!(line, "  (indent {indent})");
        }
        if let Some(true) = slot.and_then(|at| with_slot(at, |s| {
            if s.id.is_empty() { return false }
            append(line, "  #");
            append(line, &s.id);
            true
        })) {
            return;
        }
        let target: Id = send(item, inspector_sel("target"), ());
        if target != NIL && target != self::target() {
            let id = string_from(send(item, inspector_sel("identifier"), ()));
            if !id.is_empty() {
                append(line, "  #");
                append(line, &id);
            }
        }
    }
}

/// `coffee menu [N | close]`: lists the open context or pop-up menu, picks item N and closes it, or
/// closes it. Works while the menu is tracking, because the inspector runs on the main queue in
/// every mode.
#[cold]
pub(crate) fn inspect_menu(pick: Option<&[usize]>, close: bool, cx: &mut Cx) -> String {
    let ns = OPEN_MENU.with(|m| m.get());
    if ns == NIL {
        return menu_reply("no context menu is open\n");
    }
    let unshown = UNSHOWN.with_borrow(|u| u.is_some());
    // SAFETY: the NSMenu open now and its items, on the main thread.
    unsafe {
        let count: isize = item_count(ns);
        if close {
            let _: () = send(ns, inspector_sel("cancelTracking"), ());
            close_unshown(false);
            return menu_reply("ok\n");
        }
        refresh_all(ns, cx);
        if let Some(path) = pick {
            let mut menu = ns;
            for (depth, &i) in path.iter().enumerate() {
                let count: isize = item_count(menu);
                if i >= count as usize {
                    return bad_index(count);
                }
                let item: Id = item_at(menu, i as isize);
                if !is_enabled(item) {
                    return menu_reply("error: that item is disabled\n");
                }
                if depth + 1 == path.len() {
                    PICKED.with(|p| p.set(!unshown));
                    let _: () = send(ns, inspector_sel("cancelTracking"), ());
                    let _: () = send(menu, inspector_sel("performActionForItemAtIndex:"), (i as isize,));
                    if unshown {
                        close_unshown(true);
                    }
                    return menu_reply("ok\n");
                }
                menu = submenu(item);
                if menu == NIL {
                    return no_submenu(i as isize);
                }
                refill(menu, cx);
                refresh_all(menu, cx);
            }
            return menu_reply("error: usage: menu N or menu N>M (item M of item N's submenu)\n");
        }
        let mut out = PLACED.with_borrow(Clone::clone);
        let button = OPEN_BUTTON.with(|b| b.get());
        if button != NIL {
            let title_row: isize = send(button, inspector_sel("indexOfSelectedItem"), ());
            let cell: Id = send(button, inspector_sel("cell"), ());
            let cell_font: Id = send(cell, inspector_sel("font"), ());
            let own: bool = send::<_, Id>(button, inspector_sel("menu"), ()) == ns;
            let _ = writeln!(out, "pop-up button: title row {title_row}, font {} pt, {}", send::<_, f64>(cell_font, inspector_sel("pointSize"), ()), if own { "holds this menu" } else { "holds another menu" });
        }
        let font: Id = send(ns, inspector_sel("font"), ());
        let size: crate::sys::CGSize = send(ns, inspector_sel("size"), ());
        let _ = writeln!(out, "font {} pt, {}×{}", send::<_, f64>(font, inspector_sel("pointSize"), ()), size.width, size.height);
        append_rows(&mut out, ns, count);
        if unshown {
            out += "(not shown: its window is not on screen)\n";
        }
        out
    }
}

/// `coffee menu in N [> M …]`: lists the rows of the submenu of item N of the open context menu (of item M of that, and so on), as `coffee menu` lists the menu itself. It needs no
/// keys, so it works in a menu that is open but not shown.
#[cold]
pub(crate) fn inspect_menu_in(path: &str, cx: &mut Cx) -> String {
    let mut menu = OPEN_MENU.with(|m| m.get());
    if menu == NIL {
        return menu_reply("no context menu is open\n");
    }
    // SAFETY: the NSMenu open now and its items, on the main thread.
    unsafe {
        for step in MenuPath(path.split('>')).filter(|s| !s.is_empty()) {
            let Some(n) = menu_index(step) else { return format!("error: `{step}` is not an item number; usage: menu in N [> M ...]\n") };
            let count: isize = item_count(menu);
            if !(0..count).contains(&n) {
                return bad_index(count);
            }
            let item: Id = item_at(menu, n);
            let sub: Id = submenu(item);
            if sub == NIL {
                return no_submenu(n);
            }
            menu = sub;
            refill(menu, cx);
        }
        refresh_all(menu, cx);
        list(menu)
    }
}

/// `coffee menu open N`: opens item N's submenu in the open context menu as the keyboard does,
/// the down arrow once for each item it can land on up to N, then the right arrow, queued for the
/// menu's tracking loop.
#[cold]
pub(crate) fn inspect_menu_open(n: usize) -> String {
    let menu = OPEN_MENU.with(|m| m.get());
    if menu == NIL {
        return menu_reply("no context menu is open\n");
    }
    // SAFETY: the NSMenu tracking now and its items, on the main thread.
    let (title, steps) = unsafe {
        let count: isize = item_count(menu);
        if n >= count as usize {
            return bad_index(count);
        }
        let item: Id = item_at(menu, n as isize);
        if submenu(item) == NIL {
            return no_submenu(n as isize);
        }
        let lands = |i: isize| {
            let it: Id = item_at(menu, i);
            !send::<_, bool>(it, inspector_sel("isSeparatorItem"), ()) && !send::<_, bool>(it, inspector_sel("isHidden"), ()) && is_enabled(it)
        };
        (string_from(send(item, inspector_sel("title"), ())), (0..=n as isize).filter(|&i| lands(i)).count())
    };
    for _ in 0..steps {
        crate::platform::native::post_key("down", "");
    }
    crate::platform::native::post_key("right", "");
    format!("opening {title}\n")
}

/// `coffee menu click N X Y`: a real click at X Y points from the top-left of the view of item N
/// of the open context menu (`3>0` for item 0 of item 3's submenu, once it's open), queued for the
/// menu's own tracking loop to hand the view as it would a hand's, with the pointer moved there.
#[cold]
pub(crate) fn inspect_menu_click(path: &str, x: f64, y: f64) -> String {
    let mut menu = OPEN_MENU.with(|m| m.get());
    if menu == NIL {
        return menu_reply("no context menu is open\n");
    }
    let mut previous = 0;
    // SAFETY: the NSMenu tracking now and its items, on the main thread.
    unsafe {
        let mut item = NIL;
        for step in MenuPath(path.split('>')) {
            if item != NIL {
                menu = submenu(item);
                if menu == NIL {
                    return no_submenu(previous);
                }
            }
            let count: isize = item_count(menu);
            match menu_index(step) {
                Some(n) if (0..count).contains(&n) => {
                    item = item_at(menu, n);
                    previous = n;
                }
                _ => return format!("error: `{path}` doesn't name an item; the menu has {count}\n"),
            }
        }
        let view: Id = send(item, inspector_sel("view"), ());
        if view == NIL {
            return format!("error: item {path} has no view of its own; pick it with `coffee menu N`\n");
        }
        let window: Id = send(view, inspector_sel("window"), ());
        if window == NIL {
            return format!("error: item {path} isn't on screen; its submenu has to be open\n");
        }
        let flipped: bool = send(view, inspector_sel("isFlipped"), ());
        let bounds: crate::sys::CGRect = send(view, inspector_sel("bounds"), ());
        let local = crate::sys::CGPoint { x, y: if flipped { y } else { bounds.size.height - y } };
        let at: crate::sys::CGPoint = send(view, inspector_sel("convertPoint:toView:"), (local, NIL));
        use crate::platform::native::{mouse_event, post_event, Press};
        post_event(mouse_event(window, at, Press::Down));
        post_event(mouse_event(window, at, Press::Up));
        format!("clicked {path} at ({x}, {y})\n")
    }
}
}

#[cfg(target_os = "macos")]
pub(crate) use appkit::*;
#[cfg(target_os = "ios")]
pub(crate) mod uikit {
    use super::*;
    use crate::platform::{attached, finite_rect, is_stable_presenter};
    use crate::sys::objc::Id;

    thread_local! {
        /// The menu bar this app installed. iOS draws no bar, but its rows are the app's menus, and
        /// their ⌘ shortcuts still find them.
        static BAR: RefCell<Vec<Menu>> = const { RefCell::new(Vec::new()) };
        /// The context or pop-up menu open now, for `coffee menu` to list and pick from.
        static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
        /// How `cx.pop_up_menu` placed the menu that is open, for `coffee menu` to say.
        static PLACED: RefCell<String> = const { RefCell::new(String::new()) };
        /// What each row of the menu on screen runs, by slot, so a `UIAction` or a `UIAlertAction`
        /// can call back into the app. Taken out while it runs, like the menu bar's slots.
        static ROWS: RefCell<Vec<Option<Row>>> = const { RefCell::new(Vec::new()) };
        /// The `UIMenu` the open menu was built into: what the context interaction's action provider
        /// hands UIKit when a long press opens one.
        static SHOWN_MENU: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        /// Which opening of a menu `SHOWN_MENU` was built for, so the `present` that follows a press
        /// knows the menu is already in UIKit's hands and leaves it where it is.
        static SHOWN_GEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        /// The number given to the next menu opened: every opening is its own, so a build can tell
        /// the menu it built from one the app opened since.
        static NEXT_GEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        /// The action sheet presented over the window for an anchored pop-up, NIL when none is up.
        static SHEET: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// Where a row of the menu on screen is in that menu: the row itself (with its id) is taken out
    /// of the open menu when it runs, exactly as `coffee menu N` takes it.
    struct Row {
        path: Vec<usize>,
    }

    /// `UIMenuOptionsDisplayInline`: a row that draws its children in its own place, which is how a
    /// separator and a section header are made.
    const UI_MENU_INLINE: usize = 1;
    /// `UIMenuElementAttributesDisabled`: `UIMenuOptions` has no disabled bit, so a submenu the app
    /// disabled is disabled row by row instead.
    const UI_ACTION_DISABLED: usize = 1;
    /// How far the walk back up the presenting controllers goes before it gives up.
    const MAX_WALK: usize = 16;
    /// How long a sheet waits for the controller it goes over to be free, and how many times: 25 tries
    /// of 25 ms is longer than UIKit takes to slide a sheet out.
    const RETRY: f64 = 0.025;
    const RETRIES: usize = 25;

    /// A context or pop-up menu that is open: the app's rows, what to tell the app when it ends, and
    /// the control it hangs from (None for a context menu, which hangs from the touch).
    struct Open {
        menu: Menu,
        closed: Option<Closed>,
        anchor: Option<Rect>,
        /// Which opening of a menu this is; `SHOWN_GEN` says whether it is already on screen.
        serial: u64,
    }

    /// What a pop-up's place says for `coffee menu`: where over its control a `UIMenu` would hang.
    pub(crate) fn note_for(pop_up: bool) -> &'static str {
        if pop_up { ", over its control" } else { ", over its anchor" }
    }

    /// Where a menu a control pops up starts, x from the control's left edge: UIKit hangs it from the
    /// control's own edge, so there is no inset to make.
    pub(crate) fn anchor_offset() -> f32 {
        0.0
    }

    /// Opens `menu` in `window`, as `cx.context_menu` and `cx.pop_up_menu` ask: its rows are kept open,
    /// with `Menu::action` items bound to the view whose handler asked, so the inspector can list and
    /// pick exactly what is on screen. It is also *shown*: the rows become a `UIMenu` that a long
    /// press's context interaction hands to UIKit, or an anchored pop-up's action sheet hanging off the
    /// control that popped it up. In a window that isn't on screen, or a headless run, it stays open for
    /// `coffee menu` alone.
    ///
    /// The rows are built once the handler that opened the menu has returned: a row's `checked`,
    /// `enabled` and `.title(..)` closures read the app, and the app is mid-update right here.
    pub(crate) fn show(cx: &mut Cx, window: usize, mut menu: Menu, placement: Placement) {
        if let Some((_, view)) = cx.dispatching {
            bind(&mut menu, view, cx);
        }
        let closed = menu.closed.take();
        close_open(false);
        PLACED.with_borrow_mut(|n| *n = placement.note);
        let serial = NEXT_GEN.with(|g| {
            let next = g.get().wrapping_add(1);
            g.set(next);
            next
        });
        OPEN.with_borrow_mut(|o| *o = Some(Open { menu, closed, anchor: placement.anchor, serial }));
        crate::sys::dispatch_main_after(0.0, move || {
            crate::task::with_cx(move |cx| present(cx, window));
        });
    }

    /// Builds the menu an app's `cx.context_menu(..)` just opened and keeps it for UIKit to show, now,
    /// off the `view` the press landed on. A long press's context interaction asks its delegate for the
    /// menu before the turn is over, and the app may not run then, which is why `show` defers the build
    /// to the next turn. Returns the `UIMenu` UIKit shows, or nil when nothing is open, when what is
    /// open hangs off a control (a pop-up is a sheet, and presents itself on the next turn), or when
    /// the app is a headless run.
    pub(crate) fn build_context_menu_now(view: crate::sys::objc::Id) -> crate::sys::objc::Id {
        if crate::platform::headless() {
            return crate::sys::objc::NIL;
        }
        let serial = OPEN.with_borrow(|o| o.as_ref().filter(|o| o.anchor.is_none()).map(|o| o.serial));
        let Some(serial) = serial else { return crate::sys::objc::NIL };
        let Some(window) = crate::platform::state(view).map(|s| s.index) else { return crate::sys::objc::NIL };
        if crate::task::with_cx_now(|cx| present(cx, window)).is_none() {
            return crate::sys::objc::NIL;
        }
        if SHOWN_GEN.with(|g| g.get()) == serial { shown_menu() } else { crate::sys::objc::NIL }
    }

    /// Builds the open menu's rows for UIKit and shows them: a context menu's `UIMenu` for the long
    /// press's interaction, an anchored pop-up's action sheet over its control. Nothing is shown when
    /// the window isn't on screen, or when the app is a headless run.
    fn present(cx: &mut Cx, window: usize) {
        if OPEN.with_borrow(|o| o.is_none()) {
            return;
        }
        if crate::platform::headless() || !cx.windows.get(window).is_some_and(|w| w.platform.is_visible()) {
            return;
        }
        let Some(open) = OPEN.with_borrow_mut(Option::take) else { return };
        let serial = open.serial;
        if SHOWN_GEN.with(|g| g.get()) == serial {
            OPEN.with_borrow_mut(|o| {
                if o.is_none() {
                    *o = Some(open);
                }
            });
            return;
        }
        let title = open.menu.title.clone();
        ROWS.with_borrow_mut(Vec::clear);
        let (anchor, actions, sheet) = match open.anchor {
            Some(anchor) => (Some(anchor), Vec::new(), sheet_rows(cx, &open.menu)),
            None => {
                let mut prefix = Vec::new();
                (None, menu_actions(cx, &open.menu, &mut prefix), Vec::new())
            }
        };
        if OPEN.with_borrow(Option::is_some) {
            return;
        }
        OPEN.with_borrow_mut(|o| {
            if o.is_none() {
                *o = Some(open);
            }
        });
        if let Some(anchor) = anchor {
            present_sheet(window, &title, Some(anchor), sheet);
        } else if !actions.is_empty() {
            keep_showable(ui_menu(&title, &actions, 0));
            SHOWN_GEN.with(|g| g.set(serial));
        }
    }

    /// Clears the open menu state and dismisses any presented sheet or kept `UIMenu`, returning its
    /// `on_close` callback so the caller can run a picked row before notifying `on_close`.
    fn clear_open() -> Option<Closed> {
        let open = OPEN.with_borrow_mut(Option::take);
        PLACED.with_borrow_mut(String::clear);
        ROWS.with_borrow_mut(Vec::clear);
        clear_showable();
        dismiss_sheet();
        WAITING.with_borrow_mut(|w| for waiting in w.drain(..) {
            release_alert(waiting.alert);
        });
        open.and_then(|o| o.closed)
    }

    /// Ends the open menu if there is one: as Escape or a click elsewhere does, its `on_close` hears
    /// whether a row was picked. A menu on screen is dismissed with it.
    fn close_open(picked: bool) {
        if let Some(closed) = clear_open() {
            ended(Some(closed), picked);
        }
    }

    /// The `UIMenu` a long press shows: what the context interaction's action provider hands UIKit.
    pub(crate) fn shown_menu() -> crate::sys::objc::Id {
        SHOWN_MENU.with(|m| m.get() as crate::sys::objc::Id)
    }

    /// The context menu ended without a row of ours running: the app's `on_close` hears that nothing
    /// was picked, as it does when a Mac's menu is dismissed.
    pub(crate) fn dismissed() {
        close_open(false);
    }

    /// Whether a row of the open menu is on screen: the context interaction's menu, or a sheet that is
    /// still presented. A sheet the user cancelled is off screen while its rows are still the app's,
    /// since a dismissal is not something UIKit tells this module about.
    pub(crate) fn is_shown() -> bool {
        if SHOWN_MENU.with(|m| m.get()) != 0 {
            return true;
        }
        let sheet = SHEET.with(|s| s.get());
        if sheet == 0 {
            return false;
        }
        // SAFETY: the alert controller `present_sheet` kept alive, on the main thread: UIKit gives a
        // presented controller its presenter, and takes it back when it has gone.
        let presenter: crate::sys::objc::Id = unsafe { send(sheet as crate::sys::objc::Id, sel!("presentingViewController"), ()) };
        let presented = presenter != crate::sys::objc::NIL;
        if !presented {
            dismiss_sheet();
        }
        presented
    }

    /// Runs the row in `slot`, from the `UIAction` or `UIAlertAction` UIKit handed back to us: the
    /// same row `coffee menu N` would run, taken out of the open menu so it may rebuild the menus
    /// while it runs.
    fn run_slot(slot: usize) {
        let path = ROWS.with_borrow(|rows| rows.get(slot).and_then(|r| r.as_ref().map(|r| r.path.clone())));
        let Some(path) = path else { return };
        let taken = OPEN.with_borrow_mut(|o| o.as_mut().and_then(|o| take_entry(&mut o.menu, &path)));
        let closed = clear_open();
        match taken {
            Some((Action::Handler(run), id)) => crate::task::with_cx(move |cx| run(cx, &id)),
            Some((Action::Selector(sel), _)) => {
                crate::task::with_cx(move |_| {
                    let _ = run_selector(sel);
                });
            }
            _ => {}
        }
        ended(closed, true);
    }

    /// The one block every `UIAction` this module makes reports through: its identifier names the
    /// slot the row runs from.
    fn row_handler() -> &'static crate::sys::block::Callback {
        static HANDLER: std::sync::OnceLock<crate::sys::block::Callback> = std::sync::OnceLock::new();
        HANDLER.get_or_init(|| {
            crate::sys::block::Callback::new(|action: crate::sys::objc::Id| {
                // SAFETY: the UIAction UIKit hands the block, on the main thread.
                let ident = unsafe { crate::sys::string_from(send(action, sel!("identifier"), ())) };
                if let Some(slot) = ident.strip_prefix("coffee.menu.").and_then(|n| n.parse::<usize>().ok()) {
                    run_slot(slot);
                }
            })
        })
    }

    /// Registers `row` and hands back its slot, or None for a row that runs nothing of ours.
    fn slot_for(row: Option<Row>) -> Option<usize> {
        row.and_then(|row| {
            ROWS.with_borrow_mut(|rows| {
                rows.push(Some(row));
                Some(rows.len() - 1)
            })
        })
    }

    /// A row that runs something of ours, at `path` in the menu: the app's handler, or one of the
    /// system's editing actions.
    fn row_at(entry: &Entry, path: &[usize]) -> Option<Row> {
        let runs = matches!(entry, Entry::Item { action: Action::Handler(_) | Action::Selector(_), .. } | Entry::Submenu { .. });
        runs.then(|| Row { path: path.to_vec() })
    }

    /// The `UIAction`s of a menu's rows, in order, with headers and separators as the inline menus
    /// UIKit draws them with. Submenus become menus of their own; a view row has no UIKit form, so it
    /// shows disabled (and `coffee menu` still lists it).
    fn menu_actions(cx: &mut Cx, menu: &Menu, prefix: &mut Vec<usize>) -> Vec<crate::sys::objc::Id> {
        let mut out = Vec::new();
        for (i, entry) in menu.entries.iter().enumerate() {
            prefix.push(i);
            match entry {
                Entry::Separator => out.push(inline_menu("", &[])),
                Entry::Header(title) => out.push(inline_menu(title, &[ui_action(title, None, Mark::Off, false, false, None)])),
                Entry::Services => {}
                Entry::View { title, .. } => out.push(ui_action(title, None, Mark::Off, false, false, None)),
                Entry::Submenu { menu: sub, checked, enabled, look } => {
                    let read = Probes { checked: checked.clone(), enabled: enabled.clone(), title: look.title.clone(), visible: look.visible.clone() }.read(cx);
                    if read.visible != Some(false) {
                        let title = read.title.unwrap_or_else(|| sub.title.clone());
                        let children = menu_actions(cx, sub, prefix);
                        let menu = ui_menu(&title, &children, 0);
                        if read.enabled == Some(false) {
                            disable_rows(menu);
                        }
                        out.push(menu);
                    }
                }
                Entry::Item { title, action, checked, enabled, look, .. } => {
                    let read = Probes { checked: checked.clone(), enabled: enabled.clone(), title: look.title.clone(), visible: look.visible.clone() }.read(cx);
                    if read.visible != Some(false) {
                        let title = read.title.unwrap_or_else(|| title.to_string());
                        let slot = if matches!(action, Action::ForView(_)) { None } else { slot_for(row_at(entry, prefix)) };
                        let icon = match &look.icon {
                            Some(Icon::Symbol(name)) => Some(name.as_str()),
                            _ => None,
                        };
                        out.push(ui_action(&title, icon, read.checked.unwrap_or(Mark::Off), read.enabled.unwrap_or(true), false, slot));
                    }
                }
            }
            prefix.pop();
        }
        out
    }

    /// One row of the action sheet an anchored pop-up shows.
    struct SheetRow {
        title: String,
        slot: Option<usize>,
    }

    /// An anchored pop-up's rows: the top level ones a sheet can draw. A submenu, a header and a
    /// separator have no sheet form, so the sheet's rows are the menu's own — and `coffee menu`
    /// still lists every row the app built.
    fn sheet_rows(cx: &mut Cx, menu: &Menu) -> Vec<SheetRow> {
        let mut out = Vec::new();
        for (i, entry) in menu.entries.iter().enumerate() {
            let Entry::Item { title, action, checked, enabled, look, .. } = entry else { continue };
            let read = Probes { checked: checked.clone(), enabled: enabled.clone(), title: look.title.clone(), visible: look.visible.clone() }.read(cx);
            if read.visible == Some(false) {
                continue;
            }
            let title = read.title.unwrap_or_else(|| title.to_string());
            let slot = if read.enabled != Some(false) && !matches!(action, Action::ForView(_)) { slot_for(row_at(entry, &[i])) } else { None };
            out.push(SheetRow { title, slot });
        }
        out
    }

    /// A `UIAction`: the row's title, its symbol, its mark, and the slot it runs from.
    fn ui_action(title: &str, symbol: Option<&str>, mark: Mark, enabled: bool, destructive: bool, slot: Option<usize>) -> crate::sys::objc::Id {
        use crate::sys::objc::{send, Id, NIL};
        let ident = slot.map_or_else(String::new, |s| format!("coffee.menu.{s}"));
        // SAFETY: UIKit class methods with the documented types, on the main thread. UIAction copies
        // the handler block, so the literal may go at once.
        unsafe {
            let image: Id = match symbol {
                Some(name) => send(class!("UIImage").0, sel!("systemImageNamed:"), (crate::sys::nsstring(name),)),
                None => NIL,
            };
            let block = slot.map(|_| row_handler().block());
            let handler = block.as_ref().map_or(NIL as *const c_void, |b| b.as_ptr());
            let action: Id = send(
                class!("UIAction").0,
                sel!("actionWithTitle:image:identifier:handler:"),
                (crate::sys::nsstring(title), image, if ident.is_empty() { NIL } else { crate::sys::nsstring(&ident) }, handler),
            );
            match mark {
                Mark::Off => {}
                Mark::On => {
                    let _: () = send(action, sel!("setState:"), (1isize,));
                }
                Mark::Mixed => {
                    let _: () = send(action, sel!("setState:"), (2isize,));
                }
            }
            let mut attributes = 0usize;
            if !enabled {
                attributes |= 1;
            }
            if destructive {
                attributes |= 2;
            }
            if attributes != 0 {
                let _: () = send(action, sel!("setAttributes:"), (attributes,));
            }
            action
        }
    }

    /// A `UIMenu` over `children`: `UIMenuOptionsDisplayInline` for a row that draws its children in
    /// place of itself (a separator, a header).
    fn ui_menu(title: &str, children: &[crate::sys::objc::Id], options: usize) -> crate::sys::objc::Id {
        use crate::sys::objc::{send, Id, NIL};
        // SAFETY: a UIKit class method with the documented types, on the main thread.
        unsafe {
            let array: Id = send(class!("NSArray").0, sel!("arrayWithObjects:count:"), (children.as_ptr(), children.len()));
            send(class!("UIMenu").0, sel!("menuWithTitle:image:identifier:options:children:"), (crate::sys::nsstring(title), NIL, NIL, options, array))
        }
    }

    /// A header's or separator's row, drawn in place of itself: a `UIMenu` with no rows is UIKit's
    /// separator.
    fn inline_menu(title: &str, children: &[crate::sys::objc::Id]) -> crate::sys::objc::Id {
        ui_menu(title, children, UI_MENU_INLINE)
    }

    /// Disables every row in `element`, and in the menus those rows hold: what a submenu the app
    /// disabled says, since a `UIMenu` itself has no attribute to say it.
    fn disable_rows(element: crate::sys::objc::Id) {
        use crate::sys::objc::{send, Id, NIL};
        // SAFETY: the `UIMenu`s and `UIAction`s this module made above, on the main thread.
        unsafe {
            let children: Id = send(element, sel!("children"), ());
            let count: usize = if children == NIL { 0 } else { send(children, sel!("count"), ()) };
            for i in 0..count {
                let child: Id = send(children, sel!("objectAtIndex:"), (i,));
                if child == NIL {
                    continue;
                }
                if send::<_, bool>(child, sel!("isKindOfClass:"), (class!("UIMenu").0,)) {
                    disable_rows(child);
                } else {
                    let attributes: usize = send(child, sel!("attributes"), ());
                    let _: () = send(child, sel!("setAttributes:"), (attributes | UI_ACTION_DISABLED,));
                }
            }
        }
    }

    /// Keeps the menu UIKit is about to be handed alive past the pool it was built in.
    fn keep_showable(menu: crate::sys::objc::Id) {
        // SAFETY: a UIMenu made just above, on the main thread; the one it replaces is ours to free.
        unsafe {
            let _: crate::sys::objc::Id = send(menu, sel!("retain"), ());
            let old = SHOWN_MENU.with(|m| m.replace(menu as usize));
            if old != 0 {
                let _: () = send(old as crate::sys::objc::Id, sel!("release"), ());
            }
        }
    }

    /// Lets go of any kept `UIMenu` once the open menu ends, so nothing here points at a menu UIKit
    /// may have let go of.
    fn clear_showable() {
        let old = SHOWN_MENU.with(|m| m.replace(0));
        SHOWN_GEN.with(|g| g.set(0));
        if old != 0 {
            // SAFETY: the UIMenu `keep_showable` retained, released once the menu has ended.
            unsafe {
                let _: () = send(old as crate::sys::objc::Id, sel!("release"), ());
            }
        }
    }

    /// Presents the anchored pop-up's rows as an action sheet hung off the control that popped it up,
    /// so iPad has a rectangle to point at and iPhone slides it up from the bottom. A sheet asked for
    /// while UIKit is still taking the last one down waits a moment for it, rather than being
    /// presented on a controller that can't present.
    fn present_sheet(window: usize, title: &str, anchor: Option<Rect>, rows: Vec<SheetRow>) {
        use crate::sys::objc::{send, Id, NIL};
        dismiss_sheet();
        // SAFETY: UIKit class and instance messages with the documented types, on the main thread;
        // the alert controller keeps the actions, which copy their handler blocks.
        let alert: Id = unsafe {
            let alert: Id = send(class!("UIAlertController").0, sel!("alertControllerWithTitle:message:preferredStyle:"), (if title.is_empty() { NIL } else { crate::sys::nsstring(title) }, NIL, 0isize));
            for row in rows {
                let callback = row.slot.map(|slot| crate::sys::block::Callback::new(move |_: Id| run_slot(slot)));
                let block = callback.as_ref().map(crate::sys::block::Callback::block);
                let handler = block.as_ref().map_or(NIL as *const c_void, |b| b.as_ptr());
                let action: Id = send(
                    class!("UIAlertAction").0,
                    sel!("actionWithTitle:style:handler:"),
                    (crate::sys::nsstring(&row.title), 0isize, handler),
                );
                if row.slot.is_none() {
                    let _: () = send(action, sel!("setEnabled:"), (false,));
                }
                let _: () = send(alert, sel!("addAction:"), (action,));
            }
            let cancel_cb = crate::sys::block::Callback::new(|_: Id| dismissed());
            let cancel_block = cancel_cb.block();
            let cancel: Id = send(
                class!("UIAlertAction").0,
                sel!("actionWithTitle:style:handler:"),
                (crate::sys::nsstring("Cancel"), 1isize, cancel_block.as_ptr()),
            );
            let _: () = send(alert, sel!("addAction:"), (cancel,));
            send(alert, sel!("retain"), ())
        };
        let serial = OPEN.with_borrow(|o| o.as_ref().map(|o| o.serial)).unwrap_or(0);
        if show_sheet(alert, window, anchor) {
            SHEET.with(|s| s.set(alert as usize));
        } else {
            WAITING.with_borrow_mut(|w| w.push(Waiting { serial, alert, window, anchor, tries: 0 }));
            schedule_sheets();
        }
    }

    thread_local! {
        /// The action sheet an anchored pop-up asked for while UIKit was still busy with the last one,
        /// with the menu it belongs to by its serial.
        static WAITING: RefCell<Vec<Waiting>> = const { RefCell::new(Vec::new()) };
        /// Whether a retry is already on its way for `WAITING`.
        static SCHEDULED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// An action sheet made for a pop-up, waiting for the controller it is presented over to be free.
    struct Waiting {
        /// The opening of the menu it was built for: a menu opened since has its own rows, and this
        /// sheet's slots would run the wrong ones.
        serial: u64,
        /// The alert, held from `present_sheet` until it is shown or let go.
        alert: crate::sys::objc::Id,
        window: usize,
        anchor: Option<Rect>,
        tries: usize,
    }

    /// Presents `alert` over `window`'s own controller, pointing at `anchor` on an iPad. False when
    /// UIKit isn't ready: the controller is in the middle of a presentation or a dismissal, or there
    /// is no view in a window to point at yet.
    fn show_sheet(alert: crate::sys::objc::Id, window: usize, anchor: Option<Rect>) -> bool {
        use crate::sys::objc::{send, Id, NIL};
        let presenter = sheet_presenter(window);
        if !is_stable_presenter(presenter) {
            return false;
        }
        // SAFETY: instance messages on a live alert and the controller it goes over, on the main
        // thread; the alert keeps its actions.
        unsafe {
            let popover: Id = send(alert, sel!("popoverPresentationController"), ());
            if popover != NIL && let Some(rect) = anchor {
                let view: Id = send(presenter, sel!("view"), ());
                if !attached(view) {
                    return false;
                }
                let _: () = send(popover, sel!("setSourceView:"), (view,));
                let _: () = send(popover, sel!("setSourceRect:"), (finite_rect(rect),));
            }
            let _: () = send(presenter, sel!("presentViewController:animated:completion:"), (alert, true, NIL as *const c_void));
        }
        true
    }

    /// Asks for one retry of the sheets waiting for a presenter, unless one is already on its way.
    fn schedule_sheets() {
        if SCHEDULED.with(|s| s.replace(true)) {
            return;
        }
        crate::sys::dispatch_main_after(RETRY, retry_sheets);
    }

    /// Shows the sheets waiting for a presenter, oldest first: each goes up as soon as UIKit is ready,
    /// is dropped when the menu it was built for has ended, and is let go when it has waited longer
    /// than a dismissal takes, so nothing is presented where UIKit would refuse it.
    fn retry_sheets() {
        SCHEDULED.with(|s| s.set(false));
        loop {
            let Some(mut waiting) = WAITING.with_borrow_mut(|w| if w.is_empty() { None } else { Some(w.remove(0)) }) else { return };
            let current = OPEN.with_borrow(|o| o.as_ref().is_some_and(|o| o.serial == waiting.serial));
            if !current {
                release_alert(waiting.alert);
                continue;
            }
            if show_sheet(waiting.alert, waiting.window, waiting.anchor) {
                SHEET.with(|s| s.set(waiting.alert as usize));
                continue;
            }
            waiting.tries += 1;
            if waiting.tries < RETRIES {
                WAITING.with_borrow_mut(|w| w.push(waiting));
                schedule_sheets();
            } else {
                release_alert(waiting.alert);
            }
            return;
        }
    }

    /// Lets go of an alert made for a pop-up sheet that will never be shown.
    fn release_alert(alert: crate::sys::objc::Id) {
        // SAFETY: the reference `present_sheet` took on the alert it made, on the main thread.
        unsafe {
            let _: () = send(alert, sel!("release"), ());
        }
    }

    /// The controller the action sheet goes over: the window's own, walked back past anything UIKit is
    /// still taking down and past any alert that isn't the window's own controller. A button's handler
    /// runs before its alert is dismissed, and this module's own sheet is dismissed with no animation,
    /// so both leave a controller presenting something that is on its way out.
    fn sheet_presenter(window: usize) -> crate::sys::objc::Id {
        use crate::sys::objc::{send, NIL};
        let mut here = crate::platform::presenter(window);
        // SAFETY: getters on live controllers, on the main thread.
        unsafe {
            for _ in 0..MAX_WALK {
                if here == NIL {
                    break;
                }
                let alert = send::<_, bool>(here, sel!("isKindOfClass:"), (class!("UIAlertController").0,));
                let busy = send::<_, bool>(here, sel!("isBeingDismissed"), ()) || send::<_, bool>(here, sel!("isBeingPresented"), ());
                if !alert && !busy {
                    break;
                }
                let up: crate::sys::objc::Id = send(here, sel!("presentingViewController"), ());
                if up == NIL {
                    return NIL;
                }
                here = up;
            }
            if here == NIL { NIL } else { here }
        }
    }

    /// Dismisses the action sheet at `addr` with no animation, so it doesn't slide out over the window
    /// for 350 ms and take the next touch with it, and lets go of the reference `present_sheet` kept.
    fn dismiss_sheet_at(addr: usize) {
        use crate::sys::objc::{send, Id, NIL};
        // SAFETY: the alert controller `present_sheet` presented and kept alive, on the main thread;
        // UIKit hands a dismissal to the controller that presented it.
        unsafe {
            let sheet = addr as Id;
            let presenting: Id = send(sheet, sel!("presentingViewController"), ());
            if presenting != NIL {
                let _: () = send(presenting, sel!("dismissViewControllerAnimated:completion:"), (false, NIL as *const c_void));
            }
            let _: () = send(sheet, sel!("release"), ());
        }
    }

    /// Dismisses the action sheet an anchored pop-up left on screen, if one is up.
    fn dismiss_sheet() {
        let sheet = SHEET.with(|s| s.replace(0));
        if sheet != 0 {
            dismiss_sheet_at(sheet);
        }
    }

    /// Dismisses a menu that is open but not shown. False if none is open.
    pub(crate) fn dismiss_unshown() -> bool {
        let open = OPEN.with_borrow(|o| o.is_some());
        if open {
            close_open(false);
        }
        open
    }

    /// Keeps the menus as the app's menu bar: their shortcuts and rows are what `perform_shortcut`,
    /// `coffee menubar` and `coffee menu` read.
    pub(crate) fn install(mut menus: Vec<Menu>) {
        DYNAMIC.with_borrow_mut(Vec::clear);
        GENERATION.with(|g| g.set(g.get().wrapping_add(1)));
        close_open(false);
        drop_repeated_standard_rows(&mut menus);
        BAR.with_borrow_mut(|b| *b = menus);
    }

    /// Runs the menu bar item whose shortcut is `chord`, as pressing it would. False if none has it,
    /// or if its row is one of AppKit's own actions, which iOS has no responder chain for: those keys
    /// go on to the app.
    pub(crate) fn perform_shortcut(chord: &str, _window: Id, cx: Option<&mut Cx>) -> bool {
        match cx {
            Some(cx) => shortcut(chord, cx),
            None => crate::task::with_cx_now(|cx| shortcut(chord, cx)).unwrap_or(false),
        }
    }

    fn shortcut(chord: &str, cx: &mut Cx) -> bool {
        let (key, mask) = key_equivalent(chord);
        if key.is_empty() {
            return false;
        }
        let bare = mask & CMD == 0;
        let mask = mask & 0xffff_0000;
        let found = BAR.with_borrow(|bar| {
            let mut path = Vec::new();
            bar.iter().enumerate().find_map(|(i, menu)| {
                path.clear();
                path.push(i);
                find(menu, &key, mask, &mut path)
            })
        });
        let Some(path) = found else { return false };
        if !enabled_at(cx, &path) {
            return !bare;
        }
        if let Some(sel) = BAR.with_borrow(|bar| selector_at(bar, &path).map(Sel::named)) {
            return run_selector(sel) || !bare;
        }
        let Some((f, id)) = take_at(&path) else { return !bare };
        let generation = GENERATION.with(|g| g.get());
        f(cx, &id);
        if GENERATION.with(|g| g.get()) == generation {
            put_back(&path, f);
        }
        true
    }

    /// Runs one of AppKit's actions on the focused Coffee text input, the one responder chain iOS has
    /// for Cut, Copy, Paste, Select All, Undo and Redo. False if nothing has the keyboard.
    fn run_selector(sel: Sel) -> bool {
        const EDIT: [&str; 8] = ["undo:", "redo:", "cut:", "copy:", "paste:", "pasteAsPlainText:", "delete:", "selectAll:"];
        let name = crate::sys::textinput::sel_name(sel);
        if !EDIT.contains(&name) {
            return false;
        }
        let Some(view) = crate::platform::textinput::focused_view() else { return false };
        crate::platform::textinput::edit_menu(view, name);
        true
    }

    /// The path to the row of `menu` whose shortcut is `key` with `mask`, deepest first, as indices
    /// into each menu's entries.
    fn find(menu: &Menu, key: &str, mask: usize, path: &mut Vec<usize>) -> Option<Vec<usize>> {
        for (i, entry) in menu.entries.iter().enumerate() {
            match entry {
                Entry::Item { chord, .. } => {
                    let (k, m) = key_equivalent(chord);
                    if !k.is_empty() && k == key && m & 0xffff_0000 == mask {
                        path.push(i);
                        return Some(path.clone());
                    }
                }
                Entry::Submenu { menu, .. } => {
                    path.push(i);
                    if let Some(found) = find(menu, key, mask, path) {
                        return Some(found);
                    }
                    path.pop();
                }
                _ => {}
            }
        }
        None
    }

    /// Whether the row at `path` of the menu bar says it is enabled.
    fn enabled_at(cx: &mut Cx, path: &[usize]) -> bool {
        let probes = BAR.with_borrow(|bar| probes_at(bar, path));
        probes.and_then(|p| p.enabled.map(|f| f(cx))).unwrap_or(true)
    }

    fn probes_in(mut menu: &Menu, path: &[usize]) -> Option<Probes> {
        let (&last, parents) = path.split_last()?;
        for &i in parents {
            match menu.entries.get(i)? {
                Entry::Submenu { menu: sub, .. } => menu = sub,
                _ => return None,
            }
        }
        match menu.entries.get(last)? {
            Entry::Item { checked, enabled, look, .. } => {
                Some(Probes { checked: checked.clone(), enabled: enabled.clone(), title: look.title.clone(), visible: look.visible.clone() })
            }
            Entry::Submenu { checked, enabled, look, .. } => {
                Some(Probes { checked: checked.clone(), enabled: enabled.clone(), title: look.title.clone(), visible: look.visible.clone() })
            }
            _ => None,
        }
    }

    fn probes_at(bar: &[Menu], path: &[usize]) -> Option<Probes> {
        let (&first, rest) = path.split_first()?;
        probes_in(bar.get(first)?, rest)
    }

    /// The handler of the row at `path`, taken out so it can rebuild the menus while it runs.
    fn take_at(path: &[usize]) -> Option<(MenuFn, String)> {
        BAR.with_borrow_mut(|bar| {
            let mut menu = bar.get_mut(*path.first()?)?;
            for &i in &path[1..path.len() - 1] {
                match menu.entries.get_mut(i)? {
                    Entry::Submenu { menu: sub, .. } => menu = sub,
                    _ => return None,
                }
            }
            match menu.entries.get_mut(*path.last()?)? {
                Entry::Item { action: Action::Handler(run), look, .. } => {
                    let id = look.id.clone().unwrap_or_default();
                    let taken = std::mem::replace(run, Box::new(|_, _| {}));
                    Some((taken, id))
                }
                _ => None,
            }
        })
    }

    /// Puts a row's handler back after it ran, when the menus it belonged to are still the app's.
    fn put_back(path: &[usize], f: MenuFn) {
        BAR.with_borrow_mut(|bar| {
            let Some(first) = path.first() else { return };
            let Some(mut menu) = bar.get_mut(*first) else { return };
            for &i in &path[1..path.len().saturating_sub(1)] {
                match menu.entries.get_mut(i) {
                    Some(Entry::Submenu { menu: sub, .. }) => menu = sub,
                    _ => return,
                }
            }
            if let Some(Entry::Item { action, .. }) = path.last().and_then(|&last| menu.entries.get_mut(last))
                && matches!(action, Action::Handler(_))
            {
                *action = Action::Handler(f);
            }
        });
    }

    /// Whether the menu bar's row for `chord` is one of the Edit menu's standard actions (Undo,
    /// Redo, Cut, Copy, Paste, Paste and Match Style, Delete, Select All), which stand aside for the
    /// app's `on_key` with no text field focused.
    pub(crate) fn is_edit_shortcut(chord: &str) -> bool {
        const EDIT: [&str; 8] = ["undo:", "redo:", "cut:", "copy:", "paste:", "pasteAsPlainText:", "selectAll:", "delete:"];
        let (key, mask) = key_equivalent(chord);
        if key.is_empty() {
            return false;
        }
        let mask = mask & 0xffff_0000;
        BAR.with_borrow(|bar| {
            let mut path = Vec::new();
            let found = bar.iter().enumerate().find_map(|(i, menu)| {
                path.clear();
                path.push(i);
                find(menu, &key, mask, &mut path)
            });
            let Some(path) = found else { return false };
            let selector = selector_at(bar, &path);
            selector.is_some_and(|s| EDIT.contains(&s))
        })
    }

    /// The action name of a row of the menu bar, when it is one of AppKit's own (`.standard(..)`).
    fn selector_at(bar: &[Menu], path: &[usize]) -> Option<&'static str> {
        let mut menu = bar.get(*path.first()?)?;
        for &i in &path[1..path.len() - 1] {
            match menu.entries.get(i)? {
                Entry::Submenu { menu: sub, .. } => menu = sub,
                _ => return None,
            }
        }
        match menu.entries.get(*path.last()?)? {
            Entry::Item { action: Action::Selector(sel), .. } => Some(crate::sys::textinput::sel_name(*sel)),
            _ => None,
        }
    }

    /// One row of a menu, read for printing: its closures are read separately, since reading them
    /// runs the app's.
    struct Line {
        title: String,
        chord: String,
        probes: Probes,
        separator: bool,
        header: bool,
        alternate: bool,
        indent: u8,
        icon: Option<String>,
        template: bool,
        submenu: bool,
        id: String,
    }

    fn line_of(entry: &Entry) -> Option<Line> {
        let (title, chord, probes, look, submenu) = match entry {
            Entry::Separator => return Some(Line { title: String::new(), chord: String::new(), probes: Probes::default(), separator: true, header: false, alternate: false, indent: 0, icon: None, template: false, submenu: false, id: String::new() }),
            Entry::Header(title) => {
                return Some(Line { title: title.clone(), chord: String::new(), probes: Probes::default(), separator: false, header: true, alternate: false, indent: 0, icon: None, template: false, submenu: false, id: String::new() })
            }
            Entry::Services => {
                return Some(Line { title: "Services".into(), chord: String::new(), probes: Probes::default(), separator: false, header: false, alternate: false, indent: 0, icon: None, template: false, submenu: true, id: String::new() })
            }
            Entry::View { title, view } => {
                let _ = view.0;
                return Some(Line { title: title.clone(), chord: String::new(), probes: Probes::default(), separator: false, header: false, alternate: false, indent: 0, icon: None, template: false, submenu: false, id: String::new() })
            }
            Entry::Item { title, chord, checked, enabled, look, .. } => (
                title.to_string(),
                chord.to_string(),
                Probes { checked: checked.clone(), enabled: enabled.clone(), title: look.title.clone(), visible: look.visible.clone() },
                look,
                false,
            ),
            Entry::Submenu { menu, checked, enabled, look } => (
                menu.title.clone(),
                String::new(),
                Probes { checked: checked.clone(), enabled: enabled.clone(), title: look.title.clone(), visible: look.visible.clone() },
                look,
                true,
            ),
        };
        let chord = if chord.is_empty() {
            String::new()
        } else {
            let (key, mask) = key_equivalent(&chord);
            chord_of(&key, mask)
        };
        Some(Line {
            title,
            chord,
            probes,
            separator: false,
            header: false,
            alternate: look.alternate,
            indent: look.indent,
            icon: look.icon.as_ref().map(|i| match i {
                Icon::Symbol(name) => format!("symbol {name}"),
                Icon::File(path) => format!("file {path}"),
                Icon::Pixels(p) => format!("pixels {}×{}", p.width(), p.height()),
            }),
            template: look.template,
            submenu,
            id: look.id.clone().unwrap_or_default(),
        })
    }

    /// One row as `coffee menubar` and `coffee menu` print it, with what the app says as it opens.
    fn describe(line: &Line, cx: &mut Cx) -> Option<String> {
        if line.separator {
            return Some("───".into());
        }
        let read = line.probes.read(cx);
        let hidden = read.visible == Some(false);
        let enabled = read.enabled.unwrap_or(true);
        let mut out = read.title.unwrap_or_else(|| line.title.clone());
        match read.checked {
            Some(Mark::On) => out += "  ✓",
            Some(Mark::Mixed) => out += "  –",
            _ => {}
        }
        if !line.chord.is_empty() {
            out += &format!("  [{}]", line.chord);
        }
        if line.submenu {
            out += "  ›";
        }
        let mut notes: Vec<String> = Vec::new();
        if !enabled {
            notes.push("disabled".into());
        }
        if hidden {
            notes.push("hidden".into());
        }
        if line.alternate {
            notes.push("alternate, with ⌥".into());
        }
        if line.header {
            notes.push("section header".into());
        }
        if let Some(icon) = &line.icon {
            notes.push(if line.template { format!("icon, template ({icon})") } else { format!("icon ({icon})") });
        }
        if line.indent > 0 {
            notes.push(format!("indent {}", line.indent));
        }
        for note in notes {
            out += &format!("  ({note})");
        }
        if !line.id.is_empty() {
            out += &format!("  #{}", line.id);
        }
        Some(out)
    }

    /// The rows of `lines`, one line each, as the app has them now.
    fn describe_lines(lines: &[Line], cx: &mut Cx) -> String {
        let mut out = String::new();
        for (i, line) in lines.iter().enumerate() {
            if let Some(printed) = describe(line, cx) {
                out += &format!("{i}  {printed}\n");
            }
        }
        out
    }

    /// The titles of the rows of the menu at `path` of the bar: the bar's own menus' titles for an
    /// empty path, else the rows of the menu the path reached.
    fn child_titles(bar: &[Menu], path: &[usize]) -> Vec<String> {
        let rows = |entries: &[Entry]| -> Vec<String> {
            entries
                .iter()
                .map(|e| match e {
                    Entry::Item { title, .. } => title.to_string(),
                    Entry::View { title, .. } => title.clone(),
                    Entry::Header(title) => title.clone(),
                    Entry::Submenu { menu, .. } => menu.title.clone(),
                    Entry::Services => "Services".into(),
                    Entry::Separator => String::new(),
                })
                .collect()
        };
        match menu_at(bar, path) {
            None => bar.iter().map(|m| m.title.clone()).collect(),
            Some(menu) => rows(&menu.entries),
        }
    }

    /// `path` reached down the bar's menus, one index per level.
    fn menu_at<'a>(bar: &'a [Menu], path: &[usize]) -> Option<&'a Menu> {
        let (first, rest) = path.split_first()?;
        let mut menu = bar.get(*first)?;
        for &i in rest {
            match menu.entries.get(i)? {
                Entry::Submenu { menu: sub, .. } => menu = sub,
                _ => return None,
            }
        }
        Some(menu)
    }

    /// `coffee menubar [PATH]`: the installed menus' titles, or the rows of the one at PATH ("Edit" or
    /// "File > Open Recent"), with what the app says about each as it would show opened. A trailing
    /// number picks that row, as clicking it would.
    pub(crate) fn inspect_menubar(path: &str, cx: &mut Cx) -> String {
        let (path, pick) = match path.rsplit_once(' ') {
            Some((menu, n)) if n.parse::<isize>().is_ok() => (menu, n.parse::<isize>().ok()),
            _ if path.parse::<isize>().is_ok() => ("", path.parse::<isize>().ok()),
            _ => (path, None),
        };
        let mut at: Vec<usize> = Vec::new();
        for title in path.split('>').map(str::trim).filter(|t| !t.is_empty()) {
            let found = BAR.with_borrow(|bar| child_titles(bar, &at).iter().position(|n| n == title));
            let Some(i) = found else {
                return format!("error: no menu `{title}` in `{path}`\n");
            };
            at.push(i);
        }
        if at.is_empty() {
            let mut out = String::new();
            BAR.with_borrow(|bar| {
                for (i, menu) in bar.iter().enumerate() {
                    out += &format!("{i}  {}\n", menu.title);
                }
            });
            return out;
        }
        if let Some(i) = pick {
            let count = BAR.with_borrow(|bar| menu_at(bar, &at).map_or(0, |m| m.entries.len()));
            if !(0..count as isize).contains(&i) {
                return format!("error: the menu has {count} items\n");
            }
            let mut path = at.clone();
            path.push(i as usize);
            if !enabled_at(cx, &path) {
                return "error: that item is disabled\n".into();
            }
            return match take_at(&path) {
                Some((f, id)) => {
                    let generation = GENERATION.with(|g| g.get());
                    f(cx, &id);
                    if GENERATION.with(|g| g.get()) == generation {
                        put_back(&path, f);
                    }
                    "ok\n".into()
                }
                None => "error: that row is one of the system's actions, which iOS has no responder chain for; give it a `.item(..)` handler\n".into(),
            };
        }
        let lines = BAR.with_borrow(|bar| {
            menu_at(bar, &at).map(|menu| menu.entries.iter().filter_map(line_of).collect::<Vec<Line>>())
        });
        let Some(lines) = lines else { return "error: no such menu\n".into() };
        let mut out = describe_lines(&lines, cx);
        if out.is_empty() {
            out = "(no rows)\n".into();
        }
        out
    }

    /// `coffee menu [N | close]`: lists the open context or pop-up menu, picks item N and closes it,
    /// or closes it. `N>M` picks item M of item N's submenu.
    pub(crate) fn inspect_menu(pick: Option<&[usize]>, close: bool, cx: &mut Cx) -> String {
        if OPEN.with_borrow(|o| o.is_none()) {
            return "no context menu is open\n".into();
        }
        if close {
            close_open(false);
            return "ok\n".into();
        }
        let Some(path) = pick else {
            let mut out = PLACED.with_borrow(Clone::clone);
            let lines = OPEN.with_borrow(|o| o.as_ref().map(|o| o.menu.entries.iter().filter_map(line_of).collect::<Vec<Line>>()));
            out += &describe_lines(&lines.unwrap_or_default(), cx);
            out += if is_shown() {
                "(on screen: `coffee menu N` runs a row and closes it)\n"
            } else {
                "(not on screen: `coffee menu N` runs a row as a shown one would)\n"
            };
            return out;
        };
        let mut here: Vec<usize> = Vec::new();
        for (depth, &i) in path.iter().enumerate() {
            let count = OPEN.with_borrow(|o| o.as_ref().map(|o| entry_count(&o.menu, &here))).unwrap_or(0);
            if i >= count {
                return format!("error: the menu has {count} items\n");
            }
            here.push(i);
            if !open_enabled(cx, &here) {
                return "error: that item is disabled\n".into();
            }
            if depth + 1 == path.len() {
                let taken = OPEN.with_borrow_mut(|o| o.as_mut().and_then(|o| take_entry(&mut o.menu, &here)));
                return match taken {
                    Some((Action::Handler(run), id)) => {
                        let closed = clear_open();
                        run(cx, &id);
                        ended(closed, true);
                        "ok\n".into()
                    }
                    Some((Action::Selector(sel), _)) if run_selector(sel) => {
                        close_open(true);
                        "ok\n".into()
                    }
                    Some((Action::Selector(sel), _)) => format!(
                        "error: `{}` is one of the system's actions, which iOS has no responder chain for; give the row an `.item(..)` handler\n",
                        crate::sys::textinput::sel_name(sel)
                    ),
                    _ => "error: that row runs nothing of the app's\n".into(),
                };
            }
            if !OPEN.with_borrow(|o| o.as_ref().is_some_and(|o| has_submenu(&o.menu, &here))) {
                return format!("error: item {i} has no submenu\n");
            }
        }
        "error: usage: menu N or menu N>M (item M of item N's submenu)\n".into()
    }

    /// How many rows the menu at `path` has.
    fn entry_count(menu: &Menu, path: &[usize]) -> usize {
        let mut at = menu;
        for &i in path {
            match at.entries.get(i) {
                Some(Entry::Submenu { menu: sub, .. }) => at = sub,
                _ => return 0,
            }
        }
        at.entries.len()
    }

    /// Whether the row at `path` of `menu` is a submenu.
    fn has_submenu(mut menu: &Menu, path: &[usize]) -> bool {
        let Some((&last, parents)) = path.split_last() else { return false };
        for &i in parents {
            match menu.entries.get(i) {
                Some(Entry::Submenu { menu: sub, .. }) => menu = sub,
                _ => return false,
            }
        }
        matches!(menu.entries.get(last), Some(Entry::Submenu { .. }))
    }

    /// Whether the row at `path` of the open menu says it is enabled.
    fn open_enabled(cx: &mut Cx, path: &[usize]) -> bool {
        let probes = OPEN.with_borrow(|o| o.as_ref().and_then(|o| probes_in(&o.menu, path)));
        probes.and_then(|p| p.enabled.map(|f| f(cx))).unwrap_or(true)
    }

    /// Takes the action and id of the row at `path` out of `menu`, so it can run while the menu is
    /// out of the open state.
    fn take_entry(menu: &mut Menu, path: &[usize]) -> Option<(Action, String)> {
        let (last, rest) = path.split_last()?;
        let mut at = menu;
        for &i in rest {
            match at.entries.get_mut(i) {
                Some(Entry::Submenu { menu: sub, .. }) => at = sub,
                _ => return None,
            }
        }
        match at.entries.get_mut(*last)? {
            Entry::Item { action, look, .. } => {
                let id = look.id.clone().unwrap_or_default();
                Some((std::mem::replace(action, Action::Selector(sel!("self"))), id))
            }
            _ => None,
        }
    }

    /// `coffee menu in N [> M …]`: lists the rows of the submenu of item N of the open menu, as
    /// `coffee menu` lists the menu itself.
    pub(crate) fn inspect_menu_in(path: &str, cx: &mut Cx) -> String {
        if OPEN.with_borrow(|o| o.is_none()) {
            return "no context menu is open\n".into();
        }
        let mut at: Vec<usize> = Vec::new();
        for step in path.split('>').map(str::trim).filter(|s| !s.is_empty()) {
            let Ok(n) = step.parse::<usize>() else { return format!("error: `{step}` is not an item number; usage: menu in N [> M ...]\n") };
            let count = OPEN.with_borrow(|o| o.as_ref().map(|o| entry_count(&o.menu, &at))).unwrap_or(0);
            if n >= count {
                return format!("error: the menu has {count} items\n");
            }
            at.push(n);
            if !OPEN.with_borrow(|o| o.as_ref().is_some_and(|o| has_submenu(&o.menu, &at))) {
                return format!("error: item {n} has no submenu\n");
            }
        }
        let lines = OPEN.with_borrow(|o| {
            let mut menu = &o.as_ref()?.menu;
            for &i in &at {
                match menu.entries.get(i) {
                    Some(Entry::Submenu { menu: sub, .. }) => menu = sub,
                    _ => return None,
                }
            }
            Some(menu.entries.iter().filter_map(line_of).collect::<Vec<Line>>())
        });
        match lines {
            Some(lines) => describe_lines(&lines, cx),
            None => "error: no such submenu\n".into(),
        }
    }

    /// `coffee menu open N`: iOS menus open without tracking, so there are no keys to send: a submenu's
    /// rows are read with `coffee menu in N` and picked with `coffee menu N>M`.
    pub(crate) fn inspect_menu_open(n: usize) -> String {
        if OPEN.with_borrow(|o| o.is_none()) {
            return "no context menu is open\n".into();
        }
        let count = OPEN.with_borrow(|o| o.as_ref().map(|o| o.menu.entries.len())).unwrap_or(0);
        if n >= count {
            return format!("error: the menu has {count} items\n");
        }
        if is_shown() { "ok: it is open on screen; `coffee menu in N` lists a submenu's rows\n".into() } else { "ok: it is open; `coffee menu in N` lists a submenu's rows\n".into() }
    }

    /// `coffee menu click N X Y`: a row drawn by a view of the app's, which iOS menus have none of.
    pub(crate) fn inspect_menu_click(_path: &str, _x: f64, _y: f64) -> String {
        "error: iOS menus draw no rows of the app's, so there is no view to click; pick the row with `coffee menu N`\n".into()
    }
}

#[cfg(target_os = "ios")]
pub(crate) use uikit::*;
