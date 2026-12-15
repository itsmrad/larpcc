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
