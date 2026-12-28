// The picker covers the app being pointed at. Resolve the window underneath it first,
// then ask only that app for the element at the pointer.
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>

// Keep the Tauri window hidden. Activating it could bring Grimoire's other
// windows in front of the very thing the user is pointing at.
@interface GrimoirePointPanel : NSPanel
@end

@implementation GrimoirePointPanel
- (BOOL)canBecomeKeyWindow { return YES; }
@end

void grimoire_point_show(NSView *webView) {
    NSWindow *owner = webView.window;
    NSScreen *screen = NSScreen.mainScreen;
    for (NSScreen *candidate in NSScreen.screens) {
        if (NSPointInRect(NSEvent.mouseLocation, candidate.frame)) {
            screen = candidate;
            break;
        }
    }
    NSPanel *panel = [[GrimoirePointPanel alloc] initWithContentRect:screen.visibleFrame
        styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    panel.releasedWhenClosed = NO;
    panel.opaque = NO;
    panel.backgroundColor = NSColor.clearColor;
    panel.hasShadow = NO;
    panel.hidesOnDeactivate = NO;
    panel.acceptsMouseMovedEvents = YES;
    panel.level = NSPopUpMenuWindowLevel;
    panel.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorFullScreenAuxiliary;

    // The owner still handles IPC and destruction. Its close notification keeps
    // the panel alive exactly as long as this picker, including shortcut toggles.
    __block id observer;
    observer = [NSNotificationCenter.defaultCenter addObserverForName:NSWindowWillCloseNotification
        object:owner queue:nil usingBlock:^(__unused NSNotification *note) {
            [NSNotificationCenter.defaultCenter removeObserver:observer];
            observer = nil;
            [panel close];
        }];
    [panel.contentView addSubview:webView];
    webView.frame = panel.contentView.bounds;
    [panel makeFirstResponder:webView];
    [panel makeKeyAndOrderFront:nil];
}

static id attribute(AXUIElementRef element, CFStringRef key) {
    CFTypeRef value = NULL;
    AXUIElementCopyAttributeValue(element, key, &value);
    return CFBridgingRelease(value);
}

static NSString *stringAttribute(AXUIElementRef element, CFStringRef key) {
    id value = attribute(element, key);
    return [value isKindOfClass:NSString.class] ? value : @"";
}

static BOOL bounds(AXUIElementRef element, CGRect *box) {
    id position = attribute(element, kAXPositionAttribute);
    id size = attribute(element, kAXSizeAttribute);
    return position && size && CFGetTypeID((__bridge CFTypeRef)position) == AXValueGetTypeID()
        && CFGetTypeID((__bridge CFTypeRef)size) == AXValueGetTypeID()
        && AXValueGetValue((__bridge AXValueRef)position, kAXValueCGPointType, &box->origin)
        && AXValueGetValue((__bridge AXValueRef)size, kAXValueCGSizeType, &box->size);
}

static BOOL visibleFrame(NSDictionary *window, CGRect *frame) {
    NSDictionary *bounds = window[(__bridge NSString *)kCGWindowBounds];
    return [window[(__bridge NSString *)kCGWindowAlpha] doubleValue] > 0 && bounds &&
        CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)bounds, frame);
}

// The list is front to back, including floating panels above ordinary app windows.
static NSDictionary *windowAt(NSArray *windows, CGPoint point) {
    for (NSDictionary *window in windows) {
        CGRect frame;
        if (visibleFrame(window, &frame) && CGRectContainsPoint(frame, point)) return window;
    }
    return nil;
}

// Even when the pointer is on an exposed part of a paragraph, its AX value
// can include text behind another window or outside the app's own bounds.
static BOOL exposed(NSArray *windows, NSDictionary *owner, CGRect element) {
    for (NSDictionary *window in windows) {
        CGRect frame;
        if (!visibleFrame(window, &frame)) continue;
        if (window == owner) return CGRectContainsRect(frame, element);
        if (CGRectIntersectsRect(frame, element)) return NO;
    }
    return NO;
}

static NSString *appIcon(NSRunningApplication *app) {
    // Only redraw the small badge when the pointer enters a different app.
    static pid_t lastPid;
    static NSString *icon;
    @synchronized (NSRunningApplication.class) {
        if (lastPid != app.processIdentifier) {
            lastPid = app.processIdentifier;
            NSImage *image = app.icon;
            NSRect size = NSMakeRect(0, 0, 36, 36);
            CGImageRef cg = [image CGImageForProposedRect:&size context:nil hints:nil];
            icon = nil;
            if (cg) {
                NSBitmapImageRep *rep = [[NSBitmapImageRep alloc] initWithCGImage:cg];
                icon = [[rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}] base64EncodedStringWithOptions:0];
            }
        }
        return icon ?: @"";
    }
}

static void describeElement(NSMutableDictionary *result, pid_t pid, CGPoint point, NSArray *windows, NSDictionary *owner) {
    if (pid == getpid() || !AXIsProcessTrusted()) return;
    AXUIElementRef app = AXUIElementCreateApplication(pid);
    AXUIElementSetMessagingTimeout(app, 0.15);
    // Electron exposes its web content to assistive apps on request. This is a
    // runtime attribute of the target process, not a macOS permission prompt.
    CFStringRef manual = CFSTR("AXManualAccessibility");
    Boolean supported = false;
    if (AXUIElementIsAttributeSettable(app, manual, &supported) == kAXErrorSuccess && supported &&
        ![attribute(app, manual) boolValue]) {
        AXUIElementSetAttributeValue(app, manual, kCFBooleanTrue);
    }
    AXUIElementRef hit = NULL;
    AXUIElementCopyElementAtPosition(app, point.x, point.y, &hit);
    CFRelease(app);
    if (!hit) return;
    id current = CFBridgingRelease(hit);
    id candidate = nil;
    CGRect frame = CGRectZero;
    BOOL isText = NO, checkedParents = NO;
    // A password control can return a child as the hit. Check its ancestors
    // before reading any content, with a limit for malformed or cyclic trees.
    for (int depth = 0; current && depth < 64; depth++) {
        AXUIElementRef el = (__bridge AXUIElementRef)current;
        AXUIElementSetMessagingTimeout(el, 0.15);
        NSString *role = stringAttribute(el, kAXRoleAttribute);
        if ([stringAttribute(el, kAXSubroleAttribute) isEqualToString:@"AXSecureTextField"]) {
            result[@"secure"] = @YES;
            return;
        }
        if ([role isEqualToString:@"AXWindow"] || [role isEqualToString:@"AXApplication"]) {
            checkedParents = YES;
            break;
        }
        if (!candidate && role.length && ![role isEqualToString:@"AXWebArea"] && ![role isEqualToString:@"AXScrollArea"]
            && bounds(el, &frame) && CGRectContainsPoint(frame, point)) {
            candidate = current;
            isText = [role isEqualToString:@"AXStaticText"];
        }
        current = attribute(el, kAXParentAttribute);
    }
    if (!candidate || !checkedParents) return;
    [result addEntriesFromDictionary:@{@"x": @(frame.origin.x), @"y": @(frame.origin.y),
        @"width": @(frame.size.width), @"height": @(frame.size.height)}];
    if (!exposed(windows, owner, frame)) return;
    // Never take a whole editor's value just because the pointer landed on one line.
    AXUIElementRef el = (__bridge AXUIElementRef)candidate;
    NSString *text = isText ? stringAttribute(el, kAXValueAttribute) : @"";
    if (!text.length) text = stringAttribute(el, kAXTitleAttribute);
    if (!text.length) text = stringAttribute(el, kAXDescriptionAttribute);
    if (text.length > 4096) text = [[text substringWithRange:[text rangeOfComposedCharacterSequencesForRange:NSMakeRange(0, 4096)]] stringByAppendingString:@"…"];
    result[@"text"] = text;
}

// Both entry points return owned NSData to Rust and run off the UI thread.
void *grimoire_point_target(CGWindowID picker, double x, double y) {
    @autoreleasepool {
        CGPoint point = CGPointMake(x, y);
        NSArray *windows = CFBridgingRelease(CGWindowListCopyWindowInfo(
            kCGWindowListOptionOnScreenBelowWindow | kCGWindowListExcludeDesktopElements, picker));
        NSDictionary *window = windowAt(windows, point);
        pid_t pid = [window[(__bridge NSString *)kCGWindowOwnerPID] intValue];
        if (!pid) return NULL;
        NSRunningApplication *app = [NSRunningApplication runningApplicationWithProcessIdentifier:pid];
        NSMutableDictionary *result = [@{@"app": app.localizedName ?: @"Screen", @"icon": appIcon(app)} mutableCopy];
        describeElement(result, pid, point, windows, window);
        return (void *)CFBridgingRetain([NSJSONSerialization dataWithJSONObject:result options:0 error:nil]);
    }
}

// Capture just the chosen rectangle, without the picker, its labels, or the pointer.
// A single image lives in memory until the user sends or dismisses the selection.
void *grimoire_point_image(CGWindowID picker, double x, double y, double width, double height) {
    @autoreleasepool {
        if (@available(macOS 14.0, *)) {
            dispatch_semaphore_t ready = dispatch_semaphore_create(0);
            __block NSData *data = nil;
            [SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:YES
                completionHandler:^(SCShareableContent *content, NSError *error) {
                SCDisplay *screen = nil;
                CGRect rect = CGRectMake(x, y, width, height);
                for (SCDisplay *display in content.displays) {
                    if (CGRectContainsRect(CGDisplayBounds(display.displayID), rect)) { screen = display; break; }
                }
                SCWindow *overlay = nil;
                for (SCWindow *window in content.windows) {
                    if (window.windowID == picker) { overlay = window; break; }
                }
                if (error || !screen || !overlay) {
                    dispatch_semaphore_signal(ready);
                    return;
                }
                CGRect display = CGDisplayBounds(screen.displayID);
                SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:screen excludingWindows:@[overlay]];
                SCStreamConfiguration *config = [SCStreamConfiguration new];
                config.sourceRect = CGRectOffset(rect, -display.origin.x, -display.origin.y);
                double scale = MIN(filter.pointPixelScale, 4096.0 / MAX(width, height));
                config.width = MAX(1, round(width * scale));
                config.height = MAX(1, round(height * scale));
                config.showsCursor = NO;
                [SCScreenshotManager captureImageWithFilter:filter configuration:config completionHandler:^(CGImageRef image, NSError *err) {
                    if (image && !err) {
                        NSBitmapImageRep *rep = [[NSBitmapImageRep alloc] initWithCGImage:image];
                        data = [rep representationUsingType:NSBitmapImageFileTypeJPEG properties:@{NSImageCompressionFactor: @0.9}];
                    }
                    dispatch_semaphore_signal(ready);
                }];
            }];
            if (dispatch_semaphore_wait(ready, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC)) == 0)
                return (void *)CFBridgingRetain(data);
        }
        return NULL;
    }
}
