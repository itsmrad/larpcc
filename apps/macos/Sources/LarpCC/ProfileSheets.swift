import SwiftUI
import LarpModel

// MARK: - Profiles

private let nameRule = "Start with a lowercase letter. Use up to 32 lowercase letters, digits, hyphens or underscores. The names larp, claude and codex are reserved."

struct AddProfileSheet: View {
    @ObservedObject var store: AppStore
    var onAdded: (String) -> Void = { _ in }
    @State private var name = ""
    @State private var provider = Provider.claude
    @State private var error: String?
    @FocusState private var nameFocused: Bool
    @Environment(\.dismiss) private var dismiss

    private var taken: Bool {
        guard let snapshot = store.snapshot else { return false }
        return snapshot.profiles.contains { $0.name == trimmed(name) } || snapshot.externalProfiles.contains { $0.name == trimmed(name) }
    }
    private var valid: Bool { LarpNames.isValidProfile(trimmed(name)) && !taken }

    var body: some View {
        EditSheet(title: "New Profile", confirm: "Add Profile", canConfirm: valid && !store.busy, error: $error, onConfirm: add) {
            Section {
                TextField("Name", text: $name, prompt: Text("claude-work"))
                    .focused($nameFocused)
                Picker("Provider", selection: $provider) {
                    ForEach(Provider.allCases, id: \.self) { Text($0.title).tag($0) }
                }
                .pickerStyle(.segmented)
            } header: {
                Text("New Profile")
            } footer: {
                Text(taken ? "A profile with that name already exists." : nameRule)
                    .foregroundStyle(SettingsTypography.supportingInk)
            }
        }
        .defaultFocus($nameFocused, true)
    }

    private func add() {
        let new = trimmed(name)
        error = nil
        // One sequence: create the profile, then give it its terminal command.
        store.inSequence { done in
            store.perform(.addProfile(name: new, provider: provider)) { failure in
                if let failure { error = failure; done(); return }
                dismiss(); onAdded(new)
                store.profileCreated(new, done: done)
            }
        }
    }
}

struct RenameProfileSheet: View {
    @ObservedObject var store: AppStore
    let profile: (id: String, name: String)
    @State private var name: String
    @State private var error: String?
    @FocusState private var nameFocused: Bool
    @Environment(\.dismiss) private var dismiss

    init(store: AppStore, id: String, name: String) {
        self.store = store; self.profile = (id, name)
        _name = State(initialValue: name)
    }
    private var taken: Bool {
        guard let snapshot = store.snapshot else { return false }
        let new = trimmed(name)
        return snapshot.profiles.contains { $0.name == new && $0.id != profile.id }
            || snapshot.externalProfiles.contains { $0.name == new && $0.id != profile.id }
    }
    private var valid: Bool { LarpNames.isValidProfile(trimmed(name)) && !taken && trimmed(name) != profile.name }

    var body: some View {
        EditSheet(title: "Rename Profile", confirm: "Rename", canConfirm: valid && !store.busy, error: $error) {
            error = nil
            // One sequence: the rename, then its same-name terminal command follows.
            store.renameProfile(profile.id, from: profile.name, to: trimmed(name)) { failure in
                if let failure { error = failure } else { dismiss() }
            }
        } content: {
            Section {
                TextField("New name", text: $name)
                    .focused($nameFocused)
            } header: {
                Text("Rename “\(profile.name)”")
            } footer: {
                Text(taken ? "A profile with that name already exists." : "\(nameRule) A terminal command named after the profile is renamed too.")
                    .foregroundStyle(SettingsTypography.supportingInk)
            }
        }
        .defaultFocus($nameFocused, true)
    }
}

/// What a choose-install sheet sets: a provider's desktop app (`app bind`) or its
/// command-line tool (`provider bind` / `provider install`). See `ChooseInstallSheet`.
enum BindSheet {
    enum Kind { case app, tool }
}
