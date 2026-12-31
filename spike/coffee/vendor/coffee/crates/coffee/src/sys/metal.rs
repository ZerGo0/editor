//! Metal and CAMetalLayer as owned wrappers with safe methods. Each wrapper holds a +1
//! reference. Methods check what Metal itself wouldn't (bounds, sizes) and panic with the
//! call and the OS's message when Metal reports an error.
//!
//! The same code serves macOS and iOS. Metal on iOS has no `MTLResourceStorageModeManaged` (a
//! managed texture doesn't exist, and `didModifyRange:` raises "unrecognized selector"), so every
//! texture here is `Shared` (CPU and GPU see one copy, `replaceRegion:` writes it), `Private`, or
//! `Memoryless`; never assume `hasUnifiedMemory` decides what a device can do, because the
//! simulator's paravirtual GPU reports `false` while offering only shared and private memory.
//!
//! Like the rest of `sys`, functions that take a raw `Id` trust it to be a live object of
//! the right class.

use super::block::Callback;
use super::objc::{send, Id, Strong, NIL};
use super::{nsstring, string_from, CFRelease};
use std::cell::{Cell, OnceCell};
use std::ffi::c_void;
use std::ops::Range;

/// Stacked translucent paint adds up in the layer's alpha rather than compositing.
pub(crate) static SATURATING_ALPHA: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg_attr(not(coffee_dev), link(name = "CoreGraphics", kind = "framework"))]
unsafe extern "C" {
    static kCGColorSpaceSRGB: *const c_void;
    static kCGColorSpaceExtendedSRGB: *const c_void;
    fn CGColorSpaceCreateWithName(name: *const c_void) -> *const c_void;
    #[cfg(target_os = "macos")]
    fn CGColorSpaceCopyPropertyList(space: *const c_void) -> *const c_void;
}

#[cfg_attr(not(coffee_dev), link(name = "Foundation", kind = "framework"))]
unsafe extern "C" {
    fn NSSearchPathForDirectoriesInDomains(directory: usize, domain_mask: usize, expand_tilde: bool) -> Id;
}

pub const R8_UNORM: usize = 10;
pub const BGRA8_UNORM: usize = 80;
pub const RGBA16_FLOAT: usize = 115;
pub const ASTC_4X4_LDR: usize = 204;

pub const USAGE_SHADER_READ: usize = 1;
pub const USAGE_SHADER_WRITE: usize = 2;
pub const USAGE_RENDER_TARGET: usize = 4;

#[cfg(feature = "gpu-textures")]
const GPU_FAMILY_APPLE2: isize = 1002;
const GPU_FAMILY_METAL3: isize = 5001;

/// Where a texture's memory lives. Metal on iOS has no managed mode (only macOS keeps a CPU copy
/// and a GPU copy of a managed texture and needs `didModifyRange:` after writing it), so a texture
/// Coffee fills from the CPU is [`Storage::Shared`] on both platforms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Storage {
    /// CPU and GPU see the same memory; required for `replace_region`.
    Shared = 0,
    /// GPU only.
    Private = 2,
    /// Tile memory only, never stored: MSAA and other transient attachments.
    Memoryless = 3,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct MtlOrigin {
    x: usize,
    y: usize,
    z: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct MtlSize {
    width: usize,
    height: usize,
    depth: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct MtlRegion {
    origin: MtlOrigin,
    size: MtlSize,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct MtlClearColor {
    r: f64,
    g: f64,
    b: f64,
    a: f64,
}

#[repr(C)]
struct MtlViewport {
    origin_x: f64,
    origin_y: f64,
    width: f64,
    height: f64,
    znear: f64,
    zfar: f64,
}

/// A scissor rectangle in attachment pixels.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScissorRect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

fn error_text(err: Id) -> String {
    if err == NIL {
        return "no error object".to_string();
    }
    let desc: Id = unsafe { send(err, sel!("localizedDescription"), ()) };
    string_from(desc)
}

/// The GPU.
#[derive(Clone)]
pub struct Device(Strong);

// SAFETY: MTLDevice is thread-safe: Metal documents creating resources on it from any thread.
unsafe impl Send for Device {}
// SAFETY: as above; every method takes `&self` and only creates objects or reads properties.
unsafe impl Sync for Device {}

impl Device {
    /// The system's default GPU (`MTLCreateSystemDefaultDevice`), on macOS and iOS alike: iOS has
    /// only the one, and asking for the list of devices there raises instead. Panics if there is none.
    pub fn system_default() -> Device {
        let d = unsafe { super::MTLCreateSystemDefaultDevice() };
        assert!(!d.is_null(), "MTLCreateSystemDefaultDevice returned nil: this device has no Metal GPU");
        Device(Strong::own(d))
    }

    pub fn id(&self) -> Id {
        self.0.id()
    }

    pub fn name(&self) -> String {
        string_from(unsafe { send(self.0.id(), sel!("name"), ()) })
    }

    /// Whether the GPU belongs to `family` (an `MTLGPUFamily`: 1001 Common 2, 1002 Common 3, 3001
    /// Catalyst, 5001 Metal 3, 1004 Apple 1 ... 1010 Apple 10). Every feature check goes through this
    /// rather than assuming, because a simulator's paravirtual GPU answers for a narrow set: it reports
    /// the Common and Catalyst families and not Metal 3, however new the Mac underneath.
    pub fn supports_family(&self, family: isize) -> bool {
        unsafe { send(self.0.id(), sel!("supportsFamily:"), (family,)) }
    }

    /// True for GPUs with Metal 3: bindless argument buffers written with `gpuResourceID`.
    pub fn supports_metal3(&self) -> bool {
        self.supports_family(GPU_FAMILY_METAL3)
    }

    /// True for GPUs that sample ASTC textures: every Apple GPU from the A8 on, and no Intel Mac's.
    #[cfg(feature = "gpu-textures")]
    pub fn supports_astc(&self) -> bool {
        self.supports_family(GPU_FAMILY_APPLE2)
    }

    pub fn new_queue(&self) -> Queue {
        let q: Id = unsafe { send(self.0.id(), sel!("newCommandQueue"), ()) };
        assert!(q != NIL, "[MTLDevice newCommandQueue] returned nil");
        let _: () = unsafe { send(q, sel!("setLabel:"), (nsstring(concat!("Coffee ", env!("CARGO_PKG_VERSION"))),)) };
        Queue(Strong::own(q))
    }

    /// A CPU-visible buffer of at least `len` bytes. `write_combined` suits buffers the CPU only writes.
    pub fn new_buffer(&self, len: usize, write_combined: bool) -> Buffer {
        let len = len.max(16);
        let options = if write_combined { 1usize } else { 0 };
        let b: Id = unsafe { send(self.0.id(), sel!("newBufferWithLength:options:"), (len, options)) };
        assert!(b != NIL, "[MTLDevice newBufferWithLength:{len} options:{options}] returned nil");
        let ptr: *mut u8 = unsafe { send(b, sel!("contents"), ()) };
        Buffer { obj: Strong::own(b), len, ptr }
    }

    pub fn new_texture(&self, desc: TextureDesc) -> Texture {
        let TextureDesc { width, height, format, usage, storage, samples } = desc;
        assert!(width > 0 && height > 0, "new_texture: empty size {width}x{height}");
        unsafe {
            let d: Id = class!("MTLTextureDescriptor").send(
                sel!("texture2DDescriptorWithPixelFormat:width:height:mipmapped:"),
                (format, width, height, false),
            );
            let _: () = send(d, sel!("setUsage:"), (usage,));
            let _: () = send(d, sel!("setStorageMode:"), (storage as usize,));
            #[cfg(target_os = "macos")]
            if storage == Storage::Shared && usage == USAGE_SHADER_READ && format == BGRA8_UNORM {
                let _: () = send(d, sel!("setAllowGPUOptimizedContents:"), (false,));
            }
            if samples > 1 {
                let _: () = send(d, sel!("setTextureType:"), (4usize,));
                let _: () = send(d, sel!("setSampleCount:"), (samples,));
            }
            let t: Id = send(self.0.id(), sel!("newTextureWithDescriptor:"), (d,));
            assert!(t != NIL, "[MTLDevice newTextureWithDescriptor:] returned nil for {desc:?}");
            Texture {
                obj: Strong::own(t), width, height, format,
                shared: OnceCell::from(storage == Storage::Shared),
                readable: OnceCell::from(usage & USAGE_SHADER_READ != 0),
            }
        }
    }

    /// Makes a readable render target sharing plane zero of a live IOSurface of the given size and format.
    #[cfg(target_os = "macos")]
    pub fn new_iosurface_texture(&self, surface: *const c_void, width: usize, height: usize, format: usize) -> Option<Texture> {
        // SAFETY: the surface is live throughout creation; Metal retains the backing of the returned texture.
        unsafe {
            let d: Id = class!("MTLTextureDescriptor").send(
                sel!("texture2DDescriptorWithPixelFormat:width:height:mipmapped:"),
                (format, width, height, false),
            );
            let _: () = send(d, sel!("setUsage:"), (USAGE_RENDER_TARGET | USAGE_SHADER_READ,));
            let _: () = send(d, sel!("setStorageMode:"), (Storage::Shared as usize,));
            let t: Id = send(self.id(), sel!("newTextureWithDescriptor:iosurface:plane:"), (d, surface, 0usize));
            (t != NIL).then(|| Texture {
                obj: Strong::own(t), width, height, format,
                shared: OnceCell::from(true), readable: OnceCell::from(true),
            })
        }
    }

    /// Compiles Metal Shading Language source.
    pub fn new_library(&self, source: &str) -> Result<Library, String> {
        let mut err: Id = NIL;
        let lib: Id = unsafe {
            send(self.0.id(), sel!("newLibraryWithSource:options:error:"), (nsstring(source), NIL, &mut err as *mut Id))
        };
        if lib == NIL {
            return Err(error_text(err));
        }
        Ok(Library(Strong::own(lib)))
    }

    pub fn new_render_pipeline(&self, desc: &PipelineDesc) -> Result<RenderPipeline, String> {
        unsafe {
            let d = pipeline_descriptor(desc);
            if let Some(archive) = desc.archive {
                let archives: Id = send(class!("NSArray").0, sel!("arrayWithObject:"), (archive.obj.id(),));
                let _: () = send(d, sel!("setBinaryArchives:"), (archives,));
            }
            let mut err: Id = NIL;
            let p: Id = send(self.0.id(), sel!("newRenderPipelineStateWithDescriptor:error:"), (d, &mut err as *mut Id));
            let _: () = send(d, sel!("release"), ());
            if p == NIL {
                return Err(error_text(err));
            }
            Ok(RenderPipeline(Strong::own(p)))
        }
    }

    pub fn new_compute_pipeline(&self, f: &Function) -> Result<ComputePipeline, String> {
        self.new_compute_pipeline_with_archive(f, None)
    }

    /// Use the same compiled-pipeline cache as the render passes. A miss still compiles from source.
    pub fn new_compute_pipeline_with_archive(&self, f: &Function, archive: Option<&BinaryArchive>) -> Result<ComputePipeline, String> {
        self.compute_pipeline(f, archive, 0)
    }

    fn compute_pipeline(&self, f: &Function, archive: Option<&BinaryArchive>, options: usize) -> Result<ComputePipeline, String> {
        let mut err: Id = NIL;
        // SAFETY: the function, descriptor and archive outlive the call. No reflection is requested.
        let p: Id = unsafe {
            if let Some(archive) = archive
                && let Some(d) = compute_descriptor(f)
            {
                let archives: Id = class!("NSArray").send(sel!("arrayWithObject:"), (archive.obj.id(),));
                let _: () = send(d.id(), sel!("setBinaryArchives:"), (archives,));
                send(
                    self.id(),
                    sel!("newComputePipelineStateWithDescriptor:options:reflection:error:"),
                    (d.id(), options, std::ptr::null_mut::<Id>(), &mut err as *mut Id),
                )
            } else {
                send(self.id(), sel!("newComputePipelineStateWithFunction:error:"), (f.0.id(), &mut err as *mut Id))
            }
        };
        if p == NIL {
            return Err(error_text(err));
        }
        Ok(ComputePipeline(Strong::own(p)))
    }
}

/// How to make a texture. `samples` > 1 makes a multisample texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextureDesc {
    pub width: usize,
    pub height: usize,
    pub format: usize,
    pub usage: usize,
    pub storage: Storage,
    pub samples: usize,
}

pub struct Queue(Strong);

impl Queue {
    /// Makes everything in `set` resident for every command buffer this queue runs from now on.
    /// Does nothing on a queue that has no residency sets (before macOS 15 and iOS 18), where
    /// `ResidencySet::new` returned `None` and there is no set to add.
    pub fn add_residency_set(&self, set: &ResidencySet) {
        unsafe {
            let responds: bool = send(self.0.id(), sel!("respondsToSelector:"), (sel!("addResidencySet:"),));
            if !responds {
                return;
            }
            let _: () = send(self.0.id(), sel!("addResidencySet:"), (set.0.id(),));
        }
    }

    pub fn command_buffer(&self) -> CommandBuffer {
        let c: Id = unsafe { send(self.0.id(), sel!("commandBuffer"), ()) };
        assert!(c != NIL, "[MTLCommandQueue commandBuffer] returned nil");
        CommandBuffer(Strong::retain(c))
    }
}

/// A Metal residency set (macOS 15): allocations kept resident for the command buffers of the
/// queues it's added to, so they needn't be listed again in each encoder with `useResources`.
pub struct ResidencySet(Strong);

impl ResidencySet {
    /// A new set, or `None` where Metal has no residency sets: before macOS 15 or iOS 18, or on a
    /// simulator whose device doesn't offer them. Both the device's method and the descriptor class
    /// are checked, since asking for a class the OS doesn't have raises.
    pub fn new(device: &Device) -> Option<ResidencySet> {
        unsafe {
            let responds: bool = send(device.0.id(), sel!("respondsToSelector:"), (sel!("newResidencySetWithDescriptor:error:"),));
            if !responds || super::objc::class_named(c"MTLResidencySetDescriptor").is_none() {
                return None;
            }
            let desc: Id = class!("MTLResidencySetDescriptor").send(sel!("new"), ());
            let mut err: Id = NIL;
            let set: Id = send(device.0.id(), sel!("newResidencySetWithDescriptor:error:"), (desc, &mut err as *mut Id));
            let _: () = send(desc, sel!("release"), ());
            if set == NIL {
                return None;
            }
            Some(ResidencySet(Strong::own(set)))
        }
    }

    /// Adds `t`; it's resident once `commit` runs.
    pub fn add(&self, t: &Texture) {
        unsafe {
            let _: () = send(self.0.id(), sel!("addAllocation:"), (t.id(),));
        }
    }

    /// Removes `t`, once `commit` runs. Only once no command buffer still reads it.
    pub fn remove(&self, t: &Texture) {
        self.remove_id(t.id());
    }

    pub(crate) fn remove_image(&self, t: &ImageTexture) {
        self.remove_id(t.id());
    }

    fn remove_id(&self, id: Id) {
        unsafe {
            let _: () = send(self.0.id(), sel!("removeAllocation:"), (id,));
        }
    }

    /// Applies the adds and removes since the last commit.
    pub fn commit(&self) {
        unsafe {
            let _: () = send(self.0.id(), sel!("commit"), ());
        }
    }
}

/// A compiled shader library.
pub struct Library(Strong);

impl Library {
    /// The function called `name`. Panics if the source doesn't define it.
    pub fn function(&self, name: &str) -> Function {
        let f: Id = unsafe { send(self.0.id(), sel!("newFunctionWithName:"), (nsstring(name),)) };
        assert!(f != NIL, "shader function `{name}` is missing from the library");
        Function(Strong::own(f))
    }
}

pub struct Function(Strong);

impl Function {
    /// An encoder that writes the argument buffer this function reads at buffer `index`, or `None`
    /// where the function has no argument buffer there.
    pub fn argument_encoder(&self, index: usize) -> Option<ArgumentEncoder> {
        // SAFETY: a function method that answers nil for a binding that isn't an argument buffer.
        let enc: Id = unsafe { send(self.0.id(), sel!("newArgumentEncoderWithBufferIndex:"), (index,)) };
        (enc != NIL).then(|| ArgumentEncoder(Strong::own(enc)))
    }
}

/// An `MTLArgumentEncoder`: writes resource handles into an argument buffer the way Metal 2 has
/// always allowed, for a GPU without Metal 3's `gpuResourceID`. Coffee's uber shader reads a
/// `texture2d` array from one argument buffer; on a Metal 3 GPU each slot is that texture's
/// `gpuResourceID`, written straight into a buffer, and everywhere else (the iOS Simulator's
/// paravirtual GPU reports only the Common families) the slots are encoded here instead.
pub struct ArgumentEncoder(Strong);

impl ArgumentEncoder {
    pub fn id(&self) -> Id {
        self.0.id()
    }

    /// The bytes one argument buffer this encoder writes takes.
    pub fn encoded_length(&self) -> usize {
        // SAFETY: a getter answering an NSUInteger.
        unsafe { send(self.0.id(), sel!("encodedLength"), ()) }
    }

    /// Points the encoder at `buffer` offset 0, so the `set_texture` calls after it write there.
    pub fn set_argument_buffer(&self, buffer: &Buffer) {
        assert!(buffer.size() >= self.encoded_length(), "argument buffer of {} bytes is smaller than the encoder's {}", buffer.size(), self.encoded_length());
        // SAFETY: a live buffer; the encoder writes into it until pointed elsewhere.
        unsafe {
            let _: () = send(self.0.id(), sel!("setArgumentBuffer:offset:"), (buffer.obj.id(), 0usize));
        }
    }

    /// Writes `texture` into slot `index` of the argument buffer the encoder is pointed at.
    pub fn set_texture(&self, index: usize, texture: &Texture) {
        // SAFETY: a live texture; the slot is inside the buffer `set_argument_buffer` gave it.
        unsafe {
            let _: () = send(self.0.id(), sel!("setTexture:atIndex:"), (texture.id(), index));
        }
    }
}

/// The fixed state of a render pipeline. Blending, when on, is premultiplied source-over.
pub struct PipelineDesc<'a> {
    pub vertex: &'a Function,
    pub fragment: &'a Function,
    pub format: usize,
    pub blend: bool,
    pub samples: usize,
    /// The compiled-pipeline cache to take this pipeline's machine code from, when it has it.
    pub archive: Option<&'a BinaryArchive>,
}

/// The `MTLRenderPipelineDescriptor` `desc` describes. The caller releases it.
fn pipeline_descriptor(desc: &PipelineDesc) -> Id {
    // SAFETY: every object below is a live Metal or Foundation object, and the descriptor is
    // returned owned by the caller.
    unsafe {
        let d: Id = class!("MTLRenderPipelineDescriptor").alloc_init();
        let _: () = send(d, sel!("setVertexFunction:"), (desc.vertex.0.id(),));
        let _: () = send(d, sel!("setFragmentFunction:"), (desc.fragment.0.id(),));
        let _: () = send(d, sel!("setRasterSampleCount:"), (desc.samples,));
        let attachments: Id = send(d, sel!("colorAttachments"), ());
        let ca: Id = send(attachments, sel!("objectAtIndexedSubscript:"), (0usize,));
        let _: () = send(ca, sel!("setPixelFormat:"), (desc.format,));
        if desc.blend {
            const ONE: usize = 1;
            const ONE_MINUS_SRC_ALPHA: usize = 5;
            let _: () = send(ca, sel!("setBlendingEnabled:"), (true,));
            let _: () = send(ca, sel!("setSourceRGBBlendFactor:"), (ONE,));
            let _: () = send(ca, sel!("setSourceAlphaBlendFactor:"), (ONE,));
            let _: () = send(ca, sel!("setDestinationRGBBlendFactor:"), (ONE_MINUS_SRC_ALPHA,));
            let dest_alpha = if SATURATING_ALPHA.load(std::sync::atomic::Ordering::Relaxed) { ONE } else { ONE_MINUS_SRC_ALPHA };
            let _: () = send(ca, sel!("setDestinationAlphaBlendFactor:"), (dest_alpha,));
        }
        d
    }
}

/// Use identical descriptor defaults when filling and reading an archive.
fn compute_descriptor(f: &Function) -> Option<Strong> {
    let class = super::objc::class_named(c"MTLComputePipelineDescriptor")?;
    // SAFETY: the class was found, `new` returns a +1 descriptor and `f` is a live MTLFunction.
    unsafe {
        let d: Id = send(class, sel!("new"), ());
        if d == NIL {
            return None;
        }
        let _: () = send(d, sel!("setComputeFunction:"), (f.0.id(),));
        Some(Strong::own(d))
    }
}

/// The app's cache directory (`NSCachesDirectory` in the user domain): files the OS may delete, which
/// is what a compiled-pipeline cache is.
fn caches_dir() -> Option<String> {
    const NS_CACHES_DIRECTORY: usize = 13;
    const NS_USER_DOMAIN_MASK: usize = 1;
    // SAFETY: Foundation answers an autoreleased array of path strings, read and copied here.
    unsafe {
        let dirs: Id = NSSearchPathForDirectoriesInDomains(NS_CACHES_DIRECTORY, NS_USER_DOMAIN_MASK, true);
        if dirs == NIL {
            return None;
        }
        let count: usize = send(dirs, sel!("count"), ());
        if count == 0 {
            return None;
        }
        Some(string_from(send(dirs, sel!("objectAtIndex:"), (0usize,))))
    }
}

/// True when this build runs on the iOS Simulator, whose GPU can't write a binary archive out.
const SIMULATOR: bool = cfg!(all(target_os = "ios", target_abi = "sim"));

/// A compiled-pipeline cache on disk (`MTLBinaryArchive`, macOS 11 and iOS 14 and later). The shader
/// stays Metal source compiled with `newLibraryWithSource` every launch; the archive only holds the GPU
/// machine code of pipelines already built, so a later launch reads them back instead of compiling.
pub struct BinaryArchive {
    obj: Strong,
    path: String,
    /// True when there was no readable file: this launch makes the pipelines and writes the archive.
    fresh: bool,
}

impl BinaryArchive {
    /// The archive cached under `key` for the ordinary pipelines, or for the wide-gamut pair when `wide`.
    /// `None` where this device keeps no binary archives: an OS before macOS 11 and iOS 14, a GPU that
    /// refuses one, or no cache directory to keep it in. A file that won't open (another GPU's cache, a
    /// half-written one) is reported and then compiled over, since it is only ever a cache.
    pub fn load(device: &Device, key: u64, wide: bool) -> Option<BinaryArchive> {
        if SIMULATOR {
            return None;
        }
        super::objc::class_named(c"MTLBinaryArchiveDescriptor")?;
        let path = format!("{}/coffee-pso-{key:016x}{}.bin", caches_dir()?, if wide { "-wide" } else { "" });
        Self::load_at(device, path)
    }

    fn load_at(device: &Device, path: String) -> Option<BinaryArchive> {
        let mut read = std::path::Path::new(&path).exists();
        loop {
            // SAFETY: the URL and descriptor are live for the entire call. Retry a
            // rejected file once with a new descriptor (no URL), not a stale error.
            unsafe {
                let d = Strong::own(class!("MTLBinaryArchiveDescriptor").alloc_init());
                if read {
                    let url: Id = class!("NSURL").send(sel!("fileURLWithPath:"), (nsstring(&path),));
                    let _: () = send(d.id(), sel!("setUrl:"), (url,));
                }
                let mut err: Id = NIL;
                let a: Id = send(device.id(), sel!("newBinaryArchiveWithDescriptor:error:"), (d.id(), &mut err as *mut Id));
                if a != NIL {
                    return Some(BinaryArchive { obj: Strong::own(a), path, fresh: !read });
                }
                if !read {
                    return None;
                }
                eprintln!("coffee: the pipeline cache {path} didn't open ({}); compiling the shaders from source", error_text(err));
                read = false;
            }
        }
    }

    /// Where the archive is filed, for messages.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// True when the archive started empty this launch, so the pipelines made now are what it will hold.
    /// A launch that opened a valid file reads its pipelines back and writes nothing.
    pub fn is_fresh(&self) -> bool {
        self.fresh
    }

    /// Adds `desc`'s pipeline functions to the archive, so a later launch needn't compile them. False
    /// when Metal declined: a GPU that doesn't cache pipelines. The frame draws either way; only the
    /// next launch's compile time is at stake.
    pub fn add_render_pipeline(&self, desc: &PipelineDesc) -> bool {
        // SAFETY: the descriptor is made and released here; the archive is a live MTLBinaryArchive.
        unsafe {
            let d = pipeline_descriptor(desc);
            let mut err: Id = NIL;
            let added: bool = send(self.obj.id(), sel!("addRenderPipelineFunctionsWithDescriptor:error:"), (d, &mut err as *mut Id));
            let _: () = send(d, sel!("release"), ());
            added
        }
    }

    /// Adds a compute kernel using the same descriptor as `new_compute_pipeline_with_archive`.
    pub fn add_compute_pipeline(&self, f: &Function) -> bool {
        let Some(d) = compute_descriptor(f) else { return false };
        // SAFETY: the descriptor and its compute function are live throughout the call.
        unsafe {
            let mut err: Id = NIL;
            send(self.obj.id(), sel!("addComputePipelineFunctionsWithDescriptor:error:"), (d.id(), &mut err as *mut Id))
        }
    }

    /// Writes the archive to the file it was loaded from, for the next launch to read.
    pub fn save(&self) -> Result<(), String> {
        // SAFETY: a live NSURL and a live MTLBinaryArchive; `err` is filled in on failure.
        unsafe {
            let url: Id = class!("NSURL").send(sel!("fileURLWithPath:"), (nsstring(&self.path),));
            let mut err: Id = NIL;
            let saved: bool = send(self.obj.id(), sel!("serializeToURL:error:"), (url, &mut err as *mut Id));
            if saved {
                Ok(())
            } else {
                Err(error_text(err))
            }
        }
    }
}

#[derive(Clone)]
pub struct RenderPipeline(Strong);

pub struct ComputePipeline(Strong);

/// A CPU-visible GPU buffer.
pub struct Buffer {
    obj: Strong,
    len: usize,
    ptr: *mut u8,
}

impl Buffer {
    /// Size in bytes.
    pub fn size(&self) -> usize {
        self.len
    }

    /// Copies `data` into the buffer at byte `offset`. The GPU must not be reading that range.
    pub fn write<T: Copy>(&mut self, offset: usize, data: &[T]) {
        let bytes = std::mem::size_of_val(data);
        assert!(offset + bytes <= self.len, "Buffer::write of {bytes} bytes at {offset} overruns {} bytes", self.len);
        // SAFETY: bounds checked above; `ptr` is the buffer's contents, live while `obj` is.
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr() as *const u8, self.ptr.add(offset), bytes) };
    }

    /// The bytes in `range`. Read only after the GPU work that writes them has completed.
    pub fn bytes(&self, range: Range<usize>) -> &[u8] {
        assert!(range.start <= range.end && range.end <= self.len, "Buffer::bytes {range:?} overruns {} bytes", self.len);
        // SAFETY: bounds checked above; the contents live as long as `self`.
        unsafe { std::slice::from_raw_parts(self.ptr.add(range.start), range.end - range.start) }
    }
}

fn pin(id: Id) -> bool {
    let prior: usize = unsafe { send(id, sel!("setPurgeableState:"), (2usize,)) };
    prior != 4
}

fn unpin(id: Id) {
    let _: usize = unsafe { send(id, sel!("setPurgeableState:"), (3usize,)) };
}

pub(crate) fn pin_scratch(target: &Texture, readback: Option<&Buffer>) -> bool {
    pin(target.id()) && readback.is_none_or(|b| pin(b.obj.id()))
}

pub(crate) fn unpin_scratch(target: &Texture, readback: Option<&Buffer>) {
    unpin(target.id());
    if let Some(b) = readback { unpin(b.obj.id()); }
}

/// A registered image needs only the Metal object, not the texture's upload metadata.
pub(crate) struct ImageTexture(Strong);

impl ImageTexture {
    pub(crate) fn id(&self) -> Id {
        self.0.id()
    }
}

/// A 2D texture.
#[derive(Clone)]
pub struct Texture {
    obj: Strong,
    width: usize,
    height: usize,
    format: usize,
    shared: OnceCell<bool>,
    readable: OnceCell<bool>,
}

// SAFETY: Metal resources may be used from any thread. A Texture moves whole: Coffee fills an
// image's texture on a decode thread and hands it to the main thread, which never shares it back.
unsafe impl Send for Texture {}

impl Texture {
    pub(crate) fn into_image(self) -> ImageTexture {
        ImageTexture(self.obj)
    }

    /// Another reference to the live `MTLTexture` `t` (retained).
    #[inline]
    pub fn retain(t: Id) -> Texture {
        let obj = Strong::retain(t);
        unsafe {
            let width: usize = send(t, sel!("width"), ());
            let height: usize = send(t, sel!("height"), ());
            let format: usize = send(t, sel!("pixelFormat"), ());
            Texture { obj, width, height, format, shared: OnceCell::new(), readable: OnceCell::new() }
        }
    }

    pub fn id(&self) -> Id {
        self.obj.id()
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn format(&self) -> usize {
        self.format
    }

    /// The handle a shader reads from an argument buffer (Metal 3 bindless).
    pub fn resource_id(&self) -> u64 {
        unsafe { send(self.obj.id(), sel!("gpuResourceID"), ()) }
    }

    /// The memory Metal gave the texture, its padding included.
    #[cfg(feature = "gpu-textures")]
    pub fn allocated_size(&self) -> usize {
        unsafe { send(self.obj.id(), sel!("allocatedSize"), ()) }
    }

    /// False for textures the GPU can only render to (framebuffer-only drawables).
    pub fn readable(&self) -> bool {
        *self.readable.get_or_init(|| unsafe {
            let usage: usize = send(self.id(), sel!("usage"), ());
            let fb_only: bool = send(self.id(), sel!("isFramebufferOnly"), ());
            usage & USAGE_SHADER_READ != 0 && !fb_only
        })
    }

    fn shared(&self) -> bool {
        *self.shared.get_or_init(|| unsafe {
            let storage: usize = send(self.id(), sel!("storageMode"), ());
            storage == Storage::Shared as usize
        })
    }

    /// Copies `w`×`h` pixels from `bytes` (rows `stride` bytes apart) into the texture at (`x`, `y`).
    /// Shared storage only; the GPU must not be reading that region. An ASTC texture's rows are rows of
    /// 4×4 blocks.
    pub fn replace_region(&self, x: usize, y: usize, w: usize, h: usize, bytes: &[u8], stride: usize) {
        if w == 0 || h == 0 {
            return;
        }
        let (bytes_each, columns, rows) = match self.format {
            R8_UNORM => (1, w, h),
            RGBA16_FLOAT => (8, w, h),
            #[cfg(feature = "gpu-textures")]
            ASTC_4X4_LDR => (16, w.div_ceil(4), h.div_ceil(4)),
            _ => (4, w, h),
        };
        assert!(self.shared(), "replace_region needs a shared texture");
        assert!(x + w <= self.width && y + h <= self.height, "replace_region {w}x{h} at ({x},{y}) is outside {}x{}", self.width, self.height);
        assert!(stride >= columns * bytes_each && bytes.len() >= stride * (rows - 1) + columns * bytes_each, "replace_region: {} bytes is too few for {w}x{h} with stride {stride}", bytes.len());
        let region = MtlRegion { origin: MtlOrigin { x, y, z: 0 }, size: MtlSize { width: w, height: h, depth: 1 } };
        unsafe {
            let _: () = send(
                self.obj.id(),
                sel!("replaceRegion:mipmapLevel:withBytes:bytesPerRow:"),
                (region, 0usize, bytes.as_ptr(), stride),
            );
        }
    }

    /// Copies the whole texture's pixels out, rows top to bottom with no padding. Shared storage
    /// only; the GPU must not be writing it.
    pub fn read_all(&self) -> Vec<u8> {
        let bpp = match self.format {
            R8_UNORM => 1,
            RGBA16_FLOAT => 8,
            _ => 4,
        };
        assert!(self.shared(), "read_all needs a shared texture");
        let stride = self.width * bpp;
        let mut out = vec![0u8; stride * self.height];
        let region = MtlRegion { origin: MtlOrigin { x: 0, y: 0, z: 0 }, size: MtlSize { width: self.width, height: self.height, depth: 1 } };
        unsafe {
            let _: () = send(
                self.obj.id(),
                sel!("getBytes:bytesPerRow:fromRegion:mipmapLevel:"),
                (out.as_mut_ptr(), stride, region, 0usize),
            );
        }
        out
    }
}

/// What a render pass does with an attachment's old contents.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Load {
    Clear([f64; 4]),
    Load,
    DontCare,
}

/// What a render pass does with an attachment's new contents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Store {
    DontCare = 0,
    Store = 1,
    /// Resolve the multisample attachment into the resolve texture.
    Resolve = 2,
}

/// A render pass descriptor with one color attachment. Reusable: reconfigure and pass again.
pub struct RenderPass {
    descriptor: Strong,
    color: Strong,
    texture: Cell<Id>,
    clear_color: Cell<Option<[u64; 4]>>,
    load: Cell<Option<u8>>,
    store: Cell<Option<Store>>,
    has_resolve: Cell<bool>,
    extent: Cell<(usize, usize)>,
}

impl Default for RenderPass {
    fn default() -> RenderPass {
        RenderPass::new()
    }
}

impl RenderPass {
    pub fn new() -> RenderPass {
        let descriptor = Strong::own(class!("MTLRenderPassDescriptor").alloc_init());
        let color: Id = unsafe {
            let attachments: Id = send(descriptor.id(), sel!("colorAttachments"), ());
            send(attachments, sel!("objectAtIndexedSubscript:"), (0usize,))
        };
        RenderPass {
            descriptor, color: Strong::retain(color), texture: Cell::new(NIL),
            clear_color: Cell::new(None), load: Cell::new(None), store: Cell::new(None), has_resolve: Cell::new(false),
            extent: Cell::new((0, 0)),
        }
    }

    fn set_resolve(&self, resolve: Option<&Texture>) {
        let had_resolve = self.has_resolve.replace(resolve.is_some());
        if had_resolve || resolve.is_some() {
            unsafe {
                let _: () = send(self.color.id(), sel!("setResolveTexture:"), (resolve.map_or(NIL, Texture::id),));
            }
        }
    }

    /// Renders into `texture`, resolving into `resolve` when given (for multisample textures).
    pub fn set_color(&self, texture: &Texture, resolve: Option<&Texture>, load: Load, store: Store) {
        let ca = self.color.id();
        unsafe {
            if self.texture.replace(texture.id()) != texture.id() {
                let _: () = send(ca, sel!("setTexture:"), (texture.id(),));
            }
            self.set_resolve(resolve);
            let action = match load {
                Load::DontCare => 0,
                Load::Load => 1,
                Load::Clear(rgba) => {
                    let bits = rgba.map(f64::to_bits);
                    if self.clear_color.get() != Some(bits) {
                        let [r, g, b, a] = rgba;
                        let _: () = send(ca, sel!("setClearColor:"), (MtlClearColor { r, g, b, a },));
                        self.clear_color.set(Some(bits));
                    }
                    2
                }
            };
            if self.load.replace(Some(action)) != Some(action) {
                let _: () = send(ca, sel!("setLoadAction:"), (action as usize,));
            }
            if self.store.replace(Some(store)) != Some(store) {
                let _: () = send(ca, sel!("setStoreAction:"), (store as usize,));
            }
        }
    }

    /// Limits the pass to the top-left `(width, height)` pixels, so nothing outside is cleared or stored. (0, 0) covers the whole texture.
    pub(crate) fn set_extent(&self, extent: (usize, usize)) {
        if self.extent.replace(extent) != extent {
            unsafe {
                let _: () = send(self.descriptor.id(), sel!("setRenderTargetWidth:"), (extent.0,));
                let _: () = send(self.descriptor.id(), sel!("setRenderTargetHeight:"), (extent.1,));
            }
        }
    }

    /// Drops the references to the last frame's textures.
    pub fn clear(&self) {
        self.texture.set(NIL);
        unsafe {
            let _: () = send(self.color.id(), sel!("setTexture:"), (NIL,));
        }
        self.set_resolve(None);
    }
}

pub struct CommandBuffer(Strong);

impl CommandBuffer {
    pub fn render(&self, pass: &RenderPass) -> RenderEncoder {
        let e: Id = unsafe { send(self.0.id(), sel!("renderCommandEncoderWithDescriptor:"), (pass.descriptor.id(),)) };
        assert!(e != NIL, "[MTLCommandBuffer renderCommandEncoderWithDescriptor:] returned nil");
        RenderEncoder(Strong::retain(e))
    }

    pub fn compute(&self) -> ComputeEncoder {
        let e: Id = unsafe { send(self.0.id(), sel!("computeCommandEncoder"), ()) };
        assert!(e != NIL, "[MTLCommandBuffer computeCommandEncoder] returned nil");
        ComputeEncoder(Strong::retain(e))
    }

    pub fn blit(&self) -> BlitEncoder {
        let e: Id = unsafe { send(self.0.id(), sel!("blitCommandEncoder"), ()) };
        assert!(e != NIL, "[MTLCommandBuffer blitCommandEncoder] returned nil");
        BlitEncoder(Strong::retain(e))
    }

    /// Runs `cb` (from `completion_handler`) on a Metal thread once the GPU has finished.
    pub fn on_completed(&self, cb: &Callback) {
        let block = cb.block();
        unsafe {
            let _: () = send(self.0.id(), sel!("addCompletedHandler:"), (block.as_ptr(),));
        }
    }

    /// Has the command buffer present `drawable` once the GPU has finished it, so nothing on this
    /// thread waits for the frame to reach the screen.
    pub fn present_drawable(&self, drawable: &Drawable) {
        unsafe {
            let _: () = send(self.0.id(), sel!("presentDrawable:"), (drawable.0.id(),));
        }
    }

    pub fn commit(&self) {
        unsafe {
            let _: () = send(self.0.id(), sel!("commit"), ());
        }
    }

    pub fn wait_until_scheduled(&self) {
        unsafe {
            let _: () = send(self.0.id(), sel!("waitUntilScheduled"), ());
        }
    }

    /// GPU start and end times in seconds, once the command buffer has completed.
    pub fn gpu_times(&self) -> (f64, f64) {
        command_buffer_times(self.0.id())
    }

    /// Blocks until the GPU finishes, then panics with Metal's message if it failed.
    pub fn wait_until_completed(&self) {
        unsafe {
            let _: () = send(self.0.id(), sel!("waitUntilCompleted"), ());
        }
        if let Some(e) = command_buffer_error(self.0.id()) {
            panic!("Metal command buffer failed: {e}");
        }
    }
}

/// GPU start and end times (seconds, CACurrentMediaTime clock) of a completed command buffer.
fn command_buffer_times(cmd: Id) -> (f64, f64) {
    unsafe { (send(cmd, sel!("GPUStartTime"), ()), send(cmd, sel!("GPUEndTime"), ())) }
}

/// The error of a command buffer that failed, if it did.
fn command_buffer_error(cmd: Id) -> Option<String> {
    const STATUS_ERROR: usize = 5;
    let status: usize = unsafe { send(cmd, sel!("status"), ()) };
    if status != STATUS_ERROR {
        return None;
    }
    Some(error_text(unsafe { send(cmd, sel!("error"), ()) }))
}

/// What a completion handler learns about the command buffer that finished.
#[derive(Clone, Debug, PartialEq)]
pub struct Completed {
    /// GPU start and end, in seconds on the CACurrentMediaTime clock.
    pub gpu_start: f64,
    pub gpu_end: f64,
    /// Metal's message if the command buffer failed.
    pub error: Option<String>,
}

/// A handler for `CommandBuffer::on_completed`: runs `f` on a Metal thread.
pub fn completion_handler(f: impl Fn(Completed) + Send + Sync + 'static) -> Callback {
    Callback::new(move |cmd| {
        let (gpu_start, gpu_end) = command_buffer_times(cmd);
        f(Completed { gpu_start, gpu_end, error: command_buffer_error(cmd) })
    })
}

pub struct RenderEncoder(Strong);

impl RenderEncoder {
    pub fn set_pipeline(&self, p: &RenderPipeline) {
        unsafe {
            let _: () = send(self.0.id(), sel!("setRenderPipelineState:"), (p.0.id(),));
        }
    }

    pub fn set_vertex_buffer(&self, index: usize, b: &Buffer, offset: usize) {
        unsafe {
            let _: () = send(self.0.id(), sel!("setVertexBuffer:offset:atIndex:"), (b.obj.id(), offset, index));
        }
    }

    pub fn set_fragment_buffer(&self, index: usize, b: &Buffer, offset: usize) {
        unsafe {
            let _: () = send(self.0.id(), sel!("setFragmentBuffer:offset:atIndex:"), (b.obj.id(), offset, index));
        }
    }

    pub(crate) fn set_vertex_buffers<const N: usize>(&self, buffers: [&Buffer; N], offsets: [usize; N]) {
        let ids = buffers.map(|b| b.obj.id());
        let range = crate::sys::textinput::NSRange { location: 0, length: ids.len() };
        // SAFETY: Metal reads both arrays during the call. Each has one entry per slot in
        // the C-layout NSRange, and the borrowed buffers keep the MTLBuffer objects alive.
        unsafe {
            let _: () = send(self.0.id(), sel!("setVertexBuffers:offsets:withRange:"), (ids.as_ptr(), offsets.as_ptr(), range));
        }
    }

    pub(crate) fn set_fragment_buffers<const N: usize>(&self, buffers: [&Buffer; N], offsets: [usize; N]) {
        let ids = buffers.map(|b| b.obj.id());
        let range = crate::sys::textinput::NSRange { location: 0, length: ids.len() };
        // SAFETY: Same signature and lifetimes as set_vertex_buffers.
        unsafe {
            let _: () = send(self.0.id(), sel!("setFragmentBuffers:offsets:withRange:"), (ids.as_ptr(), offsets.as_ptr(), range));
        }
    }

    /// Copies `value` into the vertex stage's buffer `index`. Up to 4 KB.
    pub fn set_vertex_bytes<T: Copy>(&self, index: usize, value: &T) {
        let len = size_of::<T>();
        assert!(len <= 4096, "set_vertex_bytes: {len} bytes is over Metal's 4 KB limit");
        unsafe {
            let _: () = send(self.0.id(), sel!("setVertexBytes:length:atIndex:"), (value as *const T, len, index));
        }
    }

    pub fn set_fragment_texture(&self, index: usize, t: &Texture) {
        unsafe {
            let _: () = send(self.0.id(), sel!("setFragmentTexture:atIndex:"), (t.id(), index));
        }
    }

    /// Makes textures that fragment shaders reach through an argument buffer resident and
    /// hazard-tracked for this pass. `textures` must be live MTLTexture objects.
    pub fn use_textures(&self, textures: &[Id]) {
        if textures.is_empty() {
            return;
        }
        const USAGE_READ: usize = 1;
        const STAGE_FRAGMENT: usize = 2;
        unsafe {
            let _: () = send(
                self.0.id(),
                sel!("useResources:count:usage:stages:"),
                (textures.as_ptr(), textures.len(), USAGE_READ, STAGE_FRAGMENT),
            );
        }
    }

    /// Maps a `width`×`height` frame onto an attachment that starts at `x`, `y` in it.
    pub(crate) fn set_viewport(&self, (x, y): (usize, usize), (width, height): (usize, usize)) {
        let viewport = MtlViewport {
            origin_x: -(x as f64), origin_y: -(y as f64), width: width as f64, height: height as f64, znear: 0.0, zfar: 1.0,
        };
        // SAFETY: setViewport: takes an MTLViewport (six doubles) by value.
        unsafe {
            let _: () = send(self.0.id(), sel!("setViewport:"), (viewport,));
        }
    }

    pub fn set_scissor(&self, r: ScissorRect) {
        unsafe {
            let _: () = send(self.0.id(), sel!("setScissorRect:"), (r,));
        }
    }

    /// Draws `instances` (as instance ids) of a `vertices`-long triangle strip.
    pub fn draw_strips(&self, vertices: usize, instances: Range<usize>) {
        if instances.is_empty() {
            return;
        }
        const STRIP: usize = 4;
        unsafe {
            let _: () = send(
                self.0.id(),
                sel!("drawPrimitives:vertexStart:vertexCount:instanceCount:baseInstance:"),
                (STRIP, 0usize, vertices, instances.end - instances.start, instances.start),
            );
        }
    }

    /// Draws `vertices` as a triangle list.
    pub fn draw_triangles(&self, vertices: Range<usize>) {
        if vertices.is_empty() {
            return;
        }
        const TRIANGLES: usize = 3;
        unsafe {
            let _: () = send(
                self.0.id(),
                sel!("drawPrimitives:vertexStart:vertexCount:"),
                (TRIANGLES, vertices.start, vertices.end - vertices.start),
            );
        }
    }

    pub fn end(self) {
        unsafe {
            let _: () = send(self.0.id(), sel!("endEncoding"), ());
        }
    }
}

pub struct ComputeEncoder(Strong);

impl ComputeEncoder {
    pub fn set_pipeline(&self, p: &ComputePipeline) {
        unsafe {
            let _: () = send(self.0.id(), sel!("setComputePipelineState:"), (p.0.id(),));
        }
    }

    pub fn set_texture(&self, index: usize, t: &Texture) {
        unsafe {
            let _: () = send(self.0.id(), sel!("setTexture:atIndex:"), (t.id(), index));
        }
    }

    /// Copies `value` into buffer `index`. Up to 4 KB.
    pub fn set_bytes<T: Copy>(&self, index: usize, value: &T) {
        let len = size_of::<T>();
        assert!(len <= 4096, "set_bytes: {len} bytes is over Metal's 4 KB limit");
        unsafe {
            let _: () = send(self.0.id(), sel!("setBytes:length:atIndex:"), (value as *const T, len, index));
        }
    }

    /// Runs the kernel over a `width`×`height` grid in 16×16 threadgroups.
    pub fn dispatch(&self, width: usize, height: usize) {
        if width == 0 || height == 0 {
            return;
        }
        let grid = MtlSize { width, height, depth: 1 };
        let group = MtlSize { width: 16, height: 16, depth: 1 };
        unsafe {
            let _: () = send(self.0.id(), sel!("dispatchThreads:threadsPerThreadgroup:"), (grid, group));
        }
    }

    pub fn end(self) {
        unsafe {
            let _: () = send(self.0.id(), sel!("endEncoding"), ());
        }
    }
}

pub struct BlitEncoder(Strong);

impl BlitEncoder {
    /// Copies the whole texture into `buffer`, rows `stride` bytes apart.
    pub fn copy_to_buffer(&self, t: &Texture, buffer: &Buffer, stride: usize) {
        let size = MtlSize { width: t.width, height: t.height, depth: 1 };
        assert!(stride * t.height <= buffer.len, "copy_to_buffer: {} bytes is too small", buffer.len);
        unsafe {
            let _: () = send(
                self.0.id(),
                sel!("copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toBuffer:destinationOffset:destinationBytesPerRow:destinationBytesPerImage:"),
                (t.id(), 0usize, 0usize, MtlOrigin::default(), size, buffer.obj.id(), 0usize, stride, stride * t.height),
            );
        }
    }

    /// Copies `w`×`h` bytes of an R8 image from `buffer` at `offset`, rows `w` apart, into the
    /// texture at (`x`, `y`).
    #[allow(clippy::too_many_arguments)]
    pub fn copy_buffer_to_texture(&self, buffer: &Buffer, offset: usize, w: usize, h: usize, t: &Texture, x: usize, y: usize) {
        assert!(t.format == R8_UNORM, "copy_buffer_to_texture is for R8 textures; this one is format {}", t.format);
        assert!(offset + w * h <= buffer.len && x + w <= t.width && y + h <= t.height, "copy_buffer_to_texture: {w}x{h} bytes at {offset} to ({x},{y}) is outside the buffer or the {}x{} texture", t.width, t.height);
        let size = MtlSize { width: w, height: h, depth: 1 };
        unsafe {
            let _: () = send(
                self.0.id(),
                sel!("copyFromBuffer:sourceOffset:sourceBytesPerRow:sourceBytesPerImage:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:"),
                (buffer.obj.id(), offset, w, w * h, size, t.id(), 0usize, 0usize, MtlOrigin { x, y, z: 0 }),
            );
        }
    }

    pub fn end(self) {
        unsafe {
            let _: () = send(self.0.id(), sel!("endEncoding"), ());
        }
    }
}

#[cfg(target_os = "macos")]
pub use tiles::{Motion, Spin, TileLayer};

#[cfg(target_os = "macos")]
mod tiles {
    use super::*;
    use crate::scene::Scene;
    use crate::sys::cf::{CFTypeRef, Cf, CfDict};
    use crate::sys::{CGPoint, CGRect};
    use std::time::{Duration, Instant};

    #[link(name = "IOSurface", kind = "framework")]
    unsafe extern "C" {
        fn IOSurfaceCreate(properties: *const c_void) -> *const c_void;
        fn IOSurfaceGetUseCount(buffer: CFTypeRef) -> i32;
        fn IOSurfaceSetValue(surface: *const c_void, key: *const c_void, value: *const c_void);
        static kIOSurfaceWidth: *const c_void;
        static kIOSurfaceHeight: *const c_void;
        static kIOSurfaceBytesPerElement: *const c_void;
        static kIOSurfacePixelFormat: *const c_void;
        static kIOSurfaceColorSpace: *const c_void;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFNull: *const c_void;
    }

    #[cfg_attr(not(coffee_dev), link(name = "QuartzCore", kind = "framework"))]
    unsafe extern "C" {
        static kCAMediaTimingFunctionLinear: Id;
    }

    fn transaction(change: impl FnOnce()) {
        // SAFETY: nested main-thread CA transactions inherit the enclosing commit time.
        unsafe {
            let ca = class!("CATransaction");
            let _: () = ca.send(sel!("begin"), ());
            let _: () = ca.send(sel!("setDisableActions:"), (true,));
            change();
            let _: () = ca.send(sel!("commit"), ());
        }
    }

    #[derive(Default)]
    struct Geometry {
        frame: Option<CGRect>,
        scale: Option<f64>,
    }

    impl Geometry {
        fn fit(&mut self, layer: Id, frame: CGRect, scale: f64) -> bool {
            let moved = self.frame != Some(frame);
            if moved {
                let _: () = unsafe { send(layer, sel!("setFrame:"), (frame,)) };
                self.frame = Some(frame);
            }
            if self.scale != Some(scale) {
                let _: () = unsafe { send(layer, sel!("setContentsScale:"), (scale,)) };
                self.scale = Some(scale);
            }
            moved
        }
    }

    struct TileBuffer {
        surface: Cf,
        texture: Texture,
        tile: Strong,
        geometry: Geometry,
        logical: (usize, usize),
        pending_contents: bool,
        last_used: u64,
        /// When a crop frame first found this crop hidden.
        hidden: Option<Instant>,
    }

    impl TileBuffer {
        fn available(&self) -> bool {
            // SAFETY: the buffer owns the IOSurface for at least this call.
            unsafe { IOSurfaceGetUseCount(self.surface.ptr()) <= 1 }
        }

        fn remove(&self) {
            unsafe { send(self.tile.id(), sel!("removeFromSuperlayer"), ()) }
        }
    }

    /// How long the window's idle trim waits.
    const IDLE: Duration = Duration::from_secs(2);

    /// Where a lifted picture is and what Core Animation does with it, in device pixels from the window's top left.
    #[derive(Clone, Copy)]
    pub struct Spin {
        /// The picture's x, y, width and height.
        pub rect: [f32; 4],
        /// What a turn turns about.
        pub center: [f32; 2],
        pub motion: Motion,
    }

    /// What Core Animation does with a lifted picture.
    #[derive(Clone, Copy)]
    pub enum Motion {
        /// Turns it once every `period` seconds; it is turned by `angle` degrees clockwise when the clock reads a whole number of periods.
        Turn { period: f32, angle: f32, opacity: f32 },
        /// Breathes its opacity from `opacity` down to `low` of that and back once every `period` seconds.
        Breathe { period: f32, low: f32, opacity: f32 },
    }

    /// A layer's animation, as it was last added.
    #[derive(Clone, Copy, PartialEq)]
    enum Animation {
        /// Its period, start and turn in radians.
        Turn([f64; 3]),
        /// Its period, low and opacity.
        Breathe([f32; 3]),
    }

    /// A spinner's or a breath's picture in a layer of its own over the surfaces, which Core Animation turns or fades.
    struct SpinLayer {
        layer: Strong,
        /// The surface it shows, and what that was drawn from: `scene`, and the bits of the scale, the tagging and the image epoch.
        picture: Option<(Cf, Texture)>,
        scene: Scene,
        drawn: (u32, bool, u64),
        spin: Spin,
        /// Its animation; None until it is in the tree.
        turning: Option<Animation>,
        /// Whether the layer has yet to take `picture`.
        pending: bool,
    }

    /// The last time the clock read a whole number of `period`s, on `layer`'s clock.
    fn begin_time(layer: Id, period: f64) -> f64 {
        // SAFETY: `layer` is live and in its tree.
        unsafe { send(layer, sel!("convertTime:fromLayer:"), ((crate::sys::media_time() / period).floor() * period, NIL)) }
    }

    /// Turns `layer` by `by` radians every `period` seconds from `from`, without end, in step with `sys::media_time`.
    fn turn(layer: Id, [period, from, by]: [f64; 3]) {
        /// A CAFrameRateRange.
        #[repr(C)]
        struct FrameRateRange {
            minimum: f32,
            maximum: f32,
            preferred: f32,
        }
        let key = nsstring("transform.rotation.z");
        // SAFETY: `layer` is live and in its tree; each argument and return type is the method's own (repeatCount is float).
        unsafe {
            let number = |v: f64| -> Id { class!("NSNumber").send(sel!("numberWithDouble:"), (v,)) };
            let spin: Id = class!("CABasicAnimation").send(sel!("animationWithKeyPath:"), (key,));
            let _: () = send(spin, sel!("setFromValue:"), (number(from),));
            let _: () = send(spin, sel!("setToValue:"), (number(from + by),));
            let linear: Id = class!("CAMediaTimingFunction").send(sel!("functionWithName:"), (kCAMediaTimingFunctionLinear,));
            let _: () = send(spin, sel!("setTimingFunction:"), (linear,));
            let _: () = send(spin, sel!("setDuration:"), (period,));
            let _: () = send(spin, sel!("setRepeatCount:"), (f32::INFINITY,));
            let _: () = send(spin, sel!("setRemovedOnCompletion:"), (false,));
            let _: () = send(spin, sel!("setPreferredFrameRateRange:"), (FrameRateRange { minimum: 80.0, maximum: 120.0, preferred: 120.0 },));
            let _: () = send(spin, sel!("setBeginTime:"), (begin_time(layer, period),));
            let _: () = send(layer, sel!("addAnimation:forKey:"), (spin, key));
        }
    }

    /// Holds `layer` at `opacity` times each step of a breath down to `low` in turn, every `period` seconds, without end, in step with `sys::media_time`.
    fn breathe(layer: Id, [period, low, opacity]: [f32; 3]) {
        let key = nsstring("opacity");
        // SAFETY: `layer` is live and in its tree; each argument and return type is the method's own (repeatCount is float).
        unsafe {
            let values: Id = class!("NSMutableArray").send(sel!("array"), ());
            for k in 0..crate::scene::BREATH_STEPS {
                let step: Id = class!("NSNumber").send(sel!("numberWithDouble:"), (f64::from(opacity * crate::scene::breath(low, k)),));
                let _: () = send(values, sel!("addObject:"), (step,));
            }
            let breath: Id = class!("CAKeyframeAnimation").send(sel!("animationWithKeyPath:"), (key,));
            let _: () = send(breath, sel!("setValues:"), (values,));
            let _: () = send(breath, sel!("setCalculationMode:"), (nsstring("discrete"),));
            let _: () = send(breath, sel!("setDuration:"), (f64::from(period),));
            let _: () = send(breath, sel!("setRepeatCount:"), (f32::INFINITY,));
            let _: () = send(breath, sel!("setRemovedOnCompletion:"), (false,));
            let _: () = send(breath, sel!("setBeginTime:"), (begin_time(layer, f64::from(period)),));
            let _: () = send(layer, sel!("addAnimation:forKey:"), (breath, key));
        }
    }

    /// Persistent window surfaces, each with a private sublayer for visibility flips.
    pub struct TileLayer {
        host: Strong,
        plain: Strong,
        geometry: Geometry,
        tile_bounds: CGRect,
        spare_tile: Option<Strong>,
        buffers: Vec<TileBuffer>,
        shown: Option<usize>,
        patches: Vec<TileBuffer>,
        patch_shown: [Option<(usize, ScissorRect)>; 2],
        full_drawn: Option<Instant>,
        settled: Option<Instant>,
        /// When crops last took the place of a spare full surface.
        freed_early: Option<Instant>,
        /// A full frame soon needed that surface again, so the next one waits for the idle trim's delay.
        regrown: bool,
        size: (usize, usize),
        opaque: bool,
        tag_srgb: bool,
        srgb: OnceCell<Option<Cf>>,
        /// The lifted spinners' and breaths' layers, and how many the last stage left in use.
        spins: Vec<SpinLayer>,
        staged: usize,
    }

    impl TileLayer {
        /// Adds the surface container to the window's layer, below its native caret.
        pub fn new(host: Id, opaque: bool) -> Self {
            let host = Strong::retain(host);
            let plain = Strong::own(class!("CALayer").alloc_init());
            // SAFETY: CFNull bridges to NSNull, the no-action entry in a layer's actions dictionary.
            transaction(|| unsafe {
                let keys = ["contents", "contentsScale", "opaque", "opacity", "bounds", "position", "frame", "hidden"]
                    .map(|name| nsstring(name).cast_const());
                let actions = CfDict::new_raw(&keys, &[kCFNull; 8]);
                let _: () = send(plain.id(), sel!("setActions:"), (actions.cf().ptr(),));
                let _: () = send(plain.id(), sel!("setZPosition:"), (0.0f64,));
                let _: () = send(host.id(), sel!("addSublayer:"), (plain.id(),));
            });
            Self {
                spare_tile: None,
                host, plain, geometry: Geometry::default(), tile_bounds: CGRect::default(),
                buffers: Vec::new(), shown: None, patches: Vec::new(), patch_shown: [None; 2], full_drawn: None, settled: None,
                freed_early: None, regrown: false,
                size: (0, 0), opaque, tag_srgb: false, srgb: OnceCell::new(),
                spins: Vec::new(), staged: 0,
            }
        }

        /// The window's extent in points and pixels per point.
        pub fn host_bounds(&self) -> (CGRect, f64) {
            unsafe { (send(self.host.id(), sel!("bounds"), ()), send(self.host.id(), sel!("contentsScale"), ())) }
        }

        /// The pixel size every full surface in this pool has.
        pub(crate) fn size(&self) -> (usize, usize) { self.size }

        /// The drawn pixels of the shown surface, without any resize padding.
        pub(crate) fn shown_size(&self) -> Option<(usize, usize)> { self.shown.map(|i| self.buffers[i].logical) }

        /// Whether any visible layer of this window shows `texture`'s surface, read from the layers
        /// themselves rather than from `shown`. For assertions: it walks the whole tree.
        pub(crate) fn on_screen(&self, texture: &Texture) -> bool {
            fn visible(layer: Id, surface: Id) -> bool {
                // SAFETY: the parent retains every layer read here, and nothing detaches one meanwhile.
                unsafe {
                    if send(layer, sel!("isHidden"), ()) { return false; }
                    if send::<_, Id>(layer, sel!("contents"), ()) == surface { return true; }
                    let children: Id = send(layer, sel!("sublayers"), ());
                    if children == NIL { return false; }
                    let count: usize = send(children, sel!("count"), ());
                    (0..count).any(|i| visible(send(children, sel!("objectAtIndex:"), (i,)), surface))
                }
            }
            self.buffers.iter().chain(&self.patches).find(|b| b.texture.id() == texture.id())
                .is_some_and(|b| visible(self.plain.id(), b.surface.ptr() as Id))
        }

        /// The full surface on screen, below any crops, when all of it was drawn at the window's size.
        pub(crate) fn shown_flat(&self) -> Option<&Texture> {
            let buffer = &self.buffers[self.shown?];
            (!buffer.pending_contents && buffer.logical == self.size).then_some(&buffer.texture)
        }

        /// Whether a damage snapshot still belongs to a surface in this pool.
        pub(crate) fn contains_texture(&self, id: usize) -> bool {
            self.buffers.iter().any(|b| b.texture.id() as usize == id)
        }

        fn backing(&self, device: &Device, (width, height): (usize, usize), tag_srgb: bool) -> Option<(Cf, Texture)> {
            let properties = [i32::try_from(width).ok()?, i32::try_from(height).ok()?, 4, i32::from_be_bytes(*b"BGRA")];
            // SAFETY: NSNumber bridges to CFNumber; the dictionary retains these autoreleased values.
            // All Create/Copy references, including the surface, are owned by Cf.
            let surface = unsafe {
                let keys = [kIOSurfaceWidth, kIOSurfaceHeight, kIOSurfaceBytesPerElement, kIOSurfacePixelFormat];
                let numbers = properties.map(|n| class!("NSNumber").send(sel!("numberWithInt:"), (n,)));
                let dict = CfDict::new_raw(&keys, &numbers);
                let surface = Cf::own(IOSurfaceCreate(dict.cf().ptr()))?;
                if tag_srgb {
                    let plist = self.srgb.get_or_init(|| {
                        let space = Cf::own(CGColorSpaceCreateWithName(kCGColorSpaceSRGB))?;
                        Cf::own(CGColorSpaceCopyPropertyList(space.ptr()))
                    }).as_ref()?;
                    IOSurfaceSetValue(surface.ptr(), kIOSurfaceColorSpace, plist.ptr());
                }
                surface
            };
            let texture = device.new_iosurface_texture(surface.ptr(), width, height, BGRA8_UNORM)?;
            Some((surface, texture))
        }

        fn allocate(&mut self, device: &Device, size: (usize, usize), frame: u64) -> Option<TileBuffer> {
            let (surface, texture) = self.backing(device, size, self.tag_srgb)?;
            let spare = if size == self.size { self.spare_tile.take() } else { None };
            let reuse = spare.is_some();
            let tile = spare.unwrap_or_else(|| Strong::own(class!("CALayer").alloc_init()));
            // SAFETY: CA retains the IOSurface. Until a resize the same layer
            // keeps its contents so WindowServer can reuse the imported backing.
            transaction(|| unsafe {
                if reuse {
                    let _: () = send(tile.id(), sel!("setContentsRect:"), (CGRect::new(0.0, 0.0, 1.0, 1.0),));
                } else {
                    let actions: Id = send(self.plain.id(), sel!("actions"), ());
                    let _: () = send(tile.id(), sel!("setActions:"), (actions,));
                    let _: () = send(tile.id(), sel!("setHidden:"), (true,));
                }
                let _: () = send(tile.id(), sel!("setOpaque:"), (self.opaque,));
                if size != self.size {
                    let _: () = send(tile.id(), sel!("setZPosition:"), (1.0f64,));
                }
                let _: () = send(tile.id(), sel!("setContents:"), (surface.ptr() as Id,));
                if !reuse { let _: () = send(self.plain.id(), sel!("addSublayer:"), (tile.id(),)); }
            });
            Some(TileBuffer {
                surface, texture, tile, geometry: Geometry::default(), logical: size, pending_contents: false, last_used: frame, hidden: None,
            })
        }

        fn clear_patches(&mut self) {
            for patch in self.patches.drain(..) { patch.remove(); }
            self.patch_shown = [None; 2];
        }

        fn remove_spare(&mut self) {
            if let Some(tile) = self.spare_tile.take() {
                // SAFETY: we own this still-attached layer until the message returns.
                unsafe { send(tile.id(), sel!("removeFromSuperlayer"), ()) }
            }
        }

        fn clear(&mut self) {
            self.remove_spare();
            self.clear_patches();
            for b in self.buffers.drain(..) {
                b.remove();
            }
            self.shown = None;
        }

        /// Takes the most recently painted spare, growing from one surface only as needed.
        pub fn acquire(
            &mut self, device: &Device, width: usize, height: usize, tag_srgb: bool, full_rate: bool, frame: u64,
        ) -> Option<(usize, Texture, bool)> {
            if self.size != (width, height) || self.tag_srgb != tag_srgb {
                if self.trim_to_shown().is_some() {
                    if self.spare_tile.is_some() { transaction(|| self.remove_spare()); }
                    let backing = self.backing(device, (width, height), tag_srgb)?;
                    let buffer = &mut self.buffers[0];
                    (buffer.surface, buffer.texture) = backing;
                    buffer.logical = (0, 0);
                    buffer.pending_contents = true;
                    buffer.last_used = frame;
                } else if !self.buffers.is_empty() {
                    transaction(|| self.clear());
                }
                self.size = (width, height);
                self.tag_srgb = tag_srgb;
                if let Some(i) = self.shown {
                    return Some((i, self.buffers[i].texture.clone(), true));
                }
            }
            let budget = if full_rate { 3 } else { 2 };
            if self.buffers.len() > budget
                && let Some(i) = (0..self.buffers.len()).filter(|&i| Some(i) != self.shown && self.buffers[i].available())
                    .min_by_key(|&i| self.buffers[i].last_used)
            {
                transaction(|| self.buffers.remove(i).remove());
                self.shown = self.shown.map(|s| s - usize::from(s > i));
            }
            let free = || (0..self.buffers.len()).filter(|&i| Some(i) != self.shown && self.buffers[i].available())
                .max_by_key(|&i| self.buffers[i].last_used);
            let mut index = free();
            if index.is_none() && self.buffers.len() >= budget {
                let deadline = Instant::now() + Duration::from_micros(3500);
                while index.is_none() && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_micros(100));
                    index = free();
                }
            }
            if let Some(i) = index {
                self.buffers[i].last_used = frame;
                return Some((i, self.buffers[i].texture.clone(), false));
            }
            let i = self.buffers.len();
            if i >= 3 { return None; }
            let buffer = self.allocate(device, self.size, frame)?;
            self.buffers.push(buffer);
            self.regrown |= self.freed_early.is_some_and(|at| at.elapsed() < IDLE);
            Some((i, self.buffers[i].texture.clone(), true))
        }

        /// The displayed full texture, only when a patch can land pixel for pixel over it.
        pub(crate) fn patch_base(&self) -> Option<usize> {
            let base = &self.buffers[self.shown?];
            if !self.opaque || base.pending_contents || base.logical != self.size { return None; }
            let (bounds, scale) = self.host_bounds();
            if self.geometry.frame != Some(bounds) || self.geometry.scale != Some(scale)
                || bounds.origin != Default::default() || self.tile_bounds != bounds
                || scale < 1.0 || scale.fract() != 0.0
                || bounds.size.width * scale != base.texture.width as f64
                || bounds.size.height * scale != base.texture.height as f64
            {
                return None;
            }
            Some(base.texture.id() as usize)
        }

        /// Crops currently shown over the full base, in attachment pixels.
        pub(crate) fn patch_rects(&self) -> [Option<ScissorRect>; 2] {
            self.patch_shown.map(|p| p.map(|(_, rect)| rect))
        }

        /// Free overlays to draw `rects` into, all or none, and the shown crops for the `kept` ones.
        /// A hidden layer can still be in use by WindowServer; never wait for or overwrite it.
        pub(crate) fn acquire_patches(
            &mut self, device: &Device, rects: [Option<ScissorRect>; 2], kept: [bool; 2], now: Instant,
        ) -> Option<[Option<(usize, ScissorRect)>; 2]> {
            self.free_spares_for_crops(0, now);
            let mut free = [false; 6];
            let mut taken = [0, 1].map(|slot| self.patch_shown[slot].filter(|_| kept[slot]));
            for (i, patch) in self.patches.iter().enumerate() {
                free[i] = !self.patch_shown.iter().flatten().any(|&(j, _)| i == j) && patch.available();
            }
            for (slot, rect) in rects.iter().flatten().enumerate() {
                if let Some(i) = (0..self.patches.len()).find(|&i| free[i] && self.patches[i].logical == (rect.width, rect.height)) {
                    free[i] = false;
                    taken[slot].get_or_insert((i, *rect));
                }
            }
            for (slot, rect) in rects.iter().flatten().enumerate() {
                if taken[slot].is_some() { continue; }
                let room = self.patches.len() < free.len() && !self.wide_crops(rect.width * rect.height);
                let i = free.iter().position(|&f| f && !room).unwrap_or(self.patches.len());
                if i == free.len() { return None; }
                free[i] = false;
                if i < self.patches.len() {
                    transaction(|| self.patches.remove(i).remove());
                }
                self.free_spares_for_crops(rect.width * rect.height, now);
                let Some(patch) = self.allocate(device, (rect.width, rect.height), 0) else {
                    for (old, _) in self.patch_shown.iter_mut().flatten() { *old -= usize::from(*old > i); }
                    return None;
                };
                self.patches.insert(i, patch);
                taken[slot] = Some((i, *rect));
            }
            Some(taken)
        }

        /// Wide crops can hold as much as the spare full surface they make idle. Frees it once the
        /// crops, with `more` pixels about to join them, pass 1/32 of the window, without waiting
        /// for the idle trim. Surfaces WindowServer still holds stay until a later crop frame.
        fn free_spares_for_crops(&mut self, more: usize, now: Instant) {
            if self.buffers.len() < 2 { return; }
            if !self.wide_crops(more) || self.regrown && !self.full_idle(now) { return; }
            for i in (0..self.buffers.len()).rev() {
                if Some(i) == self.shown || !self.buffers[i].available() { continue; }
                let buffer = self.buffers.remove(i);
                transaction(|| self.retire(buffer));
                self.shown = self.shown.map(|s| s - usize::from(s > i));
                self.freed_early = Some(now);
                self.regrown = false;
            }
        }

        /// Whether the crops held, with `more` pixels, pass 1/32 of the window.
        fn wide_crops(&self, more: usize) -> bool {
            let held: usize = self.patches.iter().map(|p| p.logical.0 * p.logical.1).sum();
            held + more > self.size.0 * self.size.1 / 32
        }

        pub(crate) fn patch_target(&self, index: usize) -> Texture {
            self.patches[index].texture.clone()
        }

        /// Readies layer `k` for `spin` with a picture of `scene`. Returns the new surface to draw that
        /// into, none when the layer's already shows it, or None when a surface can't be had.
        pub(crate) fn stage_spin(&mut self, device: &Device, k: usize, spin: Spin, scene: &Scene, drawn: (u32, bool, u64)) -> Option<Option<Texture>> {
            let size = (spin.rect[2] as usize, spin.rect[3] as usize);
            if k == self.spins.len() {
                let layer = Strong::own(class!("CALayer").alloc_init());
                self.spins.push(SpinLayer { layer, picture: None, scene: Scene::default(), drawn, spin, turning: None, pending: false });
            }
            let held = &self.spins[k];
            let same = held.drawn == drawn && held.scene == *scene && held.picture.as_ref().is_some_and(|(_, t)| (t.width(), t.height()) == size);
            let new = if same { None } else { Some(self.backing(device, size, drawn.1)?) };
            let held = &mut self.spins[k];
            (held.spin, held.drawn) = (spin, drawn);
            let target = new.as_ref().map(|(_, texture)| texture.clone());
            if new.is_some() {
                (held.picture, held.pending) = (new, true);
            }
            Some(target)
        }

        /// The scene layer `k`'s picture is drawn from.
        pub(crate) fn spin_scene(&mut self, k: usize) -> &mut Scene { &mut self.spins[k].scene }

        /// Leaves the first `count` staged layers in use; the next thing shown drops the others.
        pub(crate) fn keep_spins(&mut self, count: usize) { self.staged = count; }

        /// Shows the staged layers over surfaces that stay as they are.
        pub(crate) fn show_spins(&mut self) {
            if !self.spins.is_empty() { transaction(|| self.place_spins()); }
        }

        /// Puts the layers where the last stage had them, in the transaction that shows their window's surface.
        fn place_spins(&mut self) {
            while self.spins.len() > self.staged && let Some(gone) = self.spins.pop() {
                // SAFETY: we own the layer until it is dropped here.
                unsafe { send::<_, ()>(gone.layer.id(), sel!("removeFromSuperlayer"), ()) }
            }
            if self.spins.is_empty() { return; }
            let plain = self.plain.id();
            // SAFETY: the layers are ours and each picture is complete; CA retains its surface.
            unsafe {
                let flipped = send::<_, bool>(plain, sel!("isGeometryFlipped"), ()) || send::<_, bool>(plain, sel!("contentsAreFlipped"), ());
                for held in &mut self.spins {
                    let layer = held.layer.id();
                    if held.turning.is_none() {
                        let actions: Id = send(plain, sel!("actions"), ());
                        let _: () = send(layer, sel!("setActions:"), (actions,));
                        let _: () = send(layer, sel!("setZPosition:"), (2.0f64,));
                        let _: () = send(plain, sel!("addSublayer:"), (layer,));
                    }
                    let scale = f64::from(f32::from_bits(held.drawn.0));
                    let Spin { rect: [x, y, w, h], center: [cx, cy], motion } = held.spin;
                    let [x, y, w, h, cx, cy] = [x, y, w, h, cx, cy].map(f64::from);
                    if held.pending && let Some((surface, _)) = &held.picture {
                        let _: () = send(layer, sel!("setContentsScale:"), (scale,));
                        let _: () = send(layer, sel!("setContents:"), (surface.ptr() as Id,));
                        held.pending = false;
                    }
                    let (anchor, up, sign) = ((y + h - cy) / h, self.size.1 as f64 - cy, -1.0);
                    let (anchor, up, sign) = if flipped { ((cy - y) / h, cy, 1.0) } else { (anchor, up, sign) };
                    let _: () = send(layer, sel!("setBounds:"), (CGRect::new(0.0, 0.0, w / scale, h / scale),));
                    let _: () = send(layer, sel!("setAnchorPoint:"), (CGPoint { x: (cx - x) / w, y: anchor },));
                    let _: () = send(layer, sel!("setPosition:"), (CGPoint { x: cx / scale, y: up / scale },));
                    let (animation, opacity) = match motion {
                        Motion::Turn { period, angle, opacity } => {
                            (Animation::Turn([f64::from(period), sign * f64::from(angle).to_radians(), sign * std::f64::consts::TAU]), opacity)
                        }
                        Motion::Breathe { period, low, opacity } => (Animation::Breathe([period, low, opacity]), opacity),
                    };
                    let _: () = send(layer, sel!("setOpacity:"), (opacity,));
                    if held.turning != Some(animation) {
                        if held.turning.is_some_and(|old| std::mem::discriminant(&old) != std::mem::discriminant(&animation)) {
                            let _: () = send(layer, sel!("removeAllAnimations"), ());
                        }
                        match animation {
                            Animation::Turn(timing) => turn(layer, timing),
                            Animation::Breathe(timing) => breathe(layer, timing),
                        }
                        held.turning = Some(animation);
                    }
                }
            }
        }

        /// Replace the overlay in one transaction, leaving kept crops, the full layer and its snapshot unchanged.
        pub(crate) fn show_patches(&mut self, patches: [Option<(usize, ScissorRect)>; 2]) {
            let scale = self.geometry.scale.expect("show_patches needs the geometry from patch_base");
            // SAFETY: drawing the patches has completed. Metal rows start at the top;
            // position each child in the container's own coordinate system.
            transaction(|| unsafe {
                let flipped = send::<_, bool>(self.plain.id(), sel!("isGeometryFlipped"), ())
                    || send::<_, bool>(self.plain.id(), sel!("contentsAreFlipped"), ());
                for &(old, _) in self.patch_shown.iter().filter(|p| !patches.contains(p)).flatten() {
                    let _: () = send(self.patches[old].tile.id(), sel!("setHidden:"), (true,));
                }
                for &(index, rect) in patches.iter().filter(|p| !self.patch_shown.contains(p)).flatten() {
                    let y = if flipped { rect.y } else { self.size.1 - rect.y - rect.height };
                    let frame = CGRect::new(rect.x as f64 / scale, y as f64 / scale, rect.width as f64 / scale, rect.height as f64 / scale);
                    let patch = &mut self.patches[index];
                    let tile = patch.tile.id();
                    patch.geometry.fit(tile, frame, scale);
                    let _: () = send(tile, sel!("setHidden:"), (false,));
                }
                self.patch_shown = patches;
                self.place_spins();
            });
        }

        /// Flips visibility to the completed surface at the host's exact, unrounded bounds.
        pub fn show(&mut self, index: usize, opaque: bool, flush_now: bool) {
            self.show_region(index, opaque, flush_now, self.size);
        }

        /// Publish just the rendered pixels of a backing that may include resize padding.
        pub(crate) fn show_region(&mut self, index: usize, opaque: bool, flush_now: bool, logical: (usize, usize)) {
            assert!(index < self.buffers.len(), "TileLayer::show needs the index from acquire");
            // SAFETY: all layers are ours and the selected surface is complete.
            // Publish its pixels and geometry together, without implicit animations.
            transaction(|| unsafe {
                let (bounds, scale) = self.host_bounds();
                let refit = self.geometry.fit(self.plain.id(), bounds, scale);
                if refit { self.tile_bounds = send(self.plain.id(), sel!("bounds"), ()); }
                if refit || opaque != self.opaque || self.wide_crops(0) || self.buffers.iter().any(|b| b.pending_contents) {
                    self.clear_patches();
                }
                for (old, _) in self.patch_shown.iter_mut().filter_map(Option::take) {
                    let _: () = send(self.patches[old].tile.id(), sel!("setHidden:"), (true,));
                }
                let buffer = &mut self.buffers[index];
                let tile = buffer.tile.id();
                buffer.geometry.fit(tile, self.tile_bounds, scale);
                if buffer.logical != logical {
                    let rect = CGRect::new(0.0, 0.0, logical.0 as f64 / self.size.0 as f64, logical.1 as f64 / self.size.1 as f64);
                    let _: () = send(tile, sel!("setContentsRect:"), (rect,));
                    buffer.logical = logical;
                }
                if buffer.pending_contents {
                    let _: () = send(tile, sel!("setContents:"), (buffer.surface.ptr() as Id,));
                    buffer.pending_contents = false;
                }
                if self.shown != Some(index) {
                    if let Some(old) = self.shown {
                        let _: () = send(self.buffers[old].tile.id(), sel!("setHidden:"), (true,));
                    }
                    let _: () = send(tile, sel!("setHidden:"), (false,));
                    self.shown = Some(index);
                }
                if opaque != self.opaque {
                    for buffer in &self.buffers {
                        let _: () = send(buffer.tile.id(), sel!("setOpaque:"), (opaque,));
                    }
                    self.opaque = opaque;
                }
                self.place_spins();
            });
            if flush_now {
                let _: () = unsafe { class!("CATransaction").send(sel!("flush"), ()) };
            }
        }

        /// Releases idle spares, keeping the visible patches and returning its full base's texture id.
        pub fn trim_to_shown(&mut self) -> Option<usize> {
            let shown = self.shown?;
            if self.has_spares() {
                self.buffers.swap(0, shown);
                transaction(|| {
                    self.retire_spares();
                    let mut next = 0;
                    for slot in 0..self.patch_shown.len() {
                        if let Some((i, rect)) = self.patch_shown[slot] {
                            self.patches.swap(next, i);
                            for (j, _) in self.patch_shown[slot + 1..].iter_mut().flatten() {
                                if *j == next { *j = i; }
                            }
                            self.patch_shown[slot] = Some((next, rect));
                            next += 1;
                        }
                    }
                    for patch in self.patches.drain(next..) { patch.remove(); }
                });
                self.shown = Some(0);
            }
            Some(self.buffers[0].texture.id() as usize)
        }

        /// Drops a hidden full surface, keeping one empty layer for the next.
        fn retire(&mut self, buffer: TileBuffer) {
            if self.spare_tile.is_some() { return buffer.remove(); }
            // SAFETY: only a hidden spare loses its contents. The
            // IOSurface and texture drop here, not on the next draw.
            unsafe {
                let _: () = send(buffer.tile.id(), sel!("setHidden:"), (true,));
                let _: () = send(buffer.tile.id(), sel!("setContents:"), (NIL,));
            }
            self.spare_tile = Some(buffer.tile);
        }

        /// Whether this window holds any surface or patch that isn't shown.
        fn has_spares(&self) -> bool {
            self.buffers.len() > 1 || self.patches.len() > self.patch_shown.iter().flatten().count()
        }

        /// Notes a draw into a full surface, for `trim_idle_spare`.
        pub(crate) fn drew_full(&mut self, now: Instant) {
            self.full_drawn = Some(now);
        }

        /// Frames that draw only patches keep the display link running, so the window's idle trim
        /// never comes. Releases the spare full surfaces once none was drawn for as long as that trim
        /// waits, and returns whether it did. The crops in use stay.
        pub(crate) fn trim_idle_spare(&mut self, now: Instant) -> bool {
            self.trim_idle_crops(now);
            let Some(shown) = self.shown else { return false };
            if self.buffers.len() < 2 || !self.full_idle(now) { return false; }
            self.buffers.swap(0, shown);
            self.shown = Some(0);
            transaction(|| self.retire_spares());
            true
        }

        /// Drops crops hidden for as long as the idle trim waits, until the pool is back within 1/32 of the window.
        fn trim_idle_crops(&mut self, now: Instant) {
            let mut i = 0;
            while i < self.patches.len() {
                let hidden = &mut self.patches[i].hidden;
                if self.patch_shown.iter().flatten().any(|&(j, _)| i == j) {
                    *hidden = None;
                } else if now.duration_since(*hidden.get_or_insert(now)) >= IDLE && self.wide_crops(0) {
                    transaction(|| self.patches.remove(i).remove());
                    for (j, _) in self.patch_shown.iter_mut().flatten() { *j -= usize::from(*j > i); }
                    continue;
                }
                i += 1;
            }
        }

        /// Drops every full surface but the first, the shown one.
        fn retire_spares(&mut self) {
            while self.buffers.len() > 1 {
                let buffer = self.buffers.remove(1);
                self.retire(buffer);
            }
        }

        /// Whether no full surface was drawn for as long as the idle trim waits.
        fn full_idle(&self, now: Instant) -> bool {
            self.full_drawn.is_some_and(|at| now.duration_since(at) >= IDLE)
        }

        /// The window went quiet. A change that stands alone frees its spare surface now; changes
        /// closer together than the idle trim keep it, since allocating one makes the next frame slow.
        pub(crate) fn settle(&mut self, now: Instant) -> Option<usize> {
            let last = self.settled.replace(now);
            if !self.has_spares() || last.is_some_and(|at| now.duration_since(at) < IDLE) { return None; }
            self.trim_to_shown()
        }

        /// Full surfaces this window holds.
        pub(crate) fn surfaces(&self) -> usize {
            self.buffers.len()
        }

        /// Removes the surface layers and container when the window closes or switches presenters.
        pub fn detach(&mut self) {
            transaction(|| {
                self.clear();
                self.staged = 0;
                self.place_spins();
                let _: () = unsafe { send(self.plain.id(), sel!("removeFromSuperlayer"), ()) };
            });
        }
    }

    impl Drop for TileLayer {
        fn drop(&mut self) {
            self.detach();
        }
    }
}

/// A CAMetalLayer.
pub struct Layer(Strong);

impl Layer {
    /// Wraps a live CAMetalLayer.
    pub fn retain(layer: Id) -> Layer {
        Layer(Strong::retain(layer))
    }

    pub fn id(&self) -> Id {
        self.0.id()
    }

    /// The next drawable, or `None` if the layer has none to give (e.g. zero size).
    pub fn next_drawable(&self) -> Option<Drawable> {
        let d: Id = unsafe { send(self.0.id(), sel!("nextDrawable"), ()) };
        (d != NIL).then(|| Drawable(Strong::retain(d)))
    }

    /// The size in pixels of the drawables the layer hands out.
    pub fn drawable_size(&self) -> (usize, usize) {
        let s: super::CGSize = unsafe { send(self.0.id(), sel!("drawableSize"), ()) };
        (s.width.max(0.0) as usize, s.height.max(0.0) as usize)
    }

    pub fn presents_with_transaction(&self) -> bool {
        unsafe { send(self.0.id(), sel!("presentsWithTransaction"), ()) }
    }

    pub fn set_presents_with_transaction(&self, on: bool) {
        unsafe {
            let _: () = send(self.0.id(), sel!("setPresentsWithTransaction:"), (on,));
        }
    }

    /// Whether the layer hands out its drawables in step with the display's refresh (`displaySyncEnabled`,
    /// macOS 10.13 and later, where a layer can be set to present as soon as it can).
    ///
    /// It's available on macOS only, so Coffee only asks for it there: iOS paces frames with a
    /// `CADisplayLink` instead, and this layer property has no meaning on a phone. (The iOS 26
    /// runtime does answer the selector, but relying on that isn't a contract, and an iOS layer needs
    /// nothing from it.)
    pub fn display_sync_enabled(&self) -> bool {
        // SAFETY: a CAMetalLayer getter that answers a BOOL.
        #[cfg(target_os = "macos")]
        let on: bool = unsafe { send(self.0.id(), sel!("displaySyncEnabled"), ()) };
        #[cfg(not(target_os = "macos"))]
        let on = false;
        on
    }

    /// See [`Layer::display_sync_enabled`]: does nothing on iOS, which has no use for it.
    pub fn set_display_sync_enabled(&self, on: bool) {
        // SAFETY: a CAMetalLayer setter taking a BOOL.
        #[cfg(target_os = "macos")]
        unsafe {
            let _: () = send(self.0.id(), sel!("setDisplaySyncEnabled:"), (on,));
        }
        #[cfg(not(target_os = "macos"))]
        let _ = on;
    }

    /// True if the layer's pixels are tagged with a colorspace (nil means no color matching).
    pub fn has_colorspace(&self) -> bool {
        let space: *const c_void = unsafe { send(self.0.id(), sel!("colorspace"), ()) };
        !space.is_null()
    }

    /// Tags the layer's pixels as sRGB.
    pub fn set_srgb(&self) {
        unsafe {
            let space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
            assert!(!space.is_null(), "CGColorSpaceCreateWithName(kCGColorSpaceSRGB) returned NULL");
            let _: () = send(self.0.id(), sel!("setColorspace:"), (space,));
            CFRelease(space);
        }
    }

    /// Tags the layer's pixels as extended sRGB: sRGB's primaries and curve, with values below 0 and above 1
    /// meaning colours outside sRGB (a Display-P3 red is 1.093, -0.227, -0.150). For an `RGBA16_FLOAT` layer.
    pub fn set_extended_srgb(&self) {
        unsafe {
            let space = CGColorSpaceCreateWithName(kCGColorSpaceExtendedSRGB);
            assert!(!space.is_null(), "CGColorSpaceCreateWithName(kCGColorSpaceExtendedSRGB) returned NULL");
            let _: () = send(self.0.id(), sel!("setColorspace:"), (space,));
            CFRelease(space);
        }
    }

    /// The layer's pixel format (`BGRA8_UNORM` or `RGBA16_FLOAT`).
    pub fn pixel_format(&self) -> usize {
        unsafe { send(self.0.id(), sel!("pixelFormat"), ()) }
    }

    pub fn framebuffer_only(&self) -> bool {
        unsafe { send(self.0.id(), sel!("framebufferOnly"), ()) }
    }

    pub fn set_framebuffer_only(&self, on: bool) {
        unsafe {
            let _: () = send(self.0.id(), sel!("setFramebufferOnly:"), (on,));
        }
    }
}

pub struct Drawable(Strong);

impl Drawable {
    pub fn texture(&self) -> Texture {
        let t: Id = unsafe { send(self.0.id(), sel!("texture"), ()) };
        assert!(t != NIL, "CAMetalDrawable has no texture");
        Texture::retain(t)
    }

    /// Presents now. Used with `presentsWithTransaction` after the command buffer is scheduled.
    pub fn present(&self) {
        unsafe {
            let _: () = send(self.0.id(), sel!("present"), ());
        }
    }
}
