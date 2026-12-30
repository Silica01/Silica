// The Mac's own microphone while the game runs. Bluetooth headphones whose microphone is in use go into their call mode:
// the sound gets worse and comes late. An app that takes the Mac's default input (Discord on "Default") leaves them alone
// when that is the built-in microphone. The input chosen before comes back when the game ends.

import CoreAudio
import Foundation

/// An input device of the Mac. `uid` stays the same when the device comes back.
struct AudioInput: Equatable {
    enum Kind { case builtIn, bluetooth, other }
    let uid: String
    let kind: Kind
}

/// What `MicrophoneKeeper` needs of the system.
@MainActor
protocol AudioInputs: AnyObject {
    var all: [AudioInput] { get }
    var chosen: AudioInput? { get }
    func choose(_ input: AudioInput) -> Bool
    /// Calls `changed` when devices come or go, or another input is chosen.
    func watch(_ changed: @escaping @MainActor () -> Void)
    func unwatch()
}

/// Chooses the built-in microphone in place of Bluetooth headphones, and the headphones again afterwards.
@MainActor
final class MicrophoneKeeper {
    /// macOS takes headphones that connect as the input by itself. Within this many seconds that is put right; later it
    /// is the user's own choice, which stays.
    static let settling: TimeInterval = 10
    /// The input chosen before, kept in case the launcher ends without `end`.
    static let key = "microphoneBefore"

    private let inputs: AudioInputs
    private let store: UserDefaults
    private let now: () -> Date
    private var active = false
    private var known: Set<String> = []
    private var arrived: [String: Date] = [:]

    init(inputs: AudioInputs? = nil, store: UserDefaults = .standard, now: @escaping () -> Date = Date.init) {
        (self.inputs, self.store, self.now) = (inputs ?? SystemInputs(), store, now)
    }

    /// The game starts.
    func begin() {
        guard !active else { return }
        active = true
        known = Set(inputs.all.map(\.uid))
        arrived = [:]
        inputs.watch { [weak self] in self?.changed() }
        useBuiltIn()
    }

    /// The game has ended, or the launcher starts after one that ended without this.
    func end() {
        if active { inputs.unwatch() }
        active = false
        guard let before = store.string(forKey: Self.key) else { return }
        store.removeObject(forKey: Self.key)
        // Another input than ours is the user's choice.
        guard inputs.chosen?.kind == .builtIn, let input = inputs.all.first(where: { $0.uid == before }) else { return }
        _ = inputs.choose(input)
    }

    private func useBuiltIn() {
        guard let chosen = inputs.chosen, chosen.kind == .bluetooth,
              let own = inputs.all.first(where: { $0.kind == .builtIn }), inputs.choose(own) else { return }
        store.set(chosen.uid, forKey: Self.key)
    }

    private func changed() {
        guard active else { return }
        let present = Set(inputs.all.map(\.uid))
        for uid in present.subtracting(known) { arrived[uid] = now() }
        known = present
        guard let chosen = inputs.chosen, chosen.kind != .builtIn else { return }
        if chosen.kind == .bluetooth, let at = arrived[chosen.uid], now().timeIntervalSince(at) < Self.settling {
            useBuiltIn()
        } else {
            store.removeObject(forKey: Self.key)
        }
    }
}

/// CoreAudio's devices. Reading and choosing them needs no permission for the microphone: nothing is recorded.
@MainActor
final class SystemInputs: AudioInputs {
    private static let system = AudioObjectID(kAudioObjectSystemObject)
    private static let watched = [kAudioHardwarePropertyDevices, kAudioHardwarePropertyDefaultInputDevice]
    private var listener: AudioObjectPropertyListenerBlock?

    var all: [AudioInput] { devices.compactMap(input) }
    var chosen: AudioInput? {
        read(Self.system, kAudioHardwarePropertyDefaultInputDevice, AudioObjectID(kAudioObjectUnknown)).flatMap(input)
    }

    func choose(_ wanted: AudioInput) -> Bool {
        guard var device = devices.first(where: { input($0) == wanted }) else { return false }
        var at = address(kAudioHardwarePropertyDefaultInputDevice)
        return AudioObjectSetPropertyData(Self.system, &at, 0, nil, UInt32(MemoryLayout<AudioObjectID>.size), &device) == noErr
    }

    func watch(_ changed: @escaping @MainActor () -> Void) {
        unwatch()
        let block: AudioObjectPropertyListenerBlock = { _, _ in MainActor.assumeIsolated { changed() } }
        for selector in Self.watched {
            var at = address(selector)
            AudioObjectAddPropertyListenerBlock(Self.system, &at, .main, block)
        }
        listener = block
    }

    func unwatch() {
        guard let block = listener else { return }
        for selector in Self.watched {
            var at = address(selector)
            AudioObjectRemovePropertyListenerBlock(Self.system, &at, .main, block)
        }
        listener = nil
    }

    private var devices: [AudioObjectID] {
        var at = address(kAudioHardwarePropertyDevices)
        var size: UInt32 = 0
        guard AudioObjectGetPropertyDataSize(Self.system, &at, 0, nil, &size) == noErr, size > 0 else { return [] }
        var ids = [AudioObjectID](repeating: 0, count: Int(size) / MemoryLayout<AudioObjectID>.size)
        guard AudioObjectGetPropertyData(Self.system, &at, 0, nil, &size, &ids) == noErr else { return [] }
        return Array(ids.prefix(Int(size) / MemoryLayout<AudioObjectID>.size))
    }

    /// The device as an input; nil when it has none.
    private func input(_ device: AudioObjectID) -> AudioInput? {
        var streams = address(kAudioDevicePropertyStreams, kAudioObjectPropertyScopeInput)
        var size: UInt32 = 0
        guard AudioObjectGetPropertyDataSize(device, &streams, 0, nil, &size) == noErr, size > 0 else { return nil }
        var at = address(kAudioDevicePropertyDeviceUID)
        var uid: Unmanaged<CFString>?
        size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        guard AudioObjectGetPropertyData(device, &at, 0, nil, &size, &uid) == noErr, let uid else { return nil }
        let kind: AudioInput.Kind = switch read(device, kAudioDevicePropertyTransportType, UInt32(0)) {
        case kAudioDeviceTransportTypeBuiltIn: .builtIn
        case kAudioDeviceTransportTypeBluetooth, kAudioDeviceTransportTypeBluetoothLE: .bluetooth
        default: .other
        }
        return AudioInput(uid: uid.takeRetainedValue() as String, kind: kind)
    }

    private func read(_ object: AudioObjectID, _ selector: AudioObjectPropertySelector, _ start: UInt32) -> UInt32? {
        var at = address(selector)
        var value = start
        var size = UInt32(MemoryLayout<UInt32>.size)
        return AudioObjectGetPropertyData(object, &at, 0, nil, &size, &value) == noErr ? value : nil
    }

    private func address(_ selector: AudioObjectPropertySelector,
                         _ scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress(mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain)
    }
}
