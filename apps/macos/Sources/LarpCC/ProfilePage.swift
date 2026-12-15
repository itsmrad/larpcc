import SwiftUI
import LarpModel

struct ProfilePage: View {
    @ObservedObject var store: AppStore
    let snapshot: Snapshot
    let profile: Profile
    @State private var confirmingDelete = false
    @State private var renaming = false
    @State private var binding: BindTarget?
    @State private var confirmation: Confirmation?
    @State private var gate: UnverifiedGateRequest?
    @State private var signIn: SignInState?
    /// Email and plan from the last check, never stored; the email stays hidden until clicked.
    @State private var account: SignInInfo?
    @State private var emailShown = false
    /// Why the last check failed (the read itself, not the official client's answer).
    @State private var signInError: String?
    @State private var checking = false
    /// A check was skipped (LarpCC was busy or the snapshot moved); it runs when LarpCC is idle.
    @State private var signInSkipped = false
    @State private var confirmingLogout = false
    /// The "Terminal command" field; starts as the profile's command (its first alias).
    @State private var commandName = ""
    @FocusState private var commandFocused: Bool
    @State private var initials = ""

    var body: some View {
        Form {
            Section {
                header
                if profile.recoverable {
                    LabeledContent {
                        Button("Finish Deleting…", role: .destructive) {
                            confirmation = Confirmation(title: "Finish deleting “\(profile.name)”?",
                                message: "Quit this profile’s command-line and desktop sessions first. Larp will resume the interrupted delete and remove the managed folder.",
                                button: "Finish Deleting", action: .recover(profileID: profile.id))
                        }
                        .foregroundStyle(SettingsTypography.criticalInk)
                    } label: {
                        RowLabel("Delete interrupted", subtitle: "Finish deleting to remove the profile’s managed folder.") {
                            Image(systemName: "exclamationmark.triangle.fill").symbolRenderingMode(.multicolor)
                        }
                    }
                } else if profile.needsAttention {
                    attentionRows
                }
                restoreRows
                launchActions
                signInRow
            }

            UsageSection(store: store, profile: profile)

            configurationSection

            catalogSection("MCP Servers", items: snapshot.servers, kind: .mcp,
                           empty: "Add a server in MCP Servers to enable it for this profile.")
            catalogSection("Skills", items: snapshot.skills, kind: .skill,
                           empty: "Add a skill in Skills to enable it for this profile.")

            Section("Remove Profile") {
                LabeledContent {
                    Button("Forget…") {
                        confirmation = Confirmation(title: "Forget “\(profile.name)”?",
                            message: store.isFixture
                                ? "This removes the sample profile and its assignments from memory."
                                : "Larp keeps the folder on disk and retires the profile ID. The folder can’t be reattached. Remove any command aliases and shared items before forgetting the profile.",
                            button: "Forget Profile", action: .forget(profileID: profile.id))
                    }
                } label: {
                    Text("Forget profile")
                    Text(store.isFixture ? "Removes this sample profile from memory."
                         : "Keeps the profile folder on disk.")
                        .foregroundStyle(SettingsTypography.supportingInk)
                }
                LabeledContent {
                    Button("Delete…", role: .destructive) { confirmingDelete = true }
                        .foregroundStyle(SettingsTypography.criticalInk)
                } label: {
                    Text("Delete profile")
                    Text(store.isFixture
                         ? "Removes this sample profile from memory."
                         : "Removes the managed profile folder and its aliases.")
                        .foregroundStyle(SettingsTypography.supportingInk)
                }
            }
        }
        .themedFormStyle()
        .sheet(isPresented: $renaming) { RenameProfileSheet(store: store, id: profile.id, name: profile.name) }
        .bindSheet($binding, store: store)
        .confirming($confirmation, store: store)
        .unverifiedGate($gate, store: store)
        .confirmationDialog("Log out of “\(profile.name)”?", isPresented: $confirmingLogout, titleVisibility: .visible) {
            Button("Log Out in Terminal") { store.openInTerminal(.logout, profile: profile) }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("LarpCC opens Terminal and runs the official sign-out for this profile only. Your other profiles stay signed in.")
        }
        // Sign-in state is read when the page opens, after a change, and when LarpCC comes back to the front.
        .task(id: "\(profile.id)-\(snapshot.revision ?? "")-\(store.unverifiedLaunch)") {
            await loadSignIn()
            store.refreshLiveUsageIfDue()
        }
        .onAppear {
            commandName = profile.terminalCommand ?? ""
            initials = store.badgeOverrides[profile.id]?["initials"] ?? ""
        }
        .onChange(of: profile.aliases) { _, _ in if !commandFocused { commandName = profile.terminalCommand ?? "" } }
        // After any change (or a failed one), the field shows the command larp really has.
        .onChange(of: store.busy) { _, busy in
            guard !busy else { return }
            if !commandFocused { commandName = profile.terminalCommand ?? "" }
            // A check skipped while LarpCC was busy runs now, so the row never stays "Checking…".
            if signIn == nil || signInSkipped { Task { await loadSignIn() } }
        }
        .onChange(of: commandFocused) { _, focused in
            // Leaving the field saves it, like Return.
            if !focused { store.setTerminalCommand(commandName, for: profile) }
        }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            // Back from Terminal (e.g. after Log In): check sign-in, then usage (throttled).
            Task {
                await loadSignIn()
                store.refreshLiveUsageIfDue()
            }
        }
        .confirmationDialog("Delete “\(profile.name)”?", isPresented: $confirmingDelete, titleVisibility: .visible) {
            Button(store.isFixture ? "Delete Sample Profile" : "Delete Profile Folder", role: .destructive) {
                store.perform(.delete(profileID: profile.id))
            }
            .disabled(store.busy)
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(store.isFixture
                 ? "This removes the sample profile and its sample assignments from memory. No folder or alias on disk is removed."
                 : "Quit this profile’s command-line and desktop sessions first. Larp permanently deletes the managed folder and its aliases. You may remain signed in, and Keychain items and remote grants may remain.")
        }
    }

    private var configurationSection: some View {
        Section("Configuration") {
            Toggle("Command line", isOn: surfaceBinding(.cli))
            LabeledContent {
                TextField("Terminal command", text: $commandName, prompt: Text("No command"))
                    .labelsHidden()
                    .textFieldStyle(.roundedBorder)
                    .font(SettingsTypography.body.monospaced())
                    .frame(width: 180)
                    .focused($commandFocused)
                    .onSubmit { store.setTerminalCommand(commandName, for: profile) }
                    // Background work never disables the field, so typing is never interrupted.
                    .disabled(profile.recoverable)
            } label: {
                Text("Terminal command")
                Text(profile.terminalCommand.map {
                        "Type \($0) in a terminal to open \(profile.provider.toolName) in this profile. Change it here and press Return."
                     } ?? "No command yet. Type a name and press Return to add one.")
                    .foregroundStyle(SettingsTypography.supportingInk)
            }
            LabeledContent {
                TextField("Initials", text: $initials, prompt: Text(ProfileInitials.derive(profile.name)))
                    .labelsHidden()
                    .textFieldStyle(.roundedBorder)
                    .frame(width: 70)
                    .onSubmit { store.setBadge(profileID: profile.id, initials: initials) }
                    .onChange(of: initials) { _, value in
                        // Saved as typed: letters and digits only, at most 3.
                        if let clean = ProfileInitials.clean(value), clean != value { initials = clean }
                        store.setBadge(profileID: profile.id, initials: value)
                    }
            } label: {
                Text("Initials")
                Text("Shown on this profile's logo in LarpCC. Empty uses \(ProfileInitials.derive(profile.name)) from its name.")
                    .foregroundStyle(SettingsTypography.supportingInk)
            }
            Picker(selection: Binding(
                get: { store.badge(for: profile).color },
                set: { store.setBadge(profileID: profile.id, color: $0) }
            )) {
                ForEach(BadgeColor.allCases) { color in
                    Label {
                        Text(color.title)
                    } icon: {
                        Image(systemName: "circle.fill").foregroundStyle(color.color)
                    }
                    .tag(color)
                }
            } label: {
                Text("Color")
                Text("The badge color for this profile.")
                    .foregroundStyle(SettingsTypography.supportingInk)
            }
            LabeledContent {
                Button("Change…") {
                    if bindingNeedsOptIn {
                        store.gated($gate) { binding = BindTarget(provider: profile.provider, kind: .app) }
                    } else {
                        binding = BindTarget(provider: profile.provider, kind: .app)
                    }
                }
                .accessibilityLabel("Choose \(profile.provider.desktopApp)")
                .disabledReason(store.busy ? "Wait for the current operation to finish." : nil)
            } label: {
                HStack(spacing: SettingsSpacing.tight) {
                    if profile.desktopEnabled && profile.desktopNeedsAttention {
                        Image(systemName: "exclamationmark.triangle.fill").symbolRenderingMode(.multicolor)
                            .accessibilityLabel("Needs attention")
                    }
                    Text("Desktop app")
                }
                Text(bindingDetail)
                    .truncationMode(.middle)
                    .foregroundStyle(SettingsTypography.supportingInk)
            }
            ValueRow("Folder", value: profile.folder, selectable: true)
        }
    }

    private var header: some View {
        let status = profile.recoverable ? "Delete interrupted" : profile.readiness.title
        // Every mention comes from the profile's current terminal command.
        var commandText = "No terminal command"
        if let command = profile.terminalCommand {
            commandText = "Terminal command: \(command)"
            if profile.aliases.count > 1 { commandText += " (+\(profile.aliases.count - 1) more)" }
        }
        return HStack(spacing: SettingsSpacing.control) {
            ProviderTile(provider: profile.provider, size: 44)
                .initialsBadge(store.badge(for: profile), height: 18)
            VStack(alignment: .leading, spacing: SettingsSpacing.tight) {
                Text(profile.name)
                    .font(SettingsTypography.title)
                    .accessibilityAddTraits(.isHeader)
                Text("\(profile.provider.title) · \(status)")
                    .font(SettingsTypography.supporting)
                    .foregroundStyle(SettingsTypography.supportingInk)
                if let label = store.usage[profile.id]?.planLabel {
                    Text(label)
                        .font(SettingsTypography.supporting)
                        .foregroundStyle(SettingsTypography.supportingInk)
                }
                Text(commandText)
                    .font(SettingsTypography.supporting)
                    .foregroundStyle(SettingsTypography.supportingInk)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .help(profile.aliases.joined(separator: ", "))
            }
            Spacer(minLength: SettingsSpacing.control)
            Button("Rename…") { renaming = true }
        }
        .padding(.vertical, SettingsSpacing.tight)
    }

    private var launchActions: some View {
        let terminalReason = terminalUnavailableReason
        let desktopReason = desktopLaunchReason
        return VStack(alignment: .leading, spacing: SettingsSpacing.inline) {
            HStack(spacing: SettingsSpacing.inline) {
                Button { store.gated($gate) { store.openInTerminal(.run, profile: profile) } } label: {
                    Label("Open in Terminal", systemImage: "terminal")
                }
                .disabledReason(terminalReason)
                Button("Copy Command") { store.gated($gate) { store.copyTerminalCommand(.run, profile: profile) } }
                    .help("Copy the command that opens \(profile.provider.toolName) in this profile")
                    .disabledReason(terminalReason)
                Button {
                    store.gated($gate) { store.openDesktop(profile) }
                } label: {
                    Label("Open \(profile.provider.desktopApp)", systemImage: "macwindow")
                }
                .disabledReason(desktopReason)
            }
            .labelStyle(.titleAndIcon)
            Text(launchNote)
                .font(SettingsTypography.supporting)
                .foregroundStyle(SettingsTypography.supportingInk)
                .fixedSize(horizontal: false, vertical: true)
            if copyNotChosen {
                Button("Choose \(profile.provider.toolName) Copy…") { binding = BindTarget(provider: profile.provider, kind: .tool) }
                    .disabled(store.busy)
            }
        }
    }

    private var launchNote: String {
        if store.isFixture { return "Launching is unavailable in sample mode." }
        var parts: [String] = []
        if let reason = terminalUnavailableReason { parts.append(reason) }
        else if let command = profile.terminalCommand { parts.append("In a terminal, type \(command) to open \(profile.provider.toolName) in this profile.") }
        if let reason = desktopLaunchReason { parts.append(reason) }
        if !store.unverifiedLaunch { parts.append("The first launch asks you to confirm once that isolation isn't verified yet.") }
        return parts.joined(separator: " ")
    }

    /// Account row: the official client's sign-in state for this profile, with Log In / Log Out.
    private var signInRow: some View {
        let state = signIn
        return LabeledContent {
            HStack(spacing: SettingsSpacing.inline) {
                switch state {
                case .signedIn?:
                    Button("Log Out…") { store.gated($gate) { confirmingLogout = true } }
                        .disabledReason(terminalUnavailableReason)
                case .notVerified?:
                    // Unlocking reads the state again (the page reloads when the opt-in changes).
                    Button("Unlock Sign-in…") { store.gated($gate) {} }
                        .disabledReason(store.isFixture ? nil : (store.busy ? "Wait for the current operation to finish." : nil))
                case nil:
                    // Not known yet: nothing to act on until the check answers.
                    Button("Log In…") {}
                        .disabledReason("Checking whether this profile is signed in…")
                case .unknown?:
                    Button("Check Again") { Task { await loadSignIn() } }
                        .disabled(store.busy || checking)
                    Button("Log In…") { store.gated($gate) { store.openInTerminal(.login, profile: profile) } }
                        .disabledReason(terminalUnavailableReason)
                case .signedOut?, .unavailable?:
                    Button("Log In…") { store.gated($gate) { store.openInTerminal(.login, profile: profile) } }
                        .disabledReason(state == .unavailable ? unavailableReason : terminalUnavailableReason)
                }
                if state == .signedIn || state == .signedOut {
                    Button { Task { await loadSignIn() } } label: { Image(systemName: "arrow.clockwise") }
                        .buttonStyle(.borderless)
                        .help("Check sign-in again")
                        .accessibilityLabel("Check sign-in again")
                        .disabled(store.busy || checking)
                }
                Button("Copy Command") {
                    store.gated($gate) { store.copyTerminalCommand(state == .signedIn ? .logout : .login, profile: profile) }
                }
                    .help("Copy the command, to run it in a terminal yourself")
                    .disabledReason(terminalUnavailableReason)
            }
        } label: {
            Text("Account")
            HStack(spacing: SettingsSpacing.tight) {
                StatusDot(color: signInColor(state))
                if state == .signedIn, signInError == nil, let account, account.email != nil || account.plan != nil {
                    signedInAs(account)
                } else {
                    Text(signInDetail(state))
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .font(SettingsTypography.supporting)
            .foregroundStyle(SettingsTypography.supportingInk)
            .accessibilityElement(children: .contain)
        }
    }

    /// "Signed in as <email> · <plan>". The email is blurred until clicked (D25).
    @ViewBuilder private func signedInAs(_ account: SignInInfo) -> some View {
        Text("Signed in" + (account.email == nil ? "" : " as"))
        if let email = account.email {
            Button { emailShown.toggle() } label: {
                Text(email)
                    .blur(radius: emailShown ? 0 : 4)
            }
            .buttonStyle(.plain)
            .help(emailShown ? "Hide the email" : "Show the email")
            .accessibilityLabel(emailShown ? "Account email \(email)" : "Account email, hidden")
            .accessibilityHint(emailShown ? "Hides the email" : "Shows the email")
        }
        if let plan = account.plan { Text("· \(plan)") }
    }

    private func signInColor(_ state: SignInState?) -> Color {
        switch state {
        case .signedIn?: return .green
        case .signedOut?, .notVerified?, .unavailable?: return .secondary
        default: return .orange
        }
    }

    private var unavailableReason: String {
        profile.cliEnabled
            ? "Choose the \(profile.provider.toolName) copy in General › Command-Line Tools first."
            : "Turn on Command line first."
    }

    private func signInDetail(_ state: SignInState?) -> String {
        if checking && state == nil { return "Checking…" }
        if let signInError { return signInError }
        guard let state else { return "Checking…" }
        switch state {
        case .signedIn: return "Signed in"
        case .signedOut: return "Not signed in. Log In opens Terminal; sign in there, then come back."
        case .notVerified: return "Unlock sign-in to check. LarpCC asks you once to confirm that isolation isn't verified yet."
        case .unavailable: return "Can't check yet. \(unavailableReason)"
        case .unknown: return "Unknown: the sign-in check didn't give a clear answer. Check again, or log in."
        }
    }

    private func loadSignIn() async {
        guard !checking else { return } // One check at a time.
        guard let snapshot = store.snapshot, !store.busy else { signInSkipped = true; return }
        signInSkipped = false
        checking = true
        defer { checking = false }
        do {
            let info = try await store.signInInfo(profileID: profile.id, revision: snapshot.revision)
            let state = info.state
            guard !Task.isCancelled else { return }
            account = info
            let justSignedIn = state == .signedIn && signIn != nil && signIn != .signedIn
            signIn = state
            signInError = nil
            // A completed Log In shows its usage right away.
            if justSignedIn { store.refreshLiveUsageIfDue(force: true) }
        } catch ClientError.staleSelection {
            // The snapshot moved; check again once LarpCC is idle.
            signInSkipped = true
        } catch {
            guard !Task.isCancelled else { return }
            signIn = .unknown
            signInError = "Couldn't check: " + ((error as? ClientError)?.errorDescription ?? "the check failed.")
                + " Check again in a moment."
        }
    }

    /// No copy of the provider's tool is chosen yet, so nothing can run.
    private var copyNotChosen: Bool {
        !store.isFixture && store.snapshot.map { !$0.boundProviders.contains(profile.provider) } == true
    }

    private var terminalUnavailableReason: String? {
        if store.isFixture { return "Launching is unavailable in sample mode." }
        if profile.recoverable { return "Finish the interrupted delete first." }
        if !profile.cliEnabled { return "Turn on Command line to open it." }
        if copyNotChosen {
            let use = profile.terminalCommand.map { " to use \($0)" } ?? ""
            return "Choose the \(profile.provider.toolName) copy in General › Command-Line Tools\(use)."
        }
        if store.busy { return "Wait for the current operation to finish." }
        return nil
    }

    /// larp still keeps Claude.app closed (`qualification_pending`) while its per-profile data
    /// folder is being checked; ChatGPT.app opens under the opt-in.
    private var desktopClosedReason: String? {
        guard !store.isFixture, profile.provider == .claude else { return nil }
        return "Opening Claude.app per profile isn't available yet: LarpCC is still checking that it keeps each profile's sign-in separate. "
            + DesktopIsolation.claudeLogsNote
    }

    private var desktopLaunchReason: String? {
        if store.isFixture { return "Launching is unavailable in sample mode." }
        if let desktopClosedReason { return desktopClosedReason }
        if profile.recoverable { return "Finish the interrupted delete first." }
        if profile.desktopBinding?.state != .ok { return "Choose \(profile.provider.desktopApp) under Desktop app first." }
        if store.busy { return "Wait for the current operation to finish." }
        return nil
    }

    /// Claude.app can be chosen only after the one-time confirmation (D66b).
    private var bindingNeedsOptIn: Bool {
        SetupBinding.desktopBindingClosed(provider: profile.provider, isFixture: store.isFixture, unverified: store.unverifiedLaunch)
    }

    private var bindingDetail: String {
        if let desktopClosedReason { return desktopClosedReason }
        switch profile.desktopBinding?.state {
        case .ok:
            // A version shows only when one is known; ChatGPT.app often reports none.
            let binding = profile.desktopBinding
            return "App: " + [binding?.displayPath, binding?.detectedVersion ?? binding?.recordedVersion]
                .compactMap { $0 }.joined(separator: " · ")
        case .invalid:
            return "The app needs attention. Choose it again."
        default:
            if bindingNeedsOptIn { return "Choose asks once to confirm that isolation isn't verified yet." }
            return "No app chosen. The choice is shared by all \(profile.provider.title) profiles."
        }
    }

    /// Each issue in plain words, with the fix LarpCC runs itself. Never a command to type.
    /// Issues to show. An outdated command is repaired automatically first (LarpCC updating
    /// itself must never need a click), so it shows only when that repair failed.
    private var visibleIssues: [ProfileIssue] {
        profile.issues.filter { issue in
            guard case let .commandOutdated(name) = issue else { return true }
            return store.autoRepairFailed.contains("\(profile.id)/\(name)")
        }
    }

    /// Commands the automatic repair removed but couldn't add back.
    @ViewBuilder private var restoreRows: some View {
        let names = store.commandsToRestore.filter { $0.value.profileID == profile.id }.map(\.key).sorted()
        ForEach(names, id: \.self) { name in
            let needsShadow = store.commandsToRestore[name]?.needsShadow == true
            LabeledContent {
                Button(needsShadow ? "Use for This Profile…" : "Set Up Again") { store.restoreCommand(name) }
                    .disabled(store.busy)
            } label: {
                attentionLabel(needsShadow
                    ? "The terminal command “\(name)” has the same name as another command on this Mac. Use it for this profile?"
                    : "The terminal command “\(name)” couldn't be set up again after the update.")
            }
        }
    }

    @ViewBuilder private var attentionRows: some View {
        if profile.issues.isEmpty {
            LabeledContent {
                Button("Check Again") { store.startRefresh(rescan: true) }
                    .disabled(store.busy)
            } label: {
                attentionLabel(store.isFixture ? "This sample profile has a configuration warning."
                               : "Something about this profile needs attention. LarpCC checks it again on refresh.")
            }
        }
        ForEach(Array(visibleIssues.enumerated()), id: \.offset) { _, issue in
            LabeledContent {
                if let fix = issue.fixTitle {
                    Button(fix) { store.repair(issue, for: profile) }
                        .disabled(store.busy)
                }
            } label: {
                attentionLabel(issue.text)
            }
        }
    }

    private func attentionLabel(_ text: String) -> some View {
        Label {
            Text(text)
                .font(SettingsTypography.supporting)
                .foregroundStyle(SettingsTypography.supportingInk)
                .fixedSize(horizontal: false, vertical: true)
        } icon: {
            Image(systemName: "exclamationmark.triangle.fill")
                .symbolRenderingMode(.multicolor)
        }
    }

    private func catalogSection(_ title: String, items: [CatalogItem], kind: CatalogKind, empty: String) -> some View {
        Section(title) {
            if items.isEmpty {
                Text(empty).foregroundStyle(SettingsTypography.supportingInk)
            }
            ForEach(items) { item in
                Toggle(isOn: catalogBinding(item, kind: kind)) {
                    Text(item.id)
                    Text(item.subtitle)
                        .foregroundStyle(SettingsTypography.supportingInk)
                }
            }
        }
    }

    private func surfaceBinding(_ surface: Surface) -> Binding<Bool> {
        Binding(get: { surface == .cli ? profile.cliEnabled : profile.desktopEnabled },
                set: { store.perform(.setSurface(profileID: profile.id, surface: surface, enabled: $0)) })
    }

    private func catalogBinding(_ item: CatalogItem, kind: CatalogKind) -> Binding<Bool> {
        Binding(get: { item.profileIDs.contains(profile.id) },
                set: { store.perform(.setCatalog(kind: kind, itemID: item.id, profileID: profile.id, enabled: $0)) })
    }
}
