//! The window's toolbar: the system's own bar, built from plain values, so the system draws its items
//! (in Tahoe's glass, one capsule for neighbours). Each item's look is read from app state after every
//! turn, the way menu items read theirs as they open.
//!
//! macOS gets AppKit's unified `NSToolbar`; iOS gets a `UIToolbar` pinned under the safe area at
//! the top of the window, its items `UIBarButtonItem`s with the same SF Symbols.

use crate::app::{Cx, Entity, WindowId};
use crate::event::Event;
use crate::geom::Rect;
use crate::menu::{conjure, Rebuilt, ToolbarShim, REBUILT};
use std::rc::Rc;

#[cfg(target_os = "macos")]
mod diff;

type Run = Rc<dyn Fn(&Event, &mut Cx)>;
type Read<R> = Rc<dyn Fn(&mut Cx) -> R>;
type Check = Read<bool>;

/// A window's toolbar, built with chained methods and installed with `cx.toolbar(id, ..)`.
pub struct Toolbar {
    items: Vec<Item>,
}

enum Item {
    FlexibleSpace,
    Space,
    /// The iOS bar skips it, as it does every control but a button.
    #[cfg_attr(target_os = "ios", allow(dead_code))]
    Gap(f32),
    Control(Control),
}

#[derive(Clone)]
struct Control {
    id: Rc<str>,
    kind: Kind,
    /// What VoiceOver and the overflow menu say, and a search field's placeholder.
    label: String,
    run: Run,
    enabled: Option<Check>,
    #[cfg_attr(target_os = "ios", allow(dead_code))]
    centered: bool,
    /// The rest is a button's: only `Kind::Button` has a symbol, and these methods.
    symbol: String,
    press: bool,
    selected: Option<Check>,
    alternate: Option<(Check, String)>,
}

#[derive(Clone)]
#[cfg_attr(target_os = "ios", allow(dead_code))]
enum Kind {
    Button,
    Search { width: f32 },
    Segmented { titles: Rc<[String]>, selected: Read<usize> },
}

impl Default for Toolbar {
    fn default() -> Toolbar {
        Toolbar::new()
    }
}

impl Toolbar {
    /// An empty toolbar.
    pub fn new() -> Toolbar {
        Toolbar { items: Vec::new() }
    }

    /// Space that grows, pushing the items after it to the trailing edge.
    pub fn flexible_space(mut self) -> Toolbar {
        self.items.push(Item::FlexibleSpace);
        self
    }

    /// A fixed gap between items.
    pub fn space(mut self) -> Toolbar {
        self.items.push(Item::Space);
        self
    }

    /// A fixed empty gap `width` points wide, drawn with no glass. The iOS bar leaves it out.
    pub fn gap(mut self, width: f32) -> Toolbar {
        self.items.push(Item::Gap(width));
        self
    }

    /// A button showing the SF Symbol `symbol`, which runs `f` on `entity` when clicked. `id`
    /// names it for `cx.toolbar_item_frame`; `label` is what VoiceOver and the overflow menu say.
    pub fn item<V: 'static>(
        mut self,
        id: &str,
        symbol: &str,
        label: &str,
        entity: &Entity<V>,
        f: impl Fn(&mut V, &Event, &mut Cx) + 'static,
    ) -> Toolbar {
        self.control(id, Kind::Button, label, entity, f).symbol = symbol.to_string();
        self
    }

    /// A system search field `width` points wide, whose empty text and spoken name are
    /// `placeholder`. `f` runs with `e.text` on each edit (`e.phase` is `Phase::Changed`), and with
    /// `Phase::Ended` on Return. The iOS bar leaves it out.
    pub fn search<V: 'static>(
        mut self,
        id: &str,
        placeholder: &str,
        width: f32,
        entity: &Entity<V>,
        f: impl Fn(&mut V, &Event, &mut Cx) + 'static,
    ) -> Toolbar {
        self.control(id, Kind::Search { width }, placeholder, entity, f);
        self
    }

    /// A segmented control with these `titles`; `f` runs with `e.value` = the index picked.
    /// `selected` is the index to show, read after every turn. The iOS bar leaves it out.
    pub fn segmented<V: 'static>(
        mut self,
        id: &str,
        label: &str,
        titles: &[&str],
        entity: &Entity<V>,
        selected: impl Fn(&V) -> usize + 'static,
        f: impl Fn(&mut V, &Event, &mut Cx) + 'static,
    ) -> Toolbar {
        let titles = titles.iter().map(|t| t.to_string()).collect();
        self.control(id, Kind::Segmented { titles, selected: read(entity, selected) }, label, entity, f);
        self
    }

    fn control<V: 'static>(
        &mut self,
        id: &str,
        kind: Kind,
        label: &str,
        entity: &Entity<V>,
        f: impl Fn(&mut V, &Event, &mut Cx) + 'static,
    ) -> &mut Control {
        let entity = *entity;
        let id = Rc::<str>::from(id);
        let key = id.clone();
        let run: Run = Rc::new(move |e, cx| {
            let e = Event { key: &key, ..*e };
            if entity.is_alive(cx) {
                entity.update(cx, |v, cx| f(v, &e, cx));
            }
        });
        self.items.push(Item::Control(Control {
            id,
            kind,
            label: label.to_string(),
            run,
            enabled: None,
            centered: false,
            symbol: String::new(),
            press: false,
            selected: None,
            alternate: None,
        }));
        self.last("control")
    }

    /// The item added last runs its handler as the button goes down, as a menu button opens, and
    /// the toolbar never sees that press or its release (no pressed bubble under the pointer, and
    /// a double click can't zoom the window). Only in the key window: a press that brings the
    /// window forward clicks as usual.
    pub fn opens_on_press(mut self) -> Toolbar {
        self.last_button("opens_on_press").press = true;
        self
    }

    /// The item added last is drawn switched on, its glyph white on the accent colour as Photos'
    /// filter button is, while `f` says so.
    pub fn selected<V: 'static>(mut self, entity: &Entity<V>, f: impl Fn(&V) -> bool + 'static) -> Toolbar {
        self.last_button("selected").selected = Some(read(entity, f));
        self
    }

    /// The item added last shows `symbol` instead of its own while `f` says so, such as
    /// `info.circle.fill` while an inspector is open.
    pub fn symbol_when<V: 'static>(
        mut self,
        entity: &Entity<V>,
        f: impl Fn(&V) -> bool + 'static,
        symbol: &str,
    ) -> Toolbar {
        self.last_button("symbol_when").alternate = Some((read(entity, f), symbol.to_string()));
        self
    }

    /// The item added last is greyed and takes no presses while `f` is false. Read after every turn.
    pub fn enabled<V: 'static>(mut self, entity: &Entity<V>, f: impl Fn(&V) -> bool + 'static) -> Toolbar {
        self.last("enabled").enabled = Some(read(entity, f));
        self
    }

    /// Puts the item added last in the middle of the bar while there is room. The iOS bar leaves
    /// it where it is in the list.
    pub fn centered(mut self) -> Toolbar {
        self.last("centered").centered = true;
        self
    }

    fn last_button(&mut self, method: &str) -> &mut Control {
        match self.items.last_mut() {
            Some(Item::Control(c)) if matches!(c.kind, Kind::Button) => c,
            _ => panic!("`.{method}(..)` applies to the item added just before it; call it right after `.item(..)`"),
        }
    }

    fn last(&mut self, method: &str) -> &mut Control {
        match self.items.last_mut() {
            Some(Item::Control(c)) => c,
            _ => panic!("`.{method}(..)` applies to the item added just before it; call it right after `.item(..)`, `.search(..)` or `.segmented(..)`"),
        }
    }
}

/// `f` of `entity`, or the default once it is gone.
fn read<V: 'static, R: Default>(entity: &Entity<V>, f: impl Fn(&V) -> R + 'static) -> Read<R> {
    let entity = *entity;
    Rc::new(move |cx| if entity.is_alive(cx) { f(entity.read(cx)) } else { R::default() })
}

fn toolbar_shim<V: 'static, F: Fn(&Entity<V>, &mut Cx) -> Toolbar + 'static>(id: u32, generation: u32, cx: &mut Cx) -> Toolbar {
    conjure::<F>()(&Entity { id, generation, _type: std::marker::PhantomData }, cx)
}

/// Gives window `id` the toolbar `build` makes, and keeps it to build it again after a patch.
pub(crate) fn set_toolbar(cx: &mut Cx, id: WindowId, entity: (u32, u32), build: ToolbarShim) {
    let toolbar = build(entity.0, entity.1, cx);
    cx.toolbar(id, toolbar);
    REBUILT.with_borrow_mut(|r| r.push(Rebuilt::Toolbar { window: id, entity, build }));
}

impl Cx {
    /// Gives window `id` this toolbar, replacing any it had: the system's bar at the top of the window,
    /// icons only, each item's look read from app state after every turn. An item the bar already had,
    /// by id and kind, stays on screen as it is: a search field keeps its text and the keyboard.
    pub fn toolbar(&mut self, id: WindowId, toolbar: Toolbar) {
        REBUILT.with_borrow_mut(|r| r.retain(|r| !matches!(r, Rebuilt::Toolbar { window, .. } if *window == id)));
        install(self, id, toolbar);
        if self.running.is_none() {
            self.refresh_toolbars();
        }
    }

    /// Gives window `id` the toolbar `f` builds from `entity`, and builds it again with the new code
    /// after each `coffee dev` patch, so an edit to it shows. `f` is a fn, or a closure that captures
    /// nothing: reach state through the entity.
    pub fn toolbar_from<V: 'static, F: Fn(&Entity<V>, &mut Cx) -> Toolbar + 'static>(&mut self, id: WindowId, entity: &Entity<V>, f: F) {
        drop(f);
        set_toolbar(self, id, (entity.id, entity.generation), toolbar_shim::<V, F>);
    }

    /// Where toolbar item `item` of window `id` is, in the window's points from its content's
    /// top-left (as `cx.pointer()` measures): what to anchor a popover to. None until the bar has laid
    /// the item out, or for an item in an overflow menu.
    pub fn toolbar_item_frame(&self, id: WindowId, item: &str) -> Option<Rect> {
        item_frame(self, id, item)
    }

    /// Puts the keyboard in toolbar search field `item` and selects its text. If the bar has not laid
    /// it out yet, does it when it has.
    pub fn focus_toolbar_search(&mut self, id: WindowId, item: &str) {
        focus_search(id, item);
        if self.running.is_none() {
            self.refresh_toolbars();
        }
    }

    /// Sets the text in toolbar search field `item`, without running its handler.
    pub fn set_toolbar_search(&mut self, id: WindowId, item: &str, text: &str) {
        set_search(id, item, text);
    }

    /// Brings every toolbar item's look up to date with app state. Runs at the end of every turn,
    /// and allocates only when a look changed.
    pub(crate) fn refresh_toolbars(&mut self) {
        refresh(self);
    }
}
#[cfg(target_os = "macos")]
mod appkit {
    use super::diff::{diff, Slot};
    use super::*;
    use crate::event::Phase;
    use crate::platform::native::hand_back_first_responder;
    use crate::sys::block::ReturningBlock;
    use crate::sys::objc::{send, Class, ClassBuilder, Id, Sel, Strong, NIL};
    use crate::sys::{nsstring, string_from, CGPoint, CGRect};
    use std::cell::{Cell, RefCell};
    use std::ffi::{c_void, CStr};
    use std::sync::OnceLock;

struct Installed {
    window: WindowId,
    ns_window: Id,
    toolbar: Strong,
    delegate: Strong,
    /// `items.names` as AppKit asks for them.
    identifiers: Strong,
    items: Items,
    /// Tries left to find buttons AppKit hasn't built yet.
    retries: u32,
    /// A button wasn't there to look up (not built yet, in the overflow menu, or the toolbar
    /// hidden): lookups wait for a retry, a new layout or a new value rather than walking the
    /// window's views every turn.
    waiting: bool,
    /// The search field to give the keyboard once it can take it.
    focus: Option<Rc<str>>,
}

/// A toolbar's items, and what each control shows.
struct Items {
    slots: Vec<Slot>,
    /// Per slot: its NSToolbarItem identifier.
    names: Vec<Rc<str>>,
    /// The items that aren't spaces.
    controls: Rc<[Control]>,
    /// Per control.
    drawn: Vec<Drawn>,
}

/// What AppKit has for a control, as last applied.
#[derive(Default)]
struct Drawn {
    /// Its NSToolbarItem, once the bar has asked for it. The same one goes back in when it moves.
    item: Option<Strong>,
    /// The item's NSSearchField, or nil.
    field: Id,
    /// A search field's text, as the app last heard or set it.
    text: String,
    /// The search field has text its handler is yet to hear: AppKit sends the action a turn after
    /// the text changes.
    due: bool,
    symbol: String,
    look: Look,
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Look {
    selected: Option<bool>,
    /// The selected value last looked for a button to show on.
    asked: Option<bool>,
    enabled: Option<bool>,
    /// The segment chosen.
    index: Option<usize>,
}

impl Control {
    fn slot(&self) -> Slot {
        match &self.kind {
            Kind::Button => Slot::Button(self.id.clone()),
            Kind::Search { .. } => Slot::Search(self.id.clone()),
            Kind::Segmented { titles, .. } => Slot::Segmented(self.id.clone(), titles.clone()),
        }
    }
}

impl Items {
    fn new(list: Vec<Item>) -> Items {
        let (mut slots, mut names, mut controls) = (Vec::new(), Vec::new(), Vec::new());
        for item in list {
            let (slot, name) = match item {
                Item::FlexibleSpace => (Slot::FlexibleSpace, FLEXIBLE.into()),
                Item::Space => (Slot::Space, SPACE.into()),
                Item::Gap(width) => (Slot::Gap(width), format!("coffee.gap.{}", serial()).into()),
                Item::Control(control) => {
                    let known = (control.slot(), control.id.clone());
                    controls.push(control);
                    known
                }
            };
            slots.push(slot);
            names.push(name);
        }
        let drawn = controls.iter().map(|_| Drawn::default()).collect();
        Items { slots, names, controls: controls.into(), drawn }
    }

    /// The control that is the same item as `control`.
    fn same(&self, control: &Control) -> Option<usize> {
        let slot = control.slot();
        self.controls.iter().position(|c| c.slot() == slot)
    }

    fn find(&self, id: &str) -> Option<usize> {
        self.controls.iter().position(|c| c.id.as_ref() == id)
    }

    fn centered(&self) -> Vec<Rc<str>> {
        self.controls.iter().filter(|c| c.centered).map(|c| c.id.clone()).collect()
    }
}

struct Hooks {
    refresh: fn(&mut Cx),
    stop_waiting: fn(Option<Id>),
    inspect: fn(&mut Cx, WindowId, Option<&str>, &str) -> Option<String>,
    retire: fn(),
}

thread_local! {
    static HOOKS: Cell<Option<&'static Hooks>> = const { Cell::new(None) };
    static INSTALLED: RefCell<Vec<Installed>> = const { RefCell::new(Vec::new()) };
    /// The press the monitor took, whose release it takes too.
    static SWALLOWED: Swallow = const { Swallow(Cell::new(None)) };
    /// The local event monitor `opens_on_press` items need, retained, or nil before the first.
    static MONITOR: Cell<Id> = const { Cell::new(NIL) };
}

/// A hot update has retired this build: its press monitor stops taking clicks (it would match the
/// new build's items by their ids and swallow them), and it lets go of its toolbars, taking off a
/// window any it left there with nothing of the new build's in its place.
pub(crate) fn retire() {
    if let Some(hooks) = HOOKS.get() {
        (hooks.retire)();
    }
}

fn retire_installed() {
    let monitor = MONITOR.replace(NIL);
    // SAFETY: the monitor `install_press_monitor` added and retained, on the main thread.
    if monitor != NIL {
        unsafe {
            let _: () = class!("NSEvent").send(cold_sel(c"removeMonitor:"), (monitor,));
            crate::sys::objc::objc_release(monitor);
        }
    }
    SWALLOWED.with(|s| s.pressed(None));
    for t in INSTALLED.take() {
        // SAFETY: a window this build gave a toolbar, which the new build holds open, on the main
        // thread. Its toolbar's delegate goes with `t`, so a toolbar of ours it still shows goes too.
        unsafe {
            let shown: Id = send(t.ns_window, cold_sel(c"toolbar"), ());
            if shown == t.toolbar.id() {
                let _: () = send(t.ns_window, cold_sel(c"setToolbar:"), (NIL,));
            }
            let _: () = send(t.toolbar.id(), cold_sel(c"setDelegate:"), (NIL,));
            for drawn in &t.items.drawn {
                if let Some(item) = &drawn.item {
                    let _: () = send(item.id(), cold_sel(c"setTarget:"), (NIL,));
                }
                let _: () = send(drawn.field, cold_sel(c"setTarget:"), (NIL,));
                let _: () = send(drawn.field, cold_sel(c"setDelegate:"), (NIL,));
            }
        }
    }
}

/// The event number of the press the monitor took. A menu opened from that press tracks the mouse
/// itself and eats its release, which the monitor never sees, so every press starts over and a
/// release is taken only if it's the taken press's own.
struct Swallow(Cell<Option<isize>>);

impl Swallow {
    /// A left mouse-down: `taken` is its event number if the monitor took it.
    fn pressed(&self, taken: Option<isize>) {
        self.0.set(taken);
    }

    /// A left mouse-up numbered `number`: whether to take it.
    fn released(&self, number: isize) -> bool {
        self.0.take() == Some(number)
    }
}

const FLEXIBLE: &str = "NSToolbarFlexibleSpaceItem";
const SPACE: &str = "NSToolbarSpaceItem";
/// How often, and how many times, to look again for buttons AppKit builds on its first layout.
const RETRY: f64 = 0.05;
const RETRIES: u32 = 40;

fn serial() -> usize {
    static SERIAL: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn array(objects: impl Iterator<Item = Id>) -> Strong {
    let ids: Vec<Id> = objects.collect();
    // SAFETY: NSArray copies the `count` live objects it is given, on the main thread.
    unsafe { Strong::retain(class!("NSArray").send(cold_sel(c"arrayWithObjects:count:"), (ids.as_ptr(), ids.len()))) }
}

/// Whether the window shows `bar` as `install` set it up, holding just the items `names`.
fn as_installed(ns_window: Id, bar: Id, delegate: Id, names: &[Rc<str>]) -> bool {
    // SAFETY: the live window and its current toolbar, on the main thread.
    unsafe {
        if send::<_, Id>(ns_window, cold_sel(c"toolbar"), ()) != bar
            || send::<_, Id>(bar, cold_sel(c"delegate"), ()) != delegate
            || !send::<_, bool>(bar, cold_sel(c"isVisible"), ())
            || send::<_, usize>(bar, cold_sel(c"displayMode"), ()) != 2
            || send::<_, isize>(ns_window, cold_sel(c"toolbarStyle"), ()) != 3
            || send::<_, bool>(bar, cold_sel(c"allowsUserCustomization"), ())
        {
            return false;
        }
        let items: Id = send(bar, cold_sel(c"items"), ());
        send::<_, usize>(items, sel!("count"), ()) == names.len()
            && names.iter().enumerate().all(|(i, name)| {
                let item: Id = send(items, sel!("objectAtIndex:"), (i,));
                let actual: Id = send(item, sel!("itemIdentifier"), ());
                send(actual, sel!("isEqualToString:"), (nsstring(name),))
            })
    }
}

/// The id of the search field in window `window`'s toolbar that has the keyboard.
fn typing(window: WindowId) -> Option<Rc<str>> {
    INSTALLED.with_borrow(|bars| {
        let items = &bars.iter().find(|t| t.window == window)?.items;
        // SAFETY: a field its item keeps alive, or nil, on the main thread; asking changes nothing.
        let b = items.drawn.iter().position(|d| unsafe { send::<_, Id>(d.field, sel!("currentEditor"), ()) } != NIL)?;
        Some(items.controls[b].id.clone())
    })
}

/// Turns the toolbar the window shows into `items`, in place: AppKit keeps the bar, and every item
/// in both lists its view, its text and the keyboard. False, with nothing done, if the window
/// doesn't show a toolbar as `install` left it. `items` comes back as the old ones, whose handlers
/// drop with no borrow held: one can hold anything of the app's.
fn change(window: WindowId, ns_window: Id, items: &mut Items, typing: Option<&str>) -> bool {
    let Some((bar, delegate, names)) = INSTALLED.with_borrow(|bars| {
        bars.iter()
            .find(|t| t.window == window && t.ns_window == ns_window)
            .map(|t| (t.toolbar.clone(), t.delegate.id(), t.items.names.clone()))
    }) else {
        return false;
    };
    let bar = bar.id();
    if !as_installed(ns_window, bar, delegate, &names) {
        return false;
    }
    let Some((plan, controls, names, centered)) = INSTALLED.with_borrow_mut(|bars| {
        let t = bars.iter_mut().find(|t| t.toolbar.id() == bar)?;
        let old = &mut t.items;
        let plan = diff(&old.slots, &items.slots, typing.and_then(|id| names.iter().position(|n| n.as_ref() == id)));
        for (name, kept) in items.names.iter_mut().zip(&plan.kept) {
            if let Some(o) = *kept {
                name.clone_from(&names[o]);
            }
        }
        for (b, control) in items.controls.iter().enumerate() {
            let Some(o) = old.same(control) else { continue };
            let mut drawn = std::mem::take(&mut old.drawn[o]);
            if old.controls[o].label != control.label {
                drawn.symbol.clear();
            }
            if items.names.iter().zip(&plan.kept).any(|(name, kept)| *name == control.id && kept.is_none()) {
                (drawn.look.selected, drawn.look.asked) = (None, None);
            }
            items.drawn[b] = drawn;
        }
        t.identifiers = array(items.names.iter().map(|n| nsstring(n)));
        (t.retries, t.waiting) = (RETRIES, false);
        std::mem::swap(&mut t.items, items);
        Some((plan, t.items.controls.clone(), t.items.names.clone(), t.items.centered()))
    }) else {
        return false;
    };
    for (b, control) in controls.iter().enumerate() {
        let Some(was) = items.same(control).map(|o| &items.controls[o]) else { continue };
        let Some((item, field)) = native(bar, b) else { continue };
        // SAFETY: a live item of this bar and its field, on the main thread.
        unsafe {
            if was.label != control.label {
                let label = nsstring(&control.label);
                let _: () = send(item.id(), cold_sel(c"setLabel:"), (label,));
                let _: () = send(field, cold_sel(c"setPlaceholderString:"), (label,));
            }
            if let (Kind::Search { width: was }, Kind::Search { width }) = (&was.kind, &control.kind)
                && was != width
            {
                let _: () = send(item.id(), cold_sel(c"setPreferredWidthForSearchField:"), (*width as f64,));
            }
        }
    }
    if !plan.removed.is_empty() || plan.kept.contains(&None) {
        // SAFETY: indexes within the bar's items, which `as_installed` checked against the list the
        // plan starts from; AppKit asks the delegate for each new item as it goes in. The grouping
        // keeps its changes, and nothing else's, from animating. On the main thread.
        unsafe {
            let _: () = class!("NSAnimationContext").send(cold_sel(c"beginGrouping"), ());
            let context: Id = class!("NSAnimationContext").send(cold_sel(c"currentContext"), ());
            let _: () = send(context, cold_sel(c"setDuration:"), (0.0f64,));
            let _: () = send(context, cold_sel(c"setAllowsImplicitAnimation:"), (false,));
            for &at in &plan.removed {
                let _: () = send(bar, cold_sel(c"removeItemAtIndex:"), (at as isize,));
            }
            for (at, _) in plan.kept.iter().enumerate().filter(|(_, kept)| kept.is_none()) {
                let _: () = send(bar, cold_sel(c"insertItemWithItemIdentifier:atIndex:"), (nsstring(&names[at]), at as isize));
            }
            let _: () = class!("NSAnimationContext").send(cold_sel(c"endGrouping"), ());
        }
    }
    if items.centered() != centered {
        center(bar, &centered);
    }
    true
}

/// Keeps the items `ids` in the middle of `bar`.
fn center(bar: Id, ids: &[Rc<str>]) {
    let ids = array(ids.iter().map(|id| nsstring(id)));
    // SAFETY: an NSSet of item identifiers, which the bar copies, on the main thread.
    unsafe {
        let set: Id = class!("NSSet").send(cold_sel(c"setWithArray:"), (ids.id(),));
        let _: () = send(bar, cold_sel(c"setCenteredItemIdentifiers:"), (set,));
    }
}

/// Control `b` of toolbar `bar`: its item, kept alive, and its search field or nil.
fn native(bar: Id, b: usize) -> Option<(Strong, Id)> {
    INSTALLED.with_borrow(|bars| {
        let drawn = bars.iter().find(|t| t.toolbar.id() == bar)?.items.drawn.get(b)?;
        Some((drawn.item.clone()?, drawn.field))
    })
}

    /// Gives window `id` this toolbar, replacing any it had: AppKit's unified toolbar, icons only,
    /// its traffic lights placed as Finder's are.
    pub(crate) fn install(cx: &mut Cx, id: WindowId, toolbar: Toolbar) {
        let ns_window = cx.ns_window(id) as Id;
        if ns_window.is_null() {
            return;
        }
        HOOKS.set(Some(&Hooks {
            refresh: refresh_installed,
            stop_waiting: stop_waiting_installed,
            inspect: inspect_installed,
            retire: retire_installed,
        }));
        let mut items = Items::new(toolbar.items);
        if items.controls.iter().any(|c| c.press) {
            install_press_monitor();
        }
        let typing = typing(id);
        if !change(id, ns_window, &mut items, typing.as_deref()) {
            replace(id, ns_window, items);
        }
        if typing.is_some() && self::typing(id).is_none() {
            hand_back_first_responder(cx.ns_view(id) as Id);
        }
    }

    /// Gives the window a new NSToolbar.
    fn replace(id: WindowId, ns_window: Id, mut items: Items) {
        // SAFETY: AppKit calls on the main thread; the window is open.
        unsafe {
            let identifiers = array(items.names.iter().map(|n| nsstring(n)));
            let toolbar: Id = send(class!("NSToolbar").0, cold_sel(c"alloc"), ());
            let toolbar: Id = send(toolbar, cold_sel(c"initWithIdentifier:"), (nsstring(&format!("coffee.toolbar.{}", serial())),));
            let delegate = delegate_class().alloc_init();
            let centered = items.centered();
            let old = INSTALLED.with_borrow_mut(|bars| {
                let old = bars.iter().position(|t| t.window == id).map(|at| bars.remove(at));
                if let Some(old) = &old {
                    for (b, control) in items.controls.iter().enumerate() {
                        if let Some(o) = old.items.same(control) {
                            items.drawn[b].text.clone_from(&old.items.drawn[o].text);
                        }
                    }
                }
                bars.push(Installed {
                    window: id,
                    ns_window,
                    toolbar: Strong::own(toolbar),
                    delegate: Strong::own(delegate),
                    identifiers,
                    items,
                    retries: RETRIES,
                    waiting: false,
                    focus: old.as_ref().and_then(|t| t.focus.clone()),
                });
                old
            });
            let _: () = send(toolbar, cold_sel(c"setDelegate:"), (delegate,));
            let _: () = send(toolbar, cold_sel(c"setDisplayMode:"), (2usize,));
            let _: () = send(toolbar, cold_sel(c"setAllowsUserCustomization:"), (false,));
            if !centered.is_empty() {
                center(toolbar, &centered);
            }
            let _: () = send(ns_window, cold_sel(c"setToolbarStyle:"), (3isize,));
            let _: () = send(ns_window, cold_sel(c"setToolbar:"), (toolbar,));
            drop(old);
        }
    }

    /// Has search field `item` of window `id` take the keyboard at the next refresh that can give it.
    pub(crate) fn focus_search(id: WindowId, item: &str) {
        INSTALLED.with_borrow_mut(|bars| {
            if let Some(t) = bars.iter_mut().find(|t| t.window == id) {
                t.focus = Some(item.into());
                (t.retries, t.waiting) = (RETRIES, false);
            }
        });
    }

    /// Sets search field `item`'s text, which its handler then doesn't hear about. A field with text
    /// its handler is yet to hear keeps it: writing over it would lose what was typed, and its action.
    pub(crate) fn set_search(id: WindowId, item: &str, text: &str) {
        let field = INSTALLED.with_borrow_mut(|bars| {
            let items = &mut bars.iter_mut().find(|t| t.window == id)?.items;
            let drawn = &mut items.drawn[items.controls.iter().position(|c| c.id.as_ref() == item && matches!(c.kind, Kind::Search { .. }))?];
            if drawn.item.is_none() {
                drawn.text = text.to_string();
            }
            drawn.item.clone().map(|item| (item, drawn.field))
        });
        let Some((_item, field)) = field else { return };
        // SAFETY: a field its item, held here, keeps alive, and its editor or nil, on the main thread.
        unsafe {
            let shown = string_from(send(field, sel!("stringValue"), ()));
            let editor: Id = send(field, sel!("currentEditor"), ());
            let composing = editor != NIL && send(editor, sel!("hasMarkedText"), ());
            let kept = drawn_for(field, |drawn| {
                if (drawn.due || composing) && drawn.text != shown {
                    return true;
                }
                drawn.text = text.to_string();
                drawn.due = false;
                false
            });
            if kept == Some(false) && shown != text {
                let _: () = send(field, sel!("setStringValue:"), (nsstring(text),));
            }
        }
    }

    /// `f` of what the bar keeps for the search field `field`, if one has it.
    fn drawn_for<R>(field: Id, f: impl FnOnce(&mut Drawn) -> R) -> Option<R> {
        INSTALLED.with_borrow_mut(|bars| bars.iter_mut().flat_map(|t| &mut t.items.drawn).find(|d| d.field == field).map(f))
    }

    /// Where toolbar item `item` of window `id` is, in the window's points from its content's
    /// top-left (as `cx.pointer()` measures): what to anchor a popover to. None until AppKit has
    /// laid the toolbar out, or for an item in the overflow menu.
    pub(crate) fn item_frame(cx: &Cx, id: WindowId, item: &str) -> Option<Rect> {
        let view = cx.ns_view(id) as Id;
        let ns_window = cx.ns_window(id) as Id;
        if view.is_null() {
            return None;
        }
        let viewer = item_viewer(ns_window, item)?;
        // SAFETY: both views are in the window, on the main thread; Coffee's view is flipped.
        unsafe {
            let bounds: CGRect = send(viewer, sel!("bounds"), ());
            let r: CGRect = send(viewer, sel!("convertRect:toView:"), (bounds, view));
            Some(Rect::new(r.origin.x as f32, r.origin.y as f32, r.size.width as f32, r.size.height as f32))
        }
    }

    /// `coffee toolbar [ID [TEXT]]`: the installed toolbar's items, one a line, or item `ID` pressed
    /// as a click on it presses it, `TEXT` typed in it, or its segment number `TEXT` picked.
    #[cold]
    pub(crate) fn inspect(cx: &mut Cx, id: WindowId, pick: Option<&str>, text: &str) -> String {
        if let Some(reply) = HOOKS.get().and_then(|hooks| (hooks.inspect)(cx, id, pick, text)) {
            return reply;
        }
        match pick {
            Some(item_id) => format!("error: no toolbar item `{item_id}`\n"),
            None => "no toolbar\n".into(),
        }
    }

    #[cold]
    fn inspect_installed(cx: &mut Cx, id: WindowId, pick: Option<&str>, text: &str) -> Option<String> {
        let controls = INSTALLED.with_borrow(|i| i.iter().find(|t| t.window == id).map(|t| t.items.controls.clone()))?;
        let Some(item_id) = pick else {
            if controls.is_empty() {
                return None;
            }
            let mut out = String::new();
            for control in controls.iter() {
                item_line(&mut out, cx, id, control);
            }
            return Some(out);
        };
        let control = controls.iter().find(|c| c.id.as_ref() == item_id)?;
        if control.enabled.as_ref().is_some_and(|f| !f(cx)) {
            return Some(format!("error: toolbar item `{item_id}` is disabled\n"));
        }
        let (e, reply) = match &control.kind {
            Kind::Button => (Event::default(), format!("pressed toolbar item {item_id}\n")),
            Kind::Search { .. } => {
                set_search(id, item_id, text);
                (Event { text, phase: Phase::Changed, ..Event::default() }, format!("typed in toolbar item {item_id}\n"))
            }
            Kind::Segmented { titles, .. } => match text.parse::<usize>() {
                Ok(n) if n < titles.len() => (Event { value: n as f32, ..Event::default() }, format!("picked segment {n} of toolbar item {item_id}\n")),
                _ => return Some(format!("error: usage: toolbar {item_id} N (a segment from 0, below {})\n", titles.len())),
            },
        };
        (control.run)(&e, cx);
        cx.refresh_toolbars();
        Some(reply)
    }

    /// A click at `p` on window `id`'s toolbar: AppKit tracks clicks on its own toolbar items and
    /// sends their actions itself, so nothing is pressed here.
    pub(crate) fn click_at(_cx: &mut Cx, _id: WindowId, _p: crate::geom::Point) -> bool {
        false
    }

    /// One line of `coffee toolbar`: the item's id, the symbol it draws now or its value, what
    /// VoiceOver says, whether a button is drawn on, and where it is.
    fn item_line(out: &mut String, cx: &mut Cx, id: WindowId, control: &Control) {
        use std::fmt::Write;
        let label = &control.label;
        let _ = match &control.kind {
            Kind::Button => {
                let selected = control.selected.as_ref().is_some_and(|f| f(cx));
                let symbol = wanted_symbol(control, cx);
                write!(out, "{} symbol=\"{symbol}\" label=\"{label}\" selected={selected}", control.id)
            }
            Kind::Search { .. } => INSTALLED.with_borrow(|bars| {
                let text = bars.iter().find(|t| t.window == id).and_then(|t| Some(t.items.drawn[t.items.find(&control.id)?].text.as_str()));
                write!(out, "{} value=\"{}\" label=\"{label}\"", control.id, text.unwrap_or_default())
            }),
            Kind::Segmented { selected, .. } => write!(out, "{} value={} label=\"{label}\"", control.id, selected(cx)),
        };
        if control.enabled.as_ref().is_some_and(|f| !f(cx)) {
            out.push_str(" enabled=false");
        }
        out.push_str(" frame=");
        if let Some(r) = item_frame(cx, id, &control.id) {
            let _ = writeln!(out, "{:.1},{:.1},{:.1},{:.1}", r.x, r.y, r.w, r.h);
        } else {
            out.push_str("none\n");
        }
    }

    fn wanted_symbol<'a>(control: &'a Control, cx: &mut Cx) -> &'a str {
        match &control.alternate {
            Some((f, other)) if f(cx) => other,
            _ => &control.symbol,
        }
    }

    /// What `probe` says to show; with no probe, `rest` if the one the control had left it otherwise.
    fn wanted(probe: &Option<Check>, shown: Option<bool>, rest: bool, cx: &mut Cx) -> Option<bool> {
        match probe {
            Some(f) => Some(f(cx)),
            None => shown.filter(|&s| s != rest).map(|_| rest),
        }
    }

    /// Brings every toolbar item's look up to date with app state. Runs at the end of every turn,
    /// and allocates only when a look changed.
    pub(crate) fn refresh(cx: &mut Cx) {
        if let Some(hooks) = HOOKS.get() {
            (hooks.refresh)(cx);
        }
    }

    fn refresh_installed(cx: &mut Cx) {
        let count = INSTALLED.with(|i| {
            let mut i = i.borrow_mut();
            i.retain(|t| !cx.ns_window(t.window).is_null());
            i.len()
        });
        for n in 0..count {
            let Some((window, ns_window, controls, waiting)) =
                INSTALLED.with_borrow(|i| i.get(n).map(|t| (t.window, t.ns_window, t.items.controls.clone(), t.waiting)))
            else {
                continue;
            };
            let mut missing = false;
            for (b, control) in controls.iter().enumerate() {
                let Some((item, field, shown)) =
                    INSTALLED.with_borrow(|i| i.get(n).and_then(|t| t.items.drawn.get(b)).map(|d| (d.item.clone(), d.field, d.look)))
                else {
                    continue;
                };
                let Some(item) = item else {
                    missing |= !waiting;
                    continue;
                };
                let mut now = shown;
                match &control.kind {
                    Kind::Button => {
                        let symbol = wanted_symbol(control, cx);
                        let stale = INSTALLED.with_borrow_mut(|i| {
                            let drawn = &mut i[n].items.drawn[b].symbol;
                            let stale = drawn != symbol;
                            if stale {
                                drawn.clear();
                                drawn.push_str(symbol);
                            }
                            stale
                        });
                        if stale {
                            // SAFETY: a live item of the bar, on the main thread.
                            unsafe {
                                let _: () = send(item.id(), sel!("setImage:"), (symbol_image(symbol, nsstring(&control.label)),));
                            }
                        }
                        let selected = wanted(&control.selected, shown.selected, false, cx);
                        if should_look(selected, shown.selected, shown.asked, waiting) {
                            match item_button(ns_window, &control.id) {
                                Some(button) => {
                                    set_selected(button, selected == Some(true));
                                    now.selected = selected;
                                }
                                None => missing = true,
                            }
                            now.asked = selected;
                        }
                    }
                    Kind::Search { .. } => {}
                    Kind::Segmented { titles, selected } => {
                        let index = selected(cx);
                        if shown.index != Some(index) {
                            let native = if index < titles.len() { index as isize } else { -1 };
                            // SAFETY: a live item of the bar, whose view is its NSSegmentedControl,
                            // on the main thread.
                            unsafe {
                                let view: Id = send(item.id(), sel!("view"), ());
                                let _: () = send(view, sel!("setSelectedSegment:"), (native,));
                            }
                            now.index = Some(index);
                        }
                    }
                }
                let enabled = wanted(&control.enabled, shown.enabled, true, cx);
                if let Some(on) = enabled
                    && enabled != shown.enabled
                {
                    // SAFETY: a live item of the bar and its search field or nil, on the main thread.
                    unsafe {
                        let _: () = send(item.id(), sel!("setAutovalidates:"), (false,));
                        let _: () = send(item.id(), sel!("setEnabled:"), (on,));
                        let _: () = send(field, sel!("setEnabled:"), (on,));
                    }
                    if field != NIL && !on {
                        hand_back_first_responder(cx.ns_view(window) as Id);
                    }
                    now.enabled = enabled;
                }
                if now != shown {
                    INSTALLED.with_borrow_mut(|i| {
                        if let Some(drawn) = i.get_mut(n).and_then(|t| t.items.drawn.get_mut(b)) {
                            drawn.look = now;
                        }
                    });
                }
            }
            if !waiting {
                missing |= !give_focus(n);
            }
            let retry = missing
                && INSTALLED.with(|i| {
                    let mut i = i.borrow_mut();
                    let t = &mut i[n];
                    t.waiting = true;
                    t.retries = t.retries.saturating_sub(1);
                    if t.retries == 0 {
                        t.focus = None;
                    }
                    t.retries > 0
                });
            if retry {
                crate::sys::dispatch_main_after(RETRY, || {
                    crate::task::with_cx(|cx| {
                        stop_waiting(None);
                        cx.refresh_toolbars();
                    })
                });
            }
        }
    }

/// Gives the keyboard to the search field toolbar `n` is to focus. False if it can't take it yet.
fn give_focus(n: usize) -> bool {
    let Some((item, field)) = INSTALLED.with_borrow(|i| {
        let t = i.get(n)?;
        let drawn = &t.items.drawn[t.items.find(t.focus.as_ref()?)?];
        Some((drawn.item.clone(), drawn.field))
    }) else {
        INSTALLED.with_borrow_mut(|i| i[n].focus = None);
        return true;
    };
    let Some(item) = item else { return false };
    // SAFETY: a live item and its search field, or nil for a button, on the main thread.
    let done = field == NIL || unsafe {
        let editor: Id = send(field, sel!("currentEditor"), ());
        if editor != NIL {
            let _: () = send(editor, sel!("selectAll:"), (NIL,));
            true
        } else {
            if send::<_, Id>(field, sel!("window"), ()) != NIL {
                let _: () = send(field, sel!("selectText:"), (NIL,));
            }
            let taken = || send::<_, Id>(field, sel!("currentEditor"), ()) != NIL;
            if !taken() && send(item.id(), sel!("isVisible"), ()) {
                let _: () = send(item.id(), sel!("beginSearchInteraction"), ());
            }
            taken()
        }
    };
    if done {
        INSTALLED.with_borrow_mut(|i| i[n].focus = None);
    }
    done
}

/// Whether to find an item's button to show `selected` on it: only when it isn't shown yet, and,
/// while lookups wait, only for a value not already looked for.
fn should_look(selected: Option<bool>, shown: Option<bool>, asked: Option<bool>, waiting: bool) -> bool {
    selected.is_some() && selected != shown && (!waiting || selected != asked)
}

/// Lets a toolbar's lookups run again: `window`'s after it lays out anew (a resize), or every
/// toolbar's for a retry.
pub(crate) fn stop_waiting(window: Option<Id>) {
    if let Some(hooks) = HOOKS.get() {
        (hooks.stop_waiting)(window);
    }
}

fn stop_waiting_installed(window: Option<Id>) {
    INSTALLED.with(|i| {
        for t in i.borrow_mut().iter_mut().filter(|t| window.is_none_or(|w| w == t.ns_window)) {
            if window.is_some() && t.waiting {
                t.retries = RETRIES;
            }
            t.waiting = false;
        }
    });
}

/// Runs the handler of toolbar `toolbar`'s button `id`.
fn run_item(toolbar: Id, id: &str) {
    let run = INSTALLED.with_borrow(|i| {
        let items = &i.iter().find(|t| t.toolbar.id() == toolbar)?.items;
        Some(items.controls[items.find(id)?].run.clone())
    });
    if let Some(run) = run {
        crate::task::with_cx(move |cx| run(&Event::default(), cx));
    }
}

/// Runs the handler of the search field `field` with its text: `Changed` only for text it hasn't
/// been told, since a field sends its action again as an edit ends.
fn typed(field: Id, phase: Phase, text: String) {
    let run = INSTALLED.with_borrow_mut(|i| {
        i.iter_mut().find_map(|t| {
            let b = t.items.drawn.iter().position(|d| d.field == field)?;
            let drawn = &mut t.items.drawn[b];
            drawn.due = false;
            let told = &mut drawn.text;
            if phase == Phase::Changed && *told == text {
                return None;
            }
            told.clone_from(&text);
            Some(t.items.controls[b].run.clone())
        })
    });
    if let Some(run) = run {
        crate::task::with_cx(move |cx| run(&Event { text: &text, phase, ..Event::default() }, cx));
    }
}

/// Runs the handler of the segmented control `view` with segment `index`, which it now shows.
fn picked(view: Id, index: usize) {
    let run = INSTALLED.with_borrow_mut(|i| {
        i.iter_mut().find_map(|t| {
            // SAFETY: the live items of the bar, on the main thread.
            let shows = |item: &Strong| unsafe { send::<_, Id>(item.id(), sel!("view"), ()) == view };
            let b = t.items.controls.iter().zip(&t.items.drawn).position(|(c, d)| {
                matches!(c.kind, Kind::Segmented { .. }) && d.item.as_ref().is_some_and(shows)
            })?;
            t.items.drawn[b].look.index = Some(index);
            Some(t.items.controls[b].run.clone())
        })
    });
    if let Some(run) = run {
        crate::task::with_cx(move |cx| run(&Event { value: index as f32, ..Event::default() }, cx));
    }
}

pub(crate) fn cold_sel(name: &CStr) -> Sel {
    // SAFETY: name is NUL-terminated; the runtime owns the interned selector.
    Sel(unsafe { crate::sys::objc::sel_registerName(name.as_ptr()) })
}

/// Install the delegate's methods once, with the ABI of each callback beside its name.
#[inline(never)]
pub(crate) fn register_delegate(mut builder: ClassBuilder, methods: &[(&CStr, *const c_void, &CStr)]) -> Class {
    for &(name, imp, types) in methods {
        builder = builder.method(cold_sel(name), imp, types);
    }
    builder.register()
}

fn delegate_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    let cls = *CLASS.get_or_init(|| {
        extern "C" fn identifiers(_: Id, _: Sel, toolbar: Id) -> Id {
            let ids = INSTALLED.with_borrow(|bars| bars.iter().find(|t| t.toolbar.id() == toolbar).map(|t| t.identifiers.id()));
            // SAFETY: a borrowed, immutable NSArray held by the live toolbar's delegate state.
            ids.unwrap_or_else(|| unsafe { class!("NSArray").send(sel!("array"), ()) })
        }
        extern "C" fn item_for(_: Id, _: Sel, toolbar: Id, ident: Id, inserted: bool) -> Id {
            let name = string_from(ident);
            let Some((slot, controls)) = INSTALLED.with_borrow(|bars| {
                let items = &bars.iter().find(|t| t.toolbar.id() == toolbar)?.items;
                Some((items.slots[items.names.iter().position(|n| n.as_ref() == name)?].clone(), items.controls.clone()))
            }) else {
                return NIL;
            };
            if let Slot::Gap(width) = slot {
                return gap(ident, width);
            }
            let Some(b) = controls.iter().position(|c| c.id.as_ref() == name) else { return NIL };
            if inserted && let Some((item, _)) = native(toolbar, b) {
                return item.id();
            }
            let text = INSTALLED.with_borrow(|bars| bars.iter().find(|t| t.toolbar.id() == toolbar).map(|t| t.items.drawn[b].text.clone()));
            let (item, field) = build(ident, &controls[b], &text.unwrap_or_default());
            if inserted {
                INSTALLED.with_borrow_mut(|bars| {
                    if let Some(t) = bars.iter_mut().find(|t| t.toolbar.id() == toolbar) {
                        let drawn = &mut t.items.drawn[b];
                        (drawn.item, drawn.field) = (Some(Strong::retain(item)), field);
                        drawn.symbol.clone_from(&controls[b].symbol);
                    }
                });
            }
            item
        }
        let builder = ClassBuilder::new(c"CoffeeToolbarDelegate", class!("NSObject"));
        register_delegate(builder, &[
            (c"toolbarDefaultItemIdentifiers:", identifiers as *const c_void, c"@@:@"),
            (c"toolbarAllowedItemIdentifiers:", identifiers as *const c_void, c"@@:@"),
            (c"toolbar:itemForItemIdentifier:willBeInsertedIntoToolbar:", item_for as *const c_void, c"@@:@@B"),
        ]).0 as usize
    });
    Class(cls as Id)
}

/// A new, autoreleased item for `control`, and its search field or nil.
fn build(ident: Id, control: &Control, text: &str) -> (Id, Id) {
    let label = nsstring(&control.label);
    // SAFETY: NSToolbarItem setup with the documented types, on the main thread; the item is
    // returned autoreleased, as the delegate method's contract says.
    unsafe {
        let new = |class: Class| -> Id {
            let item: Id = send(send(class.0, sel!("alloc"), ()), sel!("initWithItemIdentifier:"), (ident,));
            send(item, sel!("autorelease"), ())
        };
        let mut field = NIL;
        let item = match &control.kind {
            Kind::Button => {
                let item = new(class!("NSToolbarItem"));
                let _: () = send(item, sel!("setBordered:"), (true,));
                let _: () = send(item, sel!("setImage:"), (symbol_image(&control.symbol, label),));
                let _: () = send(item, sel!("setTarget:"), (target(),));
                let _: () = send(item, sel!("setAction:"), (sel!("coffeeToolbar:"),));
                item
            }
            Kind::Search { width } => {
                let item = new(class!("NSSearchToolbarItem"));
                let own = Strong::own(class!("NSSearchField").alloc_init());
                field = own.id();
                let _: () = send(field, cold_sel(c"setPlaceholderString:"), (label,));
                let _: () = send(field, cold_sel(c"setStringValue:"), (nsstring(text),));
                let _: () = send(field, cold_sel(c"setSendsSearchStringImmediately:"), (true,));
                let _: () = send(field, cold_sel(c"setSendsWholeSearchString:"), (false,));
                let _: () = send(field, cold_sel(c"setTarget:"), (target(),));
                let _: () = send(field, cold_sel(c"setAction:"), (cold_sel(c"coffeeSearch:"),));
                let _: () = send(field, cold_sel(c"setDelegate:"), (target(),));
                let _: () = send(item, cold_sel(c"setSearchField:"), (field,));
                let _: () = send(item, cold_sel(c"setPreferredWidthForSearchField:"), (*width as f64,));
                item
            }
            Kind::Segmented { titles, .. } => {
                let titles = array(titles.iter().map(|t| nsstring(t)));
                let view: Id = class!("NSSegmentedControl").send(
                    cold_sel(c"segmentedControlWithLabels:trackingMode:target:action:"),
                    (titles.id(), 0isize, target(), cold_sel(c"coffeeSegment:")),
                );
                let _: () = send(view, cold_sel(c"setSegmentDistribution:"), (0isize,));
                let item = new(class!("NSToolbarItem"));
                let _: () = send(item, cold_sel(c"setView:"), (view,));
                item
            }
        };
        let _: () = send(item, sel!("setLabel:"), (label,));
        (item, field)
    }
}

/// A new, autoreleased item that is `width` points of nothing.
fn gap(ident: Id, width: f32) -> Id {
    // SAFETY: a plain view held to a size by its own constraints, on the main thread; the item
    // keeps it, and is returned autoreleased.
    unsafe {
        let item: Id = send(send(class!("NSToolbarItem").0, cold_sel(c"alloc"), ()), cold_sel(c"initWithItemIdentifier:"), (ident,));
        let view = Strong::own(class!("NSView").alloc_init());
        let _: () = send(view.id(), cold_sel(c"setTranslatesAutoresizingMaskIntoConstraints:"), (false,));
        for (anchor, length) in [(c"widthAnchor", width as f64), (c"heightAnchor", 1.0)] {
            let anchor: Id = send(view.id(), cold_sel(anchor), ());
            let constraint: Id = send(anchor, cold_sel(c"constraintEqualToConstant:"), (length,));
            let _: () = send(constraint, cold_sel(c"setActive:"), (true,));
        }
        let _: () = send(item, cold_sel(c"setView:"), (view.id(),));
        let _: () = send(item, cold_sel(c"setBordered:"), (false,));
        send(item, cold_sel(c"autorelease"), ())
    }
}

/// The object every item's action goes to, and every search field's delegate: `coffeeToolbar:`
/// runs a button's handler, `coffeeSearch:` a field's as its text changes, and `coffeeSegment:` a
/// segmented control's. `controlTextDidChange:` only notes that a field's action is on its way.
fn target() -> Id {
    static TARGET: OnceLock<usize> = OnceLock::new();
    *TARGET.get_or_init(|| {
        extern "C" fn clicked(_: Id, _: Sel, item: Id) {
            // SAFETY: the NSToolbarItem that sent the action, on the main thread.
            let (toolbar, id): (Id, String) = unsafe { (send(item, sel!("toolbar"), ()), string_from(send(item, sel!("itemIdentifier"), ()))) };
            run_item(toolbar, &id);
        }
        extern "C" fn searched(_: Id, _: Sel, field: Id) {
            // SAFETY: the NSSearchField that sent the action, on the main thread.
            typed(field, Phase::Changed, unsafe { string_from(send(field, sel!("stringValue"), ())) });
        }
        extern "C" fn changed(_: Id, _: Sel, note: Id) {
            // SAFETY: the notification's object is the NSSearchField that changed, on the main thread.
            let (field, text) = unsafe {
                let field: Id = send(note, sel!("object"), ());
                (field, string_from(send(field, sel!("stringValue"), ())))
            };
            drawn_for(field, |drawn| drawn.due = drawn.text != text);
        }
        extern "C" fn ended(_: Id, _: Sel, note: Id) {
            // SAFETY: as above.
            let field: Id = unsafe { send(note, sel!("object"), ()) };
            drawn_for(field, |drawn| drawn.due = false);
        }
        extern "C" fn on_command(_: Id, _: Sel, field: Id, editor: Id, command: Sel) -> bool {
            if command == sel!("insertNewline:") {
                // SAFETY: the field editor's `string`, on the main thread.
                typed(field, Phase::Ended, unsafe { string_from(send(editor, sel!("string"), ())) });
            }
            false
        }
        extern "C" fn segment(_: Id, _: Sel, view: Id) {
            // SAFETY: the NSSegmentedControl that sent the action, on the main thread.
            let index: isize = unsafe { send(view, sel!("selectedSegment"), ()) };
            if index >= 0 {
                picked(view, index as usize);
            }
        }
        let builder = ClassBuilder::new(c"CoffeeToolbarTarget", class!("NSObject"));
        register_delegate(builder, &[
            (c"coffeeToolbar:", clicked as *const c_void, c"v@:@"),
            (c"coffeeSearch:", searched as *const c_void, c"v@:@"),
            (c"controlTextDidChange:", changed as *const c_void, c"v@:@"),
            (c"controlTextDidEndEditing:", ended as *const c_void, c"v@:@"),
            (c"control:textView:doCommandBySelector:", on_command as *const c_void, c"B@:@@:"),
            (c"coffeeSegment:", segment as *const c_void, c"v@:@"),
        ]).alloc_init() as usize
    }) as Id
}

fn symbol_image(symbol: &str, label: Id) -> Id {
    // SAFETY: an NSImage class method, on the main thread; nil for an unknown symbol.
    unsafe {
        class!("NSImage").send(
            sel!("imageWithSystemSymbolName:accessibilityDescription:"),
            (nsstring(symbol), label),
        )
    }
}

/// The view AppKit shows toolbar item `id` in: a private `NSToolbarItemViewer` in the frame view.
fn item_viewer(ns_window: Id, id: &str) -> Option<Id> {
    fn find(view: Id, id: Id) -> Option<Id> {
        // SAFETY: walking the window's own view tree, on the main thread.
        unsafe {
            let has_item: bool = send(view, sel!("respondsToSelector:"), (sel!("item"),));
            if has_item && is_item_viewer(view) {
                let item: Id = send(view, sel!("item"), ());
                let ident: Id = send(item, sel!("itemIdentifier"), ());
                if send::<_, bool>(ident, sel!("isEqualToString:"), (id,)) {
                    return Some(view);
                }
            }
            let subviews: Id = send(view, sel!("subviews"), ());
            let count: usize = send(subviews, sel!("count"), ());
            (0..count).find_map(|i| find(send(subviews, sel!("objectAtIndex:"), (i,)), id))
        }
    }
    // SAFETY: as above.
    let frame: Id = unsafe {
        let content: Id = send(ns_window, sel!("contentView"), ());
        if content == NIL {
            return None;
        }
        send(content, sel!("superview"), ())
    };
    if frame == NIL { None } else { find(frame, nsstring(id)) }
}

/// Whether `view` is AppKit's private toolbar item viewer: by class where AppKit has one by that
/// name, else by name, without allocating either way on the common path.
fn is_item_viewer(view: Id) -> bool {
    static VIEWER: OnceLock<usize> = OnceLock::new();
    // SAFETY: a runtime class lookup and NSObject messages, on the main thread.
    unsafe {
        let class = *VIEWER.get_or_init(|| crate::sys::objc::objc_getClass(c"NSToolbarItemViewer".as_ptr()) as usize);
        if class != 0 {
            return send(view, sel!("isKindOfClass:"), (class as Id,));
        }
        string_from(send(view, sel!("className"), ())).contains("ToolbarItemViewer")
    }
}

/// The button AppKit draws item `id` with, once it has built it.
fn item_button(ns_window: Id, id: &str) -> Option<Id> {
    let viewer = item_viewer(ns_window, id)?;
    // SAFETY: the viewer's own subviews, on the main thread.
    unsafe {
        let subviews: Id = send(viewer, sel!("subviews"), ());
        let count: usize = send(subviews, sel!("count"), ());
        (0..count).map(|i| send::<_, Id>(subviews, sel!("objectAtIndex:"), (i,))).find(|&v| {
            let button: bool = send(v, sel!("isKindOfClass:"), (class!("NSButton").0,));
            button
        })
    }
}

/// Holds a toolbar button on or off, which draws it on the accent fill. A push-on-push-off button
/// would flip itself on each click, so the toolbar's button class gets a `setNextState` that does
/// nothing: set on the class, since AppKit asserts on a subclass it hasn't seen.
fn set_selected(button: Id, on: bool) {
    static STEADY: OnceLock<()> = OnceLock::new();
    STEADY.get_or_init(|| {
        extern "C" fn stay(_: Id, _: Sel) {}
        // SAFETY: adds a method to AppKit's toolbar button class, if it exists, once.
        unsafe {
            let class = crate::sys::objc::objc_getClass(c"NSToolbarButton".as_ptr());
            if !class.is_null() {
                crate::sys::objc::class_addMethod(class, cold_sel(c"setNextState"), stay as *const c_void, c"v@:".as_ptr());
            }
        }
    });
    // SAFETY: an NSButton, on the main thread.
    unsafe {
        let _: () = send(button, sel!("setButtonType:"), (1usize,));
        let _: () = send(button, sel!("setState:"), (on as isize,));
    }
}

/// Takes the presses on `opens_on_press` items before the toolbar sees them, and their releases.
fn install_press_monitor() {
    if MONITOR.get() != NIL || crate::task::retired() {
        return;
    }
    unsafe extern "C" fn pressed(_: *const ReturningBlock, event: Id) -> Id {
        press(event)
    }
    static BLOCK: ReturningBlock = ReturningBlock::new(pressed);
    // SAFETY: a global block AppKit keeps until the monitor is removed, on the main thread; the
    // monitor is retained for `retire` to remove.
    unsafe {
        let mask: u64 = (1 << 1) | (1 << 2);
        let monitor: Id = class!("NSEvent").send(cold_sel(c"addLocalMonitorForEventsMatchingMask:handler:"), (mask, BLOCK.as_ptr()));
        MONITOR.set(crate::sys::objc::objc_retain(monitor));
    }
}

/// The monitor's handler: the event to let through, or nil to take it.
fn press(event: Id) -> Id {
    if crate::task::retired() {
        return event;
    }
    // SAFETY: the NSEvent AppKit is dispatching, on the main thread.
    unsafe {
        let kind: usize = send(event, sel!("type"), ());
        let number: isize = send(event, sel!("eventNumber"), ());
        if kind == 2 {
            return if SWALLOWED.with(|s| s.released(number)) { NIL } else { event };
        }
        SWALLOWED.with(|s| s.pressed(None));
        let window: Id = send(event, sel!("window"), ());
        let key: bool = window != NIL && send(window, sel!("isKeyWindow"), ());
        if !key {
            return event;
        }
        let presses = INSTALLED.with(|i| {
            i.borrow()
                .iter()
                .find(|t| t.ns_window == window)
                .map(|t| (t.toolbar.id(), t.items.controls.clone()))
        });
        let Some((toolbar, controls)) = presses else { return event };
        let at: CGPoint = send(event, sel!("locationInWindow"), ());
        for (b, button) in controls.iter().enumerate().filter(|(_, c)| c.press) {
            let Some(viewer) = item_viewer(window, &button.id) else { continue };
            let p: CGPoint = send(viewer, sel!("convertPoint:fromView:"), (at, NIL));
            let r: CGRect = send(viewer, sel!("bounds"), ());
            let inside = p.x >= r.origin.x && p.x < r.origin.x + r.size.width && p.y >= r.origin.y && p.y < r.origin.y + r.size.height;
            if inside {
                let greyed = INSTALLED.with_borrow(|i| i.iter().any(|t| t.toolbar.id() == toolbar && t.items.drawn[b].look.enabled == Some(false)));
                if greyed {
                    return event;
                }
                SWALLOWED.with(|s| s.pressed(Some(number)));
                run_item(toolbar, &button.id);
                return NIL;
            }
        }
        event
    }
}
}

#[cfg(target_os = "macos")]
pub(crate) use appkit::*;
#[cfg(target_os = "ios")]
mod uikit {
    use super::*;
    use crate::sys::objc::{send, Class, ClassBuilder, Id, Sel, Strong, NIL};
    use crate::sys::{nsstring, CGRect};
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::sync::OnceLock;

    /// `UIBarButtonItemStylePlain`, and the system items for a flexible and a fixed space.
    const PLAIN: isize = 0;
    const SYSTEM_FLEXIBLE_SPACE: isize = 5;
    const SYSTEM_FIXED_SPACE: isize = 6;
    /// What a space hands UIKit: no target, and a null action.
    const NO_ACTION: Sel = Sel(std::ptr::null());
    /// The tag a space carries: below every button's, so `tag >= 0` names a button and nothing else. A
    /// bar button item's `tag` is `0` unless one is set, so a space left at `0` would answer for button 0.
    const NO_BUTTON: isize = -1;
    /// A bar's height under the safe area, and the width a fixed space takes.
    const BAR_HEIGHT: f64 = 44.0;
    const SPACE_WIDTH: f64 = 8.0;

    /// `UIEdgeInsets`: four CGFloats, top first.
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct EdgeInsets {
        top: f64,
        left: f64,
        bottom: f64,
        right: f64,
    }

    /// A toolbar on screen: a `UIToolbar` under the window's top safe area, its items the app's.
    struct Installed {
        window: WindowId,
        /// The Coffee view the bar sits over.
        view: Id,
        bar: Strong,
        /// The bar's items, spaces included, in the app's order.
        items: Vec<Strong>,
        /// The buttons, for their look and their handlers.
        buttons: Vec<Control>,
        /// Per button: whether it's drawn selected, showing its alternate symbol and enabled, as last
        /// applied.
        shown: Vec<(Option<bool>, Option<bool>, Option<bool>)>,
        /// The bar's frame as last written, so a resize is one write and no more.
        frame: CGRect,
    }

    thread_local! {
        static INSTALLED: RefCell<Vec<Installed>> = const { RefCell::new(Vec::new()) };
    }

    /// Gives window `id` this toolbar: a native bar pinned under the top safe area of its view. No
    /// items takes the bar away, so an app shows and hides a native bar by handing it an empty one.
    /// The bar has buttons and spaces, and leaves out the rest.
    pub(crate) fn install(cx: &mut Cx, id: WindowId, mut toolbar: Toolbar) {
        toolbar.items.retain(|item| match item {
            Item::Gap(_) => false,
            Item::Control(c) => matches!(c.kind, Kind::Button),
            Item::FlexibleSpace | Item::Space => true,
        });
        if toolbar.items.is_empty() {
            let old = INSTALLED.with_borrow_mut(|i| i.iter().position(|t| t.window == id).map(|at| i.remove(at)));
            if let Some(old) = old {
                // SAFETY: the bar `install` added to the window's view, which is still open, on the
                // main thread; a view of the window's own is kept by its superview.
                unsafe {
                    let _: () = send(old.bar.id(), sel!("removeFromSuperview"), ());
                }
            }
            return;
        }
        let view = cx.ns_view(id) as Id;
        if view.is_null() {
            return;
        }
        let mut items: Vec<Strong> = Vec::new();
        let mut buttons: Vec<Control> = Vec::new();
        let mut entries: Vec<Id> = Vec::new();
        // SAFETY: class and instance messages with the documented types, on the main thread.
        unsafe {
            for item in toolbar.items {
                let entry: Strong = match item {
                    Item::FlexibleSpace => {
                        let entry: Id = send(class!("UIBarButtonItem").0, sel!("alloc"), ());
                        let entry: Id = send(entry, sel!("initWithBarButtonSystemItem:target:action:"), (SYSTEM_FLEXIBLE_SPACE, NIL, NO_ACTION));
                        let _: () = send(entry, sel!("setTag:"), (NO_BUTTON,));
                        Strong::own(entry)
                    }
                    Item::Space => {
                        let entry: Id = send(class!("UIBarButtonItem").0, sel!("alloc"), ());
                        let entry: Id = send(entry, sel!("initWithBarButtonSystemItem:target:action:"), (SYSTEM_FIXED_SPACE, NIL, NO_ACTION));
                        let _: () = send(entry, sel!("setTag:"), (NO_BUTTON,));
                        let _: () = send(entry, sel!("setWidth:"), (SPACE_WIDTH,));
                        Strong::own(entry)
                    }
                    Item::Gap(_) => continue,
                    Item::Control(button) => {
                        let image = symbol_image(&button.symbol);
                        let entry: Id = send(class!("UIBarButtonItem").0, sel!("alloc"), ());
                        let entry: Id = send(entry, sel!("initWithImage:style:target:action:"), (image, PLAIN, target(), sel!("coffeeToolbar:")));
                        let _: () = send(entry, sel!("setTag:"), (buttons.len() as isize,));
                        let _: () = send(entry, sel!("setAccessibilityLabel:"), (nsstring(&button.label),));
                        buttons.push(button);
                        Strong::own(entry)
                    }
                };
                entries.push(entry.id());
                items.push(entry);
            }
            let count = buttons.len();
            let bar: Id = send(class!("UIToolbar").0, sel!("alloc"), ());
            let bar: Id = send(bar, sel!("initWithFrame:"), (CGRect::default(),));
            let _: () = send(bar, sel!("setAutoresizingMask:"), (2usize,));
            let array: Id = send(class!("NSArray").0, sel!("arrayWithObjects:count:"), (entries.as_ptr(), entries.len()));
            let _: () = send(bar, sel!("setItems:animated:"), (array, false));
            let _: () = send(view, sel!("addSubview:"), (bar,));
            let old = INSTALLED.with_borrow_mut(|i| {
                let at = i.iter().position(|t| t.window == id);
                let old = at.map(|at| i.remove(at));
                i.push(Installed { window: id, view, bar: Strong::own(bar), items, buttons, shown: vec![(None, None, None); count], frame: CGRect::default() });
                old
            });
            if let Some(old) = old {
                let _: () = send(old.bar.id(), sel!("removeFromSuperview"), ());
            }
        }
        place(id);
    }

    /// Puts window `id`'s bar under its view's top safe area, and keeps it there.
    fn place(window: WindowId) {
        // SAFETY: two live views of the window, on the main thread.
        unsafe {
            let changed = INSTALLED.with_borrow_mut(|i| {
                let t = i.iter_mut().find(|t| t.window == window)?;
                let bounds: CGRect = send(t.view, sel!("bounds"), ());
                let insets: EdgeInsets = send(t.view, sel!("safeAreaInsets"), ());
                let wanted = CGRect::new(0.0, insets.top, bounds.size.width, BAR_HEIGHT);
                (t.frame != wanted).then(|| {
                    t.frame = wanted;
                    (t.bar.id(), wanted)
                })
            });
            if let Some((bar, frame)) = changed {
                let _: () = send(bar, sel!("setFrame:"), (frame,));
                if frame.size.width > 0.0 {
                    let _: () = send(bar, sel!("layoutIfNeeded"), ());
                }
            }
        }
    }

    /// Where toolbar item `item` of window `id` is, in the window's points from its top-left.
    pub(crate) fn item_frame(cx: &Cx, id: WindowId, item: &str) -> Option<Rect> {
        let view = cx.ns_view(id) as Id;
        if view.is_null() {
            return None;
        }
        let bar_item = INSTALLED.with_borrow(|i| {
            let t = i.iter().find(|t| t.window == id)?;
            let index = t.buttons.iter().position(|b| b.id.as_ref() == item)?;
            t.entry_of(index)
        })?;
        // SAFETY: `valueForKey:` and `convertRect:toView:` on live objects, on the main thread; a bar
        // button item's view is where the bar draws it.
        unsafe {
            let drawn: Id = send(bar_item, sel!("valueForKey:"), (nsstring("view"),));
            if drawn == NIL {
                return None;
            }
            let bounds: CGRect = send(drawn, sel!("bounds"), ());
            let r: CGRect = send(drawn, sel!("convertRect:toView:"), (bounds, view));
            Some(Rect::new(r.origin.x as f32, r.origin.y as f32, r.size.width as f32, r.size.height as f32))
        }
    }

    /// The bar has no search field.
    pub(crate) fn focus_search(_id: WindowId, _item: &str) {}

    /// The bar has no search field.
    pub(crate) fn set_search(_id: WindowId, _item: &str, _text: &str) {}

    /// `coffee toolbar [ID]`: the installed bar's buttons, one a line, or button `ID` pressed as a
    /// tap presses it.
    pub(crate) fn inspect(cx: &mut Cx, id: WindowId, pick: Option<&str>, _text: &str) -> String {
        let buttons = INSTALLED.with_borrow(|i| i.iter().find(|t| t.window == id).map(|t| t.buttons.clone())).unwrap_or_default();
        let Some(item_id) = pick else {
            if buttons.is_empty() {
                return "no toolbar\n".into();
            }
            let mut out = String::new();
            for button in &buttons {
                out += &item_line(cx, id, button);
            }
            return out;
        };
        let Some(button) = buttons.iter().find(|b| b.id.as_ref() == item_id) else {
            return format!("error: no toolbar item `{item_id}`\n");
        };
        if button.enabled.as_ref().is_some_and(|f| !f(cx)) {
            return format!("error: toolbar item `{item_id}` is disabled\n");
        }
        (button.run)(&Event::default(), cx);
        cx.refresh_toolbars();
        format!("pressed toolbar item {item_id}\n")
    }

    /// A click at `p` on window `id`: whether the bar took it, pressing the item it landed on, or
    /// nothing when it landed on the bar's own space, which is over the app's content. False when
    /// `p` isn't on the bar, so the click goes on to the app under it.
    pub(crate) fn click_at(cx: &mut Cx, id: WindowId, p: crate::geom::Point) -> bool {
        let Some((buttons, frame)) =
            INSTALLED.with_borrow(|i| i.iter().find(|t| t.window == id).map(|t| (t.buttons.clone(), t.frame)))
        else {
            return false;
        };
        let mut pressed = None;
        for button in &buttons {
            if item_frame(cx, id, &button.id).is_some_and(|r| r.contains(p)) {
                pressed = Some(button);
                break;
            }
        }
        if let Some(button) = pressed {
            if button.enabled.as_ref().is_none_or(|f| f(cx)) {
                (button.run)(&Event::default(), cx);
            }
            cx.refresh_toolbars();
            return true;
        }
        let bar = Rect::new(frame.origin.x as f32, frame.origin.y as f32, frame.size.width as f32, frame.size.height as f32);
        bar.contains(p)
    }

    /// One line of `coffee toolbar`: the button's id, the symbol the bar draws for it now, what
    /// VoiceOver says, whether it is drawn on, and where it is.
    fn item_line(cx: &mut Cx, id: WindowId, button: &Control) -> String {
        let selected = match &button.selected {
            Some(f) => f(cx),
            None => false,
        };
        let mut symbol = button.symbol.clone();
        if let Some((f, other)) = &button.alternate
            && f(cx)
        {
            symbol = other.clone();
        }
        let frame = match item_frame(cx, id, &button.id) {
            Some(r) => format!("{:.1},{:.1},{:.1},{:.1}", r.x, r.y, r.w, r.h),
            None => "none".to_string(),
        };
        let enabled = if button.enabled.as_ref().is_some_and(|f| !f(cx)) { " enabled=false" } else { "" };
        format!("{} symbol=\"{}\" label=\"{}\" selected={}{} frame={}\n", button.id, symbol, button.label, selected, enabled, frame)
    }

    /// Brings every item's look up to date with app state: the accent tint for a selected item, the
    /// alternate symbol where one says so, and grey for one that isn't enabled.
    pub(crate) fn refresh(cx: &mut Cx) {
        INSTALLED.with_borrow_mut(|i| i.retain(|t| cx.windows.get(t.window.0 as usize).is_some()));
        let windows: Vec<WindowId> = INSTALLED.with_borrow(|i| i.iter().map(|t| t.window).collect());
        for window in windows {
            place(window);
            let Some((buttons, shown)) = INSTALLED.with_borrow(|i| i.iter().find(|t| t.window == window).map(|t| (t.buttons.clone(), t.shown.clone()))) else {
                continue;
            };
            for (b, button) in buttons.iter().enumerate() {
                let selected = button.selected.as_ref().map(|f| f(cx));
                let alternate = button.alternate.as_ref().map(|(f, _)| f(cx));
                let mut now = shown[b];
                if alternate.is_some() && alternate != shown[b].1 {
                    let symbol = match (&button.alternate, alternate) {
                        (Some((_, other)), Some(true)) => other.clone(),
                        _ => button.symbol.clone(),
                    };
                    if let Some(entry) = INSTALLED.with_borrow(|i| i.iter().find(|t| t.window == window).and_then(|t| t.entry_of(b))) {
                        // SAFETY: a live bar button item of ours, on the main thread.
                        unsafe {
                            let _: () = send(entry, sel!("setImage:"), (symbol_image(&symbol),));
                        }
                        now.1 = alternate;
                    }
                }
                if selected.is_some()
                    && selected != shown[b].0
                    && let Some(entry) = INSTALLED.with_borrow(|i| i.iter().find(|t| t.window == window).and_then(|t| t.entry_of(b)))
                {
                    // SAFETY: the system's accent colour and a live bar button item's tint, on the main thread.
                    unsafe {
                        let accent: Id = if selected == Some(true) { send(class!("UIColor").0, sel!("tintColor"), ()) } else { NIL };
                        let _: () = send(entry, sel!("setTintColor:"), (accent,));
                    }
                    now.0 = selected;
                }
                let enabled = button.enabled.as_ref().map(|f| f(cx));
                if let Some(on) = enabled
                    && enabled != shown[b].2
                    && let Some(entry) = INSTALLED.with_borrow(|i| i.iter().find(|t| t.window == window).and_then(|t| t.entry_of(b)))
                {
                    // SAFETY: a live bar button item of ours, on the main thread.
                    unsafe {
                        let _: () = send(entry, sel!("setEnabled:"), (on,));
                    }
                    now.2 = enabled;
                }
                if now != shown[b] {
                    INSTALLED.with_borrow_mut(|i| {
                        if let Some(t) = i.iter_mut().find(|t| t.window == window) {
                            t.shown[b] = now;
                        }
                    });
                }
            }
        }
    }

    /// Lets a toolbar's lookups run again after the window lays out anew: a bar's frame follows its
    /// view here, so this is only the frame.
    pub(crate) fn stop_waiting(_window: Option<Id>) {
        let windows: Vec<WindowId> = INSTALLED.with_borrow(|i| i.iter().map(|t| t.window).collect());
        for w in windows {
            place(w);
        }
    }

    impl Installed {
        /// The bar button item drawn for button `b`.
        fn entry_of(&self, b: usize) -> Option<Id> {
            self.items.iter().map(Strong::id).find(|&entry| {
                // SAFETY: `tag` on a live bar button item, on the main thread; spaces carry -1.
                let tag: isize = unsafe { send(entry, sel!("tag"), ()) };
                tag >= 0 && tag as usize == b
            })
        }
    }

    /// The object every item's click goes to: `coffeeToolbar:` runs the item's handler.
    fn target() -> Id {
        static TARGET: OnceLock<usize> = OnceLock::new();
        *TARGET.get_or_init(|| {
            extern "C" fn clicked(_: Id, _: Sel, item: Id) {
                // SAFETY: the bar button item that sent the action, on the main thread.
                let tag: isize = unsafe { send(item, sel!("tag"), ()) };
                if tag < 0 {
                    return;
                }
                let run = INSTALLED.with_borrow(|i| {
                    match i.iter().find(|t| t.items.iter().any(|entry| entry.id() == item)) {
                        Some(bar) => bar.buttons.get(tag as usize).map(|b| b.run.clone()),
                        None => i.iter().find_map(|t| t.buttons.get(tag as usize).map(|b| b.run.clone())),
                    }
                });
                if let Some(run) = run {
                    crate::task::with_cx(move |cx| run(&Event::default(), cx));
                }
            }
            let cls: Class = ClassBuilder::new(c"CoffeeToolbarTarget", class!("NSObject"))
                .method(sel!("coffeeToolbar:"), clicked as *const c_void, c"v@:@")
                .register();
            cls.alloc_init() as usize
        }) as Id
    }

    fn symbol_image(symbol: &str) -> Id {
        // SAFETY: a UIImage class method, on the main thread; nil for an unknown symbol.
        unsafe { class!("UIImage").send(sel!("systemImageNamed:"), (nsstring(symbol),)) }
    }
}

#[cfg(target_os = "ios")]
pub(crate) use uikit::*;
