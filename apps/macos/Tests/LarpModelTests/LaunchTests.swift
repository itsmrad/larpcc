import XCTest
@testable import LarpModel

/// Unverified sign-in and launch (D66/D67): Terminal scripts, sign-in state, profile status.
final class LaunchTests: XCTestCase {
    func testTerminalCommandsAreFixedAndNamed() throws {
        XCTAssertEqual(try TerminalCommand.run.arguments(profile: "claude-work"), ["cc", "run", "claude-work"])
        XCTAssertEqual(try TerminalCommand.login.arguments(profile: "claude-work"), ["cc", "login", "claude-work", "--yes"])
        XCTAssertEqual(try TerminalCommand.logout.arguments(profile: "codex-45"), ["cc", "logout", "codex-45", "--yes"])
        for name in ["claude", "--yes", "a b", "x;rm", ""] {
            XCTAssertThrowsError(try TerminalCommand.login.arguments(profile: name), name)
        }
    }

    func testScriptQuotesEveryWordAndDeletesItself() {
        XCTAssertEqual(TerminalScript.quote("it's"), #"'it'\''s'"#)
        let line = TerminalScript.commandLine(larp: "/Apps/Larp CC.app/Contents/Helpers/larp", arguments: ["cc", "run", "claude-work"])
        XCTAssertEqual(line, "'/Apps/Larp CC.app/Contents/Helpers/larp' 'cc' 'run' 'claude-work'")
        let script = TerminalScript.contents(larp: "/x/larp", arguments: ["cc", "login", "codex-45", "--yes"])
        XCTAssertTrue(script.hasPrefix("#!/bin/sh\n"))
        XCTAssertTrue(script.contains("rm -f -- \"$0\"\n"))
        XCTAssertTrue(script.contains("exec '/x/larp' 'cc' 'login' 'codex-45' '--yes'\n"))
    }

    func testScriptFileIsPrivateAndRefusesASharedOrLinkedFolder() throws {
        let base = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: base, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: base) }

        let folder = base.appendingPathComponent("private")
        let url = try TerminalScript.write(larp: "/x/larp", arguments: ["cc", "run", "claude-work"], in: folder)
        XCTAssertEqual(url.pathExtension, "command")
        let file = try FileManager.default.attributesOfItem(atPath: url.path)
        XCTAssertEqual((file[.posixPermissions] as? NSNumber)?.intValue, 0o700)
        let dir = try FileManager.default.attributesOfItem(atPath: folder.path)
        XCTAssertEqual((dir[.posixPermissions] as? NSNumber)?.intValue, 0o700)
        XCTAssertEqual(try String(contentsOf: url, encoding: .utf8),
                       TerminalScript.contents(larp: "/x/larp", arguments: ["cc", "run", "claude-work"]))

        let shared = base.appendingPathComponent("shared")
        try FileManager.default.createDirectory(at: shared, withIntermediateDirectories: false)
        try FileManager.default.setAttributes([.posixPermissions: 0o777], ofItemAtPath: shared.path)
        XCTAssertThrowsError(try TerminalScript.write(larp: "/x/larp", arguments: ["cc"], in: shared))

        let link = base.appendingPathComponent("link")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: folder)
        XCTAssertThrowsError(try TerminalScript.write(larp: "/x/larp", arguments: ["cc"], in: link))
        XCTAssertThrowsError(try TerminalScript.write(larp: "relative/larp", arguments: ["cc"], in: folder))
    }

    func testShellSetupGetsOnlyAValidZdotdirAndNoOtherVariable() async throws {
        XCTAssertEqual(ShellEnvironment.valid("/Users/me/.config/zsh"), "/Users/me/.config/zsh")
        for bad in ["", "relative/zsh", "/a\n/b", "/a\u{7}"] { XCTAssertNil(ShellEnvironment.valid(bad), bad) }

        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: dir) }
        let script = dir.appendingPathComponent("synthetic-cli")
        try Data("#!/bin/sh\nprintf '%s|%s\\n' \"$ZDOTDIR\" \"$PATH\"\n".utf8).write(to: script)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: script.path)
        let with = try await ProcessRunner.run(url: script, arguments: [], environment: ["ZDOTDIR": "/Users/me/zdot", "PATH": "/evil"])
        XCTAssertEqual(String(data: with.stdout, encoding: .utf8), "/Users/me/zdot|/usr/bin:/bin\n")
        let without = try await ProcessRunner.run(url: script, arguments: [])
        XCTAssertEqual(String(data: without.stdout, encoding: .utf8), "|/usr/bin:/bin\n")

        // Stderr fails every larp call, but the ZDOTDIR lookup may ignore it.
        let noisy = dir.appendingPathComponent("noisy")
        try Data("#!/bin/sh\nprintf 'zshenv says hi\\n' >&2\nprintf '/Users/me/zdot\\n'\n".utf8).write(to: noisy)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: noisy.path)
        do { _ = try await ProcessRunner.run(url: noisy, arguments: []); XCTFail() } catch ClientError.invalidResponse {}
        let kept = try await ProcessRunner.run(url: noisy, arguments: [], discardStderr: true)
        XCTAssertEqual(String(data: kept.stdout, encoding: .utf8), "/Users/me/zdot\n")
    }

    func testShellSetupMessageMentionsABackupOnlyWhenOneWasMade() throws {
        let rows = try ProcessBridgeTests.examples().filter { $0["command"] as? String == "shell-setup" && $0["ok"] as? Bool == true }
        XCTAssertFalse(rows.isEmpty)
        for row in rows {
            guard case let .shellSetup(setup)? = try CLIContract.decode(ProcessBridgeTests.bytes(row), exit: 0).data else { return XCTFail() }
            XCTAssertTrue(setup.message.contains(setup.rc_path))
        }
        func result(_ outcome: String, backup: String?) throws -> ShellSetupResult {
            let object: [String: Any] = ["shell": "zsh", "rc_path": "/Users/me/.zshrc", "outcome": outcome,
                                         "block": "", "backup_path": backup.map { $0 as Any } ?? NSNull()]
            return try JSONDecoder().decode(ShellSetupResult.self, from: JSONSerialization.data(withJSONObject: object))
        }
        XCTAssertEqual(try result("applied", backup: nil).message, "LarpCC created /Users/me/.zshrc with its commands.")
        XCTAssertTrue(try result("applied", backup: "/Users/me/.zshrc.larpcc-backup-1").message.contains("saved a backup"))
        XCTAssertFalse(try result("unchanged", backup: nil).message.contains("backup"))
    }

    func testIssuesNameTheCauseAndNeverAskToTypeACommand() {
        func wire(cli: String, aliases: [(String, String)]) throws -> WireProfile {
            let object: [String: Any] = [
                "id": "2", "name": "codex1", "provider": "codex", "state": "active",
                "surfaces": ["cli": ["enabled": true, "path": "/r/profiles/2/cli", "state": cli] as [String: Any],
                             "desktop": ["enabled": false, "path": "/r/profiles/2/desktop", "state": "ok"] as [String: Any]]
                    as [String: Any],
                "aliases": aliases.map { alias -> [String: Any] in
                    ["name": alias.0, "profile_id": "2", "surface": "cli", "path": "/r/bin/\(alias.0)", "state": alias.1]
                },
                "desktop_binding": ["path": NSNull(), "recorded_version": NSNull(), "detected_version": NSNull(),
                                    "state": "unbound", "qualified": false] as [String: Any]
            ]
            return try JSONDecoder().decode(WireProfile.self, from: JSONSerialization.data(withJSONObject: object))
        }
        let outdated = try! wire(cli: "ok", aliases: [("codex1", "incompatible")])
        XCTAssertTrue(ProcessLarpClient.needsAttention(outdated))
        XCTAssertEqual(ProcessLarpClient.issues(outdated), [.commandOutdated("codex1")])
        XCTAssertEqual(ProcessLarpClient.issues(try! wire(cli: "missing", aliases: [("codex1", "drift"), ("c1", "missing")])),
                       [.folderMissing, .commandBroken("codex1"), .commandBroken("c1")])
        XCTAssertTrue(ProcessLarpClient.issues(try! wire(cli: "ok", aliases: [("codex1", "ok")])).isEmpty)
        for issue in [ProfileIssue.commandOutdated("x"), .commandBroken("x"), .folderMissing, .folderUnsafe] {
            XCTAssertFalse(issue.text.contains("larp ") || issue.text.contains("--") || issue.text.contains("Terminal, run"))
        }
    }

    func testAccountEmailAndPlanShowOnlyWhenSignedIn() throws {
        XCTAssertEqual(SignInInfo(state: .signedIn, email: "user@example.com", plan: "Plus").email, "user@example.com")
        XCTAssertNil(SignInInfo(state: .signedOut, email: "user@example.com", plan: "Plus").email)
        XCTAssertNil(SignInInfo(state: .unknown, email: nil, plan: "Plus").plan)
        let rows = try ProcessBridgeTests.examples().filter { $0["command"] as? String == "status.account" && $0["ok"] as? Bool == true }
        let withEmail = try XCTUnwrap(rows.first { (($0["data"] as? [String: Any])?["account"] as? [String: Any])?["email"] is String })
        guard case let .account(status)? = try CLIContract.decode(ProcessBridgeTests.bytes(withEmail), exit: 0).data else { return XCTFail() }
        XCTAssertNotNil(status.account.email)
    }

    func testInitialsComeFromTheName() {
        let cases = ["codex1": "C1", "codex-work": "CW", "Anupam Das": "AD", "claude2": "C2", "codex-1": "C1",
                     "claude-12": "C12", "personal": "P", "123": "1", "": "?"]
        for (name, initials) in cases { XCTAssertEqual(ProfileInitials.derive(name), initials, name) }
        XCTAssertEqual(ProfileInitials.clean(" ab-c9 "), "ABC")
        XCTAssertEqual(ProfileInitials.clean("x"), "X")
        XCTAssertNil(ProfileInitials.clean(" - "))
    }

    func testDesktopStateNeverMarksTheWholeProfile() throws {
        let example = try XCTUnwrap(ProcessBridgeTests.examples().first {
            $0["command"] as? String == "profile.list" && $0["ok"] as? Bool == true
        })
        let data = try XCTUnwrap(example["data"] as? [String: Any])
        var profile = try XCTUnwrap((data["profiles"] as? [[String: Any]])?.first)
        func decode() throws -> WireProfile {
            try JSONDecoder().decode(WireProfile.self, from: JSONSerialization.data(withJSONObject: profile))
        }
        var binding = try XCTUnwrap(profile["desktop_binding"] as? [String: Any])
        binding["state"] = "unbound"
        profile["desktop_binding"] = binding
        var surfaces = try XCTUnwrap(profile["surfaces"] as? [String: Any])
        var desktop = try XCTUnwrap(surfaces["desktop"] as? [String: Any])
        desktop["state"] = "missing"
        surfaces["desktop"] = desktop
        profile["surfaces"] = surfaces
        XCTAssertFalse(ProcessLarpClient.needsAttention(try decode()), "Desktop app state stays on the desktop row")

        var cli = try XCTUnwrap(surfaces["cli"] as? [String: Any])
        cli["state"] = "missing"
        surfaces["cli"] = cli
        profile["surfaces"] = surfaces
        XCTAssertTrue(ProcessLarpClient.needsAttention(try decode()))
    }

    func testSuccessTextNeverClaimsAnythingAboutSignIn() async throws {
        let actions: [LarpAction] = [.addProfile(name: "claude-work", provider: .claude), .addAlias(name: "claude-work", profileID: "1"),
                                     .setSurface(profileID: "1", surface: .desktop, enabled: true), .migrate, .setUnverifiedLaunch(true)]
        for action in actions {
            XCTAssertFalse(action.doneText.isEmpty)
            XCTAssertFalse(action.doneText.localizedCaseInsensitiveContains("authentication"))
            XCTAssertFalse(action.doneText.localizedCaseInsensitiveContains("metadata"))
        }
        XCTAssertEqual(LarpAction.addProfile(name: "claude-work", provider: .claude).doneText, "Profile created.")
    }

    func testDeferredScanRunsOnlyWhenAsked() async throws {
        // Only the app defers the installation scan; reads and tests keep it in the snapshot.
        let client = ProcessLarpClient(transport: NoTransport())
        let ran = await client.runPendingDetection()
        XCTAssertFalse(ran, "Nothing is pending before a deferred snapshot")
    }

    func testAccountStatusDecodesToSignInState() throws {
        let rows = try ProcessBridgeTests.examples().filter { $0["command"] as? String == "status.account" && $0["ok"] as? Bool == true }
        XCTAssertFalse(rows.isEmpty)
        var states: [SignInState] = []
        for row in rows {
            guard case let .account(status)? = try CLIContract.decode(ProcessBridgeTests.bytes(row), exit: 0).data else { return XCTFail() }
            states.append(SignInState(wire: status.account.state))
        }
        XCTAssertTrue(states.contains(.signedIn))
        XCTAssertTrue(states.contains(.notVerified))
        XCTAssertEqual(SignInState(wire: "signed_out"), .signedOut)
        XCTAssertEqual(SignInState(wire: "unavailable"), .unavailable)
        XCTAssertEqual(SignInState(wire: "unknown"), .unknown)
    }

    func testOptInAndShellSetupArgumentsAndSampleFlow() async throws {
        let client = FixtureLarpClient()
        let snapshot = try await client.snapshot()
        XCTAssertEqual(try ProcessLarpClient.arguments(.setUnverifiedLaunch(true), snapshot: snapshot),
                       ["settings", "unverified-launch", "on", "--yes"])
        XCTAssertEqual(try ProcessLarpClient.arguments(.shellSetup, snapshot: snapshot), ["shell-setup", "zsh", "--apply", "--yes"])
        XCTAssertEqual(LarpAction.shellSetup.commandWords, "cc shell-setup")

        let before = try await client.signInState(profileID: "1", revision: snapshot.revision)
        XCTAssertEqual(before, .notVerified)
        _ = try await client.perform(.setUnverifiedLaunch(true))
        let on = try await client.snapshot()
        XCTAssertTrue(on.unverifiedLaunch)
        let personal = try await client.signInState(profileID: "1", revision: on.revision)
        let work = try await client.signInState(profileID: "2", revision: on.revision)
        XCTAssertEqual(personal, .signedIn)
        XCTAssertEqual(work, .signedOut)
    }
}

/// A transport that is never expected to run.
private struct NoTransport: CLITransport {
    func run(_ arguments: [String], mutation: Bool) async throws -> ProcessOutput { throw ClientError.commandUnavailable }
}

