import AppKit
import ScreenCaptureKit

struct Failure: Error, CustomStringConvertible {
    let description: String
    init(_ message: String) { description = message }
}

let args = CommandLine.arguments
let bundleID = "com.nikbrunner.ComposerFixture"
guard args.count == 2, args[1].hasPrefix("/"),
      args[1].hasSuffix("/ComposerFixture.app/Contents/MacOS/ComposerFixture") else {
    fputs("Use tests/resident.sh with a disposable fixture.\n", stderr); exit(2)
}
let executable = URL(fileURLWithPath: args[1]).resolvingSymlinksInPath()
let bundle = executable.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
guard bundle.lastPathComponent == "ComposerFixture.app", Bundle(url: bundle)?.bundleIdentifier == bundleID,
      executable.path == bundle.appendingPathComponent("Contents/MacOS/ComposerFixture").path,
      CGPreflightPostEventAccess(), CGPreflightScreenCaptureAccess() else {
    fputs("Expected a fixture bundle and existing event posting and screen recording access.\n", stderr); exit(2)
}

let child = Process(), pipe = Pipe()
child.executableURL = executable
child.standardInput = pipe
let writer = pipe.fileHandleForWriting
let app = NSApplication.shared
app.setActivationPolicy(.regular)
let window = NSWindow(contentRect: NSRect(x: 100, y: 100, width: 480, height: 240),
                      styleMask: [.titled], backing: .buffered, defer: false)
window.title = "Composer resident test"
let fields = [0, 120].map { offset in
    let field = NSTextView(frame: NSRect(x: 0, y: offset, width: 480, height: 116))
    field.isRichText = false
    window.contentView!.addSubview(field)
    return field
}
let selected = "fixture" + UUID().uuidString.prefix(8)
fields[1].string = selected
var pid: pid_t = 0, editor: pid_t = 0
var popup: CGWindowID = 0
var front: pid_t { NSWorkspace.shared.frontmostApplication?.processIdentifier ?? 0 }
var stage = "starting"

func path(_ process: pid_t) -> String? {
    var bytes = [CChar](repeating: 0, count: 4 * Int(MAXPATHLEN))
    guard process > 0, proc_pidpath(process, &bytes, UInt32(bytes.count)) > 0 else { return nil }
    return String(cString: bytes)
}

func nvim(_ parent: pid_t) -> pid_t? {
    var ids = [pid_t](repeating: 0, count: 64)
    let size = Int32(ids.count * MemoryLayout<pid_t>.stride)
    let bytes = proc_listpids(UInt32(PROC_PPID_ONLY), UInt32(parent), &ids, size)
    guard bytes > 0, bytes < size else { return nil }
    let matches = ids.prefix(Int(bytes) / MemoryLayout<pid_t>.stride).filter { path($0)?.hasSuffix("/nvim") == true }
    return matches.count == 1 ? matches.first : nil
}

func checkEditor() throws {
    guard let direct = nvim(pid) else { throw Failure("missing or ambiguous Neovim child") }
    let current = nvim(direct) ?? direct // Bob can keep a wrapper process.
    if editor == 0 { editor = current; print("ComposerFixture PID \(pid), Neovim PID \(editor)") }
    guard editor == current else { throw Failure("Neovim PID changed to \(current)") }
}

// Only the fixture's visible windows matter. Other apps can have floating windows above it.
func visible() throws -> [CGWindowID] {
    guard let rows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], 0)
        as? [[String: Any]] else { throw Failure("cannot check window visibility") }
    return rows.compactMap { row in
        guard row[kCGWindowOwnerPID as String] as? pid_t == pid, row[kCGWindowLayer as String] as? Int == 0,
              (row[kCGWindowAlpha as String] as? Double ?? 0) > 0 else { return nil }
        return row[kCGWindowNumber as String] as? CGWindowID
    }
}

func inputCounts() -> [UInt32] {
    [CGEventType.keyDown, .leftMouseDown, .rightMouseDown, .otherMouseDown].map {
        CGEventSource.counterForEventType(.hidSystemState, eventType: $0)
    }
}
let initialCounts = inputCounts()
func checkSession() throws {
    guard inputCounts() == initialCounts, fields[0].string.isEmpty, fields[1].string == selected,
          !fields.contains(where: { $0.hasMarkedText() }) else { throw Failure("user input or changed test fields") }
    guard pid == 0 || (child.isRunning && child.processIdentifier == pid && path(pid) == executable.path &&
          [0, getpid(), pid].contains(front)) else { throw Failure("lost fixture process or focus") }
}

@MainActor
func wait(_ message: String, until done: () throws -> Bool) async throws {
    let deadline = ContinuousClock.now + .seconds(6)
    while true {
        try checkSession()
        if try done() { return }
        guard ContinuousClock.now < deadline else { throw Failure(message) }
        try await Task.sleep(for: .milliseconds(2))
    }
}

func focused() throws -> Bool {
    guard let target = NSWorkspace.shared.frontmostApplication, target.processIdentifier == pid,
          target.isActive, target.bundleIdentifier == bundleID, target.executableURL?.path == executable.path,
          !target.isHidden, !target.isTerminated else { return false }
    let ids = try visible()
    guard ids.count == 1 else { return false }
    popup = ids[0]
    return true
}

@discardableResult
func press(_ code: CGKeyCode, _ letter: String? = nil, command: Bool = false) throws -> UInt64 {
    guard let source = CGEventSource(stateID: .privateState),
          let down = CGEvent(keyboardEventSource: source, virtualKey: code, keyDown: true),
          let up = CGEvent(keyboardEventSource: source, virtualKey: code, keyDown: false) else { throw Failure("event creation") }
    down.flags = command ? .maskCommand : []; up.flags = down.flags
    if let letter, NSEvent(cgEvent: down)?.characters(byApplyingModifiers: command ? .command : []) != letter {
        throw Failure("unexpected keyboard layout for \(letter)")
    }
    try checkSession()
    guard pid > 0, try focused() else { throw Failure("not posting to an unfocused fixture") }
    let sent = mach_absolute_time()
    down.postToPid(pid); up.postToPid(pid)
    return sent
}

// src/grid.rs: a green block in Normal mode, a narrow caret in Insert mode.
enum View: Equatable {
    case unknown, empty, block, glyph(IndexSet), prompt
    var isGlyph: Bool {
        if case .glyph = self { return true }
        return false
    }
}
func view(_ image: CVPixelBuffer, footer: inout IndexSet) -> View {
    footer.removeAll()
    guard CVPixelBufferGetWidth(image) == 704, CVPixelBufferGetHeight(image) == 404,
          CVPixelBufferGetPixelFormatType(image) == kCVPixelFormatType_32BGRA,
          CVPixelBufferLockBaseAddress(image, .readOnly) == kCVReturnSuccess else { return .unknown }
    defer { CVPixelBufferUnlockBaseAddress(image, .readOnly) }
    guard let base = CVPixelBufferGetBaseAddress(image) else { return .unknown }
    let stride = CVPixelBufferGetBytesPerRow(image)
    var ink = IndexSet(), green = 0, left = 704, right = 0, gold = 0
    for line in 27..<352 {
        let row = base.advanced(by: line * stride).assumingMemoryBound(to: UInt8.self)
        for column in 30..<674 {
            let blue = Int(row[4*column]), greenChannel = Int(row[4*column+1]), red = Int(row[4*column+2])
            if max(red, greenChannel, blue) < 100 { continue }
            guard column < 46, line < 52 else { return .unknown }
            if greenChannel > 145 && greenChannel > blue + 35 && red > 125 {
                green += 1; left = min(left, column); right = max(right, column)
            } else if column < 41 && blue > 100 && red > 100 && blue > greenChannel && red > greenChannel {
                ink.insert(line * 704 + column)
            }
        }
    }
    if green >= 100, (30...32).contains(left), right - left >= 6 { return .block }
    guard green >= 18, right - left <= 2 else { return .unknown }
    if ink.isEmpty && (30...32).contains(left) { return .empty }
    guard ink.count >= 8, (38...43).contains(left) else { return .unknown }
    // Only the confirmation footer uses gold text across the center (src/popup.rs).
    for line in 365..<398 {
        let row = base.advanced(by: line * stride).assumingMemoryBound(to: UInt8.self)
        for column in 200..<500 where row[4*column+1] > 145 && Int(row[4*column+1]) > Int(row[4*column]) + 15 { gold += 1 }
        // Paste replaces “Copy only” and moves the Copy shortcut left.
        for column in 500..<681 where row[4*column+2] > 120 { footer.insert(line * 704 + column) }
    }
    return gold > 50 ? .prompt : .glyph(ink)
}

var timebase = mach_timebase_info_data_t()
mach_timebase_info(&timebase)
func ms(_ start: UInt64, _ end: UInt64) -> Double {
    Double(end - start) * Double(timebase.numer) / Double(timebase.denom) / 1e6
}

// Keep one window-only stream across hides. Never block the first key on capture startup.
final class Frames: NSObject, SCStreamOutput {
    var stream: SCStream?
    var windowID: CGWindowID = 0
    var state = View.unknown
    var footer = IndexSet()
    var after: UInt64 = 0, firstX: UInt64 = 0
    var samples = 0, unreadable = 0
    var upperBound = false
    func reset(_ time: UInt64) {
        after = time; state = .unknown; firstX = 0; samples = 0; unreadable = 0
    }
    @MainActor func start() async throws {
        try await stream?.stopCapture()
        let deadline = ContinuousClock.now + .seconds(2)
        let target: SCWindow
        while true {
            try checkSession()
            let content = try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: true)
            if try focused(), let match = content.windows.first(where: {
                $0.windowID == popup && $0.owningApplication?.processID == pid && $0.isOnScreen
            }) {
                target = match
                break
            }
            guard ContinuousClock.now < deadline else { throw Failure("capture service did not list fixture window \(popup)") }
            try await Task.sleep(for: .milliseconds(20))
        }
        windowID = target.windowID
        print("Capturing fixture window \(windowID), \(target.frame.size) points")
        let config = SCStreamConfiguration()
        config.width = 704; config.height = 404; config.minimumFrameInterval = .zero
        config.captureResolution = .nominal
        config.showsCursor = false; config.ignoreShadowsSingleWindow = true; config.includeChildWindows = false
        config.pixelFormat = kCVPixelFormatType_32BGRA; config.colorSpaceName = CGColorSpace.sRGB
        let capture = SCStream(filter: SCContentFilter(desktopIndependentWindow: target), configuration: config, delegate: nil)
        try capture.addStreamOutput(self, type: .screen, sampleHandlerQueue: .main)
        stream = capture
        try await capture.startCapture()
    }
    func stream(_ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer, of type: SCStreamOutputType) {
        guard stream === self.stream, sample.isValid, let image = sample.imageBuffer,
              let info = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false) as? [[SCStreamFrameInfo: Any]],
              let status = info.first?[.status] as? Int,
              status == SCFrameStatus.complete.rawValue || status == SCFrameStatus.started.rawValue else { return }
        let now = mach_absolute_time(), display = info.first?[.displayTime] as? UInt64 ?? 0
        let time = display > 0 && display <= now ? display : now
        guard time >= after else { return }
        state = view(image, footer: &footer); samples += 1
        if state == .unknown || state == .block { unreadable += 1 }
        if state.isGlyph && firstX == 0 {
            firstX = time; upperBound = samples == 1 || unreadable > 0 || time != display
        }
    }
}
let frames = Frames()

@MainActor
func select(_ range: NSRange, in field: NSTextView) async throws {
    window.makeFirstResponder(field)
    field.setSelectedRange(range)
    try await wait("field did not gain focus") { front == getpid() && app.isActive && window.isKeyWindow }
    try await Task.sleep(for: .milliseconds(100))
    try checkSession()
    guard front == getpid(), window.isKeyWindow, window.firstResponder === field,
          field.selectedRange() == range else { throw Failure("field lost focus or selection") }
}

@MainActor
func test() async throws {
    guard fcntl(writer.fileDescriptor, F_SETNOSIGPIPE, 1) == 0 else { throw Failure("cannot guard wake pipe") }
    window.makeKeyAndOrderFront(nil)
    app.activate(ignoringOtherApps: true)
    var focus = [Double](), glyph = [Double](), uncertain = 0
    var typedX: View?
    var copyOnly = IndexSet()
    // ScreenCaptureKit resamples the same lettering differently across streams.
    func matchesCopyOnly() -> Bool {
        let overlap = frames.footer.intersection(copyOnly).count
        return 3 * overlap >= 2 * frames.footer.union(copyOnly).count
    }
    for cycle in 0...11 {
        let resume = cycle == 11
        stage = resume ? "resume" : cycle == 0 ? "cold" : "warm \(cycle)"
        let field = fields[resume ? 1 : 0]
        try await select(NSRange(location: 0, length: field.string.utf16.count), in: field)
        let start = mach_absolute_time()
        if cycle == 0 { try child.run(); pid = child.processIdentifier }
        else { try writer.write(contentsOf: Data("wake\n".utf8)) }
        try await wait("no focused popup", until: focused)
        let active = ms(start, mach_absolute_time())
        if resume {
            // A retained draft need not repaint. Request a fresh frame, not the last pre-hide sample.
            frames.reset(mach_absolute_time())
            try await frames.start()
        } else {
            frames.reset(try press(7, "x"))
            if popup != frames.windowID { try await frames.start() }
        }
        try await wait("missing x or unreadable grid") { frames.firstX != 0 && frames.state.isGlyph }
        try checkEditor()
        if cycle == 0 { // Cold launch has no paste target.
            guard frames.footer.count > 50 else { throw Failure("unreadable Copy only footer") }
            copyOnly = frames.footer
        }
        if cycle == 10 {
            guard frames.footer.count > 50, !matchesCopyOnly() else {
                throw Failure("could not distinguish the Paste footer from Copy only")
            }
            typedX = frames.state
        }
        if resume {
            try await wait("field switch did not restore x") { frames.state == typedX }
            try await wait("field switch did not restore Copy only") { frames.state == typedX && matchesCopyOnly() }
            frames.reset(try press(12, "q", command: true))
            try await wait("no quit prompt") { frames.state == .prompt }
            frames.reset(try press(53))
            try await wait("cancel did not preserve x and Copy only") { frames.state == typedX && matchesCopyOnly() }
            print("Draft and Copy only footer retained across field switch and Quit cancellation")
        } else {
            let elapsed = ms(start, frames.firstX)
            print(String(format: "\(stage): focus %.1f ms, first observed x %.1f ms", active, elapsed)
                + (frames.upperBound ? " (upper bound)" : "") + ", unreadable frames \(frames.unreadable)")
            if cycle > 0 { focus.append(active); glyph.append(elapsed); if frames.upperBound { uncertain += 1 } }
        }
        if cycle != 10 { // Leave the tenth x for the second field.
            frames.reset(try press(51))
            try await wait("Backspace did not restore blank insert mode") { frames.state == .empty }
        }
        try press(13, "w", command: true)
        try await wait("popup did not hide") { try visible().isEmpty && front == getpid() }
        try checkEditor()
    }
    for (name, times) in [("focus", focus.sorted()), ("first observed x", glyph.sorted())] {
        print(String(format: "10 warm \(name): median %.1f ms, slowest %.1f ms", (times[4] + times[5])/2, times[9]))
    }
    print("No missing keys. Warm upper bounds: \(uncertain)/10.")

    stage = "selection"
    try await select((selected as NSString).range(of: "x"), in: fields[1])
    try writer.write(contentsOf: Data("wake\n".utf8))
    try await wait("no focused popup", until: focused)
    frames.reset(mach_absolute_time())
    try await frames.start()
    try await wait("no Normal-mode selection; check Accessibility for ComposerFixture") { frames.state == .block }
    // Normal-mode a reveals the selected glyph without typing it. Compare its ink with the tenth x.
    frames.reset(try press(0, "a"))
    try await wait("clean wake did not import exactly x") { frames.state == typedX }
    try checkEditor()
    print("Clean wake imported the selected x in Normal mode.")
}

Task { @MainActor in
    var failed = false
    do { try await test() } catch {
        failed = true
        let target = pid > 0 ? NSRunningApplication(processIdentifier: pid) : nil
        fputs("FAIL \(stage): \(error); child=\(pid) front=\(front) active=\(target?.isActive == true) hidden=\(target?.isHidden == true) "
            + "visible=\((try? visible()) ?? []) grid=\(frames.state) samples=\(frames.samples) unreadable=\(frames.unreadable)\n", stderr)
    }
    if pid > 0 && editor == 0 { try? checkEditor() }
    try? writer.close()
    try? await frames.stream?.stopCapture()
    let deadline = ContinuousClock.now + .seconds(5)
    while (child.isRunning || path(editor) != nil) && ContinuousClock.now < deadline { try? await Task.sleep(for: .milliseconds(20)) }
    if pid > 0 && child.isRunning && child.processIdentifier == pid && path(pid) == executable.path {
        fputs("FAIL: fixture did not exit on EOF, terminating only child \(pid)\n", stderr)
        failed = true
        child.terminate()
        let grace = ContinuousClock.now + .seconds(2)
        while (child.isRunning || path(editor) != nil) && ContinuousClock.now < grace {
            try? await Task.sleep(for: .milliseconds(20))
        }
    }
    if child.isRunning || path(pid) != nil || path(editor) != nil || (pid > 0 && child.terminationStatus != 0) {
        fputs("FAIL: check fixture PID \(pid) and editor PID \(editor) after EOF\n", stderr); failed = true
    } else if pid > 0 && editor > 0 {
        print("Cleanup: fixture \(pid) and Neovim \(editor) exited on EOF.")
    }
    exit(failed ? 1 : 0)
}
app.run()
