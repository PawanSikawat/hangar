import Foundation

/// What `GET /api/app/status` says.
struct Status {
    var waiting = 0
    var critical = 0
    var paused = false
    var awayUntil: Date? = nil
    var awayCriticalThrough = false
    var hotkey = "ctrl+option+h"
    /// The running Hangar's own version (not the program on disk's).
    var version = ""
}

/// What `hangar app connect` said.
struct Connection {
    var serving: Bool
    var listen: String?
    var token: String?
    var version: String
    var hotkey: String
    /// The AI tools that failed Verify safety's `app-channel` line: Hangar refuses the app's session while any did.
    var refused: [String]
}

enum ClientError: Error {
    /// The Hangar program is missing, not the user's, writable by others, or would not run.
    case notFound
    /// Hangar is not running.
    case stopped
    /// The session is refused (it ended, or a tool failed its safety check).
    case refused([String])
    /// Hangar answered with a reason.
    case server(String)
}

/// The one place the app reaches Hangar: the program it runs, then HTTP to the loopback address the program names.
final class Client {
    let binary: String
    let home: String
    let version: String
    private(set) var listen: String?
    private var token: String?
    /// Nothing cached or stored, and no proxy: the token goes to the loopback address and nowhere else.
    private let session: URLSession = {
        let c = URLSessionConfiguration.ephemeral
        c.connectionProxyDictionary = [:]
        c.urlCache = nil
        c.httpCookieStorage = nil
        c.httpShouldSetCookies = false
        return URLSession(configuration: c)
    }()

    init(binary: String, home: String, version: String) {
        self.binary = binary
        self.home = home
        self.version = version
    }

    /// The Hangar program, only when it is the user's own and no one else can change it.
    private func trustedBinary() -> Bool {
        var st = stat()
        guard stat(binary, &st) == 0, (st.st_mode & S_IFMT) == S_IFREG else { return false }
        // Not a setuid or setgid program, and the folder it is in is the user's or root's and nobody else can change it.
        var dir = stat()
        let parent = (binary as NSString).deletingLastPathComponent
        guard stat(parent, &dir) == 0, (dir.st_uid == getuid() || dir.st_uid == 0), (dir.st_mode & 0o022) == 0 else { return false }
        return (st.st_uid == getuid() || st.st_uid == 0) && (st.st_mode & 0o022) == 0 && (st.st_mode & (S_ISUID | S_ISGID)) == 0 && access(binary, X_OK) == 0
    }

    /// Whether `listen` (`host:port`) is a loopback address: 127.x.x.x, `[::1]` or `localhost`, with a numeric port.
    static func isLoopback(_ listen: String) -> Bool {
        guard let colon = listen.lastIndex(of: ":") else { return false }
        let host = String(listen[..<colon])
        let port = String(listen[listen.index(after: colon)...])
        guard !port.isEmpty, port.count <= 5, port.allSatisfy({ $0.isNumber && $0.isASCII }) else { return false }
        if host == "localhost" || host == "[::1]" { return true }
        let parts = host.split(separator: ".", omittingEmptySubsequences: false)
        return parts.count == 4 && parts[0] == "127" && parts.allSatisfy { !$0.isEmpty && $0.count <= 3 && $0.allSatisfy { $0.isNumber && $0.isASCII } && Int($0)! <= 255 }
    }

    /// Run `hangar app connect`: whether Hangar runs, where, and (running) a session, read from the pipe.
    func connect() throws -> Connection {
        guard trustedBinary() else { throw ClientError.notFound }
        let p = Process()
        p.executableURL = URL(fileURLWithPath: binary)
        p.arguments = ["--home", home, "app", "connect", "--app-version", version]
        let out = Pipe()
        p.standardOutput = out
        p.standardError = FileHandle.nullDevice
        p.standardInput = FileHandle.nullDevice
        do { try p.run() } catch { throw ClientError.notFound }
        let data = out.fileHandleForReading.readDataToEndOfFile()
        p.waitUntilExit()
        guard p.terminationStatus == 0,
              let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let serving = json["serving"] as? Bool else { throw ClientError.notFound }
        let c = Connection(
            serving: serving,
            listen: json["listen"] as? String,
            token: json["token"] as? String,
            version: json["version"] as? String ?? "",
            hotkey: json["capture_hotkey"] as? String ?? "ctrl+option+h",
            refused: json["refused"] as? [String] ?? [])
        listen = serving ? c.listen : nil
        token = serving ? c.token : nil
        if !c.refused.isEmpty { throw ClientError.refused(c.refused) }
        return c
    }

    private func request(_ method: String, _ path: String, body: [String: Any]? = nil) throws -> Data {
        guard let listen = listen, let token = token else { throw ClientError.stopped }
        // The session goes to this computer only: never to a LAN address, a name, or a host hidden in a user-info part.
        guard Client.isLoopback(listen) else { throw ClientError.server("Hangar listens on an address that is not this computer's; the app will not send its session there") }
        guard let url = URL(string: "http://\(listen)\(path)") else { throw ClientError.stopped }
        var req = URLRequest(url: url, timeoutInterval: 10)
        req.httpMethod = method
        req.setValue("1", forHTTPHeaderField: "X-Hangar")
        req.setValue(token, forHTTPHeaderField: "X-Hangar-Token")
        if let body = body {
            req.setValue("application/json", forHTTPHeaderField: "Content-Type")
            req.httpBody = try? JSONSerialization.data(withJSONObject: body)
        }
        let done = DispatchSemaphore(value: 0)
        var result: (Data?, URLResponse?, Error?) = (nil, nil, nil)
        session.dataTask(with: req) { d, r, e in
            result = (d, r, e)
            done.signal()
        }.resume()
        done.wait()
        guard let http = result.1 as? HTTPURLResponse else { throw ClientError.stopped }
        let data = result.0 ?? Data()
        let message = ((try? JSONSerialization.jsonObject(with: data)) as? [String: Any])?["error"] as? String
        switch http.statusCode {
        case 200..<300: return data
        case 403:
            let tools = ((try? JSONSerialization.jsonObject(with: data)) as? [String: Any])?["tools"] as? [String] ?? []
            throw tools.isEmpty ? ClientError.server("403") : ClientError.refused(tools)
        default: throw ClientError.server(message ?? "HTTP \(http.statusCode)")
        }
    }

    /// Ask again after a 403 (the session ended: Sign out everywhere, a restart of Hangar) with a new session.
    private func withReconnect<T>(_ call: () throws -> T) throws -> T {
        do { return try call() } catch ClientError.server("403") {
            let c = try connect()
            if !c.serving { throw ClientError.stopped }
            return try call()
        }
    }

    func status() throws -> Status {
        let data = try withReconnect { try request("GET", "/api/app/status") }
        guard let j = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { throw ClientError.server("unreadable answer") }
        var s = Status()
        s.waiting = j["waiting"] as? Int ?? 0
        s.critical = j["critical"] as? Int ?? 0
        s.paused = j["paused"] as? Bool ?? false
        s.hotkey = j["capture_hotkey"] as? String ?? s.hotkey
        s.version = j["version"] as? String ?? ""
        if let away = j["away"] as? [String: Any] {
            let f = ISO8601DateFormatter()
            f.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
            let plain = ISO8601DateFormatter()
            if let u = away["until"] as? String { s.awayUntil = f.date(from: u) ?? plain.date(from: u) }
            s.awayCriticalThrough = away["critical_through"] as? Bool ?? false
        }
        return s
    }

    func capture(_ text: String) throws {
        _ = try withReconnect { try request("POST", "/api/items/capture", body: ["text": text]) }
    }

    func setPaused(_ paused: Bool) throws {
        _ = try withReconnect { try request("POST", "/api/pause", body: ["paused": paused]) }
    }

    /// `hangar open --page <page>`: a one-time link in the browser. The page is one of inbox, items, settings.
    func open(page: String) {
        guard trustedBinary(), ["inbox", "items", "settings"].contains(page) else { return }
        let p = Process()
        p.executableURL = URL(fileURLWithPath: binary)
        p.arguments = ["--home", home, "open", "--page", page]
        p.standardOutput = FileHandle.nullDevice
        p.standardError = FileHandle.nullDevice
        p.standardInput = FileHandle.nullDevice
        try? p.run()
    }

    /// The user's login shell when it is one that takes POSIX `-l -c` (and is listed in /etc/shells), else zsh.
    private func loginShell() -> String {
        let mine = ProcessInfo.processInfo.environment["SHELL"] ?? ""
        let listed = ((try? String(contentsOfFile: "/etc/shells", encoding: .utf8)) ?? "").split(separator: "\n").map(String.init)
        let name = (mine as NSString).lastPathComponent
        if ["sh", "bash", "zsh", "ksh", "dash"].contains(name), listed.contains(mine), access(mine, X_OK) == 0 { return mine }
        return "/bin/zsh"
    }

    /// Start Hangar through the user's login shell (so the AI tools find the user's PATH). The shell, not this app,
    /// appends to `state/serve.log`.
    func startHangar() {
        guard trustedBinary() else { return }
        let shell = loginShell()
        let p = Process()
        p.executableURL = URL(fileURLWithPath: shell)
        p.arguments = ["-l", "-c", "mkdir -p \"$1/state\"; exec \"$0\" --home \"$1\" serve >>\"$1/state/serve.log\" 2>&1", binary, home]
        p.standardOutput = FileHandle.nullDevice
        p.standardError = FileHandle.nullDevice
        p.standardInput = FileHandle.nullDevice
        try? p.run()
    }
}
