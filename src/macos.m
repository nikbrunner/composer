#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <Carbon/Carbon.h>
#import <objc/runtime.h>
#ifdef COMPOSER_RESIDENT_TEST
#import <sys/stat.h>
#endif

// GPUI's applicationWillTerminate: notification is too late to cancel Dock Quit.
static bool allowQuit;
static bool (*requestQuit)(void);
static void (^pendingReply)(bool);

static NSApplicationTerminateReply beginQuit(void (^reply)(bool)) {
    if (allowQuit) return NSTerminateNow;
    if (!pendingReply) {
        if (!requestQuit()) return NSTerminateCancel;
        pendingReply = reply;
    }
    return NSTerminateLater;
}

static NSApplicationTerminateReply shouldTerminate(__unused id delegate, __unused SEL command,
                                                   NSApplication *sender) {
    return beginQuit(^(bool approve) {
        // AppKit can synchronously tear down GPUI. Finish the current update first.
        dispatch_async(dispatch_get_main_queue(), ^{
            [sender replyToApplicationShouldTerminate:approve];
        });
    });
}

bool draft_intercept_quit(bool (*callback)(void)) {
    // Install before GPUI sets its delegate. Never replace a framework implementation.
    Class delegate = objc_lookUpClass("GPUIApplicationDelegate");
    SEL selector = @selector(applicationShouldTerminate:);
    struct objc_method_description method = protocol_getMethodDescription(
        @protocol(NSApplicationDelegate), selector, NO, YES);
    if (!delegate || !method.types || class_respondsToSelector(delegate, selector) ||
        !class_addMethod(delegate, selector, (IMP)shouldTerminate, method.types)) return false;
    requestQuit = callback;
    return true;
}

#ifndef COMPOSER_RESIDENT_TEST
typedef struct {
    UInt32 keyCode;
    UInt32 modifiers;
} Shortcut;

const Shortcut DRAFT_DEFAULT_SHORTCUT = { kVK_ANSI_D, cmdKey | shiftKey | optionKey | controlKey };
static Shortcut currentShortcut;
static EventHotKeyID shortcutID = { 'Cmps', 0 };
static EventHotKeyRef shortcut;
static EventHandlerRef shortcutHandler;
static void (*wakePopup)(pid_t);

static OSStatus shortcutPressed(__unused EventHandlerCallRef handler, EventRef event,
                                __unused void *context) {
    EventHotKeyID key;
    if (GetEventParameter(event, kEventParamDirectObject, typeEventHotKeyID, NULL,
                          sizeof(key), NULL, &key) != noErr ||
        key.signature != shortcutID.signature || key.id != shortcutID.id || !wakePopup)
        return eventNotHandledErr;
    // Focus can change while the wake waits for the editor's draft snapshot.
    wakePopup(NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier);
    return noErr;
}

bool draft_register_shortcut(Shortcut binding, void (*callback)(pid_t)) {
    if (shortcut && binding.keyCode == currentShortcut.keyCode &&
        binding.modifiers == currentShortcut.modifiers) return true;

    // Reserve the new binding first. A conflict must leave the previous shortcut working.
    EventTargetRef target = GetApplicationEventTarget();
    EventHotKeyID nextID = { shortcutID.signature, shortcutID.id + 1 };
    EventHotKeyRef next;
    OSStatus status = RegisterEventHotKey(binding.keyCode, binding.modifiers, nextID,
                                          target, kEventHotKeyExclusive, &next);
    if (status != noErr) {
        NSLog(@"Composer cannot register the shortcut (OSStatus %d).", (int)status);
        return false;
    }
    if (!shortcut) {
        EventTypeSpec pressed = { kEventClassKeyboard, kEventHotKeyPressed };
        status = InstallEventHandler(target, shortcutPressed, 1, &pressed, NULL, &shortcutHandler);
    } else {
        status = UnregisterEventHotKey(shortcut);
    }
    if (status != noErr) {
        UnregisterEventHotKey(next);
        NSLog(@"Composer cannot update the shortcut (OSStatus %d).", (int)status);
        return false;
    }
    shortcut = next;
    currentShortcut = binding;
    shortcutID = nextID;
    wakePopup = callback;
    return true;
}
#endif

static bool replyToQuit(bool approve) {
    if (!pendingReply) return false;
    void (^reply)(bool) = pendingReply;
    pendingReply = nil;
    reply(approve);
    return true;
}

void draft_cancel_quit(void) {
    replyToQuit(false);
}

bool draft_allow_quit(void) {
    if (allowQuit) return true;
    allowQuit = true;
#ifndef COMPOSER_RESIDENT_TEST
    if (shortcut) {
        wakePopup = NULL;
        UnregisterEventHotKey(shortcut);
        RemoveEventHandler(shortcutHandler);
        shortcut = NULL;
    }
#endif
    return replyToQuit(true);
}

void draft_show(void) {
    // Becoming key can synchronously ask GPUI to draw. Let its current update finish first.
    dispatch_async(dispatch_get_main_queue(), ^{
        [NSApp unhideWithoutActivation];
        [NSApp activateIgnoringOtherApps:YES];
    });
}

#ifdef COMPOSER_RESIDENT_TEST
bool draft_quit_probe(void) {
    __block int replies = 0;
    __block bool approved = true;
    void (^answer)(bool) = ^(bool approve) {
        replies++;
        approved = approve;
    };
    if (beginQuit(answer) != NSTerminateLater || beginQuit(answer) != NSTerminateLater) return false;
    draft_cancel_quit();
    draft_cancel_quit();
    if (replies != 1 || approved || beginQuit(answer) != NSTerminateLater) return false;
    if (!draft_allow_quit() || beginQuit(answer) != NSTerminateNow) return false;
    draft_cancel_quit();
    return replies == 2 && approved;
}

static pid_t fixtureParent;

pid_t draft_prepare_fixture(void) {
    @autoreleasepool {
        NSBundle *bundle = NSBundle.mainBundle;
        struct stat input;
        pid_t parent = getppid();
        if (![bundle.bundleIdentifier isEqualToString:@"com.nikbrunner.ComposerFixture"] ||
            ![bundle.executableURL.lastPathComponent isEqualToString:@"ComposerFixture"] ||
            parent <= 1 || fstat(STDIN_FILENO, &input) != 0 ||
            (input.st_mode & S_IFMT) != S_IFIFO) return 0;
        fixtureParent = parent;
        return parent;
    }
}
#endif

// Only the latest capture can be a paste destination. All calls run on the main thread.
static NSRunningApplication *app;
static pid_t pid;
static bool canPaste;
static NSInteger clipboardVersion;
static NSData *name, *icon, *text;

static bool running(void) {
    return pid > 0 && !app.terminated && app.processIdentifier == pid;
}

static bool frontmost(void) {
    NSRunningApplication *current = NSWorkspace.sharedWorkspace.frontmostApplication;
    return running() && app.active && current.processIdentifier == pid && [app isEqual:current];
}

void draft_clear_target(void) {
    app = nil;
    pid = 0;
    canPaste = false;
    clipboardVersion = -1;
    name = icon = text = nil;
}

static bool captureStillFrontmost(void) {
    if (frontmost()) return true;
    draft_clear_target();
    return false;
}

static id attribute(id element, CFStringRef key) {
    if (!element || CFGetTypeID((__bridge CFTypeRef)element) != AXUIElementGetTypeID()) return nil;
    CFTypeRef value = NULL;
    if (AXUIElementCopyAttributeValue((__bridge AXUIElementRef)element, key, &value) != kAXErrorSuccess) return nil;
    return CFBridgingRelease(value);
}

static id markerAttribute(id field, CFStringRef key, id input) {
    CFTypeRef value = NULL;
    if (!input || AXUIElementCopyParameterizedAttributeValue((__bridge AXUIElementRef)field, key,
            (__bridge CFTypeRef)input, &value) != kAXErrorSuccess) return nil;
    return CFBridgingRelease(value);
}

// Chromium flattens Quill paragraphs in AXSelectedText. Marker lengths use the same UTF-16 offsets.
static NSString *quillSelection(id field, NSString *selected) {
    NSArray *classes = attribute(field, kAXDOMClassListAttribute);
    if (![classes isKindOfClass:NSArray.class] || ![classes containsObject:@"ql-editor"]) return selected;
    NSArray *groups = attribute(field, kAXChildrenAttribute);
    if (![groups isKindOfClass:NSArray.class] || groups.count < 2) return selected;
    id range = attribute(field, kAXSelectedTextRangeAttribute);
    CFRange selection;
    if (!range || CFGetTypeID((__bridge CFTypeRef)range) != AXValueGetTypeID() ||
        !AXValueGetValue((__bridge AXValueRef)range, kAXValueTypeCFRange, &selection) ||
        selection.location < 0 || selection.length != (CFIndex)selected.length) return selected;

    NSUInteger start = selection.location, end = start + selected.length, offset = 0;
    NSMutableString *result = [NSMutableString string];
    bool haveText = false;
    CFAbsoluteTime deadline = CFAbsoluteTimeGetCurrent() + 0.05;
    for (id group in groups) {
        if (offset > end) break;
        if (CFAbsoluteTimeGetCurrent() > deadline ||
            ![attribute(group, kAXRoleAttribute) isEqual:(__bridge id)kAXGroupRole]) return selected;
        id span = markerAttribute(field, kAXTextMarkerRangeForUIElementParameterizedAttribute, group);
        if (!span || CFGetTypeID((__bridge CFTypeRef)span) != AXTextMarkerRangeGetTypeID()) return selected;
        NSNumber *length = markerAttribute(field, kAXLengthForTextMarkerRangeParameterizedAttribute, span);
        if (![length isKindOfClass:NSNumber.class] || length.integerValue <= 0 ||
            length.unsignedIntegerValue > NSUIntegerMax - offset) return selected;
        NSUInteger next = offset + length.unsignedIntegerValue;
        bool empty = [attribute(group, kAXSubroleAttribute) isEqual:(__bridge id)kAXEmptyGroupSubrole];
        if (empty && length.integerValue != 1) return selected;
        if (offset == end) {
            if (!empty || !haveText) break;
            // Quill can end the selection at the start of a blank paragraph, before its placeholder.
            id markers = attribute(field, kAXSelectedTextMarkerRangeAttribute);
            if (!markers || CFGetTypeID((__bridge CFTypeRef)markers) != AXTextMarkerRangeGetTypeID()) return selected;
            id last = CFBridgingRelease(AXTextMarkerRangeCopyEndMarker((__bridge AXTextMarkerRangeRef)markers));
            id owner = markerAttribute(field, kAXUIElementForTextMarkerParameterizedAttribute, last);
            if (!owner) return selected;
            if ([owner isEqual:group]) [result appendString:@"\n"];
            break;
        }
        if (next > start) {
            NSUInteger from = MAX(offset, start);
            NSString *chunk = [selected substringWithRange:NSMakeRange(from - start, MIN(next, end) - from)];
            if (empty != [chunk isEqual:@"\n"]) return selected;
            // Each blank paragraph already contributes one newline to the selected text.
            if (!empty && haveText) [result appendString:@"\n"];
            if (!empty) haveText = true;
            [result appendString:chunk];
        }
        offset = next;
    }
    // A fully selected blank editor has one placeholder per paragraph, but only N - 1 breaks.
    if (!haveText && start == 0 && offset == end && end == groups.count) {
        return [selected substringToIndex:end - 1];
    }
    return offset >= end ? result : selected;
}

// Missing AX focus does not prevent Paste. Only read selected text during capture.
static bool secureFocus(bool importSelection) {
    id system = CFBridgingRelease(AXUIElementCreateSystemWide());
    // Setting this on the system element bounds all AX messages from this process.
    if (!system || AXUIElementSetMessagingTimeout((__bridge AXUIElementRef)system, 0.25) != kAXErrorSuccess) return false;
    id application = CFBridgingRelease(AXUIElementCreateApplication(pid));
    id focused = attribute(application, kAXFocusedUIElementAttribute) ?: attribute(system, kAXFocusedUIElementAttribute);
    if (!focused || CFGetTypeID((__bridge CFTypeRef)focused) != AXUIElementGetTypeID()) return false;

    AXUIElementRef element = (__bridge AXUIElementRef)focused;
    CFTypeRef subrole = NULL;
    AXError status = AXUIElementCopyAttributeValue(element, kAXSubroleAttribute, &subrole);
    if ([CFBridgingRelease(subrole) isEqual:(__bridge id)kAXSecureTextFieldSubrole]) return true;
    if (!importSelection) return false;

    // A failed subrole lookup can hide a password field. A missing subrole is normal.
    if (status != kAXErrorSuccess && status != kAXErrorAttributeUnsupported && status != kAXErrorNoValue) return false;
    pid_t owner = 0;
    if (AXUIElementGetPid(element, &owner) != kAXErrorSuccess || owner != pid) return false;
    id role = attribute(focused, kAXRoleAttribute);
    if (![role isEqual:(__bridge id)kAXTextAreaRole] && ![role isEqual:(__bridge id)kAXTextFieldRole]) return false;
    if (!captureStillFrontmost()) return false;
    NSString *selected = attribute(focused, kAXSelectedTextAttribute);
    if (![selected isKindOfClass:NSString.class]) return false;
    if (selected.length) selected = quillSelection(focused, selected);
    text = [selected dataUsingEncoding:NSUTF8StringEncoding];
    return false;
}

static bool captureFromSource(pid_t source, pid_t frontmostPID, bool (^readTarget)(void)) {
    return source == frontmostPID && readTarget();
}

#ifdef COMPOSER_RESIDENT_TEST
bool draft_capture_probe(pid_t source, pid_t frontmostPID, bool *read) {
    return captureFromSource(source, frontmostPID, ^bool{
        *read = true;
        return true;
    });
}
#endif

bool draft_capture(pid_t source) {
    @autoreleasepool {
        draft_clear_target();
        if (source <= 0 || source == getpid()) return false;
#ifdef COMPOSER_RESIDENT_TEST
        if (source != fixtureParent || getppid() != fixtureParent) return false;
#endif
        NSRunningApplication *current = NSWorkspace.sharedWorkspace.frontmostApplication;
        return captureFromSource(source, current.processIdentifier, ^bool{
            if ([current.bundleIdentifier isEqualToString:@"com.nikbrunner.Draft"]) return false;
            app = current;
            pid = source;
            if (!captureStillFrontmost()) return false;
            canPaste = AXIsProcessTrusted() && !secureFocus(true);
            name = [app.localizedName dataUsingEncoding:NSUTF8StringEncoding];
            NSData *tiff = app.icon.TIFFRepresentation;
            if (tiff) {
                NSBitmapImageRep *bitmap = [NSBitmapImageRep imageRepWithData:tiff];
                icon = [bitmap representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
            }
            return captureStillFrontmost();
        });
    }
}

bool draft_can_paste(void) { return canPaste && running(); }
bool draft_trusted(void) { return AXIsProcessTrusted(); }

// Rust copies the bytes before the next capture.
const void *draft_name(size_t *length) { *length = name.length; return name.bytes; }
const void *draft_icon(size_t *length) { *length = icon.length; return icon.bytes; }
const void *draft_text(size_t *length) { *length = text.length; return text.bytes; }

bool draft_owns_copy(void) {
    return NSPasteboard.generalPasteboard.changeCount == clipboardVersion;
}

static NSPasteboardItem *draftItem(const void *bytes, size_t length) {
    NSPasteboardItem *item = [NSPasteboardItem new];
    NSString *draft = [[NSString alloc] initWithBytes:bytes length:length encoding:NSUTF8StringEncoding];
    if (!draft || ![item setString:draft forType:NSPasteboardTypeString]) return nil;
    return item;
}

#ifdef COMPOSER_RESIDENT_TEST
bool draft_item_matches_plain_text(const void *bytes, size_t length) {
    @autoreleasepool {
        NSPasteboardItem *item = draftItem(bytes, length);
        NSString *value = [item stringForType:NSPasteboardTypeString];
        NSData *original = [NSData dataWithBytes:bytes length:length];
        return [item.types isEqualToArray:@[NSPasteboardTypeString]] &&
            [[value dataUsingEncoding:NSUTF8StringEncoding] isEqualToData:original];
    }
}
#endif

bool draft_copy(const void *bytes, size_t length) {
    NSPasteboardItem *item = draftItem(bytes, length);
    if (!item) return false;
    NSPasteboard *board = NSPasteboard.generalPasteboard;
    // A later sample could already belong to another application.
    clipboardVersion = [board clearContents];
    return [board writeObjects:@[item]] && draft_owns_copy();
}

bool draft_activate(void) {
    if (!draft_can_paste() || !NSApp.active || !AXIsProcessTrusted()) return false;
    if (@available(macOS 14.0, *)) [NSApp yieldActivationToApplication:app];
    return [app activateWithOptions:0];
}

// True means the draft is still safe on the clipboard, even if we could not paste.
bool draft_paste_or_keep_copy(void) {
    if (!canPaste || !frontmost() || !AXIsProcessTrusted() || secureFocus(false)) return draft_owns_copy();
    CGEventRef down = CGEventCreateKeyboardEvent(NULL, kVK_ANSI_V, true);
    CGEventRef up = CGEventCreateKeyboardEvent(NULL, kVK_ANSI_V, false);
    if (down && up) {
        CGEventSetFlags(down, kCGEventFlagMaskCommand);
        CGEventSetFlags(up, kCGEventFlagMaskCommand);
        // On Dvorak this physical key can be Command-K. Never guess the shortcut.
        if (@available(macOS 10.15, *)) {
            NSEvent *event = [NSEvent eventWithCGEvent:down];
            NSString *key = [event charactersByApplyingModifiers:NSEventModifierFlagCommand];
            if ([key isEqualToString:@"v"] && AXIsProcessTrusted() && frontmost() && draft_owns_copy()) {
                CGEventPostToPid(pid, down);
                CGEventPostToPid(pid, up);
            }
        }
    }
    if (down) CFRelease(down);
    if (up) CFRelease(up);
    return draft_owns_copy();
}
