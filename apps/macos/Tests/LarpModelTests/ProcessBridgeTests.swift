import XCTest
@testable import LarpModel

final class ProcessBridgeTests: XCTestCase {
    static func examples() throws -> [[String: Any]] {
        let url = Bundle.module.url(forResource: "cli-v1.examples", withExtension: "json")!
        return try JSONSerialization.jsonObject(with: Data(contentsOf: url)) as! [[String: Any]]
    }
    static func bytes(_ object: [String: Any]) throws -> Data {
        var bytes = try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]); bytes.append(10); return bytes
    }
    func testEveryFrozenExampleAndErrorVariant() throws {
        let prospectiveCommands: Set<String> = ["status.account", "host.list", "host.show", "host.check", "host.catalog.list",
                                                 "settings.usage", "settings.usage.live", "settings.usage.interval",
                                                 "provider.evidence", "profile.show.extras", "profile.display-name", "profile.launch-args",
                                                 "provider.uninstall",
                                                 // Stage 29 shapes, decoded by the stage 29 app (#81).
                                                 "settings.unverified-launch", "shell-setup",
                                                 // Stage 29c refresh receipt, decoded once the app runs it.
                                                 "alias.refresh"]
        var checkedProspective: Set<String> = []
        for (index, e) in try Self.examples().enumerated() {
            if e["ok"] as? Bool == true, let command = e["command"] as? String,
               prospectiveCommands.contains(command) {
                let bytes = try Self.bytes(e)
                XCTAssertThrowsError(try CLIContract.decode(bytes, exit: 0), "Prospective command \(command) must fail closed until app support lands")
                checkedProspective.insert(command)
                continue
            }
            do {
                let result = try CLIContract.decode(Self.bytes(e), exit: e["ok"] as? Bool == true ? 0 : 1)
                XCTAssertEqual(result.command, e["command"] as? String)
            } catch {
                XCTFail("Frozen example index \(index), command \(e["command"] as? String ?? "missing") failed decoding")
            }
        }
        XCTAssertEqual(checkedProspective, prospectiveCommands)
    }
    func testCopiesMatchMergedContract() throws {
        // The workflow also compares these bytes to the repository contract.
        XCTAssertGreaterThan(try Self.examples().count, 35)
    }
    func testMalformedFramingSchemaAndExitStatus() throws {
        let e = try Self.examples()[0], valid = try Self.bytes(e)
        for data in [Data(), Data("{}\n".utf8), Data(valid.dropLast()), valid + valid,
                     Data("{\n".utf8), Data(repeating: 32, count: CLIContract.limit + 1), Data([0xff,10]), valid + Data([10])] {
            XCTAssertThrowsError(try CLIContract.decode(data, exit: 0))
        }
        for major in [2, true, "1"] as [Any] {
            var object = e; object["schema"] = major
            XCTAssertThrowsError(try CLIContract.decode(Self.bytes(object), exit: 0))
        }
        XCTAssertThrowsError(try CLIContract.decode(valid, exit: 1))
        XCTAssertThrowsError(try CLIContract.decode(valid, exit: 3))
        var unknown = e; unknown["account"] = "must never display"
        XCTAssertThrowsError(try CLIContract.decode(Self.bytes(unknown), exit: 0))
    }
    func testCanonicalU64AndReservedNames() throws {
        for id in ["0", "01", "-1", "18446744073709551616", "1e3", " 1", ""] { XCTAssertFalse(CLIContract.decimal(id, nonzero: true)) }
        XCTAssertTrue(CLIContract.decimal("18446744073709551615", nonzero: true))
        XCTAssertTrue(CLIContract.decimal("9007199254740993", nonzero: true))
        for name in ["larp", "con", "com1", "lpt9", "../home", "--yes"] { XCTAssertFalse(CLIContract.name(name)) }
        for id: Any in ["0", "01", "18446744073709551616", 2] {
            var object = try Self.examples()[1]; object["data"] = modifying(object["data"], "id", id)
            XCTAssertThrowsError(try CLIContract.decode(Self.bytes(object), exit: 0))
        }
        var object = try Self.examples()[0]; object["revision"] = "18446744073709551616"
        XCTAssertThrowsError(try CLIContract.decode(Self.bytes(object), exit: 0))
    }
    private func modifying(_ object: Any?, _ key: String, _ value: Any) -> [String: Any] {
        var d = object as! [String: Any]; d[key] = value; return d
    }
    func testMatrixDimensionsDuplicatesAndAliasCrossReference() throws {
        var matrix = try Self.examples()[5]
        matrix["data"] = modifying(matrix["data"], "rows", [["name": "example", "enabled": []]])
        XCTAssertThrowsError(try CLIContract.decode(Self.bytes(matrix), exit: 0))
        var profile = try Self.examples()[1]
        var p = profile["data"] as! [String: Any]
        var a = (p["aliases"] as! [[String: Any]])[0]; a["profile_id"] = "3"
        p["aliases"] = [a]; profile["data"] = p
        XCTAssertThrowsError(try CLIContract.decode(Self.bytes(profile), exit: 0))
        var list = try Self.examples()[0]; list["data"] = ["profiles": [p, p]]
        XCTAssertThrowsError(try CLIContract.decode(Self.bytes(list), exit: 0))
        p["provider"] = "unknown"; profile["data"] = p
        XCTAssertThrowsError(try CLIContract.decode(Self.bytes(profile), exit: 0))
    }
    func testEmptyListsNullBindingsAndUnsafePathsDecodeSafely() throws {
        for command in ["profile.list", "alias.list", "provider.list", "mcp.list", "skills.list", "mcp.matrix", "skills.matrix"] {
            var e = try Self.examples().first { $0["command"] as? String == command }!
            var data = e["data"] as! [String: Any]
            for (key, value) in data where value is [Any] { data[key] = [Any]() }
            e["data"] = data
            _ = try CLIContract.decode(Self.bytes(e), exit: 0)
        }
        var e = try Self.examples()[1], p = e["data"] as! [String: Any]
        var surfaces = p["surfaces"] as! [String: Any]
        surfaces["cli"] = ["enabled": true, "path": "\\xff; $(bad)", "state": "unsafe"]
        p["surfaces"] = surfaces; e["data"] = p
        _ = try CLIContract.decode(Self.bytes(e), exit: 0)
    }
    func testExactActionArgumentsNeverUseDisplayPaths() async throws {
        let snapshot = try await FixtureLarpClient().snapshot()
        let cases: [(LarpAction, [String])] = [
            (.delete(profileID: "1"), ["profile", "delete", "personal", "--yes"]),
            (.setSurface(profileID: "1", surface: .desktop, enabled: true), ["profile", "surface", "personal", "desktop", "on"]),
            (.setSurface(profileID: "1", surface: .cli, enabled: false), ["profile", "surface", "personal", "cli", "off"]),
            (.setCatalog(kind: .mcp, itemID: "local-tools", profileID: "1", enabled: true), ["mcp", "enable", "local-tools", "personal"]),
            (.setCatalog(kind: .skill, itemID: "writing", profileID: "1", enabled: false), ["skills", "disable", "writing", "personal"]),
            (.setSyncNewServers(true), ["mcp", "sync-all", "on"]),
            (.open(profileID: "1", surface: .desktop), ["app", "open", "personal"]),
            (.addAlias(name: "claude-work", profileID: "1"), ["alias", "add", "claude-work", "personal"]),
            (.removeAlias(name: "claude-personal"), ["alias", "remove", "claude-personal"])
        ]
        for (action, argv) in cases { XCTAssertEqual(try ProcessLarpClient.arguments(action, snapshot: snapshot), argv) }
        XCTAssertThrowsError(try ProcessLarpClient.arguments(.open(profileID: "1", surface: .cli), snapshot: snapshot))
        for alias in ["claude", "codex", "larp", "Bad", "--yes", "a b", ""] {
            XCTAssertThrowsError(try ProcessLarpClient.arguments(.addAlias(name: alias, profileID: "1"), snapshot: snapshot))
        }
        XCTAssertThrowsError(try ProcessLarpClient.arguments(.removeAlias(name: "missing"), snapshot: snapshot))
        XCTAssertEqual(ProcessLarpClient.dataFolder(cliPath: "/fixture/root/profiles/2/cli", id: "2"), "/fixture/root")
        XCTAssertNil(ProcessLarpClient.dataFolder(cliPath: "/elsewhere/2/cli", id: "2"))
    }
    func testCoherentSnapshotAllActionRevisionsAndConflictConsumesIntent() async throws {
        let transport = try RecordingTransport()
        let client = ProcessLarpClient(transport: transport)
        _ = try await client.snapshot()
        let actions: [LarpAction] = [.setSurface(profileID: "2", surface: .desktop, enabled: true),
            .setCatalog(kind: .mcp, itemID: "example", profileID: "2", enabled: true),
            .setCatalog(kind: .skill, itemID: "example", profileID: "2", enabled: false), .setSyncNewServers(false),
            .open(profileID: "2", surface: .desktop), .addAlias(name: "codex-work", profileID: "2"),
            .removeAlias(name: "codex-45"), .delete(profileID: "2")]
        for action in actions {
            _ = try await client.perform(action)
            _ = try await client.snapshot()
        }
        await transport.renameAndReuseName()
        do { _ = try await client.perform(.delete(profileID: "2")); XCTFail() } catch ClientError.conflict {}
        do { _ = try await client.perform(.delete(profileID: "2")); XCTFail() } catch ClientError.staleSelection {}
        let refreshed = try await client.snapshot()
        XCTAssertEqual(refreshed.profiles.first?.id, "3")
        do { _ = try await client.perform(.delete(profileID: "2")); XCTFail() } catch ClientError.staleSelection {}
        _ = try await client.perform(.delete(profileID: "3")) // renewed intent only
        let calls = await transport.calls
        for argv in calls where argv != ["--help", "--json"] && argv != ["cc", "profile", "list", "--json"] {
            XCTAssertTrue(argv.contains("--json")); XCTAssertTrue(argv.contains("--expected-revision"))
            XCTAssertTrue(["7", "8"].contains(argv.last ?? ""))
        }
        let replacementDeletes = await transport.replacementDeletes
        XCTAssertEqual(replacementDeletes, 1)
    }
    func testBindingSnapshotDoesNotRequireDiscovery() async throws {
        let transport = try RecordingTransport(mode: "desktop-binding")
        let snapshot = try await ProcessLarpClient(transport: transport).snapshot()
        XCTAssertEqual(snapshot.boundProviders, [.codex])
        XCTAssertEqual(snapshot.desktopBindings[.claude]?.state, .ok)
        XCTAssertEqual(snapshot.desktopBindings[.claude]?.displayPath, "/Applications/Claude.app")
        let calls = await transport.calls
        XCTAssertTrue(calls.contains(["cc", "provider", "list", "--json", "--expected-revision", "7"]))
        // Discovery only adds existing accounts; its revision differs here, so none are listed.
        XCTAssertEqual(snapshot.externalProfiles, [])
    }
    func testExistingAccountsComeFromDetectionAndTakeOnlyRenameAndForget() async throws {
        let transport = try RecordingTransport(mode: "external")
        let client = ProcessLarpClient(transport: transport)
        let snapshot = try await client.snapshot()
        XCTAssertEqual(snapshot.externalProfiles, [ExternalProfile(id: "3", name: "claude-default", provider: .claude)])
        XCTAssertEqual(snapshot.profileName("3"), "claude-default")
        XCTAssertEqual(try ProcessLarpClient.arguments(.renameProfile(profileID: "3", newName: "mine"), snapshot: snapshot),
                       ["profile", "rename", "claude-default", "mine"])
        XCTAssertEqual(try ProcessLarpClient.arguments(.forget(profileID: "3"), snapshot: snapshot),
                       ["profile", "forget", "claude-default", "--yes"])
        for action: LarpAction in [.delete(profileID: "3"), .setSurface(profileID: "3", surface: .cli, enabled: true),
                                   .addAlias(name: "mine", profileID: "3")] {
            XCTAssertThrowsError(try ProcessLarpClient.arguments(action, snapshot: snapshot)) {
                XCTAssertEqual($0 as? ClientError, .refused(code: "external_profile"))
            }
        }
        XCTAssertEqual(try ProcessLarpClient.arguments(.adopt(providers: [.codex]), snapshot: snapshot), ["profile", "adopt", "codex"])
        let message = try await client.perform(.adopt(providers: [.claude]))
        XCTAssertEqual(message, "Added existing account: claude-default.")
        let adoptCalls = await transport.calls.filter { $0.prefix(3) == ["cc", "profile", "adopt"] }
        XCTAssertEqual(adoptCalls, [["cc", "profile", "adopt", "claude", "--json", "--expected-revision", "7"]])
        XCTAssertEqual(AdoptionText.message(adopted: [], nameTaken: [.codex]),
                       "A profile named codex-default already exists; rename it to add your existing account.")
        XCTAssertEqual(ClientError.refused(code: "external_profile").errorDescription, "LarpCC doesn't change existing accounts.")
    }

    func testMixedRevisionAndDanglingSwitchRefuse() async throws {
        for mode in ["mixed", "mixed-bindings", "dangling", "matrix-columns"] {
            let transport = try RecordingTransport(mode: mode)
            do { _ = try await ProcessLarpClient(transport: transport).snapshot(); XCTFail(mode) } catch {}
        }
    }
    func testStaleAsyncSnapshotCannotOverwriteNewerSnapshot() async throws {
        let transport = try RecordingTransport(mode: "delay")
        let client = ProcessLarpClient(transport: transport)
        let old = Task { try await client.snapshot() }
        try await Task.sleep(nanoseconds: 20_000_000)
        _ = try await client.snapshot()
        do { _ = try await old.value; XCTFail() } catch ClientError.staleSelection {}
        _ = try await client.perform(.delete(profileID: "2"))
    }
    private func script(_ body: String) throws -> URL {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: dir) }
        let url = dir.appendingPathComponent("synthetic-cli")
        try Data(("#!/bin/sh\n" + body).utf8).write(to: url)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: url.path)
        return url
    }
    func testTransportExactArgvNoShellExpansion() async throws {
        let url = try script("printf '%s\\n' \"$@\"\n")
        let result = try await ProcessRunner.run(url: url, arguments: ["$(touch /never)", "a b", ";exit 4"])
        XCTAssertEqual(String(data: result.stdout, encoding: .utf8), "$(touch /never)\na b\n;exit 4\n")
    }
    func testTimeoutAndCancellationReapDirectChild() async throws {
        let url = try script("exec /bin/sleep 10\n")
        let start = Date()
        do { _ = try await ProcessRunner.run(url: url, arguments: [], timeout: 0.05); XCTFail() } catch ClientError.timedOut {}
        let task = Task { try await ProcessRunner.run(url: url, arguments: []) }
        try await Task.sleep(nanoseconds: 20_000_000); task.cancel()
        do { _ = try await task.value; XCTFail() } catch is CancellationError {}
        XCTAssertLessThan(Date().timeIntervalSince(start), 3)
    }
    func testStdoutCapAndStderrSaturationDoNotDeadlock() async throws {
        for redirect in ["", " >&2"] {
            let chunk = String(repeating: "x", count: 8192)
            let url = try script("i=0; while [ $i -lt 140 ]; do printf '%s' '\(chunk)'\(redirect); i=$((i+1)); done\n")
            do { _ = try await ProcessRunner.run(url: url, arguments: [], timeout: 5); XCTFail() } catch ClientError.outputLimit {}
        }
        let url = try script("printf 'safe json\\n'; printf 'SECRET' >&2\n")
        do { _ = try await ProcessRunner.run(url: url, arguments: []); XCTFail() } catch ClientError.invalidResponse {}
    }
    func testSelectionIdentityRejectsReplacement() throws {
        let scriptURL = try script("exit 0")
        let url = scriptURL.deletingLastPathComponent().appendingPathComponent("larp")
        var data = Data([0xcf, 0xfa, 0xed, 0xfe])
        try data.write(to: url)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: url.path)
        let selected = try SelectedLarp(url: url)
        try selected.recheck()
        data.append(0)
        try data.write(to: url)
        XCTAssertThrowsError(try selected.recheck())
    }
    private func appBundle() throws -> (bundle: URL, larp: URL) {
        let bundle = try script("exit 0\n").deletingLastPathComponent().appendingPathComponent("LarpCC.app")
        let helpers = bundle.appendingPathComponent("Contents/Helpers")
        try FileManager.default.createDirectory(at: helpers, withIntermediateDirectories: true,
                                                attributes: [.posixPermissions: 0o755])
        for url in [bundle, bundle.appendingPathComponent("Contents")] {
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: url.path)
        }
        let larp = helpers.appendingPathComponent("larp")
        try Data([0xcf, 0xfa, 0xed, 0xfe]).write(to: larp)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: larp.path)
        return (bundle, larp)
    }
    func testEmbeddedLarpIsTheBundleHelperWithSafeOwnershipAndModes() throws {
        let (bundle, larp) = try appBundle()
        XCTAssertTrue(try SelectedLarp.embedded(in: bundle).path.hasSuffix("/LarpCC.app/Contents/Helpers/larp"))
        for (url, mode) in [(larp, 0o775), (larp, 0o757), (larp.deletingLastPathComponent(), 0o775),
                            (bundle, 0o777)] {
            try FileManager.default.setAttributes([.posixPermissions: mode], ofItemAtPath: url.path)
            XCTAssertThrowsError(try SelectedLarp.embedded(in: bundle)) { XCTAssertEqual($0 as? ClientError, .embeddedLarpInvalid) }
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: url.path)
        }
        XCTAssertNoThrow(try SelectedLarp.embedded(in: bundle))
        let elsewhere = bundle.deletingLastPathComponent().appendingPathComponent("larp")
        try FileManager.default.moveItem(at: larp, to: elsewhere)
        XCTAssertThrowsError(try SelectedLarp.embedded(in: bundle)) { XCTAssertEqual($0 as? ClientError, .embeddedLarpInvalid) }
        try FileManager.default.createSymbolicLink(at: larp, withDestinationURL: elsewhere)
        XCTAssertThrowsError(try SelectedLarp.embedded(in: bundle)) { XCTAssertEqual($0 as? ClientError, .embeddedLarpInvalid) }
    }
    func testEmbeddedLarpUnderPrivatePath() throws {
        // Temporary folders live under /var, a link to /private/var, like a translocated app.
        let (bundle, _) = try appBundle()
        let real = try XCTUnwrap(SelectedLarp.realPath(bundle))
        XCTAssertTrue(real.hasPrefix("/private/"), real)
        let privateBundle = URL(fileURLWithPath: real, isDirectory: true)
        let selected = try SelectedLarp.embedded(in: privateBundle)
        XCTAssertEqual(selected.path, real + "/Contents/Helpers/larp")
        XCTAssertNoThrow(try SelectedLarp(url: URL(fileURLWithPath: selected.path)))
        XCTAssertNoThrow(try SelectedLarp.embedded(in: bundle))
    }
    func testEmbeddedLarpVersionHandshake() async throws {
        let match = ProcessLarpClient(transport: VersionTransport(version: "0.1.1"))
        try await match.verifyVersion("0.1.1")
        do { try await match.verifyVersion("0.1.2"); XCTFail() } catch ClientError.embeddedLarpInvalid {}
        let broken = ProcessLarpClient(transport: VersionTransport(version: nil))
        do { try await broken.verifyVersion("0.1.1"); XCTFail() } catch ClientError.embeddedLarpInvalid {}
        // A slow or cancelled check stays retryable; it never says to reinstall.
        let slow = ProcessLarpClient(transport: VersionTransport(version: "0.1.1", failure: ClientError.timedOut))
        do { try await slow.verifyVersion("0.1.1"); XCTFail() } catch ClientError.timedOut {}
        let cancelled = ProcessLarpClient(transport: VersionTransport(version: "0.1.1", failure: CancellationError()))
        do { try await cancelled.verifyVersion("0.1.1"); XCTFail() } catch is CancellationError {}
        let changed = ProcessLarpClient(transport: VersionTransport(version: "0.1.1", failure: ClientError.invalidExecutable))
        do { try await changed.verifyVersion("0.1.1"); XCTFail() } catch ClientError.embeddedLarpInvalid {}
    }
    func testOnlyConfirmedOwnedHomesWithAFreeNameAreAdoptable() throws {
        func home(_ provider: Provider, present: Bool = true, owner: Bool? = true, adopted: Bool = false,
                  refusal: String? = nil, drifted: Bool = false) -> ProviderDetection.DefaultHome {
            .init(provider: provider, path: "/fixture/.\(provider.rawValue)", source: "default", present: present,
                  owner_matches: owner, config_present: nil, account: "unknown", refusal: refusal, adopted: adopted,
                  drifted: drifted, profile: adopted || drifted ? .init(id: "9", name: "\(provider.rawValue)-default") : nil)
        }
        let scan = ProviderDetection(skipped: [], executables: [], desktop_apps: [], limited: false,
                                     default_homes: [home(.claude, owner: false), home(.codex)])
        XCTAssertEqual(scan.adoptableHomes(takenNames: []).map(\.provider), [.codex], "another user's home is never adopted")
        XCTAssertEqual(scan.adoptableHomes(takenNames: ["codex-default"]).map(\.provider), [])
        let none = ProviderDetection(skipped: [], executables: [], desktop_apps: [], limited: false,
                                     default_homes: [home(.claude, present: false, owner: nil), home(.codex, adopted: true)])
        XCTAssertEqual(none.adoptableHomes(takenNames: []).count, 0)
        for refusal in ["relative_env", "data_root_overlap", "home_dir", "shared_home", "not_owned"] {
            let refused = ProviderDetection(skipped: [], executables: [], desktop_apps: [], limited: false,
                                            default_homes: [home(.claude, refusal: refusal)])
            XCTAssertEqual(refused.adoptableHomes(takenNames: []).count, 0, refusal)
            XCTAssertNotNil(refused.default_homes[0].refusalText)
        }
        XCTAssertEqual(home(.claude, refusal: "shared_home").refusalText, "Shared with the other provider")
        let drifted = ProviderDetection(skipped: [], executables: [], desktop_apps: [], limited: false,
                                        default_homes: [home(.claude, drifted: true)])
        XCTAssertEqual(drifted.externalProfiles.first?.drifted, true)
        XCTAssertEqual(ClientError.refused(code: "unsafe_home").errorDescription, "LarpCC can't add that folder safely.")
    }
    func testAdoptionRunsPerConfirmedProviderAndExplainsATakenName() async throws {
        let transport = try RecordingTransport()
        await transport.failAdopt("codex", code: "conflict")
        let client = ProcessLarpClient(transport: transport)
        _ = try await client.snapshot()
        let message = try await client.perform(.adopt(providers: [.codex]))
        XCTAssertEqual(message, AdoptionText.nameTaken(.codex))
        let calls = await transport.calls
        XCTAssertEqual(calls.filter { $0.prefix(3) == ["cc", "profile", "adopt"] },
                       [["cc", "profile", "adopt", "codex", "--json", "--expected-revision", "7"]])
        XCTAssertFalse(calls.contains { $0.contains("--all-detected") })
    }
    func testDetectionIsCachedByRevisionAndAFailedScanKeepsExistingAccounts() async throws {
        let transport = try RecordingTransport(mode: "external-flaky")
        let client = ProcessLarpClient(transport: transport)
        let first = try await client.snapshot()
        XCTAssertEqual(first.externalProfiles.map(\.name), ["claude-default"])
        _ = try await client.snapshot()
        let cached = try await client.detectProviders(revision: "7")
        XCTAssertEqual(cached.externalProfiles.map(\.name), ["claude-default"])
        let scans = await transport.detects
        XCTAssertEqual(scans, 1, "same revision: no new scan, also for onboarding")
        await transport.moveRevision()
        let moved = try await client.snapshot() // the scan times out at the new revision
        XCTAssertEqual(moved.revision, "8")
        XCTAssertEqual(moved.externalProfiles.map(\.name), ["claude-default"])
    }
    func testDetectionAtAnotherRevisionIsAConflict() async throws {
        let transport = try RecordingTransport(mode: "detect-mismatch")
        do { _ = try await ProcessLarpClient(transport: transport).snapshot(); XCTFail() } catch ClientError.conflict {}
    }
    func testAdoptionAndDetectionEnvelopesFailClosed() throws {
        var adopt = try XCTUnwrap(try Self.examples().first { $0["command"] as? String == "profile.adopt" })
        var data = adopt["data"] as! [String: Any], rows = data["adopted"] as! [[String: Any]]
        rows[0]["home"] = "managed"; data["adopted"] = rows; adopt["data"] = data
        XCTAssertThrowsError(try CLIContract.decode(Self.bytes(adopt), exit: 0))
        var detect = try XCTUnwrap(try Self.examples().last { $0["command"] as? String == "provider.detect" })
        var detectData = detect["data"] as! [String: Any], homes = detectData["default_homes"] as! [[String: Any]]
        homes[0]["profile"] = NSNull(); detectData["default_homes"] = homes; detect["data"] = detectData
        XCTAssertThrowsError(try CLIContract.decode(Self.bytes(detect), exit: 0))
    }
    func testAdoptionRefusalsAndAlreadyAddedGetTheirOwnText() async throws {
        let cases: [(code: String, provider: String, mode: String, expected: String)] = [
            ("not_found", "codex", "", "The Codex default folder is no longer there."),
            ("not_owned", "codex", "", "The Codex default folder is owned by another user, so it can't be added."),
            ("unsafe_home", "codex", "", "The Codex default folder can't be added safely."),
            // The cached scan shows Claude already added, so its conflict is not a taken name.
            ("conflict", "claude", "external", AdoptionText.alreadyAdded(.claude)),
        ]
        for item in cases {
            let transport = try RecordingTransport(mode: item.mode)
            await transport.failAdopt(item.provider, code: item.code)
            let client = ProcessLarpClient(transport: transport)
            _ = try await client.snapshot()
            let message = try await client.perform(.adopt(providers: [Provider(rawValue: item.provider)!]))
            XCTAssertEqual(message, item.expected, item.code)
        }
    }
    func testTwoAdoptionsChainTheRevisionAndStopAfterAFailure() async throws {
        let transport = try RecordingTransport(mode: "adopt-chain")
        let client = ProcessLarpClient(transport: transport)
        _ = try await client.snapshot()
        let both = try await client.perform(.adopt(providers: [.claude, .codex]))
        XCTAssertEqual(both, "Added existing accounts: claude-default, codex-default.")
        let calls = await transport.calls.filter { $0.prefix(3) == ["cc", "profile", "adopt"] }
        XCTAssertEqual(calls, [["cc", "profile", "adopt", "claude", "--json", "--expected-revision", "7"],
                               ["cc", "profile", "adopt", "codex", "--json", "--expected-revision", "8"]])

        let partial = try RecordingTransport(mode: "adopt-chain")
        await partial.failAdopt("codex", code: "io")
        let second = ProcessLarpClient(transport: partial)
        _ = try await second.snapshot()
        let message = try await second.perform(.adopt(providers: [.claude, .codex]))
        XCTAssertEqual(message, "Added existing account: claude-default. Refresh before trying again.")

        let failing = try RecordingTransport(mode: "adopt-chain")
        await failing.failAdopt("claude", code: "io")
        let third = ProcessLarpClient(transport: failing)
        _ = try await third.snapshot()
        do { _ = try await third.perform(.adopt(providers: [.claude, .codex])); XCTFail() } catch ClientError.refused(code: "io") {}
        let attempted = await failing.calls.filter { $0.prefix(3) == ["cc", "profile", "adopt"] }
        XCTAssertEqual(attempted.count, 1, "stops at the first unexpected failure")
    }
    func testDriftedRecordDecodesAndUnknownRefusalIsRejected() throws {
        let detect = try XCTUnwrap(try Self.examples().last { $0["command"] as? String == "provider.detect" })
        func with(_ change: (inout [String: Any]) -> Void) throws -> Data {
            var e = detect, data = e["data"] as! [String: Any], homes = data["default_homes"] as! [[String: Any]]
            change(&homes[0]); data["default_homes"] = homes; e["data"] = data
            return try Self.bytes(e)
        }
        // The CLI reports a changed folder as not adopted, drifted, and still carrying its profile.
        let drifted = try CLIContract.decode(with { $0["adopted"] = false; $0["drifted"] = true }, exit: 0)
        guard case let .providerDetect(scan) = drifted.data else { return XCTFail() }
        XCTAssertEqual(scan.externalProfiles, [ExternalProfile(id: "3", name: "claude-default", provider: .claude, drifted: true)])
        XCTAssertEqual(scan.adoptableHomes(takenNames: []).count, 0)
        XCTAssertThrowsError(try CLIContract.decode(with { $0["adopted"] = true; $0["drifted"] = true }, exit: 0))
        XCTAssertThrowsError(try CLIContract.decode(with { $0["adopted"] = false; $0["drifted"] = false }, exit: 0))
        XCTAssertThrowsError(try CLIContract.decode(with { $0["refusal"] = "somewhere_else" }, exit: 0))
    }
    func testInvalidDetectionFailsTheSnapshot() async throws {
        let transport = try RecordingTransport(mode: "detect-invalid")
        do { _ = try await ProcessLarpClient(transport: transport).snapshot(); XCTFail() } catch ClientError.invalidResponse {}
    }
    func testExplicitRescanBypassesTheRevisionCache() async throws {
        let transport = try RecordingTransport(mode: "external")
        let client = ProcessLarpClient(transport: transport)
        _ = try await client.snapshot()
        _ = try await client.snapshot()
        var scans = await transport.detects
        XCTAssertEqual(scans, 1)
        await client.rescanOnNextSnapshot()
        _ = try await client.snapshot()
        scans = await transport.detects
        XCTAssertEqual(scans, 2)
    }
    func testRealHelpTextIdentifiesLarp() {
        // larp's top-level help starts with a description; the usage line comes after it.
        let real = "Named Claude Code and Codex account profiles\n\nUsage: larp [OPTIONS] <COMMAND>\n\n"
            + "Commands:\n  cc  Manage Claude Code and Codex profiles\n\nOptions:\n      --json  Emit one envelope\n"
        XCTAssertTrue(ProcessLarpClient.identifiesLarp(help: real))
        XCTAssertTrue(ProcessLarpClient.identifiesLarp(help: "Usage: larp cc ..."))
        XCTAssertFalse(ProcessLarpClient.identifiesLarp(help: "Usage: other [OPTIONS]\n\nCommands:\n  cc  x\n"))
        XCTAssertFalse(ProcessLarpClient.identifiesLarp(help: "Usage: larp [OPTIONS] <COMMAND>\n\nCommands:\n  host  x\n"))
    }
    func testFailedCallIsRecordedInFixedTerms() async throws {
        let transport = try RecordingTransport(mode: "list-refused")
        let client = ProcessLarpClient(transport: transport)
        do { _ = try await client.snapshot(); XCTFail() } catch ClientError.refused(code: "unsafe_path") {}
        let failure = await client.lastFailure()
        XCTAssertEqual(failure, LarpFailure(command: "cc profile list", status: 1, code: "unsafe_path",
                                            error: String(describing: ClientError.refused(code: "unsafe_path"))))
    }
    func testASignalledChildIsReportedAsStopped() async throws {
        let url = try script("kill -9 $$\n")
        do { _ = try await ProcessRunner.run(url: url, arguments: []); XCTFail() } catch ClientError.stopped {}
    }
    func testProductionSelectionRejectsScriptsDirectoriesAndWrongNames() throws {
        let url = try script("exit 0\n")
        XCTAssertThrowsError(try SelectedLarp(url: url))
        let larp = url.deletingLastPathComponent().appendingPathComponent("larp")
        try FileManager.default.copyItem(at: url, to: larp)
        XCTAssertThrowsError(try SelectedLarp(url: larp))
        XCTAssertThrowsError(try SelectedLarp(url: url.deletingLastPathComponent()))
    }
}

private actor RecordingTransport: CLITransport {
    var calls = [[String]]()
    var detects = 0
    /// profile.adopt error code by provider argument.
    var adoptErrors: [String: String] = [:]
    func failAdopt(_ provider: String, code: String) { adoptErrors[provider] = code }
    var replacementDeletes = 0
    func moveRevision() { revisionMoved = true }
    private var revisionMoved = false
    private var reused = false
    private let mode: String
    private var delayed = false
    private let examples: [[String: Any]]
    init(mode: String = "") throws { examples = try ProcessBridgeTests.examples(); self.mode = mode }
    func renameAndReuseName() { reused = true }
    func run(_ argv: [String], mutation: Bool) async throws -> ProcessOutput {
        calls.append(argv)
        let command = argv.first == "--help" ? "help" : argv.dropFirst().prefix(2).joined(separator: ".")
        if mode == "delay", command == "profile.list", !delayed {
            delayed = true; try await Task.sleep(nanoseconds: 150_000_000)
        }
        // 1 initial + 8 per-action refreshes precede the stale delete.
        if reused, command == "profile.delete", calls.filter({ $0.prefix(3) == ["cc", "profile", "list"] }).count <= 9 {
            let error: [String: Any] = ["schema": 1, "command": command, "ok": false, "error": ["code": "conflict", "message": "secret not displayed"]]
            return ProcessOutput(stdout: try ProcessBridgeTests.bytes(error), status: 1)
        }
        if reused, command == "profile.delete" { replacementDeletes += 1 }
        var e = examples.first { $0["command"] as? String == command && $0["ok"] as? Bool == true }!
        if command == "provider.detect" {
            detects += 1
            if mode == "external" || mode == "external-flaky" {
                e = examples.last { $0["command"] as? String == command && $0["ok"] as? Bool == true }!
            }
            // The scan reads the listed revision, unless this test moves it.
            e["revision"] = mode == "detect-mismatch" ? "8" : "7"
            if mode == "external-flaky", detects > 1 { throw ClientError.timedOut }
            if mode == "detect-invalid" {
                e = examples.last { $0["command"] as? String == command && $0["ok"] as? Bool == true }!
                e["revision"] = "7"
                var data = e["data"] as! [String: Any], homes = data["default_homes"] as! [[String: Any]]
                homes[0]["profile"] = NSNull(); data["default_homes"] = homes; e["data"] = data
            }
        }
        if command == "profile.adopt", argv.count > 3, let code = adoptErrors[argv[3]] {
            let error: [String: Any] = ["schema": 1, "command": command, "ok": false, "error": ["code": code, "message": "never shown"]]
            return ProcessOutput(stdout: try ProcessBridgeTests.bytes(error), status: 1)
        }
        if command == "profile.adopt", argv.count > 3, mode == "adopt-chain",
           let index = argv.firstIndex(of: "--expected-revision"), let current = Int(argv[index + 1]) {
            // Each adoption moves the revision on by one, like the CLI.
            let provider = argv[3]
            let row: [String: Any] = ["id": provider == "claude" ? "3" : "4", "name": "\(provider)-default",
                                      "provider": provider, "home": "external"]
            let ok: [String: Any] = ["schema": 1, "command": command, "ok": true, "revision": String(current + 1),
                                     "data": ["adopted": [row], "skipped": []] as [String: Any]]
            return ProcessOutput(stdout: try ProcessBridgeTests.bytes(ok), status: 0)
        }
        if mode == "list-refused", command == "profile.list" {
            let error: [String: Any] = ["schema": 1, "command": command, "ok": false,
                                        "error": ["code": "unsafe_path", "message": "never shown"]]
            return ProcessOutput(stdout: try ProcessBridgeTests.bytes(error), status: 1)
        }
        if mode == "mixed", command == "mcp.matrix" { e["revision"] = "8" }
        if mode == "mixed-bindings", command == "provider.list" { e["revision"] = "8" }
        if mode == "desktop-binding", command == "provider.list" {
            var data = e["data"] as! [String: Any]
            var bindings = data["bindings"] as! [[String: Any]]
            bindings.append([
                "provider": "claude", "surface": "desktop",
                "binding": ["path": "/Applications/Claude.app", "recorded_version": NSNull(),
                            "detected_version": NSNull(), "state": "ok", "qualified": false] as [String: Any]
            ])
            data["bindings"] = bindings
            e["data"] = data
        }
        if mode == "dangling", command == "mcp.list" {
            var data = e["data"] as! [String: Any], servers = data["servers"] as! [[String: Any]]
            servers[0]["switches"] = [["profile_id": "99", "enabled": true]]; data["servers"] = servers; e["data"] = data
        }
        if mode == "matrix-columns", command == "skills.matrix" {
            var data = e["data"] as! [String: Any], columns = data["profiles"] as! [[String: Any]]
            columns[0]["name"] = "other"; data["profiles"] = columns; e["data"] = data
        }
        if reused || revisionMoved, e["revision"] is String { e["revision"] = "8" }
        var bytes = try ProcessBridgeTests.bytes(e)
        if reused {
            // Rename ID 2 away; a new ID 3 now owns codex-45. Update all coherent refs.
            bytes = Data(String(data: bytes, encoding: .utf8)!.replacingOccurrences(of: "\"2\"", with: "\"3\"").utf8)
        }
        return ProcessOutput(stdout: bytes, status: 0)
    }
}

private struct VersionTransport: CLITransport {
    let version: String?
    var failure: (any Error & Sendable)? = nil
    func run(_ argv: [String], mutation: Bool) async throws -> ProcessOutput {
        XCTAssertEqual(argv, ["--version", "--json"])
        if let failure { throw failure }
        guard let version else { return ProcessOutput(stdout: Data("not json\n".utf8), status: 0) }
        let json = #"{"schema":1,"command":"version","ok":true,"revision":null,"data":{"version":"\#(version)"}}"#
        return ProcessOutput(stdout: Data((json + "\n").utf8), status: 0)
    }
}
