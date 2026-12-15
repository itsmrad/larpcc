import XCTest
@testable import LarpCC
@testable import LarpModel

/// The built-in larp is selected without a prompt, and every startup failure except a broken
/// or changed file can be retried with Refresh.
@MainActor
final class AppStoreStartupTests: XCTestCase {
    private func store(_ loads: [LoadResult]) -> (AppStore, LoadQueue) {
        let queue = LoadQueue(loads)
        return (AppStore(client: FixtureLarpClient(), loadEmbedded: { try await queue.next() }), queue)
    }

    private func wait(_ what: String, until done: () -> Bool) async {
        for _ in 0..<250 where !done() { try? await Task.sleep(nanoseconds: 20_000_000) }
        XCTAssertTrue(done(), what)
    }

    func testCancelDuringTheCheckThenRefreshRecovers() async {
        let (store, _) = store([.slow, .client(FixtureLarpClient())])
        store.useEmbeddedLarp()
        XCTAssertTrue(store.busy)
        store.cancel()
        XCTAssertFalse(store.busy)
        XCTAssertNil(store.selectedPath)
        store.startRefresh()
        await wait("refresh recovers after cancel") { store.snapshot != nil }
        XCTAssertEqual(store.selectedPath, "/Applications/LarpCC.app/Contents/Helpers/larp")
        XCTAssertNil(store.larpProblem)
        XCTAssertFalse(store.isFixture)
    }

    func testFailedFirstSnapshotThenRetryWorks() async {
        let (store, _) = store([.client(FlakyClient())])
        store.useEmbeddedLarp()
        await wait("first read finishes") { !store.busy && store.message != nil }
        XCTAssertNil(store.snapshot)
        XCTAssertNotNil(store.selectedPath, "selected before the first read")
        store.message = nil
        store.startRefresh()
        await wait("retry loads metadata") { store.snapshot != nil }
    }

    func testTimeoutIsRetryableAndBrokenFileSaysReinstall() async {
        let (store, _) = store([.failure(.timedOut), .failure(.embeddedLarpInvalid), .client(FixtureLarpClient())])
        store.useEmbeddedLarp()
        await wait("timeout reported") { store.larpProblem != nil }
        XCTAssertFalse(store.larpProblem!.contains("Reinstall"))
        store.startRefresh()
        await wait("broken file reported") { store.larpProblem?.contains("Reinstall") == true }
        store.startRefresh()
        await wait("retry succeeds") { store.snapshot != nil }
        XCTAssertNil(store.larpProblem)
    }
}

private enum LoadResult: Sendable {
    case slow, client(any LarpClient), failure(ClientError)
}

private actor LoadQueue {
    private var results: [LoadResult]
    init(_ results: [LoadResult]) { self.results = results }
    func next() async throws -> (client: any LarpClient, path: String, version: String) {
        let result = results.removeFirst()
        switch result {
        case .slow:
            try await Task.sleep(nanoseconds: 2_000_000_000)
            return (FixtureLarpClient(), "/slow", "0")
        case let .client(client): return (client, "/Applications/LarpCC.app/Contents/Helpers/larp", "0.1.1")
        case let .failure(error): throw error
        }
    }
}

/// Fails its first snapshot like a slow first launch, then answers with sample data.
private actor FlakyClient: LarpClient {
    private let sample = FixtureLarpClient()
    private var failed = false
    func snapshot() async throws -> Snapshot {
        if !failed { failed = true; throw ClientError.timedOut }
        return try await sample.snapshot()
    }
    func detectProviders(revision: String?) async throws -> ProviderDetection { try await sample.detectProviders(revision: revision) }
    func perform(_ action: LarpAction) async throws -> String { try await sample.perform(action) }
    func usage(source: UsageSource) async throws -> [String: UsageReport] { try await sample.usage(source: source) }
    func rescanOnNextSnapshot() async {}
    func lastFailure() async -> LarpFailure? { nil }
}
