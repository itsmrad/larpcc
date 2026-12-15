import Foundation

/// Turns `provider detect` results into a ranked, plain-language list the user picks from,
/// so connecting a provider never needs a file browser. The first usable row is recommended.
public enum InstallChoices {
    public struct Tool: Identifiable, Sendable {
        public let executable: ProviderDetection.Executable
        public let recommended: Bool
        public var id: String { executable.path }
        public var path: String { executable.path }
        public var inUse: Bool { executable.bound }
        public var usable: Bool { executable.bindable }
        /// "Installed with Homebrew", "Fresh copy managed by LarpCC", …
        public var title: String { InstallChoices.howInstalled(executable.install_kind) }
        /// Version and test status, e.g. "Version 2.1.3 · Tested with LarpCC".
        public var detail: String {
            let version: String
            switch executable.version_diagnostic {
            case "version_detected": version = "Version \(executable.version ?? "unknown")"
            case "version_unapproved": version = "Version not checked yet"
            default: version = "Version unknown"
            }
            return "\(version) · \(executable.qualified ? "Tested with LarpCC" : "Not tested with LarpCC yet")"
        }
        /// Why this copy can't be used, in plain words; nil when it can.
        public var unavailableReason: String? { usable ? nil : InstallChoices.plainReason(executable.bind_reason) }
    }

    public struct App: Identifiable, Sendable {
        public let app: ProviderDetection.DesktopApp
        public let recommended: Bool
        public var id: String { app.path }
        public var path: String { app.path }
        public var detail: String {
            let folder = (app.path as NSString).deletingLastPathComponent
            let place = folder == "/Applications" ? "In Applications" : "In \((folder as NSString).abbreviatingWithTildeInPath)"
            return app.version.map { "\(place) · Version \($0)" } ?? place
        }
    }

    /// One row per file (copies reached through several links are listed once), usable rows
    /// first; among them tested, then in use, then a known version, then how it was installed.
    public static func tools(_ detection: ProviderDetection, provider: Provider) -> [Tool] {
        let rows = detection.executables.filter { $0.provider == provider }
        var unique: [ProviderDetection.Executable] = []
        for row in rows {
            let key = identity(row)
            if let i = unique.firstIndex(where: { identity($0) == key }) {
                // Keep the row that is in use; otherwise the shorter (more familiar) path.
                if (row.bound && !unique[i].bound) || (row.bound == unique[i].bound && row.path.count < unique[i].path.count) {
                    unique[i] = row
                }
            } else {
                unique.append(row)
            }
        }
        let sorted = unique.sorted { a, b in
            for (x, y) in [(a.bindable, b.bindable), (a.qualified, b.qualified), (a.bound, b.bound),
                           (a.version_diagnostic == "version_detected", b.version_diagnostic == "version_detected")] where x != y {
                return x
            }
            let (ka, kb) = (kindRank(a.install_kind), kindRank(b.install_kind))
            return ka != kb ? ka < kb : a.path < b.path
        }
        let best = sorted.first { $0.bindable }?.path
        return sorted.map { Tool(executable: $0, recommended: $0.path == best) }
    }

    /// The detected desktop apps for one provider; the one in Applications is recommended.
    public static func apps(_ detection: ProviderDetection, provider: Provider) -> [App] {
        let rows = detection.desktop_apps.filter { $0.provider == provider }.sorted { a, b in
            let (sa, sb) = (a.path.hasPrefix("/Applications/"), b.path.hasPrefix("/Applications/"))
            return sa != sb ? sa : a.path < b.path
        }
        return rows.enumerated().map { App(app: $0.element, recommended: $0.offset == 0) }
    }

    /// True when LarpCC already keeps its own copy for this provider.
    public static func hasManagedCopy(_ detection: ProviderDetection, provider: Provider) -> Bool {
        detection.executables.contains { $0.provider == provider && $0.install_kind == managedKind }
    }

    public static let managedKind = "managed"

    public static func howInstalled(_ kind: String) -> String {
        switch kind {
        case managedKind: return "Fresh copy managed by LarpCC"
        case "native": return "Official installer"
        case "homebrew": return "Installed with Homebrew"
        case "npm": return "Installed with npm"
        case "bun": return "Installed with Bun"
        default: return "Other installation"
        }
    }

    /// Plain wording for larp's bind refusal reasons. Unknown reasons get one fixed sentence;
    /// larp's own text is never shown.
    public static func plainReason(_ reason: String?) -> String {
        let text = reason?.lowercased() ?? ""
        if text.contains("writable") { return "Other users on this Mac can change this copy, so LarpCC won't use it." }
        if text.contains("does not exist") || text.contains("not found") { return "This copy is no longer there." }
        if text.contains("data directory") { return "This copy is inside LarpCC's own folder." }
        if text.contains("owner") || text.contains("owned") { return "This copy belongs to another user." }
        if text.contains("symlink") || text.contains("link") { return "This copy is reached through a link LarpCC can't check." }
        return "LarpCC can't confirm this copy is safe to use."
    }

    private static func identity(_ row: ProviderDetection.Executable) -> String {
        "\(row.identity.kind):\(row.identity.dev):\(row.identity.ino)"
    }

    private static func kindRank(_ kind: String) -> Int {
        [managedKind, "native", "homebrew", "npm", "bun"].firstIndex(of: kind) ?? 5
    }
}
