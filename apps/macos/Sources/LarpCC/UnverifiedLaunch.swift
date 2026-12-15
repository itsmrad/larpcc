import SwiftUI
import LarpModel

// D66/D67: signing in and launching before isolation is verified, behind one acknowledgement,
// and LarpCC's commands in the user's terminal, after asking once.

/// An action waiting for the one-time "isolation not verified yet" acknowledgement.
struct UnverifiedGateRequest: Identifiable {
    let id = UUID()
    let then: () -> Void
}

extension AppStore {
    /// Runs `action` now when the opt-in is on; otherwise asks first through `request`.
    func gated(_ request: Binding<UnverifiedGateRequest?>, _ action: @escaping () -> Void) {
        if unverifiedLaunch { action() } else { request.wrappedValue = UnverifiedGateRequest(then: action) }
    }
}

/// The one-time sheet. Continue turns the opt-in on, then runs the waiting action.
struct UnverifiedLaunchSheet: View {
    @ObservedObject var store: AppStore
    let onContinue: () -> Void
    @State private var error: String?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: SettingsSpacing.control) {
            Label {
                Text("Isolation not verified yet")
                    .font(SettingsTypography.title)
                    .accessibilityAddTraits(.isHeader)
            } icon: {
                Image(systemName: "exclamationmark.shield").symbolRenderingMode(.multicolor)
            }
            Text("LarpCC hasn't verified yet that this version keeps sign-ins separate from your normal login. "
                 + "If your normal login gets signed out, just sign in again.")
                .fixedSize(horizontal: false, vertical: true)
            Text("This applies to signing in, opening profiles in Terminal, their terminal commands and their desktop apps. "
                 + "It also turns on live usage: LarpCC asks each signed-in profile's official app for its 5-hour and weekly limits; "
                 + "the provider may restrict accounts that are checked this way. "
                 + DesktopIsolation.claudeLogsNote + " "
                 + "You're asked once; you can turn either off again later.")
                .font(SettingsTypography.supporting)
                .foregroundStyle(SettingsTypography.supportingInk)
                .fixedSize(horizontal: false, vertical: true)
            if let error { ErrorLabel(text: error) }
            HStack(spacing: SettingsSpacing.inline) {
                WorkingStatus(store: store, working: "Saving…", failed: error != nil)
                Spacer()
                if !store.mutating {
                    Button("Cancel", role: .cancel) { dismiss() }
                        .keyboardShortcut(.cancelAction)
                }
                Button("Continue") {
                    error = nil
                    store.acknowledgeUnverified { failure in
                        if let failure { error = failure; return }
                        dismiss()
                        // After the sheet closes, so the action can present its own UI.
                        Task { @MainActor in onContinue() }
                    }
                }
                .keyboardShortcut(.defaultAction)
                .disabled(store.busy || store.snapshot == nil)
            }
        }
        .padding(SettingsSpacing.page)
        .frame(width: 460)
        .interactiveDismissDisabled(store.mutating)
    }
}

extension View {
    /// Presents the one-time sheet for a waiting action.
    func unverifiedGate(_ request: Binding<UnverifiedGateRequest?>, store: AppStore) -> some View {
        sheet(item: request) { pending in
            UnverifiedLaunchSheet(store: store, onContinue: pending.then)
        }
    }

    /// "Add LarpCC commands to your terminal?", asked once after the first profile command.
    /// `active` keeps two windows from asking at the same time.
    func terminalSetupPrompt(store: AppStore, active: Bool) -> some View {
        modifier(TerminalSetupPrompt(store: store, active: active))
    }
}

private struct TerminalSetupPrompt: ViewModifier {
    @ObservedObject var store: AppStore
    let active: Bool

    func body(content: Content) -> some View {
        let name = store.terminalSetupOffer ?? ""
        content.alert("Add LarpCC commands to your terminal?", isPresented: Binding(
            get: { active && store.terminalSetupOffer != nil },
            set: { if !$0 { store.terminalSetupOffer = nil } }
        )) {
            Button("Add") { store.applyShellSetup(for: name) }
            Button("Not Now", role: .cancel) {
                store.message = "You can still run \(name) through LarpCC's Open in Terminal."
            }
        } message: {
            Text("LarpCC saves a backup of your zsh startup file (~/.zshrc, or .zshrc in the folder ZDOTDIR names), "
                 + "then adds one marked line so a new terminal window knows LarpCC's commands. "
                 + "Then typing \(name) opens the command-line tool in that profile.")
        }
        .alert("“\(store.shadowOffer?.name ?? "")” is already a command on this Mac", isPresented: Binding(
            get: { active && store.shadowOffer != nil },
            set: { if !$0 { store.shadowOffer = nil } }
        ), presenting: store.shadowOffer) { offer in
            Button("Use for This Profile") {
                store.shadowOffer = nil
                store.addTerminalCommand(offer.name, profileID: offer.profileID, shadow: true)
            }
            Button("Skip", role: .cancel) {}
        } message: { offer in
            Text("Use it for this profile anyway? In new terminal windows, \(offer.name) then opens this profile "
                 + "instead of the other command. You can change the name on the profile page.")
        }
    }
}

/// A checkbox that stays clearly visible on every background, light or dark. Unavailable rows
/// keep an empty, readable box.
struct VisibleCheckboxStyle: ToggleStyle {
    func makeBody(configuration: Configuration) -> some View {
        CheckboxBody(configuration: configuration)
    }

    private struct CheckboxBody: View {
        let configuration: ToggleStyleConfiguration
        @Environment(\.isEnabled) private var enabled

        var body: some View {
            Button { configuration.isOn.toggle() } label: {
                HStack(alignment: .firstTextBaseline, spacing: SettingsSpacing.inline) {
                    Image(systemName: configuration.isOn ? "checkmark.square.fill" : "square")
                        .font(.system(size: 16, weight: .regular))
                        .foregroundStyle(configuration.isOn && enabled ? Color.accentColor : SettingsTypography.supportingInk)
                        .accessibilityHidden(true)
                    configuration.label
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityAddTraits(.isToggle)
            .accessibilityValue(configuration.isOn ? "On" : "Off")
        }
    }
}

/// What isolation means for each desktop app, in plain words.
enum DesktopIsolation {
    /// Claude.app keeps a profile's data folder apart, but writes logs to ~/Library/Logs/Claude.
    static let claudeLogsNote = "Claude.app keeps each profile's data separate, but its log files are shared with your normal Claude.app."
}

