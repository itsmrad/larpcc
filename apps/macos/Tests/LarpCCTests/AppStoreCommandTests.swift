import XCTest
@testable import LarpCC
@testable import LarpModel

/// Terminal commands follow the profile, and every mention comes from the current command.
@MainActor
final class AppStoreCommandTests: XCTestCase {
    private func wait(_ what: String, until done: () -> Bool) async {
        for _ in 0..<250 where !done() { try? await Task.sleep(nanoseconds: 20_000_000) }
        XCTAssertTrue(done(), what)
    }

    func testRenamingAProfileRenamesItsSameNameCommand() async {
        let store = AppStore(client: FixtureLarpClient())
        await store.refresh()
        XCTAssertEqual(store.snapshot?.profiles.first { $0.id == "3" }?.terminalCommand, "studio")
        var renamed: String??
        store.renameProfile("3", from: "studio", to: "studio2") { renamed = .some($0) }
        await wait("the command follows the new name") {
            store.snapshot?.profiles.first { $0.id == "3" }?.terminalCommand == "studio2"
        }
        XCTAssertEqual(store.snapshot?.profiles.first { $0.id == "3" }?.aliases, ["studio2"])
        XCTAssertEqual(renamed, .some(nil))
        await wait("the sequence ended") { !store.inMultiStepChange }
    }

    /// A user's two-step edit and a queued automatic repair never interrupt each other: the
    /// repair waits until the edit's last step, then runs on its own.
    func testAUserEditAndAQueuedRepairBothFinish() async throws {
        let store = AppStore(client: FixtureLarpClient())
        await store.refresh() // Queues the sample "work-agent" repair; it hasn't started yet.
        let personal = try XCTUnwrap(store.snapshot?.profiles.first { $0.id == "1" })
        store.setTerminalCommand("personal1", for: personal) // Starts first: remove, then add.
        XCTAssertTrue(store.inMultiStepChange)
        await wait("the edit and the repair both finished") {
            !store.busy && !store.inMultiStepChange
                && store.snapshot?.profiles.first { $0.id == "1" }?.terminalCommand == "personal1"
                && store.snapshot?.profiles.first { $0.id == "2" }?.issues.isEmpty == true
        }
        XCTAssertEqual(store.snapshot?.profiles.first { $0.id == "1" }?.aliases, ["personal1"])
        XCTAssertEqual(store.snapshot?.profiles.first { $0.id == "2" }?.aliases.contains("work-agent"), true)
        XCTAssertTrue(store.commandsToRestore.isEmpty, "No command is left removed")
        XCTAssertTrue(store.autoRepairFailed.isEmpty)
    }

    func testEditingTheCommandReplacesItAndAnEmptyFieldRemovesIt() async throws {
        let store = AppStore(client: FixtureLarpClient())
        await store.refresh()
        var profile = try XCTUnwrap(store.snapshot?.profiles.first { $0.id == "1" })
        store.setTerminalCommand("personal1", for: profile)
        await wait("replaced") { store.snapshot?.profiles.first { $0.id == "1" }?.terminalCommand == "personal1" }
        profile = try XCTUnwrap(store.snapshot?.profiles.first { $0.id == "1" })
        store.setTerminalCommand("", for: profile)
        await wait("removed") { !store.busy && store.snapshot?.profiles.first { $0.id == "1" }?.terminalCommand == nil }
    }

    func testAnOutdatedCommandIsRepairedAutomaticallyAndQuietly() async throws {
        let store = AppStore(client: FixtureLarpClient())
        await store.refresh()
        // The sample "work" profile's command was made by an earlier LarpCC.
        await wait("repaired without a click") {
            !store.busy && store.snapshot?.profiles.first { $0.id == "2" }?.issues.isEmpty == true
        }
        XCTAssertEqual(store.snapshot?.profiles.first { $0.id == "2" }?.needsAttention, false)
        XCTAssertNil(store.message, "A background repair never shows a message")
        XCTAssertTrue(store.autoRepairFailed.isEmpty)
        XCTAssertTrue(store.commandsToRestore.isEmpty)
        XCTAssertEqual(store.snapshot?.profiles.first { $0.id == "2" }?.aliases.contains("work-agent"), true)
    }

    /// After an app update every command is outdated at once; no repair may interrupt another.
    func testSeveralOutdatedCommandsAreAllRepaired() async {
        let store = AppStore(client: AllOutdatedClient())
        await store.refresh(admitting: "/fixture/larp")
        XCTAssertEqual(store.snapshot?.profiles.filter { !$0.issues.isEmpty }.count, 3)
        await wait("all repaired") {
            !store.busy && store.snapshot?.profiles.allSatisfy { $0.issues.isEmpty } == true
        }
        XCTAssertTrue(store.commandsToRestore.isEmpty, "No command is left removed")
        XCTAssertTrue(store.autoRepairFailed.isEmpty)
        let commands = Set(store.snapshot?.profiles.flatMap(\.aliases) ?? [])
        XCTAssertTrue(commands.isSuperset(of: ["claude-personal", "work-agent", "studio"]), "\(commands)")
    }

    /// Stop while the remove step's follow-up read runs: the sequence still ends, and the edit
    /// still adds the new command once LarpCC has read the registry again.
    func testStopDuringAnEditsFollowUpReadEndsTheSequenceAndKeepsTheCommand() async throws {
        let client = SlowFollowUpClient()
        let store = AppStore(client: client, sampleData: true)
        await store.refresh()
        // Let the sample's queued repair finish first, so the edit is the next change.
        await wait("idle") {
            !store.busy && !store.inMultiStepChange && store.snapshot?.profiles.first { $0.id == "2" }?.issues.isEmpty == true
        }
        let personal = try XCTUnwrap(store.snapshot?.profiles.first { $0.id == "1" })
        await client.slowAfterNextChange()
        store.setTerminalCommand("personal1", for: personal)
        // The remove has finished; its follow-up read is still running.
        await wait("in the follow-up read") { store.busy && !store.mutating }
        XCTAssertTrue(store.inMultiStepChange)
        store.cancel()
        store.startRefresh() // As Stop does.
        await wait("the sequence ended with the command in place") {
            !store.busy && !store.inMultiStepChange
                && store.snapshot?.profiles.first { $0.id == "1" }?.aliases == ["personal1"]
        }
        XCTAssertTrue(store.commandsToRestore.isEmpty)
        // Nothing is stuck: the next change runs normally.
        let updated = try XCTUnwrap(store.snapshot?.profiles.first { $0.id == "1" })
        store.setTerminalCommand("personal2", for: updated)
        await wait("a later edit works") {
            !store.inMultiStepChange && store.snapshot?.profiles.first { $0.id == "1" }?.aliases == ["personal2"]
        }
    }

    /// A desktop alias (`alias add --desktop`) stays one through a repair, and the terminal
    /// command is always the first command-line alias.
    func testADesktopAliasKeepsItsSurface() async throws {
        let store = AppStore(client: FixtureLarpClient())
        await store.refresh()
        await wait("sample repairs done") { !store.busy && !store.inMultiStepChange }
        var work = try XCTUnwrap(store.snapshot?.profiles.first { $0.id == "2" })
        XCTAssertEqual(work.desktopAliases, ["review"])
        XCTAssertEqual(work.terminalCommand, "work-agent", "Never the desktop alias")
        store.repair(.commandOutdated("review"), for: work)
        await wait("set up again") { !store.busy && !store.inMultiStepChange }
        work = try XCTUnwrap(store.snapshot?.profiles.first { $0.id == "2" })
        XCTAssertTrue(work.aliases.contains("review"))
        XCTAssertEqual(work.desktopAliases, ["review"], "Still a desktop alias")
        XCTAssertEqual(work.terminalCommand, "work-agent")
    }

    func testOutdatedIssueTextNeverAsksToTypeACommand() {
        let issue = ProfileIssue.commandOutdated("work-agent")
        XCTAssertNotNil(issue.fixTitle)
        XCTAssertFalse(issue.text.contains("larp"))
    }
}

/// Sample data where each profile's first command is outdated until it is set up again.
private actor AllOutdatedClient: LarpClient {
    private let base = FixtureLarpClient()
    private var outdated: Set<String> = ["claude-personal", "work-agent", "studio"]

    func snapshot() async throws -> Snapshot {
        var value = try await base.snapshot()
        for i in value.profiles.indices {
            value.profiles[i].issues = value.profiles[i].aliases.filter(outdated.contains).map { .commandOutdated($0) }
        }
        return value
    }
    func perform(_ action: LarpAction) async throws -> String {
        let result = try await base.perform(action)
        if case let .addAlias(name, _, _, _) = action { outdated.remove(name) }
        return result
    }
    func detectProviders(revision: String?) async throws -> ProviderDetection { try await base.detectProviders(revision: revision) }
    func usage(source: UsageSource) async throws -> [String: UsageReport] { [:] }
    func rescanOnNextSnapshot() async {}
    func lastFailure() async -> LarpFailure? { nil }
}

/// Sample data whose read right after the next change is slow, so a test can Stop during it.
private actor SlowFollowUpClient: LarpClient {
    private let base = FixtureLarpClient()
    private var slowNext = false
    private var armed = false

    func slowAfterNextChange() { armed = true }

    func snapshot() async throws -> Snapshot {
        if slowNext {
            slowNext = false
            try await Task.sleep(nanoseconds: 2_000_000_000)
        }
        return try await base.snapshot()
    }
    func perform(_ action: LarpAction) async throws -> String {
        let result = try await base.perform(action)
        if armed { armed = false; slowNext = true }
        return result
    }
    func detectProviders(revision: String?) async throws -> ProviderDetection { try await base.detectProviders(revision: revision) }
    func signInState(profileID: String, revision: String?) async throws -> SignInState {
        try await base.signInState(profileID: profileID, revision: revision)
    }
    func usage(source: UsageSource) async throws -> [String: UsageReport] { [:] }
    func rescanOnNextSnapshot() async {}
    func lastFailure() async -> LarpFailure? { nil }
}

