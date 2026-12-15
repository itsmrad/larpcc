import XCTest
@testable import LarpCC
@testable import LarpModel

/// Stop during a change tells the sheet that started it, so the sheet never waits forever.
@MainActor
final class AppStoreStopTests: XCTestCase {
    func testStopReportsAnUnknownOutcomeToTheSheet() async throws {
        let store = AppStore(client: SlowClient())
        await store.refresh(admitting: "/fixture/larp")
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
}

/// Sample data, with changes that never finish on their own.
private actor SlowClient: LarpClient {
    private let sample = FixtureLarpClient()
    func snapshot() async throws -> Snapshot { try await sample.snapshot() }
    func detectProviders(revision: String?) async throws -> ProviderDetection { try await sample.detectProviders(revision: revision) }
    func perform(_ action: LarpAction) async throws -> String {
        try await Task.sleep(nanoseconds: 10_000_000_000)
        return "finished"
    }
    func usage(source: UsageSource) async throws -> [String: UsageReport] { [:] }
    func rescanOnNextSnapshot() async {}
    func lastFailure() async -> LarpFailure? { nil }
}
