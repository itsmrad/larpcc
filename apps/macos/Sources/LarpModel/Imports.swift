import Foundation

/// `skills import --scan` / `mcp import --scan`: what LarpCC could import from the user's
/// existing setup. Display data only; no command, argument, URL or secret value is ever sent.
public struct ImportScan: Decodable, Sendable {
    public struct Source: Decodable, Sendable {
        public let id: String
        public let provider: Provider?
        public let path: String
        /// `ok`, `absent` or `refused`.
        public let state: String
        public let reason: String?

        public init(id: String, provider: Provider?, path: String, state: String, reason: String? = nil) {
            self.id = id; self.provider = provider; self.path = path; self.state = state; self.reason = reason
        }
    }

    public struct Item: Decodable, Sendable, Identifiable, Equatable {
        public let id: String
        public let source: String
        public let name: String?
        /// `new`, `imported`, `changed` or `unsupported`.
        public let state: String
        public let reason: String?
        /// MCP only: `stdio`, `http` or nil.
        public let transport: String?
        /// MCP only: true when an environment value must be added by the user.
        public let needs_setup: Bool?
        public let env_refs: [String]?
        public let header_refs: [String]?
        /// MCP only: the variables whose values LarpCC didn't copy; the user adds them.
        public let setup: [String]?
        /// Skills only.
        public let files: Int?

        public init(id: String, source: String, name: String?, state: String, reason: String?, transport: String? = nil,
                    needs_setup: Bool? = nil, env_refs: [String]? = nil, header_refs: [String]? = nil,
                    setup: [String]? = nil, files: Int? = nil) {
            self.id = id; self.source = source; self.name = name; self.state = state; self.reason = reason
            self.transport = transport; self.needs_setup = needs_setup; self.env_refs = env_refs
            self.header_refs = header_refs; self.setup = setup; self.files = files
        }

        /// Only new items can be imported; unsupported ones stay visible with their reason.
        public var importable: Bool { state == "new" }
        public var needsSecret: Bool { needs_setup == true && !(setup ?? []).isEmpty }
        public var displayName: String { name ?? "Unnamed item" }
    }

    public let sources: [Source]
    public let items: [Item]

    public init(sources: [Source], items: [Item]) { self.sources = sources; self.items = items }

    /// The items ticked by default: every new one.
    public var defaultSelection: Set<String> { Set(items.filter(\.importable).map(\.id)) }
}

/// Plain wording for import scans, in fixed text only.
public enum ImportText {
    /// Where an item came from, e.g. "From Claude Code".
    public static func source(_ id: String) -> String {
        switch id {
        case "claude": return "From Claude Code"
        case "codex": return "From Codex"
        case "agents": return "From your shared skills folder"
        default: return id.hasPrefix("project-") ? "From a project" : "From your setup"
        }
    }

    /// The row's status line.
    public static func status(_ item: ImportScan.Item, kind: CatalogKind) -> String {
        switch item.state {
        case "imported": return "Already in LarpCC"
        case "changed": return "LarpCC has a different \(kind == .skill ? "skill" : "server") with this name"
        case "unsupported": return "Not importable yet · " + reason(item.reason)
        default:
            if item.needsSecret {
                let names = (item.setup ?? []).joined(separator: ", ")
                return "Needs your secret after import: \(names)"
            }
            if kind == .mcp {
                return item.transport == "http" ? "Connects over the web" : "Runs a program on this Mac"
            }
            return item.files.map { "\($0) file\($0 == 1 ? "" : "s")" } ?? "Skill folder"
        }
    }

    public static func reason(_ code: String?) -> String {
        switch code {
        case "name": return "its name can't be used"
        case "collision": return "two items have this name"
        case "symlink": return "it's a link to another folder"
        case "not_directory": return "it isn't a folder"
        case "missing_skill_md": return "it has no SKILL.md"
        case "unsafe_path": return "it's in a place LarpCC can't check"
        case "too_large": return "it's too large"
        case "unreadable": return "it can't be read"
        case "transport": return "its connection type isn't supported"
        case "command_path": return "its program isn't a full path to a file on this Mac (for example a package-runner launcher)"
        case "args": return "it uses program arguments LarpCC doesn't allow yet"
        case "url": return "its web address isn't supported"
        case "literal_header", "bearer_token", "secret_literal": return "it has a secret written into its settings"
        case "option": return "it uses a setting LarpCC doesn't support"
        case "env_name": return "an environment variable name isn't valid"
        case "too_many_refs": return "it uses too many environment variables"
        default: return "it can't be read"
        }
    }

    /// A refused or missing source, for the scan footer.
    public static func sourceNote(_ source: ImportScan.Source) -> String? {
        guard source.state == "refused" else { return nil }
        return "Skipped \(source.path): LarpCC can't read it safely."
    }
}

/// `provider install P --list-versions` without `--yes`: the copies LarpCC already keeps.
/// Nothing is downloaded for this.
public struct ManagedVersions: Decodable, Sendable {
    public struct Version: Decodable, Sendable {
        public let version: String
        public let sources: [String]
        public let qualified: Bool
        public let installed: Bool
        public let bound: Bool
        public let path: String?
    }
    public let provider: Provider
    public let platform: String
    public let network: String
    public let recommended: String?
    public let recommended_qualified: Bool
    public let versions: [Version]

    public init(provider: Provider, versions: [Version], recommended: String? = nil, recommendedQualified: Bool = false) {
        self.provider = provider; platform = "sample"; network = "not_contacted"
        self.recommended = recommended; recommended_qualified = recommendedQualified; self.versions = versions
    }

    /// A managed version string (`1.2.3` or `1.2.3-pre.1`), as larp issues them.
    public static func isVersion(_ value: String) -> Bool {
        value.range(of: "^[0-9]{1,9}\\.[0-9]{1,9}\\.[0-9]{1,9}(-[0-9A-Za-z][0-9A-Za-z.-]*)?\\z", options: .regularExpression) != nil
            && value.count <= 64
    }

    /// Paths of the copies LarpCC keeps; detection lists them too, so choice lists drop them.
    public var paths: Set<String> { Set(versions.compactMap(\.path)) }

    /// The managed copy in use, if any.
    public var bound: Version? { versions.first { $0.bound && $0.installed } }
    /// The newest copy already on this Mac.
    public var newestInstalled: Version? { versions.first { $0.installed } }
}

extension ManagedVersions.Version {
    public init(version: String, qualified: Bool, installed: Bool, bound: Bool, path: String?) {
        self.version = version; sources = installed ? ["installed"] : []; self.qualified = qualified
        self.installed = installed; self.bound = bound; self.path = path
    }
}

/// `provider.install` data: the shared mutation receipt plus the copy it installed.
struct ManagedInstallReceipt: Decodable {
    struct Install: Decodable {
        let provider: Provider
        let version: String
        let qualified: Bool
        let already_installed: Bool
        let binding: String
    }
    let changed: Bool
    let profile_id: String?
    let name: String?
    let warnings: [Diagnostic]
    let install: Install

    /// What the user sees after installing.
    var message: String {
        let tool = install.provider == .claude ? "Claude Code" : "Codex"
        var text = install.already_installed
            ? "LarpCC's copy of \(tool) \(install.version) is now in use."
            : "LarpCC installed \(tool) \(install.version) and is now using it."
        if !install.qualified || warnings.contains(where: { $0.code == "not_qualified" }) {
            text += " This version isn't tested with LarpCC yet, so launching from LarpCC stays off for now."
        }
        if warnings.contains(where: { $0.code == "prerelease" }) { text += " It's a pre-release version." }
        return text
    }
}

/// `skills.import` / `mcp.import` data.
struct ImportResult: Decodable {
    struct Imported: Decodable { let id: String; let name: String; let needs_setup: Bool?; let setup: [String]? }
    struct Unchanged: Decodable { let id: String; let name: String }
    let imported: [Imported]
    let unchanged: [Unchanged]

    func message(kind: CatalogKind) -> String {
        let noun = kind == .skill ? "skill" : "server"
        var parts: [String] = []
        if imported.isEmpty { parts.append("Nothing new to import.") }
        else { parts.append("Imported \(imported.count) \(noun)\(imported.count == 1 ? "" : "s").") }
        if !unchanged.isEmpty { parts.append("\(unchanged.count) already in LarpCC.") }
        let setup = imported.filter { $0.needs_setup == true }
        if !setup.isEmpty {
            parts.append("Add your secret for \(setup.map(\.name).joined(separator: ", ")) before using \(setup.count == 1 ? "it" : "them").")
        }
        return parts.joined(separator: " ")
    }
}

public enum ImportIDs {
    /// larp takes at most 256 IDs per import.
    public static let batchSize = 256

    /// IDs in order, split into imports of at most `batchSize`.
    public static func batches(_ ids: [String], size: Int = batchSize) -> [[String]] {
        stride(from: 0, to: ids.count, by: max(size, 1)).map { Array(ids[$0..<min($0 + size, ids.count)]) }
    }

    /// Item IDs as the CLI issues them: `<source>:<name>` or `<source>:~<12 hex>`.
    public static func isValid(_ id: String, kind: CatalogKind) -> Bool {
        let source = kind == .skill ? "(claude|codex|agents)" : "(claude|codex|project-[0-9a-f]{12})"
        return id.range(of: "^\(source):(~[0-9a-f]{12}|[a-z][a-z0-9_-]{0,31})\\z", options: .regularExpression) != nil
    }
}
