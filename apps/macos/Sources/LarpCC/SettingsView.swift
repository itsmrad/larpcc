import SwiftUI
import LarpModel

enum SettingsPage: String, CaseIterable, Identifiable {
    case general, mcp, skills, about
    var id: String { rawValue }
    var title: String {
        switch self {
        case .general: return "General"
        case .mcp: return "MCP Servers"
        case .skills: return "Skills"
        case .about: return "About"
        }
    }
    var symbol: String {
        switch self {
        case .general: return "gearshape.fill"
        case .mcp: return "server.rack"
        case .skills: return "sparkles"
        case .about: return "info"
        }
    }
    var color: Color {
        switch self {
        case .general: return .gray
        case .mcp: return .indigo
        case .skills: return .pink
        case .about: return Color(white: 0.35)
        }
    }
    /// Extra words matched by the sidebar search.
    var keywords: String {
        switch self {
        case .general: return "appearance dark light executable larp data folder sample claude.app chatgpt.app desktop app"
        case .mcp: return "servers matrix catalog"
        case .skills: return "matrix catalog"
        case .about: return "version privacy"
        }
    }
}

enum Selection: Hashable {
    case page(SettingsPage), profile(String)

    /// `--page=general|mcp|skills|about|profile-<id>` for fixture screenshots.
    static var launchValue: Selection? {
        guard let arg = CommandLine.arguments.first(where: { $0.hasPrefix("--page=") }) else { return nil }
        let value = String(arg.dropFirst("--page=".count))
        if value.hasPrefix("profile-") { return .profile(String(value.dropFirst("profile-".count))) }
        return SettingsPage(rawValue: value).map(Selection.page)
    }
}

struct SettingsView: View {
    @ObservedObject var store: AppStore
    @State private var selection: Selection? = Selection.launchValue ?? .page(.general)
    @State private var backStack: [Selection] = []
    @State private var forwardStack: [Selection] = []
    @State private var historyMove = false
    @State private var search = ""
    @State private var confirmingStop = false
    @AppStorage(PreferenceKey.appearance) private var appearance = AppearanceMode.system.rawValue
    @Environment(\.theme) private var theme
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency

    var body: some View {
        split
        .task { store.offerSetup(); store.startRefresh() }
        .confirmationDialog("Stop this change?", isPresented: $confirmingStop, titleVisibility: .visible) {
            Button("Stop", role: .destructive) { store.cancel() }
            Button("Keep Waiting", role: .cancel) {}
        } message: {
            Text("larp may already have changed some files. Stopping now leaves the outcome unknown until you refresh.")
        }
        .sheet(item: $store.sheet) { sheet in
            switch sheet {
            case .onboarding: OnboardingView(store: store)
            case .addProfile:
                AddProfileSheet(store: store) { name in
                    if let id = store.snapshot?.profiles.first(where: { $0.name == name })?.id { selection = .profile(id) }
                }
            case .addServer: AddServerSheet(store: store)
            case .addSkill: AddSkillSheet(store: store)
            case .importServers: ImportSheet(store: store, kind: .mcp)
            case .importSkills: ImportSheet(store: store, kind: .skill)
            }
        }
        .terminalSetupPrompt(store: store, active: store.sheet == nil)
        .onAppear { (AppearanceMode(rawValue: appearance) ?? .system).apply(); showRequestedProfile() }
        .onChange(of: store.requestedProfileID) { _, _ in showRequestedProfile() }
        .onChange(of: appearance) { _, value in (AppearanceMode(rawValue: value) ?? .system).apply() }
        .onChange(of: store.snapshot.map { $0.profiles.map(\.id) + $0.externalProfiles.map(\.id) }) { _, ids in
            // Leave a profile page only once the profile is really gone (e.g. after Delete).
            if case let .profile(id) = selection, let ids, !ids.contains(id) { selection = .page(.general) }
            showRequestedProfile()
        }
        .onChange(of: selection) { old, _ in
            if historyMove { historyMove = false; return }
            if let old { backStack.append(old) }
            forwardStack.removeAll()
        }
    }

    // MARK: Sidebar

    /// Tahoe: the system split view with its floating glass sidebar. Sequoia and Sonoma: an
    /// edge-to-edge sidebar on the sidebar material with a hairline, as those releases drew it.
    @ViewBuilder
    private var split: some View {
        if theme.tokens.floatingSidebar {
            NavigationSplitView {
                sidebar
                    .navigationSplitViewColumnWidth(min: 210, ideal: 230, max: 300)
            } detail: {
                detailColumn
            }
        } else {
            HStack(spacing: 0) {
                sidebar
                    .scrollContentBackground(.hidden)
                    .frame(width: 230)
                    .background {
                        if reduceTransparency {
                            Color(nsColor: .windowBackgroundColor).ignoresSafeArea()
                        } else {
                            SidebarMaterial().ignoresSafeArea()
                        }
                    }
                Divider().ignoresSafeArea()
                detailColumn.background(classicPageBackground.ignoresSafeArea())
            }
            .modifier(ClearToolbar())
        }
    }

    private var detailColumn: some View {
        detail
            // Inside the column's minimum width: when SwiftUI works out the window's minimum size
            // it proposes a tiny width, and the message would wrap per character into a bar
            // thousands of points tall that pins the window's height.
            .safeAreaInset(edge: .bottom, spacing: 0) { messageBar }
            // Minimum on the detail column, not the split view: a split-view
            // minimum makes the detail snap instead of resizing as the sidebar slides in.
            // No maximum: the window resizes freely in both directions above the minimum.
            .frame(minWidth: 460, maxWidth: .infinity, minHeight: 480, maxHeight: .infinity)
            .navigationTitle(title)
            .toolbar { toolbar }
    }

    /// Shows the profile the menu bar asked for. Without metadata the request waits for it;
    /// a profile that no longer exists drops the request.
    private func showRequestedProfile() {
        guard let id = store.requestedProfileID, let profiles = store.snapshot?.profiles else { return }
        store.requestedProfileID = nil
        guard profiles.contains(where: { $0.id == id }) || store.snapshot?.externalProfiles.contains(where: { $0.id == id }) == true else { return }
        search = ""
        selection = .profile(id)
    }

    private var sidebar: some View {
        let query = search.trimmingCharacters(in: .whitespaces)
        let pages = SettingsPage.allCases.filter { matches($0.title + " " + $0.keywords, query: query) }
        let profiles = store.snapshot?.profiles.filter {
            matches($0.name + " " + $0.provider.title + " " + $0.aliases.joined(separator: " "), query: query)
        } ?? []
        let externals = store.snapshot?.externalProfiles.filter {
            matches($0.name + " " + $0.provider.title + " existing account", query: query)
        } ?? []

        return List(selection: $selection) {
            ForEach(pages) { page in
                Label {
                    Text(page.title)
                } icon: {
                    IconTile(symbol: page.symbol, color: page.color, size: theme.tokens.sidebarIconSize)
                }
                .tag(Selection.page(page))
            }
            if store.snapshot != nil {
                Section {
                    if profiles.isEmpty, externals.isEmpty, !query.isEmpty {
                        Text(pages.isEmpty ? "No results" : "No matching profiles")
                            .font(SettingsTypography.supporting)
                            .foregroundStyle(SettingsTypography.supportingInk)
                            .selectionDisabled()
                    }
                    ForEach(profiles) { profile in
                        ProfileSidebarRow(profile: profile, usage: store.usage[profile.id], badge: store.badge(for: profile))
                            .tag(Selection.profile(profile.id))
                    }
                    ForEach(externals) { profile in
                        ExternalSidebarRow(profile: profile)
                            .tag(Selection.profile(profile.id))
                    }
                } header: {
                    HStack {
                        Text("Profiles")
                            .font(SettingsTypography.caption.weight(.semibold))
                            .foregroundStyle(Color(nsColor: .labelColor))
                        Spacer()
                        SettingsIconButton(title: "New Profile", symbol: "plus", help: "New Profile (⌘N)") {
                            store.sheet = .addProfile
                        }
                        .disabled(store.busy)
                    }
                    .padding(.trailing, SettingsSpacing.tight)
                    .accessibilityElement(children: .contain)
                }
            } else if store.busy, query.isEmpty {
                // The first read can take a moment; say so instead of showing no profiles.
                Section("Profiles") {
                    HStack(spacing: SettingsSpacing.inline) {
                        ProgressView().controlSize(.small).accessibilityHidden(true)
                        Text("Loading profiles…")
                            .font(SettingsTypography.supporting)
                            .foregroundStyle(SettingsTypography.supportingInk)
                    }
                    .selectionDisabled()
                }
            }
        }
        .listStyle(.sidebar)
        .modifier(SidebarDensity(size: theme.tokens.sidebarRowSize))
        .overlay(alignment: .topLeading) {
            if store.snapshot == nil, pages.isEmpty, !query.isEmpty {
                Text("No results")
                    .font(SettingsTypography.supporting)
                    .foregroundStyle(Color(nsColor: .labelColor))
                    .padding(SettingsSpacing.inset)
                    .allowsHitTesting(false)
            }
        }
        .modifier(SidebarSearch(text: $search, inSidebarSplit: theme.tokens.floatingSidebar))
        .safeAreaInset(edge: .bottom, spacing: 0) {
            VStack(spacing: 0) {
                if !theme.tokens.floatingSidebar { Divider() }
                Label(store.isFixture ? "Sample data" : store.larpProblem == nil ? "Built-in larp" : "larp unavailable",
                      systemImage: store.isFixture ? "testtube.2" : store.larpProblem == nil ? "terminal" : "exclamationmark.triangle")
                    .font(SettingsTypography.caption)
                    .foregroundStyle(Color(nsColor: .labelColor))
                    .lineLimit(1)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, SettingsSpacing.inset)
                    .padding(.vertical, SettingsSpacing.inline)
            }
            .help(store.isFixture ? "Sample data: changes stay in memory and reset on restart."
                  : store.larpProblem ?? "Using the larp built into LarpCC")
        }
    }

    // MARK: Detail

    private var title: String {
        switch selection {
        case let .page(page): return page.title
        case let .profile(id): return store.snapshot?.profileName(id) ?? "Profile"
        case nil: return "LarpCC"
        }
    }

    @ViewBuilder
    private var detail: some View {
        Group {
            switch selection {
            case .page(.general): GeneralPage(store: store, appearance: $appearance)
            case .page(.about): AboutPage(store: store)
            case let .page(page):
                if let snapshot = store.snapshot {
                    // Terminal commands and desktop apps live on each profile's page (D68).
                    CatalogPage(store: store, snapshot: snapshot, kind: page == .mcp ? .mcp : .skill)
                } else { metadataUnavailable }
            case let .profile(id):
                if let snapshot = store.snapshot {
                    if let profile = snapshot.profiles.first(where: { $0.id == id }) {
                        ProfilePage(store: store, snapshot: snapshot, profile: profile)
                            .id(profile.id)
                    } else if let profile = snapshot.externalProfiles.first(where: { $0.id == id }) {
                        ExternalProfilePage(store: store, profile: profile)
                            .id(profile.id)
                    } else {
                        UnavailablePane(title: "Profile unavailable", symbol: "person.crop.circle.badge.questionmark",
                                        message: "This profile is no longer in the current snapshot.")
                    }
                } else { metadataUnavailable }
            case nil:
                UnavailablePane(title: "Nothing selected", symbol: "sidebar.left", message: "Choose a page or profile in the sidebar.")
            }
        }
        .disabled(store.busy)
    }

    private var metadataUnavailable: some View {
        Group {
            if store.busy {
                LoadingPane(title: "Loading local metadata…")
                    .transition(.opacity)
            } else if let problem = store.larpProblem {
                UnavailablePane(title: "larp unavailable", symbol: "exclamationmark.triangle", message: problem,
                                retry: { store.startRefresh(rescan: true) },
                                copyDiagnostics: store.copyDiagnosticsAction)
                    .transition(.opacity)
            } else {
                UnavailablePane(title: "Local metadata unavailable", symbol: "terminal",
                                message: store.loadError ?? "Refresh to try loading it again.",
                                retry: { store.startRefresh(rescan: true) },
                                copyDiagnostics: store.copyDiagnosticsAction)
                    .transition(.opacity)
            }
        }
        .settingsAnimation(value: store.busy)
    }

    @ToolbarContentBuilder
    private var toolbar: some ToolbarContent {
        if !theme.tokens.floatingSidebar {
            // Starts the navigation controls and title past the edge-to-edge sidebar.
            SidebarWidthSpacer()
        }
        ToolbarItem(placement: .navigation) {
            ControlGroup {
                Button { move(back: true) } label: { Label("Back", systemImage: "chevron.left") }
                    .keyboardShortcut("[", modifiers: .command)
                    .disabled(backStack.isEmpty)
                    .help("Back")
                Button { move(back: false) } label: { Label("Forward", systemImage: "chevron.right") }
                    .keyboardShortcut("]", modifiers: .command)
                    .disabled(forwardStack.isEmpty)
                    .help("Forward")
            }
            .controlGroupStyle(.navigation)
        }
        ToolbarItemGroup(placement: .primaryAction) {
            if store.busy {
                ProgressView().controlSize(.small)
                Button("Cancel") { if store.mutating { confirmingStop = true } else { store.cancel() } }
                    .keyboardShortcut(.cancelAction)
            } else {
                if selection == .page(.mcp) || selection == .page(.skills) {
                    Button { store.sheet = selection == .page(.mcp) ? .importServers : .importSkills } label: {
                        Label(selection == .page(.mcp) ? "Add Server" : "Add Skill", systemImage: "plus")
                    }
                    .help(selection == .page(.mcp) ? "Add MCP servers from your existing setup or by hand" : "Add skills from your existing setup or by hand")
                    .disabled(store.snapshot == nil)
                }
                Button { store.startRefresh(rescan: true) } label: { Label("Refresh", systemImage: "arrow.clockwise") }
                    .keyboardShortcut("r", modifiers: .command)
                    .help("Reload local metadata")
            }
        }
    }

    @ViewBuilder
    private var messageBar: some View {
        if let message = store.message {
            VStack(spacing: 0) {
                Divider()
                HStack(spacing: SettingsSpacing.inline) {
                    Image(systemName: "info.circle").foregroundStyle(.secondary)
                        .accessibilityHidden(true)
                    // At most four lines, so a long message can never set the window's minimum height.
                    Text(message)
                        .font(SettingsTypography.supporting)
                        .lineLimit(4)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .fixedSize(horizontal: false, vertical: true)
                        .help(message)
                    if store.diagnostics != nil {
                        Button("Copy Diagnostics") { store.copyDiagnostics() }
                            .controlSize(.small)
                            .help("Copy fixed details about what failed, to share when asking for help")
                    }
                    SettingsIconButton(title: "Dismiss message", symbol: "xmark", help: "Dismiss message") {
                        store.message = nil
                    }
                }
                .padding(.horizontal, SettingsSpacing.page)
                .padding(.vertical, SettingsSpacing.inline)
            }
            .background(.bar)
        }
    }

    // MARK: Helpers

    private func matches(_ text: String, query: String) -> Bool {
        return query.isEmpty || text.localizedCaseInsensitiveContains(query)
    }

    private func exists(_ target: Selection) -> Bool {
        guard case let .profile(id) = target else { return true }
        return store.snapshot?.profileName(id) != nil
    }

    /// Steps through history, skipping profiles that no longer exist.
    private func move(back: Bool) {
        while let target = back ? backStack.popLast() : forwardStack.popLast() {
            guard exists(target), target != selection else { continue }
            if let current = selection {
                if back { forwardStack.append(current) } else { backStack.append(current) }
            }
            historyMove = true
            selection = target
            return
        }
    }
}

private struct ProfileSidebarRow: View {
    let profile: Profile
    let usage: UsageReport?
    let badge: BadgeStyle
    @Environment(\.theme) private var theme

    var body: some View {
        HStack(spacing: 10) {
            ProviderGlyph(provider: profile.provider, size: theme.tokens.sidebarIconSize - 4)
                .initialsBadge(badge, height: 10)
                .padding(.trailing, 3)
                .accessibilityHidden(true)
            Text(profile.name)
                .lineLimit(1)
                .accessibilityLabel("\(profile.name), \(profile.provider.title), \(profile.readiness.title)")
            Spacer(minLength: SettingsSpacing.tight)
            UsageHint(report: usage)
            SidebarReadiness(readiness: profile.readiness)
        }
        .accessibilityElement(children: .combine)
    }
}

/// An adopted default home: the provider's own folder, which LarpCC never changes.
private struct ExternalSidebarRow: View {
    let profile: ExternalProfile
    @Environment(\.theme) private var theme
    @Environment(\.backgroundProminence) private var prominence

    var body: some View {
        HStack(spacing: 10) {
            ProviderGlyph(provider: profile.provider, size: theme.tokens.sidebarIconSize - 4)
                .accessibilityHidden(true)
            Text(profile.name).lineLimit(1)
            Spacer(minLength: SettingsSpacing.tight)
            if profile.drifted {
                Image(systemName: "exclamationmark.triangle")
                    .font(SettingsTypography.caption.weight(.semibold))
                    .foregroundStyle(prominence == .increased ? Color.white : SettingsTypography.warningInk)
            }
            Text("Existing")
                .font(SettingsTypography.caption)
                .foregroundStyle(prominence == .increased ? Color.white : SettingsTypography.supportingInk)
        }
        .help(profile.drifted ? ExternalProfile.driftedText : "Existing account: \(profile.provider.title)'s default home")
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(profile.name), \(profile.provider.title), existing account\(profile.drifted ? ", folder changed" : "")")
    }
}

private struct SidebarReadiness: View {
    let readiness: Readiness
    @Environment(\.backgroundProminence) private var prominence

    private var symbol: String {
        switch readiness {
        case .ready: return "checkmark.circle"
        case .attention: return "exclamationmark.triangle"
        case .off: return "minus.circle"
        }
    }

    private var ink: Color {
        if prominence == .increased { return .white }
        switch readiness {
        case .ready: return SettingsTypography.successInk
        case .attention: return SettingsTypography.warningInk
        case .off: return SettingsTypography.supportingInk
        }
    }

    var body: some View {
        Image(systemName: symbol)
            .font(SettingsTypography.caption.weight(.semibold))
            .foregroundStyle(ink)
            .frame(width: 14)
            .help(readiness.title)
            .accessibilityHidden(true)
    }
}

/// Sidebar hint for the lowest percentage left when a usage window is getting low.
private struct UsageHint: View {
    let report: UsageReport?
    @Environment(\.backgroundProminence) private var prominence

    var body: some View {
        if let left = report?.lowestLeftPercent, left < 25 {
            let critical = left < 10
            let severity = critical ? "Critical usage" : "Low usage"
            // Keep the displayed percentage on the same side of the cutoff.
            let percent = Int(left.rounded(.down))
            HStack(spacing: SettingsSpacing.tight) {
                Image(systemName: critical ? "exclamationmark.circle.fill" : "exclamationmark.circle")
                Text("\(percent)%").monospacedDigit()
            }
            .font(SettingsTypography.caption.weight(.medium))
            .foregroundStyle(ink(critical: critical))
            .fixedSize()
            .help("\(severity): \(percent)% of a usage window left")
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("\(severity), \(percent) percent left")
        }
    }

    private func ink(critical: Bool) -> Color {
        if prominence == .increased { return .white }
        return critical ? SettingsTypography.criticalInk : SettingsTypography.warningInk
    }
}

private struct SettingsIconButton: View {
    let title: String
    let symbol: String
    let help: String
    let action: () -> Void
    @Environment(\.isEnabled) private var isEnabled
    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(SettingsTypography.caption.weight(.semibold))
                .frame(width: 22, height: 22)
                .background {
                    RoundedRectangle(cornerRadius: 5)
                        .fill(.primary.opacity(hovering && isEnabled ? 0.1 : 0))
                }
                .contentShape(Rectangle())
        }
        .buttonStyle(.borderless)
        .onHover { hovering = $0 }
        .settingsAnimation(value: hovering)
        .help(help)
        .accessibilityLabel(title)
    }
}

/// The pre-glass sidebar material, edge to edge under the title bar.
private struct SidebarMaterial: NSViewRepresentable {
    func makeNSView(context: Context) -> NSVisualEffectView {
        let view = NSVisualEffectView()
        view.material = .sidebar
        view.blendingMode = .behindWindow
        view.state = .followsWindowActiveState
        return view
    }

    func updateNSView(_ nsView: NSVisualEffectView, context: Context) {}
}

/// The system search field sits in the sidebar only inside a split view; elsewhere LarpCC
/// puts a native search field at the top of the sidebar, as earlier releases did.
private struct SidebarSearch: ViewModifier {
    @Binding var text: String
    let inSidebarSplit: Bool

    func body(content: Content) -> some View {
        if inSidebarSplit {
            content.searchable(text: $text, placement: .sidebar, prompt: "Search")
        } else {
            content.safeAreaInset(edge: .top, spacing: 0) {
                SearchField(text: $text)
                    .padding(.horizontal, 10)
                    .padding(.top, 6)
                    .padding(.bottom, 4)
            }
        }
    }
}

private struct SearchField: NSViewRepresentable {
    @Binding var text: String

    func makeNSView(context: Context) -> NSSearchField {
        let field = NSSearchField()
        field.placeholderString = "Search"
        field.setAccessibilityLabel("Search Settings")
        field.delegate = context.coordinator
        return field
    }

    func updateNSView(_ field: NSSearchField, context: Context) {
        if field.stringValue != text { field.stringValue = text }
    }

    func makeCoordinator() -> Coordinator { Coordinator(text: $text) }

    final class Coordinator: NSObject, NSSearchFieldDelegate {
        let text: Binding<String>
        init(text: Binding<String>) { self.text = text }
        func controlTextDidChange(_ notification: Notification) {
            text.wrappedValue = (notification.object as? NSSearchField)?.stringValue ?? ""
        }
    }
}

/// Lets the edge-to-edge sidebar run up under the title bar, as it did before Liquid Glass.
private struct ClearToolbar: ViewModifier {
    func body(content: Content) -> some View {
        if #available(macOS 15, *) {
            content.toolbarBackground(.hidden, for: .windowToolbar)
        } else {
            content
        }
    }
}

private struct SidebarWidthSpacer: ToolbarContent {
    var body: some ToolbarContent {
        if #available(macOS 26, *) {
            ToolbarItem(placement: .navigation) { spacer }.sharedBackgroundVisibility(.hidden)
        } else {
            ToolbarItem(placement: .navigation) { spacer }
        }
    }

    private var spacer: some View {
        Color.clear.frame(width: 140, height: 1).accessibilityHidden(true)
    }
}

/// The pre-Tahoe page background: light grey in light mode, as those releases drew windows.
private let classicPageBackground = Color(nsColor: NSColor(name: nil) { appearance in
    appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? .windowBackgroundColor : NSColor(white: 0.925, alpha: 1)
})

/// Sets the sidebar density only when the theme asks for one.
private struct SidebarDensity: ViewModifier {
    let size: SidebarRowSize?

    func body(content: Content) -> some View {
        if let size { content.environment(\.sidebarRowSize, size) } else { content }
    }
}
