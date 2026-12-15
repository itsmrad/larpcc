import SwiftUI
import LarpModel

/// "Import from your existing setup": asks first, then lists the skills and MCP servers LarpCC
/// found, every importable one ticked, and imports the ticked ones with one button. Items that
/// can't be imported stay visible, greyed, with the reason. Servers that need a secret get a
/// clear follow-up after importing.
struct ImportView: View {
    @ObservedObject var store: AppStore
    let kinds: [CatalogKind]
    /// Shown above the list when LarpCC hasn't read anything yet.
    var compact = false
    var onImported: () -> Void = {}

    enum Phase: Equatable { case consent, scanning, ready, importing, done }
    @State private var phase = Phase.consent
    @State private var scans: [CatalogKind: ImportScan] = [:]
    @State private var selected: [CatalogKind: Set<String>] = [:]
    @State private var error: String?
    @State private var results: [String] = []
    /// Servers imported without their secret values, with the variables the user must add.
    @State private var followUps: [ImportScan.Item] = []
    /// The registry revision the scans were read at; imports require it to still be current.
    @State private var scanRevision: String?
    @Environment(\.theme) private var theme

    private var what: String {
        kinds == [.skill] ? "skills" : kinds == [.mcp] ? "MCP servers" : "skills and MCP servers"
    }
    private var selectionCount: Int { kinds.reduce(0) { $0 + (selected[$1]?.count ?? 0) } }

    var body: some View {
        VStack(alignment: .leading, spacing: SettingsSpacing.control) {
            switch phase {
            case .consent: consent
            case .scanning: LoadingPane(title: "Reading your existing \(what)…").frame(height: 160)
            case .ready, .importing: list
            case .done: summary
            }
            if let error {
                ErrorLabel(text: error)
                if store.diagnostics != nil {
                    Button("Copy Diagnostics") { store.copyDiagnostics() }
                }
            }
        }
    }

    // MARK: Consent

    private var consent: some View {
        VStack(alignment: .leading, spacing: SettingsSpacing.inline) {
            Text("Read your existing \(what)?")
                .font(SettingsTypography.heading)
            Text(consentText)
                .font(SettingsTypography.supporting)
                .foregroundStyle(SettingsTypography.supportingInk)
                .fixedSize(horizontal: false, vertical: true)
            HStack {
                Button("Look for Them") { Task { await scan() } }
                    .buttonStyle(.borderedProminent)
                    .disabled(store.busy || store.snapshot == nil)
                Text("Nothing is imported until you choose Import.")
                    .font(SettingsTypography.supporting)
                    .foregroundStyle(SettingsTypography.supportingInk)
            }
        }
    }

    private var consentText: String {
        var parts: [String] = []
        if kinds.contains(.skill) {
            parts.append("LarpCC looks in the skills folders of Claude Code and Codex and in your shared skills folder.")
        }
        if kinds.contains(.mcp) {
            parts.append("It reads only the MCP server list from the Claude Code and Codex settings. Secret values are never copied.")
        }
        parts.append("It doesn't read sign-ins, history or anything else.")
        return parts.joined(separator: " ")
    }

    // MARK: List

    private var list: some View {
        VStack(alignment: .leading, spacing: SettingsSpacing.inline) {
            ScrollView {
                VStack(alignment: .leading, spacing: SettingsSpacing.inset) {
                    ForEach(kinds, id: \.self) { kind in
                        if let scan = scans[kind] { section(kind, scan) }
                    }
                }
                .padding(.trailing, SettingsSpacing.inline)
            }
            .frame(minHeight: compact ? 200 : 260, maxHeight: compact ? 260 : .infinity)
            HStack {
                Button("Scan Again") { Task { await scan() } }
                    .disabled(store.busy)
                Spacer()
                Button(selectionCount == 0 ? "Import" : "Import \(selectionCount)") { importSelected() }
                    .buttonStyle(.borderedProminent)
                    .disabled(selectionCount == 0 || store.busy || store.snapshot == nil || phase == .importing)
                    .accessibilityHint("Imports the ticked items into LarpCC")
            }
        }
    }

    @ViewBuilder private func section(_ kind: CatalogKind, _ scan: ImportScan) -> some View {
        let title = kind == .skill ? "Skills" : "MCP servers"
        VStack(alignment: .leading, spacing: SettingsSpacing.inline) {
            HStack {
                Text(title).font(SettingsTypography.heading).accessibilityAddTraits(.isHeader)
                Spacer()
                let importable = scan.items.filter(\.importable).map(\.id)
                if importable.count > 1 {
                    let all = Set(importable).isSubset(of: selected[kind] ?? [])
                    Button(all ? "Untick All" : "Tick All") { selected[kind] = all ? [] : Set(importable) }
                        .buttonStyle(.link)
                        .font(SettingsTypography.supporting)
                }
            }
            if scan.items.isEmpty {
                Text("None found.")
                    .font(SettingsTypography.supporting)
                    .foregroundStyle(SettingsTypography.supportingInk)
            }
            ForEach(scan.items) { item in row(kind, item) }
            ForEach(scan.sources.compactMap(ImportText.sourceNote), id: \.self) { note in
                Text(note)
                    .font(SettingsTypography.caption)
                    .foregroundStyle(SettingsTypography.supportingInk)
                    .lineLimit(2)
                    .truncationMode(.middle)
            }
        }
        .padding(SettingsSpacing.control)
        .sectionBox(theme.tokens)
    }

    private func row(_ kind: CatalogKind, _ item: ImportScan.Item) -> some View {
        let on = Binding(
            get: { selected[kind]?.contains(item.id) ?? false },
            set: { value in
                var set = selected[kind] ?? []
                if value { set.insert(item.id) } else { set.remove(item.id) }
                selected[kind] = set
            })
        return Toggle(isOn: on) {
            VStack(alignment: .leading, spacing: 2) {
                Text(item.displayName)
                Text("\(ImportText.source(item.source)) · \(ImportText.status(item, kind: kind))")
                    .font(SettingsTypography.supporting)
                    .foregroundStyle(item.needsSecret ? SettingsTypography.warningInk : SettingsTypography.supportingInk)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        // A custom box: the system checkbox all but disappears on dark section backgrounds.
        .toggleStyle(VisibleCheckboxStyle())
        .disabled(!item.importable || store.busy)
    }

    // MARK: Done

    private var summary: some View {
        VStack(alignment: .leading, spacing: SettingsSpacing.inline) {
            ForEach(results, id: \.self) { line in
                Label(line, systemImage: "checkmark.circle")
            }
            if !followUps.isEmpty {
                VStack(alignment: .leading, spacing: SettingsSpacing.tight) {
                    Label("Add your secret", systemImage: "key")
                        .font(SettingsTypography.heading)
                    Text("LarpCC never copies secret values. Before using these servers, set each named value "
                         + "in the environment that starts Claude Code or Codex:")
                        .font(SettingsTypography.supporting)
                        .foregroundStyle(SettingsTypography.supportingInk)
                        .fixedSize(horizontal: false, vertical: true)
                    ForEach(followUps) { item in
                        Text("\(item.displayName): \((item.setup ?? []).joined(separator: ", "))")
                            .font(SettingsTypography.supporting.monospaced())
                            .textSelection(.enabled)
                    }
                }
                .padding(SettingsSpacing.control)
                .sectionBox(theme.tokens)
            }
            Button("Look Again") { Task { await scan() } }
                .disabled(store.busy)
        }
    }

    // MARK: Actions

    /// Scans every kind at the current revision. `keeping` keeps those ticks that are still
    /// importable (after a failure or a change), instead of ticking every new item again.
    private func scan(keeping kept: [CatalogKind: Set<String>]? = nil) async {
        error = nil
        phase = .scanning
        guard let snapshot = store.snapshot else {
            error = "Refresh, then try again."; phase = .consent; return
        }
        let revision = snapshot.revision
        var found: [CatalogKind: ImportScan] = [:]
        for kind in kinds {
            do {
                found[kind] = try await store.importScan(kind, revision: revision)
            } catch ClientError.unsupportedCommand {
                error = "This version of LarpCC can't import \(what) yet."
                phase = .consent
                return
            } catch {
                self.error = (error as? ClientError)?.errorDescription ?? "LarpCC couldn't read your existing \(what)."
                phase = .consent
                return
            }
        }
        scans = found
        scanRevision = revision
        selected = found.mapValues(\.defaultSelection)
        if let kept {
            for (kind, ids) in kept { selected[kind] = (selected[kind] ?? []).intersection(ids) }
        }
        phase = .ready
    }

    /// Imports in batches of at most 256 IDs (larp's limit), one kind after the other.
    private func importSelected() {
        error = nil
        results = []
        followUps = []
        // The list must match the registry it was read from; otherwise read it again first.
        guard store.snapshot?.revision == scanRevision else {
            Task {
                await scan(keeping: selected)
                // Only when the rescan worked; otherwise its own error stays.
                if phase == .ready {
                    error = "Your setup changed, so LarpCC read the list again. Check it, then choose Import."
                }
            }
            return
        }
        var batches: [(CatalogKind, [String])] = []
        for kind in kinds {
            let ids = (scans[kind]?.items ?? []).map(\.id).filter { selected[kind]?.contains($0) == true }
            batches += ImportIDs.batches(ids).map { (kind, $0) }
        }
        phase = .importing
        importNext(batches)
    }

    /// One batch at a time; each waits for the previous one to finish. After the first batch
    /// the store's refreshed snapshot carries the revision that import returned.
    private func importNext(_ remaining: [(CatalogKind, [String])]) {
        guard let batch = remaining.first else {
            phase = .done
            onImported()
            return
        }
        let (kind, ids) = batch
        store.perform(.importItems(kind: kind, ids: ids)) { failure in
            if let failure {
                // Stop and failures both end here (Stop reports an unknown outcome).
                phase = results.isEmpty ? .ready : .done
                error = failure
                guard store.snapshot != nil else { return } // Stopped: LarpCC refreshes first.
                // Read the list again so it shows what did get imported; keep the user's ticks.
                let kept = selected
                Task { @MainActor in
                    // Wait until the store has finished this change and read the registry again.
                    for _ in 0..<100 where store.busy { try? await Task.sleep(nanoseconds: 100_000_000) }
                    guard !store.busy, store.snapshot != nil else { return }
                    await scan(keeping: kept)
                    error = failure
                    if !results.isEmpty { phase = .done }
                }
                return
            }
            results.append(store.message ?? "Imported.")
            if kind == .mcp {
                followUps += (scans[kind]?.items ?? []).filter { ids.contains($0.id) && $0.needsSecret }
            }
            // The store finishes this change before the next one can start.
            Task { @MainActor in importNext(Array(remaining.dropFirst())) }
        }
    }
}

/// The Skills and MCP pages' Import sheet, with "add one yourself" as the advanced fallback.
struct ImportSheet: View {
    @ObservedObject var store: AppStore
    let kind: CatalogKind
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: SettingsSpacing.control) {
            Text(kind == .skill ? "Add Skills" : "Add MCP Servers")
                .font(SettingsTypography.title)
                .accessibilityAddTraits(.isHeader)
            ImportView(store: store, kinds: [kind])
            Divider()
            HStack(spacing: SettingsSpacing.inline) {
                WorkingStatus(store: store, working: "Importing…", failed: false)
                Spacer()
                Button(kind == .skill ? "Add a Folder Yourself…" : "Add a Server Yourself…") {
                    dismiss()
                    DispatchQueue.main.async { store.sheet = kind == .skill ? .addSkill : .addServer }
                }
                .disabled(store.mutating)
                .help("Advanced: enter the details by hand")
                if !store.mutating {
                    Button("Close") { dismiss() }
                        .keyboardShortcut(.cancelAction)
                }
            }
        }
        .padding(SettingsSpacing.page)
        .frame(width: 560)
        .frame(minHeight: 420)
        .interactiveDismissDisabled(store.mutating)
    }
}
