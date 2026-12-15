#if DEBUG
import AppKit
import LarpModel

/// `--settings-snapshot=<abs path.png>`: waits for the real Settings window to open with sample
/// data, captures it with its window chrome and materials, and exits. Combine it with
/// `--page=`, `--theme=` and `--appearance=`. It first asks `screencapture -l` for the window
/// (real materials and glass), then falls back to drawing the window into a bitmap.
/// `--settings-snapshot-method=cache` skips screencapture. The method used goes to stderr.
/// `--sample-profile-ids` prints the sample profile IDs (one per line) and exits.
/// `--window-resize-check` resizes the Settings window taller, shorter and diagonally, logs what
/// the window allowed, and exits 0 only when every size sticks and the window never offers full
/// screen: when first shown, with a sheet open and after the sheet closes.
/// Debug builds only; sample data only. It never runs larp or reads the user's data.
enum SettingsSnapshot {
    private static let prefix = "--settings-snapshot="
    /// The sample store behind the window, so the resize check can open a real sheet.
    @MainActor static weak var store: AppStore?

    static func runIfRequested() {
        if CommandLine.arguments.contains("--sample-profile-ids") {
            Task {
                let snapshot = try? await FixtureLarpClient().snapshot()
                let ids = (snapshot?.profiles.map(\.id) ?? []) + (snapshot?.externalProfiles.map(\.id) ?? [])
                print(ids.joined(separator: "\n"))
                exit(ids.isEmpty ? 1 : 0)
            }
            return
        }
        if CommandLine.arguments.contains("--window-resize-check") {
            // Run from a terminal, AppKit offers full screen only to a regular app, as the bundled one is.
            NSApplication.shared.setActivationPolicy(.regular)
            Task { @MainActor in exit(await checkResize() ? 0 : 1) }
            return
        }
        guard let arg = CommandLine.arguments.first(where: { $0.hasPrefix(prefix) }) else { return }
        let path = String(arg.dropFirst(prefix.count))
        guard path.hasPrefix("/"), path.lowercased().hasSuffix(".png") else { exit(2) }
        Task { @MainActor in exit(await capture(to: path) ? 0 : 1) }
    }

    @MainActor private static func settingsWindow() async -> NSWindow? {
        for _ in 0..<150 {
            if let window = NSApp.windows.first(where: { $0.isVisible && $0.styleMask.contains(.titled) }) {
                return window
            }
            try? await Task.sleep(nanoseconds: 100_000_000)
        }
        log("no Settings window")
        return nil
    }

    /// Asks for each size the way a drag does (the window delegate first), then sets it and
    /// lets SwiftUI lay out again. A size that snaps back means the user can't drag to it.
    @MainActor private static func checkResize() async -> Bool {
        guard let window = await settingsWindow() else { return false }
        try? await Task.sleep(nanoseconds: 1_500_000_000)
        let visible = (window.screen ?? NSScreen.main)?.visibleFrame ?? window.frame
        let start = window.frame.size
        var noFullScreen = offersNoFullScreen(window, "first shown")
        store?.sheet = .onboarding
        let opened = await waitForSheet(on: window, open: true)
        noFullScreen = offersNoFullScreen(window, "sheet open") && noFullScreen
        store?.sheet = nil
        let closed = await waitForSheet(on: window, open: false)
        noFullScreen = offersNoFullScreen(window, "sheet closed") && noFullScreen
        if !opened || !closed { log("resize: the setup sheet didn't open and close"); return false }
        log("resize: resizable=\(window.styleMask.contains(.resizable)) frame=\(start) min=\(window.minSize) "
            + "max=\(window.maxSize) contentMin=\(window.contentMinSize) contentMax=\(window.contentMaxSize) "
            + "screen=\(visible.size)")
        // Stay between the window's minimum and the screen, which can be small on CI runners.
        let contentMinimum = window.frameRect(forContentRect: NSRect(origin: .zero, size: window.contentMinSize)).size
        let minimum = NSSize(width: max(window.minSize.width, contentMinimum.width),
                             height: max(window.minSize.height, contentMinimum.height))
        let low = minimum.height + (visible.height - minimum.height) / 4
        let high = visible.height - (visible.height - minimum.height) / 4
        let narrow = max(minimum.width, start.width - 100)
        let wide = min(visible.width, narrow + 120)
        let targets = [
            ("shorter", NSSize(width: narrow, height: low)),
            ("taller", NSSize(width: narrow, height: high)),
            ("wider and shorter", NSSize(width: wide, height: low)),
            ("narrower and taller", NSSize(width: narrow, height: high)),
        ].filter { target in
            // A size that can't fit between the minimum and the screen proves nothing.
            let size = target.1
            return size.width >= minimum.width && size.width <= visible.width && size.height >= minimum.height
                && size.height <= visible.height
        }
        if high - low < 20 || targets.isEmpty { log("resize: screen too small to test resizing"); return false }
        // The minimum comes from the content; a long message must never raise it past this.
        let sensibleMinimum = minimum.height <= 600 && minimum.width <= 760
        if !sensibleMinimum { log("resize: minimum \(minimum) is too large") }
        var passed = noFullScreen && sensibleMinimum && window.styleMask.contains(.resizable)
        for (name, size) in targets {
            let allowed = window.delegate?.windowWillResize?(window, to: size) ?? size
            var frame = window.frame
            frame.origin.y += frame.height - size.height
            frame.size = size
            window.setFrame(frame, display: true)
            try? await Task.sleep(nanoseconds: 800_000_000)
            window.layoutIfNeeded()
            let result = window.frame.size
            let ok = [allowed, result].allSatisfy { abs($0.width - size.width) < 1 && abs($0.height - size.height) < 1 }
            log("resize: \(name) asked=\(size) delegate=\(allowed) result=\(result) \(ok ? "ok" : "FAIL")")
            passed = passed && ok
        }
        return passed
    }

    /// Reads the live title bar button, not just the window's setting: tiling window managers tile
    /// a window whose full screen button is enabled and then pin its height.
    @MainActor private static func offersNoFullScreen(_ window: NSWindow, _ moment: String) -> Bool {
        let button = window.standardWindowButton(.zoomButton)
        let fullScreenButton = button?.cell?.accessibilitySubrole() == .fullScreenButton && button?.isEnabled == true
        let behavior = window.collectionBehavior
        let ok = !fullScreenButton && behavior.contains(.fullScreenNone) && !behavior.contains(.fullScreenPrimary)
        log("resize: \(moment): fullScreenButton=\(fullScreenButton) collectionBehavior=\(behavior.rawValue) \(ok ? "ok" : "FAIL")")
        return ok
    }

    @MainActor private static func waitForSheet(on window: NSWindow, open: Bool) async -> Bool {
        for _ in 0..<50 where (window.attachedSheet != nil) != open {
            try? await Task.sleep(nanoseconds: 100_000_000)
        }
        try? await Task.sleep(nanoseconds: 500_000_000)
        return (window.attachedSheet != nil) == open
    }

    @MainActor private static func capture(to path: String) async -> Bool {
        guard let window = await settingsWindow() else { return false }
        MenuBarDockPolicy.showDockIcon()
        NSApp.activate(ignoringOtherApps: true)
        window.makeKeyAndOrderFront(nil)
        window.center()
        // Sample data loads at once; this covers layout, sidebar materials and glass settling.
        try? await Task.sleep(nanoseconds: 2_500_000_000)
        window.displayIfNeeded()
        if !CommandLine.arguments.contains("--settings-snapshot-method=cache"),
           screencapture(window.windowNumber, to: path) {
            log("method=screencapture"); return true
        }
        guard cache(window, to: path) else { log("capture failed"); return false }
        log("method=cache"); return true
    }

    @MainActor private static func screencapture(_ windowNumber: Int, to path: String) -> Bool {
        try? FileManager.default.removeItem(atPath: path)
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
        process.arguments = ["-x", "-o", "-l", String(windowNumber), path]
        guard (try? process.run()) != nil else { return false }
        process.waitUntilExit()
        return process.terminationStatus == 0 && FileManager.default.fileExists(atPath: path)
    }

    /// Draws the whole window frame, title bar included. Behind-window materials may come out flat.
    @MainActor private static func cache(_ window: NSWindow, to path: String) -> Bool {
        guard let view = window.contentView?.superview ?? window.contentView,
              let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { return false }
        view.cacheDisplay(in: view.bounds, to: rep)
        guard let png = rep.representation(using: .png, properties: [:]) else { return false }
        return (try? png.write(to: URL(fileURLWithPath: path))) != nil
    }

    private static func log(_ text: String) {
        FileHandle.standardError.write(Data("settings-snapshot: \(text)\n".utf8))
    }
}
#endif
