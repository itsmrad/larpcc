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
        store.perform(.renameProfile(profileID: "3", newName: "studio2")) { failure in
            if failure == nil { store.profileRenamed(from: "studio", to: "studio2", profileID: "3") }
        }
        await wait("the command follows the new name") {
            store.snapshot?.profiles.first { $0.id == "3" }?.terminalCommand == "studio2"
        }
        XCTAssertEqual(store.snapshot?.profiles.first { $0.id == "3" }?.aliases, ["studio2"])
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

    func testOutdatedIssueTextNeverAsksToTypeACommand() {
        let issue = ProfileIssue.commandOutdated("work-agent")
        XCTAssertNotNil(issue.fixTitle)
        XCTAssertFalse(issue.text.contains("larp"))
    }
}
