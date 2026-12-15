import SwiftUI
import LarpModel

// MARK: - Desktop apps

struct DesktopAppsPage: View {
    @ObservedObject var store: AppStore
    let snapshot: Snapshot
    @State private var binding: BindTarget?
    @State private var gate: UnverifiedGateRequest?

    var body: some View {
        Form {
            Section {
                ForEach(Provider.allCases, id: \.self) { provider in
                    appRow(provider)
                }
            } header: {
                Text("Applications")
            } footer: {
                Text(DesktopAppBindingCopy.applicationsFooter(closed: claudeClosed))
                    .font(.footnote)
                    .foregroundStyle(SettingsTypography.supportingInk)
            }
            Section {
                if snapshot.profiles.isEmpty {
                    UnavailablePane(title: "No profiles yet", symbol: "person.crop.circle.badge.plus",
                                    message: "Create a profile to give its desktop app a separate data folder.")
                        .foregroundStyle(SettingsTypography.supportingInk, SettingsTypography.supportingInk)
                    Button("New Profile…") { store.sheet = .addProfile }
                }
                ForEach(snapshot.profiles) { profile in
                    profileRow(profile)
                }
            } header: {
                Text("Profiles")
            } footer: {
                Text(store.isFixture
                     ? "Sample data only. Switches change this preview; no apps will open."
                     : "Open requests go through larp, which checks the app before dispatch. Opening an app does not confirm sign-in or isolation.")
                    .font(.footnote)
                    .foregroundStyle(SettingsTypography.supportingInk)
            }
        }
        .themedFormStyle()
        .bindSheet($binding, store: store)
        .unverifiedGate($gate, store: store)
        .settingsAnimation(value: snapshot.profiles)
    }

    private func closed(_ provider: Provider) -> Bool {
        SetupBinding.desktopBindingClosed(provider: provider, isFixture: store.isFixture, unverified: store.unverifiedLaunch)
    }
    private var claudeClosed: Bool { closed(.claude) }

    private func appRow(_ provider: Provider) -> some View {
        let bindings = snapshot.profiles.filter { $0.provider == provider }.compactMap(\.desktopBinding)
        let binding = bindings.first { $0.state == .ok } ?? bindings.first
        return LabeledContent {
            Button("Choose…") {
                if closed(provider) {
                    store.gated($gate) { self.binding = BindTarget(provider: provider, kind: .app) }
                } else {
                    self.binding = BindTarget(provider: provider, kind: .app)
                }
            }
            .accessibilityLabel("Choose \(provider.desktopApp)")
            .disabledReason(store.busy ? "Wait for the current operation to finish." : nil)
        } label: {
            HStack(spacing: SettingsSpacing.control) {
                DesktopAppIcon(provider: provider)
                VStack(alignment: .leading, spacing: SettingsSpacing.tight) {
                    Text(provider.desktopApp)
                    HStack(spacing: SettingsSpacing.tight) {
                        StatusDot(color: binding?.stateColor ?? .secondary)
                        Text("\(binding?.stateTitle ?? "Binding unavailable") · Version: \(binding?.versionTitle ?? "Not detected")")
                            .foregroundStyle(binding?.state == .invalid ? SettingsTypography.warningInk : SettingsTypography.supportingInk)
                    }
                    .font(SettingsTypography.supporting)
                    if let path = binding?.displayPath {
                        Text(path)
                            .font(SettingsTypography.supporting)
                            .foregroundStyle(SettingsTypography.supportingInk)
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .help(path)
                    } else {
                        Text(DesktopAppBindingCopy.absentPathText(closed: closed(provider), state: binding?.state))
                            .font(SettingsTypography.supporting)
                            .foregroundStyle(SettingsTypography.supportingInk)
                    }
                    if !store.isFixture && !store.unverifiedLaunch {
                        Text("Opening asks once to confirm that isolation isn't verified yet.")
                            .font(SettingsTypography.supporting)
                            .foregroundStyle(SettingsTypography.supportingInk)
                    }
                }
            }
        }
    }

    private func profileRow(_ profile: Profile) -> some View {
        let reason = openDisabledReason(profile)
        return LabeledContent {
            HStack(spacing: SettingsSpacing.control) {
                if profile.desktopEnabled {
                    Button("Open") { store.gated($gate) { store.perform(.open(profileID: profile.id, surface: .desktop)) } }
                        .controlSize(.small)
                        .accessibilityLabel("Open \(profile.provider.desktopApp) for \(profile.name)")
                        .disabledReason(reason)
                }
                Toggle("Desktop app for \(profile.name)", isOn: Binding(
                    get: { profile.desktopEnabled },
                    set: { store.perform(.setSurface(profileID: profile.id, surface: .desktop, enabled: $0)) }
                ))
                .labelsHidden()
                .toggleStyle(.switch)
                .disabledReason(store.busy ? "Wait for the current operation to finish." :
                    (profile.recoverable ? "Finish deleting this profile from its profile page." : nil))
            }
        } label: {
            HStack(spacing: SettingsSpacing.control) {
                ProviderGlyph(provider: profile.provider).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: SettingsSpacing.tight) {
                    Text(profile.name)
                    Text("\(profile.provider.desktopApp) · \(profile.desktopEnabled ? "Separate data folder" : "Desktop app disabled")")
                        .font(SettingsTypography.supporting)
                        .foregroundStyle(SettingsTypography.supportingInk)
                    if profile.desktopEnabled, let reason {
                        Text(reason)
                            .font(SettingsTypography.supporting)
                            .foregroundStyle(SettingsTypography.supportingInk)
                    }
                }
            }
        }
    }

    private func openDisabledReason(_ profile: Profile) -> String? {
        if profile.recoverable { return "Finish deleting this profile from its profile page." }
        if !profile.desktopEnabled { return "Enable the desktop app for this profile first." }
        if store.isFixture { return "Sample data — no apps will open." }
        guard let binding = profile.desktopBinding else { return "Refresh to load app binding metadata." }
        if binding.state == .unbound { return "Choose the installed app before opening." }
        if binding.state == .invalid { return "The app needs attention. Choose it again." }
        if store.busy { return "Wait for the current operation to finish." }
        return nil
    }
}

/// Claude.app can be chosen once the user confirms that isolation isn't verified yet (D66b).
private enum DesktopAppBindingCopy {
    static let claudeClosedReason = "Choosing Claude.app asks once to confirm that isolation isn't verified yet."

    static func applicationsFooter(closed: Bool) -> String {
        let notes = "The app choice is shared by a provider's profiles; each profile opens it with its own data folder."
        return "App not installed? Install it, then choose it here. \(closed ? claudeClosedReason + " " : "")\(notes)"
    }

    static func absentPathText(closed: Bool, state: DesktopBinding.State?) -> String {
        if closed { return claudeClosedReason }
        return state == .invalid ? "Choose the installed app again." : "Choose the installed app."
    }
}
