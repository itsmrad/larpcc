import SwiftUI
import LarpModel

@main
struct LarpCCApp: App {
    @StateObject private var store = AppStore.launch()
    @AppStorage(MenuBarPreferences.shownKey) private var menuBarShown = true
    @NSApplicationDelegateAdaptor(MenuBarAppDelegate.self) private var menuBarDelegate
    init() {
        if CommandLine.arguments.contains("--validate-contract-resource") {
            do { try ProcessLarpClient.validateBundledContract(); exit(0) }
            catch { exit(1) }
        }
        if CommandLine.arguments.contains("--check-larp") { exit(LarpSelfCheck.run()) }
        #if DEBUG
        MenuBarSnapshot.runIfRequested()
        SettingsSnapshot.runIfRequested()
        #endif
    }
    @ViewBuilder
    private var settingsContent: some View {
        #if DEBUG
        if let step = OnboardingStep.snapshotValue, store.isFixture {
            OnboardingView(store: store, step: step)
                .task { await store.refresh() }
                .onAppear { (AppearanceMode.launchOverride ?? .system).apply() }
        } else {
            SettingsView(store: store)
        }
        #else
        SettingsView(store: store)
        #endif
    }

    var body: some Scene {
        Window("LarpCC", id: "settings") {
            settingsContent
                .environment(\.appStore, store)
                .themed()
                .onAppear { fitWindowOnScreen() }
                .background { UsageWindowVisibility(store: store, usageView: .settings) }
                .settingsWindowBehavior()
        }
        .defaultSize(width: 900, height: 680)
        // Only a minimum comes from the content, so height and diagonal drags work as well as width.
        .windowResizability(.contentMinSize)
        .defaultPosition(.center)
        .windowToolbarStyle(.unified)
        .commands {
            CommandGroup(replacing: .appSettings) {
                OpenSettingsWindow()
            }
            CommandGroup(replacing: .newItem) {
                NewProfileCommand(store: store)
            }
        }
        MenuBarExtra(isInserted: MenuBarDockPolicy.insertion($menuBarShown)) {
            MenuBarPanel(store: store)
                .background { UsageWindowVisibility(store: store, usageView: .menuBar) }
                .themed()
        } label: {
            MenuBarLabel(store: store)
                .themed()
        }
        .menuBarExtraStyle(.window)
    }
}

/// Makes the Settings window a settings window rather than a document window: it never goes
/// full screen (the green button zooms instead), as with the system's own Settings windows,
/// and it stays freely resizable above its minimum. Tiling window managers treat a window that
/// can't go full screen as a floating panel, so they don't tile it and snap its height back.
/// SwiftUI owns the window's collection behavior and rewrites it whenever the content's minimum
/// size updates, so it has to be told through its own modifier; setting the NSWindow directly
/// only lasts until then. macOS 14 has no such modifier and gets the direct setting.
private extension View {
    @ViewBuilder func settingsWindowBehavior() -> some View {
        if #available(macOS 15, *) {
            windowFullScreenBehavior(.disabled)
        } else {
            background { SettingsWindowBehavior() }
        }
    }
}

/// The macOS 14 fallback: sets the behavior when the content joins the window.
private struct SettingsWindowBehavior: NSViewRepresentable {
    final class Probe: NSView {
        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            guard let window else { return }
            window.collectionBehavior.remove([.fullScreenPrimary, .fullScreenAuxiliary])
            window.collectionBehavior.insert(.fullScreenNone)
        }
    }

    func makeNSView(context: Context) -> Probe { Probe(frame: .zero) }
    func updateNSView(_ view: Probe, context: Context) {}
}

/// Keeps the window fully on the screen it opens on, in case a restored or default frame lands
/// partly off-screen or is taller than the screen (e.g. a frame saved before a display change).
/// It runs only when the Settings content appears (opening the window), never during or after
/// a resize.
@MainActor private func fitWindowOnScreen() {
    DispatchQueue.main.async {
        for window in NSApp.windows where window.isVisible && window.styleMask.contains(.titled) {
            guard let visible = (window.screen ?? NSScreen.main)?.visibleFrame,
                  !visible.contains(window.frame) else { continue }
            var frame = window.frame
            frame.size.width = min(frame.width, visible.width)
            frame.size.height = min(frame.height, visible.height)
            frame.origin.x = visible.midX - frame.width / 2
            frame.origin.y = visible.midY - frame.height / 2
            window.setFrame(frame, display: true)
        }
    }
}

private struct OpenSettingsWindow: View {
    @Environment(\.openWindow) private var openWindow
    var body: some View {
        Button("Settings…") { openWindow(id: "settings") }
            .keyboardShortcut(",", modifiers: .command)
    }
}

private struct NewProfileCommand: View {
    @ObservedObject var store: AppStore
    @Environment(\.openWindow) private var openWindow
    var body: some View {
        Button("New Profile…") {
            openWindow(id: "settings")
            NSApp.activate(ignoringOtherApps: true)
            store.sheet = .addProfile
        }
        .keyboardShortcut("n", modifiers: .command)
        .disabled(store.snapshot == nil || store.busy)
    }
}

/// App-wide sheets, opened from the menu bar, toolbar or sidebar.
enum AppSheet: String, Identifiable {
    case addProfile, addServer, addSkill, importServers, importSkills, onboarding
    var id: String { rawValue }
}

@MainActor
final class AppStore: ObservableObject {
    @Published var sheet: AppSheet?
    private static let setupOfferedKey = "setupOffered"

    /// Offers setup once, the first time the built-in larp has loaded local metadata.
    func offerSetup() {
        #if DEBUG
        guard !CommandLine.arguments.contains(where: { $0.hasPrefix("--settings-snapshot=") }) else { return }
        #endif
        guard !isFixture, snapshot != nil, sheet == nil,
              !UserDefaults.standard.bool(forKey: Self.setupOfferedKey) else { return }
        UserDefaults.standard.set(true, forKey: Self.setupOfferedKey)
        sheet = .onboarding
    }

    func detectProviders(revision: String?) async throws -> ProviderDetection {
        guard let snapshot, snapshot.revision == revision else { throw ClientError.staleSelection }
        let token = generation
        do {
            let detection = try await client.detectProviders(revision: revision)
            guard generation == token else { throw ClientError.conflict }
            return detection
        } catch {
            let failure = await client.lastFailure()
                ?? LarpFailure(command: "cc provider detect", status: nil, code: nil, error: LarpFailure.errorClass(error))
            diagnostics = Self.diagnosticsText(failure, larpVersion: larpVersion)
            throw error
        }
    }
    /// Reads larp's import scan for skills or MCP servers. Read only.
    func importScan(_ kind: CatalogKind, revision: String?) async throws -> ImportScan {
        try await read(kind == .skill ? "cc skills import scan" : "cc mcp import scan", revision: revision) {
            try await $0.importScan(kind, revision: revision)
        }
    }

    /// The copies LarpCC keeps for a provider. Read only; nothing is downloaded.
    func managedVersions(_ provider: Provider, revision: String?) async throws -> ManagedVersions {
        try await read("cc provider install versions", revision: revision) {
            try await $0.managedVersions(provider, revision: revision)
        }
    }

    /// A profile's sign-in state. Read only; runs only when its page opens or the app is focused.
    func signInInfo(profileID: String, revision: String?) async throws -> SignInInfo {
        try await read("cc status account", revision: revision) {
            try await $0.signInInfo(profileID: profileID, revision: revision)
        }
    }

    // MARK: Unverified launch (D66/D67)

    /// The user's opt-in to signing in and launching before isolation is verified.
    var unverifiedLaunch: Bool { snapshot?.unverifiedLaunch == true || unverifiedThisSession }
    /// Set once `settings unverified-launch on` succeeds, until larp reports the setting itself.
    @Published private var unverifiedThisSession = false

    /// Continue on the one-time sheet: turns the opt-in on, then reports the outcome.
    /// Continue on the one-time sheet (D73): unlocks sign-in and launching, then live usage
    /// (consent and mode). A failure turning on live usage doesn't undo the unlock.
    func acknowledgeUnverified(completion: @escaping (String?) -> Void) {
        // One sequence: nothing automatic starts between the unlock and live usage.
        inSequence { done in
            perform(.setUnverifiedLaunch(true)) { [weak self] failure in
                guard let self, failure == nil else { completion(failure); done(); return }
                self.unverifiedThisSession = true
                self.whenIdle { [weak self] in
                    guard let self else { completion(nil); done(); return }
                    self.turnOnLiveUsage { liveFailure in
                        // The unlock stands either way; a live failure is said, not hidden.
                        if let liveFailure {
                            self.message = "Sign-in is unlocked, but live usage couldn't be turned on. \(liveFailure)"
                        }
                        completion(nil)
                        done()
                    }
                }
            }
        }
    }

    /// Live usage is on in LarpCC (consent given here and the source set to Live).
    var liveUsageOn: Bool { UsagePreferences.source == .live }

    /// Live consent and mode in larp, then the app's own setting, then a first live read.
    /// A failure goes to `completion`, or to the message bar when there is none.
    func turnOnLiveUsage(completion: ((String?) -> Void)? = nil) {
        enableLiveUsage { [weak self] failure in
            guard let self else { return }
            if failure == nil {
                if !self.isFixture {
                    UserDefaults.standard.set(true, forKey: UsagePreferences.consentKey)
                    UserDefaults.standard.set(UsageSource.live.rawValue, forKey: UsagePreferences.sourceKey)
                }
                self.objectWillChange.send()
                self.lastLiveRead = nil
                self.scheduleLiveRefresh()
                Task { @MainActor [weak self] in self?.refreshLiveUsageIfDue() }
            }
            if let completion { completion(failure) }
            else if let failure { self.message = "Live usage couldn't be turned on. \(failure)" }
        }
    }

    /// When the last live read started; reads on page open and window focus are throttled.
    private var lastLiveRead: Date?
    private static let liveReadSpacing: TimeInterval = 60

    /// Live usage for every signed-in profile, at most once a minute unless `force` (after a
    /// sign-in). Local usage already follows every refresh.
    func refreshLiveUsageIfDue(force: Bool = false) {
        guard liveUsageOn, !usageLoading, snapshot != nil else { return }
        if !force, let last = lastLiveRead, Date().timeIntervalSince(last) < Self.liveReadSpacing { return }
        lastLiveRead = Date()
        refreshUsage()
    }

    /// The command line for a profile's terminal command, for "Copy Command". Nil in sample mode.
    func terminalCommandLine(_ command: TerminalCommand, profile: Profile) -> String? {
        guard !isFixture, let larp = selectedPath, let arguments = try? command.arguments(profile: profile.name) else { return nil }
        return TerminalScript.commandLine(larp: larp, arguments: arguments)
    }

    func copyTerminalCommand(_ command: TerminalCommand, profile: Profile) {
        guard let line = terminalCommandLine(command, profile: profile) else { return }
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(line, forType: .string)
        message = "Copied. Paste it into a terminal window to run it."
    }

    /// Opens Terminal.app running one larp command for a profile, through a private 0700
    /// `.command` file in this app's own temporary folder. The file deletes itself when it runs.
    func openInTerminal(_ command: TerminalCommand, profile: Profile) {
        guard !isFixture, let larp = selectedPath else {
            message = "Terminal commands aren't available with sample data."; return
        }
        do {
            let arguments = try command.arguments(profile: profile.name)
            let folder = FileManager.default.temporaryDirectory.appendingPathComponent("LarpCC-Terminal", isDirectory: true)
            let script = try TerminalScript.write(larp: larp, arguments: arguments, in: folder)
            guard let terminal = NSWorkspace.shared.urlForApplication(withBundleIdentifier: "com.apple.Terminal") else {
                try? FileManager.default.removeItem(at: script)
                message = "LarpCC couldn't find Terminal. Use Copy Command and paste it into your terminal app."
                return
            }
            let configuration = NSWorkspace.OpenConfiguration()
            configuration.activates = true
            NSWorkspace.shared.open([script], withApplicationAt: terminal, configuration: configuration) { _, error in
                guard error != nil else { return }
                Task { @MainActor [weak self] in
                    try? FileManager.default.removeItem(at: script)
                    self?.message = "LarpCC couldn't open Terminal. Use Copy Command and paste it into your terminal app."
                }
            }
        } catch {
            message = "LarpCC couldn't prepare the Terminal command. Use Copy Command instead."
        }
    }

    /// Open … app: turns the profile's desktop surface on when needed, then opens the app with
    /// the profile's own data folder (D68). There is no separate toggle to find first.
    func openDesktop(_ profile: Profile) {
        guard profile.desktopEnabled else {
            inSequence { done in
                perform(.setSurface(profileID: profile.id, surface: .desktop, enabled: true)) { [weak self] failure in
                    guard let self else { done(); return }
                    if let failure {
                        self.message = "\(profile.provider.desktopApp) couldn't be turned on for this profile. \(failure)"
                        done(); return
                    }
                    self.whenIdle { [weak self] in
                        // No completion: the result (or failure) goes to the message bar.
                        self?.perform(.open(profileID: profile.id, surface: .desktop))
                        done()
                    }
                }
            }
            return
        }
        perform(.open(profileID: profile.id, surface: .desktop))
    }

    /// Picking Live: the stage 11 consent (`settings usage live on --acknowledge-risk`), then
    /// `settings usage mode live`. The caller then refreshes usage.
    /// `completion` gets nil on success or the failure text.
    func enableLiveUsage(completion: @escaping (String?) -> Void) {
        inSequence { done in
            perform(.enableLiveUsage) { [weak self] failure in
                guard let self, failure == nil else { completion(failure); done(); return }
                self.whenIdle { [weak self] in
                    guard let self else { completion(nil); done(); return }
                    self.perform(.setUsageMode(.live)) { completion($0); done() }
                }
            }
        }
    }

    // MARK: Terminal commands for new profiles (D67)

    private static let terminalSetupOfferedKey = "terminalSetupOffered"
    /// The profile name to show in "Add LarpCC commands to your terminal?", asked once.
    @Published var terminalSetupOffer: String?

    /// After a profile is created: give it a terminal command with its own name (never the
    /// desktop app), then ask once whether to add LarpCC's commands to the terminal.
    /// `done` ends the caller's sequence (see `inSequence`) once the command is added or skipped.
    func profileCreated(_ name: String, done: @escaping () -> Void = {}) {
        // After the create finishes: the store runs one change at a time.
        Task { @MainActor [weak self] in
            guard let self, let id = self.snapshot?.profiles.first(where: { $0.name == name })?.id,
                  LarpNames.isValidAlias(name),
                  self.snapshot?.profiles.contains(where: { $0.aliases.contains(name) }) != true else { done(); return }
            self.addTerminalCommand(name, profileID: id, finished: done)
        }
    }

    /// A same-name command that already exists on this Mac, waiting for the user's choice.
    struct ShadowOffer: Identifiable { let name: String; let profileID: String; var id: String { name } }
    @Published var shadowOffer: ShadowOffer?

    /// Adds a terminal command for a profile (never the desktop app). An existing command with
    /// that name is shadowed only after asking.
    func addTerminalCommand(_ name: String, profileID: String, shadow: Bool = false, finished: @escaping () -> Void = {}) {
        perform(.addAlias(name: name, profileID: profileID, shadow: shadow)) { [weak self] failure in
            defer { finished() }
            guard let self else { return }
            if failure != nil, !shadow, self.lastError == .blocked(command: "alias.add") {
                self.message = nil
                self.shadowOffer = ShadowOffer(name: name, profileID: profileID)
                return
            }
            if let failure {
                self.message = "The terminal command “\(name)” couldn't be added. \(failure)"
                return
            }
            self.announceCommand(name, profileID: profileID)
        }
    }

    /// After a command is added: ask once about the terminal setup, otherwise say how to use it.
    private func announceCommand(_ name: String, profileID: String) {
        // Sample data never changes the user's shell or records the one-time question.
        if !isFixture, !UserDefaults.standard.bool(forKey: Self.terminalSetupOfferedKey) {
            UserDefaults.standard.set(true, forKey: Self.terminalSetupOfferedKey)
            terminalSetupOffer = name
        } else {
            let tool = snapshot?.profiles.first { $0.id == profileID }?.provider.toolName ?? "the command-line tool"
            message = "In a new terminal window, type \(name) to open \(tool) in this profile."
        }
    }

    /// The profile page's "Terminal command" field: replaces the profile's command, or removes
    /// it when the field is empty.
    func setTerminalCommand(_ name: String, for profile: Profile) {
        let new = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let old = profile.terminalCommand
        guard new != old ?? "" else { return }
        // Saved once LarpCC is free; a background read never drops what the user typed.
        guard !busy, !inMultiStepChange else {
            whenIdle(outsideSequences: true) { [weak self] in
                guard let self, let current = self.snapshot?.profiles.first(where: { $0.id == profile.id }) else { return }
                self.setTerminalCommand(name, for: current)
            }
            return
        }
        guard new.isEmpty || LarpNames.isValidAlias(new) else {
            message = "Use a lowercase name: letters, digits, - or _, up to 32 characters (not claude or codex)."
            return
        }
        guard let old else { inSequence { done in addTerminalCommand(new, profileID: profile.id, finished: done) }; return }
        replaceTerminalCommand(old, with: new, profileID: profile.id)
    }

    // MARK: Multi-step changes

    /// Open sequences: a change made of several steps (remove then add, rename then rename its
    /// command) holds automatic work until its last step is done.
    private var sequenceDepth = 0
    var inMultiStepChange: Bool { sequenceDepth > 0 }

    /// Runs `body`, which calls `done` exactly once when its last step has finished. Until then
    /// no automatic repair starts between its steps.
    func inSequence(_ body: (_ done: @escaping () -> Void) -> Void) {
        sequenceDepth += 1
        var finished = false
        body { [weak self] in
            guard !finished else { return }
            finished = true
            self?.endSequence()
        }
    }

    private func endSequence() {
        sequenceDepth = max(0, sequenceDepth - 1)
        // Queued repairs run once nothing else is in flight.
        if sequenceDepth == 0 { Task { @MainActor [weak self] in self?.runNextRepair() } }
    }

    private enum ReplaceOutcome {
        case replaced, unchanged
        case removeFailed(String)
        case addFailed(String, needsShadow: Bool)
    }

    private func hasCommand(_ name: String) -> Bool {
        snapshot?.profiles.contains { $0.aliases.contains(name) } == true
    }

    /// Runs `action` once the store is idle with a snapshot. After a Stop the snapshot is gone
    /// until LarpCC reads the registry again, so that read is started if nobody else does.
    /// `outsideSequences` also waits for every open sequence to end (for a new user change).
    private func whenIdle(outsideSequences: Bool = false, _ action: @escaping () -> Void) {
        Task { @MainActor [weak self] in
            for attempt in 0..<300 {
                guard let self else { return }
                if !self.busy, self.snapshot != nil, !outsideSequences || !self.inMultiStepChange { action(); return }
                if attempt == 5, !self.busy, self.snapshot == nil { self.startRefresh() }
                try? await Task.sleep(nanoseconds: 100_000_000)
            }
            action() // Gave up waiting: the action reports its own failure.
        }
    }

    /// Removes `old`, then adds `new` (empty: remove only), as one sequence. A Stop never leaves
    /// a command removed: when the remove's outcome is unknown, LarpCC waits until it has read
    /// the registry again and adds the command if `old` is gone.
    private func runReplace(_ old: String, with new: String, profileID: String, quiet: Bool,
                            outcome: @escaping (ReplaceOutcome) -> Void) {
        // A desktop alias stays a desktop alias.
        let desktop = snapshot?.profiles.first { $0.id == profileID }?.desktopAliases.contains(old) == true
        inSequence { done in
            let finish: (ReplaceOutcome) -> Void = { result in outcome(result); done() }
            perform(.removeAlias(name: old), quiet: quiet) { [weak self] failure in
                guard let self else { finish(.unchanged); return }
                let unknown = failure != nil && self.lastError == .outcomeUnknown
                if let failure, !unknown { finish(.removeFailed(failure)); return }
                if new.isEmpty, !unknown { finish(.replaced); return }
                self.whenIdle { [weak self] in
                    guard let self else { finish(.unchanged); return }
                    // A remove that didn't happen leaves everything as it was.
                    if unknown, self.hasCommand(old) { finish(.unchanged); return }
                    if new.isEmpty { finish(.replaced); return }
                    self.perform(.addAlias(name: new, profileID: profileID, desktop: desktop), quiet: quiet) { [weak self] failure in
                        guard let self, let failure else { finish(.replaced); return }
                        if self.lastError == .outcomeUnknown {
                            self.whenIdle { [weak self] in
                                finish(self?.hasCommand(new) == true ? .replaced : .addFailed(failure, needsShadow: false))
                            }
                            return
                        }
                        finish(.addFailed(failure, needsShadow: self.lastError == .blocked(command: "alias.add")))
                    }
                }
            }
        }
    }

    /// The user's own change: remove `old`, add `new`, and say what happened. A command that
    /// ends up removed but not added back gets a row to set it up again.
    private func replaceTerminalCommand(_ old: String, with new: String, profileID: String,
                                        finished: @escaping () -> Void = {}) {
        runReplace(old, with: new, profileID: profileID, quiet: false) { [weak self] result in
            defer { finished() }
            guard let self else { return }
            switch result {
            case .replaced:
                if new.isEmpty { self.message = "Terminal command “\(old)” removed." }
                else { self.announceCommand(new, profileID: profileID) }
            case .unchanged:
                break
            case let .removeFailed(failure):
                self.message = "The terminal command “\(old)” couldn't be changed. \(failure)"
            case let .addFailed(failure, needsShadow):
                if needsShadow {
                    self.message = nil
                    self.shadowOffer = ShadowOffer(name: new, profileID: profileID)
                } else {
                    self.commandsToRestore[new] = (profileID, false)
                    self.message = "The terminal command “\(new)” couldn't be added. \(failure)"
                }
            }
        }
    }

    /// A fix button for a profile issue: sets the same command up again with this LarpCC.
    func repair(_ issue: ProfileIssue, for profile: Profile) {
        guard let name = issue.command, !busy, !inMultiStepChange else { return }
        replaceTerminalCommand(name, with: name, profileID: profile.id)
    }

    /// Renames a profile and its same-name terminal command as one sequence.
    func renameProfile(_ profileID: String, from old: String, to new: String, completion: @escaping (String?) -> Void) {
        inSequence { done in
            perform(.renameProfile(profileID: profileID, newName: new)) { [weak self] failure in
                completion(failure)
                guard let self, failure == nil else { done(); return }
                self.profileRenamed(from: old, to: new, profileID: profileID, done: done)
            }
        }
    }

    /// After a profile rename: a command named after the old profile follows the new name.
    func profileRenamed(from old: String, to new: String, profileID: String, done: @escaping () -> Void = {}) {
        Task { @MainActor [weak self] in
            guard let self, let profile = self.snapshot?.profiles.first(where: { $0.id == profileID }),
                  profile.aliases.contains(old), LarpNames.isValidAlias(new),
                  self.snapshot?.profiles.contains(where: { $0.aliases.contains(new) }) != true else { done(); return }
            self.replaceTerminalCommand(old, with: new, profileID: profileID, finished: done)
        }
    }

    /// "Add" on the terminal prompt: one marked PATH block in ~/.zshrc, after a backup.
    func applyShellSetup(for name: String) {
        terminalSetupOffer = nil
        perform(.shellSetup) { [weak self] failure in
            guard let self else { return }
            guard failure != nil else {
                // larp's result names the file it used (it follows ZDOTDIR).
                self.message = (self.message.map { $0 + " " } ?? "") + "Open a new terminal window, then type \(name)."
                return
            }
            switch self.lastError {
            case .refused(code: "unsafe_path")?:
                self.message = "LarpCC can't safely change ~/.zshrc: it's a link or belongs to another user. Nothing was changed."
            case .conflict?, .blocked?:
                self.message = "~/.zshrc already has a different LarpCC block. Remove the lines between “# >>> larpcc >>>” and “# <<< larpcc <<<”, then try again."
            case .unsupportedCommand?:
                self.message = "This version of LarpCC can't change your terminal settings yet."
            default:
                self.message = "LarpCC couldn't update your terminal settings. \(failure ?? "")"
            }
        }
    }

    /// Runs one read against the current snapshot and records fixed diagnostics if it fails.
    private func read<T>(_ command: String, revision: String?,
                         _ body: (any LarpClient) async throws -> T) async throws -> T {
        guard let snapshot, snapshot.revision == revision else { throw ClientError.staleSelection }
        let token = generation
        do {
            let value = try await body(client)
            guard generation == token else { throw ClientError.conflict }
            return value
        } catch {
            let recorded = await client.lastFailure()
            let failure = recorded?.command == command ? recorded!
                : LarpFailure(command: command, status: nil, code: nil, error: LarpFailure.errorClass(error))
            diagnostics = Self.diagnosticsText(failure, larpVersion: larpVersion)
            throw error
        }
    }

    @Published var snapshot: Snapshot?
    @Published var busy = false
    /// Customized badge initials and colours by profile ID (D72).
    @Published private(set) var badgeOverrides: [String: [String: String]] = ProfileBadges.load()

    /// Saves a profile's own initials or colour; nil or empty goes back to the default.
    func setBadge(profileID: String, initials: String? = nil, color: BadgeColor? = nil) {
        var entry = badgeOverrides[profileID] ?? [:]
        if let initials { entry["initials"] = ProfileInitials.clean(initials) }
        if let color { entry["color"] = color.rawValue }
        badgeOverrides[profileID] = entry.isEmpty ? nil : entry
        if !isFixture { ProfileBadges.save(badgeOverrides) }
    }
    /// What the running change is doing, in plain words, for progress rows.
    @Published private(set) var activity: String?
    /// The latest install progress event while a fresh copy downloads.
    @Published private(set) var installProgress: InstallProgress?
    @Published var message: String?
    /// A profile the menu bar asked Settings to show.
    @Published var requestedProfileID: String?
    @Published private(set) var isFixture = false
    @Published private(set) var selectedPath: String?
    /// Why the larp built into LarpCC can't be used; the only fix is reinstalling the app.
    @Published private(set) var larpProblem: String?
    /// The version of the larp built into LarpCC, once it passed its checks.
    @Published private(set) var larpVersion: String?
    /// Why local metadata didn't load, in fixed text per error class; nil after a good read.
    @Published private(set) var loadError: String?
    /// Fixed text for "Copy Diagnostics" after a failure.
    @Published private(set) var diagnostics: String?
    /// Usage limits keyed by profile ID, from the last usage read.
    @Published private(set) var usage: [String: UsageReport] = [:]
    @Published private(set) var usageError: String?
    @Published private(set) var usageLoading = false
    private var usageTask: Task<Void, Never>?
    private var usageIsScheduled = false
    private var liveRefresh: Task<Void, Never>?
    enum UsageView { case settings, menuBar }
    private var visibleUsageViews: Set<UsageView> = []
    private var client: any LarpClient
    private var operation: Task<Void, Never>?
    private var generation = 0
    /// Loads the built-in larp: its client, path and version. Tests replace it.
    typealias EmbeddedLoader = @Sendable () async throws -> (client: any LarpClient, path: String, version: String)
    private let loadEmbedded: EmbeddedLoader
    /// True while the store should use the built-in larp; Refresh retries it until it is selected.
    private var usesEmbeddedLarp = false
    /// `sampleData` marks a test client as sample data (no shell or defaults changes).
    init(client: any LarpClient, loadEmbedded: @escaping EmbeddedLoader = { try await AppStore.loadBundledLarp() },
         sampleData: Bool? = nil) {
        self.client = client
        self.loadEmbedded = loadEmbedded
        #if DEBUG
        isFixture = sampleData ?? (client is FixtureLarpClient)
        #endif
    }

    /// Release builds always start with the larp built into the app. Debug builds start with
    /// sample data unless launched with `--embedded-larp`.
    static func launch() -> AppStore {
        #if DEBUG
        if !CommandLine.arguments.contains("--embedded-larp") {
            let store = AppStore(client: FixtureLarpClient())
            SettingsSnapshot.store = store
            // `--settings-notice=<text>` shows a message bar, e.g. to check a long one in the resize check.
            if let notice = CommandLine.arguments.first(where: { $0.hasPrefix("--settings-notice=") }) {
                store.message = String(notice.dropFirst("--settings-notice=".count))
            }
            return store
        }
        #endif
        let store = AppStore(client: UnavailableLarpClient())
        store.useEmbeddedLarp()
        return store
    }

    /// `Contents/Helpers/larp` in this app, after its file checks and version handshake.
    nonisolated static func loadBundledLarp() async throws -> (client: any LarpClient, path: String, version: String) {
        guard let expected = Bundle.main.object(forInfoDictionaryKey: "LarpCCLarpVersion") as? String else {
            throw ClientError.embeddedLarpInvalid
        }
        let selected = try SelectedLarp.embedded(in: Bundle.main.bundleURL)
        let client = ProcessLarpClient(selected: selected)
        try await client.verifyVersion(expected)
        return (client, selected.path, expected)
    }

    /// Selects the built-in larp without asking. Only failed file checks or a version mismatch
    /// say to reinstall; a timeout or a cancelled check can be retried with Refresh.
    func useEmbeddedLarp() {
        guard !busy else { return }
        usesEmbeddedLarp = true
        larpProblem = nil
        let token = generation
        busy = true
        let load = loadEmbedded
        operation = Task {
            do {
                let loaded = try await Task.detached { try await load() }.value
                guard generation == token, !Task.isCancelled else { return }
                client = loaded.client
                isFixture = false
                // Selected from here on: a failed first read is retried by an ordinary Refresh.
                selectedPath = loaded.path
                larpVersion = loaded.version
                busy = false
                await refresh(admitting: loaded.path)
            } catch {
                guard generation == token else { return }
                busy = false
                larpProblem = (error as? ClientError)?.errorDescription
                    ?? "LarpCC couldn't start its built-in larp. Try again."
                diagnostics = Self.diagnosticsText(LarpFailure(command: "built-in larp check", status: nil, code: nil,
                                                           error: LarpFailure.errorClass(error)),
                                               larpVersion: nil)
            }
        }
    }

    #if DEBUG
    /// Developer override (debug builds, `--developer-larp`): use another trusted larp build.
    func chooseExecutable() {
        let panel = NSOpenPanel()
        panel.title = "Choose a larp executable"
        panel.message = "Only choose a trusted Larp build. This executable can change managed profile folders."
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        guard panel.runModal() == .OK, let url = panel.url else { return }
        cancel()
        isFixture = false
        usesEmbeddedLarp = false
        snapshot = nil
        selectedPath = nil
        larpVersion = nil
        larpProblem = nil
        let token = generation
        busy = true
        operation = Task {
            do {
                let selected = try await Task.detached { try SelectedLarp(url: url) }.value
                guard generation == token, !Task.isCancelled else { return }
                client = ProcessLarpClient(selected: selected)
                busy = false
                await refresh(admitting: url.path)
            } catch {
                if generation == token { busy = false; message = ClientError.invalidExecutable.errorDescription }
            }
        }
    }
    #endif
    /// Reads usage for every profile from the current source.
    func refreshUsage() {
        refreshUsage(scheduledInterval: nil)
    }

    private func refreshUsage(scheduledInterval: Int?) {
        guard isFixture || selectedPath != nil else { return }
        let source = UsagePreferences.source
        usageTask?.cancel()
        usageLoading = true
        usageIsScheduled = scheduledInterval != nil
        usageTask = Task {
            guard !Task.isCancelled else { return }
            defer {
                if !Task.isCancelled { clearUsageRefresh() }
            }
            if let scheduledInterval, !canRefreshLive(every: scheduledInterval) { return }
            do {
                #if DEBUG
                // Exercise the LIVE report layout using synthetic data only.
                let read = isFixture ? UsageSource.live : source
                #else
                let read = source
                #endif
                // A live read waits on each profile's official client: give up after 75 s
                // (stage 11 allows 60 s per read) so the card never spins forever.
                let client = client
                let value = try await Self.withTimeout(seconds: read == .live ? 75 : 30) {
                    try await client.usage(source: read)
                }
                guard !Task.isCancelled else { return }
                usage = value; usageError = nil
            } catch {
                guard !Task.isCancelled else { return }
                usage = [:]
                usageError = (error as? ClientError) == .timedOut ? "Reading usage took too long. Try again in a moment."
                    : (error as? ClientError)?.errorDescription ?? "Usage is unavailable."
            }
        }
    }

    /// Runs `body`, or throws `timedOut` after `seconds` (and cancels it).
    nonisolated static func withTimeout<T: Sendable>(seconds: Double,
                                                    _ body: @escaping @Sendable () async throws -> T) async throws -> T {
        try await withThrowingTaskGroup(of: T.self) { group in
            group.addTask { try await body() }
            group.addTask {
                try await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000))
                throw ClientError.timedOut
            }
            guard let first = try await group.next() else { throw ClientError.timedOut }
            group.cancelAll()
            return first
        }
    }

    private func clearUsageRefresh() {
        usageTask = nil
        usageIsScheduled = false
        usageLoading = false
    }

    func setUsageView(_ view: UsageView, visible: Bool) {
        let wasVisible = !visibleUsageViews.isEmpty
        if visible { visibleUsageViews.insert(view) } else { visibleUsageViews.remove(view) }
        let isVisible = !visibleUsageViews.isEmpty
        if wasVisible != isVisible { scheduleLiveRefresh() }
    }

    /// Restarts the opt-in interval while at least one usage view is visible.
    func scheduleLiveRefresh() {
        liveRefresh?.cancel(); liveRefresh = nil
        if usageIsScheduled {
            usageTask?.cancel()
            clearUsageRefresh()
        }
        let minutes = UsagePreferences.intervalMinutes
        guard canRefreshLive(every: minutes) else { return }
        liveRefresh = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: UInt64(minutes) * 60_000_000_000)
                guard !Task.isCancelled, let self, self.canRefreshLive(every: minutes) else { return }
                self.refreshUsage(scheduledInterval: minutes)
            }
        }
    }

    private func canRefreshLive(every minutes: Int) -> Bool {
        !visibleUsageViews.isEmpty && (isFixture || selectedPath != nil)
            && UsagePreferences.source == .live && minutes > 0 && UsagePreferences.intervalMinutes == minutes
    }

    #if DEBUG
    func useFixture() {
        cancel()
        isFixture = true; usesEmbeddedLarp = false; selectedPath = nil; snapshot = nil; larpVersion = nil; larpProblem = nil
        client = FixtureLarpClient()
        scheduleLiveRefresh()
        operation = Task { await refresh() }
    }
    #endif
    /// How the last change failed, for flows that react to a specific refusal; nil after a success.
    private(set) var lastError: ClientError?
    /// True while a change (not a read) is running; Cancel then warns before stopping it.
    @Published private(set) var mutating = false

    /// The running change's completion, so Stop can tell the sheet that started it. It fires
    /// exactly once, whichever comes first: the change's own end or Stop.
    private final class PendingCompletion {
        private var body: ((String?) -> Void)?
        /// The change itself succeeded (only its follow-up read may still be running).
        var succeeded = false
        init(_ body: ((String?) -> Void)?) { self.body = body }
        func fire(_ failure: String?) {
            let call = body
            body = nil
            call?(failure)
        }
    }
    private var pendingCompletion: PendingCompletion?

    func cancel() {
        let stopped = pendingCompletion
        pendingCompletion = nil
        let wasMutating = mutating
        // A change that already succeeded (Stop during its follow-up read) is reported as done.
        let changeDone = stopped?.succeeded == true
        generation += 1
        operation?.cancel(); operation = nil
        busy = false
        snapshot = nil
        liveRefresh?.cancel(); liveRefresh = nil
        usageTask?.cancel(); clearUsageRefresh()
        usage = [:]; usageError = nil
        message = mutating ? ClientError.outcomeUnknown.errorDescription : "Cancelled. Refresh before choosing another action."
        mutating = false
        activity = nil
        installProgress = nil
        lastError = wasMutating && !changeDone ? .outcomeUnknown : nil
        // The sheet (or sequence) that started the change gets its outcome exactly once.
        if changeDone {
            stopped?.fire(nil)
        } else {
            stopped?.fire(wasMutating ? ClientError.outcomeUnknown.errorDescription : "Cancelled. Nothing was changed.")
        }
    }
    /// Refresh retries the built-in larp's checks when they failed (e.g. a slow first launch).
    /// `rescan` (an explicit Refresh or Retry) also scans for installations again.
    func startRefresh(rescan: Bool = false) {
        if usesEmbeddedLarp, selectedPath == nil { useEmbeddedLarp(); return }
        let client = client
        operation = Task {
            if rescan { await client.rescanOnNextSnapshot() }
            await refresh()
        }
    }
    func refresh(admitting path: String? = nil) async {
        guard !busy, isFixture || selectedPath != nil || path != nil else { return }
        busy = true
        generation += 1
        let token = generation
        defer { if generation == token { busy = false } }
        do {
            let value = try await client.snapshot()
            guard generation == token, !Task.isCancelled else { return }
            snapshot = value
            loadError = nil; diagnostics = nil
            offerSetup()
            if let path { selectedPath = path }
            // Start the opt-in interval after the first successful read, even after a failed one.
            if path != nil || liveRefresh == nil { scheduleLiveRefresh() }
            // Local usage is data already on this Mac, so it follows every refresh.
            // Live usage is only read on request or on the user's chosen interval.
            if UsagePreferences.source == .local { refreshUsage() }
            scheduleDeferredDetection()
            scheduleAutoRepair()
        } catch {
            guard generation == token else { return }
            snapshot = nil
            let text = (error as? ClientError)?.errorDescription ?? "Could not refresh local metadata."
            message = text
            loadError = text
            let failure = await client.lastFailure()
                ?? LarpFailure(command: "snapshot", status: nil, code: nil, error: LarpFailure.errorClass(error))
            diagnostics = Self.diagnosticsText(failure, larpVersion: larpVersion)
        }
    }

    // MARK: Automatic command repair

    /// Commands already repaired (or tried) this launch, as "profileID/name".
    private var autoRepairTried: Set<String> = []
    private var repairQueue: [(profileID: String, name: String)] = []
    /// Outdated commands whose automatic repair failed; their rows show with a fix button.
    @Published private(set) var autoRepairFailed: Set<String> = []
    /// Commands the repair removed but couldn't add back: name → (profile, needs the user's OK
    /// to shadow another command with that name).
    @Published private(set) var commandsToRestore: [String: (profileID: String, needsShadow: Bool)] = [:]

    /// A command that only became `incompatible` because LarpCC itself was updated (its launcher
    /// records the larp it was copied from) is set up again silently, once per launch. Only a
    /// failure, or a name that would need the user's OK to shadow another command, shows a row.
    private func scheduleAutoRepair() {
        guard let snapshot else { return }
        for profile in snapshot.profiles where !profile.recoverable {
            for case let .commandOutdated(name) in profile.issues {
                let key = "\(profile.id)/\(name)"
                guard !autoRepairTried.contains(key) else { continue }
                autoRepairTried.insert(key)
                repairQueue.append((profile.id, name))
            }
        }
        guard !repairQueue.isEmpty else { return }
        // After the change or read that found it; `runNextRepair` waits for an idle store.
        Task { @MainActor [weak self] in self?.runNextRepair() }
    }

    /// One repair at a time, each its own sequence, and only while nothing else is in flight
    /// (no change running and no multi-step change between its steps). The next one starts when
    /// this sequence ends.
    private func runNextRepair() {
        guard !busy, !inMultiStepChange, snapshot != nil, let next = repairQueue.first else { return }
        repairQueue.removeFirst()
        let key = "\(next.profileID)/\(next.name)"
        // Quiet, and its own sequence; the next repair starts when this one ends.
        runReplace(next.name, with: next.name, profileID: next.profileID, quiet: true) { [weak self] result in
            guard let self else { return }
            switch result {
            case .unchanged:
                // Nothing changed, so the command is still outdated: show its row.
                self.autoRepairFailed.insert(key)
            case .replaced:
                // Set up again but still reported outdated: show its row rather than loop.
                let profile = self.snapshot?.profiles.first { $0.id == next.profileID }
                if profile?.issues.contains(.commandOutdated(next.name)) == true { self.autoRepairFailed.insert(key) }
            case .removeFailed: self.autoRepairFailed.insert(key)
            case let .addFailed(_, needsShadow):
                // Never shadow without asking: the profile page offers the usual question.
                self.commandsToRestore[next.name] = (next.profileID, needsShadow)
            }
        }
    }

    /// The restore row's button: asks before shadowing, or tries again.
    func restoreCommand(_ name: String) {
        guard let entry = commandsToRestore[name] else { return }
        commandsToRestore[name] = nil
        if entry.needsShadow {
            shadowOffer = ShadowOffer(name: name, profileID: entry.profileID)
        } else {
            addTerminalCommand(name, profileID: entry.profileID)
        }
    }

    private var detectionTask: Task<Void, Never>?

    /// The installation scan runs after a snapshot is on screen, never inside it: it probes every
    /// copy it finds and can take a while. When it changes the existing accounts, one more quick
    /// read shows them.
    private func scheduleDeferredDetection() {
        guard let process = client as? ProcessLarpClient else { return }
        detectionTask?.cancel()
        detectionTask = Task { [weak self] in
            let changed = await process.runPendingDetection()
            guard changed, !Task.isCancelled, let self, !self.busy else { return }
            await self.refresh()
        }
    }

    /// Fixed diagnostics for "Copy Diagnostics": versions and how the last larp call failed.
    /// No raw output, OS error text or paths.
    nonisolated static func diagnosticsText(_ failure: LarpFailure, larpVersion: String?) -> String {
        let app = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "unknown"
        let os = ProcessInfo.processInfo.operatingSystemVersion
        return [
            "LarpCC \(app)", "larp \(larpVersion ?? "unknown")",
            "macOS \(os.majorVersion).\(os.minorVersion).\(os.patchVersion)",
            "command: \(failure.command)", "exit status: \(failure.status.map(String.init) ?? "none")",
            "error code: \(failure.code ?? "none")", "error: \(failure.error)",
        ].joined(separator: "\n")
    }

    /// The "Copy Diagnostics" action, or nil when there is nothing to copy.
    var copyDiagnosticsAction: (() -> Void)? {
        guard diagnostics != nil else { return nil }
        let action: () -> Void = { [weak self] in self?.copyDiagnostics() }
        return action
    }

    func copyDiagnostics() {
        guard let diagnostics else { return }
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(diagnostics, forType: .string)
    }
    /// Runs one user intent. `completion` gets nil on success or the safe error text;
    /// when given, the caller shows the error inline instead of the message bar.
    /// After a failure the snapshot is refreshed, but the action is never replayed.
    /// `quiet` changes (background repairs) never set the message bar; the completion gets the outcome.
    func perform(_ action: LarpAction, quiet: Bool = false, completion: ((String?) -> Void)? = nil) {
        guard !busy, snapshot != nil else {
            // This refusal isn't a larp error; don't let an older one be read as its cause.
            lastError = nil
            completion?("Refresh before trying again.")
            return
        }
        busy = true
        mutating = true
        activity = action.activityText
        generation += 1
        let token = generation
        let pending = PendingCompletion(completion)
        pendingCompletion = pending
        operation = Task {
            defer {
                if generation == token { busy = false; mutating = false; activity = nil; installProgress = nil; pendingCompletion = nil }
            }
            let result: String
            do {
                result = try await client.perform(action, progress: { [weak self] event in
                    // Re-capture weakly: the outer weak `self` is a var, which a Task shouldn't capture.
                    Task { @MainActor [weak self] in
                        guard let self, self.generation == token, self.mutating else { return }
                        self.installProgress = event
                    }
                })
            } catch {
                guard generation == token else { return }
                lastError = error as? ClientError
                let text = (error as? ClientError)?.errorDescription ?? "The action could not be completed. Refresh and try again."
                // Every failed action can be copied as fixed diagnostics (command words only).
                let recorded = await client.lastFailure()
                let failure = recorded?.command == action.commandWords ? recorded!
                    : LarpFailure(command: action.commandWords, status: nil, code: nil, error: LarpFailure.errorClass(error))
                diagnostics = Self.diagnosticsText(failure, larpVersion: larpVersion)
                if completion != nil { pending.fire(text) } else if !quiet { message = text }
                mutating = false
                let value = try? await client.snapshot()
                if generation == token, !Task.isCancelled { snapshot = value; scheduleAutoRepair() }
                return
            }
            pending.succeeded = true
            guard generation == token, !Task.isCancelled else { return }
            mutating = false
            diagnostics = nil
            lastError = nil
            // The change succeeded; a failed follow-up read is reported on its own.
            do {
                let value = try await client.snapshot()
                guard generation == token, !Task.isCancelled else { return }
                if !quiet { message = result }
                snapshot = value
                scheduleDeferredDetection()
                scheduleAutoRepair()
            } catch {
                guard generation == token else { return }
                snapshot = nil
                message = result + " Refresh failed — refresh to see the current state."
            }
            // Kept until the follow-up read ends, so a Stop during it still reports (once).
            pending.fire(nil)
        }
    }
}

/// Stands in until the built-in larp passes its checks; every request is unavailable.
private struct UnavailableLarpClient: LarpClient {
    func detectProviders(revision: String?) async throws -> ProviderDetection { throw ClientError.commandUnavailable }
    func snapshot() async throws -> Snapshot { throw ClientError.commandUnavailable }
    func perform(_ action: LarpAction) async throws -> String { throw ClientError.commandUnavailable }
    func usage(source: UsageSource) async throws -> [String: UsageReport] { throw ClientError.commandUnavailable }
    func rescanOnNextSnapshot() async {}
    func lastFailure() async -> LarpFailure? { nil }
}

/// `LarpCC --check-larp`: runs the built-in larp the way the app does (checks, version, local
/// metadata, discovery), prints fixed diagnostics and exits 0 when everything loads. Read only.
enum LarpSelfCheck {
    static func run() -> Int32 {
        let done = DispatchSemaphore(value: 0)
        let result = Box()
        Task.detached {
            result.set(await check())
            done.signal()
        }
        done.wait()
        let (status, text) = result.value
        print(text)
        return status
    }

    private static func check() async -> (Int32, String) {
        var version: String?
        var client: (any LarpClient)?
        do {
            let loaded = try await AppStore.loadBundledLarp()
            version = loaded.version; client = loaded.client
            let snapshot = try await loaded.client.snapshot()
            let detection = try await loaded.client.detectProviders(revision: snapshot.revision)
            return (0, "ok: larp \(loaded.version), \(snapshot.profiles.count) profiles, "
                + "\(detection.externalProfiles.count) existing accounts, \(detection.default_homes.count) default homes")
        } catch {
            let failure = await client?.lastFailure()
                ?? LarpFailure(command: "built-in larp check", status: nil, code: nil, error: LarpFailure.errorClass(error))
            return (1, "failed:\n" + AppStore.diagnosticsText(failure, larpVersion: version))
        }
    }

    private final class Box: @unchecked Sendable {
        private let lock = NSLock()
        private var stored: (Int32, String) = (1, "failed: no result")
        var value: (Int32, String) { lock.lock(); defer { lock.unlock() }; return stored }
        func set(_ value: (Int32, String)) { lock.lock(); stored = value; lock.unlock() }
    }
}

extension Provider {
    /// The command-line tool's name, e.g. "Claude Code".
    var toolName: String { self == .claude ? "Claude Code" : "Codex" }
}

extension LarpAction {
    /// What the app tells the user while this action runs.
    var activityText: String {
        switch self {
        case let .installProvider(provider, _):
            return "Downloading and checking \(provider.toolName)… This can take a few minutes."
        case let .bindProvider(provider, _, _): return "Connecting \(provider.toolName)…"
        case let .bindApp(provider, _, _, _): return "Connecting \(provider.desktopApp)…"
        case let .importItems(kind, ids):
            return "Importing \(ids.count) \(kind == .skill ? "skill" : "server")\(ids.count == 1 ? "" : "s")…"
        case .adopt: return "Adding your existing account…"
        case .delete: return "Deleting the profile…"
        case .addProfile: return "Creating the profile…"
        default: return "Saving…"
        }
    }
}
