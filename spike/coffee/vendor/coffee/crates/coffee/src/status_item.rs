//! Native macOS menu bar extra (`NSStatusItem`), either opening a native `NSMenu` on click or
//! hosting a Coffee `View` inside a borderless, non-activating `NSPanel` that is placed, dismissed
//! and kept looking active the way the system's own menu bar extras are. There is no `NSPopover`,
//! so there is no arrow and no HUD chrome.
//!
//! The panel's content view is a plain container holding, back to front, a menu-material
//! `NSVisualEffectView` (or `NSGlassEffectView`) and the Coffee view, both filling it. The effect view
//! is a sibling behind the Coffee view, never its parent, so every mouse, scroll and key event goes
//! straight to the Coffee view and AppKit's vibrancy never reaches into its Metal layer. The
//! container rounds and masks both to the menu's 16pt continuous corner.
//!
//! When running headless (`cx.is_headless()`), no `NSStatusItem` is ever installed onto the
//! system menu bar; the title, tooltip, and hosted popover `View` still live in-process so tests
//! and screenshot harnesses can inspect, interact with, and render the exact popover UI safely.

#[cfg(target_os = "macos")]
mod appkit {
use crate::app::{Cx, Entity, View, Window, WindowId};
use crate::menu::Menu;
use crate::popover::PopoverBehavior;
use crate::sys::block::{Callback, ReturningBlock};
use crate::sys::objc::{self, send, send_super, Class, ClassBuilder, Id, Sel, Strong, NIL};
use crate::sys::{nsstring, CGPoint, CGRect, CGSize};
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::OnceLock;

mod icon;
mod inspect;
mod system;
pub(crate) use inspect::{inspect, window_note};
pub(crate) use system::{content_sized, has_sessions, is_system_menu};

/// `NSVariableStatusItemLength` (`-1.0`) — lets AppKit size the status item tightly to its icon
/// and tabular label.
const NS_VARIABLE_STATUS_ITEM_LENGTH: f64 = -1.0;
/// `NSSquareStatusItemLength` (`-2.0`) — sizes the status item as a square, as wide as the menu
/// bar is tall.
const NS_SQUARE_STATUS_ITEM_LENGTH: f64 = -2.0;

/// `NSCellImagePosition`: `NSNoImage = 0`, `NSImageOnly = 1`, `NSImageLeft = 2`.
pub const NS_NO_IMAGE: isize = 0;
pub const NS_IMAGE_ONLY: isize = 1;
pub const NS_IMAGE_LEFT: isize = 2;

/// `NSEventMaskLeftMouseDown` (`1 << 1`).
const LEFT_MOUSE_DOWN_MASK: usize = 1 << 1;
/// Left, right and other mouse-down masks (`1 << 1`, `1 << 3`, `1 << 25`).
const GLOBAL_DISMISS_MASK: usize = (1 << 1) | (1 << 3) | (1 << 25);
/// Left, right, other mouse-down and key-down for the local monitor.
const LOCAL_MONITOR_MASK: usize = GLOBAL_DISMISS_MASK | (1 << 10);

/// `NSEventType` raw values the local monitor reads.
const EVENT_LEFT_MOUSE_DOWN: isize = 1;
const EVENT_RIGHT_MOUSE_DOWN: isize = 3;
const EVENT_KEY_DOWN: isize = 10;
const EVENT_OTHER_MOUSE_DOWN: isize = 25;

/// Key codes: Escape, and the left and right arrows that walk to the neighboring status item.
const KEY_ESCAPE: u16 = 53;
const KEY_LEFT: u16 = 123;
const KEY_RIGHT: u16 = 124;

/// `NSWindowStyleMaskNonactivatingPanel | NSWindowStyleMaskFullSizeContentView`, on a borderless
/// (`0`) panel.
const PANEL_STYLE_MASK: usize = (1 << 7) | (1 << 15);
/// `NSPopUpMenuWindowLevel`.
const PANEL_LEVEL: isize = 101;
/// `transient | ignoresCycle | fullScreenAuxiliary`.
const PANEL_COLLECTION_BEHAVIOR: usize = (1 << 3) | (1 << 6) | (1 << 8);
/// `NSBackingStoreBuffered`.
const BACKING_BUFFERED: usize = 2;
/// Width and height autoresize: `NSViewWidthSizable | NSViewHeightSizable`.
const AUTORESIZE_FILL: usize = 18;
/// `NSVisualEffectMaterialMenu`, `behindWindow` blending, `active` state.
const MATERIAL_MENU: isize = 5;
const BLENDING_BEHIND_WINDOW: isize = 0;
const STATE_ACTIVE: isize = 1;

/// The menu's continuous corner radius, in points.
const PANEL_CORNER_RADIUS: f64 = 16.0;
/// How close to a screen's edge the panel may come.
const SCREEN_MARGIN: f64 = 6.0;
/// The gap between the menu bar button and the top of the panel.
const PANEL_GAP: f64 = 4.0;
/// Seconds the panel takes to fade out when dismissed.
const FADE_SECS: f64 = 0.15;

/// Debounce window (seconds) so clicking the status bar button to dismiss a transient panel
/// does not immediately re-open it if mouse events race.
const REOPEN_GUARD_SECS: f64 = 0.18;

/// Configuration for a macOS menu bar extra and the panel it opens on click, or the native menu it
/// opens on click.
#[derive(Clone, Debug, PartialEq)]
pub struct StatusItem {
    title: String,
    tooltip: String,
    icon_png: Option<Vec<u8>>,
    icon_symbol: Option<(String, String)>,
    symbol_value: Option<f32>,
    /// Point size, and weight as an index of the nine symbol weights.
    symbol_size: Option<(f32, usize)>,
    icon_size: (f32, f32),
    template: bool,
    behavior: PopoverBehavior,
    size: (f32, f32),
    length: f64,
    own_chords: Vec<String>,
    autosave_name: String,
    system_menu: bool,
}

impl Default for StatusItem {
    fn default() -> Self {
        Self::new()
    }
}

impl StatusItem {
    /// A new menu bar item: variable length, 16×16 pt icon, transient 308×480 panel.
    pub fn new() -> StatusItem {
        StatusItem {
            title: String::new(),
            tooltip: String::new(),
            icon_png: None,
            icon_symbol: None,
            symbol_value: None,
            symbol_size: None,
            icon_size: (16.0, 16.0),
            template: true,
            behavior: PopoverBehavior::Transient,
            size: (308.0, 480.0),
            length: NS_VARIABLE_STATUS_ITEM_LENGTH,
            own_chords: Vec::new(),
            autosave_name: String::new(),
            system_menu: false,
        }
    }

    /// Compact text drawn beside the icon in the menu bar (e.g. `"12:30"`).
    pub fn title(mut self, title: impl Into<String>) -> StatusItem {
        self.title = title.into();
        self
    }

    /// Hover tooltip shown over the menu bar button.
    pub fn tooltip(mut self, tooltip: impl Into<String>) -> StatusItem {
        self.tooltip = tooltip.into();
        self
    }

    /// PNG bytes for the menu bar icon (rendered at `icon_size`, template-tinted by default).
    pub fn icon_png(mut self, bytes: impl Into<Vec<u8>>) -> StatusItem {
        self.icon_png = Some(bytes.into());
        self.icon_symbol = None;
        self
    }

    /// Shows the SF Symbol `name` as a template icon, with `label` as its accessibility description.
    pub fn symbol(mut self, name: &str, label: &str) -> StatusItem {
        self.icon_symbol = Some((name.to_string(), label.to_string()));
        self.icon_png = None;
        self
    }

    /// How much of a variable symbol is filled in, 0 to 1: the waves of `"speaker.wave.3.fill"`.
    pub fn symbol_value(mut self, value: f32) -> StatusItem {
        assert!(!value.is_nan(), "StatusItem::symbol_value(NaN) needs a number from 0 to 1");
        self.symbol_value = Some(value.clamp(0.0, 1.0));
        self
    }

    /// The symbol's point size and its weight, 100 to 900 (the menu bar's own size and weight unsaid).
    pub fn symbol_size(mut self, points: impl crate::node::Points, weight: impl crate::node::Points) -> StatusItem {
        let points = points.points();
        assert!(points.is_finite() && points > 0.0, "StatusItem::symbol_size({points}, ..) needs a size above zero, in points");
        self.symbol_size = Some((points, ((weight.points() / 100.0).round().clamp(1.0, 9.0) as usize) - 1));
        self
    }

    /// Point size of the menu bar icon (default `16×16pt`).
    pub fn icon_size(mut self, w: f32, h: f32) -> StatusItem {
        self.icon_size = (w, h);
        self
    }

    /// Whether macOS tints the icon as a monochrome template image for light/dark menu bars.
    pub fn template(mut self, template: bool) -> StatusItem {
        self.template = template;
        self
    }

    /// What dismisses the panel (`Transient` by default): `Transient` any click outside it,
    /// `SemiTransient` a click in one of this app's windows, `ApplicationDefined` nothing but
    /// Escape and an explicit close.
    pub fn behavior(mut self, behavior: PopoverBehavior) -> StatusItem {
        self.behavior = behavior;
        self
    }

    /// A chord (`"cmd-o"`) the panel's views take for themselves instead of the app's menu bar row
    /// bound to it, as a menu's own shortcuts do. Keys without ⌘ (Return, Escape, the arrows) are
    /// always the panel's.
    pub fn own_key(mut self, chord: &str) -> StatusItem {
        self.own_chords.push(chord.to_string());
        self
    }

    /// Initial layout bounds for the panel's Coffee view (`308×480` by default). A root that
    /// uses `.self_start()` sizes the popover tightly to its laid-out content and follows changes.
    pub fn size(mut self, w: impl crate::node::Points, h: impl crate::node::Points) -> StatusItem {
        self.size = (w.points(), h.points());
        self
    }

    /// Sizes the item as a square, as wide as the menu bar is tall.
    pub fn square(mut self) -> StatusItem {
        self.length = NS_SQUARE_STATUS_ITEM_LENGTH;
        self
    }

    /// Sizes the item `points` wide, whatever its icon and title need (variable length unsaid).
    pub fn width(mut self, points: impl crate::node::Points) -> StatusItem {
        self.length = item_width(points.points());
        self
    }

    /// The name macOS remembers the item's place in the menu bar by, across launches: a fixed name of
    /// the app's own, a different one for each of its items.
    pub fn autosave_name(mut self, name: &str) -> StatusItem {
        self.autosave_name = autosaved(name);
        self
    }

    /// Makes the panel look, sit and close as the system's own do: on the menus' glass, right under the
    /// menu bar, as big as its `.self_start()` root until that must scroll. Its view is made once, by the
    /// first opening, and keeps its state while the panel is closed. Its symbol, and a native menu's item's
    /// too, dims on the displays not in use and turns into the next one `cx.set_status_item` gives it.
    pub fn system_menu(mut self) -> StatusItem {
        self.system_menu = true;
        self
    }
}

/// Identifies an installed status item managed on [`Cx`]. `Copy` and harmless once removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StatusItemId(u32);

/// Owning RAII handle for a [`StatusItemId`]. Dropping it removes the native `NSStatusItem` from
/// `NSStatusBar.systemStatusBar` if [`Cx::remove_status_item`] or app quit has not done so yet.
#[derive(Debug)]
pub struct StatusItemHandle(StatusItemId);

impl StatusItemHandle {
    /// Hands `id` to the handle, which removes the item when dropped.
    pub fn new(id: StatusItemId) -> Self {
        Self(id)
    }

    /// The status item this handle removes when dropped.
    pub fn id(&self) -> StatusItemId {
        self.0
    }
}

impl Drop for StatusItemHandle {
    fn drop(&mut self) {
        remove_dropped(self.0);
    }
}

/// A button made by [`Cx::status_item_icon`], released when dropped.
#[doc(hidden)]
pub struct StatusItemButton(Strong);

impl StatusItemButton {
    /// Its NSButton, live for as long as this is held.
    pub fn id(&self) -> *mut c_void {
        self.0.id()
    }
}

/// The length of an item `.width(points)` fixes.
fn item_width(points: f32) -> f64 {
    assert!(points.is_finite() && points > 0.0, "StatusItem::width({points}) needs a width above zero, in points\n  help: leave it out for an item as wide as its icon and title");
    points as f64
}

/// `name`, which must say something: AppKit takes an empty one as no name.
fn autosaved(name: &str) -> String {
    assert!(!name.is_empty(), "StatusItem::autosave_name(\"\") needs a name, such as \"MyApp.Main\"\n  help: leave it out to let macOS number the item");
    name.to_string()
}

type MakeViewFn = Box<dyn Fn(&mut Cx, StatusItemId, &StatusItem) -> WindowId>;

/// What `cx.on_status_item_popover` runs, given whether the panel opened.
type PopoverFn = Rc<dyn Fn(&mut Cx, bool)>;

struct State {
    spec: StatusItem,
    /// Builds the panel's Coffee window; `None` for a menu-form item.
    make_view: Option<MakeViewFn>,
    /// The native menu of a menu-form item, kept in-process in headless runs too so tests can
    /// inspect it.
    menu: Option<StatusMenu>,
    /// Present only in live non-headless runs; `None` in headless runs so the user's own
    /// macOS menu bar is never touched.
    ns: Option<StatusNs>,
    open: Option<OpenPopover>,
    last_closed_at: f64,
    on_popover: Vec<PopoverFn>,
    /// The window and panel every opening of a `.system_menu()` item shares, from the first on.
    kept: Option<system::Kept>,
}

struct StatusMenu {
    ns_menu: Strong,
}

struct StatusNs {
    item: Strong,
    target: Strong,
}

struct OpenPopover {
    window: WindowId,
    /// The item's as this opening began: a new spec changes the next one's.
    behavior: PopoverBehavior,
    ns: Option<PanelNs>,
    sized: Option<(f32, f32)>,
    /// Which opening this is, so a fade-out finishing late never closes a newer one.
    generation: u64,
    /// The panel is fading out; its events and observers are already gone.
    closing: bool,
    /// `on_popover` has heard that it opened, and not yet that it closed.
    told: bool,
}

impl OpenPopover {
    /// An opening of an item of `spec` in `window`, not shown yet.
    fn new(window: WindowId, spec: &StatusItem) -> OpenPopover {
        OpenPopover { window, behavior: spec.behavior, ns: None, sized: None, generation: next_generation(), closing: false, told: false }
    }
}

struct PanelNs {
    panel: Strong,
    /// The Coffee view, taken out of its own hidden window for as long as the panel is up.
    view: Strong,
    local_monitor: Option<Strong>,
    global_monitor: Option<Strong>,
    shown: bool,
}

thread_local! {
    static STATUS_ITEMS: RefCell<Vec<Option<State>>> = const { RefCell::new(Vec::new()) };
    static GENERATION: Cell<u64> = const { Cell::new(0) };
}

/// `NSCellImagePosition` for a status item button given whether it carries an icon and/or title.
fn image_position_for(has_icon: bool, has_title: bool) -> isize {
    match (has_icon, has_title) {
        (true, true) => NS_IMAGE_LEFT,
        (true, false) => NS_IMAGE_ONLY,
        (false, _) => NS_NO_IMAGE,
    }
}

/// Next integral content size to apply to the popover, or `None` if unchanged or empty.
fn next_size(root: Option<(f32, f32)>, given: Option<(f32, f32)>) -> Option<(f32, f32)> {
    let (w, h) = root.filter(|r| r.0 > 0.0 && r.1 > 0.0)?;
    let snapped = (w.ceil(), h.ceil());
    match given {
        Some(prev) if (prev.0 - snapped.0).abs() < 0.5 && (prev.1 - snapped.1).abs() < 0.5 => None,
        _ => Some(snapped),
    }
}

/// The size the popover window's root laid out at, in logical points.
fn root_size(cx: &Cx, window: WindowId) -> Option<(f32, f32)> {
    let root = cx.windows.get(window.0 as usize)?.root;
    let tree = cx.slots.get(root as usize)?.tree.as_ref()?;
    let rect = tree.rects.get(tree.root as usize)?;
    Some((rect.w, rect.h))
}

impl Cx {
    /// Installs a macOS menu bar extra (`NSStatusItem`) whose click toggles a menu-style panel
    /// hosting the Coffee view returned by `make_view`.
    ///
    /// In headless runs (`self.is_headless()`), no `NSStatusItem` is added to the system menu
    /// bar; all state and popover rendering stay in-process for `Driver` tests and screenshots.
    pub fn status_item<V: View>(
        &mut self,
        spec: StatusItem,
        make_view: impl Fn(&mut Cx, StatusItemId) -> Entity<V> + 'static,
    ) -> StatusItemId {
        let factory: MakeViewFn = Box::new(move |cx, id, spec| {
            let entity = make_view(cx, id);
            let mut window = Window::new("StatusPopover")
                .size(spec.size.0, spec.size.1)
                .transparent_titlebar()
                .transparent()
                .wide_gamut()
                .own_keys()
                .hidden()
                .activate(false);
            for chord in &spec.own_chords {
                window = window.own_key(chord);
            }
            cx.window(window, entity)
        });

        let id = STATUS_ITEMS.with_borrow_mut(|items| {
            let idx = items.len();
            items.push(Some(State {
                spec: spec.clone(),
                make_view: Some(factory),
                menu: None,
                ns: None,
                open: None,
                last_closed_at: f64::NEG_INFINITY,
                on_popover: Vec::new(),
                kept: None,
            }));
            StatusItemId(idx as u32)
        });

        if !self.is_headless() {
            let ns = create_system_item(id, &spec, None);
            STATUS_ITEMS.with_borrow_mut(|items| {
                if let Some(state) = items.get_mut(id.0 as usize).and_then(Option::as_mut) {
                    state.ns = ns;
                }
            });
        }
        id
    }

    /// Installs a macOS menu bar extra (`NSStatusItem`) whose click opens the native `NSMenu`
    /// built from `menu`, as `NSStatusItem.menu` does. Rows keep their actions, shortcuts,
    /// separators, submenus and checks.
    ///
    /// In headless runs (`self.is_headless()`), no `NSStatusItem` is added to the system menu
    /// bar; the spec and native menu stay in-process for the inspector.
    pub fn status_menu(&mut self, spec: StatusItem, menu: Menu) -> StatusItemId {
        let menu_ns = crate::menu::build_kept(menu);
        let id = STATUS_ITEMS.with_borrow_mut(|items| {
            let idx = items.len();
            items.push(Some(State {
                spec: spec.clone(),
                make_view: None,
                menu: Some(StatusMenu { ns_menu: menu_ns.clone() }),
                ns: None,
                open: None,
                last_closed_at: f64::NEG_INFINITY,
                on_popover: Vec::new(),
                kept: None,
            }));
            StatusItemId(idx as u32)
        });

        if !self.is_headless() {
            let ns = create_system_item(id, &spec, Some(menu_ns.id()));
            STATUS_ITEMS.with_borrow_mut(|items| {
                if let Some(state) = items.get_mut(id.0 as usize).and_then(Option::as_mut) {
                    state.ns = ns;
                }
            });
        }
        id
    }

    /// Replaces the native menu a status item made with `cx.status_menu(..)` opens. Does nothing
    /// for a removed id.
    pub fn set_status_item_menu(&mut self, id: StatusItemId, menu: Menu) {
        let form = STATUS_ITEMS.with_borrow(|items| {
            items.get(id.0 as usize).and_then(Option::as_ref).map(|s| s.menu.is_some())
        });
        let Some(is_menu) = form else {
            return;
        };
        assert!(
            is_menu,
            "cx.set_status_item_menu(..) needs a status item made with `cx.status_menu(..)`; this one opens a panel"
        );
        let ns_menu = crate::menu::build_kept(menu);
        let ns_menu_id = ns_menu.id();
        let Some((_old, item)) = STATUS_ITEMS.with_borrow_mut(|items| {
            let state = items.get_mut(id.0 as usize).and_then(Option::as_mut)?;
            let old = state.menu.replace(StatusMenu { ns_menu });
            Some((old, state.ns.as_ref().map(|ns| ns.item.clone())))
        }) else {
            return;
        };
        if let Some(item) = item {
            // SAFETY: live NSStatusItem retained by `item`, on the main thread.
            unsafe {
                let _: () = send(item.id(), sel!("setMenu:"), (ns_menu_id,));
            }
        }
    }

    /// The NSMenu a menu-form status item opens, its rows brought up to date from the app; null
    /// for a panel item or a removed id, or when building the rows took the menu off its item.
    #[doc(hidden)]
    pub fn status_item_menu(&mut self, id: StatusItemId) -> *mut std::ffi::c_void {
        let menu_of = || STATUS_ITEMS.with_borrow(|items| Some(items.get(id.0 as usize)?.as_ref()?.menu.as_ref()?.ns_menu.clone()));
        let Some(menu) = menu_of() else { return NIL };
        // SAFETY: an NSMenu built for this status item by menu.rs and retained by `menu`, on the main thread.
        unsafe {
            crate::menu::refill(menu.id(), self);
            if menu_of().is_none_or(|m| m.id() != menu.id()) {
                return NIL;
            }
            crate::menu::refresh_all(menu.id(), self);
        }
        menu.id()
    }

    /// Makes `id` the item `spec` describes: its icon, title, tooltip and width at once, and the
    /// panel's size, keys and behavior from its next opening. Does nothing for the same spec again
    /// or a removed id.
    pub fn set_status_item(&mut self, id: StatusItemId, spec: StatusItem) {
        let changed = STATUS_ITEMS.with_borrow_mut(|items| {
            let state = items.get_mut(id.0 as usize).and_then(Option::as_mut).filter(|s| s.spec != spec)?;
            assert!(
                state.spec.system_menu == spec.system_menu,
                "cx.set_status_item(..) can't change whether an item is a .system_menu()\n  help: give the new spec what the item was made with, or remove the item and make another"
            );
            state.spec = spec.clone();
            state.ns.as_ref().map(|ns| ns.item.clone())
        });
        if let Some(item) = changed {
            // SAFETY: live NSStatusItem retained by `item`, on the main thread.
            unsafe { dress(item.id(), &spec) }
        }
    }

    /// Updates the compact text shown next to the status item's icon. No-op if unchanged.
    pub fn set_status_item_title(&mut self, id: StatusItemId, title: impl Into<String>) {
        let title = title.into();
        let update = STATUS_ITEMS.with_borrow_mut(|items| {
            let state = items.get_mut(id.0 as usize).and_then(Option::as_mut)?;
            if state.spec.title == title {
                return None;
            }
            state.spec.title = title.clone();
            let has_icon = state.spec.icon_png.is_some() || state.spec.icon_symbol.is_some();
            let system = state.spec.system_menu.then(|| state.spec.clone());
            state.ns.as_ref().map(|ns| (ns.item.clone(), has_icon, system))
        });
        if let Some((item, has_icon, system)) = update {
            // SAFETY: live NSStatusItem retained by `item`, on the main thread.
            unsafe {
                if let Some(spec) = system {
                    return dress(item.id(), &spec);
                }
                let button: Id = send(item.id(), sel!("button"), ());
                if button != NIL {
                    let pos = image_position_for(has_icon, !title.is_empty());
                    let _: () = send(button, sel!("setImagePosition:"), (pos,));
                    let _: () = send(button, sel!("setTitle:"), (nsstring(&title),));
                }
            }
        }
    }

    /// Updates the hover tooltip of the status item. No-op if unchanged.
    pub fn set_status_item_tooltip(&mut self, id: StatusItemId, tooltip: impl Into<String>) {
        let tooltip = tooltip.into();
        let item = STATUS_ITEMS.with_borrow_mut(|items| {
            let state = items.get_mut(id.0 as usize).and_then(Option::as_mut)?;
            if state.spec.tooltip == tooltip {
                return None;
            }
            state.spec.tooltip = tooltip.clone();
            state.ns.as_ref().map(|ns| ns.item.clone())
        });
        if let Some(item) = item {
            // SAFETY: live NSStatusItem retained by `item`, on the main thread.
            unsafe {
                let button: Id = send(item.id(), sel!("button"), ());
                if button != NIL {
                    let _: () = send(button, sel!("setToolTip:"), (nsstring(&tooltip),));
                }
            }
        }
    }

    /// Current menu bar title for `id`, or `None` if removed.
    pub fn status_item_title(&self, id: StatusItemId) -> Option<String> {
        STATUS_ITEMS.with_borrow(|items| {
            items
                .get(id.0 as usize)
                .and_then(Option::as_ref)
                .map(|s| s.spec.title.clone())
        })
    }

    /// Current menu bar tooltip for `id`, or `None` if removed.
    pub fn status_item_tooltip(&self, id: StatusItemId) -> Option<String> {
        STATUS_ITEMS.with_borrow(|items| {
            items
                .get(id.0 as usize)
                .and_then(Option::as_ref)
                .map(|s| s.spec.tooltip.clone())
        })
    }

    /// True if a live `NSStatusItem` is currently installed on `NSStatusBar.systemStatusBar`.
    /// Always `false` in headless tests.
    pub fn status_item_is_system_installed(&self, id: StatusItemId) -> bool {
        STATUS_ITEMS.with_borrow(|items| {
            items
                .get(id.0 as usize)
                .and_then(Option::as_ref)
                .is_some_and(|s| s.ns.is_some())
        })
    }

    /// The Coffee window currently hosted inside `id`'s open popover, if open.
    pub fn status_item_popover_window(&self, id: StatusItemId) -> Option<WindowId> {
        STATUS_ITEMS.with_borrow(|items| {
            items
                .get(id.0 as usize)
                .and_then(Option::as_ref)
                .and_then(|s| s.open.as_ref())
                .map(|o| o.window)
        })
    }

    /// Opens `id`'s popover (or returns its existing window if already open).
    pub fn open_status_item_popover(&mut self, id: StatusItemId) -> Option<WindowId> {
        if system::is(id) {
            return system::open(self, id);
        }
        let closing = STATUS_ITEMS.with_borrow(|items| {
            items
                .get(id.0 as usize)
                .and_then(Option::as_ref)
                .and_then(|s| s.open.as_ref())
                .is_some_and(|o| o.closing)
        });
        if closing {
            finish_popover(self, id);
        }
        if let Some(existing) = self.status_item_popover_window(id) {
            return Some(existing);
        }
        let (window, _) = make_window(self, id)?;
        let live = STATUS_ITEMS.with_borrow_mut(|items| {
            let state = items.get_mut(id.0 as usize)?.as_mut()?;
            state.open = Some(OpenPopover::new(window, &state.spec));
            Some(state.ns.is_some())
        })?;

        if live {
            crate::sys::run_loop_soon(move || crate::task::on_main(move |cx| show_popover(cx, id)));
        } else {
            tell(id, true);
        }
        Some(window)
    }

    /// The panel `id`'s open view would be shown in, built around that view but never put on
    /// screen: a retained NSPanel, or null with no panel open.
    #[doc(hidden)]
    pub fn status_item_panel(&mut self, id: StatusItemId) -> *mut std::ffi::c_void {
        let Some(window) = self.status_item_popover_window(id) else { return NIL };
        if system::is(id) {
            return system::hidden_panel(self, id, window);
        }
        let Some(view) = self.windows.get(window.0 as usize).map(|w| w.platform.view.clone()) else { return NIL };
        // SAFETY: the live Coffee view of an open window, on the main thread; the caller owns the panel.
        unsafe {
            let _: () = send(view.id(), sel!("removeFromSuperview"), ());
            let panel = build_panel(Some(id), view.id(), (300.0, 200.0), Backing::VisualEffect);
            let _: bool = send(panel.id(), sel!("makeFirstResponder:"), (view.id(),));
            send(panel.id(), sel!("retain"), ())
        }
    }

    /// The button of a live item with `id`'s icon and title, made for no menu bar: `button`, or a new one
    /// 40 by 22. `None` for a removed item.
    #[doc(hidden)]
    pub fn status_item_icon(&mut self, id: StatusItemId, button: Option<StatusItemButton>) -> Option<StatusItemButton> {
        let spec = STATUS_ITEMS.with_borrow(|items| Some(items.get(id.0 as usize)?.as_ref()?.spec.clone()))?;
        // SAFETY: AppKit view construction on the main thread, where `&mut Cx` is; only this makes a
        // `StatusItemButton`, which owns a live NSButton.
        unsafe {
            let button = button.unwrap_or_else(|| {
                let made: Id = send(class!("NSButton").0, sel!("alloc"), ());
                StatusItemButton(Strong::own(send(made, sel!("initWithFrame:"), (CGRect::new(0.0, 0.0, 40.0, 22.0),))))
            });
            dress_icon(NIL, button.0.id(), &spec);
            let _: () = send(button.0.id(), sel!("setTitle:"), (nsstring(&spec.title),));
            Some(button)
        }
    }

    /// Runs `f(&mut T, open, cx)` each time `id`'s panel is shown, with `true`, and each time it starts to
    /// go away, with `false`, until the item is removed or `entity` is released: where the work only an
    /// open panel needs starts and stops.
    pub fn on_status_item_popover<T: 'static>(&mut self, id: StatusItemId, entity: &Entity<T>, f: impl Fn(&mut T, bool, &mut Cx) + 'static) {
        let entity = *entity;
        STATUS_ITEMS.with_borrow_mut(|items| {
            if let Some(state) = items.get_mut(id.0 as usize).and_then(Option::as_mut) {
                state.on_popover.push(Rc::new(move |cx, open| {
                    if entity.is_alive(cx) {
                        entity.update(cx, |t, cx| f(t, open, cx));
                    }
                }));
            }
        });
    }

    /// Closes `id`'s popover if open, releasing its Coffee window. A live panel fades out first.
    pub fn close_status_item_popover(&mut self, id: StatusItemId) {
        if system::is(id) {
            return system::close(self, id);
        }
        let live = STATUS_ITEMS.with_borrow(|items| {
            items
                .get(id.0 as usize)
                .and_then(Option::as_ref)
                .and_then(|s| s.open.as_ref())
                .map(|o| (o.closing, o.ns.as_ref().is_some_and(|ns| ns.shown)))
        });
        match live {
            Some((true, _)) => {}
            Some((false, true)) => begin_dismiss(self, id),
            _ => finish_popover(self, id),
        }
    }

    /// Toggles `id`'s popover open or closed.
    pub fn toggle_status_item_popover(&mut self, id: StatusItemId) {
        let (is_open, recently_closed) = STATUS_ITEMS.with_borrow(|items| {
            let Some(state) = items.get(id.0 as usize).and_then(Option::as_ref) else {
                return (false, true);
            };
            if state.spec.system_menu {
                return (state.open.as_ref().is_some_and(|o| !o.closing), false);
            }
            let recent = state.ns.is_some()
                && (crate::sys::media_time() - state.last_closed_at) < REOPEN_GUARD_SECS;
            (state.open.is_some(), recent)
        });
        if is_open {
            self.close_status_item_popover(id);
        } else if !recently_closed {
            let _ = self.open_status_item_popover(id);
        }
    }

    /// Removes `id` from `NSStatusBar.systemStatusBar`, closing any open popover first.
    pub fn remove_status_item(&mut self, id: StatusItemId) {
        finish_popover(self, id);
        let removed = STATUS_ITEMS.with_borrow_mut(|items| {
            items.get_mut(id.0 as usize).and_then(Option::take)
        });
        let Some(state) = removed else { return };
        if let Some(ns) = state.ns {
            teardown_status_ns(ns);
        }
        if let Some(kept) = state.kept {
            system::forget(self, kept);
        }
    }

}

/// Makes the Coffee window of `id`'s panel by its spec, or `None` for a menu-form or removed item.
fn make_window(cx: &mut Cx, id: StatusItemId) -> Option<(WindowId, StatusItem)> {
    let (factory, spec) = STATUS_ITEMS.with_borrow_mut(|items| {
        let state = items.get_mut(id.0 as usize)?.as_mut()?;
        Some((state.make_view.take()?, state.spec.clone()))
    })?;
    let window = factory(cx, id, &spec);
    let kept = STATUS_ITEMS.with_borrow_mut(|items| {
        items.get_mut(id.0 as usize)?.as_mut()?.make_view = Some(factory);
        Some(())
    });
    if kept.is_none() {
        cx.close_window(window);
        return None;
    }
    Some((window, spec))
}

/// Gives `item` the width, place, icon, title and tooltip `spec` asks for.
unsafe fn dress(item: Id, spec: &StatusItem) {
    // SAFETY: a live NSStatusItem and its button, on the main thread.
    unsafe {
        if !spec.autosave_name.is_empty() {
            let _: () = send(item, sel!("setAutosaveName:"), (nsstring(&spec.autosave_name),));
        }
        let button: Id = send(item, sel!("button"), ());
        let mut length = spec.length;
        if button != NIL {
            let width = dress_icon(item, button, spec);
            if length == NS_VARIABLE_STATUS_ITEM_LENGTH {
                length = width.unwrap_or(length);
            }
        }
        if send::<_, f64>(item, sel!("length"), ()) != length {
            let _: () = send(item, sel!("setLength:"), (length,));
        }
        if button == NIL {
            return;
        }
        let has_icon = spec.icon_png.is_some() || spec.icon_symbol.is_some();
        let pos = image_position_for(has_icon, !spec.title.is_empty());
        let _: () = send(button, sel!("setImagePosition:"), (pos,));
        let font: Id = class!("NSFont")
            .send(sel!("monospacedDigitSystemFontOfSize:weight:"), (12.0f64, 0.0f64));
        if font != NIL {
            let _: () = send(button, sel!("setFont:"), (font,));
        }
        let _: () = send(button, sel!("setTitle:"), (nsstring(&spec.title),));
        let tooltip = if spec.tooltip.is_empty() { NIL } else { nsstring(&spec.tooltip) };
        let _: () = send(button, sel!("setToolTip:"), (tooltip,));
    }
}

/// Gives `item`'s `button` the icon `spec` asks for. Returns its width when a view of its own draws it,
/// which the button doesn't size itself to.
unsafe fn dress_icon(item: Id, button: Id, spec: &StatusItem) -> Option<f64> {
    // SAFETY: a live button on the main thread, and its status item or nil.
    unsafe {
        let icon = icon_image(spec);
        if let (Some(image), Some((_, label)), true) = (&icon, &spec.icon_symbol, spec.system_menu && spec.title.is_empty()) {
            return Some(icon::show(item, button, image.id(), label));
        }
        icon::remove(button);
        let _: () = send(button, sel!("setImage:"), (icon.as_ref().map_or(NIL, |i| i.id()),));
        None
    }
}

/// The icon `spec` asks for: its PNG at `icon_size`, or its symbol. `None` without one, or when
/// the bytes or the symbol's name are no image.
unsafe fn icon_image(spec: &StatusItem) -> Option<Strong> {
    if let Some((name, label)) = &spec.icon_symbol {
        return crate::sys::symbol::template_symbol_image(name, label, spec.symbol_value, spec.symbol_size);
    }
    let png = spec.icon_png.as_ref()?;
    // SAFETY: NSData copies the bytes, and NSImage answers nil for what it can't read; main thread.
    unsafe {
        let data: Id = class!("NSData").send(sel!("dataWithBytes:length:"), (png.as_ptr(), png.len()));
        if data == NIL {
            return None;
        }
        let raw: Id = send(class!("NSImage").0, sel!("alloc"), ());
        let img: Id = send(raw, sel!("initWithData:"), (data,));
        if img == NIL {
            return None;
        }
        let size = CGSize { width: spec.icon_size.0 as f64, height: spec.icon_size.1 as f64 };
        let _: () = send(img, sel!("setSize:"), (size,));
        let _: () = send(img, sel!("setTemplate:"), (spec.template,));
        Some(Strong::own(img))
    }
}

/// Installs the live AppKit `NSStatusItem` onto `NSStatusBar.systemStatusBar`.
fn create_system_item(id: StatusItemId, spec: &StatusItem, menu: Option<Id>) -> Option<StatusNs> {
    // SAFETY: AppKit status-bar calls on the main thread; `item` is retained and owned by
    // `StatusNs`, and `target` is owned by `StatusNs` until removed.
    unsafe {
        let bar: Id = class!("NSStatusBar").send(sel!("systemStatusBar"), ());
        let item: Id = send(bar, sel!("statusItemWithLength:"), (spec.length,));
        if item == NIL {
            return None;
        }
        let item = Strong::retain(item);
        dress(item.id(), spec);
        let target: Id = target_class().alloc_init();
        objc::ivar_set(target, ID_IVAR, id.0 as usize as *mut c_void);
        let target = Strong::own(target);

        let button: Id = send(item.id(), sel!("button"), ());
        if button != NIL && menu.is_none() && !(spec.system_menu && system::attach(item.id(), target.id())) {
            let _: () = send(button, sel!("setTarget:"), (target.id(),));
            let _: () = send(button, sel!("setAction:"), (sel!("togglePopover:"),));
            let _: () = send(button, sel!("sendActionOn:"), (LEFT_MOUSE_DOWN_MASK,));
        }
        if let Some(menu) = menu {
            let _: () = send(item.id(), sel!("setMenu:"), (menu,));
        }

        Some(StatusNs { item, target })
    }
}

/// Tells `on_popover` that `id`'s panel opened or closed, once for each. It runs as an event of its own,
/// so whatever opened or closed the panel is through with its own entity.
fn tell(id: StatusItemId, open: bool) {
    let run = STATUS_ITEMS.with_borrow_mut(|items| {
        let state = items.get_mut(id.0 as usize).and_then(Option::as_mut)?;
        let told = &mut state.open.as_mut()?.told;
        (std::mem::replace(told, open) != open).then(|| state.on_popover.clone())
    });
    for f in run.into_iter().flatten() {
        crate::task::on_main(move |cx| f(cx, open));
    }
}

fn next_generation() -> u64 {
    let next = GENERATION.get() + 1;
    GENERATION.set(next);
    next
}

/// Where the panel goes: its `size` hung `PANEL_GAP` below the bottom of `anchor` (the menu bar
/// button, in screen coordinates), no lower than the top of the screen's visible frame.
///
/// Horizontally it starts at the button's leading edge, or ends at its trailing edge when that
/// would run off the screen, and is kept `SCREEN_MARGIN` inside the screen either way.
fn place_panel(anchor: CGRect, size: (f64, f64), screen: CGRect, visible: CGRect) -> CGRect {
    let (w, h) = size;
    let min_x = screen.origin.x + SCREEN_MARGIN;
    let max_x = (screen.origin.x + screen.size.width - w - SCREEN_MARGIN).max(min_x);
    let leading_fits = anchor.origin.x + w <= screen.origin.x + screen.size.width - SCREEN_MARGIN;
    let x = if leading_fits {
        anchor.origin.x
    } else {
        anchor.origin.x + anchor.size.width - w
    };
    let x = x.clamp(min_x, max_x);
    let top = (visible.origin.y + visible.size.height).min(anchor.origin.y);
    CGRect::new(x, top - PANEL_GAP - h, w, h)
}

/// The panel's frame after its content changed to `size`: the same top edge and, unless the width
/// changed, the same left edge, so growing or collapsing a section opens and closes downward.
fn resized_frame(current: CGRect, size: (f64, f64)) -> CGRect {
    let top = current.origin.y + current.size.height;
    CGRect::new(current.origin.x, top - size.1, size.0, size.1)
}

fn rect_contains(rect: CGRect, point: CGPoint) -> bool {
    point.x >= rect.origin.x
        && point.x <= rect.origin.x + rect.size.width
        && point.y >= rect.origin.y
        && point.y <= rect.origin.y + rect.size.height
}

fn responds(obj: Id, sel: Sel) -> bool {
    // SAFETY: `respondsToSelector:` on a live object or nil.
    obj != NIL && unsafe { send(obj, sel!("respondsToSelector:"), (sel,)) }
}

/// The status bar button's frame in screen coordinates, and its screen's full and visible frames.
unsafe fn button_geometry(button: Id) -> Option<(CGRect, CGRect, CGRect)> {
    // SAFETY: live NSStatusBarButton on the main thread; every message returns plain values.
    unsafe {
        let window: Id = send(button, sel!("window"), ());
        if window == NIL {
            return None;
        }
        let bounds: CGRect = send(button, sel!("bounds"), ());
        let in_window: CGRect = send(button, sel!("convertRect:toView:"), (bounds, NIL));
        let anchor: CGRect = send(window, sel!("convertRectToScreen:"), (in_window,));
        let mut screen: Id = send(window, sel!("screen"), ());
        if screen == NIL {
            screen = class!("NSScreen").send(sel!("mainScreen"), ());
        }
        if screen == NIL {
            return None;
        }
        let frame: CGRect = send(screen, sel!("frame"), ());
        let visible: CGRect = send(screen, sel!("visibleFrame"), ());
        Some((anchor, frame, visible))
    }
}

/// Which material sits behind the Coffee view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backing {
    /// `NSVisualEffectView` in the menu material: what every menu in the system was drawn with
    /// before Liquid Glass.
    VisualEffect,
    /// `NSGlassEffectView`, regular style.
    Glass,
}

/// Whether this system has an `NSGlassEffectView` that takes the corner radius and style the
/// panel needs.
fn glass_available() -> bool {
    let Some(class) = objc::class_named(c"NSGlassEffectView") else {
        return false;
    };
    // SAFETY: class messages to a class that exists.
    unsafe {
        let has = |sel: Sel| -> bool { send(class, sel!("instancesRespondToSelector:"), (sel,)) };
        has(sel!("setCornerRadius:")) && has(sel!("setStyle:")) && has(sel!("setContentView:"))
    }
}

/// The material to use. The menu `NSVisualEffectView` unless `COFFEE_MENUBAR_BACKING=glass` asks for
/// glass and the system has it: `NSGlassEffectView` only offers its regular variant publicly, which
/// is brighter and more opaque than a menu.
fn choose_backing(request: Option<&str>, glass_available: bool) -> Backing {
    match request {
        Some(r) if r.eq_ignore_ascii_case("glass") && glass_available => Backing::Glass,
        _ => Backing::VisualEffect,
    }
}

/// The panel's ivar holding which status item it belongs to, and the flag that says it has
/// acquired the key and main appearance.
const PANEL_ID_IVAR: &std::ffi::CStr = c"coffeePanelStatusItem";
const PANEL_APPEARANCE_IVAR: &std::ffi::CStr = c"coffeeHasAppearance";

fn panel_item(panel: Id) -> Option<StatusItemId> {
    let raw = objc::ivar_get(panel, PANEL_ID_IVAR) as usize;
    raw.checked_sub(1).map(|i| StatusItemId(i as u32))
}

/// Gives the panel the look of a window that is key and main, or lets that go. While it is held,
/// the `resignKeyAppearance` override does nothing, so the panel's vibrancy never dims however
/// many other apps take focus.
unsafe fn set_appearance_active(panel: Id, active: bool) {
    let has = objc::ivar_get(panel, PANEL_APPEARANCE_IVAR) as usize != 0;
    if has == active {
        return;
    }
    objc::ivar_set(panel, PANEL_APPEARANCE_IVAR, usize::from(active) as *mut c_void);
    let names: [&str; 2] = if active {
        ["acquireMainAppearance", "acquireKeyAppearance"]
    } else {
        ["resignKeyAppearance", "resignMainAppearance"]
    };
    for name in names {
        let sel = Sel::named(name);
        if responds(panel, sel) {
            // SAFETY: a no-argument `void` method of the panel.
            unsafe {
                let _: () = send(panel, sel, ());
            }
        }
    }
}

/// Walks to the neighboring status item, as the arrow keys do in a menu bar menu. Returns whether
/// the system took it; a system without the private entry points answers `false`.
unsafe fn navigate_adjacent(item: Id, right: bool) -> bool {
    // SAFETY: each selector is checked with `respondsToSelector:` before it is sent.
    unsafe {
        let direct = Sel::named(if right { "_navigateRight" } else { "_navigateLeft" });
        if responds(item, direct) {
            let took: bool = send(item, direct, ());
            return took;
        }
        let controller_sel = Sel::named("_navigationController");
        if !responds(item, controller_sel) {
            return false;
        }
        let controller: Id = send(item, controller_sel, ());
        let step = Sel::named(if right { "menuKeyNavigateRight" } else { "menuKeyNavigateLeft" });
        if !responds(controller, step) {
            return false;
        }
        let _: () = send(controller, step, ());
        true
    }
}

/// Lights or clears the menu bar button the way a pressed menu extra is lit.
unsafe fn set_button_highlighted(item: Id, on: bool) {
    // SAFETY: live NSStatusItem on the main thread; the private setter is checked first.
    unsafe {
        let setter = Sel::named("setButtonHighlighted:");
        if responds(item, setter) {
            let _: () = send(item, setter, (on,));
        } else {
            let button: Id = send(item, sel!("button"), ());
            if button != NIL {
                let _: () = send(button, sel!("highlight:"), (on,));
            }
        }
    }
}

/// The text editor of AppKit's that has `window`'s keys, if one does.
unsafe fn native_editor(window: Id) -> Option<Id> {
    // SAFETY: a live window and its first responder, on the main thread.
    unsafe {
        let responder: Id = send(window, sel!("firstResponder"), ());
        (responder != NIL && send(responder, sel!("isKindOfClass:"), (class!("NSText").0,))).then_some(responder)
    }
}

/// What something in a panel or a popover would do with a key press.
#[derive(Clone, Copy, Default)]
struct Takes {
    /// Edit text with it: an editor of AppKit's or Coffee's has the keyboard.
    edits: bool,
    /// Handle it: a hosted control has the keyboard, or a view has an `on_key` for it.
    handles: bool,
}

/// What `window`, which shows Coffee window `id` in `view`, does with the key press `chord`.
unsafe fn takes(window: Id, view: Id, id: WindowId, chord: &str) -> Takes {
    // SAFETY: a live window on the main thread.
    let (editor, responder) = unsafe { (native_editor(window), send::<_, Id>(window, sel!("firstResponder"), ())) };
    if editor.is_some() || crate::platform::textinput::is_active(view) {
        return Takes { edits: true, handles: false };
    }
    let hosted = view != NIL && responder != window && !crate::platform::native::holds_keys(view);
    let handles = hosted || crate::task::with_cx_now(|cx| cx.binds_key(id.0 as usize, chord)).unwrap_or(false);
    Takes { edits: false, handles }
}

/// Whether something in the panel keeps the arrow keys for itself: a text editor of AppKit's or
/// Coffee's, a hosted control, or a view with an `on_key` for the arrow.
unsafe fn keeps_arrow(panel: Id, window: WindowId, right: bool) -> bool {
    // SAFETY: live panel on the main thread.
    let takes = unsafe { takes(panel, crate::platform::coffee_view_in(send(panel, sel!("contentView"), ())), window, if right { "right" } else { "left" }) };
    takes.edits || takes.handles
}

/// The status item `panel` belongs to, its Coffee window, and its `NSStatusItem` if one is installed.
fn item_of_panel(panel: Id) -> Option<(StatusItemId, WindowId, Option<Strong>)> {
    let id = panel_item(panel)?;
    STATUS_ITEMS.with(|c| {
        let items = c.try_borrow().ok()?;
        let state = items.get(id.0 as usize)?.as_ref()?;
        Some((id, state.open.as_ref()?.window, state.ns.as_ref().map(|ns| ns.item.clone())))
    })
}

fn panel_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    Class(*CLASS.get_or_init(|| {
        extern "C" fn can_become_key(_: Id, _: Sel) -> bool {
            true
        }
        extern "C" fn can_become_main(_: Id, _: Sel) -> bool {
            false
        }
        extern "C" fn cancel_operation(this: Id, _: Sel, _: Id) {
            if let Some(id) = panel_item(this) {
                crate::task::on_main(move |cx| cx.close_status_item_popover(id));
            }
        }
        extern "C" fn key_down(this: Id, _: Sel, event: Id) {
            // SAFETY: AppKit hands this the live event on the main thread.
            unsafe {
                let code: u16 = send(event, sel!("keyCode"), ());
                if (code == KEY_LEFT || code == KEY_RIGHT) && step_to_neighbor(this, code == KEY_RIGHT) {
                    return;
                }
                send_super::<_, ()>(this, class!("NSPanel"), sel!("keyDown:"), (event,));
            }
        }
        extern "C" fn resign_key_appearance(this: Id, _: Sel) {
            if objc::ivar_get(this, PANEL_APPEARANCE_IVAR) as usize != 0 {
                return;
            }
            // SAFETY: AppKit's own method, reached through the superclass.
            unsafe {
                send_super::<_, ()>(this, class!("NSPanel"), sel!("resignKeyAppearance"), ());
            }
        }

        ClassBuilder::new(c"CoffeeMenuBarPanel", class!("NSPanel"))
            .ivar_ptr(PANEL_ID_IVAR)
            .ivar_ptr(PANEL_APPEARANCE_IVAR)
            .method(sel!("canBecomeKeyWindow"), can_become_key as *const c_void, c"B@:")
            .method(sel!("canBecomeMainWindow"), can_become_main as *const c_void, c"B@:")
            .method(sel!("cancelOperation:"), cancel_operation as *const c_void, c"v@:@")
            .method(sel!("keyDown:"), key_down as *const c_void, c"v@:@")
            .method(sel!("resignKeyAppearance"), resign_key_appearance as *const c_void, c"v@:")
            .register()
            .0 as usize
    }) as Id)
}

/// Left and right walk to the neighboring status item unless something in the panel has the arrow
/// keys. The panel closes first, as a menu does, then the system moves the highlight.
fn step_to_neighbor(panel: Id, right: bool) -> bool {
    let Some((id, window, item)) = item_of_panel(panel) else {
        return false;
    };
    // SAFETY: live panel on the main thread.
    if unsafe { keeps_arrow(panel, window, right) } {
        return false;
    }
    if !system::is(id) {
        crate::task::on_main(move |cx| cx.close_status_item_popover(id));
    } else if item.as_ref().is_none_or(|item| system::session(item.id()).is_none()) {
        crate::task::on_main(move |cx| system::end(cx, id, false));
    }
    // SAFETY: live NSStatusItem; the entry points are checked inside.
    item.is_some_and(|item| unsafe { navigate_adjacent(item.id(), right) })
}

/// Builds the panel's content: a container with the material behind and `view` in front, both
/// filling it, masked to the menu's continuous corner.
unsafe fn build_container(view: Id, size: (f64, f64), backing: Backing) -> Id {
    // SAFETY: AppKit view construction on the main thread; `view` is a live NSView.
    unsafe {
        let rect = CGRect::new(0.0, 0.0, size.0, size.1);
        let curve = nsstring("continuous");
        let container: Id = send(class!("NSView").0, sel!("alloc"), ());
        let container: Id = send(container, sel!("initWithFrame:"), (rect,));
        let _: () = send(container, sel!("setWantsLayer:"), (true,));
        let layer: Id = send(container, sel!("layer"), ());
        if layer != NIL {
            let _: () = send(layer, sel!("setCornerRadius:"), (PANEL_CORNER_RADIUS,));
            let _: () = send(layer, sel!("setCornerCurve:"), (curve,));
            let _: () = send(layer, sel!("setMasksToBounds:"), (true,));
        }

        let material: Id = match backing {
            Backing::Glass => {
                let glass: Id = send(class!("NSGlassEffectView").0, sel!("alloc"), ());
                let glass: Id = send(glass, sel!("initWithFrame:"), (rect,));
                let _: () = send(glass, sel!("setStyle:"), (0isize,));
                let _: () = send(glass, sel!("setCornerRadius:"), (PANEL_CORNER_RADIUS,));
                glass
            }
            Backing::VisualEffect => {
                let effect: Id = send(class!("NSVisualEffectView").0, sel!("alloc"), ());
                let effect: Id = send(effect, sel!("initWithFrame:"), (rect,));
                let _: () = send(effect, sel!("setMaterial:"), (MATERIAL_MENU,));
                let _: () = send(effect, sel!("setBlendingMode:"), (BLENDING_BEHIND_WINDOW,));
                let _: () = send(effect, sel!("setState:"), (STATE_ACTIVE,));
                let _: () = send(effect, sel!("setWantsLayer:"), (true,));
                let layer: Id = send(effect, sel!("layer"), ());
                if layer != NIL {
                    let _: () = send(layer, sel!("setCornerRadius:"), (PANEL_CORNER_RADIUS,));
                    let _: () = send(layer, sel!("setCornerCurve:"), (curve,));
                    let _: () = send(layer, sel!("setMasksToBounds:"), (true,));
                }
                effect
            }
        };
        let _: () = send(material, sel!("setAutoresizingMask:"), (AUTORESIZE_FILL,));
        let _: () = send(container, sel!("addSubview:"), (material,));
        let _: () = send(material, sel!("release"), ());

        let _: () = send(view, sel!("setFrame:"), (rect,));
        let _: () = send(view, sel!("setAutoresizingMask:"), (AUTORESIZE_FILL,));
        let _: () = send(container, sel!("addSubview:"), (view,));
        container
    }
}

/// Makes an empty panel of `size`, not yet on screen, for `id`.
unsafe fn new_panel(id: Option<StatusItemId>, size: (f64, f64)) -> Strong {
    // SAFETY: AppKit window construction on the main thread.
    unsafe {
        let panel: Id = send(panel_class().0, sel!("alloc"), ());
        let panel: Id = send(
            panel,
            sel!("initWithContentRect:styleMask:backing:defer:"),
            (CGRect::new(0.0, 0.0, size.0, size.1), PANEL_STYLE_MASK, BACKING_BUFFERED, false),
        );
        let panel = Strong::own(panel);
        if let Some(id) = id {
            objc::ivar_set(panel.id(), PANEL_ID_IVAR, (id.0 as usize + 1) as *mut c_void);
        }
        let clear: Id = class!("NSColor").send(sel!("clearColor"), ());
        let p = panel.id();
        let _: () = send(p, sel!("setOpaque:"), (false,));
        let _: () = send(p, sel!("setBackgroundColor:"), (clear,));
        let _: () = send(p, sel!("setHasShadow:"), (true,));
        let _: () = send(p, sel!("setCanHide:"), (false,));
        let _: () = send(p, sel!("setHidesOnDeactivate:"), (false,));
        let _: () = send(p, sel!("setBecomesKeyOnlyIfNeeded:"), (true,));
        let _: () = send(p, sel!("setLevel:"), (PANEL_LEVEL,));
        let _: () = send(p, sel!("setCollectionBehavior:"), (PANEL_COLLECTION_BEHAVIOR,));
        let _: () = send(p, sel!("setReleasedWhenClosed:"), (false,));
        panel
    }
}

/// Builds a panel of `size`, not yet on screen, holding `view` over `backing`.
unsafe fn build_panel(id: Option<StatusItemId>, view: Id, size: (f64, f64), backing: Backing) -> Strong {
    // SAFETY: AppKit window construction on the main thread; `view` is a live NSView.
    unsafe {
        let panel = new_panel(id, size);
        let container = build_container(view, size, backing);
        let _: () = send(panel.id(), sel!("setContentView:"), (container,));
        let _: () = send(container, sel!("release"), ());
        panel
    }
}

/// Creates and presents the live panel under the `NSStatusBarButton`.
fn show_popover(cx: &mut Cx, id: StatusItemId) {
    let info = STATUS_ITEMS.with_borrow(|items| {
        let state = items.get(id.0 as usize).and_then(Option::as_ref)?;
        let ns = state.ns.as_ref()?;
        let open = state.open.as_ref()?;
        if open.ns.is_some() || open.closing {
            return None;
        }
        Some((
            open.window,
            open.behavior,
            state.spec.size,
            ns.item.clone(),
            ns.target.clone(),
        ))
    });
    let Some((window, behavior, default_size, item, target)) = info else {
        return;
    };
    let Some(content) = cx.windows.get(window.0 as usize) else {
        return;
    };
    let content_view = content.platform.view.clone();
    let raw_fit = root_size(cx, window).unwrap_or(default_size);
    let fit = (raw_fit.0.ceil().max(120.0), raw_fit.1.ceil().max(60.0));

    // SAFETY: live AppKit objects on the main thread; ownership stays in `PanelNs`.
    let shown = unsafe {
        let button: Id = send(item.id(), sel!("button"), ());
        let geometry = if button == NIL { None } else { button_geometry(button) };
        let Some((anchor, screen, visible)) = geometry else {
            return cx.close_status_item_popover(id);
        };
        let size = (fit.0 as f64, fit.1 as f64);
        let request = std::env::var("COFFEE_MENUBAR_BACKING").ok();
        let backing = choose_backing(request.as_deref(), glass_available());

        let _: () = send(content_view.id(), sel!("removeFromSuperview"), ());
        let panel = build_panel(Some(id), content_view.id(), size, backing);
        let p = panel.id();
        let frame = place_panel(anchor, size, screen, visible);
        let _: () = send(p, sel!("setFrame:display:"), (frame, false));
        let _: () = send(p, sel!("setAlphaValue:"), (1.0f64,));

        observe_key(target.id(), p);
        set_appearance_active(p, true);
        let _: () = send(p, sel!("makeKeyAndOrderFront:"), (NIL,));
        let _: bool = send(p, sel!("makeFirstResponder:"), (content_view.id(),));
        let _: () = send(p, sel!("invalidateShadow"), ());
        set_button_highlighted(item.id(), true);

        let (local_monitor, global_monitor) = install_monitors(id, behavior);
        install_dismiss_observers(target.id());

        PanelNs { panel, view: content_view, local_monitor, global_monitor, shown: true }
    };

    STATUS_ITEMS.with_borrow_mut(|items| {
        if let Some(open) = items
            .get_mut(id.0 as usize)
            .and_then(Option::as_mut)
            .and_then(|s| s.open.as_mut())
        {
            open.sized = Some(fit);
            open.ns = Some(shown);
        }
    });
    tell(id, true);
}

/// Has `target` tell the Coffee view as `panel` gains and loses key.
unsafe fn observe_key(target: Id, panel: Id) {
    // SAFETY: the default notification center and live objects, on the main thread.
    unsafe {
        let center: Id = class!("NSNotificationCenter").send(sel!("defaultCenter"), ());
        for (name, selector) in [
            ("NSWindowDidBecomeKeyNotification", sel!("windowDidBecomeKey:")),
            ("NSWindowDidResignKeyNotification", sel!("windowDidResignKey:")),
        ] {
            let _: () = send(center, sel!("addObserver:selector:name:object:"), (target, selector, nsstring(name), panel));
        }
    }
}

/// Starts watching for what dismisses the panel. Returns the local and the global event monitors.
unsafe fn install_monitors(id: StatusItemId, behavior: PopoverBehavior) -> (Option<Strong>, Option<Strong>) {
    static LOCAL: ReturningBlock = ReturningBlock::new(local_event);

    // SAFETY: AppKit event monitors; the local block captures nothing, and the global handler
    // captures only the item's id.
    unsafe {
        let local: Id = class!("NSEvent").send(
            sel!("addLocalMonitorForEventsMatchingMask:handler:"),
            (LOCAL_MONITOR_MASK, LOCAL.as_ptr()),
        );
        let global = if behavior == PopoverBehavior::Transient {
            let cb = Callback::new(move |_| {
                crate::task::on_main(move |cx| outside_click(cx, id));
            });
            let block = cb.block();
            let monitor: Id = class!("NSEvent").send(
                sel!("addGlobalMonitorForEventsMatchingMask:handler:"),
                (GLOBAL_DISMISS_MASK, block.as_ptr()),
            );
            (monitor != NIL).then(|| Strong::retain(monitor))
        } else {
            None
        };
        ((local != NIL).then(|| Strong::retain(local)), global)
    }
}

/// A click outside the app: dismiss, unless it landed on the status item's own button, which
/// toggles by itself.
fn outside_click(cx: &mut Cx, id: StatusItemId) {
    let button = STATUS_ITEMS.with_borrow(|items| {
        items
            .get(id.0 as usize)
            .and_then(Option::as_ref)
            .and_then(|s| s.ns.as_ref())
            .map(|ns| ns.item.clone())
    });
    if let Some(item) = button.filter(|_| !system::button_closes(id)) {
        // SAFETY: live NSStatusItem on the main thread.
        let on_button = unsafe {
            let button: Id = send(item.id(), sel!("button"), ());
            let at: CGPoint = class!("NSEvent").send(sel!("mouseLocation"), ());
            button != NIL && button_geometry(button).is_some_and(|(anchor, _, _)| rect_contains(anchor, at))
        };
        if on_button {
            return;
        }
    }
    cx.close_status_item_popover(id);
}

/// Events this app receives while a panel is up: Escape closes it, the arrows step to the
/// neighboring status item, and a click anywhere outside it (other than on its own button) closes
/// it and goes on to whatever was clicked.
unsafe extern "C" fn local_event(_: *const ReturningBlock, event: Id) -> Id {
    // SAFETY: the live event AppKit is delivering, on the main thread.
    let (kind, window, code) = unsafe {
        let kind: isize = send(event, sel!("type"), ());
        let window: Id = send(event, sel!("window"), ());
        let code: u16 = if kind == EVENT_KEY_DOWN { send(event, sel!("keyCode"), ()) } else { 0 };
        (kind, window, code)
    };
    if let Some(event) = system::local_event(event, kind, window, code) {
        return event;
    }
    let open: Vec<(StatusItemId, Id, Id, PopoverBehavior)> = STATUS_ITEMS.with(|c| {
        let Ok(items) = c.try_borrow() else {
            return Vec::new();
        };
        items
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                let s = s.as_ref()?;
                let o = s.open.as_ref().filter(|o| !o.closing)?;
                let panel = o.ns.as_ref()?.panel.id();
                let ns = s.ns.as_ref()?;
                // SAFETY: live NSStatusItem and its button, on the main thread.
                let button_window = unsafe {
                    let button: Id = send(ns.item.id(), sel!("button"), ());
                    if button == NIL { NIL } else { send(button, sel!("window"), ()) }
                };
                Some((StatusItemId(i as u32), panel, button_window, o.behavior))
            })
            .collect()
    });
    if open.is_empty() {
        return event;
    }

    match kind {
        EVENT_KEY_DOWN if code == KEY_ESCAPE => {
            for (id, ..) in open {
                crate::task::on_main(move |cx| cx.close_status_item_popover(id));
            }
            NIL
        }
        EVENT_KEY_DOWN if code == KEY_LEFT || code == KEY_RIGHT => {
            match open.iter().find(|(_, panel, ..)| *panel == window) {
                Some((_, panel, ..)) if step_to_neighbor(*panel, code == KEY_RIGHT) => NIL,
                _ => event,
            }
        }
        EVENT_LEFT_MOUSE_DOWN | EVENT_RIGHT_MOUSE_DOWN | EVENT_OTHER_MOUSE_DOWN => {
            for (id, panel, button_window, behavior) in open {
                if behavior == PopoverBehavior::ApplicationDefined {
                    continue;
                }
                if window == panel || (window != NIL && window == button_window) {
                    continue;
                }
                crate::task::on_main(move |cx| cx.close_status_item_popover(id));
            }
            event
        }
        _ => event,
    }
}

/// Asks to be told when another app or Space takes over, which closes the panel.
unsafe fn install_dismiss_observers(target: Id) {
    // SAFETY: notification centers and the target object, on the main thread.
    unsafe {
        let center: Id = class!("NSNotificationCenter").send(sel!("defaultCenter"), ());
        let app: Id = class!("NSApplication").send(sel!("sharedApplication"), ());
        let _: () = send(
            center,
            sel!("addObserver:selector:name:object:"),
            (
                target,
                sel!("presentationContextChanged:"),
                nsstring("NSApplicationDidResignActiveNotification"),
                app,
            ),
        );
        let workspace: Id = class!("NSWorkspace").send(sel!("sharedWorkspace"), ());
        let workspace_center: Id = send(workspace, sel!("notificationCenter"), ());
        for name in [
            "NSWorkspaceDidActivateApplicationNotification",
            "NSWorkspaceActiveSpaceDidChangeNotification",
            "NSWorkspaceSessionDidResignActiveNotification",
        ] {
            let _: () = send(
                workspace_center,
                sel!("addObserver:selector:name:object:"),
                (target, sel!("presentationContextChanged:"), nsstring(name), NIL),
            );
        }
    }
}

/// Stops listening: the monitors, and every observer `target` registered.
fn stop_capture(ns: &mut PanelNs, target: Option<Id>) {
    // SAFETY: live monitors and notification centers, on the main thread.
    unsafe {
        for monitor in [ns.local_monitor.take(), ns.global_monitor.take()].into_iter().flatten() {
            let _: () = class!("NSEvent").send(sel!("removeMonitor:"), (monitor.id(),));
        }
        if let Some(target) = target {
            let center: Id = class!("NSNotificationCenter").send(sel!("defaultCenter"), ());
            let _: () = send(center, sel!("removeObserver:"), (target,));
            let workspace: Id = class!("NSWorkspace").send(sel!("sharedWorkspace"), ());
            let workspace_center: Id = send(workspace, sel!("notificationCenter"), ());
            let _: () = send(workspace_center, sel!("removeObserver:"), (target,));
        }
    }
}

/// Starts closing a shown panel: lets go of the events and the lit button at once and fades the
/// panel out, then [`finish_popover`] takes it down.
fn begin_dismiss(cx: &mut Cx, id: StatusItemId) {
    tell(id, false);
    let taken = STATUS_ITEMS.with_borrow_mut(|items| {
        let state = items.get_mut(id.0 as usize).and_then(Option::as_mut)?;
        let target = state.ns.as_ref().map(|ns| (ns.target.id(), ns.item.clone()));
        let open = state.open.as_mut()?;
        open.closing = true;
        let generation = open.generation;
        let panel = open.ns.as_mut().map(|ns| {
            stop_capture(ns, target.as_ref().map(|t| t.0));
            ns.panel.clone()
        });
        state.last_closed_at = crate::sys::media_time();
        Some((generation, panel, target.map(|t| t.1)))
    });
    let Some((generation, panel, item)) = taken else {
        return;
    };
    // SAFETY: live NSStatusItem and panel on the main thread.
    unsafe {
        if let Some(item) = &item {
            set_button_highlighted(item.id(), false);
        }
        if let Some(panel) = &panel
            && !crate::platform::reduce_motion()
        {
            let _: () = class!("NSAnimationContext").send(sel!("beginGrouping"), ());
            let context: Id = class!("NSAnimationContext").send(sel!("currentContext"), ());
            let _: () = send(context, sel!("setDuration:"), (FADE_SECS,));
            let animator: Id = send(panel.id(), sel!("animator"), ());
            let _: () = send(animator, sel!("setAlphaValue:"), (0.0f64,));
            let _: () = class!("NSAnimationContext").send(sel!("endGrouping"), ());
            crate::sys::run_loop_after(FADE_SECS + 0.03, move || {
                crate::task::on_main(move |cx| finish_popover_if(cx, id, generation));
            });
            return;
        }
    }
    finish_popover(cx, id);
}

fn finish_popover_if(cx: &mut Cx, id: StatusItemId, generation: u64) {
    let current = STATUS_ITEMS.with_borrow(|items| {
        items
            .get(id.0 as usize)
            .and_then(Option::as_ref)
            .and_then(|s| s.open.as_ref())
            .map(|o| o.generation)
    });
    if current == Some(generation) {
        finish_popover(cx, id);
    }
}

fn teardown_panel_ns(mut ns: PanelNs, target: Option<Id>, item: Option<Id>) {
    stop_capture(&mut ns, target);
    // SAFETY: live AppKit panel and view created by this module, on the main thread.
    unsafe {
        if let Some(item) = item {
            set_button_highlighted(item, false);
        }
        let panel = ns.panel.id();
        let _: () = send(panel, sel!("orderOut:"), (NIL,));
        set_appearance_active(panel, false);
        let _: () = send(ns.view.id(), sel!("removeFromSuperview"), ());
        let _: () = send(panel, sel!("setContentView:"), (NIL,));
    }
}

fn teardown_status_ns(ns: StatusNs) {
    // SAFETY: live NSStatusItem owned by `ns`, on the main thread.
    unsafe {
        system::detach(ns.item.id());
        let button: Id = send(ns.item.id(), sel!("button"), ());
        if button != NIL {
            icon::remove(button);
            let _: () = send(button, sel!("setTarget:"), (NIL,));
            let _: () = send(button, sel!("setAction:"), (Sel(std::ptr::null()),));
        }
        let center: Id = class!("NSNotificationCenter").send(sel!("defaultCenter"), ());
        let _: () = send(center, sel!("removeObserver:"), (ns.target.id(),));
        let workspace: Id = class!("NSWorkspace").send(sel!("sharedWorkspace"), ());
        let workspace_center: Id = send(workspace, sel!("notificationCenter"), ());
        let _: () = send(workspace_center, sel!("removeObserver:"), (ns.target.id(),));
        let bar: Id = class!("NSStatusBar").send(sel!("systemStatusBar"), ());
        let _: () = send(bar, sel!("removeStatusItem:"), (ns.item.id(),));
    }
}

/// Finishes closing `id`'s popover: detaches AppKit objects and closes its Coffee window.
fn finish_popover(cx: &mut Cx, id: StatusItemId) {
    if system::is(id) {
        system::end(cx, id, false);
        return system::put_away(cx, id);
    }
    tell(id, false);
    let taken = STATUS_ITEMS.with_borrow_mut(|items| {
        let state = items.get_mut(id.0 as usize).and_then(Option::as_mut)?;
        let open = state.open.take()?;
        state.last_closed_at = crate::sys::media_time();
        let ns = state.ns.as_ref().map(|ns| (ns.target.id(), ns.item.id()));
        Some((open, ns))
    });
    let Some((open, ns)) = taken else {
        return;
    };
    if let Some(panel_ns) = open.ns {
        teardown_panel_ns(panel_ns, ns.map(|n| n.0), ns.map(|n| n.1));
    }
    cx.close_window(open.window);
}

/// Removes `id` as its [`StatusItemHandle`] is dropped: what AppKit shows at once, and the rest, which needs
/// the `Cx`, as `cx.remove_status_item` does once the app is free.
fn remove_dropped(id: StatusItemId) {
    if !crate::sys::is_main_thread() {
        return;
    }
    let taken = STATUS_ITEMS.with_borrow_mut(|items| {
        let state = items.get_mut(id.0 as usize).and_then(Option::as_mut)?;
        let open_ns = state.open.as_mut().and_then(|o| o.ns.take());
        let status_ns = state.ns.take();
        Some((open_ns, status_ns, state.kept.as_mut().and_then(system::take_panel)))
    });
    if let Some((open_ns, status_ns, kept)) = taken {
        let target_id = status_ns.as_ref().map(|ns| ns.target.id());
        let item_id = status_ns.as_ref().map(|ns| ns.item.id());
        if let Some(panel_ns) = open_ns {
            teardown_panel_ns(panel_ns, target_id, item_id);
        }
        if let Some(ns) = status_ns {
            teardown_status_ns(ns);
        }
        if let Some(panel) = kept {
            system::take_down(panel);
        }
        crate::task::on_main(move |cx| cx.remove_status_item(id));
    }
}

/// Syncs every open status-item popover's size to its Coffee root's laid-out size. Called from
/// [`Cx::end_turn`] alongside [`crate::popover::sync`].
pub(crate) fn sync(cx: &mut Cx) {
    let active: Vec<usize> = STATUS_ITEMS.with_borrow(|items| {
        items
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                let s = s.as_ref().filter(|s| !(s.spec.system_menu && s.ns.is_some()))?;
                s.open.as_ref().filter(|o| !o.closing).map(|_| i)
            })
            .collect()
    });
    for i in active {
        let info = STATUS_ITEMS.with_borrow(|items| {
            let s = items.get(i)?.as_ref()?;
            let o = s.open.as_ref()?;
            Some((o.window, o.sized, o.ns.is_some()))
        });
        let Some((window, given, has_ns)) = info else {
            continue;
        };
        let Some(size) = next_size(root_size(cx, window), given) else {
            continue;
        };
        if has_ns {
            let panel = STATUS_ITEMS.with_borrow_mut(|items| {
                let open = items.get_mut(i)?.as_mut()?.open.as_mut()?;
                open.sized = Some(size);
                open.ns.as_ref().map(|ns| ns.panel.clone())
            });
            if let Some(panel) = panel {
                // SAFETY: live panel owned by this module, on the main thread.
                unsafe {
                    let current: CGRect = send(panel.id(), sel!("frame"), ());
                    let frame = resized_frame(current, (size.0 as f64, size.1 as f64));
                    if frame != current {
                        let _: () = send(panel.id(), sel!("setFrame:display:"), (frame, true));
                        let _: () = send(panel.id(), sel!("invalidateShadow"), ());
                    }
                }
            }
        } else {
            STATUS_ITEMS.with_borrow_mut(|items| {
                if let Some(open) = items
                    .get_mut(i)
                    .and_then(Option::as_mut)
                    .and_then(|s| s.open.as_mut())
                {
                    open.sized = Some(size);
                }
            });
            let frame = cx.window_frame(window);
            cx.set_window_frame(
                window,
                crate::geom::Rect::new(frame.x, frame.y, size.0, size.1),
            );
        }
    }
}

/// Removes every installed status item as the application terminates.
pub(crate) fn remove_all(cx: &mut Cx) {
    let ids: Vec<StatusItemId> = STATUS_ITEMS.with_borrow(|items| {
        items
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.as_ref().map(|_| StatusItemId(i as u32)))
            .collect()
    });
    for id in ids {
        cx.remove_status_item(id);
    }
}

/// Takes every status item off the menu bar, its panel closed first, as a hot update hands the
/// app to a new build: that build installs its own, so the menu bar never shows two.
pub(crate) fn retire_all(cx: &mut Cx) {
    let live: Vec<usize> = STATUS_ITEMS.with_borrow(|items| {
        items.iter().enumerate().filter_map(|(i, s)| s.as_ref().map(|_| i)).collect()
    });
    for i in live {
        cx.remove_status_item(StatusItemId(i as u32));
    }
}

const ID_IVAR: &std::ffi::CStr = c"coffeeStatusItem";

fn id_of(obj: Id) -> StatusItemId {
    StatusItemId(objc::ivar_get(obj, ID_IVAR) as usize as u32)
}

fn target_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    Class(*CLASS.get_or_init(|| {
        extern "C" fn toggle_popover(this: Id, _: Sel, _: Id) {
            let id = id_of(this);
            crate::task::on_main(move |cx| cx.toggle_status_item_popover(id));
        }
        extern "C" fn context_changed(this: Id, _: Sel, _: Id) {
            let id = id_of(this);
            crate::task::on_main(move |cx| cx.close_status_item_popover(id));
        }
        extern "C" fn key_changed(this: Id, sel: Sel, _: Id) {
            let id = id_of(this);
            let key = sel == sel!("windowDidBecomeKey:");
            crate::task::on_main(move |cx| {
                let window = STATUS_ITEMS.with_borrow(|items| {
                    items
                        .get(id.0 as usize)
                        .and_then(Option::as_ref)
                        .and_then(|s| s.open.as_ref())
                        .map(|o| o.window)
                });
                if let Some(content) = window.and_then(|w| cx.windows.get(w.0 as usize)) {
                    crate::platform::focus_changed(content.platform.view.id(), key);
                }
            });
        }
        extern "C" fn geometry_changed(this: Id, sel: Sel, _: Id) {
            let id = id_of(this);
            let screens = sel == sel!("screensChanged:");
            crate::task::on_main(move |cx| system::geometry_changed(cx, id, screens));
        }
        extern "C" fn session_began(this: Id, _: Sel, _: Id, _: Id) {
            let id = id_of(this);
            crate::task::on_main(move |cx| {
                let _ = cx.open_status_item_popover(id);
            });
        }
        extern "C" fn session_ended(this: Id, _: Sel, _: Id, animated: bool) {
            let id = id_of(this);
            crate::task::on_main(move |cx| system::end(cx, id, animated));
        }

        ClassBuilder::new(c"CoffeeStatusItemTarget", class!("NSObject"))
            .ivar_ptr(ID_IVAR)
            .method(sel!("togglePopover:"), toggle_popover as *const c_void, c"v@:@")
            .method(sel!("presentationContextChanged:"), context_changed as *const c_void, c"v@:@")
            .method(sel!("windowDidBecomeKey:"), key_changed as *const c_void, c"v@:@")
            .method(sel!("windowDidResignKey:"), key_changed as *const c_void, c"v@:@")
            .method(sel!("geometryChanged:"), geometry_changed as *const c_void, c"v@:@")
            .method(sel!("screensChanged:"), geometry_changed as *const c_void, c"v@:@")
            .method(sel!("statusItem:didBeginExpandedInterfaceSession:"), session_began as *const c_void, c"v@:@@")
            .method(sel!("statusItemDidEndExpandedInterfaceSession:animated:"), session_ended as *const c_void, c"v@:@B")
            .register()
            .0 as usize
    }) as Id)
}
}

#[cfg(target_os = "macos")]
pub use appkit::*;

#[cfg(target_os = "ios")]
mod uikit {
    use crate::app::{Cx, Entity, View, WindowId};
    use crate::menu::Menu;
    use crate::popover::PopoverBehavior;

    const NS_VARIABLE_STATUS_ITEM_LENGTH: f64 = -1.0;
    const NS_SQUARE_STATUS_ITEM_LENGTH: f64 = -2.0;

    /// A menu-bar extra: a panel the app shows under its icon, or a native menu. iOS shows none.
    #[derive(Clone, Debug, PartialEq)]
    pub struct StatusItem {
        title: String,
        tooltip: String,
        icon_png: Option<Vec<u8>>,
        icon_symbol: Option<(String, String)>,
        icon_size: (f32, f32),
        template: bool,
        behavior: PopoverBehavior,
        size: (f32, f32),
        length: f64,
        own_chords: Vec<String>,
    }

    impl Default for StatusItem {
        fn default() -> Self {
            Self::new()
        }
    }

    impl StatusItem {
        /// A new menu bar item: variable length, 16×16 pt icon, transient 308×480 panel.
        pub fn new() -> StatusItem {
            StatusItem {
                title: String::new(),
                tooltip: String::new(),
                icon_png: None,
                icon_symbol: None,
                icon_size: (16.0, 16.0),
                template: true,
                behavior: PopoverBehavior::Transient,
                size: (308.0, 480.0),
                length: NS_VARIABLE_STATUS_ITEM_LENGTH,
                own_chords: Vec::new(),
            }
        }

        /// Compact text drawn beside the icon in the menu bar.
        pub fn title(mut self, title: impl Into<String>) -> StatusItem {
            self.title = title.into();
            self
        }

        /// Hover tooltip shown over the menu bar button.
        pub fn tooltip(mut self, tooltip: impl Into<String>) -> StatusItem {
            self.tooltip = tooltip.into();
            self
        }

        /// PNG bytes for the menu bar icon.
        pub fn icon_png(mut self, bytes: impl Into<Vec<u8>>) -> StatusItem {
            self.icon_png = Some(bytes.into());
            self.icon_symbol = None;
            self
        }

        /// Shows the SF Symbol `name` as a template icon, with `label` as its accessibility description.
        pub fn symbol(mut self, name: &str, label: &str) -> StatusItem {
            self.icon_symbol = Some((name.to_string(), label.to_string()));
            self.icon_png = None;
            self
        }

        /// How much of a variable symbol is filled in, 0 to 1.
        pub fn symbol_value(self, _value: f32) -> StatusItem {
            self
        }

        /// The symbol's point size and its weight, 100 to 900.
        pub fn symbol_size(self, _points: impl crate::node::Points, _weight: impl crate::node::Points) -> StatusItem {
            self
        }

        /// Point size of the menu bar icon.
        pub fn icon_size(mut self, w: f32, h: f32) -> StatusItem {
            self.icon_size = (w, h);
            self
        }

        /// Whether macOS tints the icon as a monochrome template image.
        pub fn template(mut self, template: bool) -> StatusItem {
            self.template = template;
            self
        }

        /// What dismisses the panel.
        pub fn behavior(mut self, behavior: PopoverBehavior) -> StatusItem {
            self.behavior = behavior;
            self
        }

        /// A chord the panel's views take for themselves instead of the app's menu bar row.
        pub fn own_key(mut self, chord: &str) -> StatusItem {
            self.own_chords.push(chord.to_string());
            self
        }

        /// Initial layout bounds for the panel's Coffee view.
        pub fn size(mut self, w: impl crate::node::Points, h: impl crate::node::Points) -> StatusItem {
            self.size = (w.points(), h.points());
            self
        }

        /// Sizes the item as a square, as wide as the menu bar is tall.
        pub fn square(mut self) -> StatusItem {
            self.length = NS_SQUARE_STATUS_ITEM_LENGTH;
            self
        }

        /// Sizes the item `points` wide, whatever its icon and title need.
        pub fn width(mut self, points: impl crate::node::Points) -> StatusItem {
            self.length = points.points() as f64;
            self
        }

        /// The name macOS remembers the item's place in the menu bar by.
        pub fn autosave_name(self, _name: &str) -> StatusItem {
            self
        }

        /// Makes the panel look, sit and close as the system's own do.
        pub fn system_menu(self) -> StatusItem {
            self
        }
    }

    /// Names a status item. iOS installs none, so no id names one.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    pub struct StatusItemId(u32);

    /// A status item's button. iOS makes none, so the type there holds no value.
    #[doc(hidden)]
    pub enum StatusItemButton {}

    impl StatusItemButton {
        /// Its button.
        pub fn id(&self) -> *mut std::ffi::c_void {
            match *self {}
        }
    }

    /// Owning handle for a [`StatusItemId`]. There is nothing on iOS for it to remove.
    #[derive(Debug)]
    pub struct StatusItemHandle(StatusItemId);

    impl StatusItemHandle {
        /// Hands `id` to the handle.
        pub fn new(id: StatusItemId) -> Self {
            Self(id)
        }

        /// The status item id.
        pub fn id(&self) -> StatusItemId {
            self.0
        }
    }

    impl Cx {
        /// Installs a menu-bar extra: iOS has no menu bar, so nothing is installed and `make_view`
        /// never runs. The id names no item.
        pub fn status_item<V: View>(&mut self, _spec: StatusItem, _make_view: impl Fn(&mut Cx, StatusItemId) -> Entity<V> + 'static) -> StatusItemId {
            StatusItemId::default()
        }

        /// Installs a menu-bar extra with a native menu: iOS has no menu bar, so nothing is installed.
        pub fn status_menu(&mut self, _spec: StatusItem, _menu: Menu) -> StatusItemId {
            StatusItemId::default()
        }

        /// Replaces a menu-form status item's menu: iOS has none, so nothing happens.
        pub fn set_status_item_menu(&mut self, _id: StatusItemId, _menu: Menu) {}

        /// The NSMenu of a menu-form status item: iOS has none, so null.
        #[doc(hidden)]
        pub fn status_item_menu(&mut self, _id: StatusItemId) -> *mut std::ffi::c_void {
            std::ptr::null_mut()
        }

        /// Makes the item what `spec` describes: iOS shows none.
        pub fn set_status_item(&mut self, _id: StatusItemId, _spec: StatusItem) {}

        /// Updates the compact text shown next to the status item's icon: iOS shows none.
        pub fn set_status_item_title(&mut self, _id: StatusItemId, _title: impl Into<String>) {}

        /// Updates the hover tooltip of the status item: iOS shows none.
        pub fn set_status_item_tooltip(&mut self, _id: StatusItemId, _tooltip: impl Into<String>) {}

        /// Current menu bar title: none on iOS.
        pub fn status_item_title(&self, _id: StatusItemId) -> Option<String> {
            None
        }

        /// Current menu bar tooltip: none on iOS.
        pub fn status_item_tooltip(&self, _id: StatusItemId) -> Option<String> {
            None
        }

        /// Whether a live status item is installed: never on iOS.
        pub fn status_item_is_system_installed(&self, _id: StatusItemId) -> bool {
            false
        }

        /// The Coffee window hosted in the popover: none on iOS.
        pub fn status_item_popover_window(&self, _id: StatusItemId) -> Option<WindowId> {
            None
        }

        /// Opens the popover: none on iOS.
        pub fn open_status_item_popover(&mut self, _id: StatusItemId) -> Option<WindowId> {
            None
        }

        /// The panel an open popover would be shown in: iOS has none, so null.
        #[doc(hidden)]
        pub fn status_item_panel(&mut self, _id: StatusItemId) -> *mut std::ffi::c_void {
            std::ptr::null_mut()
        }

        /// The button of a live `.system_menu()` item: iOS has none.
        #[doc(hidden)]
        pub fn status_item_icon(&mut self, _id: StatusItemId, _button: Option<StatusItemButton>) -> Option<StatusItemButton> {
            None
        }

        /// Runs `f` as the panel opens and closes: iOS has none, so never.
        pub fn on_status_item_popover<T: 'static>(&mut self, _id: StatusItemId, _entity: &Entity<T>, _f: impl Fn(&mut T, bool, &mut Cx) + 'static) {}

        /// Closes the popover: none on iOS.
        pub fn close_status_item_popover(&mut self, _id: StatusItemId) {}

        /// Toggles the popover: none on iOS.
        pub fn toggle_status_item_popover(&mut self, _id: StatusItemId) {}

        /// Removes the status item: none on iOS.
        pub fn remove_status_item(&mut self, _id: StatusItemId) {}
    }

    /// Brings open status-item popovers up to date with their content: there are none.
    pub(crate) fn sync(_cx: &mut Cx) {}

    /// `coffee status-items`: there are none.
    pub(crate) fn inspect() -> String {
        "no status item is installed\n".into()
    }

    /// What `coffee windows` says of the window a status item's panel shows: none is.
    pub(crate) fn window_note(_window: usize) -> String {
        String::new()
    }
}

#[cfg(target_os = "ios")]
pub use uikit::*;
