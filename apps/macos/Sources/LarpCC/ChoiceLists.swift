import SwiftUI
import LarpModel

// Every "pick a file" step starts from what LarpCC found on this Mac, best choice first.
// The file browser stays as the advanced fallback ("Choose another…").

/// One choice in a list: title, badges, details and its action or the reason it's unavailable.
private struct ChoiceRow<Action: View>: View {
    let title: String
    var recommended = false
    var inUse = false
    let details: [String]
    var path: String?
    var unavailable: String?
    @ViewBuilder let action: Action

    /// Title, status, details, path and any reason, in reading order.
    private var spokenSummary: String {
        var parts = [title]
        if inUse { parts.append("in use") }
        if recommended { parts.append("recommended") }
        parts += details
        if let path { parts.append(path) }
        if let unavailable { parts.append(unavailable) }
        return parts.joined(separator: ", ")
    }

    var body: some View {
        HStack(alignment: .center, spacing: SettingsSpacing.control) {
            VStack(alignment: .leading, spacing: SettingsSpacing.tight) {
                HStack(spacing: SettingsSpacing.inline) {
                    Text(title).font(SettingsTypography.heading)
                    if recommended { Badge(text: "Recommended", ink: SettingsTypography.successInk) }
                    if inUse { Badge(text: "In use", ink: SettingsTypography.supportingInk) }
                }
                ForEach(details, id: \.self) { detail in
                    Text(detail)
                        .font(SettingsTypography.supporting)
                        .foregroundStyle(SettingsTypography.supportingInk)
                }
                if let path {
                    Text(path)
                        .font(SettingsTypography.caption)
                        .foregroundStyle(SettingsTypography.supportingInk)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .help(path)
                        .textSelection(.enabled)
                }
                if let unavailable {
                    Text(unavailable)
                        .font(SettingsTypography.supporting)
                        .foregroundStyle(SettingsTypography.warningInk)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            action
        }
        .padding(.vertical, SettingsSpacing.tight)
        // The row's button stays its own element; the row reads as title, status, version and path.
        .accessibilityElement(children: .contain)
        .accessibilityLabel(spokenSummary)
    }
}

/// A small capsule label such as "Recommended". Text keeps body contrast; only the outline tints.
private struct Badge: View {
    let text: String
    let ink: Color
    var body: some View {
        Text(text)
            .font(SettingsTypography.caption.weight(.semibold))
            .foregroundStyle(ink)
            .padding(.horizontal, 6)
            .padding(.vertical, 1)
            .overlay(Capsule().strokeBorder(ink.opacity(0.6), lineWidth: 1))
    }
}

/// The copies of a provider's command-line tool to choose from: detected installations,
/// a fresh copy LarpCC downloads and manages, and a file of the user's own choosing.
struct ToolChoices: View {
    @ObservedObject var store: AppStore
    let provider: Provider
    let scan: ProviderDetection
    /// LarpCC's own copies; nil when unknown.
    let managed: ManagedVersions?
    /// Why a fresh copy can't be offered (e.g. this larp has no installer); nil when it can.
    let managedUnavailable: String?
    @Binding var error: String?
    let onDone: () -> Void
    @State private var confirmingDownload = false
    /// The kept version the confirmation would reuse; nil for a new download.
    @State private var reuseVersion: String?

    private var choices: [InstallChoices.Tool] {
        InstallChoices.tools(scan, provider: provider, managedPaths: managed?.paths ?? [])
    }
    /// With nothing usable on this Mac, the fresh copy is the recommendation.
    private var freshRecommended: Bool { !choices.contains(where: \.usable) && managedUnavailable == nil }

    var body: some View {
        VStack(alignment: .leading, spacing: SettingsSpacing.inline) {
            if choices.isEmpty {
                Text("No \(provider.toolName) installation found on this Mac.")
                    .font(SettingsTypography.supporting)
                    .foregroundStyle(SettingsTypography.supportingInk)
            }
            ForEach(choices) { choice in
                ChoiceRow(title: choice.title, recommended: choice.recommended, inUse: choice.inUse,
                          details: [choice.detail], path: choice.path, unavailable: choice.unavailableReason) {
                    if choice.usable && !choice.inUse {
                        useButton(recommended: choice.recommended, label: "Use \(choice.title) for \(provider.toolName)") {
                            run(.bindProvider(provider: provider, path: choice.path, replace: true))
                        }
                    }
                }
                Divider()
            }
            freshRow
            HStack {
                Spacer()
                Button("Choose another file…") { chooseFile() }
                    .buttonStyle(.link)
                    .font(SettingsTypography.supporting)
                    .disabled(store.busy)
                    .help("Advanced: pick a \(provider.rawValue) program yourself")
            }
        }
        // Every install path asks first: even reusing a kept copy downloads it again if it changed.
        .confirmationDialog(reuseVersion.map { "Use \(provider.toolName) \($0)?" } ?? "Download \(provider.toolName)?",
                            isPresented: $confirmingDownload, titleVisibility: .visible) {
            Button(reuseVersion == nil ? "Download and Use" : "Use This Copy") {
                run(.installProvider(provider: provider, version: reuseVersion))
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(downloadConsentText)
        }
    }

    @ViewBuilder private var freshRow: some View {
        let bound = managed?.bound
        let installed = managed?.newestInstalled
        ChoiceRow(title: "Fresh copy managed by LarpCC", recommended: freshRecommended && bound == nil, inUse: bound != nil,
                  details: [freshDetail(bound: bound, installed: installed)], unavailable: managedUnavailable) {
            if managedUnavailable == nil && bound == nil {
                useButton(recommended: freshRecommended, label: "Use a fresh copy of \(provider.toolName) managed by LarpCC",
                          title: installed == nil ? "Download…" : "Use This…") {
                    reuseVersion = installed?.version
                    confirmingDownload = true
                }
            }
        }
    }

    private var downloadConsentText: String {
        let tail = "Your other installations and accounts aren't changed, and no sign-in details are sent."
        if let reuseVersion {
            return "LarpCC uses the copy of version \(reuseVersion) it already downloaded. If that copy has changed since, "
                + "LarpCC downloads version \(reuseVersion) again from the \(provider.toolName) publisher and checks it "
                + "against the published checksum. " + tail
        }
        return "LarpCC downloads the official \(provider.toolName) release from the \(provider.toolName) publisher, "
            + "checks it against the published checksum, and keeps it in LarpCC's own folder. " + tail
    }

    private func freshDetail(bound: ManagedVersions.Version?, installed: ManagedVersions.Version?) -> String {
        if let bound { return "Version \(bound.version) · " + (bound.qualified ? "Tested with LarpCC" : "Not tested with LarpCC yet") }
        if let installed { return "Version \(installed.version) is already downloaded. Nothing needs downloading." }
        return "LarpCC downloads the official release, checks it and keeps it separate. Nothing else on your Mac changes."
    }

    private func useButton(recommended: Bool, label: String, title: String = "Use This",
                           action: @escaping () -> Void) -> some View {
        Group {
            if recommended {
                Button(title, action: action).buttonStyle(.borderedProminent)
            } else {
                Button(title, action: action)
            }
        }
        .accessibilityLabel(label)
        .disabled(store.busy || store.snapshot == nil)
    }

    private func chooseFile() {
        guard let path = choosePath(title: "Choose the \(provider.toolName) program") else { return }
        guard MCPInput.isAbsolutePath(path) else { error = "Choose a program with a valid full path."; return }
        run(.bindProvider(provider: provider, path: path, replace: true))
    }

    private func run(_ action: LarpAction) {
        error = nil
        store.perform(action) { failure in
            if let failure { error = failure } else { onDone() }
        }
    }
}

/// The detected desktop apps for a provider, plus the file browser as the advanced fallback.
struct AppChoices: View {
    @ObservedObject var store: AppStore
    let provider: Provider
    let scan: ProviderDetection
    @Binding var error: String?
    let onDone: () -> Void

    @State private var gate: UnverifiedGateRequest?
    private var closed: Bool {
        SetupBinding.desktopBindingClosed(provider: provider, isFixture: store.isFixture, unverified: store.unverifiedLaunch)
    }
    private var current: DesktopBinding? { store.snapshot?.desktopBindings[provider] }

    var body: some View {
        let apps = InstallChoices.apps(scan, provider: provider)
        VStack(alignment: .leading, spacing: SettingsSpacing.inline) {
            if apps.isEmpty {
                Text("\(provider.desktopApp) isn't installed. Install it, then come back here.")
                    .font(SettingsTypography.supporting)
                    .foregroundStyle(SettingsTypography.supportingInk)
            }
            ForEach(apps) { app in
                let inUse = current?.state == .ok && current?.displayPath == app.path
                ChoiceRow(title: provider.desktopApp, recommended: app.recommended && !closed, inUse: inUse,
                          details: [app.detail], path: app.path,
                          unavailable: closed ? "Using \(provider.desktopApp) asks once to confirm that isolation isn't verified yet." : nil) {
                    if closed {
                        Button("Allow…") { store.gated($gate) {} }
                            .accessibilityLabel("Allow using \(provider.desktopApp) before isolation is verified")
                            .disabled(store.busy || store.snapshot == nil)
                    } else if !inUse {
                        Group {
                            if app.recommended {
                                Button("Use This") { run(app.path) }.buttonStyle(.borderedProminent)
                            } else {
                                Button("Use This") { run(app.path) }
                            }
                        }
                        .accessibilityLabel("Use \(provider.desktopApp) at \(app.path)")
                        .disabled(store.busy || store.snapshot == nil)
                    }
                }
                Divider()
            }
            if !closed {
                HStack {
                    Spacer()
                    Button("Choose another app…") {
                        guard let path = choosePath(title: "Choose \(provider.desktopApp)", application: true) else { return }
                        guard MCPInput.isAbsolutePath(path), path.hasSuffix(".app") else { error = "Choose an app."; return }
                        run(path)
                    }
                    .buttonStyle(.link)
                    .font(SettingsTypography.supporting)
                    .disabled(store.busy)
                    .help("Advanced: pick the app yourself")
                }
            }
        }
        .unverifiedGate($gate, store: store)
    }

    private func run(_ path: String) {
        error = nil
        store.perform(.bindApp(provider: provider, path: path, version: nil, replace: true)) { failure in
            if let failure { error = failure } else { onDone() }
        }
    }
}

/// The Settings sheet for choosing which copy of a provider's tool or desktop app LarpCC uses.
/// It scans in the background, shows the ranked list and closes once a choice is in use.
struct ChooseInstallSheet: View {
    @ObservedObject var store: AppStore
    let provider: Provider
    let kind: BindSheet.Kind
    @State private var scan: ProviderDetection?
    @State private var managed: ManagedVersions?
    @State private var managedUnavailable: String?
    @State private var loadError: String?
    @State private var error: String?
    @State private var attempt = 0
    @Environment(\.dismiss) private var dismiss

    private var title: String { kind == .app ? provider.desktopApp : provider.toolName }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: SettingsSpacing.tight) {
                Text(kind == .app ? "Choose \(provider.desktopApp)" : "Choose \(provider.toolName)")
                    .font(SettingsTypography.title)
                    .accessibilityAddTraits(.isHeader)
                Text(kind == .app
                     ? "Pick the app every \(provider.title) profile opens."
                     : "Pick the copy every \(provider.title) profile uses. LarpCC recommends the best one it found.")
                    .font(SettingsTypography.supporting)
                    .foregroundStyle(SettingsTypography.supportingInk)
            }
            .padding([.horizontal, .top], SettingsSpacing.page)
            .padding(.bottom, SettingsSpacing.control)

            Group {
                if let loadError {
                    UnavailablePane(title: "Couldn't look for installations", symbol: "magnifyingglass",
                                    message: loadError, retry: { attempt += 1 },
                                    copyDiagnostics: store.copyDiagnosticsAction)
                } else if let scan {
                    ScrollView {
                        VStack(alignment: .leading, spacing: SettingsSpacing.inline) {
                            if kind == .app {
                                AppChoices(store: store, provider: provider, scan: scan, error: $error) { dismiss() }
                            } else {
                                ToolChoices(store: store, provider: provider, scan: scan, managed: managed,
                                            managedUnavailable: managedUnavailable, error: $error) { dismiss() }
                            }
                            if let error { ErrorLabel(text: error).padding(.top, SettingsSpacing.inline) }
                        }
                        .padding(.horizontal, SettingsSpacing.page)
                    }
                } else {
                    LoadingPane(title: "Looking for \(title) on this Mac…")
                }
            }
            .frame(minHeight: 260)

            HStack(spacing: SettingsSpacing.inline) {
                WorkingStatus(store: store, working: "Working…", failed: error != nil)
                Spacer()
                if !store.mutating {
                    Button("Close") { dismiss() }
                        .keyboardShortcut(.cancelAction)
                }
            }
            .padding(SettingsSpacing.page)
        }
        .frame(width: 520)
        .frame(minHeight: 380)
        .interactiveDismissDisabled(store.mutating)
        // Scan again after every change, a failure or Stop, so the list never shows a stale state.
        .task(id: "\(attempt)-\(store.snapshot?.revision ?? "none")-\(store.busy)") { await load() }
    }

    private func load() async {
        // Runs again once a change (or its failure, or Stop) is over and the snapshot is back.
        guard !store.busy else { return }
        guard let snapshot = store.snapshot else {
            // Keep the last list on screen while LarpCC refreshes; its buttons wait for the snapshot.
            if scan == nil { loadError = store.loadError ?? "Refresh, then try again." }
            return
        }
        let revision = snapshot.revision
        loadError = nil
        // A newer load (a later revision) cancels this one; a cancelled load never writes state.
        do {
            let found = try await store.detectProviders(revision: revision)
            guard !Task.isCancelled else { return }
            if kind == .tool { await loadManaged(revision: revision) }
            guard !Task.isCancelled else { return }
            scan = found
        } catch {
            guard !Task.isCancelled else { return }
            loadError = (error as? ClientError)?.errorDescription ?? "LarpCC couldn't look for installations."
        }
    }

    private func loadManaged(revision: String?) async {
        do {
            let versions = try await store.managedVersions(provider, revision: revision)
            guard !Task.isCancelled else { return }
            managed = versions
            managedUnavailable = nil
        } catch ClientError.unsupportedCommand {
            guard !Task.isCancelled else { return }
            managedUnavailable = "This version of LarpCC can't download a fresh copy yet."
        } catch {
            guard !Task.isCancelled else { return }
            // Unknown: still offer the download; installing reports any problem itself.
            managed = nil
        }
    }
}
