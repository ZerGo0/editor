import ctypes
import time
from ctypes import byref, c_bool, c_char_p, c_int, c_int32, c_long, c_uint8, c_uint32, c_uint64, c_void_p

ON_SCREEN_ONLY = 1
UTF8 = 0x08000100
SINT32 = 3
RUSAGE_V2 = 2
WINDOW_POLL_SECONDS = 0.003
NANOSECONDS = 1e9


class Usage(ctypes.Structure):
    _fields_ = [("uuid", c_uint8 * 16)] + [
        (name, c_uint64)
        for name in (
            "user_time system_time idle_wakeups interrupt_wakeups pageins wired resident footprint "
            "start_time exit_time child_user child_system child_idle_wakeups child_interrupt_wakeups "
            "child_pageins child_elapsed disk_read disk_written"
        ).split()
    ]


class Timebase(ctypes.Structure):
    _fields_ = [("numerator", c_uint32), ("denominator", c_uint32)]


system = ctypes.CDLL("/usr/lib/libSystem.B.dylib")
foundation = ctypes.CDLL("/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation")
graphics = ctypes.CDLL("/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics")
foundation.CFStringCreateWithCString.restype = c_void_p
foundation.CFStringCreateWithCString.argtypes = [c_void_p, c_char_p, c_uint32]
foundation.CFArrayGetCount.restype = c_long
foundation.CFArrayGetCount.argtypes = [c_void_p]
foundation.CFArrayGetValueAtIndex.restype = c_void_p
foundation.CFArrayGetValueAtIndex.argtypes = [c_void_p, c_long]
foundation.CFDictionaryGetValue.restype = c_void_p
foundation.CFDictionaryGetValue.argtypes = [c_void_p, c_void_p]
foundation.CFNumberGetValue.restype = c_bool
foundation.CFNumberGetValue.argtypes = [c_void_p, c_int, c_void_p]
foundation.CFRelease.argtypes = [c_void_p]
graphics.CGWindowListCopyWindowInfo.restype = c_void_p
graphics.CGWindowListCopyWindowInfo.argtypes = [c_uint32, c_uint32]
OWNER = foundation.CFStringCreateWithCString(None, b"kCGWindowOwnerPID", UTF8)
LAYER = foundation.CFStringCreateWithCString(None, b"kCGWindowLayer", UTF8)


def usage(pid):
    found = Usage()
    if system.proc_pid_rusage(c_int(pid), c_int(RUSAGE_V2), byref(found)) != 0:
        raise RuntimeError(f"process {pid} is not running")
    return found


def footprint(pid):
    return usage(pid).footprint


def cpu_seconds(pid):
    base = Timebase()
    system.mach_timebase_info(byref(base))
    found = usage(pid)
    return (found.user_time + found.system_time) * base.numerator / base.denominator / NANOSECONDS


def number(window, key):
    value = c_int32(-1)
    reference = foundation.CFDictionaryGetValue(window, key)
    if reference:
        foundation.CFNumberGetValue(reference, SINT32, byref(value))
    return value.value


def has_window(pid):
    windows = graphics.CGWindowListCopyWindowInfo(ON_SCREEN_ONLY, 0)
    if not windows:
        return False
    try:
        entries = (foundation.CFArrayGetValueAtIndex(windows, i) for i in range(foundation.CFArrayGetCount(windows)))
        return any(number(w, OWNER) == pid and number(w, LAYER) == 0 for w in entries)
    finally:
        foundation.CFRelease(windows)


def wait_for_window(process, timeout):
    end = time.time() + timeout
    while time.time() < end:
        if process.poll() is not None:
            raise RuntimeError(f"the app exited with {process.returncode} before it showed a window")
        if has_window(process.pid):
            return time.time()
        time.sleep(WINDOW_POLL_SECONDS)
    raise RuntimeError("the app showed no window in time")
