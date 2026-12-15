import Foundation
import CryptoKit
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

struct ProcessOutput: Sendable { let stdout: Data; let status: Int32 }
protocol CLITransport: Sendable {
    /// `mutation` runs without the read timeout: killing a CLI mid-transaction leaves an unknown outcome.
    func run(_ arguments: [String], mutation: Bool) async throws -> ProcessOutput
    /// Only for `provider install --progress`: stderr must be progress events, which go to
    /// `progress`. Every other call fails on any stderr output.
    func run(_ arguments: [String], mutation: Bool,
             progress: @escaping @Sendable (InstallProgress) -> Void) async throws -> ProcessOutput
    /// Only for `shell-setup`: `ZDOTDIR`, so larp edits the zsh startup file zsh really reads.
    func run(_ arguments: [String], mutation: Bool, zdotdir: String) async throws -> ProcessOutput
}

extension CLITransport {
    func run(_ arguments: [String], mutation: Bool,
             progress: @escaping @Sendable (InstallProgress) -> Void) async throws -> ProcessOutput {
        try await run(arguments, mutation: mutation)
    }
    func run(_ arguments: [String], mutation: Bool, zdotdir: String) async throws -> ProcessOutput {
        try await run(arguments, mutation: mutation)
    }
}

/// Where the user's zsh looks for its startup files. Apps opened from the Dock or Finder don't
/// inherit shell variables, and zsh can only learn `ZDOTDIR` from the launching environment,
/// `/etc/zshenv` or `~/.zshenv`. So: the app's own environment first, else one bounded,
/// non-interactive `zsh -c` (which reads only those zshenv files). Nil means `~`.
enum ShellEnvironment {
    static func zdotdir() async -> String? {
        if let value = ProcessInfo.processInfo.environment["ZDOTDIR"] { return valid(value) }
        // A zshenv may print to stderr; only stdout and the exit status matter here.
        guard let output = try? await ProcessRunner.run(url: URL(fileURLWithPath: "/bin/zsh"),
                                                        arguments: ["-c", "print -r -- \"$ZDOTDIR\""], timeout: 3,
                                                        discardStderr: true),
              output.status == 0, output.stdout.count <= 65_536,
              let text = String(data: output.stdout, encoding: .utf8) else { return nil }
        // A zshenv may print its own lines first; the value is the last line.
        let lines = text.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        let last = lines.last == "" ? lines.dropLast().last : lines.last
        return last.flatMap(valid)
    }

    /// An absolute path with no control characters (which includes no second line), or nil.
    static func valid(_ value: String) -> String? {
        guard value.hasPrefix("/"), value.count <= 1024,
              !value.unicodeScalars.contains(where: { $0.properties.generalCategory == .control }) else { return nil }
        return value
    }
}

// Identity is pinned to the explicitly chosen regular file, never resolved via PATH.
public struct SelectedLarp: Sendable {
    let url: URL
    private let identity: FileIdentity
    public var path: String { url.path }
    public init(url: URL) throws {
        guard url.isFileURL, url.path.hasPrefix("/"), url.lastPathComponent == "larp",
              Self.isCanonical(url) else { throw ClientError.invalidExecutable }
        self.url = url
        identity = try FileIdentity(url)
    }
    func recheck() throws { guard Self.isCanonical(url), try FileIdentity(url) == identity else { throw ClientError.invalidExecutable } }

    /// The larp built into an app bundle, at `Contents/Helpers/larp`. The bundle, its folders on
    /// the way and the file must be owned by this user or root and not writable by group or others.
    public static func embedded(in appBundle: URL) throws -> SelectedLarp {
        guard let bundle = realPath(appBundle) else { throw ClientError.embeddedLarpInvalid }
        let root = URL(fileURLWithPath: bundle, isDirectory: true)
        let contents = root.appendingPathComponent("Contents", isDirectory: true)
        let helpers = contents.appendingPathComponent("Helpers", isDirectory: true)
        let larp = helpers.appendingPathComponent("larp", isDirectory: false)
        for item in [root, contents, helpers, larp] {
            var info = stat()
            guard lstat(item.path, &info) == 0, info.st_uid == getuid() || info.st_uid == 0,
                  info.st_mode & (S_IWGRP | S_IWOTH) == 0 else { throw ClientError.embeddedLarpInvalid }
        }
        do { return try SelectedLarp(url: larp) } catch { throw ClientError.embeddedLarpInvalid }
    }

    /// No symlinks, `.` or `..` on the way. Foundation's standardizing and symlink resolution
    /// drop a leading `/private`, so a path the system already gives as `/var/…` passes too.
    static func isCanonical(_ url: URL) -> Bool {
        realPath(url) == url.path || (url.standardizedFileURL == url && url.resolvingSymlinksInPath() == url)
    }

    /// The canonical path with every symlink resolved. Unlike `resolvingSymlinksInPath()`, it
    /// keeps `/private`, so apps in `/private/var` (e.g. a translocated download) still match.
    static func realPath(_ url: URL) -> String? {
        guard let resolved = realpath(url.path, nil) else { return nil }
        defer { free(resolved) }
        return String(cString: resolved)
    }
}
private struct FileIdentity: Equatable, Sendable {
    let digest: Data
    let device: UInt64; let inode: UInt64; let size: UInt64; let modified: Date; let changed: Date
    init(_ url: URL) throws {
        let fm = FileManager.default
        guard let a = try? fm.attributesOfItem(atPath: url.path), a[.type] as? FileAttributeType == .typeRegular,
              fm.isExecutableFile(atPath: url.path), let dev = a[.systemNumber] as? NSNumber,
              let ino = a[.systemFileNumber] as? NSNumber, let size = a[.size] as? NSNumber,
              let date = a[.modificationDate] as? Date, let created = a[.creationDate] as? Date else { throw ClientError.invalidExecutable }
        // Reject scripts: production selection is a native Mach-O executable only.
        guard let file = try? FileHandle(forReadingFrom: url) else { throw ClientError.invalidExecutable }
        defer { try? file.close() }
        guard size.uint64Value <= 134_217_728 else { throw ClientError.invalidExecutable }
        let magic = try file.read(upToCount: 4) ?? Data()
        let allowed: [[UInt8]] = [[0xcf,0xfa,0xed,0xfe], [0xce,0xfa,0xed,0xfe], [0xca,0xfe,0xba,0xbe], [0xca,0xfe,0xba,0xbf]]
        guard allowed.contains(Array(magic)) else { throw ClientError.invalidExecutable }
        try file.seek(toOffset: 0)
        var hash = SHA256()
        while let bytes = try file.read(upToCount: 65_536), !bytes.isEmpty { hash.update(data: bytes) }
        digest = Data(hash.finalize())
        device = dev.uint64Value; inode = ino.uint64Value; self.size = size.uint64Value; modified = date; changed = created
    }
}

struct ProcessTransport: CLITransport {
    let selected: SelectedLarp
    func run(_ arguments: [String], mutation: Bool) async throws -> ProcessOutput {
        try await ProcessRunner.run(url: selected.url, arguments: arguments, timeout: mutation ? nil : 15,
                                    recheck: { try selected.recheck() })
    }
    func run(_ arguments: [String], mutation: Bool,
             progress: @escaping @Sendable (InstallProgress) -> Void) async throws -> ProcessOutput {
        try await ProcessRunner.run(url: selected.url, arguments: arguments, timeout: mutation ? nil : 15,
                                    recheck: { try selected.recheck() }, progress: progress)
    }
    func run(_ arguments: [String], mutation: Bool, zdotdir: String) async throws -> ProcessOutput {
        try await ProcessRunner.run(url: selected.url, arguments: arguments, timeout: mutation ? nil : 15,
                                    recheck: { try selected.recheck() }, environment: ["ZDOTDIR": zdotdir])
    }
}

// Internal runner permits synthetic executables in tests; production only constructs ProcessTransport.
enum ProcessRunner {
    /// With `progress`, stderr is parsed as `provider install --progress` events instead of
    /// failing the call; a malformed or oversized stream still fails it.
    static func run(url: URL, arguments: [String], timeout: TimeInterval? = 15,
                    recheck: @escaping @Sendable () throws -> Void = {},
                    progress: (@Sendable (InstallProgress) -> Void)? = nil,
                    environment: [String: String] = [:],
                    discardStderr: Bool = false) async throws -> ProcessOutput {
        let cancellation = CancellationFlag()
        return try await withTaskCancellationHandler(operation: {
            try await withCheckedThrowingContinuation { continuation in
                DispatchQueue.global(qos: .userInitiated).async {
                    do { continuation.resume(returning: try execute(url, arguments, timeout, cancellation, recheck, progress, environment, discardStderr)) }
                    catch { continuation.resume(throwing: error) }
                }
            }
        }, onCancel: { cancellation.cancel() })
    }
    private static func execute(_ url: URL, _ arguments: [String], _ timeout: TimeInterval?,
                                _ cancellation: CancellationFlag, _ recheck: () throws -> Void,
                                _ progress: (@Sendable (InstallProgress) -> Void)?,
                                _ extra: [String: String] = [:], _ discardStderr: Bool = false) throws -> ProcessOutput {
        var stream = InstallProgressStream()
        var progressFailure: Error?
        let child = Process(), out = Pipe(), err = Pipe()
        child.executableURL = url; child.arguments = arguments
        child.standardOutput = out; child.standardError = err; child.standardInput = FileHandle.nullDevice
        // No inherited provider/account environment or user-controlled dynamic loader variables.
        // `extra` is only ever ZDOTDIR for shell-setup; it can't replace these three.
        child.environment = extra.merging(["PATH": "/usr/bin:/bin", "HOME": NSHomeDirectory(), "LANG": "en_US.UTF-8"]) { _, base in base }
        try recheck()
        if cancellation.cancelled { throw CancellationError() }
        do { try child.run() } catch { throw ClientError.commandUnavailable }
        out.fileHandleForWriting.closeFile(); err.fileHandleForWriting.closeFile()
        let handles = [out.fileHandleForReading, err.fileHandleForReading]
        defer { handles.forEach { try? $0.close() } }
        for h in handles { _ = fcntl(h.fileDescriptor, F_SETFL, O_NONBLOCK) }
        let start = ProcessInfo.processInfo.systemUptime
        var output = Data(), counts = [0, 0], ended = [false, false]
        var failure: Error?
        var stoppedAt: TimeInterval?
        while child.isRunning || !ended.allSatisfy({ $0 }) {
            let now = ProcessInfo.processInfo.systemUptime
            if failure == nil {
                if cancellation.cancelled { failure = CancellationError() }
                else if let timeout, now - start >= timeout { failure = ClientError.timedOut }
            }
            if failure != nil, stoppedAt == nil {
                stoppedAt = now
                if child.isRunning { child.terminate() }
            }
            // An install gets several seconds after SIGTERM to remove its staging folder.
            if let stop = stoppedAt, now - stop > (progress != nil ? 5 : 0.25) {
                if child.isRunning { _ = kill(child.processIdentifier, SIGKILL) }
                // Descendants may inherit pipes; never wait on or kill them.
                ended = [true, true]
            }
            for index in handles.indices where !ended[index] {
                var bytes = [UInt8](repeating: 0, count: 8192)
                let n = read(handles[index].fileDescriptor, &bytes, bytes.count)
                if n > 0 {
                    counts[index] += n
                    if counts[index] > CLIContract.limit { failure = ClientError.outputLimit }
                    else if index == 0 { output.append(contentsOf: bytes.prefix(n)) }
                    else if let progress, progressFailure == nil {
                        // Never stop the install over its progress output; the call fails after it exits.
                        do { try stream.feed(Data(bytes.prefix(n))).forEach(progress) } catch { progressFailure = error }
                    }
                } else if n == 0 { ended[index] = true }
                else if errno != EAGAIN && errno != EINTR { failure = ClientError.invalidResponse; ended[index] = true }
            }
            if child.isRunning || !ended.allSatisfy({ $0 }) { Thread.sleep(forTimeInterval: 0.002) }
        }
        child.waitUntilExit() // Only on this background queue, after draining both pipes.
        if let failure { throw failure }
        // Killed by the system (e.g. code signing) rather than exiting with a status.
        if child.terminationReason == .uncaughtSignal { throw ClientError.stopped }
        if progress != nil {
            if let progressFailure { throw progressFailure }
            try stream.finish()
        } else if !discardStderr {
            // Only the ZDOTDIR lookup discards stderr (still capped above); larp may never write there.
            guard counts[1] == 0 else { throw ClientError.invalidResponse }
        }
        return ProcessOutput(stdout: output, status: child.terminationStatus)
    }
}
private final class CancellationFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var value = false
    var cancelled: Bool { lock.lock(); defer { lock.unlock() }; return value }
    func cancel() { lock.lock(); value = true; lock.unlock() }
}
