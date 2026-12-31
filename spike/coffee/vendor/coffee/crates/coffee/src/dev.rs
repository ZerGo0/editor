//! The host side of `coffee dev`: runs an app from its dylib and hot-reloads new builds in place.
//!
//! The CLI builds the framework once as a Rust dylib, plus a tiny host executable linked to it
//! (`fn main() { coffee::dev::host_main() }`), builds the app as a dylib, and starts the host with
//! it. After each rebuild the CLI writes `reload <path>` to the host's stdin. The host loads the
//! new dylib beside the old ones and never unloads old code, so anything still pointing into it
//! (a timer's closure, an entity's drop glue) stays valid. It re-binds every view's render
//! function to the new code by symbol name and renders every window right away, so no node or
//! handler built by old code survives, and entity state is kept. That's only sound while every
//! type keeps its definition, so the CLI compares definitions between builds and restarts the
//! host with fresh state instead of reloading when one changed.
//!
//! Each build is its own image with its own statics. Three kinds are carried over, before the new
//! build's code first runs, so old values and new code agree:
//!
//! - `thread_local!`s: the new build's are pointed at the first build's storage (their Mach-O
//!   descriptors are copied), so every build reads and writes one value per thread. Sound because
//!   the CLI restarts when a thread-local's declared type changes.
//! - objc2 `define_class!` classes: the runtime keeps the first build's class, and objects made by
//!   one build reach the next. objc2 keeps each class's pointer and ivar offsets in statics it
//!   only fills when that build first registers the class, so the host fills them from the
//!   registered class (by the names objc2 exports them under), and points the class's methods at
//!   the new build's functions of the same symbol name, so a method body's edit shows too. The
//!   CLI restarts when a class's ivars or a method's signature change.
//!
//! - Plain `static`s the CLI names as safe to carry (atomics and once-cells, whose old copy nothing
//!   moves out of): the new build's bytes are copied from the previous build's, by symbol name,
//!   when both lay the static out the same. The rest (locks, `static mut`) start fresh.
//!
//! Replies to the CLI are stdout lines starting with `TAG`; everything else on stdout is the app's.
//!
//! This is a macOS host: it loads app code from dylibs and swaps their functions in place, which an
//! iOS app can't do (no dlopen of its own code, and the app is one signed binary). `coffee ios dev`
//! runs the app in the simulator and rebuilds it instead, so on iOS only [`TAG`] and a
//! [`host_main`] that says so are compiled.

#[cfg(target_os = "macos")]
use crate::app::Cx;
#[cfg(target_os = "macos")]
use crate::node::RenderFn;
#[cfg(target_os = "macos")]
use crate::sys::dyld::{self, Image};
#[cfg(target_os = "macos")]
use crate::sys::objc;
#[cfg(target_os = "macos")]
use crate::sys::{dispatch, dispatch_main_after, main_queue};
#[cfg(target_os = "macos")]
use std::cell::RefCell;
#[cfg(target_os = "macos")]
use std::collections::BTreeSet;
#[cfg(target_os = "macos")]
use std::ffi::{c_void, CString};
#[cfg(target_os = "macos")]
use std::io::BufRead;
#[cfg(target_os = "macos")]
use std::time::Instant;

/// Starts every line the host writes for the CLI.
pub const TAG: &str = "\u{1}coffee-dev ";

/// The dev host's `main`: loads the app dylib named by the first argument and runs it.
#[cfg(target_os = "macos")]
pub fn host_main() -> ! {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("coffee dev host: usage: <host> <app.dylib>");
        std::process::exit(2)
    };
    let entry = dyld::load(&path, "coffee_dev_main").unwrap_or_else(|e| {
        eprintln!("coffee dev host: {e}");
        std::process::exit(1)
    });
    let Some(image) = Image::containing(entry) else {
        eprintln!("coffee dev host: can't read {path}'s symbol table");
        std::process::exit(1)
    };
    BUILDS.with_borrow_mut(|b| b.add(image));
    std::thread::Builder::new().name("coffee-dev".into()).spawn(read_commands).expect("spawn coffee-dev thread");
    report_ready();
    // SAFETY: `coffee_dev_main` is the `fn()` that `coffee::app!` defines in debug builds.
    let entry = unsafe { std::mem::transmute::<*const c_void, fn()>(entry as *const c_void) };
    entry();
    std::process::exit(0)
}

/// iOS: there is no hot-reload host there, because an app can't load its own new code into the
/// running process. Kept so the symbol exists and fails with the fix rather than a link error.
#[cfg(target_os = "ios")]
pub fn host_main() -> ! {
    panic!("coffee dev hot-reload is macOS-only; use `coffee ios dev`")
}

#[cfg(target_os = "macos")]
/// Runs each stdin line as a command on the main thread. Quits when the CLI goes away.
fn read_commands() {
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        dispatch(main_queue(), move || crate::task::with_cx(move |cx| println!("{TAG}{}", command(cx, line.trim()))));
    }
    dispatch(main_queue(), || std::process::exit(0));
}

#[cfg(target_os = "macos")]
/// Tells the CLI the app is up, with its window titles, once setup ran and every window rendered.
fn report_ready() {
    dispatch_main_after(0.005, || {
        let titles = crate::task::try_with_cx(|cx| {
            let rendered = cx.windows.open().all(|w| !cx.slots[cx.windows[w].root as usize].dirty);
            rendered.then(|| {
                let mut titles = String::new();
                for (i, w) in cx.windows.open().enumerate() {
                    if i != 0 {
                        titles.push_str(", ");
                    }
                    titles.push_str(&cx.windows[w].title);
                }
                titles
            })
        });
        match titles.flatten() {
            Some(t) => println!("{TAG}ready {t}"),
            None => report_ready(),
        }
    });
}

#[cfg(target_os = "macos")]
fn command(cx: &mut Cx, line: &str) -> String {
    match line.split_once(' ').unwrap_or((line, "")) {
        ("reload", path) => reload(cx, path).unwrap_or_else(|e| format!("error {e}")),
        ("statics", names) => {
            let (carried, fresh) = names.split_once('|').unwrap_or((names, ""));
            BUILDS.with_borrow_mut(|b| (b.carried, b.fresh) = (suffixes(carried), suffixes(fresh)));
            "statics".into()
        }
        _ => format!("error unknown command {line:?}"),
    }
}

#[cfg(target_os = "macos")]
/// Loads a new build and swaps it in. Replies `patched <views rendered> <total µs> <dlopen µs>
/// <thread-locals shared> <classes adopted> <methods re-pointed>`.
#[cold]
fn reload(cx: &mut Cx, path: &str) -> Result<String, String> {
    let start = Instant::now();
    let entry = dyld::load(path, "coffee_dev_main")?;
    let t_load = start.elapsed();
    let image = Image::containing(entry).ok_or("can't read the new build's symbol table")?;
    let (shared, adopted, copied) = BUILDS.with_borrow_mut(|b| b.add(image));
    let open: Vec<usize> = cx.windows.open().collect();
    let roots: Vec<u32> = open.iter().map(|&w| cx.windows[w].root).collect();
    let olds: Vec<(usize, RenderFn)> = cx.slots.iter().enumerate().filter_map(|(id, s)| Some((id, s.render?))).collect();
    let fns: Vec<usize> = olds.iter().map(|&(_, f)| f as usize).collect();
    let moved = BUILDS.with_borrow(|b| b.translate(&fns));
    let mut rebound = Vec::with_capacity(olds.len());
    for (&(id, old), new) in olds.iter().zip(moved) {
        let render = match new {
            // SAFETY: `p` is the new build's function with the same symbol name as a render
            // function. rustc derives that name from the item's path and generic arguments, so
            // the two have the same signature; the image it's in is never unloaded.
            Some(p) => Some(unsafe { std::mem::transmute::<*const c_void, RenderFn>(p as *const c_void) }),
            None if dyld::image_base(old as usize) == dyld::image_base(host_main as fn() -> ! as usize) => Some(old),
            None => None,
        };
        if render.is_none() && roots.contains(&(id as u32)) {
            return Err(format!("the new build has no render function for `{}`", cx.slots[id].type_name));
        }
        rebound.push((id, render));
    }
    #[cfg(all(feature = "preheat", target_os = "macos"))]
    for &w in &open { cx.cancel_preloads(w); }
    let methods = BUILDS.with_borrow(|b| b.repoint_methods());
    crate::menu::rebuild(cx, &|f| BUILDS.with_borrow(|b| b.translate(&[f])[0]));
    for (id, render) in rebound {
        let slot = &mut cx.slots[id];
        slot.render = render;
        slot.dirty = true;
    }
    for &w in &open {
        cx.windows[w].item_trees.clear();
        cx.frame(w, crate::sys::media_time());
    }
    let rendered = cx.slots.iter().filter(|s| s.render.is_some() && !s.dirty).count();
    Ok(format!("patched {rendered} {} {} {shared} {adopted} {methods} {copied}", start.elapsed().as_micros(), t_load.as_micros()))
}

#[cfg(target_os = "macos")]
thread_local! {
    /// The builds this host has loaded. Main thread only.
    static BUILDS: RefCell<Builds> = RefCell::new(Builds::default());
}

#[cfg(target_os = "macos")]
#[derive(Default)]
struct Builds {
    /// Every build, oldest first. None is ever unloaded.
    images: Vec<Image>,
    /// Each thread-local variable's descriptor in the first build that had it, by symbol name.
    thread_locals: Vec<(String, usize)>,
    /// objc2 `define_class!` statics in every build, filled or not.
    classes: Vec<ClassStatics>,
    /// Symbol suffixes of the app's plain statics a patch carries over, and of those it doesn't.
    carried: Vec<String>,
    fresh: Vec<String>,
}

#[cfg(target_os = "macos")]
/// The statics objc2 0.6's `define_class!` keeps for one class in one build, which it exports as
/// `__CLASS_<name>`, `__IVAR_OFFSET_<name>` and `__DROP_FLAG_OFFSET_<name>`.
struct ClassStatics {
    name: CString,
    class: usize,
    ivars: Option<usize>,
    drop_flag: Option<usize>,
    /// True once they hold the registered class.
    filled: bool,
}

#[cfg(target_os = "macos")]
/// A sorted, borrowed index shared by the offset and plain-static tables. Sorting by
/// original position on a tie preserves the last definition, as map insertion does.
struct Names<'a>(Vec<(&'a str, usize)>);

#[cfg(target_os = "macos")]
impl<'a> Names<'a> {
    fn new(names: impl Iterator<Item = &'a str>) -> Self {
        let mut entries: Vec<_> = names.enumerate().map(|(i, name)| (name, i)).collect();
        entries.sort_unstable();
        Self(entries)
    }

    fn get(&self, name: &str) -> Option<usize> {
        let i = self.0.partition_point(|&(n, _)| n <= name);
        self.0[..i].last().filter(|&&(n, _)| n == name).map(|&(_, i)| i)
    }
}

#[cfg(target_os = "macos")]
impl Builds {
    /// Takes in a newly loaded build: points its thread-locals at the ones the app already has,
    /// fills its `define_class!` statics for classes already registered, and copies the carried
    /// plain statics from the previous build. Returns how many of each.
    fn add(&mut self, image: Image) -> (usize, usize, usize) {
        let mut shared = 0;
        for (name, desc) in image.thread_locals() {
            match self.thread_locals.binary_search_by(|(n, _)| n.cmp(&name)) {
                // SAFETY: same symbol name, so the same variable of the same type (the CLI restarts
                // when a thread-local's type changes), and the new build hasn't run yet.
                Ok(i) => {
                    unsafe { dyld::share_thread_local(desc, self.thread_locals[i].1) };
                    shared += 1;
                }
                Err(i) => self.thread_locals.insert(i, (name, desc)),
            }
        }
        let classes = image.with_prefix(b"___CLASS_");
        if !classes.is_empty() {
            let ivars = image.with_prefix(b"___IVAR_OFFSET_");
            let flags = image.with_prefix(b"___DROP_FLAG_OFFSET_");
            let ivar_names = Names::new(ivars.iter().map(|(n, _)| n.as_str()));
            let flag_names = Names::new(flags.iter().map(|(n, _)| n.as_str()));
            for (name, class) in classes {
                let ivars = ivar_names.get(&name).map(|i| ivars[i].1);
                let drop_flag = flag_names.get(&name).map(|i| flags[i].1);
                if let Ok(name) = CString::new(name) {
                    self.classes.push(ClassStatics { name, class, ivars, drop_flag, filled: false });
                }
            }
        }
        let copied = self.images.last().map_or(0, |old| self.carry_statics(old, &image));
        self.images.push(image);
        (shared, self.adopt_classes(), copied)
    }

    /// Copies each carried plain static from `old` into `new`, where both builds have it under the
    /// same symbol and with the same room. Returns how many.
    fn carry_statics(&self, old: &Image, new: &Image) -> usize {
        if self.carried.is_empty() {
            return 0;
        }
        let want = |sym: &str| carries(sym, &self.carried, &self.fresh);
        let before = old.statics(want);
        let names = Names::new(before.iter().map(|(n, _, _)| n.as_str()));
        let mut copied = 0;
        for (name, at, len) in new.statics(want) {
            let Some(i) = names.get(&name) else { continue };
            let (_, from, old_len) = before[i];
            if old_len == len && len > 0 {
                // SAFETY: the same static in two builds of the app with the same type (the CLI
                // restarts when a carried static's type changes) and the same room after it, and
                // the new build hasn't run. The CLI only carries atomics and once-cells: any bytes
                // an atomic holds are valid, and nothing moves a value out of a once-cell through
                // the shared reference a static gives, so two builds holding one value is sound.
                unsafe { std::ptr::copy_nonoverlapping(from as *const u8, at as *mut u8, len) };
                copied += 1;
            }
        }
        copied
    }

    /// Fills every build's statics for each `define_class!` class the runtime has registered, so
    /// any build's code can reach the ivars of an object another build made. Returns how many.
    fn adopt_classes(&mut self) -> usize {
        let mut adopted = 0;
        for c in self.classes.iter_mut().filter(|c| !c.filled) {
            let Some(cls) = objc::class_named(&c.name) else { continue };
            // SAFETY: these are objc2's `SyncUnsafeCell<MaybeUninit<_>>` statics for this class
            // (a class pointer, and isize offsets), which it reads only after registering the class
            // or after this; it writes the same values then, as it asks the runtime for them too.
            unsafe {
                (c.class as *mut usize).write(cls as usize);
                if let (Some(at), Some(offset)) = (c.ivars, objc::ivar_offset(cls, c"ivars")) {
                    (at as *mut isize).write(offset);
                }
                if let (Some(at), Some(offset)) = (c.drop_flag, objc::ivar_offset(cls, c"drop_flag")) {
                    (at as *mut isize).write(offset);
                }
            }
            c.filled = true;
            adopted += 1;
        }
        adopted
    }

    /// For each of `fns`, the function with the same symbol name in the newest build, if it has
    /// one and the function is in an older build. One pass over each symbol table involved.
    fn translate(&self, fns: &[usize]) -> Vec<Option<usize>> {
        let Some((new, old)) = self.images.split_last() else { return vec![None; fns.len()] };
        let bases: Vec<Option<usize>> = fns.iter().map(|&f| dyld::image_base(f)).collect();
        let mut names = Vec::new();
        for image in old {
            let here: BTreeSet<usize> = fns.iter().zip(&bases).filter(|(_, b)| **b == Some(image.base())).map(|(f, _)| *f).collect();
            if !here.is_empty() {
                names.extend(image.names_at(&here));
            }
        }
        if names.is_empty() {
            return vec![None; fns.len()];
        }
        names.sort_unstable_by_key(|&(f, _)| f);
        let wanted: BTreeSet<String> = names.iter().map(|(_, n)| n.clone()).collect();
        let found = new.lookup_all(&wanted);
        fns.iter().map(|f| {
            let i = names.binary_search_by_key(f, |&(addr, _)| addr).ok()?;
            found.get(&names[i].1).copied()
        }).collect()
    }

    /// Points every method of the app's registered `define_class!` classes whose function is in an
    /// older build at the newest build's function of the same symbol name. Returns how many moved.
    fn repoint_methods(&self) -> usize {
        let mut names: Vec<&CString> = Vec::new();
        for class in &self.classes {
            if let Err(i) = names.binary_search(&&class.name) {
                names.insert(i, &class.name);
            }
        }
        let mut methods = Vec::new();
        for cls in names.into_iter().filter_map(|n| objc::class_named(n)) {
            for m in objc::methods(cls).into_iter().chain(objc::methods(objc::metaclass(cls))) {
                methods.push((m, m.imp()));
            }
        }
        let imps: Vec<usize> = methods.iter().map(|&(_, imp)| imp).collect();
        let mut moved = 0;
        for ((m, _), new) in methods.into_iter().zip(self.translate(&imps)) {
            if let Some(new) = new {
                // SAFETY: the new build's function of the same symbol name, so the same method with
                // the same signature (the CLI restarts when a define_class! method's signature or
                // selector changes); its image is never unloaded.
                unsafe { m.set_imp(new) };
                moved += 1;
            }
        }
        moved
    }
}

#[cfg(target_os = "macos")]
/// A v0 symbol ends with `<length><name>` (`__RNvNtCs.._3app5state5CACHE`). Format each
/// suffix once on receipt, not for every comparison in both builds' symbol tables.
fn suffixes(names: &str) -> Vec<String> {
    let mut v: Vec<_> = names.split_whitespace().map(|n| format!("{}{n}", n.len())).collect();
    v.sort_unstable();
    v.dedup();
    v
}

#[cfg(target_os = "macos")]
/// True if `sym` ends like a carried static and no fresh static could be it.
fn carries(sym: &str, carried: &[String], fresh: &[String]) -> bool {
    let named = |n: &String| sym.ends_with(n);
    sym.starts_with("__RNv") && carried.iter().any(named) && !fresh.iter().any(named)
}
