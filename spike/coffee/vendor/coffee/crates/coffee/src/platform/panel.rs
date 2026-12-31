//! The system's open and save panels and alerts. Each is shown as a sheet or as a floating panel of
//! the system's own, and its answer comes back through a completion handler, so Coffee goes on
//! drawing and handling input while it is up: no modal loop. The system's object is built apart from
//! showing it (`make_*`), so its properties can be read back without putting anything on screen.
//!
//! AppKit has sheets, floating panels and alerts; UIKit has a modal alert and a document picker. Both
//! are answered the same way here: `PENDING` holds what to do with each answer, and a headless app
//! (`run_test`) queues the sheet in `UNSHOWN` for `coffee sheet` to answer, so alerts and panels are
//! driven from the terminal and from tests on either platform.

use crate::sys::objc::Id;
use std::cell::RefCell;
use std::path::PathBuf;

/// Options for an open panel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OpenOptions {
    pub files: bool,
    pub dirs: bool,
    pub multiple: bool,
    pub prompt: Option<String>,
    /// File name extensions the panel lets the user pick; empty is anything.
    pub types: Vec<String>,
    /// The folder it opens in.
    pub directory: Option<PathBuf>,
    /// Shown as a sheet on the window that is running, not a floating panel.
    pub sheet: bool,
}

/// Options for a save panel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SaveOptions {
    /// What the name field starts with.
    pub name: Option<String>,
    pub prompt: Option<String>,
    /// File name extensions it saves as; the first is added to a name typed without one.
    pub types: Vec<String>,
    pub directory: Option<PathBuf>,
    pub sheet: bool,
}

/// How an alert looks: the icon the system puts beside the message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlertStyle {
    /// A plain message.
    Info,
    /// Something to be careful about, the default.
    #[default]
    Warning,
    /// Something that can't be undone.
    Critical,
}

/// Options for an alert.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AlertOptions {
    pub title: String,
    pub message: String,
    /// Titles, the first being the default button.
    pub buttons: Vec<String>,
    /// The title of a checkbox such as "Don't ask again"; none shows no checkbox.
    pub suppression: Option<String>,
    pub style: AlertStyle,
    /// Shown on its own over every window, not as a sheet.
    pub modal: bool,
    /// The places in `buttons` of the ones that destroy something, which the system draws in red.
    pub destructive: Vec<usize>,
}

/// What a panel or alert does with its response once the user has answered.
type Finish = Box<dyn FnOnce(isize)>;

thread_local! {
    /// The panels and alerts on screen, by token, with what to do when each is answered.
    static PENDING: RefCell<Vec<(u64, Finish)>> = const { RefCell::new(Vec::new()) };
    /// Those of a headless app (`run_test`), which are never shown: beginning a sheet on a window that is not on screen makes AppKit order that window in, with the sheet, and a
    /// floating panel is a window of its own. They wait here, oldest first, with their system object, for `coffee sheet` to list and answer.
    static UNSHOWN: RefCell<Vec<(u64, Id)>> = const { RefCell::new(Vec::new()) };
}

/// NSModalResponseOK, which a panel answers with when the user picks.
const OK: isize = 1;
/// NSAlertFirstButtonReturn: an alert's buttons answer with this plus their place.
const FIRST_BUTTON: isize = 1000;

/// Hands the response of the panel or alert with `token` to what was waiting for it, once.
pub(crate) fn answered(token: u64, response: isize) {
    #[cfg(target_os = "ios")]
    uikit::forget_requested(token);
    let done = PENDING.with(|p| {
        let mut p = p.borrow_mut();
        p.iter().position(|(t, _)| *t == token).map(|i| p.remove(i).1)
    });
    if let Some(done) = done {
        done(response);
    }
}

/// The next token a sheet is known by.
fn next_token() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

#[cfg(target_os = "macos")]
mod appkit {
    use super::*;
    use crate::sys::objc::{self, send, Class, Id, Sel, NIL};
    use crate::sys::{nsstring, string_from};
    use std::ffi::CStr;
    use std::fmt::Write;

    macro_rules! panel_class {
        ($name:literal) => { Class(objc::lookup_class(concat!($name, "\0"))) };
    }

    fn selector(name: &CStr) -> Sel {
        // SAFETY: libobjc interns the NUL-terminated name for the life of the process.
        Sel(unsafe { objc::sel_registerName(name.as_ptr()) })
    }

    /// Shows `object` (an NSOpenPanel, NSSavePanel or NSAlert) as a sheet on `sheet_on`, or as a panel
    /// of its own without one, and calls `finish` with it and the user's response. It runs without a
    /// nested modal loop (`beginWithCompletionHandler:`): the panel is drawn by AppKit's out-of-process
    /// service, which needs the main queue to keep draining, and inside a modal loop started from a
    /// main-queue callback it never appears.
    pub(super) fn present(object: Id, sheet_on: Option<Id>, finish: impl FnOnce(Id, isize) + 'static) {
        let token = next_token();
        // SAFETY: AppKit messages on the main thread; the object is kept until its handler has run.
        unsafe {
            let object: Id = send(object, sel!("retain"), ());
            let addr = object as usize;
            PENDING.with(|p| {
                p.borrow_mut().push((
                    token,
                    Box::new(move |response| {
                        let object = addr as Id;
                        finish(object, response);
                        let _: () = send(object, sel!("release"), ());
                    }),
                ))
            });
            begin(object, token, sheet_on);
        }
    }

    fn begin(object: Id, token: u64, sheet_on: Option<Id>) {
        // SAFETY: `present` retained the object until `answered` runs on this thread.
        unsafe {
            if crate::platform::headless() {
                UNSHOWN.with_borrow_mut(|u| u.push((token, object)));
                return;
            }
            let handler = crate::sys::block::Callback::new(move |response| answered(token, response as isize));
            let block = handler.int_block();
            match sheet_on {
                Some(window) => {
                    let _: () = send(object, sel!("beginSheetModalForWindow:completionHandler:"), (window, block.as_ptr()));
                }
                None if is_kind_of(object, panel_class!("NSAlert")) => {
                    let addr = object as usize;
                    crate::sys::run_loop_soon(move || {
                        // SAFETY: `runModal` on the alert `present` retained until it is answered, on the main thread.
                        let response: isize = send(addr as Id, sel!("runModal"), ());
                        answered(token, response);
                    });
                }
                None => {
                    let _: () = send(object, sel!("beginWithCompletionHandler:"), (block.as_ptr(),));
                }
            }
        }
    }

    /// A new `NSURL` for a file or folder path.
    fn url(path: &std::path::Path) -> Id {
        // SAFETY: a class method with an NSString, on the main thread.
        unsafe { panel_class!("NSURL").send(selector(c"fileURLWithPath:"), (nsstring(&path.to_string_lossy()),)) }
    }

    /// The `UTType`s of file name extensions, as an array a panel's `allowedContentTypes` takes. A
    /// type the system doesn't know gets a dynamic one for its extension, which filters just the same.
    fn content_types(extensions: &[String]) -> Id {
        // SAFETY: class methods with NSStrings, on the main thread.
        unsafe {
            let types: Id = panel_class!("NSMutableArray").send(selector(c"array"), ());
            let ut_type = panel_class!("UTType");
            let from_extension = selector(c"typeWithFilenameExtension:");
            let add = selector(c"addObject:");
            for ext in extensions {
                let t: Id = ut_type.send(from_extension, (nsstring(ext.trim_start_matches('.')),));
                if t != NIL {
                    let _: () = send(types, add, (t,));
                }
            }
            types
        }
    }

    /// Settings NSOpenPanel and NSSavePanel share.
    fn set_common(panel: Id, prompt: Option<&str>, types: &[String], directory: Option<&std::path::Path>) {
        // SAFETY: setters on an NSSavePanel (NSOpenPanel is one), on the main thread.
        unsafe {
            if let Some(p) = prompt {
                let _: () = send(panel, selector(c"setPrompt:"), (nsstring(p),));
            }
            if !types.is_empty() {
                let _: () = send(panel, selector(c"setAllowedContentTypes:"), (content_types(types),));
            }
            if let Some(d) = directory {
                let _: () = send(panel, selector(c"setDirectoryURL:"), (url(d),));
            }
        }
    }

    /// An open panel set up as `opts` says, not shown.
    pub fn make_open_panel(opts: &OpenOptions) -> Id {
        // SAFETY: class and instance messages on the main thread.
        unsafe {
            let panel: Id = panel_class!("NSOpenPanel").send(selector(c"openPanel"), ());
            let _: () = send(panel, selector(c"setCanChooseFiles:"), (opts.files,));
            let _: () = send(panel, selector(c"setCanChooseDirectories:"), (opts.dirs,));
            let _: () = send(panel, selector(c"setAllowsMultipleSelection:"), (opts.multiple,));
            set_common(panel, opts.prompt.as_deref(), &opts.types, opts.directory.as_deref());
            panel
        }
    }

    /// A save panel set up as `opts` says, not shown.
    pub fn make_save_panel(opts: &SaveOptions) -> Id {
        // SAFETY: class and instance messages on the main thread.
        unsafe {
            let panel: Id = panel_class!("NSSavePanel").send(selector(c"savePanel"), ());
            if let Some(n) = &opts.name {
                let _: () = send(panel, selector(c"setNameFieldStringValue:"), (nsstring(n),));
            }
            let _: () = send(panel, selector(c"setAllowsOtherFileTypes:"), (opts.types.is_empty(),));
            set_common(panel, opts.prompt.as_deref(), &opts.types, opts.directory.as_deref());
            panel
        }
    }

    /// An alert set up as `opts` says, not shown.
    pub fn make_alert(opts: &AlertOptions) -> Id {
        // SAFETY: class and instance messages on the main thread.
        unsafe {
            let alert: Id = panel_class!("NSAlert").alloc_init();
            let alert: Id = send(alert, selector(c"autorelease"), ());
            let _: () = send(alert, selector(c"setMessageText:"), (nsstring(&opts.title),));
            let _: () = send(alert, selector(c"setInformativeText:"), (nsstring(&opts.message),));
            let add_button = selector(c"addButtonWithTitle:");
            for b in &opts.buttons {
                let _: Id = send(alert, add_button, (nsstring(b),));
            }
            let buttons: Id = send(alert, selector(c"buttons"), ());
            if !opts.destructive.is_empty() {
                let at = selector(c"objectAtIndex:");
                let destructive = selector(c"setHasDestructiveAction:");
                for &i in &opts.destructive {
                    let button: Id = send(buttons, at, (i,));
                    let _: () = send(button, destructive, (true,));
                }
            }
            if let Some(s) = &opts.suppression {
                let _: () = send(alert, selector(c"setShowsSuppressionButton:"), (true,));
                let button: Id = send(alert, selector(c"suppressionButton"), ());
                let _: () = send(button, selector(c"setTitle:"), (nsstring(s),));
            }
            let style: isize = match opts.style {
                AlertStyle::Warning => 0,
                AlertStyle::Info => 1,
                AlertStyle::Critical => 2,
            };
            let _: () = send(alert, selector(c"setAlertStyle:"), (style,));
            alert
        }
    }

    /// What the user picked in a panel that said OK: the URL's paths, in the order the panel lists them.
    fn picked(panel: Id, response: isize, multiple: bool) -> Vec<PathBuf> {
        if response != OK {
            return Vec::new();
        }
        // SAFETY: reads on an answered NSOpenPanel or NSSavePanel, on the main thread.
        unsafe {
            let path = |u: Id| PathBuf::from(string_from(send(u, sel!("path"), ())));
            if multiple {
                let urls: Id = send(panel, sel!("URLs"), ());
                let count: usize = send(urls, sel!("count"), ());
                (0..count).map(|i| path(send(urls, sel!("objectAtIndex:"), (i,)))).collect()
            } else {
                let u: Id = send(panel, sel!("URL"), ());
                if u == NIL { Vec::new() } else { vec![path(u)] }
            }
        }
    }

    /// Shows the system open panel, as a sheet on `sheet_on` if given, and calls `done` on the main
    /// thread with the chosen paths, or none if cancelled.
    pub fn open_panel(opts: &OpenOptions, sheet_on: Option<Id>, done: Box<dyn FnOnce(Vec<PathBuf>)>) {
        let multiple = opts.multiple;
        present(make_open_panel(opts), sheet_on, move |panel, response| done(picked(panel, response, multiple)));
    }

    /// Shows the system save panel, as a sheet on `sheet_on` if given, and calls `done` with the one
    /// path chosen, or none if cancelled.
    pub fn save_panel(opts: &SaveOptions, sheet_on: Option<Id>, done: Box<dyn FnOnce(Vec<PathBuf>)>) {
        present(make_save_panel(opts), sheet_on, move |panel, response| done(picked(panel, response, false)));
    }

    /// Shows an alert as a sheet on `window`, or on its own without one, and calls `done` with the
    /// index of the button the user pressed and whether the suppression checkbox was ticked.
    pub fn alert(opts: &AlertOptions, window: Option<Id>, done: Box<dyn FnOnce(usize, bool)>) {
        present(make_alert(opts), window, move |alert, response| {
            if response < FIRST_BUTTON {
                return;
            }
            // SAFETY: reads on an answered NSAlert, on the main thread.
            let ticked = unsafe {
                let button: Id = send(alert, sel!("suppressionButton"), ());
                let shows: bool = send(alert, sel!("showsSuppressionButton"), ());
                shows && send::<_, isize>(button, sel!("state"), ()) == 1
            };
            done((response - FIRST_BUTTON) as usize, ticked);
        });
    }

    /// The text each share sheet was opened for, attached to its picker, which a `coffee sheet` reads
    /// back: a picker keeps no items to ask.
    static SHARE_TEXT_KEY: u8 = 0;

    thread_local! {
        /// The picker on screen, kept alive until the next share: AppKit's picker has no owner after
        /// `showRelativeToRect:` returns, and it would go with the autorelease pool it was made in.
        static SHOWING: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// Opens the system share sheet for `text`, anchored to `anchor` in the points of `view` (a
    /// window's view), and calls `[NSSharingServicePicker showRelativeToRect:ofView:preferredEdge:]`.
    /// A headless app, or one whose window isn't on screen, keeps the picker in `UNSHOWN` for
    /// `coffee sheet` to list and dismiss instead.
    pub fn share(text: &str, view: Option<Id>, anchor: Option<crate::geom::Rect>) {
        // SAFETY: AppKit messages on the main thread, on objects made and kept here.
        unsafe {
            let item: Id = nsstring(text);
            let items: Id = class!("NSArray").send(sel!("arrayWithObject:"), (item,));
            let picker: Id = class!("NSSharingServicePicker").send(sel!("alloc"), ());
            let picker: Id = send(picker, sel!("initWithItems:"), (items,));
            crate::sys::objc::set_associated(picker, &SHARE_TEXT_KEY, item);
            let shown = view.is_some_and(|v| {
                let window: Id = send(v, sel!("window"), ());
                window != NIL && send::<_, bool>(window, sel!("isVisible"), ())
            });
            if crate::platform::headless() || !shown {
                let token = next_token();
                UNSHOWN.with_borrow_mut(|u| u.push((token, picker)));
                return;
            }
            let view = view.unwrap_or(NIL);
            let bounds: crate::sys::CGRect = send(view, sel!("bounds"), ());
            let flipped: bool = send(view, sel!("isFlipped"), ());
            let r = anchor.unwrap_or_else(|| crate::geom::Rect::new(bounds.size.width as f32 / 2.0, 0.0, 1.0, 1.0));
            let y = if flipped { f64::from(r.y) } else { bounds.size.height - f64::from(r.y) - f64::from(r.h) };
            let rect = crate::sys::CGRect::new(r.x as f64, y, r.w as f64, r.h as f64);
            let before = SHOWING.with(|c| c.replace(picker as usize));
            if before != 0 {
                let _: () = send(before as Id, sel!("release"), ());
            }
            let _: () = send(picker, sel!("showRelativeToRect:ofView:preferredEdge:"), (rect, view, 1isize));
        }
    }

    fn is_kind_of(object: Id, class: Class) -> bool {
        // SAFETY: `isKindOfClass:` on a live object, on the main thread.
        unsafe { send(object, selector(c"isKindOfClass:"), (class,)) }
    }

    /// The text a share picker was opened for.
    fn share_text(object: Id) -> String {
        string_from(crate::sys::objc::associated(object, &SHARE_TEXT_KEY))
    }

    /// A string property of an AppKit object.
    fn property(object: Id, getter: &CStr) -> String {
        // SAFETY: a getter returning an NSString, on a live object, on the main thread.
        unsafe { string_from(send(object, selector(getter), ())) }
    }

    fn flag(object: Id, getter: &CStr) -> bool {
        // SAFETY: a BOOL getter on a live panel or alert, on the main thread.
        unsafe { send(object, selector(getter), ()) }
    }

    /// The comma-separated properties `coffee panels` prints, optionally restricted
    /// to objects whose boolean `filter` is set. Avoid an intermediate list of titles.
    fn joined(array: Id, getter: Sel, filter: Option<Sel>) -> String {
        let mut out = String::new();
        let mut first = true;
        // SAFETY: reads on an NSArray of alert buttons or UTTypes, on the main thread.
        unsafe {
            let at = selector(c"objectAtIndex:");
            for i in 0..send::<_, usize>(array, selector(c"count"), ()) {
                let item: Id = send(array, at, (i,));
                if filter.is_some_and(|test| !send::<_, bool>(item, test, ())) {
                    continue;
                }
                if !first {
                    out.push(',');
                }
                first = false;
                out += &string_from(send(item, getter, ()));
            }
        }
        out
    }

    /// The name extensions of a panel's allowed content types, as AppKit has them.
    fn extensions(panel: Id) -> String {
        // SAFETY: reads on a live NSSavePanel, on the main thread.
        unsafe { joined(send(panel, selector(c"allowedContentTypes"), ()), selector(c"preferredFilenameExtension"), None) }
    }

    /// The folder a panel opens in, as AppKit has it.
    fn folder(panel: Id) -> String {
        // SAFETY: reads on a live NSSavePanel, on the main thread.
        unsafe {
            let url: Id = send(panel, selector(c"directoryURL"), ());
            if url == NIL { String::new() } else { property(url, c"path") }
        }
    }

    /// An open panel, a save panel and an alert built from sample options and read back from AppKit,
    /// one line each, without showing them. `coffee panels` prints it.
    #[cold]
    pub fn sample() -> String {
        crate::sys::objc::autoreleasepool(|| {
            let open = make_open_panel(&OpenOptions {
                files: true,
                multiple: true,
                prompt: Some("Add".into()),
                types: vec!["coffee".into(), ".png".into()],
                directory: Some("/tmp".into()),
                ..Default::default()
            });
            let save = make_save_panel(&SaveOptions {
                name: Some("Untitled.coffee".into()),
                prompt: Some("Export".into()),
                types: vec!["coffee".into()],
                directory: Some("/tmp".into()),
                sheet: false,
            });
            let alert = make_alert(&AlertOptions {
                title: "Save changes?".into(),
                message: "They will be lost.".into(),
                buttons: vec!["Save".into(), "Cancel".into(), "Don't Save".into()],
                suppression: Some("Don't ask again".into()),
                style: AlertStyle::Critical,
                modal: false,
                destructive: vec![2],
            });
            // SAFETY: reads on the live panels and alert made above, on the main thread.
            unsafe {
                let buttons: Id = send(alert, selector(c"buttons"), ());
                let title = selector(c"title");
                format!(
                    "open: files={} folders={} multiple={} prompt={} types={} folder={}\n\
                     save: name={} prompt={} types={} other_types={} folder={}\n\
                     alert: title={} message={} buttons={} suppression={} style={} destructive={}\n",
                    flag(open, c"canChooseFiles"),
                    flag(open, c"canChooseDirectories"),
                    flag(open, c"allowsMultipleSelection"),
                    property(open, c"prompt"),
                    extensions(open),
                    folder(open),
                    property(save, c"nameFieldStringValue"),
                    property(save, c"prompt"),
                    extensions(save),
                    flag(save, c"allowsOtherFileTypes"),
                    folder(save),
                    property(alert, c"messageText"),
                    property(alert, c"informativeText"),
                    joined(buttons, title, None),
                    if flag(alert, c"showsSuppressionButton") { property(send(alert, selector(c"suppressionButton"), ()), c"title") } else { "none".into() },
                    send::<_, isize>(alert, selector(c"alertStyle"), ()),
                    joined(buttons, title, Some(selector(c"hasDestructiveAction"))),
                )
            }
        })
    }

    /// `coffee sheet [N | ok | cancel]`: lists the alerts and panels a headless app has asked for, which are not shown (`UNSHOWN`), or answers the oldest: `N` presses button N of an alert
    /// (0 is the first one added), `ok` and `cancel` answer a panel (a panel answered `ok` has chosen nothing: no path comes back).
    #[cold]
    pub(crate) fn inspect_sheet(arg: Option<&str>) -> String {
        let Some((token, object)) = UNSHOWN.with_borrow(|u| u.first().copied()) else {
            return "no alert or panel is waiting\n".into();
        };
        let Some(arg) = arg else {
            return UNSHOWN.with_borrow(|u| {
                let mut out = String::new();
                for (i, &(_, o)) in u.iter().enumerate() {
                    let _ = write!(out, "{i}  ");
                    // SAFETY: reads on an alert or panel kept in `UNSHOWN`, on the main thread.
                    unsafe {
                        if is_kind_of(o, panel_class!("NSAlert")) {
                            let list: Id = send(o, selector(c"buttons"), ());
                            let count: usize = send(list, selector(c"count"), ());
                            let _ = write!(out, "alert {:?}: {:?}  buttons [", property(o, c"messageText"), property(o, c"informativeText"));
                            let at = selector(c"objectAtIndex:");
                            let title = selector(c"title");
                            for k in 0..count {
                                if k != 0 {
                                    out += ", ";
                                }
                                let button: Id = send(list, at, (k,));
                                let _ = write!(out, "{:?}", string_from(send(button, title, ())));
                            }
                            out += "]\n";
                        } else if is_kind_of(o, panel_class!("NSOpenPanel")) {
                            let _ = writeln!(out, "open panel  prompt {:?}", property(o, c"prompt"));
                        } else if is_kind_of(o, panel_class!("NSSharingServicePicker")) {
                            let _ = writeln!(out, "share sheet {:?}", share_text(o));
                        } else {
                            let _ = writeln!(out, "save panel  name {:?}  prompt {:?}", property(o, c"nameFieldStringValue"), property(o, c"prompt"));
                        }
                    }
                }
                out + "(not shown: the app is headless)\n"
            });
        };
        let response = if is_kind_of(object, panel_class!("NSAlert")) {
            // SAFETY: the live alert's button count suffices to validate the answer.
            let count: usize = unsafe { send(send::<_, Id>(object, selector(c"buttons"), ()), selector(c"count"), ()) };
            match arg.parse::<usize>() {
                Ok(n) if n < count => FIRST_BUTTON + n as isize,
                _ => return format!("error: the alert has {count} buttons: sheet N presses one\n"),
            }
        } else {
            match arg {
                "ok" => OK,
                "cancel" => 0,
                _ => return "error: a panel is answered with `sheet ok` or `sheet cancel`\n".into(),
            }
        };
        UNSHOWN.with_borrow_mut(|u| u.retain(|&(t, _)| t != token));
        answered(token, response);
        "ok\n".into()
    }
}

#[cfg(target_os = "ios")]
mod uikit {
    use super::*;
    use crate::platform::{attached, finite_rect, is_stable_presenter};
    use crate::sys::objc::{send, Class, ClassBuilder, Id, Sel, Strong, NIL};
    use crate::sys::nsstring;
    use crate::sys::string_from;
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::sync::OnceLock;

    /// `UIAlertControllerStyleAlert` and `UIAlertActionStyle` values.
    const ALERT_STYLE: isize = 1;
    const ACTION_DEFAULT: isize = 0;
    const ACTION_CANCEL: isize = 1;
    const ACTION_DESTRUCTIVE: isize = 2;
    /// How far a walk back up the presenting controllers goes before it gives up.
    const MAX_WALK: usize = 16;
    /// How long a sheet waits for the controller it goes over to be free, and how many times: 150 tries
    /// of 25 ms is longer than UIKit takes to slide a sheet or an alert out, and covers a tablet's
    /// document picker, which dismisses through an out-of-process view service and is still reported
    /// as being dismissed well past the quarter second a sheet of the app's own takes.
    const RETRY: f64 = 0.025;
    const RETRIES: usize = 150;

    thread_local! {
        /// What a document picker's delegate was handed, for the token its answer waits on: a picker
        /// has no `URLs` to read once it has closed.
        static PICKED: RefCell<HashMap<u64, Vec<PathBuf>>> = RefCell::new(HashMap::new());
        /// The alerts whose suppression row was pressed, by token.
        static SUPPRESSED: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
        /// Where an alert's suppression row sits among its actions, by token: a `UIAlertController`
        /// has no checkbox, so the row is an action of its own at the end, and `coffee sheet N` has
        /// to answer it as pressing it would.
        static SUPPRESS_AT: RefCell<HashMap<u64, usize>> = RefCell::new(HashMap::new());
        /// What each document picker was asked for, by its address, which a
        /// `UIDocumentPickerViewController` doesn't read back: `coffee sheet` and `coffee panels`
        /// list it.
        static PICKERS: RefCell<HashMap<usize, Picker>> = RefCell::new(HashMap::new());
        /// The controllers `present` has handed UIKit, by token, until they are answered: a picker's
        /// out-of-process view service takes a while to attach, so a panel an app asked for is the
        /// app's from the moment it asks, as a Mac's sheet is there when its begin call returns.
        static REQUESTED: RefCell<Vec<(u64, Id)>> = const { RefCell::new(Vec::new()) };
        /// The ones answered before UIKit showed them, taken down as soon as it does.
        static ANSWERED_EARLY: RefCell<Vec<Id>> = const { RefCell::new(Vec::new()) };
    }

    /// The sheet with `token` has been answered: nothing asks to show it any more.
    pub(super) fn forget_requested(token: u64) {
        REQUESTED.with_borrow_mut(|r| r.retain(|&(t, _)| t != token));
    }

    /// What a document picker was made for: opening or saving, whether it takes several, the prompt
    /// and name it was asked for, its allowed types, and the folder it starts in.
    #[derive(Clone, Debug, Default)]
    struct Picker {
        save: bool,
        multiple: bool,
        prompt: Option<String>,
        name: Option<String>,
        types: Vec<String>,
        directory: Option<PathBuf>,
    }

    impl Picker {
        /// The one line `coffee sheet` and `coffee panels` print for it.
        fn line(&self) -> String {
            let mut out = String::from(if self.save { "save panel" } else { "open panel" });
            if let Some(prompt) = &self.prompt {
                out += &format!("  prompt {prompt:?}");
            }
            if let Some(name) = &self.name {
                out += &format!("  name {name:?}");
            }
            out += &format!("  multiple={}", self.multiple);
            if !self.types.is_empty() {
                out += &format!("  types {}", self.types.join(","));
            }
            if let Some(directory) = &self.directory {
                out += &format!("  folder {}", directory.display());
            }
            out
        }
    }

    /// The address each picker's and alert's token is attached under. It is given when the sheet is
    /// made, since its buttons and delegate need it before it is shown.
    static TOKEN_KEY: u8 = 0;

    /// A `file://` URL for `path`.
    fn url(path: &std::path::Path) -> Id {
        // SAFETY: a class method with an NSString, on the main thread.
        unsafe { send(class!("NSURL").0, sel!("fileURLWithPath:"), (nsstring(&path.to_string_lossy()),)) }
    }

    /// The `UTType`s file name extensions name, for a picker's content types; `public.item` for
    /// nothing given (or `public.folder` for folders).
    fn content_types(extensions: &[String], dirs: bool) -> Id {
        // SAFETY: class methods with NSStrings, on the main thread.
        unsafe {
            let types: Id = send(class!("NSMutableArray").0, sel!("array"), ());
            for ext in extensions {
                let t: Id = send(class!("UTType").0, sel!("typeWithFilenameExtension:"), (nsstring(ext.trim_start_matches('.')),));
                if t != NIL {
                    let _: () = send(types, sel!("addObject:"), (t,));
                }
            }
            if send::<_, usize>(types, sel!("count"), ()) == 0 {
                let fallback = if dirs { "public.folder" } else { "public.item" };
                let t: Id = send(class!("UTType").0, sel!("typeWithIdentifier:"), (nsstring(fallback),));
                if t != NIL {
                    let _: () = send(types, sel!("addObject:"), (t,));
                }
            }
            types
        }
    }

    /// Gives a picker or alert the token it answers as, and says it. A controller of UIKit's has no
    /// ivar of ours, so the token rides an associated object it keeps and lets go of with it.
    fn assign_token(controller: Id) -> u64 {
        let token = next_token();
        // SAFETY: a number attached to a live controller, on the main thread.
        unsafe {
            let number: Id = send(class!("NSNumber").0, sel!("numberWithUnsignedLongLong:"), (token,));
            crate::sys::objc::set_associated(controller, &TOKEN_KEY, number);
        }
        token
    }

    /// The token a picker or alert carries, if it was given one.
    fn token_of(controller: Id) -> Option<u64> {
        if controller == NIL {
            return None;
        }
        // SAFETY: reads the number `assign_token` attached, on the main thread.
        unsafe {
            let number: Id = crate::sys::objc::associated(controller, &TOKEN_KEY);
            (number != NIL).then(|| send::<_, u64>(number, sel!("unsignedLongLongValue"), ()))
        }
    }

    /// The topmost view controller of `window`, or of the first window when there is none: what a
    /// sheet is presented from.
    fn top_controller(window: Option<Id>) -> Id {
        // SAFETY: instance messages on live windows and controllers, on the main thread.
        unsafe {
            let mut root = window.map_or(NIL, |w| send(w, sel!("rootViewController"), ()));
            if root == NIL {
                root = roots().first().copied().unwrap_or(NIL);
            }
            while root != NIL {
                let shown: Id = send(root, sel!("presentedViewController"), ());
                if shown == NIL {
                    break;
                }
                root = shown;
            }
            root
        }
    }

    /// The controller to present over: `window`'s top one, with the sheets an answer closed before
    /// UIKit showed them taken down first. Presenting over one of those, or over a controller that is
    /// still going away, drops the new sheet on an iPad: the top controller is presenting something,
    /// and UIKit refuses a second one until it has gone.
    ///
    /// UIKit runs an alert's `UIAlertAction` handler *before* dismissing the alert, so an app that
    /// opens the next sheet from a button's handler finds the alert itself as the top controller, on
    /// its way out: the walk back finds the host controller underneath it. A sheet slides out for
    /// 350 ms, so the host may still be busy, which `is_stable_presenter` is what says.
    fn top_presenter(window: Option<Id>) -> Id {
        drain_answered_early();
        let mut from = top_controller(window);
        // SAFETY: getters on live controllers, on the main thread.
        unsafe {
            let root: Id = window.map_or(NIL, |w| send(w, sel!("rootViewController"), ()));
            for _ in 0..MAX_WALK {
                if from == NIL {
                    break;
                }
                let transient = from != root && send::<_, bool>(from, sel!("isKindOfClass:"), (class!("UIAlertController").0,));
                let busy = send::<_, bool>(from, sel!("isBeingDismissed"), ()) || send::<_, bool>(from, sel!("isBeingPresented"), ());
                if !transient && !busy {
                    break;
                }
                let up: Id = send(from, sel!("presentingViewController"), ());
                if up == NIL {
                    break;
                }
                from = up;
            }
        }
        from
    }

    /// A view in a window for a share sheet's popover to hang from: the app's own view when it names
    /// one, else the presenter's, else the presenter's window's root view. NIL when none of them is
    /// attached yet, where an iPad's popover throws instead of showing.
    fn share_source(view: Option<Id>, from: Id) -> Id {
        // SAFETY: `view` and `window` on live controllers and views, on the main thread.
        unsafe {
            if let Some(view) = view.filter(|&v| attached(v)) {
                return view;
            }
            let own: Id = send(from, sel!("view"), ());
            if attached(own) {
                return own;
            }
            let window: Id = send(own, sel!("window"), ());
            let root: Id = if window == NIL { NIL } else { send(window, sel!("rootViewController"), ()) };
            let root_view: Id = if root == NIL { NIL } else { send(root, sel!("view"), ()) };
            if attached(root_view) {
                return root_view;
            }
            NIL
        }
    }

    /// Takes down the sheets that were answered before UIKit had shown them, now that it has: each
    /// was shown only to be dismissed, and their presented view service holds the window's presenter.
    fn drain_answered_early() {
        let early = ANSWERED_EARLY.with_borrow_mut(std::mem::take);
        if early.is_empty() {
            return;
        }
        let mut still_waiting: Vec<Id> = Vec::new();
        for controller in early {
            // SAFETY: a live controller, on the main thread, kept by `dismiss` until here.
            let presenter: Id = unsafe { send(controller, sel!("presentingViewController"), ()) };
            if presenter == NIL {
                still_waiting.push(controller);
                continue;
            }
            dismiss(controller);
            // SAFETY: the reference `dismiss` took while it waited for UIKit to show it.
            let _: () = unsafe { send(controller, sel!("release"), ()) };
        }
        ANSWERED_EARLY.with_borrow_mut(|early| early.extend(still_waiting));
    }

    thread_local! {
        /// The sheets that had nowhere to go yet, oldest first: UIKit was still putting an alert up or
        /// sliding a sheet out when the app asked for the next one, which is what a button's handler
        /// does when it opens another sheet.
        static DEFERRED: RefCell<Vec<Deferred>> = const { RefCell::new(Vec::new()) };
        /// Whether a retry is already on its way for `DEFERRED`: the waiters share one.
        static RETRYING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// A sheet waiting for the controller it goes over to be free.
    struct Deferred {
        token: u64,
        /// The controller, held by its `PENDING` entry until the app has its answer.
        controller: Id,
        /// The window it was asked for, held: a window may close while the sheet waits, and a retained
        /// one can be asked, safely, whether it still has a controller to present over.
        window: Option<Strong>,
        /// A share sheet's anchor: an iPad's popover needs a `sourceView` in a window, and throws
        /// when it hasn't got one.
        share: Option<Where>,
        tries: usize,
    }

    /// Where a share sheet hangs from: the view the app named, if it named one, and the rect in it.
    /// The view is held for the same reason the window is: the sheet may outlive a turn or two.
    struct Where {
        view: Option<Strong>,
        anchor: Option<crate::geom::Rect>,
    }

    /// Shows `controller` over `from`, once there is somewhere for it to hang: a share sheet's iPad
    /// popover needs a `sourceView` in a window, and false says there is none yet.
    fn present_sheet(token: u64, controller: Id, from: Id, at: Option<&Where>) -> bool {
        if let Some(at) = at {
            // SAFETY: instance messages on live controllers and views, on the main thread.
            unsafe {
                let popover: Id = send(controller, sel!("popoverPresentationController"), ());
                if popover != NIL {
                    let source = share_source(at.view.as_ref().map(Strong::id), from);
                    if source == NIL {
                        return false;
                    }
                    let bounds: crate::sys::CGRect = send(source, sel!("bounds"), ());
                    let r = at.anchor.unwrap_or_else(|| crate::geom::Rect::new(bounds.size.width as f32 / 2.0, 0.0, 1.0, 1.0));
                    let _: () = send(popover, sel!("setSourceView:"), (source,));
                    let _: () = send(popover, sel!("setSourceRect:"), (finite_rect(r),));
                }
            }
        }
        // SAFETY: two live controllers, on the main thread; `from` keeps the presented one alive.
        unsafe {
            REQUESTED.with_borrow_mut(|r| r.push((token, controller)));
            let _: () = send(from, sel!("presentViewController:animated:completion:"), (controller, true, NIL));
        }
        true
    }

    /// Shows `controller` now if the controller it goes over is free, and otherwise leaves it waiting
    /// for the moment it is: false when it has to wait.
    fn present_or_wait(token: u64, controller: Id, window: Option<Strong>, at: Option<Where>) -> bool {
        let from = top_presenter(window.as_ref().map(Strong::id));
        if !is_stable_presenter(from) || !present_sheet(token, controller, from, at.as_ref()) {
            DEFERRED.with_borrow_mut(|d| d.push(Deferred { token, controller, window, share: at, tries: 0 }));
            schedule_retry();
            return false;
        }
        true
    }

    /// Asks for one retry of what `DEFERRED` holds, unless one is already on its way.
    fn schedule_retry() {
        if RETRYING.replace(true) {
            return;
        }
        crate::sys::dispatch_main_after(RETRY, retry_step);
    }

    /// Shows the oldest sheet waiting for the controller it goes over: again in a moment while UIKit
    /// is busy, and never at all — as a cancelling answer — when it has waited longer than a dismissal
    /// takes, so a sheet is not presented where UIKit would refuse it.
    fn retry_step() {
        RETRYING.set(false);
        let Some(mut item) = DEFERRED.with_borrow_mut(|d| if d.is_empty() { None } else { Some(d.remove(0)) }) else { return };
        let waiting = PENDING.with_borrow(|p| p.iter().any(|(t, _)| *t == item.token));
        if waiting {
            let from = top_presenter(item.window.as_ref().map(Strong::id));
            let shown = is_stable_presenter(from) && present_sheet(item.token, item.controller, from, item.share.as_ref());
            if !shown && item.tries + 1 < RETRIES {
                item.tries += 1;
                DEFERRED.with_borrow_mut(|d| d.push(item));
            } else if !shown {
                answered(item.token, 0);
            }
        }
        if !DEFERRED.with_borrow(|d| d.is_empty()) {
            schedule_retry();
        }
    }

    /// Shows `controller`, a `UIAlertController` or `UIDocumentPickerViewController`, over `window`'s
    /// top view controller, and calls `finish` with it and the response it answers as. A headless app
    /// queues it in `UNSHOWN` instead, for `coffee sheet` to answer.
    fn present(controller: Id, window: Option<Id>, finish: impl FnOnce(Id, isize) + 'static) {
        let token = token_of(controller).unwrap_or_else(|| assign_token(controller));
        // SAFETY: the controller is kept until its answer has come, on the main thread.
        let retained: Id = unsafe { send(controller, sel!("retain"), ()) };
        PENDING.with(|p| {
            p.borrow_mut().push((
                token,
                Box::new(move |response| {
                    finish(retained, response);
                    // SAFETY: the +1 `present` took, released once the answer has been handed over.
                    unsafe {
                        let _: () = send(retained, sel!("release"), ());
                    }
                    PICKERS.with_borrow_mut(|p| p.remove(&(retained as usize)));
                }),
            ))
        });
        let controller = retained;
        if crate::platform::headless() {
            UNSHOWN.with_borrow_mut(|u| u.push((token, controller)));
            return;
        }
        let from = top_presenter(window);
        if from == NIL {
            answered(token, 0);
            return;
        }
        present_or_wait(token, controller, window.map(Strong::retain), None);
    }

    /// The text each share sheet was opened for, attached to its controller, which a `coffee sheet`
    /// reads back: a `UIActivityViewController` keeps no items to ask.
    static SHARE_TEXT_KEY: u8 = 0;

    /// Whether `text` is a web address, which a share sheet offers as a URL rather than as a message.
    fn web_url(text: &str) -> Option<Id> {
        let web = text.starts_with("http://") || text.starts_with("https://");
        if !web {
            return None;
        }
        // SAFETY: a class method with an NSString, on the main thread; nil is a string that isn't a URL.
        unsafe {
            let url: Id = send(class!("NSURL").0, sel!("URLWithString:"), (nsstring(text),));
            (url != NIL).then_some(url)
        }
    }

    /// A share sheet's completion handler, `void (^)(UIActivityType, BOOL, NSArray *, NSError *)`, laid
    /// out as the Clang block ABI says. It carries the token its answer goes to, so the heap copy
    /// `Block_copy` makes keeps it: UIKit holds this handler until the sheet is finished with.
    #[repr(C)]
    struct ShareBlock {
        isa: *const c_void,
        flags: i32,
        reserved: i32,
        invoke: unsafe extern "C" fn(*const ShareBlock, Id, bool, Id, Id),
        descriptor: &'static ShareDescriptor,
        token: u64,
    }

    /// The descriptor of a block that captures nothing it must retain: reserved, size, signature.
    #[repr(C)]
    struct ShareDescriptor {
        reserved: usize,
        size: usize,
        signature: *const std::ffi::c_char,
    }

    // SAFETY: immutable, and its signature points at a static C string.
    unsafe impl Sync for ShareDescriptor {}

    static SHARE_DESCRIPTOR: ShareDescriptor =
        ShareDescriptor { reserved: 0, size: std::mem::size_of::<ShareBlock>(), signature: c"v32@?0@8B16@20@24".as_ptr() };

    unsafe extern "C" {
        static _NSConcreteStackBlock: c_void;
    }

    /// A completion block for `setCompletionWithItemsHandler:`, answering the sheet known by `token`.
    fn share_block(token: u64) -> ShareBlock {
        unsafe extern "C" fn done(block: *const ShareBlock, _activity: Id, _completed: bool, _items: Id, _error: Id) {
            // SAFETY: UIKit passes the block it was given, ours or a heap copy of it; `token` is
            // copied along with the rest of it.
            let token = unsafe { (*block).token };
            answered(token, 0);
        }
        ShareBlock {
            isa: &raw const _NSConcreteStackBlock,
            flags: 1 << 30,
            reserved: 0,
            invoke: done,
            descriptor: &SHARE_DESCRIPTOR,
            token,
        }
    }

    impl ShareBlock {
        /// The block pointer to pass as an Objective-C block argument.
        fn as_ptr(&self) -> *const c_void {
            self as *const ShareBlock as *const c_void
        }
    }

    /// Opens the system share sheet for `text` (a message or a web address), anchored to `anchor` in
    /// the points of `view` (a window's view). On an iPad the popover needs a source rect, so it
    /// always gets one. A headless app, or one with no window on screen, keeps the controller in
    /// `UNSHOWN` for `coffee sheet` to list and dismiss instead.
    pub fn share(text: &str, view: Option<Id>, anchor: Option<crate::geom::Rect>) {
        // SAFETY: UIKit class and instance messages on the main thread, on objects made here.
        unsafe {
            let item: Id = web_url(text).unwrap_or_else(|| nsstring(text));
            let items: Id = send(class!("NSArray").0, sel!("arrayWithObject:"), (item,));
            let controller: Id = send(class!("UIActivityViewController").0, sel!("alloc"), ());
            let controller: Id = send(controller, sel!("initWithActivityItems:applicationActivities:"), (items, NIL));
            let token = assign_token(controller);
            crate::sys::objc::set_associated(controller, &SHARE_TEXT_KEY, nsstring(text));
            let kept: Id = send(controller, sel!("retain"), ());
            PENDING.with_borrow_mut(|p| {
                p.push((
                    token,
                    Box::new(move |_| {
                        // SAFETY: the +1 `share` took, released once the answer has come.
                        let _: () = send(kept, sel!("release"), ());
                    }),
                ))
            });
            let block = share_block(token);
            let _: () = send(controller, sel!("setCompletionWithItemsHandler:"), (block.as_ptr(),));
            let _: () = send(controller, sel!("release"), ());
            let window: Id = view.map_or(NIL, |v| send(v, sel!("window"), ()));
            let from = top_presenter((window != NIL).then_some(window));
            if crate::platform::headless() || from == NIL {
                UNSHOWN.with_borrow_mut(|u| u.push((token, kept)));
                return;
            }
            let window = (window != NIL).then(|| Strong::retain(window));
            let at = Where { view: view.map(Strong::retain), anchor };
            present_or_wait(token, kept, window, Some(at));
        }
    }

    /// Whether `object` is the share sheet a `coffee sheet` lists.
    fn is_share(object: Id) -> bool {
        // SAFETY: `isKindOfClass:` on a live object, on the main thread.
        unsafe { send::<_, bool>(object, sel!("isKindOfClass:"), (class!("UIActivityViewController").0,)) }
    }

    /// The text a share sheet was opened for.
    fn share_text(object: Id) -> String {
        string_from(crate::sys::objc::associated(object, &SHARE_TEXT_KEY))
    }

    /// An open panel set up as `opts` says, not shown: a document picker over the types asked for.
    pub fn make_open_panel(opts: &OpenOptions) -> Id {
        // SAFETY: class and instance messages on the main thread.
        unsafe {
            let picker: Id = send(class!("UIDocumentPickerViewController").0, sel!("alloc"), ());
            let picker: Id = send(picker, sel!("initForOpeningContentTypes:"), (content_types(&opts.types, opts.dirs && !opts.files),));
            let _: () = send(picker, sel!("setAllowsMultipleSelection:"), (opts.multiple,));
            let _: () = send(picker, sel!("setDelegate:"), (picker_delegate(),));
            assign_token(picker);
            PICKERS.with_borrow_mut(|t| {
                t.insert(
                    picker as usize,
                    Picker {
                        save: false,
                        multiple: opts.multiple,
                        prompt: opts.prompt.clone(),
                        name: None,
                        types: opts.types.clone(),
                        directory: opts.directory.clone(),
                    },
                );
            });
            send(picker, sel!("autorelease"), ())
        }
    }

    /// A save panel set up as `opts` says, not shown: a document picker exporting an empty file of the
    /// name asked for, which the system copies where the user picks.
    pub fn make_save_panel(opts: &SaveOptions) -> Id {
        // SAFETY: class and instance messages on the main thread.
        unsafe {
            let name = opts.name.clone().unwrap_or_else(|| "Untitled".into());
            let folder = opts.directory.clone().unwrap_or_else(std::env::temp_dir);
            let path = folder.join(&name);
            if !path.exists() {
                let _ = std::fs::write(&path, []);
            }
            let urls: Id = send(class!("NSArray").0, sel!("arrayWithObject:"), (url(&path),));
            let picker: Id = send(class!("UIDocumentPickerViewController").0, sel!("alloc"), ());
            let picker: Id = send(picker, sel!("initForExportingURLs:asCopy:"), (urls, true));
            let _: () = send(picker, sel!("setDelegate:"), (picker_delegate(),));
            assign_token(picker);
            PICKERS.with_borrow_mut(|t| {
                t.insert(
                    picker as usize,
                    Picker {
                        save: true,
                        multiple: false,
                        prompt: opts.prompt.clone(),
                        name: Some(name.clone()),
                        types: opts.types.clone(),
                        directory: opts.directory.clone(),
                    },
                );
            });
            send(picker, sel!("autorelease"), ())
        }
    }

    /// An alert set up as `opts` says, not shown. Its buttons answer in the order they were given; the
    /// suppression row is an action of its own, since a `UIAlertController` has no checkbox, and it
    /// answers with the first button and `ticked`.
    pub fn make_alert(opts: &AlertOptions) -> Id {
        // SAFETY: class and instance messages on the main thread.
        unsafe {
            let alert: Id = send(
                class!("UIAlertController").0,
                sel!("alertControllerWithTitle:message:preferredStyle:"),
                (nsstring(&opts.title), nsstring(&opts.message), ALERT_STYLE),
            );
            let token = assign_token(alert);
            let mut first = NIL;
            for (i, title) in opts.buttons.iter().enumerate() {
                let style = if opts.destructive.contains(&i) {
                    ACTION_DESTRUCTIVE
                } else if i == 0 && opts.buttons.len() == 1 {
                    ACTION_CANCEL
                } else {
                    ACTION_DEFAULT
                };
                let action = alert_action(title, style, token, Some(i));
                let _: () = send(alert, sel!("addAction:"), (action,));
                if i == 0 {
                    first = action;
                }
            }
            if let Some(suppression) = &opts.suppression {
                let action = alert_action(suppression, ACTION_DEFAULT, token, None);
                let _: () = send(alert, sel!("addAction:"), (action,));
                SUPPRESS_AT.with_borrow_mut(|s| {
                    s.insert(token, opts.buttons.len());
                });
            }
            if first != NIL {
                let _: () = send(alert, sel!("setPreferredAction:"), (first,));
            }
            alert
        }
    }

    /// One button of an alert, whose handler answers for it: the button at `place`, or `None` for the
    /// suppress row.
    fn alert_action(title: &str, style: isize, token: u64, place: Option<usize>) -> Id {
        // SAFETY: a class method with the documented types, on the main thread; the action copies the
        // handler block, which holds this button's token.
        unsafe {
            let handler = crate::sys::block::Callback::new(move |_: Id| {
                match place {
                    Some(place) => answered(token, FIRST_BUTTON + place as isize),
                    None => {
                        SUPPRESSED.with_borrow_mut(|s| s.push(token));
                        answered(token, FIRST_BUTTON);
                    }
                }
                SUPPRESS_AT.with_borrow_mut(|s| s.remove(&token));
            });
            let block = handler.block();
            class!("UIAlertAction").send(sel!("actionWithTitle:style:handler:"), (nsstring(title), style, block.as_ptr()))
        }
    }

    /// The document picker's delegate: the same object every picker made here reports to.
    fn picker_delegate() -> Id {
        static DELEGATE: OnceLock<usize> = OnceLock::new();
        *DELEGATE.get_or_init(|| {
            extern "C" fn picked(_: Id, _: Sel, picker: Id, urls: Id) {
                let Some(token) = token_of(picker) else { return };
                // SAFETY: the NSArray of NSURLs UIKit hands the delegate, on the main thread.
                let paths: Vec<PathBuf> = unsafe {
                    let count: usize = send(urls, sel!("count"), ());
                    (0..count)
                        .map(|i| PathBuf::from(string_from(send(send::<_, Id>(urls, sel!("objectAtIndex:"), (i,)), sel!("path"), ()))))
                        .collect()
                };
                PICKED.with_borrow_mut(|p| {
                    p.insert(token, paths);
                });
                answered(token, OK);
            }
            extern "C" fn cancelled(_: Id, _: Sel, picker: Id) {
                if let Some(token) = token_of(picker) {
                    answered(token, 0);
                }
            }
            let cls: Class = ClassBuilder::new(c"CoffeePickerDelegate", class!("NSObject"))
                .method(sel!("documentPicker:didPickDocumentsAtURLs:"), picked as *const c_void, c"v@:@@")
                .method(sel!("documentPickerWasCancelled:"), cancelled as *const c_void, c"v@:@")
                .register();
            cls.alloc_init() as usize
        }) as Id
    }

    /// What the picker holding `picker` chose, once its answer has come.
    fn picked(picker: Id, response: isize) -> Vec<PathBuf> {
        if response != OK {
            return Vec::new();
        }
        let Some(token) = token_of(picker) else { return Vec::new() };
        PICKED.with_borrow_mut(|p| p.remove(&token)).unwrap_or_default()
    }

    /// Shows the system document picker for reading, over `sheet_on`'s window if given, and calls
    /// `done` with the chosen paths, or none if cancelled.
    pub fn open_panel(opts: &OpenOptions, sheet_on: Option<Id>, done: Box<dyn FnOnce(Vec<PathBuf>)>) {
        present(make_open_panel(opts), sheet_on, move |picker, response| done(picked(picker, response)));
    }

    /// Shows the system document picker for writing, and calls `done` with the one path chosen, or
    /// none if cancelled.
    pub fn save_panel(opts: &SaveOptions, sheet_on: Option<Id>, done: Box<dyn FnOnce(Vec<PathBuf>)>) {
        present(make_save_panel(opts), sheet_on, move |picker, response| done(picked(picker, response)));
    }

    /// Shows an alert, and calls `done` with the place of the button the user pressed and whether the
    /// suppression row was pressed.
    pub fn alert(opts: &AlertOptions, window: Option<Id>, done: Box<dyn FnOnce(usize, bool)>) {
        let buttons = opts.buttons.len();
        present(make_alert(opts), window, move |alert, response| {
            let ticked = token_of(alert).is_some_and(|token| {
                SUPPRESSED.with_borrow_mut(|s| {
                    let had = s.contains(&token);
                    s.retain(|&t| t != token);
                    had
                })
            });
            if response < FIRST_BUTTON {
                return;
            }
            let place = (response - FIRST_BUTTON) as usize;
            done(place.min(buttons.saturating_sub(1)), ticked);
        });
    }

    /// An open panel, a save panel and an alert built from sample options and read back from UIKit,
    /// one line each, without showing them: `coffee panels`.
    pub fn sample() -> String {
        crate::sys::objc::autoreleasepool(|| {
            let open_opts = OpenOptions {
                files: true,
                multiple: true,
                prompt: Some("Add".into()),
                types: vec!["coffee".into(), ".png".into()],
                directory: Some("/tmp".into()),
                ..Default::default()
            };
            let save_opts = SaveOptions {
                name: Some("Untitled.coffee".into()),
                prompt: Some("Export".into()),
                types: vec!["coffee".into()],
                directory: Some("/tmp".into()),
                sheet: false,
            };
            let alert_opts = AlertOptions {
                title: "Save changes?".into(),
                message: "They will be lost.".into(),
                buttons: vec!["Save".into(), "Cancel".into(), "Don't Save".into()],
                suppression: Some("Don't ask again".into()),
                style: AlertStyle::Critical,
                modal: false,
                destructive: vec![2],
            };
            let open = make_open_panel(&open_opts);
            let save = make_save_panel(&save_opts);
            let alert = make_alert(&alert_opts);
            // SAFETY: reads on the live pickers and alert made above, on the main thread.
            let mut out = unsafe {
                let titles = |alert: Id| -> Vec<String> {
                    let actions: Id = send(alert, sel!("actions"), ());
                    let count: usize = send(actions, sel!("count"), ());
                    (0..count).map(|i| string_from(send(send::<_, Id>(actions, sel!("objectAtIndex:"), (i,)), sel!("title"), ()))).collect()
                };
                let destructive = |alert: Id| -> Vec<String> {
                    let actions: Id = send(alert, sel!("actions"), ());
                    let count: usize = send(actions, sel!("count"), ());
                    (0..count)
                        .filter(|&i| send::<_, isize>(send::<_, Id>(actions, sel!("objectAtIndex:"), (i,)), sel!("style"), ()) == ACTION_DESTRUCTIVE)
                        .map(|i| string_from(send(send::<_, Id>(actions, sel!("objectAtIndex:"), (i,)), sel!("title"), ())))
                        .collect()
                };
                let titles = titles(alert);
                let buttons: Vec<&str> = titles.iter().map(String::as_str).take(alert_opts.buttons.len()).collect();
                let save_types =
                    PICKERS.with_borrow(|p| p.get(&(save as usize)).map(|p| p.types.clone())).unwrap_or_default();
                let built = format!(
                    "open: files={} folders={} multiple={} prompt={} types={} folder={}\n\
                     save: name={} prompt={} types={} other_types={} folder={}\n\
                     alert: title={} message={} buttons={} suppression={} style={} destructive={}\n",
                    open_opts.files,
                    open_opts.dirs,
                    send::<_, bool>(open, sel!("allowsMultipleSelection"), ()),
                    open_opts.prompt.clone().unwrap_or_default(),
                    open_opts.types.join(","),
                    open_opts.directory.as_ref().map_or(String::new(), |d| d.display().to_string()),
                    save_opts.name.clone().unwrap_or_default(),
                    save_opts.prompt.clone().unwrap_or_default(),
                    save_types.join(","),
                    "an exported copy",
                    save_opts.directory.as_ref().map_or(String::new(), |d| d.display().to_string()),
                    string_from(send(alert, sel!("title"), ())),
                    string_from(send(alert, sel!("message"), ())),
                    buttons.join(","),
                    titles.get(alert_opts.buttons.len()).cloned().unwrap_or_else(|| "none".into()),
                    if send::<_, Id>(alert, sel!("preferredAction"), ()) == NIL { "none" } else { "alert" },
                    destructive(alert).join(","),
                );
                PICKERS.with_borrow_mut(|p| {
                    p.remove(&(open as usize));
                    p.remove(&(save as usize));
                });
                if let Some(token) = token_of(alert) {
                    SUPPRESS_AT.with_borrow_mut(|s| s.remove(&token));
                }
                built
            };
            for controller in presented() {
                if is_alert(controller) || is_picker(controller) || is_share(controller) {
                    out += &format!("live: {}\n", sheet_summary(controller));
                }
            }
            out
        })
    }

    /// The app's windows: its scenes' first, since a scene-based app is where its windows are, and the
    /// app's own list only when it has no scene.
    fn windows() -> Vec<Id> {
        if crate::platform::embedded() {
            return Vec::new();
        }
        // SAFETY: UIKit getters on live objects, on the main thread; a scene's windows are an array.
        unsafe {
            let mut out: Vec<Id> = Vec::new();
            let app: Id = send(class!("UIApplication").0, sel!("sharedApplication"), ());
            let scenes: Id = send(app, sel!("connectedScenes"), ());
            let list: Id = send(scenes, sel!("allObjects"), ());
            let count: usize = if list == NIL { 0 } else { send(list, sel!("count"), ()) };
            for i in 0..count {
                let scene: Id = send(list, sel!("objectAtIndex:"), (i,));
                if !send::<_, bool>(scene, sel!("isKindOfClass:"), (class!("UIWindowScene").0,)) {
                    continue;
                }
                let windows: Id = send(scene, sel!("windows"), ());
                let count: usize = send(windows, sel!("count"), ());
                for k in 0..count {
                    out.push(send(windows, sel!("objectAtIndex:"), (k,)));
                }
            }
            if out.is_empty() {
                let windows: Id = send(app, sel!("windows"), ());
                let count: usize = send(windows, sel!("count"), ());
                for k in 0..count {
                    out.push(send(windows, sel!("objectAtIndex:"), (k,)));
                }
            }
            out
        }
    }

    /// Every window's root view controller: what a sheet is presented over.
    fn roots() -> Vec<Id> {
        let mut out: Vec<Id> = Vec::new();
        for window in windows() {
            // SAFETY: a live UIWindow, on the main thread.
            let root: Id = unsafe { send(window, sel!("rootViewController"), ()) };
            if root != NIL {
                out.push(root);
            }
        }
        out
    }

    /// The controllers presented over the app's windows, oldest first: what a `coffee ios run` app
    /// shows on top of its own content, which a headless run (`run_test`) has none of. A sheet is
    /// presented by the window it belongs to, so walking every window finds it wherever it is.
    fn presented() -> Vec<Id> {
        drain_answered_early();
        let mut out: Vec<Id> = Vec::new();
        for root in roots() {
            let mut here = root;
            loop {
                // SAFETY: live view controllers, on the main thread.
                let (next, dismissing): (Id, bool) = unsafe {
                    let next: Id = send(here, sel!("presentedViewController"), ());
                    let dismissing = next != NIL && send::<_, bool>(next, sel!("isBeingDismissed"), ());
                    (next, dismissing)
                };
                if next == NIL {
                    break;
                }
                if !dismissing && !out.contains(&next) {
                    out.push(next);
                }
                here = next;
            }
        }
        REQUESTED.with_borrow(|r| {
            for &(_, controller) in r {
                if !out.contains(&controller) {
                    out.push(controller);
                }
            }
        });
        out
    }

    /// Whether `controller` is one of the app's alerts: a `UIAlertController` shown as an alert, not
    /// the action sheet a menu pops up over its control.
    fn is_alert(controller: Id) -> bool {
        // SAFETY: `isKindOfClass:` and `preferredStyle` on a live controller, on the main thread.
        unsafe {
            send::<_, bool>(controller, sel!("isKindOfClass:"), (class!("UIAlertController").0,))
                && send::<_, isize>(controller, sel!("preferredStyle"), ()) == ALERT_STYLE
        }
    }

    /// Whether `controller` is an open or save panel: a document picker.
    fn is_picker(controller: Id) -> bool {
        // SAFETY: `isKindOfClass:` on a live controller, on the main thread.
        unsafe { send::<_, bool>(controller, sel!("isKindOfClass:"), (class!("UIDocumentPickerViewController").0,)) }
    }

    /// The titles of an alert's actions, in order: its buttons, then its suppression row if it has one.
    fn action_titles(alert: Id) -> Vec<String> {
        // SAFETY: reads on a live UIAlertController, on the main thread.
        unsafe {
            let actions: Id = send(alert, sel!("actions"), ());
            let count: usize = send(actions, sel!("count"), ());
            (0..count).map(|i| string_from(send(send::<_, Id>(actions, sel!("objectAtIndex:"), (i,)), sel!("title"), ()))).collect()
        }
    }

    /// The styles of an alert's actions, in order, to find the one UIKit draws as cancel.
    fn action_styles(alert: Id) -> Vec<isize> {
        // SAFETY: reads on a live UIAlertController, on the main thread.
        unsafe {
            let actions: Id = send(alert, sel!("actions"), ());
            let count: usize = send(actions, sel!("count"), ());
            (0..count).map(|i| send::<_, isize>(send::<_, Id>(actions, sel!("objectAtIndex:"), (i,)), sel!("style"), ())).collect()
        }
    }

    /// Dismisses `controller` with no animation: the inspector answers one sheet and the next is
    /// presented at once, and UIKit's 350 ms slide out would still be running.
    fn dismiss(controller: Id) {
        // SAFETY: a controller presented over one of the app's windows, on the main thread; calling
        // dismiss on its presenter takes down `controller` itself, even if it presented a child.
        unsafe {
            let presenter: Id = send(controller, sel!("presentingViewController"), ());
            if presenter == NIL && REQUESTED.with_borrow(|r| r.iter().any(|&(_, c)| c == controller)) {
                let kept: Id = send(controller, sel!("retain"), ());
                ANSWERED_EARLY.with_borrow_mut(|e| e.push(kept));
                return;
            }
            let target = if presenter != NIL { presenter } else { controller };
            let _: () = send(target, sel!("dismissViewControllerAnimated:completion:"), (false, NIL));
        }
    }

    /// One line about a sheet on screen: an alert with its buttons, an open or save panel with what it
    /// was asked for, or a share sheet with its text.
    fn sheet_summary(controller: Id) -> String {
        if is_alert(controller) {
            // SAFETY: reads on the live alert, on the main thread.
            let (title, message) = unsafe {
                (string_from(send(controller, sel!("title"), ())), string_from(send(controller, sel!("message"), ())))
            };
            format!("alert {title:?}: {message:?}  buttons {:?}", action_titles(controller))
        } else if is_picker(controller) {
            PICKERS.with_borrow(|p| p.get(&(controller as usize)).cloned()).unwrap_or_default().line()
        } else {
            format!("share sheet {:?}", share_text(controller))
        }
    }

    /// What `coffee sheet` says about the sheets on screen, oldest first: an alert's buttons numbered
    /// so `coffee sheet N` can press one.
    fn list_shown(shown: &[Id]) -> String {
        let mut out = String::new();
        for (i, &controller) in shown.iter().enumerate() {
            if is_alert(controller) {
                out += &format!("{i}  {}\n", sheet_summary(controller));
                for (n, title) in action_titles(controller).iter().enumerate() {
                    out += &format!("{n}  alert {title:?}\n");
                }
            } else {
                out += &format!("{i}  {}\n", sheet_summary(controller));
            }
        }
        out
    }

    /// Answers the alert on screen at `place`, the index of one of its actions: its suppression row
    /// (the action after the last button) ticks itself and answers the first button, as pressing it
    /// does; any other answers for the button at that place.
    fn answer_alert(alert: Id, token: u64, titles: &[String], place: usize) -> String {
        if place >= titles.len() {
            return format!("error: the alert has {} actions: sheet N presses one, or sheet cancel dismisses it\n", titles.len());
        }
        let suppressed = SUPPRESS_AT.with_borrow(|s| s.get(&token) == Some(&place));
        if suppressed {
            SUPPRESSED.with_borrow_mut(|s| s.push(token));
        }
        dismiss(alert);
        SUPPRESS_AT.with_borrow_mut(|s| s.remove(&token));
        answered(token, if suppressed { FIRST_BUTTON } else { FIRST_BUTTON + place as isize });
        "ok\n".into()
    }

    /// The response an alert gives when it is cancelled rather than answered: its cancel action's, if
    /// UIKit draws one, else a button titled "Cancel", else the last non-destructive button (skipping
    /// any suppression row).
    fn cancel_response(alert: Id) -> isize {
        let styles = action_styles(alert);
        let titles = action_titles(alert);
        let count = token_of(alert)
            .and_then(|token| SUPPRESS_AT.with_borrow(|s| s.get(&token).copied()))
            .unwrap_or(styles.len())
            .min(styles.len());
        let place = styles[..count]
            .iter()
            .position(|&style| style == ACTION_CANCEL)
            .or_else(|| titles[..count].iter().position(|t| t.eq_ignore_ascii_case("cancel")))
            .or_else(|| styles[..count].iter().rposition(|&style| style != ACTION_DESTRUCTIVE))
            .unwrap_or(count.saturating_sub(1));
        FIRST_BUTTON + place as isize
    }

    /// Dismisses the alert on screen as its Cancel button would.
    fn cancel_alert(alert: Id, token: u64) -> String {
        let response = cancel_response(alert);
        dismiss(alert);
        SUPPRESS_AT.with_borrow_mut(|s| s.remove(&token));
        answered(token, response);
        "ok\n".into()
    }

    /// `coffee sheet` against what is on screen: a `coffee ios run` app presents the real alert, share
    /// sheet or document picker, so the inspector lists it there and answers it where it is. None when
    /// nothing of the app's is presented, and the headless queue is what `coffee sheet` reads.
    fn inspect_shown(arg: Option<&str>) -> Option<String> {
        let shown: Vec<Id> = presented().into_iter().filter(|&c| is_alert(c) || is_picker(c) || is_share(c)).collect();
        if shown.is_empty() {
            return None;
        }
        let Some(arg) = arg else {
            return Some(list_shown(&shown) + "(on screen)\n");
        };
        let top = *shown.last().expect("shown is not empty");
        let Some(token) = token_of(top) else {
            return Some("error: what is on screen wasn't put up by cx.alert, cx.open_panel, cx.save_panel or cx.share, so there is nothing to answer\n".into());
        };
        if is_alert(top) {
            let titles = action_titles(top);
            return Some(match arg {
                "cancel" => cancel_alert(top, token),
                n => match n.parse::<usize>() {
                    Ok(place) => answer_alert(top, token, &titles, place),
                    Err(_) => format!("error: the alert has {} actions: sheet N presses one, or sheet cancel dismisses it\n", titles.len()),
                },
            });
        }
        if is_picker(top) {
            return Some(match arg {
                "ok" => {
                    dismiss(top);
                    answered(token, OK);
                    "ok\n".into()
                }
                "cancel" => {
                    dismiss(top);
                    answered(token, 0);
                    "ok\n".into()
                }
                _ => "error: a panel is answered with `sheet ok` or `sheet cancel`\n".into(),
            });
        }
        dismiss(top);
        answered(token, 0);
        Some("ok\n".into())
    }

    /// `coffee sheet [N | ok | cancel]`: answers the alert, share sheet or document picker on screen
    /// where it is (a `coffee ios run` app presents the real one), or lists and answers the ones a
    /// headless app queued, as the AppKit side does.
    pub(crate) fn inspect_sheet(arg: Option<&str>) -> String {
        if let Some(answer) = inspect_shown(arg) {
            return answer;
        }
        let Some((token, object)) = UNSHOWN.with_borrow(|u| u.first().copied()) else {
            return "no alert or panel is waiting\n".into();
        };
        // SAFETY: reads on the alert or picker kept in `UNSHOWN`, on the main thread.
        let (alert, buttons) = unsafe {
            let alert = send::<_, bool>(object, sel!("isKindOfClass:"), (class!("UIAlertController").0,));
            let actions: Id = if alert { send(object, sel!("actions"), ()) } else { NIL };
            let count: usize = if alert { send(actions, sel!("count"), ()) } else { 0 };
            let titles: Vec<String> = (0..count).map(|i| string_from(send(send::<_, Id>(actions, sel!("objectAtIndex:"), (i,)), sel!("title"), ()))).collect();
            (alert, titles)
        };
        let response = match arg {
            None => {
                return UNSHOWN.with_borrow(|u| {
                    let mut out = String::new();
                    for (i, &(_, o)) in u.iter().enumerate() {
                        // SAFETY: as above.
                        let line = unsafe {
                            if send::<_, bool>(o, sel!("isKindOfClass:"), (class!("UIAlertController").0,)) {
                                let actions: Id = send(o, sel!("actions"), ());
                                let count: usize = send(actions, sel!("count"), ());
                                let titles: Vec<String> =
                                    (0..count).map(|k| string_from(send(send::<_, Id>(actions, sel!("objectAtIndex:"), (k,)), sel!("title"), ()))).collect();
                                format!("alert {:?}: {:?}  buttons {:?}", string_from(send(o, sel!("title"), ())), string_from(send(o, sel!("message"), ())), titles)
                            } else if is_share(o) {
                                format!("share sheet {:?}", share_text(o))
                            } else {
                                PICKERS.with_borrow(|p| p.get(&(o as usize)).cloned()).unwrap_or_default().line()
                            }
                        };
                        out += &format!("{i}  {line}\n");
                    }
                    out + "(not shown: the app is headless)\n"
                });
            }
            Some("ok") if !alert => OK,
            Some("cancel") if !alert => 0,
            Some("cancel") => {
                SUPPRESS_AT.with_borrow_mut(|s| s.remove(&token));
                cancel_response(object)
            }
            Some(n) if alert => match n.parse::<usize>() {
                Ok(place) if place < buttons.len() => {
                    let suppressed = SUPPRESS_AT.with_borrow(|s| s.get(&token) == Some(&place));
                    if suppressed {
                        SUPPRESSED.with_borrow_mut(|s| s.push(token));
                    }
                    SUPPRESS_AT.with_borrow_mut(|s| s.remove(&token));
                    FIRST_BUTTON + if suppressed { 0 } else { place as isize }
                }
                _ => return format!("error: the alert has {} actions: sheet N presses one\n", buttons.len()),
            },
            Some(_) => return "error: a panel is answered with `sheet ok` or `sheet cancel`\n".into(),
        };
        UNSHOWN.with_borrow_mut(|u| u.retain(|&(t, _)| t != token));
        answered(token, response);
        "ok\n".into()
    }
}

#[cfg(target_os = "macos")]
pub use appkit::*;
#[cfg(target_os = "ios")]
pub use uikit::*;
