import Foundation
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

/// A profile's sign-in state, from `status NAME --json` (`status.account`). Display only and
/// never stored; email and plan are not shown here.
public enum SignInState: Sendable, Equatable {
    case signedIn, signedOut
    /// The official status command answered with something other than signed in or out.
    case unknown
    /// The official client's status isn't admitted (unverified launch is off).
    case notVerified
    /// The profile can't be checked yet: its command line is off or no copy is chosen.
    case unavailable

    init(wire: String) {
        switch wire {
        case "signed_in": self = .signedIn
        case "signed_out": self = .signedOut
        case "not_qualified": self = .notVerified
        case "unavailable": self = .unavailable
        default: self = .unknown
        }
    }

    public var title: String {
        switch self {
        case .signedIn: return "Signed in"
        case .signedOut: return "Not signed in"
        case .unknown: return "Unknown"
        case .notVerified: return "Locked"
        case .unavailable: return "Not available"
        }
    }
}

/// `shell-setup zsh --apply` data. `revision` is null: the registry isn't touched.
struct ShellSetupResult: Decodable {
    let shell: String
    /// The startup file larp read or changed (it follows `ZDOTDIR`). Display only.
    let rc_path: String
    /// `printed`, `applied` or `unchanged`.
    let outcome: String
    /// The backup larp made first; null when there was no startup file to back up.
    let backup_path: String?

    var message: String {
        if outcome == "unchanged" { return "Your terminal already knows LarpCC's commands (\(rc_path))." }
        return backup_path == nil
            ? "LarpCC created \(rc_path) with its commands."
            : "LarpCC added its commands to \(rc_path) and saved a backup."
    }
}

/// The sign-in state plus the account's email and plan when the official client reports them
/// (display only, never stored: D25/D26).
public struct SignInInfo: Sendable, Equatable {
    public let state: SignInState
    public let email: String?
    public let plan: String?
    public init(state: SignInState, email: String? = nil, plan: String? = nil) {
        self.state = state
        self.email = state == .signedIn ? email : nil
        self.plan = state == .signedIn ? plan : nil
    }
}

/// `status.account` data; only what the app shows is decoded.
struct AccountStatus: Decodable {
    struct Account: Decodable { let state: String; let email: String?; let plan: String? }
    let profile: WireProfile
    let account: Account
}

/// The interactive larp commands the app opens in Terminal. They never run with `--json`:
/// the official client needs the terminal (`json_native_io`).
public enum TerminalCommand: Sendable, Equatable {
    case run, login, logout

    /// larp's arguments for a profile, e.g. `cc login NAME --yes`.
    public func arguments(profile name: String) throws -> [String] {
        guard LarpNames.isValidProfile(name) else { throw ClientError.invalidName }
        switch self {
        case .run: return ["cc", "run", name]
        case .login: return ["cc", "login", name, "--yes"]
        case .logout: return ["cc", "logout", name, "--yes"]
        }
    }
}

/// The private `.command` file the app opens in Terminal: it removes itself, then `exec`s the
/// bundled larp with fixed, single-quoted arguments. Nothing from the user's shell setup is used.
public enum TerminalScript {
    /// POSIX single-quoting: no expansion of any kind happens inside the quotes.
    public static func quote(_ word: String) -> String {
        "'" + word.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }

    /// The command line a user can paste into a terminal themselves.
    public static func commandLine(larp: String, arguments: [String]) -> String {
        ([larp] + arguments).map(quote).joined(separator: " ")
    }

    public static func contents(larp: String, arguments: [String]) -> String {
        """
        #!/bin/sh
        # Written by LarpCC for one command. It deletes itself, then runs larp in this window.
        rm -f -- "$0"
        exec \(commandLine(larp: larp, arguments: arguments))

        """
    }

    /// Writes the script as a new 0700 file inside `folder` (created 0700 and owned by this
    /// user; a link or a shared folder is refused) and returns its URL.
    public static func write(larp: String, arguments: [String], in folder: URL) throws -> URL {
        guard larp.hasPrefix("/") else { throw ClientError.invalidExecutable }
        if mkdir(folder.path, 0o700) != 0 && errno != EEXIST { throw ClientError.refused(code: "io") }
        var info = stat()
        guard lstat(folder.path, &info) == 0, info.st_mode & S_IFMT == S_IFDIR, info.st_uid == getuid(),
              info.st_mode & 0o077 == 0 else { throw ClientError.refused(code: "unsafe_path") }
        let url = folder.appendingPathComponent("larpcc-\(UUID().uuidString).command", isDirectory: false)
        let fd = open(url.path, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW, 0o700)
        guard fd >= 0 else { throw ClientError.refused(code: "io") }
        defer { close(fd) }
        let bytes = Array(contents(larp: larp, arguments: arguments).utf8)
        guard fchmod(fd, 0o700) == 0, bytes.withUnsafeBytes({ systemWrite(fd, $0.baseAddress, $0.count) }) == bytes.count
        else { unlink(url.path); throw ClientError.refused(code: "io") }
        return url
    }

    private static func systemWrite(_ fd: Int32, _ buffer: UnsafeRawPointer?, _ count: Int) -> Int {
        #if canImport(Darwin)
        return Darwin.write(fd, buffer, count)
        #else
        return Glibc.write(fd, buffer, count)
        #endif
    }
}

/// A profile's initials badge (D72), drawn over its provider logo inside LarpCC only.
public enum ProfileInitials {
    /// From the name: the first letter plus a trailing number ("codex1" → C1, "claude-2" → C2),
    /// or the first letters of the first two words ("codex-work" → CW, "Anupam Das" → AD).
    public static func derive(_ name: String) -> String {
        let words = name.split(whereSeparator: { !$0.isLetter && !$0.isNumber }).map(String.init)
        guard let first = words.first, let initial = first.first else { return "?" }
        if words.count >= 2 {
            let second = words[1]
            let tail = second.allSatisfy(\.isNumber) ? String(second.prefix(2)) : String(second.prefix(1))
            return (String(initial) + tail).uppercased()
        }
        let digits = String(first.reversed().prefix(while: \.isNumber).reversed())
        if !digits.isEmpty, digits.count < first.count { return (String(initial) + String(digits.suffix(2))).uppercased() }
        return String(initial).uppercased()
    }

    /// The user's own initials: letters and digits only, uppercased, at most 3; nil when empty.
    public static func clean(_ custom: String) -> String? {
        let kept = String(custom.uppercased().filter { $0.isLetter || $0.isNumber }.prefix(3))
        return kept.isEmpty ? nil : kept
    }
}
