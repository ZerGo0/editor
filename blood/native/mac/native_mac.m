#import <AppKit/AppKit.h>
#include <fcntl.h>
#include <math.h>
#include <string.h>
#include <unistd.h>
#include "native_abi.h"

void *blood_mac_nswindow(uint64_t host);

static NSString *const kAppearanceKey = @"effectiveAppearance";
static NSString *const kLookEvent = @"look";
static NSString *const kScreensEvent = @"screens";

static int g_pipe[2] = { -1, -1 };
static NSMutableArray<NSData *> *g_events = nil;
static NSMutableArray<NSMenuItem *> *g_app_items = nil;

static void push_event(NSString *event) {
    [g_events addObject:[event dataUsingEncoding:NSUTF8StringEncoding]];
    const uint8_t mark = 1;
    (void)!write(g_pipe[1], &mark, sizeof mark);
}

static NSString *string_of(const uint8_t *text, uint64_t len) {
    return [[NSString alloc] initWithBytes:text length:(NSUInteger)len encoding:NSUTF8StringEncoding];
}

static uint64_t copy_out(NSString *text, uint8_t *out, uint64_t cap) {
    NSData *data = [text dataUsingEncoding:NSUTF8StringEncoding];
    if (data.length > cap) return 0;
    memcpy(out, data.bytes, data.length);
    return data.length;
}

static NSWindow *window_of(uint64_t host) {
    if (host) return (__bridge NSWindow *)blood_mac_nswindow(host);
    NSApplication *app = [NSApplication sharedApplication];
    return app.mainWindow ? app.mainWindow : app.windows.firstObject;
}

@interface BloodNativeObserver : NSObject <NSMenuDelegate>
- (void)choose:(NSMenuItem *)item;
- (void)lookChanged:(NSNotification *)note;
- (void)screensChanged:(NSNotification *)note;
@end

@implementation BloodNativeObserver
- (void)choose:(NSMenuItem *)item { push_event([@"menu\t" stringByAppendingString:(NSString *)item.representedObject]); }
- (BOOL)menuHasKeyEquivalent:(NSMenu *)menu forEvent:(NSEvent *)event target:(id *)target action:(SEL *)action {
    (void)menu;
    if (![NSApplication sharedApplication].modalWindow || !(event.modifierFlags & NSEventModifierFlagCommand)) return NO;
    NSDictionary<NSString *, NSString *> *panel_keys = @{ @"x": @"cut:", @"c": @"copy:", @"v": @"paste:", @"a": @"selectAll:", @"z": @"undo:" };
    NSString *name = panel_keys[event.charactersIgnoringModifiers];
    if (!name) return NO;
    *target = nil;
    *action = NSSelectorFromString(name);
    return YES;
}
- (void)lookChanged:(NSNotification *)note { (void)note; push_event(kLookEvent); }
- (void)screensChanged:(NSNotification *)note { (void)note; push_event(kScreensEvent); }
- (void)observeValueForKeyPath:(NSString *)path ofObject:(id)object change:(NSDictionary *)change context:(void *)context {
    (void)path; (void)object; (void)change; (void)context;
    push_event(kLookEvent);
}
@end

static BloodNativeObserver *g_observer = nil;

int32_t blood_native_start(void) {
    if (g_observer) return g_pipe[0];
    if (pipe(g_pipe) != 0) return -1;
    for (int i = 0; i < 2; i++) {
        (void)fcntl(g_pipe[i], F_SETFL, O_NONBLOCK);
        (void)fcntl(g_pipe[i], F_SETFD, FD_CLOEXEC);
    }
    @autoreleasepool {
        g_events = [NSMutableArray array];
        g_app_items = [NSMutableArray array];
        g_observer = [[BloodNativeObserver alloc] init];
        [[NSApplication sharedApplication] addObserver:g_observer forKeyPath:kAppearanceKey options:0 context:NULL];
        NSNotificationCenter *center = [NSNotificationCenter defaultCenter];
        [center addObserver:g_observer selector:@selector(lookChanged:) name:NSSystemColorsDidChangeNotification object:nil];
        [center addObserver:g_observer selector:@selector(screensChanged:) name:NSApplicationDidChangeScreenParametersNotification object:nil];
        [[[NSWorkspace sharedWorkspace] notificationCenter] addObserver:g_observer selector:@selector(lookChanged:)
            name:NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification object:nil];
    }
    return g_pipe[0];
}

uint64_t blood_native_next(uint8_t *out, uint64_t cap) {
    if (g_events.count == 0) {
        uint8_t marks[64];
        while (g_pipe[0] >= 0 && read(g_pipe[0], marks, sizeof marks) > 0) {}
        return 0;
    }
    @autoreleasepool {
        NSData *event = g_events.firstObject;
        [g_events removeObjectAtIndex:0];
        if (event.length > cap) return blood_native_next(out, cap);
        memcpy(out, event.bytes, event.length);
        return event.length;
    }
}

uint64_t blood_native_look(void) {
    @autoreleasepool {
        uint64_t look = NATIVE_LOOK_KNOWN;
        NSAppearance *appearance = [NSApplication sharedApplication].effectiveAppearance;
        NSAppearanceName name = [appearance bestMatchFromAppearancesWithNames:@[NSAppearanceNameAqua, NSAppearanceNameDarkAqua]];
        if ([name isEqualToString:NSAppearanceNameDarkAqua]) look |= NATIVE_LOOK_DARK;
        if ([NSWorkspace sharedWorkspace].accessibilityDisplayShouldIncreaseContrast) look |= NATIVE_LOOK_CONTRAST;
        NSColor *accent = [[NSColor controlAccentColor] colorUsingColorSpace:[NSColorSpace sRGBColorSpace]];
        if (accent) {
            uint64_t red = (uint64_t)lround(accent.redComponent * 255.0);
            uint64_t green = (uint64_t)lround(accent.greenComponent * 255.0);
            uint64_t blue = (uint64_t)lround(accent.blueComponent * 255.0);
            look |= NATIVE_LOOK_ACCENT | ((red << 16 | green << 8 | blue) << NATIVE_LOOK_RGB_SHIFT);
        }
        return look;
    }
}

static NSMenuItem *item_of(NSArray<NSString *> *fields) {
    NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:fields[2] action:@selector(choose:) keyEquivalent:@""];
    unichar key = (unichar)fields[3].integerValue;
    NSUInteger mods = (NSUInteger)fields[4].integerValue;
    NSInteger flags = fields[5].integerValue;
    if (key != 0) {
        item.keyEquivalent = [NSString stringWithCharacters:&key length:1];
        item.keyEquivalentModifierMask = ((mods & 1) ? NSEventModifierFlagCommand : 0) | ((mods & 2) ? NSEventModifierFlagShift : 0)
            | ((mods & 4) ? NSEventModifierFlagOption : 0) | ((mods & 8) ? NSEventModifierFlagControl : 0);
    }
    item.representedObject = fields[1];
    item.target = g_observer;
    item.enabled = (flags & NATIVE_ITEM_DISABLED) == 0;
    item.state = (flags & NATIVE_ITEM_CHECKED) ? NSControlStateValueOn : NSControlStateValueOff;
    return item;
}

static void put_app_items(NSMenu *menu, NSArray<NSMenuItem *> *items) {
    for (NSMenuItem *old in g_app_items) [menu removeItem:old];
    [g_app_items removeAllObjects];
    menu.autoenablesItems = YES;
    for (NSMenuItem *item in items) {
        [menu insertItem:item atIndex:(NSInteger)g_app_items.count];
        [g_app_items addObject:item];
    }
}

uint64_t blood_native_set_menus(const uint8_t *text, uint64_t len) {
    @autoreleasepool {
        NSMenu *bar = [NSApplication sharedApplication].mainMenu;
        NSString *description = string_of(text, len);
        if (!g_observer || !description || bar.numberOfItems < 2) return 0;
        while (bar.numberOfItems > 2) [bar removeItemAtIndex:1];
        NSMutableArray<NSMenuItem *> *app_items = [NSMutableArray array];
        NSMenu *menu = nil;
        for (NSString *line in [description componentsSeparatedByString:@"\n"]) {
            NSArray<NSString *> *fields = [line componentsSeparatedByString:@"\t"];
            NSString *kind = fields[0];
            NSMenuItem *item = nil;
            if ([kind isEqualToString:@"menu"]) {
                menu = [[NSMenu alloc] initWithTitle:fields[1]];
                menu.autoenablesItems = NO;
                menu.delegate = g_observer;
                NSMenuItem *title = [[NSMenuItem alloc] initWithTitle:fields[1] action:NULL keyEquivalent:@""];
                title.submenu = menu;
                [bar insertItem:title atIndex:bar.numberOfItems - 1];
            } else if ([kind isEqualToString:@"line"]) {
                item = [NSMenuItem separatorItem];
            } else if ([kind isEqualToString:@"item"]) {
                item = item_of(fields);
            } else if ([kind isEqualToString:@"fullscreen"]) {
                item = [[NSMenuItem alloc] initWithTitle:@"Enter Full Screen" action:@selector(toggleFullScreen:) keyEquivalent:@"f"];
                item.keyEquivalentModifierMask = NSEventModifierFlagCommand | NSEventModifierFlagControl;
            }
            if (!item) continue;
            if (menu) [menu addItem:item]; else [app_items addObject:item];
        }
        put_app_items([bar itemAtIndex:0].submenu, app_items);
        return (uint64_t)bar.numberOfItems;
    }
}

uint64_t blood_native_menu_titles(uint8_t *out, uint64_t cap) {
    @autoreleasepool {
        NSMutableArray<NSString *> *titles = [NSMutableArray array];
        for (NSMenuItem *item in [NSApplication sharedApplication].mainMenu.itemArray) {
            [titles addObject:[NSString stringWithFormat:@"%@ (%ld)", item.submenu.title, (long)item.submenu.numberOfItems]];
        }
        return copy_out([titles componentsJoinedByString:@", "], out, cap);
    }
}

uint64_t blood_native_choose(const uint8_t *id, uint64_t len) {
    @autoreleasepool {
        NSString *wanted = string_of(id, len);
        for (NSMenuItem *title in [NSApplication sharedApplication].mainMenu.itemArray) {
            NSInteger index = [title.submenu indexOfItemWithRepresentedObject:wanted];
            if (index < 0 || ![title.submenu itemAtIndex:index].isEnabled) continue;
            [title.submenu performActionForItemAtIndex:index];
            return 1;
        }
        return 0;
    }
}

uint64_t blood_native_window_state(uint64_t host) {
    @autoreleasepool {
        NSWindow *window = window_of(host);
        if (!window) return 0;
        if (window.styleMask & NSWindowStyleMaskFullScreen) return NATIVE_WINDOW_FULL_SCREEN;
        return window.zoomed ? NATIVE_WINDOW_MAXIMIZED : 0;
    }
}

void blood_native_maximize(uint64_t host) {
    @autoreleasepool {
        NSWindow *window = window_of(host);
        if (window && !window.zoomed) [window zoom:nil];
    }
}

void blood_native_keep_visible(uint64_t host) {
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

int64_t blood_native_trash(const uint8_t *path, uint64_t len, uint8_t *out, uint64_t cap) {
    @autoreleasepool {
        NSURL *trashed = nil;
        NSError *error = nil;
        NSURL *source = [NSURL fileURLWithPath:string_of(path, len)];
        if (![[NSFileManager defaultManager] trashItemAtURL:source resultingItemURL:&trashed error:&error]) {
            return -(int64_t)copy_out(error.localizedDescription, out, cap);
        }
        return (int64_t)copy_out(trashed.path, out, cap);
    }
}

void blood_native_click(uint64_t host, uint32_t button, float x, float y) {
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
