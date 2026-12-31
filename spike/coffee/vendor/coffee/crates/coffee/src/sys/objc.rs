//! The Objective-C runtime, reached directly. `send` is objc_msgSend with the
//! argument and return types spelled by the caller, so the ABI is whatever Rust
//! types you pass: CGFloat is f64, NSInteger is isize, NSUInteger is usize, BOOL is bool.

use std::ffi::{c_char, c_void, CStr};

pub type Id = *mut c_void;
pub const NIL: Id = std::ptr::null_mut();

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Sel(pub *const c_void);

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Class(pub Id);

#[link(name = "objc")]
unsafe extern "C" {
    pub fn objc_getClass(name: *const c_char) -> Id;
    pub fn sel_registerName(name: *const c_char) -> *const c_void;
    pub fn objc_msgSend();
    pub fn objc_msgSendSuper();
    pub fn objc_allocateClassPair(superclass: Id, name: *const c_char, extra: usize) -> Id;
    pub fn objc_registerClassPair(cls: Id);
    pub fn class_addMethod(cls: Id, sel: Sel, imp: *const c_void, types: *const c_char) -> bool;
    pub fn class_addIvar(cls: Id, name: *const c_char, size: usize, align: u8, types: *const c_char) -> bool;
    pub fn class_addProtocol(cls: Id, protocol: Id) -> bool;
    pub fn objc_getProtocol(name: *const c_char) -> Id;
    pub fn object_getInstanceVariable(obj: Id, name: *const c_char, out: *mut *mut c_void) -> Id;
    pub fn object_setInstanceVariable(obj: Id, name: *const c_char, value: *mut c_void) -> Id;
    pub fn objc_autoreleasePoolPush() -> *mut c_void;
    pub fn objc_autoreleasePoolPop(pool: *mut c_void);
    pub fn objc_retain(obj: Id) -> Id;
    pub fn objc_release(obj: Id);
    fn class_getInstanceVariable(cls: Id, name: *const c_char) -> *mut c_void;
    fn ivar_getOffset(ivar: *mut c_void) -> isize;
    fn class_copyMethodList(cls: Id, count: *mut u32) -> *mut *mut c_void;
    fn method_getImplementation(m: *mut c_void) -> *const c_void;
    fn method_setImplementation(m: *mut c_void, imp: *const c_void) -> *const c_void;
    fn object_getClass(obj: Id) -> Id;
    pub fn objc_setAssociatedObject(object: Id, key: *const c_void, value: Id, policy: usize);
    pub fn objc_getAssociatedObject(object: Id, key: *const c_void) -> Id;
    fn class_replaceMethod(cls: Id, name: Sel, imp: *const c_void, types: *const c_char) -> *const c_void;
    fn method_getName(m: *mut c_void) -> Sel;
    fn method_getTypeEncoding(m: *mut c_void) -> *const c_char;
    fn class_getName(cls: Id) -> *const c_char;
}

/// `objc_setAssociatedObject`'s policy that keeps a bare pointer: nothing is retained or released.
pub const OBJC_ASSOCIATION_ASSIGN: usize = 0;
/// `objc_setAssociatedObject`'s policy that retains the value, non-atomically.
pub const OBJC_ASSOCIATION_RETAIN_NONATOMIC: usize = 1;

unsafe extern "C" {
    fn free(p: *mut c_void);
}

/// The registered class named `name`, if there is one.
pub fn class_named(name: &CStr) -> Option<Id> {
    // SAFETY: objc_getClass reads a NUL-terminated name and returns nil when there's no such class.
    let cls = unsafe { objc_getClass(name.as_ptr()) };
    (!cls.is_null()).then_some(cls)
}

impl Sel {
    /// The selector named `name` ("toggleRuler:"), interned.
    pub fn named(name: &str) -> Sel {
        use std::sync::atomic::{AtomicPtr, Ordering};
        static CACHE: [AtomicPtr<c_void>; 32] = [const { AtomicPtr::new(NIL) }; 32];
        let first = name.as_bytes().first().copied().unwrap_or(0) as usize;
        let slot = &CACHE[(first ^ name.len()) % CACHE.len()];
        let hit = slot.load(Ordering::Acquire);
        if !hit.is_null() && super::textinput::sel_name(Sel(hit)) == name {
            return Sel(hit);
        }
        let sel = Self::register(name);
        slot.store(sel.0.cast_mut(), Ordering::Release);
        sel
    }

    fn register(name: &str) -> Sel {
        assert!(!name.as_bytes().contains(&0), "a selector name has no NUL byte");
        if name.len() < 128 {
            let mut buf = [0u8; 128];
            buf[..name.len()].copy_from_slice(name.as_bytes());
            // SAFETY: the buffer has a trailing NUL; sel_registerName interns a copy of the name.
            return Sel(unsafe { sel_registerName(buf.as_ptr().cast()) });
        }
        let name = std::ffi::CString::new(name).expect("a selector name has no NUL byte");
        // SAFETY: as above, with a CString for an unusually long selector.
        Sel(unsafe { sel_registerName(name.as_ptr()) })
    }
}

/// Attaches `value` (retained) to `object` under the address of `key`, replacing what was there,
/// for state an object of AppKit's can carry without a subclass. Read it back with [`associated`].
pub fn set_associated(object: Id, key: &'static u8, value: Id) {
    const RETAIN_NONATOMIC: usize = 1;
    // SAFETY: both are live objects or nil, and the key is an address that lives for the program.
    unsafe { objc_setAssociatedObject(object, key as *const u8 as *const c_void, value, RETAIN_NONATOMIC) };
}

/// What [`set_associated`] attached to `object` under `key`, or nil.
pub fn associated(object: Id, key: &'static u8) -> Id {
    // SAFETY: as in `set_associated`.
    unsafe { objc_getAssociatedObject(object, key as *const u8 as *const c_void) }
}

/// The name the runtime has `cls` under: what `ClassBuilder` registered, a `$gN` suffix included.
pub fn class_name(cls: Id) -> String {
    // SAFETY: cls is a class; class_getName returns its NUL-terminated name, owned by the runtime.
    unsafe { CStr::from_ptr(class_getName(cls)) }.to_string_lossy().into_owned()
}

/// Gives `onto_cls` every instance method `from_cls` itself defines, and every class method its
/// metaclass defines, replacing the ones of the same selector: how a hot update gives a live
/// object of an older build's class the new build's methods. The object's class is never set, so
/// AppKit's key-value observers (an `NSKVONotifying_` subclass under a window) stay as they are.
pub fn copy_methods_onto(from_cls: Class, onto_cls: Class) -> usize {
    let mut copied = 0;
    for (from, onto) in [(from_cls.0, onto_cls.0), (metaclass(from_cls.0), metaclass(onto_cls.0))] {
        if from.is_null() || onto.is_null() || from == onto {
            continue;
        }
        for m in methods(from) {
            // SAFETY: m is one of `from`'s methods; its name, implementation and types are the
            // runtime's, and stay valid while the class does, which is for the life of the process.
            unsafe {
                class_replaceMethod(onto, method_getName(m.0), method_getImplementation(m.0), method_getTypeEncoding(m.0));
            }
            copied += 1;
        }
    }
    copied
}

/// The generation a hot update is installing, for the class names [`hot_allocate_class_pair`] makes.
pub static HOT_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(2);

/// `objc_allocateClassPair` for a newly loaded build: when a class of that name is already
/// registered (an older build's, perhaps with other ivars), allocates `<name>$g<generation>`
/// instead, so both builds' objects keep their own layout. `rebind_symbol` puts it in place of the
/// new build's import, which catches classes other crates define as well as Coffee's.
pub extern "C" fn hot_allocate_class_pair(superclass: Id, name: *const c_char, extra: usize) -> Id {
    // SAFETY: the runtime's own function, called as the new build would have.
    let cls = unsafe { objc_allocateClassPair(superclass, name, extra) };
    if !cls.is_null() || name.is_null() {
        return cls;
    }
    // SAFETY: a class name, NUL-terminated, from the caller.
    let base = unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned();
    suffixed_class_pair(superclass, &base, extra, HOT_GENERATION.load(std::sync::atomic::Ordering::Relaxed))
}

/// Allocates `<base>$g<n>` for the first `n` from `from` that's free.
fn suffixed_class_pair(superclass: Id, base: &str, extra: usize, from: u64) -> Id {
    for n in from..from + 4096 {
        let name = std::ffi::CString::new(format!("{base}$g{n}")).expect("a class name has no NUL byte");
        // SAFETY: a NUL-terminated name; the runtime returns nil when it's taken.
        let cls = unsafe { objc_allocateClassPair(superclass, name.as_ptr(), extra) };
        if !cls.is_null() {
            return cls;
        }
    }
    NIL
}

/// The class's metaclass, which holds its class methods.
pub fn metaclass(cls: Id) -> Id {
    // SAFETY: a class is an object; object_getClass of one is its metaclass.
    unsafe { object_getClass(cls) }
}

/// The byte offset of the instance variable `name` in instances of `cls` (searching superclasses
/// too), if it has one.
pub fn ivar_offset(cls: Id, name: &CStr) -> Option<isize> {
    // SAFETY: cls is a class and name NUL-terminated; a missing ivar is null.
    let ivar = unsafe { class_getInstanceVariable(cls, name.as_ptr()) };
    // SAFETY: ivar is one of cls's ivars.
    (!ivar.is_null()).then(|| unsafe { ivar_getOffset(ivar) })
}

/// One method of a class, as the runtime holds it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Method(*mut c_void);

impl Method {
    /// The address of the function that runs the method.
    pub fn imp(self) -> usize {
        // SAFETY: self came from class_copyMethodList; methods live as long as their class.
        unsafe { method_getImplementation(self.0) as usize }
    }

    /// Makes the method run `imp` from now on.
    ///
    /// # Safety
    /// `imp` takes and returns what the method's type encoding says, and stays mapped.
    pub unsafe fn set_imp(self, imp: usize) {
        // SAFETY: the caller's contract.
        unsafe { method_setImplementation(self.0, imp as *const c_void) };
    }
}

/// The methods `cls` itself defines (not inherited ones). Pass a metaclass for class methods.
pub fn methods(cls: Id) -> Vec<Method> {
    let mut count = 0u32;
    // SAFETY: cls is a class; the list is malloc'd for us (null when empty) and freed below.
    let list = unsafe { class_copyMethodList(cls, &mut count) };
    if list.is_null() {
        return Vec::new();
    }
    // SAFETY: the list holds `count` methods.
    let out = (0..count as usize).map(|i| Method(unsafe { *list.add(i) })).collect();
    // SAFETY: class_copyMethodList's list is the caller's to free.
    unsafe { free(list.cast()) };
    out
}

#[doc(hidden)]
pub fn intern_sel(name_nul: &'static str) -> *mut c_void {
    unsafe { sel_registerName(name_nul.as_ptr().cast()) as *mut c_void }
}

#[doc(hidden)]
pub fn lookup_class(name_nul: &'static str) -> *mut c_void {
    let p = unsafe { objc_getClass(name_nul.as_ptr().cast()) };
    assert!(!p.is_null(), "objc class {} not found", name_nul.trim_end_matches('\0'));
    p
}

/// Interns a selector once per call site.
#[macro_export]
#[doc(hidden)]
macro_rules! sel {
    ($name:literal) => {{
        static CACHE: ::std::sync::atomic::AtomicPtr<::std::ffi::c_void> =
            ::std::sync::atomic::AtomicPtr::new(::std::ptr::null_mut());
        let mut p = CACHE.load(::std::sync::atomic::Ordering::Relaxed);
        if p.is_null() {
            p = $crate::sys::objc::intern_sel(concat!($name, "\0"));
            CACHE.store(p, ::std::sync::atomic::Ordering::Relaxed);
        }
        $crate::sys::objc::Sel(p)
    }};
}

/// Looks up a class once per call site. Panics if the class doesn't exist.
#[macro_export]
#[doc(hidden)]
macro_rules! class {
    ($name:literal) => {{
        static CACHE: ::std::sync::atomic::AtomicPtr<::std::ffi::c_void> =
            ::std::sync::atomic::AtomicPtr::new(::std::ptr::null_mut());
        let mut p = CACHE.load(::std::sync::atomic::Ordering::Relaxed);
        if p.is_null() {
            p = $crate::sys::objc::lookup_class(concat!($name, "\0"));
            CACHE.store(p, ::std::sync::atomic::Ordering::Relaxed);
        }
        $crate::sys::objc::Class(p)
    }};
}

/// Arguments to an Objective-C message, as a tuple.
pub trait Args {
    /// # Safety
    /// The receiver, selector, argument types and return type must match the method's real signature.
    unsafe fn send<R>(self, obj: Id, sel: Sel) -> R;
}

macro_rules! impl_args {
    ($($t:ident $i:tt),*) => {
        impl<$($t),*> Args for ($($t,)*) {
            #[inline(always)]
            unsafe fn send<R>(self, obj: Id, sel: Sel) -> R {
                let f: unsafe extern "C" fn(Id, Sel $(, $t)*) -> R =
                    unsafe { std::mem::transmute(objc_msgSend as *const ()) };
                unsafe { f(obj, sel $(, self.$i)*) }
            }
        }
    };
}
impl_args!();
impl_args!(A 0);
impl_args!(A 0, B 1);
impl_args!(A 0, B 1, C 2);
impl_args!(A 0, B 1, C 2, D 3);
impl_args!(A 0, B 1, C 2, D 3, E 4);
impl_args!(A 0, B 1, C 2, D 3, E 4, F 5);
impl_args!(A 0, B 1, C 2, D 3, E 4, F 5, G 6);
impl_args!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7);
impl_args!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8);
impl_args!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9);

/// Sends `sel` to `obj` with `args`, returning `R`.
///
/// # Safety
/// Types must match the method signature exactly; `obj` must be a live object or nil.
#[inline(always)]
pub unsafe fn send<A: Args, R>(obj: Id, sel: Sel, args: A) -> R {
    unsafe { args.send(obj, sel) }
}

#[repr(C)]
struct Super {
    receiver: Id,
    class: Id,
}

/// Sends `sel` to `obj` as an instance of `superclass`, i.e. `[super sel]` inside an override.
///
/// # Safety
/// Same contract as [`send`]. `superclass` must be the class the override's class derives from.
pub unsafe fn send_super<A: SuperArgs, R>(obj: Id, superclass: Class, sel: Sel, args: A) -> R {
    let sup = Super { receiver: obj, class: superclass.0 };
    unsafe { args.send_super(&sup as *const Super as Id, sel) }
}

/// Arguments to a `[super ...]` message, as a tuple.
pub trait SuperArgs {
    /// # Safety
    /// See [`send_super`].
    unsafe fn send_super<R>(self, sup: Id, sel: Sel) -> R;
}

macro_rules! impl_super_args {
    ($($t:ident $i:tt),*) => {
        impl<$($t),*> SuperArgs for ($($t,)*) {
            #[inline(always)]
            unsafe fn send_super<R>(self, sup: Id, sel: Sel) -> R {
                let f: unsafe extern "C" fn(Id, Sel $(, $t)*) -> R =
                    unsafe { std::mem::transmute(objc_msgSendSuper as *const ()) };
                unsafe { f(sup, sel $(, self.$i)*) }
            }
        }
    };
}
impl_super_args!();
impl_super_args!(A 0);
impl_super_args!(A 0, B 1);
impl_super_args!(A 0, B 1, C 2);

impl Class {
    /// Sends a class message, e.g. `class!("NSColor").send(sel!("blackColor"), ())`.
    ///
    /// # Safety
    /// Same contract as [`send`].
    #[inline(always)]
    pub unsafe fn send<A: Args, R>(self, sel: Sel, args: A) -> R {
        unsafe { args.send(self.0, sel) }
    }

    /// `[[Class alloc] init]`.
    pub fn alloc_init(self) -> Id {
        unsafe {
            let obj: Id = send(self.0, sel!("alloc"), ());
            send(obj, sel!("init"), ())
        }
    }
}

/// An owned (+1 retained) object, released on drop.
#[derive(Debug)]
pub struct Strong(Id);

impl Strong {
    /// Takes ownership of an object you already own (from alloc/new/copy).
    pub fn own(obj: Id) -> Strong {
        assert!(!obj.is_null(), "Strong::own(nil)");
        Strong(obj)
    }

    /// Retains an object you don't own (an autoreleased or borrowed one).
    pub fn retain(obj: Id) -> Strong {
        assert!(!obj.is_null(), "Strong::retain(nil)");
        Strong(unsafe { objc_retain(obj) })
    }

    pub fn id(&self) -> Id {
        self.0
    }
}

impl Clone for Strong {
    fn clone(&self) -> Strong {
        Strong::retain(self.0)
    }
}

impl Drop for Strong {
    fn drop(&mut self) {
        unsafe { objc_release(self.0) }
    }
}

/// Runs `f` inside an autorelease pool.
pub fn autoreleasepool<R>(f: impl FnOnce() -> R) -> R {
    let pool = unsafe { objc_autoreleasePoolPush() };
    let r = f();
    unsafe { objc_autoreleasePoolPop(pool) };
    r
}

/// Builds an Objective-C subclass at runtime.
pub struct ClassBuilder(Id);

impl ClassBuilder {
    /// A class named `name`, or `name$gN` when an earlier build of the app already registered
    /// one by that name (a hot update), so each build's instances keep their own ivars.
    pub fn new(name: &CStr, superclass: Class) -> ClassBuilder {
        let mut cls = unsafe { objc_allocateClassPair(superclass.0, name.as_ptr(), 0) };
        if cls.is_null() {
            let from = HOT_GENERATION.load(std::sync::atomic::Ordering::Relaxed);
            cls = suffixed_class_pair(superclass.0, &name.to_string_lossy(), 0, from);
        }
        assert!(!cls.is_null(), "class {name:?} already registered, and every $gN name after it too");
        ClassBuilder(cls)
    }

    /// Adds a method. `imp` must be an `extern "C" fn(Id, Sel, ...)` matching `types`.
    pub fn method(self, sel: Sel, imp: *const c_void, types: &CStr) -> Self {
        let ok = unsafe { class_addMethod(self.0, sel, imp, types.as_ptr()) };
        assert!(ok, "class_addMethod failed for {:?}", types);
        self
    }

    /// Adds a pointer-sized ivar for Rust state.
    pub fn ivar_ptr(self, name: &CStr) -> Self {
        let ok = unsafe { class_addIvar(self.0, name.as_ptr(), 8, 3, c"^v".as_ptr()) };
        assert!(ok, "class_addIvar failed for {name:?}");
        self
    }

    pub fn protocol(self, name: &CStr) -> Self {
        let p = unsafe { objc_getProtocol(name.as_ptr()) };
        assert!(!p.is_null(), "protocol {name:?} not found");
        unsafe { class_addProtocol(self.0, p) };
        self
    }

    pub fn register(self) -> Class {
        unsafe { objc_registerClassPair(self.0) };
        Class(self.0)
    }
}

/// Reads a pointer ivar added with [`ClassBuilder::ivar_ptr`].
pub fn ivar_get(obj: Id, name: &CStr) -> *mut c_void {
    let mut out = std::ptr::null_mut();
    unsafe { object_getInstanceVariable(obj, name.as_ptr(), &mut out) };
    out
}

pub fn ivar_set(obj: Id, name: &CStr, value: *mut c_void) {
    unsafe { object_setInstanceVariable(obj, name.as_ptr(), value) };
}
