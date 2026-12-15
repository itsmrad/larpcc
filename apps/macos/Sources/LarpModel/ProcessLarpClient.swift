import Foundation

public actor ProcessLarpClient: LarpClient {
    private let transport: any CLITransport
    private var displayed: Snapshot?
    private var generation = 0
    private var verified = false
    /// The last `provider detect` result and its registry revision. The scan is slow, so it runs
    /// again only when the revision changes; a failed scan keeps the last existing accounts.
    private var detection: (revision: String, result: ProviderDetection)?
    private var rescan = false
    /// The app defers the slow installation scan (one version probe per copy found) out of
    /// the snapshot, so a launch or a change never waits for it; `runPendingDetection` runs it.
    private let deferDetection: Bool
    private var pendingDetection: String?
    private var failure: LarpFailure?
    private var lastStatus: Int32?
    private var lastCode: String?
    public func lastFailure() async -> LarpFailure? { failure }

    /// Runs `body` for one larp call and records how it failed, in fixed terms.
    private func recording<T>(_ command: String, _ body: () async throws -> T) async throws -> T {
        lastStatus = nil; lastCode = nil
        do {
            let value = try await body()
            failure = nil
            return value
        } catch {
            failure = LarpFailure(command: command, status: lastStatus, code: lastCode, error: LarpFailure.errorClass(error))
            throw error
        }
    }
    public func rescanOnNextSnapshot() async { rescan = true }
    // Packaging smoke check, without CLI execution or provider access.
    public static func validateBundledContract() throws {
        let bytes = Data(#"{"schema":1,"command":"version","ok":true,"revision":null,"data":{"version":"0.1.0"}}"#.utf8) + Data([10])
        _ = try CLIContract.decode(bytes, exit: 0)
    }
    public init(selected: SelectedLarp) {
        transport = ProcessTransport(selected: selected)
        deferDetection = true
    }

    /// The top-level help must be larp's, with its `cc` command. The first line is a description,
    /// so the usage line is matched wherever it is.
    static func identifiesLarp(help text: String) -> Bool {
        let lines = text.split(separator: "\n").map { $0.trimmingCharacters(in: .whitespaces) }
        return lines.contains { $0.hasPrefix("Usage: larp") }
            && (text.hasPrefix("Usage: larp cc") || lines.contains { $0 == "cc" || $0.hasPrefix("cc ") })
    }

    /// The handshake for the larp built into the app: it must speak this contract and report
    /// exactly the version the bundle recorded when it was built.
    public func verifyVersion(_ expected: String) async throws {
        try await recording("--version") {
            let output: ProcessOutput
            do {
                output = try await transport.run(["--version", "--json"], mutation: false)
            } catch let error as ClientError where [.invalidExecutable, .invalidResponse, .outputLimit].contains(error) {
                // The file changed or misbehaves. A timeout, a stop or a cancellation stays as it is.
                throw ClientError.embeddedLarpInvalid
            }
            lastStatus = output.status
            guard let envelope = try? CLIContract.decode(output.stdout, exit: output.status), envelope.ok,
                  envelope.command == "version", case let .version(version) = envelope.data,
                  version == expected else { throw ClientError.embeddedLarpInvalid }
        }
    }
    init(transport: any CLITransport, deferDetection: Bool = false) {
        self.transport = transport
        self.deferDetection = deferDetection
    }

    /// `command` is the envelope discriminator when it isn't the first two words (e.g. `mcp.import.scan`).
    private func request(_ path: [String], revision: String? = nil, mutation: Bool = false,
                         command: String? = nil,
                         progress: (@Sendable (InstallProgress) -> Void)? = nil,
                         zdotdir: String? = nil) async throws -> CLIEnvelope {
        // Diagnostics name the command words only: the discriminator when given (never a profile name).
        let words: [String] = command.map { ["cc"] + $0.split(separator: ".").map(String.init) } ?? (["cc"] + path.prefix(2))
        return try await recording(words.joined(separator: " ")) {
            try await send(path, revision: revision, mutation: mutation, command: command, progress: progress, zdotdir: zdotdir)
        }
    }

    private func send(_ path: [String], revision: String?, mutation: Bool, command: String? = nil,
                      progress: (@Sendable (InstallProgress) -> Void)? = nil, zdotdir: String? = nil) async throws -> CLIEnvelope {
        var argv = ["cc"] + path + ["--json"]
        if let revision { argv += ["--expected-revision", revision] }
        let result: ProcessOutput
        do {
            // Only `provider install --progress` may write to stderr, and only progress events.
            if let progress, path.starts(with: ["provider", "install"]), path.contains("--progress") {
                result = try await transport.run(argv, mutation: mutation, progress: progress)
            } else if let zdotdir, path.first == "shell-setup" {
                result = try await transport.run(argv, mutation: mutation, zdotdir: zdotdir)
            } else {
                result = try await transport.run(argv, mutation: mutation)
            }
            try Task.checkCancellation()
        } catch where mutation && (error is CancellationError || error as? ClientError == .timedOut) {
            // The CLI may have committed part of the change before it stopped.
            throw ClientError.outcomeUnknown
        } catch let error as ClientError where mutation && progress != nil && (error == .invalidResponse || error == .outputLimit) {
            // Bad progress output: the install itself ran to its end, so its outcome is unknown.
            throw ClientError.outcomeUnknown
        }
        lastStatus = result.status
        let e = try CLIContract.decode(result.stdout, exit: result.status)
        lastCode = e.error?.code
        let expected = command ?? path.prefix(2).joined(separator: ".")
        if !e.ok, e.command == "parse" {
            // Unknown command, or arguments this build rejects? Its own help tells them apart.
            throw await commandExists(path) ? ClientError.refused(code: "usage") : ClientError.unsupportedCommand
        }
        guard e.command == expected else { throw ClientError.invalidResponse }
        guard e.ok else {
            if e.error?.code == "conflict" {
                // Exit 2 is a rebind without --replace. Exit 1 is a stale revision, unless the
                // revision is unchanged: then registry state (aliases, shared items) blocks it.
                if result.status == 2 && ["app.bind", "provider.bind"].contains(expected) { throw ClientError.alreadyBound }
                if mutation, let revision, await currentRevision() == revision { throw ClientError.blocked(command: expected) }
            }
            throw Self.refusal(code: e.error?.code)
        }
        if let revision, path == ["mcp", "matrix"] || path == ["skills", "matrix"] || path == ["mcp", "list"] || path == ["skills", "list"] {
            guard e.revision == revision else { throw ClientError.conflict }
        }
        return e
    }

    private static func refusal(code: String?) -> ClientError {
        switch code {
        case "conflict": return .conflict
        case "qualification_pending": return .qualificationPending
        case "unsupported": return .unsupportedCommand
        case let code?: return .refused(code: code)
        case nil: return .operationRefused
        }
    }
    private func commandExists(_ path: [String]) async -> Bool {
        guard let output = try? await transport.run(["cc"] + path.prefix(2) + ["--help", "--json"], mutation: false),
              let e = try? CLIContract.decode(output.stdout, exit: output.status) else { return false }
        return e.ok && e.command == "help"
    }
    private func currentRevision() async -> String? {
        try? await request(["profile", "list"]).revision
    }
    /// Fixed text for known warning codes; otherwise the envelope's own safe message, bounded.
    static func warningText(code: String, message: String) -> String {
        switch code {
        case "keychain_retained":
            return "Keychain items and remote sign-in grants for this profile may remain. Remove them yourself if you no longer need them."
        default:
            let printable = message.unicodeScalars.filter { $0.properties.generalCategory != .control }
            return String(String.UnicodeScalarView(printable).prefix(200))
        }
    }
    public func snapshot() async throws -> Snapshot {
        generation += 1
        let token = generation
        displayed = nil
        if !verified {
            try await recording("--help") {
                let output = try await transport.run(["--help", "--json"], mutation: false)
                lastStatus = output.status
                let help = try CLIContract.decode(output.stdout, exit: output.status)
                guard help.command == "help", help.ok, case let .text(text) = help.data,
                      Self.identifiesLarp(help: text) else { throw ClientError.invalidResponse }
            }
            verified = true
        }
        let p = try await request(["profile", "list"])
        guard case let .profiles(profiles, unverifiedLaunch) = p.data, let revision = p.revision else { throw ClientError.invalidResponse }
        let providers = try await request(["provider", "list"], revision: revision)
        guard providers.revision == revision else { throw ClientError.conflict }
        guard case let .bindings(bindings) = providers.data else { throw ClientError.invalidResponse }
        let m = try await request(["mcp", "matrix"], revision: revision)
        let s = try await request(["skills", "matrix"], revision: revision)
        let list = try await request(["mcp", "list"], revision: revision)
        let skills = try await request(["skills", "list"], revision: revision)
        // Adopted default homes are listed only by `provider detect`.
        var externals = detection?.result.externalProfiles ?? []
        if deferDetection, !rescan, detection?.revision != revision {
            // Keep the last existing accounts for now; the scan runs after this snapshot is shown.
            pendingDetection = revision
        } else if detection?.revision != revision || rescan {
            rescan = false
            pendingDetection = nil
            do {
                let result = try await detect(revision: revision)
                detection = (revision, result)
                externals = result.externalProfiles
            } catch ClientError.timedOut, ClientError.commandUnavailable, ClientError.refused(code: "io") {
                // A slow or failed scan keeps the last list, so existing accounts don't vanish.
                // Anything else, such as an invalid response or a conflict, fails the snapshot.
            }
        }
        if !Set(externals.map(\.id)).isDisjoint(with: profiles.map(\.id))
            || !Set(externals.map(\.name)).isDisjoint(with: profiles.map(\.name)) {
            if detection?.revision == revision { throw ClientError.invalidResponse }
            externals = [] // A stale list that no longer fits.
        }
        guard case let .matrix(mcp) = m.data, case let .matrix(skill) = s.data,
              case let .mcp(metadata) = list.data, case let .skills(skillMetadata) = skills.data else { throw ClientError.invalidResponse }
        let columns = profiles.map { Column(id: $0.id, name: $0.name, provider: $0.provider) }
        guard mcp.profiles == columns, skill.profiles == columns,
              mcp.rows.map(\.name) == metadata.servers.map(\.name), skill.rows.map(\.name) == skillMetadata.skills.map(\.name) else { throw ClientError.invalidResponse }
        let ids = Set(profiles.map(\.id))
        for switches in metadata.servers.map(\.switches) + skillMetadata.skills.map(\.switches) {
            guard switches.allSatisfy({ ids.contains($0.profile_id) }) else { throw ClientError.invalidResponse }
        }
        func catalog(_ matrix: Matrix) -> [CatalogItem] {
            matrix.rows.map { row in CatalogItem(id: row.name, subtitle: "Local metadata only", profileIDs: Set(zip(columns, row.enabled).filter { $0.1 }.map { $0.0.id })) }
        }
        var state = Snapshot(revision: revision, profiles: profiles.map {
            Profile(id: $0.id, name: $0.name, provider: Provider(rawValue: $0.provider)!, cliEnabled: $0.surfaces.cli.enabled,
                    desktopEnabled: $0.surfaces.desktop.enabled,
                    needsAttention: Self.needsAttention($0), aliases: $0.aliases.map(\.name), displayFolder: $0.surfaces.cli.path,
                    desktopBinding: DesktopBinding(state: DesktopBinding.State(rawValue: $0.desktop_binding.state) ?? .invalid, displayPath: $0.desktop_binding.path,
                                                   detectedVersion: $0.desktop_binding.detected_version, recordedVersion: $0.desktop_binding.recorded_version),
                    recoverable: $0.state == "deleting",
                    desktopNeedsAttention: $0.surfaces.desktop.state != "ok" || $0.desktop_binding.state != "ok",
                    issues: Self.issues($0),
                    desktopAliases: Self.desktopAliases($0))
        }, servers: catalog(mcp), skills: catalog(skill), syncNewServers: metadata.sync_all,
           dataFolder: profiles.first.flatMap { Self.dataFolder(cliPath: $0.surfaces.cli.path, id: $0.id) },
           externalProfiles: externals, unverifiedLaunch: unverifiedLaunch)
        for entry in bindings {
            guard let provider = Provider(rawValue: entry.provider) else { throw ClientError.invalidResponse }
            if entry.surface == "cli", entry.binding.state == "ok" {
                state.boundProviders.insert(provider)
            }
            if entry.surface == "desktop" {
                state.desktopBindings[provider] = DesktopBinding(
                    state: DesktopBinding.State(rawValue: entry.binding.state) ?? .invalid,
                    displayPath: entry.binding.path, detectedVersion: entry.binding.detected_version,
                    recordedVersion: entry.binding.recorded_version)
            }
        }
        guard generation == token else { throw ClientError.staleSelection }
        try Task.checkCancellation()
        displayed = state
        return state
    }
    /// Runs the scan a deferred snapshot skipped. True when existing accounts changed, so the
    /// caller reads the snapshot again (the scan is then cached for that revision).
    public func runPendingDetection() async -> Bool {
        guard let revision = pendingDetection, displayed?.revision == revision else { return false }
        pendingDetection = nil
        let before = detection?.result.externalProfiles ?? []
        guard let result = try? await detect(revision: revision) else { return false }
        if detection == nil || detection?.revision != revision { detection = (revision, result) }
        return result.externalProfiles != before
    }

    public func detectProviders(revision: String?) async throws -> ProviderDetection {
        guard let revision, displayed?.revision == revision else { throw ClientError.staleSelection }
        if let detection, detection.revision == revision { return detection.result }
        let token = generation
        let result = try await detect(revision: revision)
        guard generation == token else { throw ClientError.conflict }
        detection = (revision, result)
        return result
    }

    /// The install receipt must describe the provider (and the kept version) that was asked for.
    static func installMessage(_ receipt: ManagedInstallReceipt, for action: LarpAction) throws -> String {
        guard case let .installProvider(provider, version) = action, receipt.install.provider == provider,
              version == nil || receipt.install.version == version else { throw ClientError.invalidResponse }
        return receipt.message
    }

    /// The profile as a whole needs attention. Desktop app state (an unbound or not yet
    /// qualified app) shows only on the desktop row, never here.
    static func needsAttention(_ p: WireProfile) -> Bool {
        p.state != "active" || p.surfaces.cli.state != "ok" || p.aliases.contains { $0.state != "ok" }
    }

    /// Aliases that open the desktop app (`alias add --desktop`).
    static func desktopAliases(_ p: WireProfile) -> Set<String> {
        Set(p.aliases.filter { $0.surface == "desktop" }.map(\.name))
    }

    /// Why a profile needs attention, in fixed terms. An interrupted delete has its own row.
    static func issues(_ p: WireProfile) -> [ProfileIssue] {
        var issues: [ProfileIssue] = []
        switch p.surfaces.cli.state {
        case "missing": issues.append(.folderMissing)
        case "unsafe": issues.append(.folderUnsafe)
        default: break
        }
        for alias in p.aliases {
            switch alias.state {
            case "ok": break
            case "incompatible": issues.append(.commandOutdated(alias.name))
            default: issues.append(.commandBroken(alias.name))
            }
        }
        return issues
    }

    /// `status NAME --json` (`status.account`) with both preconditions from the displayed snapshot.
    public func signInState(profileID: String, revision: String?) async throws -> SignInState {
        try await signInInfo(profileID: profileID, revision: revision).state
    }

    public func signInInfo(profileID: String, revision: String?) async throws -> SignInInfo {
        guard let revision, let state = displayed, state.revision == revision,
              let profile = state.profiles.first(where: { $0.id == profileID }) else { throw ClientError.staleSelection }
        let result = try await request(["status", profile.name, "--expected-profile-id", profileID], revision: revision,
                                       command: "status.account")
        guard case let .account(status) = result.data, status.profile.id == profileID else { throw ClientError.invalidResponse }
        return SignInInfo(state: SignInState(wire: status.account.state), email: status.account.email, plan: status.account.plan)
    }

    /// What could be imported from the user's existing setup (read only).
    public func importScan(_ kind: CatalogKind, revision: String?) async throws -> ImportScan {
        guard let revision, displayed?.revision == revision else { throw ClientError.staleSelection }
        let noun = kind == .skill ? "skills" : "mcp"
        let result = try await request([noun, "import", "--scan"], revision: revision, command: "\(noun).import.scan")
        guard result.revision == revision else { throw ClientError.conflict }
        guard case let .importScan(scan) = result.data else { throw ClientError.invalidResponse }
        return scan
    }

    /// The copies LarpCC keeps for a provider. Without `--yes` nothing is downloaded or contacted.
    public func managedVersions(_ provider: Provider, revision: String?) async throws -> ManagedVersions {
        guard let revision, displayed?.revision == revision else { throw ClientError.staleSelection }
        let result = try await request(["provider", "install", provider.rawValue, "--list-versions"],
                                       command: "provider.install.versions")
        guard case let .managedVersions(versions) = result.data, versions.provider == provider else { throw ClientError.invalidResponse }
        return versions
    }

    private func detect(revision: String) async throws -> ProviderDetection {
        let result = try await request(["provider", "detect"], revision: revision)
        guard result.revision == revision else { throw ClientError.conflict }
        guard case let .providerDetect(detection) = result.data else { throw ClientError.invalidResponse }
        return detection
    }

    /// Adopts each provider's default home in turn (`profile adopt <provider>`, never
    /// `--all-detected`), chaining the revision each change returns.
    private func adopt(_ providers: [Provider], revision: String) async throws -> String {
        var revision = revision, adopted: [String] = [], nameTaken: [Provider] = [], missing: [Provider] = []
        var notOwned: [Provider] = [], unsafe: [Provider] = [], alreadyAdded: [Provider] = []
        for provider in providers {
            do {
                let result = try await request(["profile", "adopt", provider.rawValue], revision: revision, mutation: true)
                // Strict mode adopts exactly the one provider asked for.
                guard case let .adopt(a) = result.data, let next = result.revision, a.adopted.count == 1,
                      a.adopted[0].provider == provider else { throw ClientError.invalidResponse }
                adopted += a.adopted.map(\.name)
                revision = next
            } catch ClientError.blocked(command: "profile.adopt") {
                // A conflict with the revision unchanged: already added, or its name is taken.
                let row = detection?.result.default_homes.first { $0.provider == provider }
                if row?.profile != nil { alreadyAdded.append(provider) } else { nameTaken.append(provider) }
            } catch ClientError.refused(code: "not_found") {
                missing.append(provider)
            } catch ClientError.refused(code: "not_owned") {
                notOwned.append(provider)
            } catch ClientError.refused(code: "unsafe_home") {
                unsafe.append(provider)
            } catch {
                guard !adopted.isEmpty else { throw error }
                return AdoptionText.message(adopted: adopted, nameTaken: nameTaken, missing: missing, notOwned: notOwned,
                                            unsafe: unsafe, alreadyAdded: alreadyAdded)
                    + " Refresh before trying again."
            }
        }
        return AdoptionText.message(adopted: adopted, nameTaken: nameTaken, missing: missing, notOwned: notOwned,
                                    unsafe: unsafe, alreadyAdded: alreadyAdded)
    }

    public func usage(source: UsageSource) async throws -> [String: UsageReport] {
        // LIVE asks each profile's official client, so it gets the longer bridge deadline.
        let output = try await transport.run(["cc", "usage", source == .live ? "--live" : "--local", "--json"],
                                             mutation: source == .live)
        try Task.checkCancellation()
        let envelope = try CLIContract.decode(output.stdout, exit: output.status)
        if envelope.command == "parse", !envelope.ok { throw ClientError.commandUnavailable }
        guard envelope.command == "usage" else { throw ClientError.invalidResponse }
        guard envelope.ok else { throw Self.refusal(code: envelope.error?.code) }
        guard case let .usage(usage) = envelope.data else { throw ClientError.invalidResponse }
        return try source == .live ? usage.liveReports() : usage.localReports()
    }
    /// Display-only: `<root>/profiles/<id>/cli` yields `<root>`. Never used as a path.
    static func dataFolder(cliPath: String, id: String) -> String? {
        let suffix = "/profiles/\(id)/cli"
        guard cliPath.hasSuffix(suffix), cliPath.count > suffix.count else { return nil }
        return String(cliPath.dropLast(suffix.count))
    }
    static func arguments(_ action: LarpAction, snapshot: Snapshot) throws -> [String] {
        func name(_ id: String) throws -> String {
            guard let p = snapshot.profiles.first(where: { $0.id == id }) else { throw ClientError.staleSelection }
            return p.name
        }
        // Existing accounts only take rename and forget; everything else stays with managed profiles.
        if let external = snapshot.externalProfiles.first(where: { $0.id == action.profileID }) {
            switch action {
            case let .renameProfile(_, new):
                guard LarpNames.isValidProfile(new) else { throw ClientError.invalidName }
                return ["profile", "rename", external.name, new]
            case .forget: return ["profile", "forget", external.name, "--yes"]
            default: throw ClientError.refused(code: "external_profile")
            }
        }
        func server(_ item: String) throws -> String {
            guard snapshot.servers.contains(where: { $0.id == item }) else { throw ClientError.staleSelection }
            return item
        }
        func skill(_ item: String) throws -> String {
            guard snapshot.skills.contains(where: { $0.id == item }) else { throw ClientError.staleSelection }
            return item
        }
        switch action {
        case let .addProfile(new, provider):
            guard LarpNames.isValidProfile(new) else { throw ClientError.invalidName }
            return ["profile", "add", new, "--provider", provider.rawValue]
        case let .renameProfile(id, new):
            guard LarpNames.isValidProfile(new) else { throw ClientError.invalidName }
            return ["profile", "rename", try name(id), new]
        case let .setSurface(id, surface, enabled): return ["profile", "surface", try name(id), surface == .cli ? "cli" : "desktop", enabled ? "on" : "off"]
        case let .delete(id): return ["profile", "delete", try name(id), "--yes"]
        case let .forget(id): return ["profile", "forget", try name(id), "--yes"]
        case let .recover(id): return ["profile", "recover", try name(id), "--yes"]
        case .migrate: return ["profile", "migrate"]
        case let .adopt(providers):
            guard let provider = providers.first, providers.count == 1 else { throw ClientError.invalidInput }
            return ["profile", "adopt", provider.rawValue]
        case let .open(id, surface):
            guard surface == .desktop else { throw ClientError.commandUnavailable }
            return ["app", "open", try name(id)]
        case let .bindApp(provider, path, version, replace):
            guard MCPInput.isAbsolutePath(path), path.hasSuffix(".app") else { throw ClientError.invalidInput }
            var argv = ["app", "bind", provider.rawValue, path]
            if let version {
                guard LarpNames.isVersionLabel(version) else { throw ClientError.invalidInput }
                argv += ["--version", version]
            }
            return replace ? argv + ["--replace"] : argv
        case let .bindProvider(provider, path, replace):
            guard MCPInput.isAbsolutePath(path) else { throw ClientError.invalidInput }
            return ["provider", "bind", provider.rawValue, path] + (replace ? ["--replace"] : [])
        case let .installProvider(provider, version):
            // The user confirmed this in the app, which is the consent `--yes` records. LarpCC
            // downloads the official release (or reuses `version` it already keeps), checks it
            // and uses it for every profile.
            if let version {
                guard ManagedVersions.isVersion(version) else { throw ClientError.invalidInput }
                return ["provider", "install", provider.rawValue, "--version", version, "--replace", "--yes"]
            }
            return ["provider", "install", provider.rawValue, "--replace", "--yes"]
        case let .importItems(kind, ids):
            guard !ids.isEmpty, ids.count <= 256, Set(ids).count == ids.count,
                  ids.allSatisfy({ ImportIDs.isValid($0, kind: kind) }) else { throw ClientError.invalidInput }
            return [kind == .skill ? "skills" : "mcp", "import"] + ids
        case let .setUnverifiedLaunch(on):
            return ["settings", "unverified-launch"] + (on ? ["on", "--yes"] : ["off"])
        case .shellSetup:
            return ["shell-setup", "zsh", "--apply", "--yes"]
        case .enableLiveUsage:
            return ["settings", "usage", "live", "on", "--acknowledge-risk"]
        case let .setUsageMode(source):
            return ["settings", "usage", "mode", source == .live ? "live" : "local"]
        case let .addAlias(alias, id, desktop, shadow):
            guard LarpNames.isValidAlias(alias, shadow: shadow) else { throw ClientError.invalidName }
            return ["alias", "add", alias, try name(id)] + (desktop ? ["--desktop"] : []) + (shadow ? ["--shadow"] : [])
        case let .removeAlias(alias):
            guard snapshot.profiles.contains(where: { $0.aliases.contains(alias) }) else { throw ClientError.staleSelection }
            return ["alias", "remove", alias]
        case let .addServer(new, transport):
            guard MCPInput.problem(name: new, transport: transport) == nil else { throw ClientError.invalidInput }
            switch transport {
            case let .command(path, args, envRefs):
                // `--arg=VALUE`: allowed values start with "--", which a parser would read as a flag.
                return ["mcp", "add", new, "--command", path] + args.map { "--arg=\($0)" } + envRefs.flatMap { ["--env-ref", $0] }
            case let .url(url, headers):
                return ["mcp", "add", new, "--url", url] + headers.flatMap { ["--header-ref", "\($0.header)=\($0.envVar)"] }
            }
        case let .removeServer(item): return ["mcp", "remove", try server(item)]
        case let .setServerForAll(item, enabled): return ["mcp", enabled ? "enable" : "disable", try server(item), "--all"]
        case let .setSyncNewServers(on): return ["mcp", "sync-all", on ? "on" : "off"]
        case .syncServers: return ["mcp", "sync"]
        case let .addSkill(path, new):
            guard LarpNames.isValid(new), MCPInput.isAbsolutePath(path) else { throw ClientError.invalidInput }
            return ["skills", "add", path, "--name", new]
        case let .removeSkill(item): return ["skills", "remove", try skill(item)]
        case .syncSkills: return ["skills", "sync"]
        case let .setCatalog(kind, item, id, enabled):
            return [kind == .mcp ? "mcp" : "skills", enabled ? "enable" : "disable", try kind == .mcp ? server(item) : skill(item), try name(id)]
        }
    }
    public func perform(_ action: LarpAction) async throws -> String {
        try await perform(action, progress: { _ in })
    }

    public func perform(_ action: LarpAction, progress: @escaping @Sendable (InstallProgress) -> Void) async throws -> String {
        guard let state = displayed, let revision = state.revision else { throw ClientError.staleSelection }
        if case let .adopt(providers) = action {
            guard !providers.isEmpty, Set(providers).count == providers.count else { throw ClientError.invalidInput }
            generation += 1
            displayed = nil
            return try await adopt(providers, revision: revision)
        }
        let args = try Self.arguments(action, snapshot: state)
        generation += 1
        let token = generation
        displayed = nil // One user intent consumes one snapshot; never retry after a conflict.
        let installing: Bool
        if case .installProvider = action { installing = true } else { installing = false }
        let shell: Bool
        if case .shellSetup = action { shell = true } else { shell = false }
        let result: CLIEnvelope
        do {
            // `shell-setup` edits ~/.zshrc, not the registry: no revision precondition.
            var zdotdir: String?
            if shell { zdotdir = await ShellEnvironment.zdotdir() }
            result = try await request(installing ? args + ["--progress"] : args, revision: shell ? nil : revision, mutation: true,
                                       command: shell ? "shell-setup" : nil, progress: installing ? progress : nil,
                                       zdotdir: zdotdir)
        } catch let error as ClientError where installing {
            // Install-specific wording for refusals that read oddly in general terms.
            switch error {
            case .refused(code: "busy"): throw ClientError.refused(code: "install_busy")
            case .refused(code: "not_found"): throw ClientError.refused(code: "install_not_found")
            case .unsupportedCommand: throw ClientError.refused(code: "install_unsupported")
            default: throw error
            }
        }
        guard token == generation else { throw ClientError.staleSelection }
        if case let .receipt(r) = result.data {
            // The receipt must describe the profile that was asked to open.
            guard case let .open(requested, _) = action, r.profile_id == requested,
                  state.profiles.contains(where: { $0.id == requested && $0.provider.rawValue == r.provider }) else { throw ClientError.invalidResponse }
            let app = r.provider == "claude" ? "Claude.app" : "ChatGPT.app"
            let opened = r.outcome == "focused" ? "\(app) for this profile was already open; LarpCC brought it to the front."
                : "Opened \(app) with this profile's own data folder."
            // Claude.app keeps each profile's data apart but shares its log files (Mac check).
            let logs = r.provider == "claude"
                ? " Claude.app keeps each profile's data separate, but its log files are shared with your normal Claude.app." : ""
            return (r.unverified == true ? opened + " Isolation isn't verified yet; if another account appears, sign in again." : opened) + logs
        }
        if case let .managedInstall(receipt) = result.data { return try Self.installMessage(receipt, for: action) }
        if case let .shellSetup(setup) = result.data {
            guard shell else { throw ClientError.invalidResponse }
            return setup.message
        }
        if case let .importResult(imports) = result.data {
            guard case let .importItems(kind, _) = action else { throw ClientError.invalidResponse }
            return imports.message(kind: kind)
        }
        if case let .mutation(m) = result.data, !m.warnings.isEmpty {
            return ([action.doneText] + m.warnings.map { Self.warningText(code: $0.code, message: $0.message) }).joined(separator: " ")
        }
        if case let .mutation(m) = result.data, !m.changed { return "Nothing to change." }
        return action.doneText
    }
}
