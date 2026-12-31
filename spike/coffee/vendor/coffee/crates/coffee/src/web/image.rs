//! Browser images. URLs and static bytes decode asynchronously; app pixels upload on first paint.
//! The host keeps one source at its intrinsic size for all scales and WebGL context restoration.
//! The cache owns the handle until eviction, not just until the first frame that draws it.

#[path = "../image/part.rs"]
mod part;

use crate::geom::Rect;
pub(crate) use crate::scene::ImageId;
use crate::style::{Color, Fit};
use crate::sys::web;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use part::View;

pub(crate) const DEFAULT_BUDGET: usize = 256 << 20;
const MIN_COST: u64 = 16 << 10;
const QUEUE_CAP: usize = 512;
const ENTRY_CAP: usize = 4096;
const MAX_PX: u32 = 16384;
const FIRST_MASK: u32 = 1 << 23;

pub(crate) fn default_concurrency() -> usize {
    std::thread::available_parallelism()
        .map_or(2, |n| n.get() / 2)
        .clamp(1, 8)
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Source<'a> {
    Path(&'a str),
    Bytes(&'static [u8]),
    Pixels(&'a Pixels),
}

pub(crate) enum Upload<'a> {
    Bytes(&'a [u8]),
    Texture(ImageId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lookup {
    Ready {
        id: ImageId,
        width: u32,
        height: u32,
    },
    Loading,
    Failed,
}

pub(crate) struct SymbolMetrics {
    pub width: f32,
    pub height: f32,
    pub align: Rect,
}

pub(crate) struct SymbolDraw {
    pub id: ImageId,
    pub metrics: SymbolMetrics,
}

/// App-owned, immutable premultiplied BGRA8. Clones share the bytes and the browser upload.
#[derive(Clone)]
pub struct Pixels(Arc<PixelsData>, View);

struct PixelsData {
    id: u64,
    width: u32,
    height: u32,
    scale: f32,
    p3: bool,
    bgra: Vec<u8>,
    registered: AtomicBool,
}

impl Pixels {
    /// Makes an sRGB image from `width * height * 4` bytes, top row first, at `scale` pixels per point.
    pub fn new(width: u32, height: u32, scale: f32, data: Vec<u8>) -> Self {
        Self::make(width, height, scale, data, false)
    }

    /// Makes a Display-P3 image, converted to the browser renderer's sRGB on upload.
    pub fn p3(width: u32, height: u32, scale: f32, data: Vec<u8>) -> Self {
        Self::make(width, height, scale, data, true)
    }

    /// SF Symbols aren't available in the browser.
    pub fn symbol(_name: &str, _point_size: f32, _weight: f32) -> Option<Self> {
        None
    }

    fn make(width: u32, height: u32, scale: f32, bgra: Vec<u8>, p3: bool) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        check_pixels(width, height, &bgra);
        assert!(
            scale.is_finite() && scale > 0.0,
            "Pixels: scale is pixels per point and must be positive, e.g. 2.0, got {scale}"
        );
        Self(Arc::new(PixelsData {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            width,
            height,
            scale,
            p3,
            bgra,
            registered: AtomicBool::new(false),
        }), View::default())
    }

    /// Width in pixels.
    #[inline]
    pub fn width(&self) -> u32 {
        self.size().0
    }

    /// Height in pixels.
    #[inline]
    pub fn height(&self) -> u32 {
        self.size().1
    }

    /// The size of what is uploaded, which a part shares with the whole.
    #[inline]
    fn texture_size(&self) -> (u32, u32) {
        (self.0.width, self.0.height)
    }

    /// Pixels per point.
    pub fn scale(&self) -> f32 {
        self.0.scale
    }

    /// Whether the original bytes are Display-P3 rather than sRGB.
    pub fn is_p3(&self) -> bool {
        self.0.p3
    }

    fn is_astc(&self) -> bool {
        false
    }

    /// A copy of the original premultiplied BGRA bytes.
    pub fn data(&self) -> Vec<u8> {
        assert!(self.1.part().is_none(), "Pixels::data: this is a part (Pixels::part); copy the pixels it was taken from");
        self.0.bgra.clone()
    }

    /// Names the image; all its clones and parts have the same id.
    pub fn id(&self) -> u64 {
        self.0.id
    }
}

#[cfg(feature = "gpu-textures")]
impl Pixels {
    /// The browser renderer uploads BGRA only, so check `supports_astc` before calling this.
    pub fn astc4x4(_width: u32, _height: u32, _scale: f32, _blocks: &[u8]) -> Self {
        panic!("Pixels::astc4x4: the browser renderer has no ASTC; check Pixels::supports_astc() and use Pixels::new")
    }

    /// ASTC images aren't available in the browser.
    pub fn supports_astc() -> bool {
        false
    }

    /// The memory the pixels take.
    pub fn bytes(&self) -> usize {
        self.0.bgra.len()
    }
}

impl PartialEq for Pixels {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) && self.1 == other.1
    }
}

impl Eq for Pixels {}

impl std::fmt::Debug for Pixels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Pixels#{}({}×{} @{}x)",
            self.id(),
            self.width(),
            self.height(),
            self.scale()
        )
    }
}

impl Drop for PixelsData {
    fn drop(&mut self) {
        if self.registered.load(Ordering::Relaxed) {
            RETIRED.with_borrow_mut(|ids| ids.push(self.id));
        }
    }
}

fn check_pixels(width: u32, height: u32, data: &[u8]) {
    assert!(
        width > 0 && height > 0,
        "Pixels: an image needs at least one pixel"
    );
    assert!(
        width <= MAX_PX && height <= MAX_PX,
        "Pixels: a GPU texture is at most {MAX_PX} pixels a side; scale the image down to fit first"
    );
    let need = width as usize * height as usize * 4;
    assert!(
        data.len() == need,
        "Pixels({width}, {height}, ..) needs width * height * 4 = {need} bytes of BGRA, got {}",
        data.len()
    );
}

fn to_srgb(pixel: &mut [u8; 4]) {
    let [b, g, r, a] = *pixel;
    if a == 0 {
        return;
    }
    let decode = |v: u8| {
        let v = f32::from(v) / f32::from(a);
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let encode = |v: f32| {
        let v = v.clamp(0.0, 1.0);
        let v = if v <= 0.0031308 {
            v * 12.92
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        };
        (v * f32::from(a)).round() as u8
    };
    let (r, g, b) = (decode(r), decode(g), decode(b));
    *pixel = [
        encode(-0.0196376 * r - 0.0786361 * g + 1.0982735 * b),
        encode(-0.0420569 * r + 1.0420571 * g),
        encode(1.2249401 * r - 0.2249404 * g),
        a,
    ];
}

#[derive(Default)]
struct Handles {
    serial: u64,
    live: HashMap<u32, Option<fn()>>,
}

thread_local! {
    static HANDLES: RefCell<Handles> = RefCell::default();
    static RETIRED: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
    static SIZES: RefCell<HashMap<Rc<str>, (u32, u32)>> = RefCell::default();
}

fn allocate() -> ImageId {
    HANDLES.with_borrow_mut(|handles| {
        let count = u64::from(FIRST_MASK - 1);
        assert!(
            handles.live.len() < count as usize,
            "Coffee: out of browser image handles"
        );
        loop {
            let serial = handles.serial;
            handles.serial += 1;
            let index = (serial % count) as u32 + 1;
            if let std::collections::hash_map::Entry::Vacant(e) = handles.live.entry(index) {
                e.insert(None);
                return ImageId {
                    index,
                    generation: (serial / count) as u32,
                };
            }
        }
    })
}

/// Registers a raw upload from `Gpu::upload_image` in the ordinary (non-mask) namespace.
pub(crate) fn register(w: u32, h: u32, bgra: &[u8]) -> ImageId {
    check_pixels(w, h, bgra);
    let id = allocate();
    web::image(id.index, web::IMAGE_BGRA_PREMULTIPLIED, w, h, bgra);
    id
}

/// A URL's pixel size once the browser has decoded it, or `None` if not cached.
pub fn image_size(path: &str) -> Option<(u32, u32)> {
    SIZES.with_borrow(|sizes| sizes.get(path).copied())
}

enum Owned {
    Url(Rc<str>),
    Bytes(&'static [u8]),
    Pixels(u64),
}

enum State {
    Queued,
    Pending,
    Decoded,
    Ready,
    Failed,
}

struct Entry {
    id: ImageId,
    source: Owned,
    state: State,
    size: Option<(u32, u32)>,
    last: u64,
    measuring: bool,
}

fn cost((w, h): (u32, u32)) -> u64 {
    (u64::from(w) * u64::from(h) * 4).max(MIN_COST)
}

pub(crate) struct ImageCache {
    entries: HashMap<u32, Entry>,
    urls: HashMap<Rc<str>, u32>,
    encoded: HashMap<*const [u8], u32>,
    pixels: HashMap<u64, u32>,
    queue: Vec<u32>,
    pending: Vec<u32>,
    concurrency: usize,
    wake: Option<fn()>,
    frame: u64,
    budget: u64,
    bytes: u64,
    victims: Vec<(u64, u32)>,
    waiting: bool,
    news: bool,
    updated: bool,
}

impl ImageCache {
    pub(crate) fn new(budget: usize, concurrency: usize, waker: Option<fn()>) -> Self {
        Self {
            entries: HashMap::new(),
            urls: HashMap::new(),
            encoded: HashMap::new(),
            pixels: HashMap::new(),
            queue: Vec::new(),
            pending: Vec::new(),
            concurrency: concurrency.max(1),
            wake: waker,
            frame: 0,
            budget: budget as u64,
            bytes: 0,
            victims: Vec::new(),
            waiting: false,
            news: false,
            updated: false,
        }
    }

    pub(crate) fn begin_frame(&mut self) {
        self.frame += 1;
    }

    pub(crate) fn measure(&mut self, src: Source) -> Option<(u32, u32)> {
        if let Source::Pixels(p) = src {
            return Some((p.width(), p.height()));
        }
        let entry = self.ensure(src);
        entry.measuring = matches!(entry.state, State::Pending | State::Queued);
        entry.size
    }

    pub(crate) fn request(
        &mut self,
        src: Source,
        target_px: impl FnOnce(Option<(u32, u32)>) -> u32,
        upload: &mut dyn FnMut(u32, u32, Upload) -> ImageId,
    ) -> Lookup {
        if let Source::Pixels(p) = src {
            return self.request_pixels(p, upload);
        }
        let entry = self.ensure(src);
        target_px(entry.size);
        match entry.state {
            State::Queued | State::Pending => {
                self.waiting = true;
                Lookup::Loading
            }
            State::Failed => Lookup::Failed,
            State::Decoded | State::Ready => {
                let (width, height) = entry.size.expect("a decoded image has dimensions");
                if matches!(entry.state, State::Decoded) {
                    let id = upload(width, height, Upload::Texture(entry.id));
                    debug_assert_eq!(id, entry.id);
                    entry.state = State::Ready;
                }
                Lookup::Ready {
                    id: entry.id,
                    width,
                    height,
                }
            }
        }
    }

    fn request_pixels(
        &mut self,
        p: &Pixels,
        upload: &mut dyn FnMut(u32, u32, Upload) -> ImageId,
    ) -> Lookup {
        let (width, height) = (p.width(), p.height());
        let size = p.texture_size();
        let id = if let Some(index) = self.pixels.get(&p.id()) {
            let entry = self.entries.get_mut(index).expect("registered pixels");
            entry.last = self.frame;
            entry.id
        } else {
            let mut converted;
            let bgra = if p.is_p3() {
                converted = p.0.bgra.clone();
                converted
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .for_each(to_srgb);
                &converted
            } else {
                &p.0.bgra
            };
            let id = upload(size.0, size.1, Upload::Bytes(bgra));
            p.0.registered.store(true, Ordering::Relaxed);
            self.pixels.insert(p.id(), id.index);
            self.entries.insert(
                id.index,
                Entry {
                    id,
                    source: Owned::Pixels(p.id()),
                    state: State::Ready,
                    size: Some(size),
                    last: self.frame,
                    measuring: false,
                },
            );
            self.bytes += cost(size);
            id
        };
        Lookup::Ready { id, width, height }
    }

    pub(crate) fn symbol_metrics(&mut self, _: &str, _: f32, _: f32) -> Option<SymbolMetrics> {
        None
    }

    pub(crate) fn request_symbol(
        &mut self,
        _: &str,
        _: f32,
        _: f32,
        _: Color,
        _: f32,
        _: &mut dyn FnMut(u32, u32, Upload) -> ImageId,
    ) -> Option<SymbolDraw> {
        None
    }

    fn ensure(&mut self, src: Source) -> &mut Entry {
        let existing = match src {
            Source::Path(path) => self.urls.get(path),
            Source::Bytes(b) => self.encoded.get(&(b as *const [u8])),
            Source::Pixels(_) => unreachable!("app pixels need no decode"),
        }
        .copied();
        if let Some(index) = existing {
            let entry = &self.entries[&index];
            if !matches!(entry.state, State::Failed) || entry.last + 1 >= self.frame {
                let entry = self.entries.get_mut(&index).unwrap();
                entry.last = self.frame;
                return entry;
            }
            self.remove(index, &mut drop_image);
        }
        let id = allocate();
        let source = match src {
            Source::Path(path) => {
                let url = Rc::<str>::from(path);
                self.urls.insert(url.clone(), id.index);
                Owned::Url(url)
            }
            Source::Bytes(b) => {
                self.encoded.insert(b, id.index);
                Owned::Bytes(b)
            }
            Source::Pixels(_) => unreachable!(),
        };
        self.queue.push(id.index);
        self.entries.entry(id.index).or_insert(Entry {
            id,
            source,
            state: State::Queued,
            size: None,
            last: self.frame,
            measuring: false,
        })
    }

    fn pump(&mut self) {
        while self.in_flight() < self.concurrency {
            let Some(index) = self.queue.pop() else { break };
            let Some(entry) = self.entries.get_mut(&index) else {
                continue;
            };
            if !entry.measuring && entry.last + 1 < self.frame {
                self.remove(index, &mut drop_image);
                self.news = true;
                continue;
            }
            let (kind, bytes) = match &entry.source {
                Owned::Url(url) => (web::IMAGE_URL, url.as_bytes()),
                Owned::Bytes(bytes) => (web::IMAGE_ENCODED, *bytes),
                Owned::Pixels(_) => unreachable!(),
            };
            entry.state = State::Pending;
            self.pending.push(index);
            HANDLES.with_borrow_mut(|handles| handles.live.insert(index, self.wake));
            web::image(index, kind, 0, 0, bytes);
        }
    }

    fn finish(&mut self, index: u32, w: u32, h: u32) -> bool {
        let Some(entry) = self.entries.get_mut(&index) else {
            return false;
        };
        if !matches!(entry.state, State::Pending) {
            return false;
        }
        self.pending.retain(|&id| id != index);
        self.news = true;
        if w == 0 || h == 0 || w > MAX_PX || h > MAX_PX {
            web::drop_image(index);
            entry.state = State::Failed;
        } else {
            if let Owned::Url(url) = &entry.source {
                SIZES.with_borrow_mut(|sizes| sizes.insert(url.clone(), (w, h)));
            }
            entry.state = State::Decoded;
            entry.size = Some((w, h));
            self.bytes += cost((w, h));
            self.updated |= entry.measuring;
        }
        entry.measuring = false;
        true
    }

    pub(crate) fn poll(&mut self) -> bool {
        if self.bytes <= self.budget {
            self.pump();
        }
        self.news
    }

    pub(crate) fn take_updated(&mut self) -> bool {
        std::mem::take(&mut self.updated)
    }

    pub(crate) fn take_waiting(&mut self) -> bool {
        std::mem::take(&mut self.waiting)
    }

    pub(crate) fn take_news(&mut self) -> bool {
        std::mem::take(&mut self.news)
    }

    pub(crate) fn in_flight(&self) -> usize {
        self.pending.len()
    }

    pub(crate) fn queued(&self) -> usize {
        self.queue.len()
    }

    pub(crate) fn end_frame(&mut self, free: &mut dyn FnMut(ImageId)) {
        RETIRED.with_borrow_mut(|ids| {
            for key in ids.drain(..) {
                if let Some(&index) = self.pixels.get(&key) {
                    self.remove(index, free);
                }
            }
        });
        if self.budget == 0 {
            self.trim(free);
        } else if self.bytes > self.budget
            || self.entries.len() > ENTRY_CAP
            || self.queued() > QUEUE_CAP
        {
            self.evict(false, free);
        }
        if !self.queue.is_empty() {
            for i in (0..self.pending.len()).rev() {
                let index = self.pending[i];
                let entry = &self.entries[&index];
                if !entry.measuring && entry.last + 1 < self.frame {
                    self.remove(index, free);
                }
            }
        }
        self.pump();
    }

    pub(crate) fn trim(&mut self, free: &mut dyn FnMut(ImageId)) {
        self.evict(true, free);
    }

    fn evict(&mut self, all: bool, free: &mut dyn FnMut(ImageId)) {
        let mut victims = std::mem::take(&mut self.victims);
        victims.clear();
        let crowded = self.queued() > QUEUE_CAP || self.entries.len() > ENTRY_CAP;
        for (&index, entry) in &self.entries {
            let stale_job = crowded && matches!(entry.state, State::Queued);
            if (!entry.measuring || stale_job) && entry.last + 1 < self.frame {
                victims.push((entry.last, index));
            }
        }
        victims.sort_unstable();
        for &(_, index) in &victims {
            if all
                || self.bytes > self.budget * 9 / 10
                || self.entries.len() > ENTRY_CAP * 9 / 10
                || matches!(self.entries[&index].state, State::Queued | State::Failed)
            {
                self.updated |= self.entries[&index].measuring;
                self.remove(index, free);
            }
        }
        self.queue.retain(|id| self.entries.contains_key(id));
        self.victims = victims;
    }

    fn remove(&mut self, index: u32, free: &mut dyn FnMut(ImageId)) {
        let Some(entry) = self.entries.remove(&index) else {
            return;
        };
        match entry.source {
            Owned::Url(url) => {
                self.urls.remove(&url);
                SIZES.with_borrow_mut(|sizes| sizes.remove(&url));
            }
            Owned::Bytes(b) => {
                self.encoded.remove(&(b as *const [u8]));
            }
            Owned::Pixels(id) => {
                self.pixels.remove(&id);
            }
        }
        if let Some(size) = entry.size {
            self.bytes -= cost(size);
        }
        match entry.state {
            State::Pending => {
                self.pending.retain(|&id| id != index);
                web::drop_image(index);
            }
            State::Decoded | State::Ready => free(entry.id),
            State::Failed | State::Queued => {}
        }
        HANDLES.with_borrow_mut(|handles| handles.live.remove(&index));
    }
}

fn drop_image(id: ImageId) {
    web::drop_image(id.index);
}

impl Drop for ImageCache {
    fn drop(&mut self) {
        let indices: Vec<_> = self.entries.keys().copied().collect();
        for index in indices {
            self.remove(index, &mut drop_image);
        }
    }
}

/// The browser has finished decoding a URL or byte slice. A stale completion owns nothing.
#[unsafe(no_mangle)]
pub extern "C" fn coffee_image(id: u32, w: u32, h: u32) {
    let Some(wake) = HANDLES.with_borrow_mut(|handles| handles.live.get_mut(&id).map(Option::take))
    else {
        return;
    };
    crate::task::with_cx(move |cx| {
        let cache = cx.images.get_mut();
        if !cache.finish(id, w, h) {
            return;
        }
        cache.poll();
        let news = cache.take_news();
        if cache.take_updated() {
            cx.relayout();
        } else if news {
            cx.request_repaint(0);
        }
    });
    if let Some(wake) = wake {
        wake();
    }
}

pub(crate) fn is_vector(src: &Source) -> bool {
    match *src {
        Source::Path(path) => {
            let path = path.split(['?', '#']).next().unwrap_or_default().as_bytes();
            path.len() > 4 && path[path.len() - 4..].eq_ignore_ascii_case(b".pdf")
        }
        Source::Bytes(b) => b.starts_with(b"%PDF-"),
        Source::Pixels(_) => false,
    }
}

fn fitted_px(w: f32, h: f32, scale: f32, fit: Fit, size: Option<(u32, u32)>, vector: bool) -> u32 {
    let (bw, bh) = (w.max(0.0) * scale, h.max(0.0) * scale);
    let Some((iw, ih)) = size.filter(|&(iw, ih)| iw > 0 && ih > 0) else {
        return (bw.max(bh) - 1e-3).ceil().max(0.0) as u32;
    };
    let (sx, sy) = (bw / iw as f32, bh / ih as f32);
    let s = match fit {
        Fit::Fill | Fit::Stretch => sx.max(sy),
        Fit::Contain => sx.min(sy),
    };
    let long = iw.max(ih);
    let px = (long as f32 * s - 1e-3).ceil() as u32;
    if vector { px.max(1) } else { px.min(long) }
}

pub(crate) fn vector_target_px(
    w: f32,
    h: f32,
    scale: f32,
    fit: Fit,
    shape: Option<(u32, u32)>,
) -> u32 {
    fitted_px(w, h, scale, fit, shape, true)
}

pub(crate) fn target_px(
    w: f32,
    h: f32,
    scale: f32,
    fit: Fit,
    intrinsic: Option<(u32, u32)>,
) -> u32 {
    fitted_px(w, h, scale, fit, intrinsic, false)
}
