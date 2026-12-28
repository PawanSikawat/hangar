// Hangar's menu bar app (#91): a status item with the waiting count and a global capture shortcut.
//
// It is a thin client of the running Hangar. It shows counts and never any item's or draft's text, takes
// no decision, writes no file of its own (macOS keeps its menu bar position; the shell it starts appends to Hangar's own log), listens on nothing (no URL types, services, AppleScript, XPC, mach ports
// or sockets: a test scans these sources for those APIs) and acts on no launch argument. The only
// program it runs is the Hangar binary named in its Info.plist, after checking that the binary belongs
// to the user and that no one else can write it.
import AppKit

let delegate = AppDelegate()
NSApplication.shared.delegate = delegate
NSApplication.shared.setActivationPolicy(.accessory)
NSApplication.shared.run()
