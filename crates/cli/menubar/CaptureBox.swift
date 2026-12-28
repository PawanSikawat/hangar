import AppKit

/// A panel that takes typing without making Hangar's app the active one.
private final class Panel: NSPanel {
    override var canBecomeKey: Bool { true }
}

/// The capture box: a panel over any app. Return saves, Shift+Return starts a new line, Esc closes. What was typed is
/// kept whenever it cannot be saved, and a line says why. The first line becomes the item's title.
final class CaptureBox: NSObject, NSTextViewDelegate {
    private let panel: Panel
    private let text = NSTextView()
    private let placeholder = NSTextField(labelWithString: "What do you want to remember or do?")
    private let message = NSTextField(labelWithString: "")
    private let hint = NSTextField(labelWithString: "")
    private let action = NSButton(title: "", target: nil, action: nil)
    private var busy = false
    /// Set by the delegate: save these words; call back with nil when done, or with what went wrong.
    var save: ((String, @escaping (CaptureOutcome) -> Void) -> Void)?
    /// Start Hangar, then save once it answers.
    var startAndSave: ((String, @escaping (CaptureOutcome) -> Void) -> Void)?
    private var stopped = false

    override init() {
        panel = Panel(contentRect: NSRect(x: 0, y: 0, width: 520, height: 170), styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true)
        super.init()
        panel.level = .floating
        panel.isFloatingPanel = true
        panel.hidesOnDeactivate = false
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = true
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]

        let back = NSVisualEffectView(frame: panel.contentRect(forFrameRect: panel.frame))
        back.material = .popover
        back.state = .active
        back.wantsLayer = true
        back.layer?.cornerRadius = 12
        back.layer?.masksToBounds = true
        panel.contentView = back

        let scroll = NSScrollView(frame: NSRect(x: 14, y: 52, width: 492, height: 104))
        scroll.drawsBackground = false
        scroll.hasVerticalScroller = true
        text.frame = scroll.bounds
        text.autoresizingMask = [.width]
        text.isRichText = false
        text.allowsUndo = true
        text.font = .systemFont(ofSize: 15)
        text.drawsBackground = false
        text.textContainerInset = NSSize(width: 2, height: 4)
        text.isVerticallyResizable = true
        text.delegate = self
        scroll.documentView = text
        back.addSubview(scroll)

        placeholder.frame = NSRect(x: 20, y: 130, width: 480, height: 20)
        placeholder.textColor = .placeholderTextColor
        placeholder.font = .systemFont(ofSize: 15)
        back.addSubview(placeholder)

        message.frame = NSRect(x: 16, y: 30, width: 488, height: 18)
        message.font = .systemFont(ofSize: 12)
        message.lineBreakMode = .byTruncatingTail
        back.addSubview(message)

        hint.frame = NSRect(x: 16, y: 8, width: 330, height: 16)
        hint.font = .systemFont(ofSize: 11)
        hint.textColor = .secondaryLabelColor
        back.addSubview(hint)

        action.frame = NSRect(x: 340, y: 4, width: 170, height: 24)
        action.bezelStyle = .rounded
        action.target = self
        action.action = #selector(startAndSavePressed)
        action.isHidden = true
        back.addSubview(action)
        reset()
    }

    private func reset() {
        message.stringValue = ""
        stopped = false
        action.isHidden = true
        hint.stringValue = "Return saves · Shift+Return new line · Esc closes"
        placeholder.isHidden = !text.string.isEmpty
    }

    func toggle() {
        if panel.isVisible { close() } else { show() }
    }

    func show() {
        reset()
        if let screen = NSScreen.main {
            let f = screen.visibleFrame
            panel.setFrameOrigin(NSPoint(x: f.midX - panel.frame.width / 2, y: f.maxY - panel.frame.height - f.height * 0.22))
        }
        panel.orderFrontRegardless()
        panel.makeKey()
        panel.makeFirstResponder(text)
    }

    func close() {
        panel.orderOut(nil)
    }

    /// Hangar is not running: keep the text and offer to start it.
    func showStopped() {
        stopped = true
        busy = false
        message.stringValue = ""
        hint.stringValue = "Hangar is not running. Your text is kept."
        action.title = "Start Hangar and save"
        action.isHidden = false
    }

    func showFailure(_ why: String) {
        busy = false
        stopped = false
        action.isHidden = true
        hint.stringValue = "Return saves · Shift+Return new line · Esc closes"
        message.textColor = .systemRed
        message.stringValue = why
    }

    private func finish(_ outcome: CaptureOutcome) {
        switch outcome {
        case .saved:
            busy = false
            message.textColor = .systemGreen
            message.stringValue = "✓ Captured"
            text.string = ""
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.6) { [weak self] in self?.close() }
        case .stopped: showStopped()
        case .failed(let why): showFailure(why)
        }
    }

    private func submit() {
        let words = text.string.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !words.isEmpty, !busy else { return }
        busy = true
        message.textColor = .secondaryLabelColor
        message.stringValue = "Saving…"
        action.isHidden = true
        save?(words) { [weak self] outcome in DispatchQueue.main.async { self?.finish(outcome) } }
    }

    @objc private func startAndSavePressed() {
        let words = text.string.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !words.isEmpty, !busy else { return }
        busy = true
        message.textColor = .secondaryLabelColor
        message.stringValue = "Saving…"
        action.isHidden = true
        startAndSave?(words) { [weak self] outcome in DispatchQueue.main.async { self?.finish(outcome) } }
    }

    // MARK: NSTextViewDelegate

    func textDidChange(_ notification: Notification) {
        placeholder.isHidden = !text.string.isEmpty
        if !busy { message.stringValue = "" }
    }

    func textView(_ textView: NSTextView, doCommandBy selector: Selector) -> Bool {
        if selector == #selector(NSResponder.insertNewline(_:)) {
            if NSEvent.modifierFlags.contains(.shift) { textView.insertNewlineIgnoringFieldEditor(nil) } else { submit() }
            return true
        }
        if selector == #selector(NSResponder.cancelOperation(_:)) {
            close()
            return true
        }
        return false
    }
}

enum CaptureOutcome {
    case saved
    case stopped
    case failed(String)
}
