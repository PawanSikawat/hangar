import AppKit
import ServiceManagement

/// What the menu says, one state at a time.
enum Mode {
    case connecting
    case stopped
    case notFound
    case refused([String])
    /// The Hangar program is there but may not be run (why).
    case untrusted(String)
    /// Hangar is running but the app could not use its answer (why, in words).
    case unanswered(String)
    case running(Status)
}

final class AppDelegate: NSObject, NSApplicationDelegate, NSMenuDelegate {
    private let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
    private let menu = NSMenu()
    private let hotkey = Hotkey()
    private let box = CaptureBox()
    private var client: Client!
    private var mode = Mode.connecting
    private var hotkeySpec = "ctrl+option+h"
    private var hotkeyResult = Hotkey.Result.off
    private var versionNote: String?
    private let work = DispatchQueue(label: "hangar.work")
    private var timer: Timer?
    private var lastRefresh = Date.distantPast
    /// What the last failed action says, shown once in the menu.
    private var flash: String?

    func applicationDidFinishLaunching(_ notification: Notification) {
        let info = Bundle.main.infoDictionary ?? [:]
        client = Client(
            binary: info["HangarBinary"] as? String ?? "",
            home: info["HangarHome"] as? String ?? "",
            version: info["CFBundleShortVersionString"] as? String ?? "")
        menu.delegate = self
        item.menu = menu
        box.save = { [weak self] words, done in self?.saveCapture(words, startFirst: false, done: done) }
        box.startAndSave = { [weak self] words, done in self?.saveCapture(words, startFirst: true, done: done) }
        Hotkey.onPress = { [weak self] in
            guard let self = self else { return }
            switch self.mode {
            case .connecting, .notFound, .refused, .unanswered, .untrusted: return
            default: self.box.toggle()
            }
        }
        render()
        refresh(startIfLoginItem: true)
        timer = Timer.scheduledTimer(withTimeInterval: 15, repeats: true) { [weak self] _ in self?.refresh(startIfLoginItem: false) }
    }

    // MARK: talking to Hangar

    /// Connect (while there is no session) and read the numbers.
    private func refresh(startIfLoginItem: Bool) {
        DispatchQueue.main.async {
            let current = self.mode
            let spec = self.hotkeySpec
            self.work.async { self.refreshNow(current: current, spec: spec, startIfLoginItem: startIfLoginItem) }
        }
    }

    private func refreshNow(current: Mode, spec: String, startIfLoginItem: Bool) {
        var next = Mode.stopped
        var hot = spec
        do {
            if case .running = current {} else if case .unanswered = current {} else {
                var c = try client.connect()
                if !c.serving && startIfLoginItem && SMAppService.mainApp.status == .enabled {
                    // A login item starts Hangar when it is not running.
                    client.startHangar()
                    for _ in 0..<20 where !c.serving {
                        Thread.sleep(forTimeInterval: 0.5)
                        c = try client.connect()
                    }
                }
                hot = c.hotkey
                if !c.serving {
                    DispatchQueue.main.async { self.set(.stopped, hotkey: hot) }
                    return
                }
            }
            let s = try client.status()
            hot = s.hotkey
            next = .running(s)
            // The note compares with the version the running Hangar says it is.
            let other = s.version == client.version || s.version.isEmpty ? nil : s.version
            DispatchQueue.main.async { self.versionNote = other }
        } catch ClientError.notFound {
            next = .notFound
        } catch ClientError.untrusted(let why) {
            next = .untrusted(why)
        } catch ClientError.refused(let tools) {
            next = .refused(tools)
        } catch ClientError.stopped {
            next = .stopped
        } catch ClientError.server(let why) {
            // Connect said Hangar runs, and then it could not be used: said in its own words.
            if why.hasPrefix("Hangar listens on") {
                next = .unanswered("\(why).")
            } else if why == "unreadable answer" {
                next = .unanswered("Its answer could not be read.")
            } else {
                next = .unanswered("It did not answer the app (\(why)). Restart it (an older version?) or run `hangar app install`.")
            }
        } catch {
            next = .stopped
        }
        DispatchQueue.main.async { self.set(next, hotkey: hot) }
    }

    private func set(_ next: Mode, hotkey spec: String) {
        mode = next
        if spec != hotkeySpec || hotkeyResult == .off && spec != "off" || hotkeyResult == .taken {
            hotkeySpec = spec
            hotkeyResult = hotkey.register(spec)
        }
        lastRefresh = Date()
        render()
    }

    private func saveCapture(_ words: String, startFirst: Bool, done: @escaping (CaptureOutcome) -> Void) {
        let running = { if case .running = self.mode { return true }; return false }()
        work.async { [self] in
            do {
                if startFirst {
                    client.startHangar()
                    var up = false
                    for _ in 0..<40 {
                        Thread.sleep(forTimeInterval: 0.5)
                        if let c = try? client.connect(), c.serving { up = true; break }
                    }
                    if !up { done(.failed("Hangar did not start. Open it from a terminal with `hangar serve`; your text is kept.")); return }
                } else if !running {
                    let c = try client.connect()
                    if !c.serving { done(.stopped); return }
                }
                try client.capture(words)
                done(.saved)
                refresh(startIfLoginItem: false)
            } catch ClientError.stopped {
                done(.stopped)
            } catch ClientError.refused(let tools) {
                done(.failed("Not connected: \(tools.joined(separator: " and ")) failed its safety check for the menu bar app. Verify it again in AI tools."))
            } catch ClientError.notFound {
                done(.failed("Could not reconnect to Hangar. Your text is kept. Open Hangar from the menu, or run `hangar serve`."))
            } catch ClientError.server(let why) {
                done(.failed(why == "403" ? "Could not reconnect to Hangar. Your text is kept. Open Hangar from the menu, or run `hangar serve`." : "Not saved: \(why). Your text is kept."))
            } catch {
                done(.stopped)
            }
        }
    }

    // MARK: the icon and the menu

    private func render() {
        guard let button = item.button else { return }
        var paused = false
        var count = 0
        var critical = false
        var off = false
        switch mode {
        case .running(let s): paused = s.paused; count = s.waiting; critical = s.critical > 0
        case .connecting, .stopped, .notFound, .refused, .unanswered, .untrusted: off = true
        }
        button.image = Icon.image(paused: paused)
        button.appearsDisabled = off
        let title = NSMutableAttributedString(string: count > 0 ? " \(count)" : "")
        if critical {
            title.append(NSAttributedString(string: " ●", attributes: [.foregroundColor: NSColor.systemRed]))
        }
        button.attributedTitle = title
        rebuildMenu()
    }

    private func line(_ text: String, enabled: Bool = false) -> NSMenuItem {
        let i = NSMenuItem(title: text, action: nil, keyEquivalent: "")
        i.isEnabled = enabled
        return i
    }

    private func note(_ text: String, warn: Bool = false) -> NSMenuItem {
        let i = line(text)
        i.attributedTitle = NSAttributedString(string: text, attributes: [
            .font: NSFont.menuFont(ofSize: 11),
            .foregroundColor: warn ? NSColor.systemOrange : NSColor.secondaryLabelColor,
        ])
        return i
    }

    private func action(_ title: String, _ sel: Selector, enabled: Bool = true) -> NSMenuItem {
        let i = NSMenuItem(title: title, action: enabled ? sel : nil, keyEquivalent: "")
        i.target = self
        return i
    }

    private func rebuildMenu() {
        menu.removeAllItems()
        let sep = { NSMenuItem.separator() }
        var running = false
        var paused = false
        switch mode {
        case .connecting:
            menu.addItem(line("Connecting to Hangar…"))
        case .unanswered(let why):
            menu.addItem(line("Hangar is running"))
            menu.addItem(note(why, warn: true))
        case .untrusted(let why):
            menu.addItem(line("Hangar was found, but not run"))
            menu.addItem(note("Its program may not be run: \(why). Fix that, or run `hangar app install` from the right place.", warn: true))
        case .stopped:
            menu.addItem(line("Hangar is not running"))
            menu.addItem(note("Your text is kept if you capture now."))
        case .notFound:
            menu.addItem(line("Hangar was not found"))
            menu.addItem(note("This app was built for another version. Run `hangar app install` in a terminal.", warn: true))
        case .refused(let tools):
            let t = tools.joined(separator: " and ")
            menu.addItem(line("Hangar is running"))
            menu.addItem(note("Not connected: \(t) failed its safety check for the menu bar app. Verify \(t) again in AI tools.", warn: true))
        case .running(let s):
            running = true
            paused = s.paused
            if s.critical > 0 {
                menu.addItem(line("\(s.waiting) waiting, \(s.critical) critical"))
            } else if s.waiting > 0 {
                menu.addItem(line("\(s.waiting) waiting for you"))
            } else {
                menu.addItem(line("Nothing waiting"))
            }
            if let until = s.awayUntil {
                let f = DateFormatter()
                f.dateFormat = "EEE HH:mm"
                menu.addItem(note("You are away until \(f.string(from: until))." + (s.awayCriticalThrough ? " Critical alerts still come through." : "")))
            }
        }
        if let v = versionNote, running {
            menu.addItem(note("This app is for Hangar \(client.version); Hangar is \(v). Run `hangar app install`.", warn: true))
        }
        let keys = Hotkey.symbols(hotkeySpec)
        if hotkeyResult == .taken, let k = keys ?? Optional(hotkeySpec) {
            menu.addItem(note("\(k) is used by another app: change it in Settings.", warn: true))
        } else if hotkeyResult == .invalid {
            menu.addItem(note("The capture hotkey is not valid: change it in Settings.", warn: true))
        }
        menu.addItem(sep())
        if let f = flash {
            menu.addItem(note(f, warn: true))
            flash = nil
        }
        var inbox = "Open Inbox"
        if case .running(let s) = mode, s.waiting > 0 { inbox += " (\(s.waiting))" }
        switch mode {
        case .stopped:
            menu.addItem(action("Start Hangar", #selector(startHangar)))
        case .notFound, .untrusted: break
        case .connecting: menu.addItem(action("Open Inbox", #selector(openInbox), enabled: false))
        default: menu.addItem(action(inbox, #selector(openInbox), enabled: true))
        }
        let capture = action("Capture…", #selector(showCapture), enabled: { if case .notFound = mode { return false }; if case .connecting = mode { return false }; if case .refused = mode { return false }; if case .unanswered = mode { return false }; if case .untrusted = mode { return false }; return true }())
        menu.addItem(capture)
        if let k = keys, hotkeyResult != .taken, hotkeyResult != .invalid { capture.title = "Capture…   \(k)" }
        if running {
            menu.addItem(sep())
            menu.addItem(action(paused ? "Resume everything" : "Pause everything", #selector(togglePause)))
            if paused { menu.addItem(note("Schedules and event sources are paused. Manual runs still work.")) }
        }
        switch mode {
        case .notFound, .untrusted:
            menu.addItem(sep())
            menu.addItem(action("Quit menu bar app", #selector(quit)))
            return
        default: break
        }
        menu.addItem(sep())
        let login = action("Start Hangar at login", #selector(toggleLogin))
        login.state = SMAppService.mainApp.status == .enabled ? .on : .off
        menu.addItem(login)
        menu.addItem(action("Change hotkey…", #selector(changeHotkey)))
        menu.addItem(sep())
        menu.addItem(action("Quit menu bar app", #selector(quit)))
    }

    func menuWillOpen(_ menu: NSMenu) {
        rebuildMenu()
        if Date().timeIntervalSince(lastRefresh) > 1 { refresh(startIfLoginItem: false) }
    }

    // MARK: actions

    @objc private func openInbox() { work.async { self.client.open(page: "inbox") } }
    @objc private func changeHotkey() { work.async { self.client.open(page: "settings") } }
    @objc private func showCapture() { box.show() }
    @objc private func startHangar() {
        mode = .connecting
        render()
        // Hangar takes a while to start: wait for it (up to 20 s) before saying it is not running.
        work.async {
            self.client.startHangar()
            for _ in 0..<40 {
                Thread.sleep(forTimeInterval: 0.5)
                if let c = try? self.client.connect(), c.serving { break }
            }
            self.refresh(startIfLoginItem: false)
        }
    }
    @objc private func togglePause() {
        guard case .running(let s) = mode else { return }
        work.async {
            do { try self.client.setPaused(!s.paused) } catch {
                DispatchQueue.main.async { self.flash = s.paused ? "Could not resume everything." : "Could not pause everything." }
            }
            self.refresh(startIfLoginItem: false)
        }
    }
    @objc private func toggleLogin() {
        do {
            if SMAppService.mainApp.status == .enabled { try SMAppService.mainApp.unregister() } else { try SMAppService.mainApp.register() }
        } catch {
            flash = "Could not change Start Hangar at login."
        }
        rebuildMenu()
    }
    /// Quitting the app never stops Hangar.
    @objc private func quit() { NSApplication.shared.terminate(nil) }
}

/// The menu bar glyph, drawn as a template image so macOS tints it for light and dark bars.
enum Icon {
    static func image(paused: Bool) -> NSImage {
        let img = NSImage(size: NSSize(width: 18, height: 18), flipped: false) { _ in
            NSColor.black.setStroke()
            let hangar = NSBezierPath()
            hangar.lineWidth = 1.6
            hangar.lineCapStyle = .round
            hangar.lineJoinStyle = .round
            hangar.move(to: NSPoint(x: 3.5, y: 4)); hangar.line(to: NSPoint(x: 3.5, y: 8.5))
            hangar.appendArc(withCenter: NSPoint(x: 9, y: 8.5), radius: 5.5, startAngle: 180, endAngle: 0, clockwise: true)
            hangar.line(to: NSPoint(x: 14.5, y: 4))
            hangar.move(to: NSPoint(x: 2.5, y: 4)); hangar.line(to: NSPoint(x: 15.5, y: 4))
            if paused {
                hangar.move(to: NSPoint(x: 7, y: 6.5)); hangar.line(to: NSPoint(x: 7, y: 10.5))
                hangar.move(to: NSPoint(x: 11, y: 6.5)); hangar.line(to: NSPoint(x: 11, y: 10.5))
            } else {
                hangar.move(to: NSPoint(x: 6.5, y: 4)); hangar.line(to: NSPoint(x: 6.5, y: 7))
                hangar.line(to: NSPoint(x: 11.5, y: 7)); hangar.line(to: NSPoint(x: 11.5, y: 4))
            }
            hangar.stroke()
            return true
        }
        img.isTemplate = true
        return img
    }
}
