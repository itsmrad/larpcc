import SwiftUI
import LarpModel

/// An existing account: the provider's own default home, recorded by larp. LarpCC can rename it
/// or remove it from LarpCC; it never changes, moves or copies that folder.
struct ExternalProfilePage: View {
    @ObservedObject var store: AppStore
    let profile: ExternalProfile
    @State private var renaming = false
    @State private var confirmation: Confirmation?

    var body: some View {
        Form {
            Section {
                HStack(spacing: SettingsSpacing.control) {
                    ProviderTile(provider: profile.provider, size: 44)
                    VStack(alignment: .leading, spacing: SettingsSpacing.tight) {
                        Text(profile.name)
                            .font(SettingsTypography.title)
                            .accessibilityAddTraits(.isHeader)
                        Text("\(profile.provider.title) · Existing account (default home)")
                            .font(SettingsTypography.supporting)
                            .foregroundStyle(SettingsTypography.supportingInk)
                        Text("LarpCC never changes this folder.")
                            .font(SettingsTypography.supporting)
                            .foregroundStyle(SettingsTypography.supportingInk)
                    }
                    Spacer(minLength: SettingsSpacing.control)
                    Button("Rename…") { renaming = true }
                }
                .padding(.vertical, SettingsSpacing.tight)
                if profile.drifted {
                    Label {
                        Text(ExternalProfile.driftedText)
                            .font(SettingsTypography.supporting)
                            .foregroundStyle(SettingsTypography.supportingInk)
                            .fixedSize(horizontal: false, vertical: true)
                    } icon: {
                        Image(systemName: "exclamationmark.triangle.fill").symbolRenderingMode(.multicolor)
                    }
                }
            }

            Section("Remove from LarpCC") {
                LabeledContent {
                    Button("Remove…") {
                        confirmation = Confirmation(title: "Remove “\(profile.name)” from LarpCC?",
                            message: "LarpCC stops listing this account. The \(profile.provider.title) folder and everything in it stay exactly as they are.",
                            button: "Remove from LarpCC", action: .forget(profileID: profile.id))
                    }
                } label: {
                    Text("Remove from LarpCC")
                    Text("Keeps the account's folder untouched. You can add it again from setup.")
                        .foregroundStyle(SettingsTypography.supportingInk)
                }
            }
        }
        .themedFormStyle()
        .sheet(isPresented: $renaming) { RenameProfileSheet(store: store, id: profile.id, name: profile.name) }
        .confirming($confirmation, store: store)
    }
}
