//! The image cache. Main thread only.
//!
//! Files, static bytes and symbol rasters have one entry per source, with variants by size
//! bucket. App `Pixels` have their own table of texture registrations, without variants.
//! A variant goes Queued → Decoding → Decoded (pixels waiting for upload) → Ready (on the
//! GPU), or ends Failed. Decodes run on libdispatch's global queue,
//! at most `concurrency` at once, newest request first. A queued decode nothing drew in the
//! last two frames is skipped when its turn comes: the user scrolled past it. Finished decodes
//! come back as values through `Inbox`, the one lock, and the main-thread waker.
//!
//! A new source costs no allocation once the cache is warm: paths live in one arena string,
//! the first variant is stored inline, and starting a decode hands the worker a reused path
//! buffer through `STARTS` instead of boxing a closure.

use super::symbol::{self, rasterize_symbol, rasterize_symbol_into, weight_index, SymbolMetrics};
use super::{bucket, decode, vector_bucket, Decoded, ImageId, Lookup, Pixels, Source, Upload};
use crate::style::Color;
use crate::sys::metal::Device;
use crate::sys::objc::autoreleasepool;
use crate::sys::{background_queue, dispatch, main_queue};
use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Default budget for decoded pixels: 256 MB, about 850 thumbnails at 320 px.
pub(crate) const DEFAULT_BUDGET: usize = 256 << 20;
/// Queued decodes allowed before superseded ones are pruned.
const QUEUE_CAP: usize = 512;
/// The least a texture costs: GPU memory comes in 16 KB pages.
const MIN_COST: usize = 16 << 10;
/// Symbol metrics remembered before the table is cleared.
pub(super) const METRICS_CAP: usize = 4096;
/// App `Pixels` kept registered with the renderer. Each holds one of its 16,384 texture slots
/// and nothing else (the memory is the app's), so past this the least recently drawn give theirs
/// back, and register again if they're drawn again.
pub(super) const LENT_CAP: usize = 4096;
/// Dead path bytes in the arena that make compaction worth it.
pub(super) const COMPACT_DEAD: usize = 64 << 10;

/// Retirements and evictions come in batches. Allocate only when a queue sees
/// its first item, then reuse the storage across frames (including both sides
/// of the inbox swap). An app without images pays nothing for these buffers.
fn push_batch<T>(queue: &mut Vec<T>, value: T) {
    if queue.capacity() == 0 {
        queue.reserve(64);
    }
    queue.push(value);
}

/// Decodes in flight at once: half the cores, so decoding never starves the main thread.
pub(crate) fn default_concurrency() -> usize {
    std::thread::available_parallelism().map_or(2, |n| n.get() / 2).clamp(1, 8)
}

/// Counters for the inspector.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Stats {
    /// Decodes that finished.
    pub decoded: u64,
    /// Decodes that failed.
    pub failed: u64,
    /// Queued decodes dropped because nothing drew them in the last two frames.
    pub skipped: u64,
    /// Textures created through `upload`.
    pub uploaded: u64,
    /// Variants evicted to stay under budget.
    pub evicted: u64,
    /// Time spent in finished decodes, summed over threads.
    pub decode_micros: u64,
}

/// A symbol ready to draw: its texture and where it sits relative to text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SymbolDraw {
    pub id: ImageId,
    pub width: u32,
    pub height: u32,
    pub metrics: SymbolMetrics,
    /// The cache entry, for `touch_symbol`.
    pub key: u64,
}

#[cfg(target_os = "macos")]
const TILE_SLOTS: usize = 64;

pub(crate) struct ImageCache {
    entries: Map<Entry>,
    /// Source keys whose images draw another source's pixels until their own have landed.
    stand_ins: HashMap<u64, u64>,
    /// File paths and symbol names, back to back; `PathRef`s index into it.
    paths: String,
    /// Bytes in `paths` whose entries are gone. Compacted away when they outnumber the live ones.
    dead: usize,
    /// The arena compaction copies into, then swaps with `paths`; both keep their capacity.
    compacted: String,
    /// Path buffers back from finished decodes, for the next ones started.
    spare: Vec<String>,
    metrics: Map<MetricsEntry>,
    last_metrics: [Option<MetricsEntry>; 4],
    last_symbol: [Option<LastSymbol>; 4],
    /// Deferred LRU writes for recently drawn file textures, indexed by GPU
    /// slot. Read back on displacement and before either eviction pass.
    #[cfg(target_os = "macos")]
    tiles: Vec<Option<(ImageId, u64, u64)>>,
    /// Decodes waiting to start; the back is the newest.
    stack: VecDeque<Job>,
    prune_at: usize,
    in_flight: usize,
    concurrency: usize,
    frame: u64,
    /// Decoded pixels held, on the CPU waiting for upload or on the GPU.
    bytes: usize,
    budget: usize,
    /// App `Pixels` registered with the renderer, keyed by their sequential ids.
    lent: Registrations,
    serial: u32,
    inbox: Arc<Inbox>,
    /// Given, decode threads put their pixels in textures themselves (`set_device`).
    device: Option<Device>,
    msgs: Vec<Msg>,
    victims: Vec<(u64, u64, u32)>,
    to_free: Vec<ImageId>,
    logged: HashSet<u64>,
    stats: Stats,
    /// A `request` since the last `take_waiting` asked for a size that hasn't landed.
    waiting: bool,
    /// An app `Pixels` was updated since `take_updated`.
    updated: bool,
    /// Something landed or was skipped since the last `take_news`. Whoever is waiting has to look:
    /// with several windows, the one that drained it isn't always the one that asked for it, and
    /// an idle window's queued decode ages out while another window's frames go by.
    news: bool,
}

impl ImageCache {
    /// A cache holding up to `budget` bytes of decoded pixels and running `concurrency` decodes
    /// at once. `waker` runs on the main thread when background work lands: it should call
    /// `poll` and request a frame if that returns true. Tests pass `None` and call `poll`.
    pub(crate) fn new(budget: usize, concurrency: usize, waker: Option<fn()>) -> ImageCache {
        ImageCache {
            entries: Map::default(),
            stand_ins: HashMap::new(),
            paths: String::new(),
            dead: 0,
            compacted: String::new(),
            spare: Vec::new(),
            metrics: Map::default(),
            last_metrics: [None; 4],
            last_symbol: [None; 4],
            #[cfg(target_os = "macos")]
            tiles: Vec::new(),
            stack: VecDeque::new(),
            prune_at: QUEUE_CAP,
            in_flight: 0,
            concurrency: concurrency.max(1),
            frame: 0,
            bytes: 0,
            budget,
            lent: Registrations::default(),
            serial: 0,
            inbox: Arc::new(Inbox {
                msgs: Mutex::new(Vec::new()),
                pending: AtomicBool::new(false),
                woken: AtomicBool::new(false),
                waker,
            }),
            device: None,
            msgs: Vec::new(),
            victims: Vec::new(),
            to_free: Vec::new(),
            logged: HashSet::new(),
            stats: Stats::default(),
            waiting: false,
            updated: false,
            news: false,
        }
    }

    /// Has decode threads make each image's texture on `device`, so landing one on the main
    /// thread only registers it (`Upload::Texture`) instead of copying its pixels there.
    pub(crate) fn set_device(&mut self, device: Device) {
        self.device = Some(device);
    }

    /// Applied by the next `end_frame`, after paint has marked the sizes still in use.
    pub(crate) fn set_budget(&mut self, bytes: usize) {
        self.budget = bytes;
    }

    /// Until `new` has decoded pixels of its own, draw `old` in its place if decoded.
    pub(crate) fn stand_in(&mut self, new: Source, old: Source) {
        let new = source_key(&new);
        let old = source_key(&old);
        if new == old {
            return;
        }
        if self.stand_ins.len() > 256 {
            self.stand_ins.clear();
        }
        self.stand_ins.insert(new, old);
    }

    /// Starts a painted frame: takes in finished decodes so this frame can draw them.
    pub(crate) fn begin_frame(&mut self) {
        self.frame += 1;
        self.drain();
    }

    /// What to draw for `src`, decoded at `target_px(intrinsic size if known)` (its long edge in
    /// device pixels; see `image::target_px`). Call during paint for every visible image, every
    /// frame. Queues a decode when this size isn't cached, meanwhile returning another cached
    /// size of the same source if there is one. Pixels that are ready go to the GPU through
    /// `upload(width, height, pixels)`. A hit hashes the source once and allocates nothing.
    pub(crate) fn request(
        &mut self,
        src: Source,
        target_px: impl FnOnce(Option<(u32, u32)>) -> u32,
        upload: &mut dyn FnMut(u32, u32, Upload) -> ImageId,
    ) -> Lookup {
        if let Source::Pixels(p) = src {
            return self.request_pixels(p, upload);
        }
        let key = source_key(&src);
        let frame = self.frame;
        let entry = match self.ensure(key, &src) {
            Some(entry) => entry,
            None => self.replace_entry(key, &src),
        };
        let target_px = target_px(entry.intrinsic);
        let b = match entry.intrinsic {
            _ if entry.vector => vector_bucket(target_px),
            Some((w, h)) => bucket(target_px).min(w.max(h)),
            None => bucket(target_px),
        };
        let next = match entry.variants.iter_mut().find(|v| v.bucket == b) {
            None => {
                entry.variants.push(Variant { bucket: b, state: State::Queued, last_used: frame, serial: 0 });
                Next::Queue
            }
            Some(v) => {
                let returning = v.last_used + 1 < frame;
                v.last_used = frame;
                match v.state {
                    State::Ready { id, width, height } => return Lookup::Ready { id, width, height },
                    State::Decoded(_) => Next::Upload,
                    State::Queued if returning => Next::Queue,
                    State::Failed if returning => {
                        v.state = State::Queued;
                        Next::Queue
                    }
                    State::Failed => Next::Failed,
                    State::Queued | State::Decoding => Next::Wait,
                }
            }
        };
        let has_alternates = entry.variants.len() > 1;
        match next {
            Next::Upload => return self.upload(key, b, upload),
            Next::Queue => {
                #[cfg(target_os = "macos")]
                if has_alternates {
                    for slot in &mut self.tiles {
                        if slot.is_some_and(|(_, source, _)| source == key) {
                            Self::flush_tile(&mut self.entries, slot.take().unwrap());
                        }
                    }
                }
                self.waiting = true;
                self.queue(key, b);
            }
            Next::Wait => self.waiting = true,
            Next::Failed => {}
        }
        let fallback = if has_alternates { self.fallback(key, b, upload) } else { None };
        match fallback.or_else(|| self.stood_in(key, b, upload)) {
            Some(found) => found,
            None if matches!(next, Next::Failed) => Lookup::Failed,
            None => Lookup::Loading,
        }
    }

    /// Only retain an exact ready result. A source that has ever had more
    /// than one size can be showing a fallback while its target is pending.
    #[cfg(target_os = "macos")]
    pub(crate) fn ready_key(&mut self, src: Source, id: ImageId) -> Option<u64> {
        let key = source_key(&src);
        let Variants::One([v]) = &self.entries.get(&key)?.variants else { return None };
        if !matches!(v.state, State::Ready { id: current, .. } if current == id) { return None; }
        if self.tiles.is_empty() { self.tiles.resize(TILE_SLOTS, None); }
        if let Some(old) = self.tiles[id.index as usize % TILE_SLOTS].replace((id, key, self.frame)) {
            Self::flush_tile(&mut self.entries, old);
        }
        Some(key)
    }

    #[cfg(target_os = "macos")]
    #[inline]
    pub(crate) fn touch_ready(&mut self, key: u64, id: ImageId) -> bool {
        let Some(Some((current, source, used))) = self.tiles.get_mut(id.index as usize % TILE_SLOTS) else { return false };
        if *current != id || *source != key { return false; }
        *used = self.frame;
        true
    }

    #[cfg(target_os = "macos")]
    fn flush_tile(entries: &mut Map<Entry>, (id, key, used): (ImageId, u64, u64)) {
        if let Some(e) = entries.get_mut(&key)
            && let Some(v) = e.variants.iter_mut().find(|v| matches!(v.state, State::Ready { id: actual, .. } if actual == id))
        { v.last_used = v.last_used.max(used); }
    }

    /// As with symbols, an eviction pass needs the actual last frame, not
    /// just the frame the image was initially requested on.
    fn flush_drawn(&mut self) {
        self.flush_symbols();
        #[cfg(target_os = "macos")]
        for &tile in self.tiles.iter().flatten() { Self::flush_tile(&mut self.entries, tile); }
    }

    /// SF Symbol `name` at `point_size`, `weight` (100..900), tinted `color`, at `scale` pixels
    /// per point. Drawn by AppKit on the calling thread the first time and uploaded through
    /// `upload`, so it's never missing from a frame. The first symbol in a process is slow unless
    /// `prewarm_symbols` ran at launch. `None` for unknown names.
    #[inline]
    pub(crate) fn request_symbol(
        &mut self,
        name: &str,
        point_size: f32,
        weight: f32,
        color: Color,
        scale: f32,
        upload: &mut dyn FnMut(u32, u32, Upload) -> ImageId,
    ) -> Option<SymbolDraw> {
        if let Some(last) = &mut self.last_symbol[symbol_slot(name)]
            && last.look == symbol_look(point_size, weight, color, scale)
            && last.name.matches(&self.paths, name)
        {
            last.used = self.frame;
            return Some(last.draw);
        }
        self.lookup_symbol(name, point_size, weight, color, scale, upload)
    }

    /// A retained frame draws symbol `key` as `id` without requesting it: count it drawn
    /// this frame, as a request would. False once that texture is gone, so the frame
    /// paints (and requests) it again.
    pub(crate) fn touch_symbol(&mut self, key: u64, id: ImageId) -> bool {
        let frame = self.frame;
        if let Some(last) = self.last_symbol.iter_mut().flatten().find(|l| l.key == key) {
            last.used = frame;
            return last.draw.id == id;
        }
        let Some(e) = self.entries.get_mut(&key) else { return false };
        let Some(v) = e.variants.first_mut() else { return false };
        if !matches!(e.src, Owned::Symbol { .. }) || !matches!(v.state, State::Ready { id: i, .. } if i == id) {
            return false;
        }
        v.last_used = frame;
        true
    }

    #[inline(never)]
    fn lookup_symbol(
        &mut self,
        name: &str,
        point_size: f32,
        weight: f32,
        color: Color,
        scale: f32,
        upload: &mut dyn FnMut(u32, u32, Upload) -> ImageId,
    ) -> Option<SymbolDraw> {
        let slot = symbol_slot(name);
        let m = self.symbol_metrics_at(name, point_size, weight, slot);
        let metrics = m.metrics?;
        let spec = SymbolSpec::new(point_size, weight_index(weight) as u8, color, scale);
        let (width, height) = metrics.pixels(scale);
        let key = spec.key(m.key, width, height);
        self.flush_symbol(slot);
        let frame = self.frame;
        let entry = match self.entries.get_mut(&key) {
            Some(e) if e.src.is_symbol(name, spec, &self.paths) => e,
            other => {
                if other.is_some() {
                    self.remove_entry(key);
                }
                let state = match &self.device {
                    Some(device) if width > 0 && height > 0 => {
                        let texture = crate::gpu::empty_image_texture(device, width, height);
                        let fill = SymbolFill {
                            texture: texture.clone(),
                            _filling: crate::gpu::filling(),
                            name: name.to_owned(),
                            look: (point_size, weight, color, scale),
                        };
                        let mut fills = SYMBOL_FILLS.lock().unwrap_or_else(|e| e.into_inner());
                        fills.0.push_back(fill);
                        if !std::mem::replace(&mut fills.1, true) {
                            dispatch(background_queue(), fill_symbols);
                        }
                        drop(fills);
                        let id = upload(width, height, Upload::Texture(texture));
                        self.bytes += cost(width, height);
                        self.stats.uploaded += 1;
                        State::Ready { id, width, height }
                    }
                    _ => match rasterize_symbol(name, point_size, weight, color, scale) {
                        Some(r) => {
                            let (width, height) = (r.image.width, r.image.height);
                            let id = upload(width, height, Upload::Bytes(&r.image.pixels));
                            self.bytes += cost(width, height);
                            self.stats.uploaded += 1;
                            State::Ready { id, width, height }
                        }
                        None => State::Failed,
                    },
                };
                let name = PathRef::push(&mut self.paths, name);
                let src = Owned::Symbol { name, spec };
                let variant = Variant { bucket: 0, state, last_used: frame, serial: 0 };
                let variants = Variants::One([variant]);
                let e = Entry { src, intrinsic: None, probed: false, vector: false, variants };
                self.entries.entry(key).insert_entry(e).into_mut()
            }
        };
        let Owned::Symbol { name, .. } = entry.src else { unreachable!() };
        let v = entry.variants.first_mut().expect("symbol entries hold one variant");
        v.last_used = frame;
        let State::Ready { id, width, height } = v.state else { return None };
        let draw = SymbolDraw { id, width, height, metrics, key };
        let look = symbol_look(point_size, weight, color, scale);
        self.last_symbol[slot] = Some(LastSymbol { key, name, look, draw, used: 0 });
        Some(draw)
    }

    /// Front hits defer the LRU write until replacement or a victim scan. A new
    /// front entry already has its frame recorded in the backing table.
    fn flush_symbol(&mut self, slot: usize) {
        if let Some(last) = &self.last_symbol[slot]
            && last.used != 0
            && let Some(e) = self.entries.get_mut(&last.key)
        {
            e.variants[0].last_used = last.used;
        }
        self.last_symbol[slot] = None;
    }

    fn flush_symbols(&mut self) {
        for slot in 0..self.last_symbol.len() {
            self.flush_symbol(slot);
        }
    }

    /// Where symbol `name` at `point_size` and `weight` sits relative to text, for layout.
    /// Remembered after the first call. `None` for unknown names.
    #[inline]
    pub(crate) fn symbol_metrics(&mut self, name: &str, point_size: f32, weight: f32) -> Option<SymbolMetrics> {
        self.symbol_metrics_at(name, point_size, weight, symbol_slot(name)).metrics
    }

    #[inline]
    fn symbol_metrics_at(&mut self, name: &str, point_size: f32, weight: f32, slot: usize) -> &MetricsEntry {
        if !self.last_metrics[slot].as_ref().is_some_and(|m| {
            m.size == point_size.to_bits() && m.weight == weight && m.name.matches(&self.paths, name)
        }) {
            self.lookup_metrics(name, point_size, weight, slot);
        }
        self.last_metrics[slot].as_ref().expect("metrics front filled above")
    }

    #[inline(never)]
    fn lookup_metrics(&mut self, name: &str, point_size: f32, weight: f32, slot: usize) {
        let size = point_size.to_bits();
        let step = weight_index(weight) as u8;
        let key = {
            let mut h = Mix::new(TAG_METRICS);
            h.symbol(name.as_bytes());
            h.u64(size as u64 | ((step as u64) << 32) | ((name.len() as u64) << 40));
            h.finish()
        };
        if let Some(m) = self.metrics.get(&key) {
            if m.size == size
                && (m.weight == weight || weight_index(m.weight) as u8 == step)
                && m.name.matches(&self.paths, name)
            {
                self.last_metrics[slot] = Some(MetricsEntry { weight, ..*m });
                return;
            }
            let dead = m.name.len;
            self.metrics.remove(&key);
            self.last_metrics = [None; 4];
            self.forgot(dead);
        } else if self.metrics.len() >= METRICS_CAP {
            self.forget_metrics();
        }
        let metrics = symbol::symbol_metrics(name, point_size, weight);
        let m = MetricsEntry { key, name: PathRef::push(&mut self.paths, name), size, weight, metrics };
        self.metrics.insert(key, m);
        self.last_metrics[slot] = Some(m);
    }

    fn forget_metrics(&mut self) {
        let dead = self.metrics.drain().map(|(_, m)| m.name.len).sum();
        self.last_metrics = [None; 4];
        self.forgot(dead);
    }

    /// A window's backing scale changed, and AppKit rounds a symbol's size to the display's pixels:
    /// measures every symbol again. Their textures stay, each for the size it was drawn at.
    pub(crate) fn forget_symbol_metrics(&mut self) {
        self.flush_symbols();
        self.forget_metrics();
        #[cfg(target_os = "macos")]
        symbol::handoff::retire();
    }

    /// The source's pixel size for layout, EXIF orientation applied: remembered from decodes,
    /// else read from the file's header once and remembered, failure
    /// included. `None` if it isn't a readable image.
    pub(crate) fn measure(&mut self, src: Source) -> Option<(u32, u32)> {
        if let Source::Pixels(p) = src {
            return Some((p.width(), p.height()));
        }
        let key = source_key(&src);
        let e = match self.ensure(key, &src) {
            Some(entry) => entry,
            None => self.replace_entry(key, &src),
        };
        if e.intrinsic.is_none() && !e.probed {
            e.probed = true;
            e.intrinsic = match src {
                Source::Path(p) => decode::image_size(p).ok(),
                Source::Bytes(b) => decode::bytes_size(b).ok(),
                Source::Pixels(_) => unreachable!("handled above"),
            };
        }
        e.intrinsic
    }

    /// Ends a painted frame: evicts the least recently drawn images while over budget (never
    /// one drawn this frame or the last), frees their textures and those of dropped `Pixels`
    /// through `free`, then starts queued decodes, newest first.
    pub(crate) fn end_frame(&mut self, free: &mut dyn FnMut(ImageId)) {
        if self.bytes > self.budget {
            self.evict();
        }
        if self.lent.len() > LENT_CAP {
            self.evict_lent();
        }
        for id in self.to_free.drain(..) {
            free(id);
        }
        self.pump();
    }

    /// Takes in finished decodes and starts more. Call it from the waker. True when an image
    /// landed or failed, so a frame should be painted.
    pub(crate) fn poll(&mut self) -> bool {
        let landed = self.drain();
        self.pump();
        landed
    }

    /// Whether an app `Pixels` was updated since the last call, so every window should paint again.
    pub(crate) fn take_updated(&mut self) -> bool {
        std::mem::take(&mut self.updated)
    }

    /// Whether anything painted since the last call asked for a size that hasn't landed.
    pub(crate) fn take_waiting(&mut self) -> bool {
        std::mem::take(&mut self.waiting)
    }

    /// Whether something landed or was skipped since the last call, so a waiting painter should
    /// paint again (and ask again, if what it wanted was skipped).
    pub(crate) fn take_news(&mut self) -> bool {
        std::mem::take(&mut self.news)
    }

    pub(crate) fn stats(&self) -> Stats {
        self.stats
    }

    /// Decoded bytes held, waiting for upload or on the GPU. App `Pixels` aren't counted: the
    /// app's clones hold their textures, and the cache can't free them.
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    /// App `Pixels` registered with the renderer.
    pub(crate) fn lent(&self) -> usize {
        self.lent.len()
    }

    /// Decodes running now.
    pub(crate) fn in_flight(&self) -> usize {
        self.in_flight
    }

    /// Decodes waiting to start (some may be skipped as superseded).
    pub(crate) fn queued(&self) -> usize {
        self.stack.len()
    }

    /// A file grid quickly outgrows both the icon-sized table and its path arena.
    /// Leave room for a few screens, never the whole virtual collection.
    #[cfg(target_os = "macos")]
    pub(crate) fn reserve_files(&mut self, count: usize, path: usize) {
        self.entries.reserve(count.saturating_sub(self.entries.len()));
        self.paths.reserve_exact((count * path.min(256)).saturating_sub(self.paths.len()));
    }

    /// Makes sure an entry for `src` exists. A different source that hashes the same loses its slot.
    /// Only a collision returns `None`: replacement may compact paths across the whole map.
    fn ensure(&mut self, key: u64, src: &Source) -> Option<&mut Entry> {
        use std::collections::hash_map::Entry::{Occupied, Vacant};
        match self.entries.entry(key) {
            Occupied(e) if e.get().src.is(src, &self.paths) => Some(e.into_mut()),
            Occupied(_) => None,
            Vacant(e) => Some(e.insert(Self::new_entry(src, &mut self.paths))),
        }
    }

    #[cold]
    fn replace_entry(&mut self, key: u64, src: &Source) -> &mut Entry {
        self.remove_entry(key);
        let entry = Self::new_entry(src, &mut self.paths);
        self.entries.entry(key).insert_entry(entry).into_mut()
    }

    fn new_entry(src: &Source, paths: &mut String) -> Entry {
        let (src, vector) = match *src {
            Source::Path(p) => (Owned::Path(PathRef::push(paths, p)), decode::is_pdf_path(p)),
            Source::Bytes(b) => (Owned::Bytes(b), decode::is_pdf_bytes(b)),
            Source::Pixels(_) => unreachable!("app pixels have their own registration table"),
        };
        Entry { src, intrinsic: None, probed: false, vector, variants: Variants::None }
    }

    fn request_pixels(&mut self, p: &Pixels, upload: &mut dyn FnMut(u32, u32, Upload) -> ImageId) -> Lookup {
        let pixels_id = p.id();
        let (width, height) = (p.width(), p.height());
        if let Some(lent) = self.lent.get_mut(pixels_id) {
            lent.last_used = self.frame;
            return Lookup::Ready { id: lent.id, width, height };
        }
        let (w, h) = p.texture_size();
        let id = upload(w, h, Upload::Texture(p.texture()));
        self.lent.insert(Lent { pixels_id: p.0.id, id, last_used: self.frame });
        self.stats.uploaded += 1;
        let _ = p.0.owner.set(Arc::downgrade(&self.inbox));
        Lookup::Ready { id, width, height }
    }

    /// Uploads a decoded variant and returns it ready to draw.
    fn upload(&mut self, key: u64, b: u32, upload: &mut dyn FnMut(u32, u32, Upload) -> ImageId) -> Lookup {
        if !self.stand_ins.is_empty() {
            self.stand_ins.remove(&key);
        }
        let v = self
            .entries
            .get_mut(&key)
            .and_then(|e| e.variants.iter_mut().find(|v| v.bucket == b))
            .expect("upload of a variant that isn't there");
        let State::Decoded(d) = std::mem::replace(&mut v.state, State::Queued) else {
            unreachable!("upload of a variant that isn't decoded")
        };
        let d = *d;
        let pixels = match d.texture {
            Some(t) => Upload::Texture(t),
            None => Upload::Bytes(&d.pixels),
        };
        let id = upload(d.width, d.height, pixels);
        v.state = State::Ready { id, width: d.width, height: d.height };
        self.stats.uploaded += 1;
        Lookup::Ready { id, width: d.width, height: d.height }
    }

    /// The smallest cached size at least `b` (downscaling looks right), else the largest below.
    /// Only a stand-in can have pixels at `b`: request already took an exact hit if there was one.
    fn fallback(&mut self, key: u64, b: u32, upload: &mut dyn FnMut(u32, u32, Upload) -> ImageId) -> Option<Lookup> {
        let frame = self.frame;
        let entry = self.entries.get_mut(&key)?;
        let mut best: Option<usize> = None;
        for (i, v) in entry.variants.iter().enumerate() {
            if !v.state.holds_pixels() {
                continue;
            }
            let better = match best {
                None => true,
                Some(j) => {
                    let o = entry.variants[j].bucket;
                    if v.bucket >= b { o < b || v.bucket < o } else { o < b && v.bucket > o }
                }
            };
            if better {
                best = Some(i);
            }
        }
        let v = &mut entry.variants[best?];
        v.last_used = frame;
        if let State::Ready { id, width, height } = v.state {
            return Some(Lookup::Ready { id, width, height });
        }
        let fb = v.bucket;
        Some(self.upload(key, fb, upload))
    }

    fn stood_in(&mut self, mut key: u64, b: u32, upload: &mut dyn FnMut(u32, u32, Upload) -> ImageId) -> Option<Lookup> {
        if self.stand_ins.is_empty() {
            return None;
        }
        for _ in 0..4 {
            let old = *self.stand_ins.get(&key)?;
            if let Some(found) = self.fallback(old, b, upload) {
                return Some(found);
            }
            key = old;
        }
        None
    }

    fn queue(&mut self, key: u64, b: u32) {
        self.stack.push_back(Job { src: key, bucket: b });
        if self.stack.len() > self.prune_at {
            self.prune();
        }
    }

    /// The queue cap: drops queued decodes nothing drew in the last two frames, and jobs whose
    /// decode already started. Visible ones always stay.
    fn prune(&mut self) {
        let frame = self.frame;
        let entries = &mut self.entries;
        let (mut skipped, mut dead) = (0, 0);
        self.stack.retain(|job| {
            let Some(e) = entries.get_mut(&job.src) else { return false };
            let Some(i) = e.variants.iter().position(|v| v.bucket == job.bucket) else { return false };
            if !matches!(e.variants[i].state, State::Queued) {
                return false;
            }
            if e.variants[i].last_used + 1 >= frame {
                return true;
            }
            e.variants.swap_remove(i);
            if e.variants.is_empty() {
                dead += e.src.path_len();
                entries.remove(&job.src);
            }
            skipped += 1;
            false
        });
        self.stats.skipped += skipped;
        self.news |= skipped > 0;
        self.forgot(dead);
        self.prune_at = QUEUE_CAP.max(self.stack.len() * 2);
    }

    /// Starts queued decodes, newest first, up to `concurrency` at once, skipping ones nothing
    /// drew in the last two frames.
    fn pump(&mut self) {
        while self.in_flight < self.concurrency {
            let Some(job) = self.stack.pop_back() else { break };
            let frame = self.frame;
            let Some(entry) = self.entries.get_mut(&job.src) else { continue };
            let Some(i) = entry.variants.iter().position(|v| v.bucket == job.bucket) else { continue };
            if !matches!(entry.variants[i].state, State::Queued) {
                continue;
            }
            if entry.variants[i].last_used + 1 < frame {
                entry.variants.swap_remove(i);
                if entry.variants.is_empty() {
                    let dead = entry.src.path_len();
                    self.entries.remove(&job.src);
                    self.forgot(dead);
                }
                self.stats.skipped += 1;
                self.news = true;
                continue;
            }
            let work = match &entry.src {
                Owned::Path(p) => {
                    let mut buf = self.spare.pop().unwrap_or_else(|| String::with_capacity(p.len.saturating_add(16)));
                    buf.clear();
                    buf.push_str(p.get(&self.paths));
                    Work::Path(buf)
                }
                Owned::Bytes(b) => Work::Bytes(b),
                Owned::Symbol { .. } => unreachable!("only files and bytes decode in the background"),
            };
            self.serial = self.serial.wrapping_add(1);
            let v = &mut entry.variants[i];
            v.state = State::Decoding;
            v.serial = self.serial;
            self.in_flight += 1;
            let start = Start {
                inbox: self.inbox.clone(),
                device: self.device.clone(),
                work,
                src: job.src,
                bucket: job.bucket,
                serial: self.serial,
            };
            STARTS.lock().expect("decode queue lock poisoned").push_back(start);
            dispatch(background_queue(), decode_next);
        }
    }

    /// Takes in what background threads delivered. True if an image landed or failed.
    fn drain(&mut self) -> bool {
        self.inbox.woken.store(false, Ordering::Release);
        if !self.inbox.pending.swap(false, Ordering::AcqRel) {
            return false;
        }
        std::mem::swap(&mut *self.inbox.msgs.lock().expect("image inbox lock poisoned"), &mut self.msgs);
        let mut msgs = std::mem::take(&mut self.msgs);
        let mut landed = false;
        for msg in msgs.drain(..) {
            match msg {
                Msg::Done(done) => {
                    self.in_flight -= 1;
                    landed |= self.land(done);
                }
                Msg::Retired(key) => self.unregister(key),
                Msg::Updated => self.updated = true,
            }
        }
        self.msgs = msgs;
        self.news |= landed;
        landed
    }

    fn land(&mut self, done: Done) -> bool {
        self.stats.decode_micros += done.micros as u64;
        if let Work::Path(buf) = done.work {
            self.spare.push(buf);
        }
        let Some(entry) = self.entries.get_mut(&done.src) else { return false };
        let Some(i) = entry.variants.iter().position(|v| v.bucket == done.bucket) else { return false };
        if entry.variants[i].serial != done.serial || !matches!(entry.variants[i].state, State::Decoding) {
            return false;
        }
        match done.result {
            Err(msg) => {
                entry.variants[i].state = State::Failed;
                self.stats.failed += 1;
                if self.logged.insert(done.src) {
                    eprintln!("coffee: image {msg}");
                }
            }
            Ok((image, size)) => {
                self.stats.decoded += 1;
                entry.intrinsic = Some(size);
                let full = size.0.max(size.1);
                let mut b = done.bucket;
                if !entry.vector && image.width.max(image.height) >= full && b != full {
                    if let Some(j) = entry.variants.iter().position(|v| v.bucket == full) {
                        if entry.variants[j].state.holds_pixels() {
                            entry.variants.swap_remove(i);
                            return true;
                        }
                        entry.variants.swap_remove(j);
                    }
                    b = full;
                }
                let v = entry.variants.iter_mut().find(|v| v.bucket == done.bucket).expect("landing variant");
                v.bucket = b;
                self.bytes += cost(image.width, image.height);
                v.state = State::Decoded(image);
            }
        }
        true
    }

    /// LRU by last drawn frame, down to 90% of the budget so it doesn't run every frame.
    fn evict(&mut self) {
        self.flush_drawn();
        let goal = self.budget / 10 * 9;
        let frame = self.frame;
        self.victims.clear();
        for (&key, e) in &self.entries {
            for v in e.variants.iter() {
                if v.state.holds_pixels() && v.last_used + 1 < frame {
                    push_batch(&mut self.victims, (v.last_used, key, v.bucket));
                }
            }
        }
        self.victims.sort_unstable();
        let victims = std::mem::take(&mut self.victims);
        for &(_, key, b) in &victims {
            if self.bytes <= goal {
                break;
            }
            self.remove_variant(key, b);
            self.stats.evicted += 1;
        }
        self.victims = victims;
    }

    /// Lets go of everything, for a build a hot update replaced: every texture an entry holds, and those
    /// of the app's `Pixels`, goes through `free`, and every table gives its memory back. Decodes still
    /// running land in an inbox nobody drains.
    #[cfg(target_os = "macos")]
    pub(crate) fn clear_all(&mut self, free: &mut dyn FnMut(ImageId)) {
        let entries = std::mem::take(&mut self.entries);
        let drawn = entries.values().flat_map(|e| e.variants.iter()).filter_map(|v| match v.state {
            State::Ready { id, .. } => Some(id),
            _ => None,
        });
        let lent = std::mem::take(&mut self.lent);
        for id in drawn.chain(lent.values().map(|l| l.id)).chain(std::mem::take(&mut self.to_free)) {
            free(id);
        }
        self.stand_ins = HashMap::new();
        self.paths = String::new();
        self.dead = 0;
        self.compacted = String::new();
        self.spare = Vec::new();
        self.metrics = Map::default();
        self.last_metrics = [None; 4];
        self.last_symbol = [None; 4];
        self.tiles = Vec::new();
        self.stack = VecDeque::new();
        self.msgs = Vec::new();
        symbol::handoff::retire();
        self.victims = Vec::new();
        self.logged = HashSet::new();
        self.bytes = 0;
    }

    /// Drops every decoded variant no frame drew this frame or the last, and frees its texture
    /// through `free`: a memory warning gives back everything the windows on screen don't show.
    /// `Pixels` the app lent are kept, since the app still holds them.
    #[cfg_attr(target_os = "macos", allow(dead_code, reason = "only iOS asks an app to give memory back"))]
    pub(crate) fn trim(&mut self, free: &mut dyn FnMut(ImageId)) {
        self.flush_drawn();
        let frame = self.frame;
        self.victims.clear();
        for (&key, e) in &self.entries {
            for v in e.variants.iter() {
                if v.state.holds_pixels() && v.last_used + 1 < frame {
                    push_batch(&mut self.victims, (v.last_used, key, v.bucket));
                }
            }
        }
        self.victims.sort_unstable();
        let victims = std::mem::take(&mut self.victims);
        for &(_, key, b) in &victims {
            self.remove_variant(key, b);
            self.stats.evicted += 1;
        }
        self.victims = victims;
        for id in self.to_free.drain(..) {
            free(id);
        }
    }

    /// Past `LENT_CAP`: unregisters the least recently drawn app `Pixels` (never one drawn this
    /// frame or the last) down to 90% of it.
    fn evict_lent(&mut self) {
        let goal = LENT_CAP / 10 * 9;
        let frame = self.frame;
        self.victims.clear();
        for lent in self.lent.values() {
            if lent.last_used + 1 < frame {
                push_batch(&mut self.victims, (lent.last_used, lent.pixels_id.get(), 0));
            }
        }
        self.victims.sort_unstable();
        let victims = std::mem::take(&mut self.victims);
        for &(_, key, _) in &victims {
            if self.lent.len() <= goal {
                break;
            }
            self.unregister(key);
            self.stats.evicted += 1;
        }
        self.victims = victims;
    }

    fn unregister(&mut self, pixels_id: u64) {
        if let Some(lent) = self.lent.remove(pixels_id) {
            push_batch(&mut self.to_free, lent.id);
        }
    }

    fn remove_variant(&mut self, key: u64, b: u32) {
        let Some(e) = self.entries.get_mut(&key) else { return };
        let Some(i) = e.variants.iter().position(|v| v.bucket == b) else { return };
        let v = e.variants.swap_remove(i);
        if e.variants.is_empty() {
            let dead = e.src.path_len();
            self.entries.remove(&key);
            self.forgot(dead);
        }
        self.release(v.state);
    }

    fn remove_entry(&mut self, key: u64) {
        if let Some(mut e) = self.entries.remove(&key) {
            if matches!(e.src, Owned::Symbol { .. }) {
                self.flush_symbols();
            }
            self.forgot(e.src.path_len());
            while !e.variants.is_empty() {
                let v = e.variants.swap_remove(0);
                self.release(v.state);
            }
        }
    }

    /// `bytes` of paths belong to entries that are gone. Once they outnumber the live ones,
    /// the live paths move to a fresh arena, so a long session doesn't keep every path it saw.
    fn forgot(&mut self, bytes: usize) {
        self.dead += bytes;
        if self.dead < COMPACT_DEAD || self.dead < self.paths.len() / 2 {
            return;
        }
        self.flush_symbols();
        self.last_metrics = [None; 4];
        let live = &mut self.compacted;
        live.clear();
        for e in self.entries.values_mut() {
            if let Owned::Path(p) | Owned::Symbol { name: p, .. } = &mut e.src {
                *p = PathRef::push(live, p.get(&self.paths));
            }
        }
        for m in self.metrics.values_mut() {
            m.name = PathRef::push(live, m.name.get(&self.paths));
        }
        std::mem::swap(&mut self.paths, &mut self.compacted);
        self.dead = 0;
    }

    fn release(&mut self, state: State) {
        self.bytes -= state.cost();
        if let State::Ready { id, .. } = state {
            #[cfg(target_os = "macos")]
            if let Some(slot) = self.tiles.get_mut(id.index as usize % TILE_SLOTS)
                && slot.is_some_and(|(current, _, _)| current == id)
            { *slot = None; }
            push_batch(&mut self.to_free, id);
        }
    }
}

enum Next {
    Upload,
    Queue,
    Wait,
    Failed,
}

/// The app owns the texture, so only `LENT_CAP` limits these registrations.
struct Lent {
    pixels_id: std::num::NonZeroU64,
    id: ImageId,
    last_used: u64,
}

/// The ids of a batch of new tiles are consecutive, so their low bits usually
/// identify the registration directly. Keep collisions in a sparse overflow
/// map: neither an id wrapping this table nor a late retirement loses a handle.
#[derive(Default)]
struct Registrations {
    front: Vec<Option<Lent>>,
    overflow: Map<Lent>,
    len: usize,
}

impl Registrations {
    const SLOTS: usize = 128;

    fn len(&self) -> usize {
        self.len
    }

    fn get_mut(&mut self, id: u64) -> Option<&mut Lent> {
        if let Some(Some(lent)) = self.front.get_mut(id as usize % Self::SLOTS)
            && lent.pixels_id.get() == id
        {
            return Some(lent);
        }
        self.overflow.get_mut(&pixels_key(id))
    }

    fn insert(&mut self, lent: Lent) {
        if self.front.is_empty() {
            self.front.resize_with(Self::SLOTS, || None);
        }
        let slot = lent.pixels_id.get() as usize % Self::SLOTS;
        if let Some(old) = self.front[slot].replace(lent) {
            self.overflow.insert(pixels_key(old.pixels_id.get()), old);
        }
        self.len += 1;
    }

    fn remove(&mut self, id: u64) -> Option<Lent> {
        let slot = self.front.get_mut(id as usize % Self::SLOTS)?;
        let old = if slot.as_ref().is_some_and(|l| l.pixels_id.get() == id) {
            slot.take()
        } else {
            self.overflow.remove(&pixels_key(id))
        }?;
        self.len -= 1;
        Some(old)
    }

    fn values(&self) -> impl Iterator<Item = &Lent> {
        self.front.iter().flatten().chain(self.overflow.values())
    }
}

struct Entry {
    src: Owned,
    /// Full-resolution pixel size, EXIF orientation applied, once a decode or `measure` read it.
    intrinsic: Option<(u32, u32)>,
    /// `measure` read the header already (even if that failed).
    probed: bool,
    /// A PDF: drawn at whatever size is asked for, never stopping at its own.
    vector: bool,
    variants: Variants,
}

/// An entry's size variants. Almost every entry has one, so the first is stored inline.
#[derive(Default)]
enum Variants {
    #[default]
    None,
    One([Variant; 1]),
    Many(Vec<Variant>),
}

impl Variants {
    fn push(&mut self, v: Variant) {
        *self = match std::mem::take(self) {
            Variants::None => Variants::One([v]),
            Variants::One([a]) => Variants::Many(vec![a, v]),
            Variants::Many(mut all) => {
                all.push(v);
                Variants::Many(all)
            }
        };
    }

    fn swap_remove(&mut self, i: usize) -> Variant {
        match self {
            Variants::Many(all) => all.swap_remove(i),
            _ => {
                let Variants::One([v]) = std::mem::take(self) else { panic!("swap_remove({i}) on no variants") };
                v
            }
        }
    }
}

impl std::ops::Deref for Variants {
    type Target = [Variant];
    fn deref(&self) -> &[Variant] {
        match self {
            Variants::None => &[],
            Variants::One(v) => v,
            Variants::Many(all) => all,
        }
    }
}

impl std::ops::DerefMut for Variants {
    fn deref_mut(&mut self) -> &mut [Variant] {
        match self {
            Variants::None => &mut [],
            Variants::One(v) => v,
            Variants::Many(all) => all,
        }
    }
}

struct Variant {
    /// Long-edge size bucket, the whole image's long edge once known, or 0 for symbols.
    bucket: u32,
    state: State,
    last_used: u64,
    /// Matches the decode in flight, so a stale result can't land on a newer variant.
    serial: u32,
}

enum State {
    Queued,
    Decoding,
    Decoded(Box<Decoded>),
    Ready { id: ImageId, width: u32, height: u32 },
    Failed,
}

impl State {
    fn holds_pixels(&self) -> bool {
        matches!(self, State::Decoded(_) | State::Ready { .. })
    }

    fn cost(&self) -> usize {
        match self {
            State::Decoded(d) => cost(d.width, d.height),
            State::Ready { width, height, .. } => cost(*width, *height),
            _ => 0,
        }
    }
}

fn cost(width: u32, height: u32) -> usize {
    (width as usize * height as usize * 4).max(MIN_COST)
}

/// The cache's own copy of a source's identity.
enum Owned {
    Path(PathRef),
    Bytes(&'static [u8]),
    Symbol { name: PathRef, spec: SymbolSpec },
}

/// A path in the cache's arena: `paths[at..at + len]`.
#[derive(Clone, Copy)]
struct PathRef {
    at: usize,
    len: usize,
}

impl PathRef {
    fn push(paths: &mut String, name: &str) -> Self {
        let at = paths.len();
        paths.push_str(name);
        Self { at, len: name.len() }
    }

    #[inline(always)]
    fn matches(self, paths: &str, name: &str) -> bool {
        let n = self.len;
        if n != name.len() {
            return false;
        }
        let a = &paths.as_bytes()[self.at..self.at + n];
        let b = name.as_bytes();
        match n {
            1..=3 => a[0] == b[0] && a[n / 2] == b[n / 2] && a[n - 1] == b[n - 1],
            4..=7 => a[..4] == b[..4] && a[n - 4..] == b[n - 4..],
            8..=16 => a[..8] == b[..8] && a[n - 8..] == b[n - 8..],
            _ => a == b,
        }
    }

    fn get<'a>(&self, paths: &'a str) -> &'a str {
        &paths[self.at..self.at + self.len]
    }
}

impl Owned {
    fn is(&self, src: &Source, paths: &str) -> bool {
        match (self, src) {
            (Owned::Path(a), Source::Path(b)) => a.get(paths) == *b,
            (Owned::Bytes(a), Source::Bytes(b)) => std::ptr::eq(a.as_ptr(), b.as_ptr()) && a.len() == b.len(),
            _ => false,
        }
    }

    fn is_symbol(&self, name: &str, spec: SymbolSpec, paths: &str) -> bool {
        matches!(self, Owned::Symbol { name: n, spec: s } if *s == spec && n.matches(paths, name))
    }

    /// Arena bytes this source holds.
    fn path_len(&self) -> usize {
        match self {
            Owned::Path(p) | Owned::Symbol { name: p, .. } => p.len,
            _ => 0,
        }
    }
}

/// What makes two symbol rasters the same: size, weight step, color to 8 bits, scale.
#[derive(Clone, Copy, PartialEq, Eq)]
struct SymbolSpec {
    size: u32,
    weight: u8,
    color: [u8; 4],
    scale: u32,
}

impl SymbolSpec {
    fn new(point_size: f32, weight: u8, color: Color, scale: f32) -> SymbolSpec {
        let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        SymbolSpec {
            size: point_size.to_bits(),
            weight,
            color: [c(color.r), c(color.g), c(color.b), c(color.a)],
            scale: scale.to_bits(),
        }
    }

    /// Extend the metrics key (already includes name, size and weight). A symbol that measures
    /// otherwise since the display's scale changed is drawn anew.
    fn key(&self, metrics_key: u64, width: u32, height: u32) -> u64 {
        let mut h = Mix::new(TAG_SYMBOL);
        h.u64(metrics_key);
        h.u64(width as u64 | ((height as u64) << 32));
        h.u64(u32::from_le_bytes(self.color) as u64 | ((self.scale as u64) << 32));
        h.finish()
    }
}

/// Index before loading the first byte. Fold one more length bit into the slot;
/// both fronts always check the complete name and spec for collisions.
fn symbol_slot(name: &str) -> usize {
    (name.len() ^ (name.len() >> 1)) & 3
}

#[derive(Clone, Copy)]
struct MetricsEntry {
    key: u64,
    name: PathRef,
    size: u32,
    weight: f32,
    metrics: Option<SymbolMetrics>,
}

/// Use the unrounded inputs as a bitwise-comparable key in the draw front.
fn symbol_look(size: f32, weight: f32, color: Color, scale: f32) -> [u32; 7] {
    [size, weight, scale, color.r, color.g, color.b, color.a].map(f32::to_bits)
}

#[derive(Clone, Copy)]
struct LastSymbol {
    key: u64,
    name: PathRef,
    look: [u32; 7],
    draw: SymbolDraw,
    used: u64,
}

#[derive(Clone, Copy)]
struct Job {
    src: u64,
    bucket: u32,
}

enum Work {
    /// A buffer from `spare`, handed back with the result.
    Path(String),
    Bytes(&'static [u8]),
}

/// A decode to start: one is queued in `STARTS` for each `decode_next` dispatched.
struct Start {
    inbox: Arc<Inbox>,
    /// Where to make the texture, if the cache has a device.
    device: Option<Device>,
    work: Work,
    src: u64,
    bucket: u32,
    serial: u32,
}

/// Decodes waiting for a background thread, oldest first. Shared by every cache; each start
/// carries the inbox its result goes to.
static STARTS: Mutex<VecDeque<Start>> = Mutex::new(VecDeque::new());

const SCRATCH_CAP: usize = 4 << 20;
thread_local! {
    static SCRATCH: Cell<Vec<u8>> = const { Cell::new(Vec::new()) };
}

/// A symbol's texture, made and already in a frame, waiting for AppKit to draw the symbol into it.
struct SymbolFill {
    texture: crate::sys::metal::Texture,
    /// Holds back every frame's submission until the pixels are in.
    _filling: crate::gpu::Filling,
    name: String,
    /// Point size, weight, color and scale, as `rasterize_symbol` takes them.
    look: (f32, f32, Color, f32),
}

/// Symbols waiting to be drawn off the main thread, oldest first, and whether a worker is on them.
/// One worker at a time: they draw beside the main thread rather than each on a thread of its own,
/// which would cost a launch more memory than it saves time.
static SYMBOL_FILLS: Mutex<(VecDeque<SymbolFill>, bool)> = Mutex::new((VecDeque::new(), false));

/// Draws every waiting symbol into its texture, on this (background) thread.
fn fill_symbols() {
    loop {
        let Some(fill) = ({
            let mut fills = SYMBOL_FILLS.lock().unwrap_or_else(|e| e.into_inner());
            let next = fills.0.pop_front();
            fills.1 = next.is_some();
            next
        }) else {
            return;
        };
        let (point_size, weight, color, scale) = fill.look;
        let (w, h) = (fill.texture.width(), fill.texture.height());
        let pixels = Some((w as u32, h as u32));
        autoreleasepool(|| match rasterize_symbol_into(pixels, &fill.name, point_size, weight, color, scale) {
            Some(r) => fill.texture.replace_region(0, 0, w, h, &r.image.pixels, w * 4),
            None => fill.texture.replace_region(0, 0, w, h, &vec![0; w * h * 4], w * 4),
        });
    }
}

/// Runs the oldest queued start on this (background) thread.
fn decode_next() {
    let Some(Start { inbox, device, work, src, bucket, serial }) = STARTS.lock().expect("decode queue lock poisoned").pop_front()
    else {
        return;
    };
    let start = Instant::now();
    let result = autoreleasepool(|| {
        let pixels = if device.is_some() { SCRATCH.take() } else { Vec::new() };
        let mut result = match &work {
            Work::Path(p) => decode::load_path(p, bucket, pixels),
            Work::Bytes(b) => decode::load_bytes(b, bucket, pixels),
        };
        if let (Some(device), Ok((d, _))) = (&device, &mut result) {
            d.texture = Some(crate::gpu::image_texture(device, d.width, d.height, &d.pixels));
            let pixels = std::mem::take(&mut d.pixels);
            if pixels.capacity() < SCRATCH_CAP {
                SCRATCH.set(pixels);
            }
        }
        result.map(|(image, size)| (Box::new(image), size))
    });
    let micros = start.elapsed().as_micros().min(u32::MAX as u128) as u32;
    inbox.push(Msg::Done(Done {
        src,
        bucket,
        serial,
        result,
        micros,
        work,
    }));
}

/// The handoff from background threads to the main thread: finished decodes, and app
/// `Pixels` that dropped (from any thread).
pub(super) struct Inbox {
    msgs: Mutex<Vec<Msg>>,
    pending: AtomicBool,
    /// A wake is already on its way to the main queue.
    woken: AtomicBool,
    waker: Option<fn()>,
}

impl Inbox {
    fn push(&self, msg: Msg) {
        push_batch(&mut self.msgs.lock().expect("image inbox lock poisoned"), msg);
        self.pending.store(true, Ordering::Release);
        if let Some(wake) = self.waker
            && !self.woken.swap(true, Ordering::AcqRel)
        {
            dispatch(main_queue(), wake);
        }
    }

    /// The `Pixels` with this id dropped; its texture can go.
    pub(super) fn retire(&self, pixels_id: u64) {
        self.push(Msg::Retired(pixels_id));
    }

    /// Some `Pixels` that was drawn changed.
    pub(super) fn updated(&self) {
        self.push(Msg::Updated);
    }
}

enum Msg {
    Done(Done),
    Retired(u64),
    /// A `Pixels` was updated: its windows repaint.
    Updated,
}

struct Done {
    src: u64,
    bucket: u32,
    serial: u32,
    result: Result<(Box<Decoded>, (u32, u32)), String>,
    micros: u32,
    /// The job's path buffer, back for reuse.
    work: Work,
}

const TAG_PATH: u8 = 1;
const TAG_BYTES: u8 = 2;
const TAG_PIXELS: u8 = 3;
const TAG_SYMBOL: u8 = 4;
const TAG_METRICS: u8 = 5;

/// A kind tag and the identity bytes mixed eight bytes at a time (FxHash's step), then an
/// avalanche so the map can use it as is. Paint hashes every visible image's path each frame.
struct Mix(u64);

impl Mix {
    fn new(tag: u8) -> Mix {
        let mut h = Mix(0xcbf2_9ce4_8422_2325);
        h.u64(tag as u64);
        h
    }

    fn bytes(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        for &w in words {
            self.u64(u64::from_le_bytes(w));
        }
        let mut last = [0; 8];
        last[..rest.len()].copy_from_slice(rest);
        self.u64(u64::from_le_bytes(last));
        self.u64(bytes.len() as u64);
    }

    /// Short names that miss the front: cover all bytes with overlapping
    /// words instead of copying a variable-length tail to the stack. The
    /// caller folds the length into the size and weight word.
    fn symbol(&mut self, b: &[u8]) {
        match b.len() {
            1..=3 => self.u64(b[0] as u64 | ((b[b.len() / 2] as u64) << 8) | ((b[b.len() - 1] as u64) << 16)),
            4..=7 => {
                let lo = u32::from_le_bytes(*b.first_chunk().unwrap());
                let hi = u32::from_le_bytes(*b.last_chunk().unwrap());
                self.u64(lo as u64 | ((hi as u64) << 32));
            }
            8..=16 => {
                self.u64(u64::from_le_bytes(*b.first_chunk().unwrap()));
                self.u64(u64::from_le_bytes(*b.last_chunk().unwrap()));
            }
            _ => self.bytes(b),
        }
    }

    fn u64(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    fn finish(self) -> u64 {
        let mut x = self.0;
        x ^= x >> 33;
        x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
        x ^= x >> 33;
        x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        x ^ (x >> 33)
    }
}

pub(super) fn source_key(src: &Source) -> u64 {
    match *src {
        Source::Path(p) => {
            let mut h = Mix::new(TAG_PATH);
            h.bytes(p.as_bytes());
            h.finish()
        }
        Source::Bytes(b) => {
            let mut h = Mix::new(TAG_BYTES);
            h.u64(b.as_ptr() as u64);
            h.u64(b.len() as u64);
            h.finish()
        }
        Source::Pixels(p) => pixels_key(p.id()),
    }
}

fn pixels_key(id: u64) -> u64 {
    let mut h = Mix::new(TAG_PIXELS);
    h.u64(id);
    h.finish()
}

/// Keys are already well-mixed hashes, so the map uses them as is.
#[derive(Default)]
struct KeyHasher(u64);

impl Hasher for KeyHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = self.0.rotate_left(8) ^ b as u64;
        }
    }

    fn write_u64(&mut self, v: u64) {
        self.0 = v;
    }
}

type Map<V> = HashMap<u64, V, BuildHasherDefault<KeyHasher>>;
