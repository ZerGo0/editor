//! CPU clocks, thread identity, and memory footprint, for the timing probe (`crate::probe`).

const CLOCK_PROCESS_CPUTIME_ID: u32 = 12;
const CLOCK_THREAD_CPUTIME_ID: u32 = 16;

unsafe extern "C" {
    fn clock_gettime_nsec_np(clock: u32) -> u64;
    fn pthread_main_np() -> i32;
}

/// CPU time the calling thread has used, in nanoseconds.
pub fn thread_cpu_ns() -> u64 {
    unsafe { clock_gettime_nsec_np(CLOCK_THREAD_CPUTIME_ID) }
}

/// CPU time the whole process has used (user + system, all threads), in nanoseconds.
pub fn process_cpu_ns() -> u64 {
    unsafe { clock_gettime_nsec_np(CLOCK_PROCESS_CPUTIME_ID) }
}

/// True on the main thread. Safe to call from inside a global allocator.
pub fn is_main_thread() -> bool {
    unsafe { pthread_main_np() == 1 }
}

unsafe extern "C" {
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut std::ffi::c_void) -> i32;
}

/// This process's physical footprint now and its lifetime peak, in bytes: what `footprint` and
/// `vmmap` report as "Physical footprint" and "Physical footprint (peak)". (0, 0) if unavailable.
pub fn footprint() -> (u64, u64) {
    let mut info = [0u64; 2 + 35];
    let r = unsafe { proc_pid_rusage(std::process::id() as i32, 4, info.as_mut_ptr().cast()) };
    if r != 0 {
        return (0, 0);
    }
    (info[2 + 7], info[2 + 28])
}

#[repr(C)]
#[derive(Default)]
struct MallocStatistics {
    blocks_in_use: u32,
    size_in_use: usize,
    max_size_in_use: usize,
    size_allocated: usize,
}

unsafe extern "C" {
    fn malloc_zone_statistics(zone: *mut std::ffi::c_void, stats: *mut MallocStatistics);
    #[cfg(target_os = "macos")]
    fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
}

/// Gives the pages malloc holds empty back to the system, in every zone: freeing something big doesn't
/// shrink the app's footprint by itself, as malloc keeps the pages for what is allocated next.
#[cfg(target_os = "macos")]
pub(crate) fn malloc_pressure_relief() {
    // SAFETY: libSystem's malloc; a null zone means every zone, and a goal of 0 all there is.
    unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
}

/// Bytes allocated with malloc and not yet freed, in every zone, CoreFoundation's included.
pub fn heap_in_use() -> usize {
    let mut s = MallocStatistics::default();
    // SAFETY: a null zone asks for all zones; `s` is the struct malloc/malloc.h declares.
    unsafe { malloc_zone_statistics(std::ptr::null_mut(), &mut s) };
    s.size_in_use
}
