#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <Carbon/Carbon.h>

// One invocation remembers one running app. All calls run on the main thread.
static NSRunningApplication *app;
static pid_t pid;
static bool canPaste;
static NSInteger clipboardVersion;
static NSData *name, *icon, *text;

static bool launcher(NSRunningApplication *candidate) {
    return [candidate.bundleIdentifier.lowercaseString hasPrefix:@"com.raycast."] ||
           [candidate.localizedName.lowercaseString hasPrefix:@"raycast"];
}

static bool running(void) {
    return pid > 0 && !app.terminated && app.processIdentifier == pid;
}

static bool frontmost(void) {
    NSRunningApplication *current = NSWorkspace.sharedWorkspace.frontmostApplication;
    return running() && app.active && current.processIdentifier == pid && [app isEqual:current];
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

// Missing AX focus does not prevent Paste. Only read selected text at startup.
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
    NSString *selected = attribute(focused, kAXSelectedTextAttribute);
    if (![selected isKindOfClass:NSString.class]) return false;
    if (selected.length) selected = quillSelection(focused, selected);
    if (frontmost()) text = [selected dataUsingEncoding:NSUTF8StringEncoding];
    return false;
}

void draft_capture(void) {
    @autoreleasepool {
        NSWorkspace *workspace = NSWorkspace.sharedWorkspace;
        app = workspace.frontmostApplication;
        // Raycast can still be dismissing its panel when it starts the executable.
        for (int i = 0; i < 20 && launcher(app); i++) {
            [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.02]];
            app = workspace.frontmostApplication;
        }
        pid = app.processIdentifier;
        if (launcher(app) || pid == getpid() || [app.bundleIdentifier isEqualToString:@"com.nikbrunner.Draft"] ||
            !frontmost()) return;
        // A launcher can activate Composer while AppKit loads and encodes the footer icon.
        canPaste = AXIsProcessTrusted() && !secureFocus(true);
        name = [app.localizedName dataUsingEncoding:NSUTF8StringEncoding];
        NSData *tiff = app.icon.TIFFRepresentation;
        if (tiff) {
            NSBitmapImageRep *bitmap = [NSBitmapImageRep imageRepWithData:tiff];
            icon = [bitmap representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
        }
    }
}

bool draft_can_paste(void) { return canPaste && running(); }
bool draft_trusted(void) { return AXIsProcessTrusted(); }

// The backing data stays alive until process exit. Rust copies the bytes immediately.
const void *draft_name(size_t *length) { *length = name.length; return name.bytes; }
const void *draft_icon(size_t *length) { *length = icon.length; return icon.bytes; }
const void *draft_text(size_t *length) { *length = text.length; return text.bytes; }

bool draft_owns_copy(void) {
    return NSPasteboard.generalPasteboard.changeCount == clipboardVersion;
}

bool draft_copy(const void *plain, size_t plainLen, const void *html, size_t htmlLen) {
    NSPasteboardItem *item = [NSPasteboardItem new];
    NSString *markdown = [[NSString alloc] initWithBytes:plain length:plainLen encoding:NSUTF8StringEncoding];
    if (![item setString:markdown forType:NSPasteboardTypeString] ||
        ![item setData:[NSData dataWithBytes:html length:htmlLen] forType:NSPasteboardTypeHTML]) return false;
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
