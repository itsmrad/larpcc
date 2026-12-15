import SwiftUI
import AppKit
import UniformTypeIdentifiers
import LarpModel

// MARK: - Shared sheet chrome

/// Form sheet with a title, inline error and Cancel / confirm buttons.
/// The confirm action runs one larp command; the sheet closes only on success.
/// While it runs, the sheet shows what is happening and offers Stop instead of Cancel.
struct EditSheet<Content: View>: View {
    let title: String
    let confirm: String
    let canConfirm: Bool
    @Binding var error: String?
    var working = "Saving…"
    let onConfirm: () -> Void
    @ViewBuilder let content: Content
    @Environment(\.appStore) private var store

    var body: some View {
        VStack(spacing: 0) {
            Form {
                content
                if let error {
                    Section {
                        ErrorLabel(text: error)
                    }
                }
            }
            .formStyle(.grouped)
            .scrollContentBackground(.hidden)
            Group {
                if let store {
                    SheetButtons(store: store, confirm: confirm, canConfirm: canConfirm, working: working,
                                 failed: error != nil, onConfirm: onConfirm)
                } else {
                    SheetButtons.Plain(confirm: confirm, canConfirm: canConfirm, onConfirm: onConfirm)
                }
            }
            .padding(.horizontal, 20)
            .padding(.bottom, 16)
        }
        .frame(width: 460)
        .navigationTitle(title)
    }
}

/// A failure shown inside a sheet, in fixed text.
struct ErrorLabel: View {
    let text: String
    var body: some View {
        Label {
            Text(text)
        } icon: {
            Image(systemName: "exclamationmark.triangle.fill").symbolRenderingMode(.multicolor)
        }
    }
}

/// The bottom row of a sheet: progress and Stop while its change runs, Copy Diagnostics after
/// a failure, and Cancel / confirm otherwise.
struct SheetButtons: View {
    @ObservedObject var store: AppStore
    let confirm: String
    let canConfirm: Bool
    let working: String
    let failed: Bool
    let onConfirm: () -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        HStack(spacing: SettingsSpacing.inline) {
            WorkingStatus(store: store, working: working, failed: failed)
            Spacer()
            if !store.mutating {
                Button("Cancel", role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
            }
            Button(confirm, action: onConfirm)
                .keyboardShortcut(.defaultAction)
                .disabled(!canConfirm || store.busy)
        }
    }

    /// Without a store (previews and tests): the plain Cancel / confirm row.
    struct Plain: View {
        let confirm: String
        let canConfirm: Bool
        let onConfirm: () -> Void
        @Environment(\.dismiss) private var dismiss
        var body: some View {
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button(confirm, action: onConfirm)
                    .keyboardShortcut(.defaultAction)
                    .disabled(!canConfirm)
            }
        }
    }
}

/// While a change runs: a spinner, what LarpCC is doing, and Stop (after a warning, since the
/// change may be half done). After a failure: Copy Diagnostics. Otherwise nothing.
struct WorkingStatus: View {
    @ObservedObject var store: AppStore
    let working: String
    let failed: Bool
    @State private var confirmingStop = false

    var body: some View {
        if store.mutating {
            HStack(spacing: SettingsSpacing.inline) {
                if let fraction = store.installProgress?.fraction {
                    ProgressView(value: fraction).frame(width: 80)
                        .accessibilityLabel("Download progress")
                        .accessibilityValue("\(Int(fraction * 100)) percent")
                } else {
                    ProgressView().controlSize(.small).accessibilityHidden(true)
                }
                Text(store.installProgress?.text ?? store.activity ?? working)
                    .font(SettingsTypography.supporting)
                    .foregroundStyle(SettingsTypography.supportingInk)
                    .lineLimit(2)
                Button("Stop") { confirmingStop = true }
                    .keyboardShortcut(.cancelAction)
                    .accessibilityHint("Stops the change that is running")
            }
            .accessibilityElement(children: .contain)
            .confirmationDialog("Stop this change?", isPresented: $confirmingStop, titleVisibility: .visible) {
                Button("Stop", role: .destructive) {
                    store.cancel()
                    store.startRefresh()
                }
                Button("Keep Waiting", role: .cancel) {}
            } message: {
                Text("It may already be partly done. LarpCC checks the current state right after stopping.")
            }
        } else if failed, store.diagnostics != nil {
            Button("Copy Diagnostics") { store.copyDiagnostics() }
                .help("Copy fixed details about what failed, to share when asking for help")
        }
    }
}

private struct AppStoreKey: EnvironmentKey {
    static let defaultValue: AppStore? = nil
}

extension EnvironmentValues {
    /// The app's store, so shared sheet chrome can show progress, Stop and diagnostics.
    var appStore: AppStore? {
        get { self[AppStoreKey.self] }
        set { self[AppStoreKey.self] = newValue }
    }
}

/// Runs an action from a sheet: closes it on success, shows the error inline otherwise.
@MainActor
func submit(_ store: AppStore, _ action: LarpAction, error: Binding<String?>, dismiss: DismissAction) {
    error.wrappedValue = nil
    store.perform(action) { failure in
        if let failure { error.wrappedValue = failure } else { dismiss() }
    }
}

/// Asks for one local path; returns nil if cancelled.
@MainActor
func choosePath(title: String, folder: Bool = false, application: Bool = false) -> String? {
    let panel = NSOpenPanel()
    panel.title = title
    panel.canChooseDirectories = folder
    panel.canChooseFiles = !folder
    panel.allowsMultipleSelection = false
    if application { panel.allowedContentTypes = [.application] }
    return panel.runModal() == .OK ? panel.url?.path : nil
}

func trimmed(_ value: String) -> String { value.trimmingCharacters(in: .whitespacesAndNewlines) }

// MARK: - Confirmation

/// A destructive confirmation with explicit wording; the action runs once per confirmation.
struct Confirmation: Identifiable {
    let id = UUID()
    let title: String
    let message: String
    let button: String
    let action: LarpAction
}

extension View {
    func confirming(_ item: Binding<Confirmation?>, store: AppStore) -> some View {
        confirmationDialog(item.wrappedValue?.title ?? "", isPresented: Binding(
            get: { item.wrappedValue != nil }, set: { if !$0 { item.wrappedValue = nil } }
        ), titleVisibility: .visible, presenting: item.wrappedValue) { confirmation in
            Button(confirmation.button, role: .destructive) { store.perform(confirmation.action) }
                .disabled(store.busy)
            Button("Cancel", role: .cancel) {}
        } message: { confirmation in
            Text(confirmation.message)
        }
    }
}

/// Which binding sheet to show: a provider's desktop app or its command-line tool.
struct BindTarget: Identifiable {
    let provider: Provider
    let kind: BindSheet.Kind
    var id: String { "\(provider.rawValue)-\(kind)" }
}

extension View {
    func bindSheet(_ target: Binding<BindTarget?>, store: AppStore) -> some View {
        sheet(item: target) { ChooseInstallSheet(store: store, provider: $0.provider, kind: $0.kind) }
    }
}
