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

            Section {
                ForEach(Provider.allCases, id: \.self) { provider in
                    LabeledContent {
                        Button("Choose…") { binding = BindTarget(provider: provider, kind: .tool) }
                            .accessibilityLabel("Choose which \(provider.toolName) to use")
                            .disabledReason(store.snapshot == nil ? "Local metadata must load before you can manage provider tools." : nil)
                    } label: {
                        Text(provider.toolName)
                        Text(store.snapshot?.boundProviders.contains(provider) == true
                             ? "In use for \(provider.title) profiles. Pick another copy or a fresh one managed by LarpCC."
                             : "Not set up yet. Pick an installed copy or let LarpCC download a fresh one.")
                            .foregroundStyle(SettingsTypography.supportingInk)
                    }
                }
                ForEach(Provider.allCases, id: \.self) { provider in
                    let app = store.snapshot?.desktopBindings[provider]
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
                        .accessibilityLabel("Choose \(provider.desktopApp)")
                        .disabledReason(store.snapshot == nil ? "Local metadata must load before you can choose apps." : nil)
                    } label: {
                        Text(provider.desktopApp)
                        Text(app?.state == .ok
                             ? "App: \(app?.displayPath ?? provider.desktopApp). Each profile opens it with its own data folder."
                             : "Not chosen yet. Each profile opens it with its own data folder.")
                            .foregroundStyle(SettingsTypography.supportingInk)
                            .lineLimit(2)
                            .truncationMode(.middle)
                    }
                }
            } header: {
                Text("Provider Tools")
            } footer: {
                Text("Used by every profile of that provider. Profiles keep their own sign-ins and data.")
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
        return store.snapshot?.dataFolder ?? "Not reported"
    }
}
