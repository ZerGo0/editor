#import <AppKit/AppKit.h>
#include "window_abi.h"

void *blood_mac_nswindow(uint64_t host);

static NSWindow *window_of(uint64_t host) {
    if (host) return (__bridge NSWindow *)blood_mac_nswindow(host);
    NSApplication *app = [NSApplication sharedApplication];
    return app.mainWindow ? app.mainWindow : app.windows.firstObject;
}

uint64_t blood_shell_window_state(uint64_t host) {
    @autoreleasepool {
        NSWindow *window = window_of(host);
        if (!window) return 0;
        if (window.styleMask & NSWindowStyleMaskFullScreen) return SHELL_WINDOW_FULL_SCREEN;
        return window.zoomed ? SHELL_WINDOW_MAXIMIZED : 0;
    }
}

void blood_shell_maximize(uint64_t host) {
    @autoreleasepool {
        NSWindow *window = window_of(host);
        if (window && !window.zoomed) [window zoom:nil];
    }
}

void blood_shell_keep_visible(uint64_t host) {
    @autoreleasepool {
        NSWindow *window = window_of(host);
        NSScreen *main = [NSScreen mainScreen];
        if (!window || !main || (window.styleMask & NSWindowStyleMaskFullScreen)) return;
        NSRect frame = window.frame;
        NSPoint handle = NSMakePoint(NSMidX(frame), NSMaxY(frame) - 1.0);
        for (NSScreen *screen in [NSScreen screens]) {
            if (NSPointInRect(handle, screen.visibleFrame)) return;
        }
        NSRect room = main.visibleFrame;
        frame.size.width = MIN(frame.size.width, room.size.width);
        frame.size.height = MIN(frame.size.height, room.size.height);
        frame.origin = NSMakePoint(NSMidX(room) - frame.size.width / 2.0, NSMidY(room) - frame.size.height / 2.0);
        [window setFrame:frame display:YES];
    }
}

void blood_shell_click(uint64_t host, uint32_t button, float x, float y) {
    @autoreleasepool {
        NSWindow *window = window_of(host);
        NSView *view = window.contentView;
        if (!view) return;
        NSPoint at = [view convertPoint:NSMakePoint(x, view.isFlipped ? y : view.bounds.size.height - y) toView:nil];
        NSEventType types[2] = { button == 0 ? NSEventTypeLeftMouseDown : NSEventTypeRightMouseDown,
                                 button == 0 ? NSEventTypeLeftMouseUp : NSEventTypeRightMouseUp };
        for (int i = 0; i < 2; i++) {
            NSEvent *event = [NSEvent mouseEventWithType:types[i] location:at modifierFlags:0
                timestamp:[[NSProcessInfo processInfo] systemUptime] windowNumber:window.windowNumber
                context:nil eventNumber:0 clickCount:1 pressure:1.0f];
            [[NSApplication sharedApplication] postEvent:event atStart:NO];
        }
    }
}
