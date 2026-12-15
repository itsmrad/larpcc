import XCTest
@testable import LarpModel

/// Choice lists from detection, managed installs with progress, and imports (D63/D64).
final class ChoicesTests: XCTestCase {
    private func exe(_ provider: Provider, _ path: String, kind: String = "homebrew", bindable: Bool = true,
                     reason: String? = nil, qualified: Bool = false, bound: Bool = false, version: String? = "1.2.3",
                     ino: String? = nil) -> ProviderDetection.Executable {
        .init(provider: provider, path: path, resolved_path: path, identity: .init(kind: "unix", dev: "1", ino: ino ?? path),
              size: "1", install_kind: kind, bindable: bindable, bind_reason: reason, qualified: qualified, bound: bound,
              sha256: nil, cdhash: nil, version: version,
              version_diagnostic: version == nil ? "version_probe_unavailable" : "version_detected")
    }
    private func detection(_ executables: [ProviderDetection.Executable]) -> ProviderDetection {
        ProviderDetection(skipped: [], executables: executables, desktop_apps: [
            .init(provider: .codex, path: "/Users/me/Apps/ChatGPT.app", resolved_path: "/Users/me/Apps/ChatGPT.app",
                  bundle_id: nil, version: nil, code_requirement: "unavailable"),
            .init(provider: .codex, path: "/Applications/ChatGPT.app", resolved_path: "/Applications/ChatGPT.app",
                  bundle_id: nil, version: "1.2", code_requirement: "unavailable")
        ], limited: false, default_homes: [])
    }

    func testRankingRecommendsTheBestUsableCopyAndKeepsTheRestVisible() {
        let scan = detection([
            exe(.claude, "/usr/local/bin/claude", kind: "npm"),
            exe(.claude, "/fixture/shared/claude", kind: "unknown", bindable: false, reason: "is writable by group or other users"),
            exe(.claude, "/opt/homebrew/bin/claude", qualified: true),
            exe(.claude, "/opt/homebrew/Cellar/claude/1/bin/claude", qualified: true, bound: true, ino: "/opt/homebrew/bin/claude"),
            exe(.claude, "/Users/me/.local/bin/claude", kind: "native", version: nil),
            exe(.codex, "/usr/local/bin/codex", kind: "npm")
        ])
        let tools = InstallChoices.tools(scan, provider: .claude)
        // The Homebrew link and its target are one file: listed once, as the copy in use.
        XCTAssertEqual(tools.map(\.path), ["/opt/homebrew/Cellar/claude/1/bin/claude", "/usr/local/bin/claude",
                                           "/Users/me/.local/bin/claude", "/fixture/shared/claude"])
        XCTAssertEqual(tools.filter(\.recommended).map(\.path), ["/opt/homebrew/Cellar/claude/1/bin/claude"])
        XCTAssertTrue(tools[0].inUse)
        XCTAssertEqual(tools[0].detail, "Version 1.2.3 · Tested with LarpCC")
        XCTAssertEqual(tools[1].title, "Installed with npm")
        XCTAssertEqual(tools[2].detail, "Version unknown · Not tested with LarpCC yet")
        XCTAssertEqual(tools[3].unavailableReason, "Other users on this Mac can change this copy, so LarpCC won't use it.")
        XCTAssertNil(tools[0].unavailableReason)
        XCTAssertEqual(InstallChoices.plainReason("something new"), "LarpCC can't confirm this copy is safe to use.")

        // LarpCC's own copies have their own row: detected rows at those paths are dropped.
        let managedPath = "/fixture/root/managed/claude/2.1.345/claude"
        let withManaged = detection([exe(.claude, managedPath, kind: "unknown", bound: true),
                                     exe(.claude, "/opt/homebrew/bin/claude")])
        let versions = ManagedVersions(provider: .claude, versions: [
            .init(version: "2.1.345", qualified: false, installed: true, bound: true, path: managedPath)
        ])
        XCTAssertEqual(InstallChoices.tools(withManaged, provider: .claude, managedPaths: versions.paths).map(\.path),
                       ["/opt/homebrew/bin/claude"])
        XCTAssertEqual(InstallChoices.tools(withManaged, provider: .claude).count, 2)

        let unusable = InstallChoices.tools(detection([exe(.claude, "/x/claude", bindable: false, reason: "does not exist")]), provider: .claude)
        XCTAssertFalse(unusable.contains(where: \.recommended), "Nothing unusable is ever recommended")

        let apps = InstallChoices.apps(scan, provider: .codex)
        XCTAssertEqual(apps.map(\.path), ["/Applications/ChatGPT.app", "/Users/me/Apps/ChatGPT.app"])
        XCTAssertEqual(apps.map(\.recommended), [true, false])
        XCTAssertEqual(apps[0].detail, "In Applications · Version 1.2")
        XCTAssertTrue(InstallChoices.apps(scan, provider: .claude).isEmpty)
    }

    // MARK: Progress

    func testProgressStreamParsesEventsAcrossChunks() throws {
        var stream = InstallProgressStream()
        var events = try stream.feed(line(#"{"event":"phase","phase":"resolve"}"#) + Data(#"{"event":"down"#.utf8))
        events += try stream.feed(line(#"load","received":"512","total":"1024"}"#))
        events += try stream.feed(line(#"{"event":"download","received":"2048","total":null}"#))
        try stream.finish()
        XCTAssertEqual(events, [.phase("resolve"), .download(received: 512, total: 1024), .download(received: 2048, total: nil)])
        XCTAssertEqual(events[1].fraction, 0.5)
        XCTAssertNil(events[2].fraction)
        XCTAssertEqual(InstallProgress.phase("verify").text, "Checking the download against the official checksum…")
    }

    func testMalformedProgressLinesFail() {
        let bad = [
            "not json", #"{"event":"phase","phase":"hack"}"#, #"{"event":"phase","phase":"bind","extra":1}"#,
            #"{"event":"download","received":"01","total":null}"#, #"{"event":"download","received":5,"total":null}"#,
            #"{"event":"secret","value":"x"}"#, #"["event"]"#, ""
        ]
        for text in bad {
            var stream = InstallProgressStream()
            XCTAssertThrowsError(try stream.feed(line(text)), text)
        }
        var unterminated = InstallProgressStream()
        XCTAssertNoThrow(try unterminated.feed(Data(#"{"event":"phase","phase":"bind"}"#.utf8)))
        XCTAssertThrowsError(try unterminated.finish())
        var long = InstallProgressStream()
        XCTAssertThrowsError(try long.feed(Data(repeating: 65, count: InstallProgressStream.maxLine + 1)))
    }

    func testOverCapProgressStreamFails() throws {
        var stream = InstallProgressStream()
        let chunk = line(#"{"event":"phase","phase":"download"}"#)
        var fed = 0
        do {
            while fed <= InstallProgressStream.maxTotal { _ = try stream.feed(chunk); fed += chunk.count }
            XCTFail("an endless progress stream must fail")
        } catch ClientError.outputLimit {}
    }

    func testOnlyTheProgressCallMayWriteProgressToStderr() async throws {
        let body = """
        printf '%s\\n' '{"event":"phase","phase":"download"}' '{"event":"download","received":"5","total":"10"}' >&2
        printf '{}\\n'
        """
        let url = try script(body)
        let seen = Events()
        let result = try await ProcessRunner.run(url: url, arguments: [], timeout: nil, progress: { seen.add($0) })
        XCTAssertEqual(String(data: result.stdout, encoding: .utf8), "{}\n")
        XCTAssertEqual(seen.all, [.phase("download"), .download(received: 5, total: 10)])
        // Without the exception, the same stderr fails the call as before.
        do { _ = try await ProcessRunner.run(url: url, arguments: []); XCTFail() } catch ClientError.invalidResponse {}
        // With it, anything that isn't a progress event still fails it.
        let leaking = try script("printf 'SECRET\\n' >&2; printf '{}\\n'\n")
        do { _ = try await ProcessRunner.run(url: leaking, arguments: [], timeout: nil, progress: { _ in }); XCTFail() }
        catch ClientError.invalidResponse {}
    }

    // MARK: Contract

    func testInstallAndImportEnvelopesDecode() throws {
        let examples = try ProcessBridgeTests.examples()
        func decode(_ command: String) throws -> CLIEnvelope {
            let e = try XCTUnwrap(examples.first { $0["command"] as? String == command && $0["ok"] as? Bool == true })
            return try CLIContract.decode(ProcessBridgeTests.bytes(e), exit: 0)
        }
        guard case let .managedInstall(receipt)? = try decode("provider.install").data else { return XCTFail() }
        XCTAssertTrue(receipt.message.contains("isn't tested with LarpCC yet"))
        guard case let .managedVersions(versions)? = try decode("provider.install.versions").data else { return XCTFail() }
        XCTAssertEqual(versions.bound?.version, versions.newestInstalled?.version)
        guard case let .importScan(skills)? = try decode("skills.import.scan").data else { return XCTFail() }
        XCTAssertEqual(skills.defaultSelection, Set(skills.items.filter { $0.state == "new" }.map(\.id)))
        let unsupported = try XCTUnwrap(skills.items.first { $0.state == "unsupported" })
        XCTAssertTrue(ImportText.status(unsupported, kind: .skill).hasPrefix("Not importable yet · "))
        guard case let .importScan(servers)? = try decode("mcp.import.scan").data else { return XCTFail() }
        let secret = try XCTUnwrap(servers.items.first { $0.needs_setup == true })
        XCTAssertTrue(secret.needsSecret)
        XCTAssertTrue(ImportText.status(secret, kind: .mcp).contains("Needs your secret"))
        XCTAssertFalse(servers.defaultSelection.contains { id in servers.items.first { $0.id == id }?.state != "new" })
        guard case let .importResult(result)? = try decode("mcp.import").data else { return XCTFail() }
        XCTAssertTrue(result.message(kind: .mcp).contains("Add your secret"))
    }

    func testInstallAndImportArguments() async throws {
        let snapshot = try await FixtureLarpClient().snapshot()
        XCTAssertEqual(try ProcessLarpClient.arguments(.installProvider(provider: .codex), snapshot: snapshot),
                       ["provider", "install", "codex", "--replace", "--yes"])
        // Reusing a kept copy names its version, so larp never picks (and downloads) another one.
        XCTAssertEqual(try ProcessLarpClient.arguments(.installProvider(provider: .claude, version: "2.1.345"), snapshot: snapshot),
                       ["provider", "install", "claude", "--version", "2.1.345", "--replace", "--yes"])
        for version in ["latest", "--yes", "1.2", "01.2.3 ", ""] {
            XCTAssertThrowsError(try ProcessLarpClient.arguments(.installProvider(provider: .claude, version: version),
                                                                 snapshot: snapshot), version)
        }
        XCTAssertEqual(try ProcessLarpClient.arguments(.importItems(kind: .skill, ids: ["agents:pdf", "claude:~0a1b2c3d4e5f"]),
                                                       snapshot: snapshot),
                       ["skills", "import", "agents:pdf", "claude:~0a1b2c3d4e5f"])
        XCTAssertEqual(try ProcessLarpClient.arguments(.importItems(kind: .mcp, ids: ["project-3f2a9c0d1e7b:docs"]), snapshot: snapshot),
                       ["mcp", "import", "project-3f2a9c0d1e7b:docs"])
        for ids in [[], ["--yes"], ["agents:pdf", "agents:pdf"], ["project-3f2a9c0d1e7b:docs"], ["claude:Bad"], ["claude:a b"]] {
            XCTAssertThrowsError(try ProcessLarpClient.arguments(.importItems(kind: .skill, ids: ids), snapshot: snapshot), "\(ids)")
        }
        XCTAssertThrowsError(try ProcessLarpClient.arguments(.importItems(kind: .mcp, ids: ["agents:pdf"]), snapshot: snapshot))
        XCTAssertEqual(LarpAction.installProvider(provider: .claude).commandWords, "cc provider install")
        XCTAssertEqual(LarpAction.importItems(kind: .mcp, ids: ["claude:docs"]).commandWords, "cc mcp import")
    }

    func testImportBatchesAndInstallReceiptVersion() throws {
        let ids = (0..<257).map { "agents:s\($0)" }
        let batches = ImportIDs.batches(ids)
        XCTAssertEqual(batches.map(\.count), [256, 1])
        XCTAssertEqual(batches.flatMap { $0 }, ids)
        XCTAssertTrue(ImportIDs.batches([]).isEmpty)

        let example = try XCTUnwrap(ProcessBridgeTests.examples().first {
            $0["command"] as? String == "provider.install" && $0["ok"] as? Bool == true
        })
        guard case let .managedInstall(receipt)? = try CLIContract.decode(ProcessBridgeTests.bytes(example), exit: 0).data
        else { return XCTFail() }
        let installed = receipt.install.version
        XCTAssertNoThrow(try ProcessLarpClient.installMessage(receipt, for: .installProvider(provider: receipt.install.provider)))
        XCTAssertNoThrow(try ProcessLarpClient.installMessage(receipt, for: .installProvider(provider: receipt.install.provider,
                                                                                               version: installed)))
        // A receipt for another version than the kept one asked for is refused.
        XCTAssertThrowsError(try ProcessLarpClient.installMessage(receipt, for: .installProvider(provider: receipt.install.provider,
                                                                                                  version: "9.9.9"))) {
            XCTAssertEqual($0 as? ClientError, .invalidResponse)
        }
        let other: Provider = receipt.install.provider == .claude ? .codex : .claude
        XCTAssertThrowsError(try ProcessLarpClient.installMessage(receipt, for: .installProvider(provider: other)))
    }

    func testSampleInstallAndImport() async throws {
        let client = FixtureLarpClient()
        let revision = try await client.snapshot().revision
        let before = try await client.managedVersions(.claude, revision: revision)
        XCTAssertNil(before.bound)
        _ = try await client.perform(.installProvider(provider: .claude))
        let after = try await client.managedVersions(.claude, revision: revision)
        XCTAssertNotNil(after.bound)
        let bound = try await client.snapshot().boundProviders
        XCTAssertTrue(bound.contains(.claude))

        let scan = try await client.importScan(.skill, revision: revision)
        XCTAssertTrue(scan.items.contains { !$0.importable }, "Unsupported items stay listed")
        _ = try await client.perform(.importItems(kind: .skill, ids: Array(scan.defaultSelection)))
        let names = try await client.snapshot().skills.map(\.id)
        for item in scan.items where item.importable { XCTAssertTrue(names.contains(item.name!)) }
        let rescan = try await client.importScan(.skill, revision: revision)
        XCTAssertTrue(rescan.defaultSelection.isEmpty, "Imported items are not offered again")
        let blocked = try XCTUnwrap(scan.items.first { !$0.importable })
        do { _ = try await client.perform(.importItems(kind: .skill, ids: [blocked.id])); XCTFail() }
        catch ClientError.refused(code: "import_unsupported") {}

        let servers = try await client.importScan(.mcp, revision: revision)
        XCTAssertTrue(servers.items.contains { $0.reason == "command_path" && !$0.importable })
        XCTAssertTrue(servers.items.contains(where: \.needsSecret))
    }

    // MARK: Helpers

    private func line(_ text: String) -> Data { Data((text + "\n").utf8) }

    private func script(_ body: String) throws -> URL {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: dir) }
        let url = dir.appendingPathComponent("synthetic-cli")
        try Data(("#!/bin/sh\n" + body).utf8).write(to: url)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: url.path)
        return url
    }
}

private final class Events: @unchecked Sendable {
    private let lock = NSLock()
    private var events: [InstallProgress] = []
    func add(_ event: InstallProgress) { lock.lock(); events.append(event); lock.unlock() }
    var all: [InstallProgress] { lock.lock(); defer { lock.unlock() }; return events }
}
