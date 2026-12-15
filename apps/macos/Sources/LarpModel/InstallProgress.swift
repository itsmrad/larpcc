import Foundation

/// One `provider install --progress` event. larp writes them to stderr as NDJSON; stdout still
/// carries exactly one envelope.
public enum InstallProgress: Sendable, Equatable {
    case phase(String)
    case download(received: UInt64, total: UInt64?)

    static let phases: Set<String> = ["resolve", "metadata", "download", "verify", "extract", "install", "bind"]

    /// Plain words for the progress row.
    public var text: String {
        switch self {
        case let .phase(phase):
            switch phase {
            case "resolve": return "Finding the right version…"
            case "metadata": return "Reading the official release details…"
            case "download": return "Downloading…"
            case "verify": return "Checking the download against the official checksum…"
            case "extract": return "Unpacking…"
            case "install": return "Putting it in LarpCC's folder…"
            default: return "Switching your profiles to the new copy…"
            }
        case let .download(received, total):
            let format = ByteCountFormatter()
            format.countStyle = .file
            let got = format.string(fromByteCount: Int64(clamping: received))
            guard let total, total > 0 else { return "Downloading… \(got)" }
            return "Downloading… \(got) of \(format.string(fromByteCount: Int64(clamping: total)))"
        }
    }

    /// 0…1 while downloading with a known size; nil otherwise.
    public var fraction: Double? {
        guard case let .download(received, total?) = self, total > 0 else { return nil }
        return min(1, Double(received) / Double(total))
    }
}

/// Parses stderr of `provider install --progress` line by line. Any line that isn't exactly one
/// known event, a line over `maxLine` bytes or a stream over `maxTotal` bytes is an error, so
/// stderr can never carry anything else through this exception.
struct InstallProgressStream {
    static let maxLine = 256
    static let maxTotal = 262_144
    private var pending = Data()
    private var total = 0

    mutating func feed(_ bytes: Data) throws -> [InstallProgress] {
        total += bytes.count
        guard total <= Self.maxTotal else { throw ClientError.outputLimit }
        pending.append(bytes)
        var events: [InstallProgress] = []
        while let newline = pending.firstIndex(of: 10) {
            let line = pending[pending.startIndex..<newline]
            pending = Data(pending[pending.index(after: newline)...])
            events.append(try Self.event(Data(line)))
        }
        guard pending.count <= Self.maxLine else { throw ClientError.invalidResponse }
        return events
    }

    /// The stream must end on a line boundary.
    func finish() throws {
        guard pending.isEmpty else { throw ClientError.invalidResponse }
    }

    static func event(_ line: Data) throws -> InstallProgress {
        guard line.count <= maxLine, line.first == 123, line.last == 125, String(data: line, encoding: .utf8) != nil,
              let object = try? JSONSerialization.jsonObject(with: line) as? [String: Any],
              let event = object["event"] as? String else { throw ClientError.invalidResponse }
        switch event {
        case "phase":
            guard Set(object.keys) == ["event", "phase"], let phase = object["phase"] as? String,
                  InstallProgress.phases.contains(phase) else { throw ClientError.invalidResponse }
            return .phase(phase)
        case "download":
            guard Set(object.keys) == ["event", "received", "total"], let received = object["received"] as? String,
                  CLIContract.decimal(received), let count = UInt64(received) else { throw ClientError.invalidResponse }
            if object["total"] is NSNull { return .download(received: count, total: nil) }
            guard let total = object["total"] as? String, CLIContract.decimal(total), let size = UInt64(total)
            else { throw ClientError.invalidResponse }
            return .download(received: count, total: size)
        default:
            throw ClientError.invalidResponse
        }
    }
}
