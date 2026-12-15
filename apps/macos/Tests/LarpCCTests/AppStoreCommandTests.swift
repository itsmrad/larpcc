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

    func testAnOutdatedCommandIsRepairedInTheApp() async throws {
        let store = AppStore(client: FixtureLarpClient())
        await store.refresh()
        let work = try XCTUnwrap(store.snapshot?.profiles.first { $0.id == "2" })
        let issue = try XCTUnwrap(work.issues.first)
        XCTAssertEqual(issue, .commandOutdated("work-agent"))
        XCTAssertNotNil(issue.fixTitle)
        XCTAssertFalse(issue.text.contains("larp"), "No command to type")
        store.repair(issue, for: work)
        await wait("repaired") { store.snapshot?.profiles.first { $0.id == "2" }?.issues.isEmpty == true }
        XCTAssertEqual(store.snapshot?.profiles.first { $0.id == "2" }?.needsAttention, false)
    }
}
