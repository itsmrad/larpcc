import Foundation

// Presentation values, not a CLI wire contract. Paths are display-only.
public enum Provider: String, Sendable, CaseIterable, Decodable {
    case claude, codex
    public var title: String { rawValue.capitalized }
    public var symbol: String { self == .claude ? "sun.max" : "circle.hexagongrid" }
}

public enum Readiness: String, Sendable {
    case ready, attention, off
}

public struct Profile: Identifiable, Sendable, Equatable {
    public let id: String
    public var name: String
    public let provider: Provider
    public var cliEnabled: Bool
    public var desktopEnabled: Bool
    public var needsAttention: Bool
    public var aliases: [String]
    public var readiness: Readiness {
        if !cliEnabled && !desktopEnabled { return .off }
        return needsAttention ? .attention : .ready
    }
    public var displayFolder: String? = nil
    public var folder: String { displayFolder ?? "<root>/profiles/\(id)" }
    public var desktopBinding: DesktopBinding? = nil
    /// An interrupted delete left this profile in Larp's recovery state.
    public var recoverable = false
    /// The desktop app side needs attention (e.g. no app chosen yet). Shown only on the
    /// desktop row; it never marks the whole profile.
    public var desktopNeedsAttention = false
    /// What exactly needs attention, each with plain text and, where possible, a fix the app runs.
    public var issues: [ProfileIssue] = []
    /// The profile's terminal command (its first command alias); every mention in the app uses this.
    public var terminalCommand: String? { aliases.first { !desktopAliases.contains($0) } }
    /// Aliases made with `alias add --desktop` (they open the desktop app); kept as such by
    /// every repair and rename.
    public var desktopAliases: Set<String> = []
}

/// One thing about a profile that needs attention. Text is plain; no command to type.
public enum ProfileIssue: Sendable, Equatable {
    /// The command's launcher was made by an older LarpCC (larp changed with an app update).
    case commandOutdated(String)
    /// The command's file is missing or was changed outside LarpCC.
    case commandBroken(String)
    case folderMissing, folderUnsafe

    public var text: String {
        switch self {
        case let .commandOutdated(name):
            return "The terminal command “\(name)” was set up by an earlier LarpCC version. Update it so it uses this version."
        case let .commandBroken(name):
            return "The terminal command “\(name)” is missing or was changed outside LarpCC. Set it up again."
        case .folderMissing:
            return "This profile's folder is missing. Its sign-in and settings can't be used until it's back."
        case .folderUnsafe:
            return "This profile's folder can't be used safely: its owner or permissions changed."
        }
    }

    /// The fix the app runs, or nil when the user has to act outside LarpCC.
    public var fixTitle: String? {
        switch self {
        case .commandOutdated: return "Update Command"
        case .commandBroken: return "Set Up Again"
        case .folderMissing, .folderUnsafe: return nil
        }
    }

    /// The command a fix re-creates.
    public var command: String? {
        switch self {
        case let .commandOutdated(name), let .commandBroken(name): return name
        default: return nil
        }
    }
}

// Display-only desktop app binding metadata reported by Larp. Never a launch path.
public struct DesktopBinding: Sendable, Equatable {
    public enum State: String, Sendable { case unbound, ok, invalid }
    public let state: State
    public let displayPath: String?
    public let detectedVersion: String?
    public let recordedVersion: String?
}

public enum LarpNames {
    static let providerCommands = ["claude", "codex"]
    /// Profile, skill and MCP server names: `[a-z][a-z0-9_-]{0,31}`, not `larp` or a device name.
    public static func isValid(_ name: String) -> Bool { CLIContract.name(name) }
    /// Profiles also may not take a provider command name.
    public static func isValidProfile(_ name: String) -> Bool {
        CLIContract.name(name) && !providerCommands.contains(name)
    }
    /// A user's own desktop-app version note for `app bind --version`.
    public static func isVersionLabel(_ value: String) -> Bool {
        value.range(of: "^[A-Za-z0-9][A-Za-z0-9._+-]{0,31}\\z", options: .regularExpression) != nil
    }
    /// Alias names follow the profile-name grammar; `claude` and `codex` need `--shadow`.
    public static func isValidAlias(_ name: String, shadow: Bool = false) -> Bool {
        CLIContract.name(name) && (shadow || !providerCommands.contains(name))
    }
}

/// MCP server transport. Values are references only: env-var names, never secret literals.
public enum MCPTransport: Sendable, Equatable {
    case command(path: String, args: [String], envRefs: [String])
    case url(String, headerRefs: [HeaderRef])
}

public struct HeaderRef: Sendable, Equatable {
    public let header: String
    public let envVar: String
    public init(header: String, envVar: String) { self.header = header; self.envVar = envVar }
}

/// Mirrors the CLI's `mcp add` input rules so bad input is refused before any process runs.
public enum MCPInput {
    /// The only arguments the CLI accepts until a reviewed adapter amendment.
    public static let allowedArgs = ["--stdio", "--transport=stdio"]
    public static let maxRefs = 16

    public static func isEnvName(_ value: String) -> Bool {
        value.range(of: "^[A-Za-z_][A-Za-z0-9_]{0,63}\\z", options: .regularExpression) != nil
    }
    public static func isHeaderName(_ value: String) -> Bool {
        value.range(of: "^[A-Za-z0-9][A-Za-z0-9-]{0,63}\\z", options: .regularExpression) != nil
    }
    /// An absolute local path with no control characters.
    public static func isAbsolutePath(_ value: String) -> Bool {
        value.hasPrefix("/") && value.count <= 1024 && !value.unicodeScalars.contains { $0.properties.generalCategory == .control }
    }
    /// `https://host[:port]/mcp` or `/sse`, with no credentials, query or fragment.
    public static func isURL(_ value: String) -> Bool {
        guard let c = URLComponents(string: value), c.scheme == "https", let host = c.host, !host.isEmpty,
              !host.contains("%"), c.user == nil, c.password == nil, c.query == nil, c.fragment == nil,
              ["/mcp", "/sse"].contains(c.percentEncodedPath) else { return false }
        return true
    }
    /// A user-facing reason the input is refused, or nil when it is valid.
    public static func problem(name: String, transport: MCPTransport) -> String? {
        guard LarpNames.isValid(name) else { return "Use a lowercase name: letters, digits, - or _, up to 32 characters." }
        switch transport {
        case let .command(path, args, envRefs):
            guard isAbsolutePath(path) else { return "Choose the server program by its full path, starting with /." }
            guard args.allSatisfy(allowedArgs.contains), Set(args).count == args.count else { return "Only --stdio or --transport=stdio are allowed as arguments." }
            guard envRefs.count <= maxRefs, envRefs.allSatisfy(isEnvName) else { return "Environment references must be variable names like API_TOKEN." }
            guard Set(envRefs).count == envRefs.count else { return "Each environment reference may appear once." }
        case let .url(url, headers):
            guard isURL(url) else { return "Use an https URL ending in /mcp or /sse, without credentials, query or fragment." }
            guard headers.count <= maxRefs, headers.allSatisfy({ isHeaderName($0.header) && isEnvName($0.envVar) }) else {
                return "Headers need a header name and an environment variable name."
            }
            guard Set(headers.map { $0.header.lowercased() }).count == headers.count else { return "Each header may appear once." }
        }
        return nil
    }
}

public enum CatalogKind: Sendable { case mcp, skill }

public struct CatalogItem: Identifiable, Sendable, Equatable {
    public let id: String
    public let subtitle: String
    public var profileIDs: Set<String>
}

/// A provider's own default home that Larp records as a profile ("Existing account").
/// LarpCC can only rename it or remove it from LarpCC; it never changes that folder.
public struct ExternalProfile: Identifiable, Sendable, Equatable {
    public let id: String
    public var name: String
    public let provider: Provider
    /// The folder is no longer the one that was added; it must be removed and added again.
    public var drifted = false
    public init(id: String, name: String, provider: Provider, drifted: Bool = false) {
        self.id = id; self.name = name; self.provider = provider; self.drifted = drifted
    }
    public static let driftedText = "This account's folder has changed. Remove it from LarpCC and add it again."
}

public struct Snapshot: Sendable {
    public var revision: String? = nil
    public var profiles: [Profile]
    public var servers: [CatalogItem]
    public var skills: [CatalogItem]
    public var syncNewServers: Bool
    /// Display-only data folder derived from Larp metadata; nil when unknown.
    public var dataFolder: String? = nil
    public var boundProviders: Set<Provider> = []
    public var desktopBindings: [Provider: DesktopBinding] = [:]
    /// Adopted default homes, from `provider detect`; never part of `profiles`.
    public var externalProfiles: [ExternalProfile] = []
    /// The user turned on launching before isolation is verified (D66). Placeholder until the
    /// stage 29 CLI reports it; the app also remembers a successful opt-in for the session.
    public var unverifiedLaunch = false
    /// The name of a managed or external profile.
    public func profileName(_ id: String) -> String? {
        profiles.first { $0.id == id }?.name ?? externalProfiles.first { $0.id == id }?.name
    }
    public var enabledCount: Int { profiles.filter { $0.cliEnabled || $0.desktopEnabled }.count }
}

public enum Surface: Sendable { case cli, desktop }
public enum LarpAction: Sendable {
    case addProfile(name: String, provider: Provider)
    case renameProfile(profileID: String, newName: String)
    case setSurface(profileID: String, surface: Surface, enabled: Bool)
    case delete(profileID: String)
    case forget(profileID: String)
    case recover(profileID: String)
    case migrate
    case open(profileID: String, surface: Surface)
    case bindApp(provider: Provider, path: String, version: String?, replace: Bool)
    case bindProvider(provider: Provider, path: String, replace: Bool)
    /// `provider install <provider>`: LarpCC downloads, checks and keeps its own copy, then uses it.
    /// `version` reuses a copy LarpCC already keeps (`--version V`); nil asks larp to pick one.
    case installProvider(provider: Provider, version: String? = nil)
    /// `skills import ID…` / `mcp import ID…` for items from the matching import scan.
    case importItems(kind: CatalogKind, ids: [String])
    /// `settings unverified-launch on|off --yes` (D66): launch before isolation is verified.
    case setUnverifiedLaunch(Bool)
    /// `shell-setup zsh --apply --yes` (D67): one marked PATH block in ~/.zshrc, with a backup.
    case shellSetup
    /// `settings usage live on --acknowledge-risk` (stage 11 consent; admitted under D66).
    case enableLiveUsage
    /// `settings usage mode live|local`, installation-wide.
    case setUsageMode(UsageSource)
    case addAlias(name: String, profileID: String, desktop: Bool = false, shadow: Bool = false)
    case removeAlias(name: String)
    case addServer(name: String, transport: MCPTransport)
    case removeServer(name: String)
    case setServerForAll(name: String, enabled: Bool)
    case setSyncNewServers(Bool)
    case syncServers
    case addSkill(path: String, name: String)
    case removeSkill(name: String)
    case syncSkills
    case setCatalog(kind: CatalogKind, itemID: String, profileID: String, enabled: Bool)
    /// `profile adopt <provider>` for each confirmed provider, in order, under its default name.
    case adopt(providers: [Provider])
}

public enum ClientError: Error, LocalizedError, Sendable, Equatable {
    case staleSelection, commandUnavailable, qualificationPending, invalidResponse, invalidExecutable, timedOut, outputLimit, conflict, operationRefused, invalidName
    case invalidInput, unsupportedCommand, alreadyBound, skillInUse, outcomeUnknown, embeddedLarpInvalid
    /// The system stopped larp with a signal before it answered (e.g. a blocked or damaged file).
    case stopped
    /// A `conflict` with an unchanged revision: the registry state blocks the command.
    case blocked(command: String)
    /// A CLI error envelope, described by its stable code (the message is never shown).
    case refused(code: String)
    public var errorDescription: String? {
        switch self {
        case .invalidInput: return "Check the entered values. Nothing was changed."
        case .unsupportedCommand: return "This action is not supported by this larp yet. Nothing was changed."
        case .outcomeUnknown: return "LarpCC couldn't confirm whether this finished. Check the current state before trying again."
        case let .blocked(command):
            switch command {
            case "profile.forget": return "Larp can't forget this profile yet. Remove its command names and shared items first."
            case "profile.adopt": return "A profile with that name already exists; rename it to add your existing account."
            case "alias.add": return "A command with that name already exists on this Mac."
            case "skills.remove": return "Turn this skill off for every profile before removing it."
            default: return "Larp refused because existing items depend on this. Nothing was changed."
            }
        case .alreadyBound: return "An app is already bound. Turn on Replace to change it."
        case .skillInUse: return "Turn this skill off for every profile before removing it."
        case let .refused(code):
            switch code {
            case "busy": return "The profile is in use. Quit its sessions and try again."
            case "not_found": return "Larp couldn't find that item. Refresh and try again."
            case "unsafe_path": return "Larp refused an unsafe path."
            case "drift": return "Files changed outside larp. Repair them before trying again."
            case "secret_literal": return "Larp refused a value that may be a secret. Use an environment variable name instead."
            case "secret_reference": return "Larp can't use one of the referenced variables."
            case "too_large": return "The result would exceed larp's size limit."
            case "recovery_required": return "Larp needs to recover an interrupted operation first."
            case "io": return "Larp couldn't read or write its local files."
            case "corrupt": return "Larp's local metadata looks damaged."
            case "newer_schema": return "This data was written by a newer larp."
            case "exhausted": return "Larp has no IDs left for new profiles."
            case "confirmation_required": return "Larp needs confirmation for this action."
            case "usage": return "Larp rejected the request's arguments. Nothing was changed."
            case "external_profile": return "LarpCC doesn't change existing accounts."
            case "not_owned": return "That folder is owned by another user, so it can't be added."
            case "unsafe_home": return "LarpCC can't add that folder safely."
            case "install_busy": return "Another download of this tool is already running. Wait for it to finish, then try again."
            case "install_unsupported": return "LarpCC can't download and check this release here. Nothing was changed."
            case "install_not_found": return "That version isn't available from the publisher. Nothing was changed."
            case "offline": return "LarpCC can't reach the download server. Check your internet connection and try again. Nothing was changed."
            case "network": return "The download didn't finish. Try again. Nothing was changed."
            case "checksum_mismatch": return "The download didn't match the official checksum, so LarpCC discarded it. Nothing was changed."
            case "import_not_found": return "A selected item is no longer there. Scan again and choose again."
            case "import_unsupported": return "A selected item can't be imported. Scan again to see why."
            case "import_changed": return "LarpCC already has a different item with that name. Remove it first, then import again."
            case "import_duplicate": return "Two selected items have the same name. Choose only one of them."
            default: return "Larp refused the operation. Check local metadata and recovery state."
            }
        case .invalidName: return "Use a new lowercase name: letters, digits, - or _, up to 32 characters."
        case .invalidResponse: return "Larp returned an unsupported or invalid response."
        case .invalidExecutable: return "The larp file changed or isn't a usable larp build."
        case .embeddedLarpInvalid: return "LarpCC's built-in larp is missing or was changed. Reinstall LarpCC to fix it."
        case .stopped: return "macOS stopped larp before it answered. Reinstall LarpCC; if this keeps happening, copy the diagnostics."
        case .timedOut: return "larp took too long to answer. Refresh to try again."
        case .outputLimit: return "Larp exceeded the safe output limit."
        case .conflict: return "Registry changed. Review the refreshed snapshot and choose the action again."
        case .operationRefused: return "Larp refused the operation. Check local metadata and recovery state."
        case .staleSelection: return "This selection is no longer available. Refresh and try again."
        case .commandUnavailable: return "This larp command is unavailable."
        case .qualificationPending: return "Native launch qualification is pending. No app was opened."
        }
    }
}

public struct ProviderDetection: Decodable, Sendable {
    public struct Executable: Decodable, Sendable {
        public struct Identity: Decodable, Sendable {
            public let kind: String
            public let dev: String
            public let ino: String
        }

        public let provider: Provider
        public let path: String
        public let resolved_path: String
        public let identity: Identity
        public let size: String
        public let install_kind: String
        public let bindable: Bool
        public let bind_reason: String?
        public let qualified: Bool
        public let bound: Bool
        public let sha256: String?
        public let cdhash: String?
        public let version: String?
        public let version_diagnostic: String
    }

    public struct DesktopApp: Decodable, Sendable {
        public let provider: Provider
        public let path: String
        public let resolved_path: String
        public let bundle_id: String?
        public let version: String?
        public let code_requirement: String
    }

    // Skipped entries can name protected locations. Only surface the count.
    struct Skipped: Decodable, Sendable {}
    let skipped: [Skipped]
    public var skippedCount: Int { skipped.count }
    public let executables: [Executable]
    public let desktop_apps: [DesktopApp]
    public let limited: Bool

    /// A provider's own default home. Detection only checks that it exists; it reads nothing inside.
    public struct DefaultHome: Decodable, Sendable {
        public struct ProfileRef: Decodable, Sendable { public let id: String; public let name: String }
        public let provider: Provider
        public let path: String
        public let source: String
        public let present: Bool
        public let owner_matches: Bool?
        public let config_present: Bool?
        public let account: String
        /// Why larp won't adopt this home: relative_env, data_root_overlap, home_dir, shared_home or not_owned.
        public let refusal: String?
        public let adopted: Bool
        public let drifted: Bool
        public let profile: ProfileRef?
        /// A short fixed reason for a refusal; never the raw value.
        public var refusalText: String? {
            switch refusal {
            case nil: return nil
            case "relative_env": return "Path is relative"
            case "data_root_overlap": return "Overlaps LarpCC's data folder"
            case "home_dir": return "Is your home folder"
            case "shared_home": return "Shared with the other provider"
            case "not_owned": return "Owned by another user"
            default: return "Can't be added safely"
            }
        }
        /// The name `profile adopt <provider>` gives it.
        public var defaultName: String { "\(provider.rawValue)-default" }
    }
    public let default_homes: [DefaultHome]
    /// Homes setup may add: present, owned by this user, not adopted yet, and their default
    /// name free among `takenNames`. Nothing else is ever adopted.
    public func adoptableHomes(takenNames: Set<String>) -> [DefaultHome] {
        default_homes.filter {
            $0.present && !$0.adopted && $0.refusal == nil && !$0.drifted && $0.owner_matches == true
                && !takenNames.contains($0.defaultName)
        }
    }
    public var externalProfiles: [ExternalProfile] {
        default_homes.compactMap { home in
            home.profile.map { ExternalProfile(id: $0.id, name: $0.name, provider: home.provider, drifted: home.drifted) }
        }
    }
}

/// The message for a `profile adopt` result. `skipped` reasons: not_present, already_adopted, name_taken.
public enum AdoptionText {
    public static func alreadyAdded(_ provider: Provider) -> String {
        "Your existing \(provider.title) account is already added."
    }
    public static func nameTaken(_ provider: Provider) -> String {
        "A profile named \(provider.rawValue)-default already exists; rename it to add your existing account."
    }
    public static func message(adopted: [String], nameTaken: [Provider], missing: [Provider] = [],
                               notOwned: [Provider] = [], unsafe: [Provider] = [], alreadyAdded: [Provider] = []) -> String {
        var parts: [String] = []
        if !adopted.isEmpty {
            parts.append("Added existing account\(adopted.count == 1 ? "" : "s"): \(adopted.joined(separator: ", ")).")
        }
        parts += alreadyAdded.map { AdoptionText.alreadyAdded($0) }
        parts += nameTaken.map { AdoptionText.nameTaken($0) }
        parts += missing.map { "The \($0.title) default folder is no longer there." }
        parts += notOwned.map { "The \($0.title) default folder is owned by another user, so it can't be added." }
        parts += unsafe.map { "The \($0.title) default folder can't be added safely." }
        return parts.isEmpty ? "No existing accounts to add." : parts.joined(separator: " ")
    }
}

public protocol LarpClient: Sendable {
    func detectProviders(revision: String?) async throws -> ProviderDetection
    func snapshot() async throws -> Snapshot
    func perform(_ action: LarpAction) async throws -> String
    /// `perform` with progress events; only `installProvider` reports any.
    func perform(_ action: LarpAction, progress: @escaping @Sendable (InstallProgress) -> Void) async throws -> String
    /// Usage limits keyed by profile ID; profiles with no data are absent.
    func usage(source: UsageSource) async throws -> [String: UsageReport]
    /// Makes the next snapshot scan again instead of reusing cached discovery (an explicit Refresh).
    func rescanOnNextSnapshot() async
    /// The last larp call that failed, for "Copy Diagnostics".
    func lastFailure() async -> LarpFailure?
    /// What could be imported from the user's existing setup. Read only.
    func importScan(_ kind: CatalogKind, revision: String?) async throws -> ImportScan
    /// The copies LarpCC keeps for a provider. Read only; nothing is downloaded.
    func managedVersions(_ provider: Provider, revision: String?) async throws -> ManagedVersions
    /// A profile's sign-in state from the official client's status. Read only, never stored.
    func signInState(profileID: String, revision: String?) async throws -> SignInState
    /// The same, with the account email and plan when the official client reports them.
    func signInInfo(profileID: String, revision: String?) async throws -> SignInInfo
}

extension LarpClient {
    /// `perform` with progress events; only `installProvider` reports any.
    public func perform(_ action: LarpAction, progress: @escaping @Sendable (InstallProgress) -> Void) async throws -> String {
        try await perform(action)
    }
    public func importScan(_ kind: CatalogKind, revision: String?) async throws -> ImportScan { throw ClientError.unsupportedCommand }
    public func managedVersions(_ provider: Provider, revision: String?) async throws -> ManagedVersions { throw ClientError.unsupportedCommand }
    public func signInState(profileID: String, revision: String?) async throws -> SignInState { throw ClientError.unsupportedCommand }
    public func signInInfo(profileID: String, revision: String?) async throws -> SignInInfo {
        SignInInfo(state: try await signInState(profileID: profileID, revision: revision))
    }
}


/// What a failed larp call reported, in fixed terms only: the command words (never arguments
/// or paths), the exit status, the stable error code and the error class. No raw output.
public struct LarpFailure: Sendable, Equatable {
    public let command: String
    public let status: Int32?
    public let code: String?
    public let error: String

    public init(command: String, status: Int32?, code: String?, error: String) {
        self.command = command; self.status = status; self.code = code; self.error = error
    }

    public static func errorClass(_ error: Error) -> String {
        if let error = error as? ClientError { return String(describing: error) }
        return error is CancellationError ? "cancelled" : "other"
    }
}

#if DEBUG
// Sample mode has no filesystem, process, provider or network access. Debug builds only:
// release builds always use the larp built into the app.
public actor FixtureLarpClient: LarpClient {
    private var state: Snapshot
    private var providerPaths: [Provider: String] = [:]
    private var managedCopies: Set<Provider> = []
    /// Sample sign-ins: only "personal" starts signed in.
    private var signedIn: Set<String> = ["1"]
    private static func managedPath(_ provider: Provider) -> String { "/fixture/LarpCC/tools/\(provider.rawValue)/bin/\(provider.rawValue)" }
    private static let claudeApp = DesktopBinding(state: .ok, displayPath: "/Applications/Claude.app", detectedVersion: nil, recordedVersion: nil)
    private static let chatGPTApp = DesktopBinding(state: .unbound, displayPath: nil, detectedVersion: nil, recordedVersion: nil)
    /// Tests only: how long each change takes, so Stop can be exercised on sample data.
    private let performDelay: UInt64
    public init(performDelay: UInt64 = 0) {
        self.performDelay = performDelay
        let profiles = [
            Profile(id: "1", name: "personal", provider: .claude, cliEnabled: true, desktopEnabled: true,
                    needsAttention: false, aliases: ["claude-personal"], desktopBinding: Self.claudeApp),
            Profile(id: "2", name: "work", provider: .claude, cliEnabled: true, desktopEnabled: false,
                    needsAttention: true, aliases: ["work-agent", "review"], desktopBinding: Self.claudeApp,
                    issues: [.commandOutdated("work-agent")], desktopAliases: ["review"]),
            Profile(id: "3", name: "studio", provider: .codex, cliEnabled: true, desktopEnabled: true,
                    needsAttention: false, aliases: ["studio"], desktopBinding: Self.chatGPTApp),
            Profile(id: "4", name: "research", provider: .codex, cliEnabled: true, desktopEnabled: false,
                    needsAttention: true, aliases: [], desktopBinding: Self.chatGPTApp),
            Profile(id: "5", name: "sandbox", provider: .claude, cliEnabled: false, desktopEnabled: false,
                    needsAttention: false, aliases: [], desktopBinding: Self.claudeApp)
        ].sorted { $0.name < $1.name }
        state = Snapshot(profiles: profiles, servers: [
            CatalogItem(id: "documentation", subtitle: "HTTP · definition only", profileIDs: ["1", "2", "3", "4"]),
            CatalogItem(id: "local-tools", subtitle: "Standard IO · definition only", profileIDs: ["1", "3"]),
            CatalogItem(id: "project-search", subtitle: "Standard IO · definition only", profileIDs: ["2"])
        ], skills: [
            CatalogItem(id: "code-review", subtitle: "Shared skill · sample", profileIDs: ["1", "2", "3"]),
            CatalogItem(id: "writing", subtitle: "Shared skill · sample", profileIDs: ["1", "4"])
        ], syncNewServers: false, desktopBindings: [.claude: Self.claudeApp, .codex: Self.chatGPTApp],
           externalProfiles: [ExternalProfile(id: "9", name: "codex-default", provider: .codex)])
    }
    public func snapshot() async throws -> Snapshot { state }
    public func rescanOnNextSnapshot() async {}
    public func lastFailure() async -> LarpFailure? { nil }

    public func detectProviders(revision: String?) async throws -> ProviderDetection {
        guard revision == state.revision else { throw ClientError.conflict }
        var executables: [ProviderDetection.Executable] = [
            sampleExecutable(.claude, "/opt/homebrew/bin/claude", kind: "homebrew", reason: nil),
            sampleExecutable(.codex, "/usr/local/bin/codex", kind: "npm", reason: nil),
            sampleExecutable(.codex, "/fixture/shared/bin/codex", kind: "unknown", reason: "is writable by group or other users")
        ]
        executables.sort { $0.bound && !$1.bound }
        return ProviderDetection(
            skipped: [.init()],
            executables: executables,
            desktop_apps: [
                .init(provider: .claude, path: "/Applications/Claude.app", resolved_path: "/Applications/Claude.app",
                      bundle_id: nil, version: nil, code_requirement: "unavailable"),
                .init(provider: .codex, path: "/Applications/ChatGPT.app", resolved_path: "/Applications/ChatGPT.app",
                      bundle_id: nil, version: "1.2.3", code_requirement: "unavailable")
            ],
            limited: false,
            default_homes: Provider.allCases.map { provider in
                let external = state.externalProfiles.first { $0.provider == provider }
                return .init(provider: provider, path: "/Users/sample/.\(provider.rawValue)", source: "default", present: true,
                             owner_matches: true, config_present: provider == .claude ? true : nil, account: "unknown",
                             refusal: nil, adopted: external != nil, drifted: false,
                             profile: external.map { .init(id: $0.id, name: $0.name) })
            }
        )
    }

    private func sampleExecutable(_ provider: Provider, _ path: String, kind: String,
                                  reason: String?) -> ProviderDetection.Executable {
        .init(provider: provider, path: path, resolved_path: path,
              identity: .init(kind: "unix", dev: "1", ino: String(path.count)), size: "1024", install_kind: kind,
              bindable: reason == nil, bind_reason: reason, qualified: false, bound: providerPaths[provider] == path,
              sha256: nil, cdhash: nil, version: "unapproved", version_diagnostic: "version_unapproved")
    }

    public func signInState(profileID: String, revision: String?) async throws -> SignInState {
        guard revision == state.revision, state.profiles.contains(where: { $0.id == profileID }) else { throw ClientError.staleSelection }
        guard state.unverifiedLaunch else { return .notVerified }
        return signedIn.contains(profileID) ? .signedIn : .signedOut
    }

    public func managedVersions(_ provider: Provider, revision: String?) async throws -> ManagedVersions {
        guard revision == state.revision else { throw ClientError.conflict }
        guard managedCopies.contains(provider) else { return ManagedVersions(provider: provider, versions: []) }
        let path = Self.managedPath(provider)
        return ManagedVersions(provider: provider, versions: [
            .init(version: "1.0.0", qualified: false, installed: true, bound: providerPaths[provider] == path, path: path)
        ])
    }

    /// Sample sources: one usable skill, one already imported, one link that can't be imported;
    /// MCP: a web server, one that needs a secret, and an npx server that isn't importable yet.
    public func importScan(_ kind: CatalogKind, revision: String?) async throws -> ImportScan {
        guard revision == state.revision else { throw ClientError.conflict }
        func item(_ id: String, _ state: String, _ reason: String? = nil, transport: String? = nil,
                  setup: [String] = [], files: Int? = nil) -> ImportScan.Item {
            let name = String(id.split(separator: ":").last!)
            let existing = (kind == .skill ? self.state.skills : self.state.servers).contains { $0.id == name }
            let current = state == "new" && existing ? "imported" : state
            return .init(id: id, source: String(id.split(separator: ":").first!), name: name, state: current, reason: reason,
                         transport: kind == .mcp ? transport : nil, needs_setup: kind == .mcp ? !setup.isEmpty : nil,
                         env_refs: kind == .mcp ? setup : nil, header_refs: kind == .mcp ? [] : nil,
                         setup: kind == .mcp ? setup : nil, files: kind == .skill ? files : nil)
        }
        if kind == .skill {
            return ImportScan(sources: [.init(id: "claude", provider: .claude, path: "/Users/sample/.claude/skills", state: "ok"),
                                        .init(id: "codex", provider: .codex, path: "/Users/sample/.codex/skills", state: "absent"),
                                        .init(id: "agents", provider: nil, path: "/Users/sample/.agents/skills", state: "ok")],
                              items: [item("claude:brainstorm", "new", files: 2), item("claude:code-review", "new", files: 1),
                                      item("claude:linked", "unsupported", "symlink"),
                                      item("agents:pdf-tools", "new", files: 4)])
        }
        return ImportScan(sources: [.init(id: "claude", provider: .claude, path: "/Users/sample/.claude.json", state: "ok"),
                                    .init(id: "codex", provider: .codex, path: "/Users/sample/.codex/config.toml", state: "ok")],
                          items: [item("claude:docs", "new", transport: "http"),
                                  item("claude:search", "new", transport: "stdio", setup: ["SEARCH_API_KEY"]),
                                  item("claude:browser", "unsupported", "command_path", transport: "stdio"),
                                  item("codex:local-tools", "new", transport: "stdio")])
    }

    public func perform(_ action: LarpAction) async throws -> String {
        if performDelay > 0 { try await Task.sleep(nanoseconds: performDelay) }
        if let i = state.externalProfiles.firstIndex(where: { $0.id == action.profileID }) {
            // Existing accounts: only rename and remove from LarpCC.
            switch action {
            case let .renameProfile(_, newName):
                guard LarpNames.isValidProfile(newName) else { throw ClientError.invalidName }
                guard !state.profiles.contains(where: { $0.name == newName }),
                      !state.externalProfiles.contains(where: { $0.name == newName }) else { throw ClientError.refused(code: "conflict") }
                state.externalProfiles[i].name = newName
            case .forget: state.externalProfiles.remove(at: i)
            default: throw ClientError.refused(code: "external_profile")
            }
            return "Sample updated in memory. No files were changed."
        }
        func index(_ id: String) throws -> Int {
            guard let i = state.profiles.firstIndex(where: { $0.id == id }) else { throw ClientError.staleSelection }
            return i
        }
        func remove(_ id: String) {
            state.profiles.removeAll { $0.id == id }
            for i in state.servers.indices { state.servers[i].profileIDs.remove(id) }
            for i in state.skills.indices { state.skills[i].profileIDs.remove(id) }
        }
        func unusedName(_ name: String) throws {
            guard !state.profiles.contains(where: { $0.name == name }),
                  !state.externalProfiles.contains(where: { $0.name == name }) else { throw ClientError.refused(code: "conflict") }
        }
        switch action {
        case let .addProfile(name, provider):
            guard LarpNames.isValidProfile(name) else { throw ClientError.invalidName }
            try unusedName(name)
            let id = String((state.profiles.compactMap { UInt64($0.id) }.max() ?? 0) + 1)
            let binding = state.desktopBindings[provider]
                ?? DesktopBinding(state: .unbound, displayPath: nil, detectedVersion: nil, recordedVersion: nil)
            state.profiles.append(Profile(id: id, name: name, provider: provider, cliEnabled: true, desktopEnabled: false,
                                          needsAttention: false, aliases: [], desktopBinding: binding))
            state.profiles.sort { $0.name < $1.name }
            // New profiles inherit every stored skill, and every server when sync-all is on.
            for i in state.skills.indices { state.skills[i].profileIDs.insert(id) }
            if state.syncNewServers { for i in state.servers.indices { state.servers[i].profileIDs.insert(id) } }
        case let .renameProfile(id, newName):
            guard LarpNames.isValidProfile(newName) else { throw ClientError.invalidName }
            let i = try index(id)
            try unusedName(newName)
            state.profiles[i].name = newName
            state.profiles.sort { $0.name < $1.name }
        case let .setSurface(id, surface, enabled):
            let i = try index(id)
            switch surface {
            case .cli: state.profiles[i].cliEnabled = enabled
            case .desktop: state.profiles[i].desktopEnabled = enabled
            }
        case let .delete(id), let .forget(id):
            _ = try index(id)
            remove(id)
        case let .recover(id):
            let i = try index(id)
            state.profiles[i].recoverable = false
        case .migrate, .syncServers, .syncSkills:
            break
        case let .adopt(providers):
            var adopted: [String] = [], nameTaken: [Provider] = []
            for provider in providers where !state.externalProfiles.contains(where: { $0.provider == provider }) {
                let name = "\(provider.rawValue)-default"
                if state.profiles.contains(where: { $0.name == name }) { nameTaken.append(provider); continue }
                let ids = (state.profiles.map(\.id) + state.externalProfiles.map(\.id)).compactMap { UInt64($0) }
                state.externalProfiles.append(ExternalProfile(id: String((ids.max() ?? 0) + 1), name: name, provider: provider))
                adopted.append(name)
            }
            return AdoptionText.message(adopted: adopted, nameTaken: nameTaken)
        case let .bindProvider(provider, path, replace):
            guard MCPInput.isAbsolutePath(path) else { throw ClientError.invalidInput }
            if providerPaths[provider] != nil, !replace { throw ClientError.alreadyBound }
            providerPaths[provider] = path
            state.boundProviders.insert(provider)
        case let .installProvider(provider, _):
            // Sample only: nothing is downloaded. The new copy is kept and used at once.
            managedCopies.insert(provider)
            providerPaths[provider] = Self.managedPath(provider)
            state.boundProviders.insert(provider)
            return "Sample: a fresh \(provider.title) copy is ready. Nothing was downloaded."
        case let .setUnverifiedLaunch(on):
            state.unverifiedLaunch = on
            return on ? "Sample: launching before verification is on." : "Sample: launching before verification is off."
        case .shellSetup:
            return "Sample: no shell file was changed."
        case .enableLiveUsage, .setUsageMode:
            return "Sample: usage settings updated in memory."
        case let .importItems(kind, ids):
            let scan = try await importScan(kind, revision: state.revision)
            var added: [String] = []
            for id in ids {
                guard let item = scan.items.first(where: { $0.id == id }) else { throw ClientError.refused(code: "import_not_found") }
                guard item.importable, let name = item.name else { throw ClientError.refused(code: "import_unsupported") }
                added.append(name)
            }
            guard Set(added).count == added.count else { throw ClientError.refused(code: "import_duplicate") }
            let active = Set(state.profiles.filter(\.cliEnabled).map(\.id))
            for name in added {
                if kind == .skill {
                    state.skills.append(CatalogItem(id: name, subtitle: "Shared skill · sample", profileIDs: active))
                } else {
                    state.servers.append(CatalogItem(id: name, subtitle: "Imported · sample", profileIDs: state.syncNewServers ? active : []))
                }
            }
            state.skills.sort { $0.id < $1.id }; state.servers.sort { $0.id < $1.id }
            return "Sample: imported \(added.count) item\(added.count == 1 ? "" : "s") in memory. No files were changed."
        case let .open(id, _):
            _ = try index(id)
            throw ClientError.qualificationPending
        case let .bindApp(provider, path, version, replace):
            guard MCPInput.isAbsolutePath(path), path.hasSuffix(".app") else { throw ClientError.invalidInput }
            let current = state.desktopBindings[provider]
            if current?.state == .ok, !replace { throw ClientError.alreadyBound }
            let binding = DesktopBinding(state: .ok, displayPath: path, detectedVersion: nil, recordedVersion: version)
            state.desktopBindings[provider] = binding
            for i in state.profiles.indices where state.profiles[i].provider == provider { state.profiles[i].desktopBinding = binding }
        case let .addAlias(name, id, desktop, shadow):
            guard LarpNames.isValidAlias(name, shadow: shadow) else { throw ClientError.invalidName }
            let i = try index(id)
            guard !state.profiles.contains(where: { $0.aliases.contains(name) }) else { throw ClientError.operationRefused }
            state.profiles[i].aliases = (state.profiles[i].aliases + [name]).sorted()
            if desktop { state.profiles[i].desktopAliases.insert(name) }
            // A command set up again is current, like the CLI reports after `alias add`.
            state.profiles[i].issues.removeAll { $0.command == name }
            if state.profiles[i].issues.isEmpty { state.profiles[i].needsAttention = false }
        case let .removeAlias(name):
            guard let i = state.profiles.firstIndex(where: { $0.aliases.contains(name) }) else { throw ClientError.staleSelection }
            state.profiles[i].aliases.removeAll { $0 == name }
            state.profiles[i].desktopAliases.remove(name)
        case let .addServer(name, transport):
            guard MCPInput.problem(name: name, transport: transport) == nil else { throw ClientError.invalidInput }
            guard !state.servers.contains(where: { $0.id == name }) else { throw ClientError.refused(code: "conflict") }
            let subtitle: String
            switch transport {
            case let .command(_, _, envRefs): subtitle = "Standard IO" + (envRefs.isEmpty ? "" : " · \(envRefs.count) env ref\(envRefs.count == 1 ? "" : "s")")
            case let .url(_, headers): subtitle = "HTTP" + (headers.isEmpty ? "" : " · \(headers.count) header ref\(headers.count == 1 ? "" : "s")")
            }
            // New definitions start off unless sync-all is on.
            let on = state.syncNewServers ? Set(state.profiles.filter(\.cliEnabled).map(\.id)) : []
            state.servers.append(CatalogItem(id: name, subtitle: subtitle, profileIDs: on))
            state.servers.sort { $0.id < $1.id }
        case let .removeServer(name):
            guard state.servers.contains(where: { $0.id == name }) else { throw ClientError.staleSelection }
            state.servers.removeAll { $0.id == name }
        case let .setServerForAll(name, enabled):
            guard let i = state.servers.firstIndex(where: { $0.id == name }) else { throw ClientError.staleSelection }
            state.servers[i].profileIDs = enabled ? Set(state.profiles.map(\.id)) : []
        case let .setSyncNewServers(enabled):
            state.syncNewServers = enabled
            // Turning it on enables every current server for every active CLI profile.
            if enabled {
                let ids = Set(state.profiles.filter(\.cliEnabled).map(\.id))
                for i in state.servers.indices { state.servers[i].profileIDs.formUnion(ids) }
            }
        case let .addSkill(path, name):
            guard LarpNames.isValid(name), MCPInput.isAbsolutePath(path) else { throw ClientError.invalidInput }
            guard !state.skills.contains(where: { $0.id == name }) else { throw ClientError.refused(code: "conflict") }
            // New skills start on for every active CLI profile.
            state.skills.append(CatalogItem(id: name, subtitle: "Shared skill · sample",
                                            profileIDs: Set(state.profiles.filter(\.cliEnabled).map(\.id))))
            state.skills.sort { $0.id < $1.id }
        case let .removeSkill(name):
            guard let i = state.skills.firstIndex(where: { $0.id == name }) else { throw ClientError.staleSelection }
            guard state.skills[i].profileIDs.isEmpty else { throw ClientError.skillInUse }
            state.skills.remove(at: i)
        case let .setCatalog(kind, itemID, profileID, enabled):
            _ = try index(profileID)
            var items = kind == .mcp ? state.servers : state.skills
            guard let i = items.firstIndex(where: { $0.id == itemID }) else { throw ClientError.staleSelection }
            if enabled { items[i].profileIDs.insert(profileID) } else { items[i].profileIDs.remove(profileID) }
            if kind == .mcp { state.servers = items } else { state.skills = items }
        }
        return "Sample updated in memory. No files were changed."
    }
}
#endif

extension LarpAction {
    /// The profile a per-profile action targets, if any.
    var profileID: String? {
        switch self {
        case let .renameProfile(id, _), let .setSurface(id, _, _), let .delete(id), let .forget(id), let .recover(id),
             let .open(id, _), let .addAlias(_, id, _, _), let .setCatalog(_, _, id, _): return id
        default: return nil
        }
    }
}

extension LarpAction {
    /// The larp command words this action runs, for diagnostics (never its arguments or paths).
    public var commandWords: String {
        let words: String
        switch self {
        case .addProfile: words = "profile add"
        case .renameProfile: words = "profile rename"
        case .setSurface: words = "profile surface"
        case .delete: words = "profile delete"
        case .forget: words = "profile forget"
        case .recover: words = "profile recover"
        case .migrate: words = "profile migrate"
        case .adopt: words = "profile adopt"
        case .open: words = "app open"
        case .bindApp: words = "app bind"
        case .bindProvider: words = "provider bind"
        case .installProvider: words = "provider install"
        case let .importItems(kind, _): words = kind == .skill ? "skills import" : "mcp import"
        case .setUnverifiedLaunch: words = "settings unverified-launch"
        case .shellSetup: words = "shell-setup"
        case .enableLiveUsage: words = "settings usage"
        case .setUsageMode: words = "settings usage"
        case .addAlias: words = "alias add"
        case .removeAlias: words = "alias remove"
        case .addServer: words = "mcp add"
        case .removeServer: words = "mcp remove"
        case let .setServerForAll(_, enabled): words = enabled ? "mcp enable" : "mcp disable"
        case .setSyncNewServers: words = "mcp sync-all"
        case .syncServers: words = "mcp sync"
        case .addSkill: words = "skills add"
        case .removeSkill: words = "skills remove"
        case .syncSkills: words = "skills sync"
        case let .setCatalog(kind, _, _, enabled):
            words = (kind == .mcp ? "mcp " : "skills ") + (enabled ? "enable" : "disable")
        }
        return "cc " + words
    }
}

extension LarpAction {
    /// Plain text after a change succeeds. Nothing here claims anything about sign-in.
    public var doneText: String {
        switch self {
        case .addProfile: return "Profile created."
        case .renameProfile: return "Profile renamed."
        case .delete: return "Profile deleted."
        case .forget: return "Profile removed from LarpCC. Its folder stays on disk."
        case .recover: return "Finished deleting the profile."
        case .migrate: return "Profile folders updated."
        case .bindApp: return "Now using the chosen app."
        case .bindProvider: return "Now using the chosen copy."
        case .installProvider: return "The fresh copy is ready."
        case .addAlias: return "Terminal command added."
        case .removeAlias: return "Terminal command removed."
        case .addServer: return "Server added."
        case .removeServer: return "Server removed."
        case .syncServers: return "Server files updated."
        case .addSkill: return "Skill added."
        case .removeSkill: return "Skill removed."
        case .syncSkills: return "Skill links updated."
        case let .setUnverifiedLaunch(on): return on ? "Sign-in and launching are unlocked." : "Sign-in and launching are locked again."
        case .enableLiveUsage: return "Live usage is on."
        case .adopt, .importItems, .shellSetup, .open: return "Done."
        case .setSurface, .setServerForAll, .setSyncNewServers, .setCatalog, .setUsageMode: return "Saved."
        }
    }
}

