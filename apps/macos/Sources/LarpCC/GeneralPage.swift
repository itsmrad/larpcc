import SwiftUI
import LarpModel

// MARK: - General

struct GeneralPage: View {
    @ObservedObject var store: AppStore
    @Binding var appearance: String
    @AppStorage(ThemeChoice.key) private var theme = ThemeChoice.automatic.rawValue
    @State private var binding: BindTarget?
    @State private var confirmation: Confirmation?
    @State private var gate: UnverifiedGateRequest?

    private var appearanceOverrideReason: String? {
        AppearanceMode.launchOverride == nil ? nil
            : "Quit and relaunch without --appearance to change this setting."
    }

    private var themeOverrideReason: String? {
        ThemePreference.launchOverride == nil ? nil
            : "Quit and relaunch without --theme to change this setting."
    }

    private var themeNote: String {
        if let themeOverrideReason { return themeOverrideReason }
        let native = Theme.native(osMajor: ThemePreference.osMajor).title
        return "Automatic matches this Mac (\(native)). Restyles the sidebar, forms and menu bar panel; "
            + "window frames, title bars and the menu bar follow macOS."
    }

    private var larpStatus: String {
        if store.isFixture { return "Sample data (debug build). Changes reset on restart." }
        if let problem = store.larpProblem { return problem }
        if let version = store.larpVersion { return "Built into LarpCC · version \(version)" }
        return store.selectedPath == nil ? "Checking the built-in larp…" : "Developer build of larp"
    }

    var body: some View {
        Form {
            Section("System") {
                Picker(selection: Binding(
                    get: { AppearanceMode.launchOverride?.rawValue ?? appearance },
                    set: { appearance = $0 }
                )) {
                    ForEach(AppearanceMode.allCases) { Text($0.title).tag($0.rawValue) }
                } label: {
                    Text("Appearance")
                    if let appearanceOverrideReason {
                        Text(appearanceOverrideReason)
                            .foregroundStyle(SettingsTypography.supportingInk)
                    }
                }
                .disabledReason(appearanceOverrideReason)
                Picker(selection: Binding(
                    get: { ThemePreference.launchOverride?.rawValue ?? ThemeChoice(stored: theme).rawValue },
                    set: { theme = $0 }
                )) {
                    ForEach(ThemeChoice.allCases, id: \.self) { choice in
                        let available = choice.isAvailable(osMajor: ThemePreference.osMajor)
                        Text(available ? choice.title : "\(choice.title) — Requires macOS 26")
                            .tag(choice.rawValue)
                            .selectionDisabled(!available)
                    }
                } label: {
                    Text("Theme")
                    Text(themeNote)
                        .foregroundStyle(SettingsTypography.supportingInk)
                }
                .disabledReason(themeOverrideReason)
            }

            UsageSettingsSection(store: store)
            MenuBarSettingsSection(store: store)

            Section("Command-line tool") {
                LabeledContent("Setup") {
                    Button("Run setup again") { store.sheet = .onboarding }
                }
                LabeledContent {
                    developerControls
                } label: {
                    Text("larp")
                    Text(larpStatus)
                        .foregroundStyle(store.larpProblem == nil ? SettingsTypography.supportingInk : SettingsTypography.warningInk)
                        .lineLimit(2)
                        .truncationMode(.middle)
                        .textSelection(.enabled)
                        .help(store.selectedPath ?? "")
                }
                LabeledContent {
                    Text(dataFolder)
                        .foregroundStyle(SettingsTypography.supportingInk)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .textSelection(.enabled)
                        .help(dataFolder)
                } label: {
                    Text("Data folder")
                    Text("Managed by larp. Read-only here.")
                        .foregroundStyle(SettingsTypography.supportingInk)
                }
            }

            // One row per provider and kind, each named for what it is, so no two rows share a label.
            Section {
                ForEach(Provider.allCases, id: \.self) { provider in
                    LabeledContent {
                        Button("Choose…") { binding = BindTarget(provider: provider, kind: .tool) }
                            .accessibilityLabel("Choose which \(provider.toolName) command-line copy to use")
                            .disabledReason(store.snapshot == nil ? "Wait for LarpCC to finish loading." : nil)
                    } label: {
                        Text("\(provider.toolName) (command line)")
                        Text(toolStatus(provider))
                            .foregroundStyle(SettingsTypography.supportingInk)
                    }
                }
            } header: {
                Text("Command-Line Tools")
            } footer: {
                Text("Used by every profile of that provider. Profiles keep their own sign-ins and data.")
                    .foregroundStyle(SettingsTypography.supportingInk)
            }

            Section {
                ForEach(Provider.allCases, id: \.self) { provider in
                    LabeledContent {
                        Button("Choose…") {
                            let choose = { binding = BindTarget(provider: provider, kind: .app) }
                            if SetupBinding.desktopBindingClosed(provider: provider, isFixture: store.isFixture,
                                                                 unverified: store.unverifiedLaunch) {
                                store.gated($gate, choose)
                            } else {
                                choose()
                            }
                        }
                        .accessibilityLabel("Choose \(provider.desktopApp), the \(provider.title) desktop app")
                        .disabledReason(store.snapshot == nil ? "Wait for LarpCC to finish loading." : nil)
                    } label: {
                        Text("\(provider.desktopApp) (desktop app)")
                        Text(appStatus(provider))
                            .foregroundStyle(SettingsTypography.supportingInk)
                            .lineLimit(2)
                            .truncationMode(.middle)
                    }
                }
            } header: {
                Text("Desktop Apps")
            } footer: {
                Text("Each profile opens the app with its own data folder.")
                    .foregroundStyle(SettingsTypography.supportingInk)
            }

            Section {
                LabeledContent {
                    Button("Migrate…") {
                        confirmation = Confirmation(title: "Migrate profile folders?",
                            message: "Larp moves profiles to its current folder layout. Sessions should be closed first.",
                            button: "Migrate", action: .migrate)
                    }
                    .disabledReason(store.snapshot == nil ? "Local metadata must load before you can migrate profiles." : nil)
                } label: {
                    Text("Folder layout")
                    Text("Moves older profiles to larp's current layout.")
                        .foregroundStyle(SettingsTypography.supportingInk)
                }
            } header: {
                Text("Maintenance")
            }
        }
        .themedFormStyle()
        .bindSheet($binding, store: store)
        .confirming($confirmation, store: store)
        .unverifiedGate($gate, store: store)
    }

    /// After a failed load: copy fixed diagnostics. Debug builds launched with `--developer-larp`
    /// can also switch to sample data or another larp.
    @ViewBuilder private var developerControls: some View {
        if store.diagnostics != nil, store.snapshot == nil {
            Button("Copy Diagnostics") { store.copyDiagnostics() }
        }
        #if DEBUG
        if CommandLine.arguments.contains("--developer-larp") {
            HStack(spacing: SettingsSpacing.inline) {
                Button("Use Sample Data") { store.useFixture() }
                Button("Choose…") { store.chooseExecutable() }
            }
        }
        #endif
    }

    private var dataFolder: String {
        if store.isFixture { return "None (sample data)" }
        guard let snapshot = store.snapshot else { return store.busy ? "Loading…" : "Not loaded yet" }
        // Derived from a profile's folder, so it appears with the first profile.
        return snapshot.dataFolder ?? "Shown once a profile exists"
    }

    /// While the first snapshot loads, nothing claims "not set up".
    private var loadingText: String? {
        guard store.snapshot == nil else { return nil }
        return store.busy ? "Loading…" : "Not loaded yet. Refresh to try again."
    }

    private func toolStatus(_ provider: Provider) -> String {
        if let loadingText { return loadingText }
        return store.snapshot?.boundProviders.contains(provider) == true
            ? "In use for \(provider.title) profiles. Pick another copy or a fresh one managed by LarpCC."
            : "Not set up yet. Pick an installed copy or let LarpCC download a fresh one."
    }

    private func appStatus(_ provider: Provider) -> String {
        if let loadingText { return loadingText }
        guard let app = store.snapshot?.desktopBindings[provider], app.state == .ok else { return "Not chosen yet." }
        return "App: \(app.displayPath ?? provider.desktopApp)"
    }
}
