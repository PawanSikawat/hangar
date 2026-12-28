import Carbon.HIToolbox

/// A global shortcut from `capture_hotkey` (`ctrl+option+h`, or `off`), by Carbon's `RegisterEventHotKey`: it needs no
/// Accessibility permission. It is registered exclusive, so a combination another app already holds is refused (`.taken`).
final class Hotkey {
    static var onPress: (() -> Void)?
    private static var handlerInstalled = false
    private var ref: EventHotKeyRef?
    /// What is registered now, as written in the settings.
    private(set) var current = "off"

    /// The key codes of the keys a hotkey may name (ANSI layout).
    private static let codes: [String: Int] = [
        "a": kVK_ANSI_A, "b": kVK_ANSI_B, "c": kVK_ANSI_C, "d": kVK_ANSI_D, "e": kVK_ANSI_E, "f": kVK_ANSI_F, "g": kVK_ANSI_G,
        "h": kVK_ANSI_H, "i": kVK_ANSI_I, "j": kVK_ANSI_J, "k": kVK_ANSI_K, "l": kVK_ANSI_L, "m": kVK_ANSI_M, "n": kVK_ANSI_N,
        "o": kVK_ANSI_O, "p": kVK_ANSI_P, "q": kVK_ANSI_Q, "r": kVK_ANSI_R, "s": kVK_ANSI_S, "t": kVK_ANSI_T, "u": kVK_ANSI_U,
        "v": kVK_ANSI_V, "w": kVK_ANSI_W, "x": kVK_ANSI_X, "y": kVK_ANSI_Y, "z": kVK_ANSI_Z,
        "0": kVK_ANSI_0, "1": kVK_ANSI_1, "2": kVK_ANSI_2, "3": kVK_ANSI_3, "4": kVK_ANSI_4, "5": kVK_ANSI_5, "6": kVK_ANSI_6,
        "7": kVK_ANSI_7, "8": kVK_ANSI_8, "9": kVK_ANSI_9, "space": kVK_Space,
        "f1": kVK_F1, "f2": kVK_F2, "f3": kVK_F3, "f4": kVK_F4, "f5": kVK_F5, "f6": kVK_F6, "f7": kVK_F7, "f8": kVK_F8,
        "f9": kVK_F9, "f10": kVK_F10, "f11": kVK_F11, "f12": kVK_F12, "f13": kVK_F13, "f14": kVK_F14, "f15": kVK_F15,
        "f16": kVK_F16, "f17": kVK_F17, "f18": kVK_F18, "f19": kVK_F19, "f20": kVK_F20,
    ]

    /// The shortcut as the menu shows it (`⌃⌥H`), or nil when it is off or not valid.
    static func symbols(_ spec: String) -> String? {
        guard let (_, mods, key) = parse(spec) else { return nil }
        var out = ""
        if mods & UInt32(controlKey) != 0 { out += "⌃" }
        if mods & UInt32(optionKey) != 0 { out += "⌥" }
        if mods & UInt32(shiftKey) != 0 { out += "⇧" }
        if mods & UInt32(cmdKey) != 0 { out += "⌘" }
        return out + (key == "space" ? "Space" : key.uppercased())
    }

    private static func parse(_ spec: String) -> (Int, UInt32, String)? {
        let parts = spec.split(separator: "+", omittingEmptySubsequences: false).map(String.init)
        guard parts.count >= 2, let key = parts.last, let code = codes[key] else { return nil }
        var mods: UInt32 = 0
        let named = parts.dropLast()
        if Set(named).count != named.count { return nil }
        for m in named {
            switch m {
            case "cmd": mods |= UInt32(cmdKey)
            case "ctrl": mods |= UInt32(controlKey)
            case "option": mods |= UInt32(optionKey)
            case "shift": mods |= UInt32(shiftKey)
            default: return nil
            }
        }
        guard mods & UInt32(cmdKey | controlKey | optionKey) != 0 else { return nil }
        return (code, mods, key)
    }

    enum Result { case off, registered, taken, invalid }

    /// Register `spec` (replacing what was registered). `.taken` when another app holds the combination.
    func register(_ spec: String) -> Result {
        if let r = ref { UnregisterEventHotKey(r); ref = nil }
        current = "off"
        if spec == "off" { return .off }
        guard let (code, mods, _) = Hotkey.parse(spec) else { return .invalid }
        Hotkey.installHandler()
        var hk: EventHotKeyRef?
        let id = EventHotKeyID(signature: OSType(0x48474152), id: 1) // 'HGAR'
        let status = RegisterEventHotKey(UInt32(code), mods, id, GetApplicationEventTarget(), OptionBits(kEventHotKeyExclusive), &hk)
        guard status == noErr, let hk = hk else { return .taken }
        ref = hk
        current = spec
        return .registered
    }

    private static func installHandler() {
        if handlerInstalled { return }
        var spec = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
        InstallEventHandler(GetApplicationEventTarget(), { _, _, _ in
            DispatchQueue.main.async { Hotkey.onPress?() }
            return noErr
        }, 1, &spec, nil, nil)
        handlerInstalled = true
    }
}
