import XCTest
@testable import LarpCC
@testable import LarpModel

/// Stop during a change tells the sheet that started it, so the sheet never waits forever.
/// Sample data only: nothing on disk or in the user's defaults is touched (sample mode never
/// offers setup).
@MainActor
final class AppStoreStopTests: XCTestCase {
    func testStopReportsAnUnknownOutcomeToTheSheet() async throws {
        let store = AppStore(client: FixtureLarpClient(performDelay: 10_000_000_000))
        XCTAssertTrue(store.isFixture)
        await store.refresh()
        XCTAssertNotNil(store.snapshot)
        var reported: String??
        store.perform(.installProvider(provider: .claude)) { reported = .some($0) }
        XCTAssertTrue(store.mutating)
        store.cancel()
        XCTAssertEqual(reported, .some(ClientError.outcomeUnknown.errorDescription))
        XCTAssertFalse(store.busy)
        // Nothing reports a second time when the stopped task ends.
        reported = nil
        try await Task.sleep(nanoseconds: 300_000_000)
        XCTAssertNil(reported)
    }

    func testAFinishedChangeIsNotReportedAgainByStop() async throws {
        let store = AppStore(client: FixtureLarpClient())
        await store.refresh()
        var calls = 0
        store.perform(.setUnverifiedLaunch(true)) { _ in calls += 1 }
        for _ in 0..<100 where store.busy { try await Task.sleep(nanoseconds: 20_000_000) }
        XCTAssertEqual(calls, 1)
        store.cancel()
        XCTAssertEqual(calls, 1)
    }
}
