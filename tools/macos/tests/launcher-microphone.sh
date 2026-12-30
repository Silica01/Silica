#!/bin/zsh
# The launcher's choice of the microphone (game-launcher/Microphone.swift) with made-up devices: nothing of the Mac's own
# settings is touched. With --devices it also lists this Mac's inputs as the launcher sees them.
set -e
root=${0:A:h:h:h:h}
work=$(mktemp -d); trap 'rm -rf $work' EXIT
cat > $work/main.swift <<'SWIFT'
import Foundation

@MainActor final class Made: AudioInputs {
    var all: [AudioInput]
    var chosen: AudioInput?
    var changed: (@MainActor () -> Void)?
    init(_ all: [AudioInput], _ chosen: AudioInput?) { (self.all, self.chosen) = (all, chosen) }
    func choose(_ i: AudioInput) -> Bool { chosen = i; changed?(); return true }
    func watch(_ c: @escaping @MainActor () -> Void) { changed = c }
    func unwatch() { changed = nil }
}
let mac = AudioInput(uid: "mac", kind: .builtIn), pods = AudioInput(uid: "pods", kind: .bluetooth), usb = AudioInput(uid: "usb", kind: .other)
@MainActor var clock = Date(timeIntervalSince1970: 0)
@MainActor func made(_ all: [AudioInput], _ chosen: AudioInput?) -> (Made, MicrophoneKeeper, UserDefaults) {
    let store = UserDefaults(suiteName: "silica-microphone-test")!
    store.removePersistentDomain(forName: "silica-microphone-test")
    let m = Made(all, chosen)
    return (m, MicrophoneKeeper(inputs: m, store: store, now: { clock }), store)
}
@MainActor func check(_ what: String, _ ok: Bool) { print(ok ? "ok    " : "FAILED", what); if !ok { exit(1) } }

@MainActor func run() {
var (m, k, s) = made([mac, pods], pods)
k.begin(); check("headphones: the Mac's microphone is taken", m.chosen == mac)
k.end(); check("and the headphones come back", m.chosen == pods && s.string(forKey: MicrophoneKeeper.key) == nil)

(m, k, s) = made([mac, usb, pods], usb)
k.begin(); check("another microphone stays", m.chosen == usb)
k.end(); check("also afterwards", m.chosen == usb)

(m, k, s) = made([pods], pods)
k.begin(); check("a Mac without a microphone keeps the headphones", m.chosen == pods)
k.end()

(m, k, s) = made([mac], mac)
k.begin(); m.all = [mac, pods]; m.changed?(); clock += 2; m.chosen = pods; m.changed?()
check("headphones that connect in the game are put right", m.chosen == mac)
clock += 60; m.chosen = pods; m.changed?()
check("headphones the user chooses stay", m.chosen == pods)
m.chosen = mac; m.changed?(); k.end()
check("and nothing is changed after that", m.chosen == mac)

(m, k, s) = made([mac, pods], pods)
k.begin(); m.all = [mac]; m.changed?(); k.end()
check("headphones that are gone are not chosen", m.chosen == mac)

(m, k, s) = made([mac, pods], pods)
k.begin(); let next = MicrophoneKeeper(inputs: m, store: s); next.end()
check("the next launcher puts back what a lost one left", m.chosen == pods)

if CommandLine.arguments.contains("--devices") {
    let real = SystemInputs()
    for i in real.all { print(i.kind, i == real.chosen ? "(chosen)" : "") }
}
}
MainActor.assumeIsolated { run() }
SWIFT
swiftc -swift-version 5 $root/tools/macos/game-launcher/Microphone.swift $work/main.swift -o $work/test
$work/test "$@"
