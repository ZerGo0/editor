//! Objective-C blocks, built by hand from the Clang block ABI.
//!
//! A [`Callback`] owns a Rust closure. [`Callback::block`] makes a stack block literal
//! that points at it; pass [`StackBlock::as_ptr`] wherever an API takes a block. If the
//! callee keeps the block it `Block_copy`s it, and our copy/dispose helpers keep the
//! closure alive (one `Arc` count per copy) until the last copy is released. Making a
//! block doesn't allocate.

use super::objc::Id;
use std::ffi::{c_char, c_void};
use std::sync::Arc;

const BLOCK_HAS_COPY_DISPOSE: i32 = 1 << 25;
const BLOCK_HAS_SIGNATURE: i32 = 1 << 30;

unsafe extern "C" {
    static _NSConcreteStackBlock: c_void;
    static _NSConcreteGlobalBlock: c_void;
}

const BLOCK_IS_GLOBAL: i32 = 1 << 28;

/// A block that captures nothing and returns an object, `id (^)(id)`, as an event monitor's
/// handler is: declare it in a `static` with `ReturningBlock::new(invoke)`, where `invoke` gets
/// the block and the argument, and pass `as_ptr()`. Global blocks are never copied or freed.
#[repr(C)]
pub struct ReturningBlock {
    isa: *const c_void,
    flags: i32,
    reserved: i32,
    invoke: unsafe extern "C" fn(*const ReturningBlock, Id) -> Id,
    descriptor: &'static GlobalDescriptor,
}

// SAFETY: immutable after construction; the runtime only reads it.
unsafe impl Sync for ReturningBlock {}

#[repr(C)]
struct GlobalDescriptor {
    reserved: usize,
    size: usize,
    signature: *const c_char,
}

// SAFETY: as `Descriptor`.
unsafe impl Sync for GlobalDescriptor {}

static RETURNING: GlobalDescriptor =
    GlobalDescriptor { reserved: 0, size: size_of::<ReturningBlock>(), signature: c"@16@?0@8".as_ptr() };

impl ReturningBlock {
    pub const fn new(invoke: unsafe extern "C" fn(*const ReturningBlock, Id) -> Id) -> ReturningBlock {
        ReturningBlock {
            isa: &raw const _NSConcreteGlobalBlock,
            flags: BLOCK_IS_GLOBAL | BLOCK_HAS_SIGNATURE,
            reserved: 0,
            invoke,
            descriptor: &RETURNING,
        }
    }

    /// The block pointer to pass as an Objective-C block argument.
    pub fn as_ptr(&'static self) -> *const c_void {
        self as *const ReturningBlock as *const c_void
    }
}

struct Inner(Box<dyn Fn(Id, Id) + Send + Sync>);

/// A closure that can be handed to Objective-C as a `void (^)(id)` block, from any thread.
#[derive(Clone)]
pub struct Callback(Arc<Inner>);

impl Callback {
    pub fn new(f: impl Fn(Id) + Send + Sync + 'static) -> Callback {
        Self::new2(move |a, _| f(a))
    }

    /// A closure for a `void (^)(id, id)` block; make the literal with `block2`.
    pub fn new2(f: impl Fn(Id, Id) + Send + Sync + 'static) -> Callback {
        Callback(Arc::new(Inner(Box::new(f))))
    }

    /// The same as a `void (^)(id, id)` block, for a callback from `new2`.
    pub fn block2(&self) -> StackBlock {
        self.literal(&DESCRIPTOR_2)
    }

    /// A block literal for this callback, valid until it's dropped. Callees that keep it copy it.
    pub fn block(&self) -> StackBlock {
        self.literal(&DESCRIPTOR)
    }

    /// The same as a `void (^)(NSInteger)` block (completion handlers that report a response
    /// code): the integer arrives in the closure's argument, so read it with `arg as isize`.
    pub fn int_block(&self) -> StackBlock {
        self.literal(&DESCRIPTOR_INT)
    }

    fn literal(&self, descriptor: &'static Descriptor) -> StackBlock {
        StackBlock {
            isa: &raw const _NSConcreteStackBlock,
            flags: BLOCK_HAS_COPY_DISPOSE | BLOCK_HAS_SIGNATURE,
            reserved: 0,
            invoke,
            descriptor,
            inner: Arc::into_raw(self.0.clone()),
        }
    }
}

/// A block literal in the Clang layout. The layout is fixed by the ABI; don't reorder.
#[repr(C)]
pub struct StackBlock {
    isa: *const c_void,
    flags: i32,
    reserved: i32,
    /// Always takes two arguments: a caller passing one leaves the second register unread.
    invoke: unsafe extern "C" fn(*const StackBlock, Id, Id),
    descriptor: &'static Descriptor,
    /// One strong count, owned by this literal (and by each heap copy, via `copy_helper`).
    inner: *const Inner,
}

impl StackBlock {
    /// The block pointer to pass as an Objective-C block argument.
    pub fn as_ptr(&self) -> *const c_void {
        self as *const StackBlock as *const c_void
    }
}

impl Drop for StackBlock {
    fn drop(&mut self) {
        // SAFETY: `inner` came from Arc::into_raw in `Callback::block` and this literal owns that count.
        drop(unsafe { Arc::from_raw(self.inner) });
    }
}

#[repr(C)]
struct Descriptor {
    reserved: usize,
    size: usize,
    copy: unsafe extern "C" fn(*mut StackBlock, *const StackBlock),
    dispose: unsafe extern "C" fn(*const StackBlock),
    signature: *const c_char,
}

// SAFETY: the descriptor is immutable and its signature points at a static C string.
unsafe impl Sync for Descriptor {}

impl Descriptor {
    const fn new(signature: &'static std::ffi::CStr) -> Self {
        Self {
            reserved: 0,
            size: size_of::<StackBlock>(),
            copy: copy_helper,
            dispose: dispose_helper,
            signature: signature.as_ptr(),
        }
    }
}

static DESCRIPTOR: Descriptor = Descriptor::new(c"v16@?0@8");
/// The same block taking a pointer-sized integer instead of an object; it's passed the same way.
static DESCRIPTOR_INT: Descriptor = Descriptor::new(c"v16@?0q8");
/// The same block taking two objects.
static DESCRIPTOR_2: Descriptor = Descriptor::new(c"v24@?0@8@16");

unsafe extern "C" fn invoke(block: *const StackBlock, a: Id, b: Id) {
    // SAFETY: the runtime passes a live block (ours or a heap copy), whose `inner` holds a count.
    let inner = unsafe { &*(*block).inner };
    (inner.0)(a, b);
}

/// Called by `Block_copy` after it has memmoved `src` into `dst`: the copy needs its own count.
unsafe extern "C" fn copy_helper(_dst: *mut StackBlock, src: *const StackBlock) {
    // SAFETY: `src.inner` is a live Arc pointer; the bitwise copy in `dst` now shares it.
    unsafe { Arc::increment_strong_count((*src).inner) };
}

/// Called when a heap copy is released for the last time.
unsafe extern "C" fn dispose_helper(block: *const StackBlock) {
    // SAFETY: each heap copy owns one count, taken in `copy_helper`.
    unsafe { Arc::decrement_strong_count((*block).inner) };
}
