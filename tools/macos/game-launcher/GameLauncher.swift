// Silica Launcher: a window to pick the main switches and start the game.
// The chosen values are passed as environment variables to tools/macos/start-game.zsh,
// which keeps every other default. While the game runs the launcher hides itself and
// comes back when the game has quit.
//
// Open this folder in Xcode (Package.swift) for previews; build.sh makes the Desktop app.

import AppKit
import SwiftUI

/// SwiftUI's State by its type. `@State` itself is a macro in the macOS 27 SDK, and its plugin comes with Xcode only: this
/// way the launcher also builds with just the command line tools.
typealias Local = SwiftUI.State

// MARK: - Paths

/// Repository root: SILICA_ROOT in the environment, else the checkout build.sh made the app from, else ~/Developer/Silica.
let repoRoot: URL = {
    if let r = ProcessInfo.processInfo.environment["SILICA_ROOT"], !r.isEmpty {
        return URL(fileURLWithPath: r)
    }
    if let r = Bundle.main.object(forInfoDictionaryKey: "SilicaRoot") as? String, !r.isEmpty {
        return URL(fileURLWithPath: r)
    }
    return FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Developer/Silica")
}()

let startScript = repoRoot.appendingPathComponent("tools/macos/start-game.zsh")
let logFolder = repoRoot.appendingPathComponent("bench-logs")

// MARK: - The game's folder

/// The user's own copy of the game: a folder with the title's executable in it.
enum GameFolder {
    static let executable = "game_scarlett_master.exe"
    /// Looked at when no folder was chosen yet.
    static let usual = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Games/GTA6").path

    static func holdsGame(_ folder: String) -> Bool {
        !folder.isEmpty && FileManager.default.fileExists(atPath: folder + "/" + executable)
    }

    /// The executable as Wine names it: drive Z is the Mac's root.
    static func winePath(_ folder: String) -> String {
        "Z:" + (folder + "/" + executable).replacingOccurrences(of: "/", with: "\\")
    }

    /// Asks for the folder; nil when cancelled.
    @MainActor
    static func ask(startingAt folder: String) -> String? {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.message = tr("Wähle den Ordner, in dem \(executable) liegt.", "Choose the folder that holds \(executable).", "Choisissez le dossier qui contient \(executable).")
        panel.prompt = tr("Auswählen", "Choose", "Choisir")
        if !folder.isEmpty { panel.directoryURL = URL(fileURLWithPath: folder) }
        return panel.runModal() == .OK ? panel.url?.path : nil
    }
}

// MARK: - Language

/// The launcher's language: the one chosen in the window, English until then.
enum Language: String, CaseIterable {
    case en, de, fr

    static let key = "language"
    static var current: Language {
        Language(rawValue: UserDefaults.standard.string(forKey: key) ?? "") ?? .en
    }
    var name: String {
        switch self {
        case .de: "Deutsch"
        case .en: "English"
        case .fr: "Français"
        }
    }
}

/// A text in every language, for one that is kept: it follows when the language changes.
struct Phrase {
    let de: String, en: String, fr: String
    init(_ de: String, _ en: String, _ fr: String) { (self.de, self.en, self.fr) = (de, en, fr) }
    var text: String {
        switch Language.current {
        case .de: de
        case .en: en
        case .fr: fr
        }
    }
}

func tr(_ de: String, _ en: String, _ fr: String) -> String { Phrase(de, en, fr).text }

// MARK: - Look

/// Colors, type and sizes of the launcher in one place. The colors are those of the background's crystals.
enum Theme {
    static let ink = Color(red: 0.106, green: 0.012, blue: 0.176)
    static let raised = Color(red: 0.180, green: 0.063, blue: 0.278)
    static let paper = Color(red: 1.0, green: 0.957, blue: 0.918)
    static let lilac = Color(red: 0.780, green: 0.690, blue: 0.890)
    static let pink = Color(red: 1.0, green: 0.310, blue: 0.560)
    static let sun = Color(red: 1.0, green: 0.690, blue: 0.250)

    static let width: CGFloat = 1040
    static let artHeight: CGFloat = 585   // 16:9, as the art is
    /// Below the title bar, which the art runs under.
    static let height: CGFloat = 684
    static let barHeight: CGFloat = 158
    /// How far the bar's upper edge climbs from left to right, like the dunes in the art.
    static let climb: CGFloat = 20

    static func poster(_ size: CGFloat) -> Font { .system(size: size, weight: .heavy).width(.condensed) }
}

/// The bar below the art: its upper edge runs uphill.
struct BarShape: Shape {
    func path(in r: CGRect) -> Path {
        Path { p in
            p.move(to: CGPoint(x: r.minX, y: r.minY + Theme.climb))
            p.addLine(to: CGPoint(x: r.maxX, y: r.minY))
            p.addLine(to: CGPoint(x: r.maxX, y: r.maxY))
            p.addLine(to: CGPoint(x: r.minX, y: r.maxY))
            p.closeSubpath()
        }
    }
}

/// The start button: the left edge falls away as a crystal's side does.
struct WedgeShape: Shape {
    func path(in r: CGRect) -> Path {
        Path { p in
            p.move(to: CGPoint(x: r.minX, y: r.minY))
            p.addLine(to: CGPoint(x: r.maxX, y: r.minY))
            p.addLine(to: CGPoint(x: r.maxX, y: r.maxY))
            p.addLine(to: CGPoint(x: r.minX + 26, y: r.maxY))
            p.closeSubpath()
        }
    }
}

// MARK: - Settings

/// One choice of a picker: the text shown and the value passed.
struct Choice: Hashable {
    let label: String
    let value: String
}

let upscalers = [Choice(label: "FSR 4", value: "1"), Choice(label: "MetalFX", value: "0")]
let modes = [
    Choice(label: "Quality", value: "quality"),
    Choice(label: "Balanced", value: "balanced"),
    Choice(label: "Performance", value: "performance"),
]
let outputs = [
    Choice(label: "720p", value: "1280x720"),
    Choice(label: "1080p", value: "1920x1080"),
    Choice(label: "1440p", value: "2560x1440"),
]

/// Metal 4 on every Mac with macOS 27 (start-game.zsh decides the same way).
let metal4Default = ProcessInfo.processInfo.operatingSystemVersion.majorVersion >= 27

/// The launcher's choices, kept between runs.
@MainActor
final class LauncherSettings: ObservableObject {
    @AppStorage("fsr4") var fsr4 = "1"
    @AppStorage("upscalerMode") var mode = "quality"
    @AppStorage("output") var output = "1920x1080"
    @AppStorage("frameGen") var frameGen = true
    /// Two in-between frames in place of one.
    @AppStorage("frameGenTwo") var frameGenTwo = false
    @AppStorage("metal4") var metal4 = metal4Default
    /// HDR where the main display has it (start-game.zsh looks); off: always the ordinary picture.
    @AppStorage("hdr") var hdr = true
    @AppStorage("gpuTimes") var gpuTimes = false
    @AppStorage("texCompress") var texCompress = true
    @AppStorage("prebuild") var prebuild = true
    /// The Mac's own microphone in place of Bluetooth headphones' while the game runs (Microphone.swift).
    @AppStorage("macMicrophone") var macMicrophone = false
    /// What runs the game's Windows code: Silica's own runtime (tools/macos/nowine.sh), or Wine.
    @AppStorage("withoutWine") var withoutWine = true
    /// The memory profile: a set's name (tools/macos/sets), or empty for the start script's own.
    @AppStorage("memory") var memory = ""
    @AppStorage(Language.key) private var chosenLanguage = ""
    @AppStorage("gameFolder") private var chosenFolder = ""
    /// Why the folder chosen last was not taken.
    @Published var folderProblem: Phrase?

    var language: Language {
        get { Language(rawValue: chosenLanguage) ?? .current }
        set { chosenLanguage = newValue.rawValue }
    }

    /// The game's folder: the chosen one, else the usual one if the game is there; empty when there is none.
    var gameFolder: String {
        if GameFolder.holdsGame(chosenFolder) { return chosenFolder }
        return GameFolder.holdsGame(GameFolder.usual) ? GameFolder.usual : ""
    }

    /// "off", "x2" (one in-between frame) or "x3" (two).
    var frameGenChoice: String {
        get { !frameGen ? "off" : frameGenTwo ? "x3" : "x2" }
        set { frameGen = newValue != "off"; frameGenTwo = newValue == "x3" }
    }

    func chooseFolder() {
        guard let folder = GameFolder.ask(startingAt: gameFolder) else { return }
        guard GameFolder.holdsGame(folder) else {
            let name = (folder as NSString).lastPathComponent
            folderProblem = Phrase("In „\(name)“ liegt keine \(GameFolder.executable). Wähle den Ordner mit dieser Datei.",
                                   "There is no \(GameFolder.executable) in “\(name)”. Choose the folder with this file.",
                                   "Le dossier « \(name) » ne contient pas \(GameFolder.executable). Choisissez celui qui contient ce fichier.")
            return
        }
        folderProblem = nil
        chosenFolder = folder
    }

    /// FSR 4 is an extra of its own (tools/macos/fsr4/install.sh); without it MetalFX upscales.
    var hasFSR4: Bool {
        FileManager.default.fileExists(atPath: repoRoot.appendingPathComponent("target/metal-arm64-fsr4/aarch64-unix/silica_metal.so").path)
    }
    var upscaler: String {
        get { hasFSR4 ? fsr4 : "0" }
        set { fsr4 = newValue }
    }

    /// The choices as the start script's variables.
    var environment: [String: String] {
        var env = [
            "SILICA_GAME_EXE": GameFolder.winePath(gameFolder),
            "SILICA_LANG": language.rawValue,
            "SILICA_RUNTIME": withoutWine ? "nowine" : "wine",
            "SILICA_FSR4": upscaler,
            "SILICA_UPSCALER_MODE": mode,
            "SILICA_OUTPUT": output,
            "SILICA_METALFX_FG": frameGen ? "1" : "0",
            "SILICA_METALFX_FG_FRAMES": frameGenTwo ? "2" : "1",
            "SILICA_METAL4_CMD": metal4 ? "1" : "0",
            "SILICA_METAL_TEX_COMPRESS": texCompress ? "1" : "0",
            "SILICA_PREWARM": prebuild ? "full" : "0",
        ]
        if !hdr { env["SILICA_HDR"] = "0" }
        if gpuTimes { env["SILICA_METAL_GPU_TIMES"] = "1" }
        if !memory.isEmpty { env["SILICA_SET"] = memory }
        return env
    }

    /// Variables taken out of the inherited environment when off.
    var removed: [String] { gpuTimes ? [] : ["SILICA_METAL_GPU_TIMES"] }
}

// MARK: - Running the game

/// Starts the game and watches it: hides the launcher while it runs, shows it again after.
@MainActor
final class GameRunner: ObservableObject {
    @Published var running = false
    @Published var lastLog: URL?
    @Published var message: Phrase?
    @Published var startedAt: Date?
    @Published var prebuild: PrebuildProgress?
    private var poll: Timer?
    private let microphone = MicrophoneKeeper()

    /// Gives back the input a launcher chose that ended before its game, or ends now.
    func restoreMicrophone() { microphone.end() }

    func start(_ settings: LauncherSettings) {
        guard !running else { return }
        guard FileManager.default.isExecutableFile(atPath: startScript.path) else {
            message = Phrase("Startskript nicht gefunden: \(startScript.path)", "Start script not found: \(startScript.path)", "Script de démarrage introuvable : \(startScript.path)")
            return
        }
        guard !settings.gameFolder.isEmpty else {
            message = Phrase("Wähle zuerst deinen Spielordner.", "Choose your game folder first.", "Choisissez d’abord le dossier du jeu.")
            return
        }
        var env = ProcessInfo.processInfo.environment
        for key in settings.removed { env.removeValue(forKey: key) }
        for (k, v) in settings.environment { env[k] = v }

        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/bin/zsh")
        p.arguments = [startScript.path]
        p.environment = env
        p.currentDirectoryURL = repoRoot
        let pipe = Pipe()
        p.standardOutput = pipe
        p.standardError = pipe
        pipe.fileHandleForReading.readabilityHandler = { [weak self] h in
            let data = h.availableData
            guard !data.isEmpty, let text = String(data: data, encoding: .utf8) else { return }
            for line in text.split(separator: "\n") where line.hasPrefix("LOG: ") {
                let url = URL(fileURLWithPath: String(line.dropFirst(5)))
                Task { @MainActor in self?.lastLog = url }
            }
        }
        p.terminationHandler = { [weak self] proc in
            pipe.fileHandleForReading.readabilityHandler = nil
            let status = proc.terminationStatus
            Task { @MainActor in
                guard let self else { return }
                self.stopPolling()
                self.microphone.end()
                self.running = false
                let minutes = self.startedAt.map { Int(Date().timeIntervalSince($0) / 60) } ?? 0
                self.message = status == 0
                    ? Phrase("Spiel beendet nach \(minutes) min.", "Game ended after \(minutes) min.", "Jeu terminé après \(minutes) min.")
                    : Phrase("Spiel beendet (Status \(status)) nach \(minutes) min.", "Game ended (status \(status)) after \(minutes) min.", "Jeu terminé (statut \(status)) après \(minutes) min.")
                NSApp.unhide(nil)
                NSApp.activate(ignoringOtherApps: true)
                NSApp.windows.first?.makeKeyAndOrderFront(nil)
            }
        }
        do {
            try p.run()
            running = true
            if settings.macMicrophone { microphone.begin() }
            startedAt = Date()
            if settings.prebuild {
                // Kept in front while the pipelines are built: hidden once the game starts.
                message = Phrase("Pipelines werden geprüft …", "Checking pipelines …", "Vérification des pipelines…")
                prebuild = PrebuildProgress()
                startPolling()
            } else {
                message = Phrase("Spiel läuft …", "Game is running …", "Le jeu est en cours…")
                NSApp.hide(nil)
            }
        } catch {
            message = Phrase("Start fehlgeschlagen: \(error.localizedDescription)", "Start failed: \(error.localizedDescription)", "Échec du démarrage : \(error.localizedDescription)")
        }
    }
}

/// What the pre-build (SILICA_PREWARM=full, tools/macos/silica.sh) has done, read from its log.
struct PrebuildProgress {
    var phase = Phrase("Spiel wird vorbereitet …", "Preparing the game …", "Préparation du jeu…")
    var total = 0       // pipelines in the shader pack
    var before = 0      // built by an earlier pre-build
    var toMake = 0      // to make this time
    var made = 0        // made so far this time
    var fraction: Double? // of the current step
    var done = false

    /// Reads the log's lines (later ones win).
    mutating func read(_ text: String) {
        for raw in text.split(whereSeparator: { $0 == "\n" || $0 == "\r" }) {
            let line = String(raw)
            if line.hasPrefix("SILICA_END") { done = true; phase = Phrase("Fertig, Spiel startet …", "Done, starting the game …", "Terminé, le jeu démarre…"); continue }
            if line.contains("pipelines    plan:") {
                let n = numbers(in: line.components(separatedBy: "plan:").last ?? "")
                if n.count >= 3 { (total, before, toMake) = (n[0], n[1], n[2]) }
                phase = toMake == 0 ? Phrase("Alle Pipelines schon gebaut", "All pipelines already built", "Tous les pipelines sont déjà prêts") : Phrase("Pipelines werden gebaut", "Building pipelines", "Construction des pipelines")
                fraction = toMake == 0 ? 1 : 0
                continue
            }
            // "<file>: 13480 of 27145 pipelines to make (49%), 153 s; ..." / "...: 900 of 25889 containers (3%) ..."
            for (what, name) in [(" pipelines to make", Phrase("Pipelines werden gebaut", "Building pipelines", "Construction des pipelines")), (" containers", Phrase("Shader werden übersetzt", "Translating shaders", "Traduction des shaders"))] {
                guard let r = line.range(of: what), let colon = line[..<r.lowerBound].range(of: ": ", options: .backwards) else { continue }
                let n = numbers(in: String(line[colon.upperBound..<r.lowerBound]))
                if n.count == 2, n[1] > 0 {
                    phase = name
                    fraction = Double(n[0]) / Double(n[1])
                    if what == " pipelines to make" { made = n[0]; toMake = n[1] }
                }
            }
        }
    }

    private func numbers(in s: String) -> [Int] {
        s.split(whereSeparator: { !$0.isNumber }).compactMap { Int($0) }
    }
}

extension GameRunner {
    private var prebuildLog: URL { repoRoot.appendingPathComponent("target/prebuild-current.log") }

    func startPolling() {
        poll?.invalidate()
        poll = Timer.scheduledTimer(withTimeInterval: 0.5, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.readPrebuild() }
        }
    }

    func stopPolling() {
        poll?.invalidate()
        poll = nil
    }

    private func readPrebuild() {
        guard running, var progress = prebuild, let started = startedAt else { return stopPolling() }
        let path = prebuildLog.resolvingSymlinksInPath().path
        let attributes = try? FileManager.default.attributesOfItem(atPath: path)
        // Only this start's log: the link still names the last one until the script makes the new one.
        guard let changed = attributes?[.modificationDate] as? Date, changed >= started.addingTimeInterval(-1),
              let data = FileManager.default.contents(atPath: path) else {
            if Date().timeIntervalSince(started) > 600 { finishPrebuild() }
            return
        }
        progress.read(String(decoding: data.suffix(64 * 1024), as: UTF8.self))
        prebuild = progress
        if progress.done { finishPrebuild() }
    }

    private func finishPrebuild() {
        stopPolling()
        message = Phrase("Spiel läuft …", "Game is running …", "Le jeu est en cours…")
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { NSApp.hide(nil) }
    }
}

// MARK: - Bar

/// A setting in the bar: its name, the value in large type, a note. The whole area is the button.
struct BarItem: View {
    let name: String
    let value: String
    let note: String
    var active = false
    let action: () -> Void
    @Local private var hover = false

    var body: some View {
        Button(action: action) {
            VStack(alignment: .leading, spacing: 1) {
                Text(name).font(.system(size: 12, weight: .medium)).foregroundStyle(Theme.lilac)
                Text(value).font(Theme.poster(28)).foregroundStyle(Theme.paper)
                Text(note).font(.system(size: 12)).foregroundStyle(Theme.lilac)
            }
            .lineLimit(1).fixedSize()
            .padding(.horizontal, 12).padding(.vertical, 9)
            .background(hover || active ? Theme.raised : .clear, in: RoundedRectangle(cornerRadius: 4))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .accessibilityLabel("\(name): \(value), \(note)")
    }
}

/// One entry of a setting's list: what it is called and what it means.
struct Option: Identifiable {
    let choice: Choice
    let note: String
    let detail: String
    var id: String { choice.value }
}

var upscalerOptions: [Option] { [
    Option(choice: upscalers[0], note: tr("schärfer", "sharper", "plus net"), detail: tr("Das schärfere Bild.", "The sharper picture.", "L’image la plus nette.")),
    Option(choice: upscalers[1], note: tr("schneller", "faster", "plus rapide"), detail: tr("Etwas schneller, rund 1,5 ms pro Bild.", "A little faster, about 1.5 ms a frame.", "Un peu plus rapide, environ 1,5 ms par image.")),
] }
var modeOptions: [Option] { [
    Option(choice: modes[0], note: tr("67 % pro Seite", "67% per side", "67 % par côté"), detail: tr("Rendert mit 67 % pro Seite. Schönstes Bild.", "Renders at 67% per side. Best picture.", "Rendu à 67 % par côté. La plus belle image.")),
    Option(choice: modes[1], note: tr("58 % pro Seite", "58% per side", "58 % par côté"), detail: tr("Rendert mit 58 % pro Seite.", "Renders at 58% per side.", "Rendu à 58 % par côté.")),
    Option(choice: modes[2], note: tr("50 % pro Seite", "50% per side", "50 % par côté"), detail: tr("Rendert mit 50 % pro Seite. Schnellstes Bild.", "Renders at 50% per side. Fastest.", "Rendu à 50 % par côté. Le plus rapide.")),
] }
var outputOptions: [Option] { outputs.map { c in
    Option(choice: c, note: c.value.replacingOccurrences(of: "x", with: " × "),
           detail: tr("Hochskaliert auf ", "Upscaled to ", "Mise à l’échelle vers ") + c.value.replacingOccurrences(of: "x", with: " × ") + ".")
} }
var frameGenOptions: [Option] { [
    Option(choice: Choice(label: tr("Aus", "Off", "Désactivé"), value: "off"), note: tr("nur echte Bilder", "real frames only", "images réelles seules"),
           detail: tr("Nur echte Bilder. Spart GPU-Zeit.", "Real frames only. Saves GPU time.", "Images réelles seules. Économise du temps GPU.")),
    Option(choice: Choice(label: "x2", value: "x2"), note: tr("ein Zwischenbild", "one in-between frame", "une image intermédiaire"),
           detail: tr("Ein Zwischenbild pro echtem Bild.", "One in-between frame per real frame.", "Une image intermédiaire par image réelle.")),
    Option(choice: Choice(label: "x3", value: "x3"), note: tr("zwei Zwischenbilder", "two in-between frames", "deux images intermédiaires"),
           detail: tr("Zwei Zwischenbilder. Braucht Metal 4 und 120 Hz.", "Two in-between frames. Needs Metal 4 and 120 Hz.", "Deux images intermédiaires. Requiert Metal 4 et 120 Hz.")),
] }

/// A setting with a list that opens above the bar.
struct OptionItem: View {
    let name: String
    let options: [Option]
    @Binding var value: String
    /// Below the options.
    var footer: AnyView?
    @Local private var open = false

    var body: some View {
        let now = options.first { $0.id == value }
        BarItem(name: name, value: now?.choice.label ?? value, note: now?.note ?? "", active: open) { open.toggle() }
            .popover(isPresented: $open, arrowEdge: .top) {
                OptionList(options: options, value: value, footer: footer) { value = $0; open = false }
            }
    }
}

struct OptionList: View {
    let options: [Option]
    let value: String
    var footer: AnyView?
    let pick: (String) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            ForEach(options) { o in
                Button { pick(o.id) } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 12) {
                        Image(systemName: "checkmark").font(.system(size: 13, weight: .bold))
                            .foregroundStyle(Theme.pink).opacity(o.id == value ? 1 : 0)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(o.choice.label).font(Theme.poster(20)).foregroundStyle(Theme.paper)
                            Text(o.detail).font(.system(size: 13)).foregroundStyle(Theme.lilac)
                        }
                        Spacer(minLength: 0)
                    }
                    .padding(.horizontal, 12).padding(.vertical, 8)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(o.id == value ? .isSelected : [])
            }
            footer
        }
        .padding(8).frame(width: 330)
        .background(Theme.ink)
    }
}

/// The start button; while the game starts or runs it says so instead.
struct StartButton: View {
    let title: String
    let running: Bool
    let hasGame: Bool
    let action: () -> Void
    @Local private var hover = false

    var body: some View {
        Button(action: action) {
            Text(title)
                .font(Theme.poster(hasGame || running ? 36 : 25))
                .foregroundStyle(running ? Theme.lilac : Theme.ink)
                .padding(.leading, 20)
                .frame(width: 212, height: 76)
                .background(running ? Theme.raised : (hover ? Theme.paper : Theme.sun), in: WedgeShape())
                .contentShape(WedgeShape())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .keyboardShortcut(.defaultAction)
        .disabled(running)
    }
}

/// What the start is doing, in the settings' place while it builds shaders and pipelines.
struct ProgressRow: View {
    let progress: PrebuildProgress
    /// Named here so the row is drawn again when it changes.
    let language: Language

    var body: some View {
        HStack(alignment: .center, spacing: 22) {
            Text(progress.fraction.map { "\(Int($0 * 100)) %" } ?? "…")
                .font(Theme.poster(56)).monospacedDigit().foregroundStyle(Theme.paper)
                .frame(minWidth: 128, alignment: .leading)
            VStack(alignment: .leading, spacing: 3) {
                Text(progress.phase.text).font(Theme.poster(22)).foregroundStyle(Theme.paper)
                Text(progress.total > 0
                     ? tr("\(progress.made) von \(progress.toMake) neu, \(progress.before) von \(progress.total) schon fertig", "\(progress.made) of \(progress.toMake) new, \(progress.before) of \(progress.total) already done", "\(progress.made) sur \(progress.toMake) nouveaux, \(progress.before) sur \(progress.total) déjà prêts")
                     : tr("Das dauert beim ersten Mal einige Minuten.", "The first time this takes a few minutes.", "La première fois, cela prend quelques minutes."))
                    .font(.system(size: 13)).monospacedDigit().foregroundStyle(Theme.lilac)
            }
            .lineLimit(1)
        }
        .padding(.horizontal, 12)
        .accessibilityElement(children: .combine)
    }
}

struct ControlBar: View {
    @ObservedObject var settings: LauncherSettings
    @ObservedObject var runner: GameRunner
    @ObservedObject var setup: SetupRunner
    @ObservedObject var updater: Updater
    @ObservedObject var fsr4: FSR4Installer
    @Binding var workshop: Bool
    @Binding var setupShown: Bool

    private var building: PrebuildProgress? {
        guard runner.running, let p = runner.prebuild, !p.done else { return nil }
        return p
    }

    /// The setup page is open and something on it is still missing.
    private var setupBlocked: Bool { setupShown && !setup.state.ready && !setup.state.canRun }

    private var startTitle: String {
        if building != nil { return tr("Startet", "Starting", "Démarre") }
        if runner.running { return tr("Läuft", "Running", "En cours") }
        if setup.running || fsr4.running { return tr("Baut …", "Building …", "En cours…") }
        if !setup.state.ready { return tr("Einrichten", "Set up", "Installer") }
        return settings.gameFolder.isEmpty ? tr("Ordner wählen", "Choose folder", "Choisir dossier") : tr("Spielen", "Play", "Jouer")
    }

    private var status: String {
        if building != nil { return tr("Das Spiel startet danach von selbst.", "The game starts by itself afterwards.", "Le jeu démarre ensuite tout seul.") }
        if let problem = settings.folderProblem { return problem.text }
        if let message = runner.message { return message.text }
        if fsr4.running { return tr("FSR 4 wird installiert: ", "Installing FSR 4: ", "Installation de FSR 4 : ") + fsr4.step.text }
        if setup.running { return tr("Silica wird eingerichtet.", "Silica is being set up.", "Installation de Silica en cours.") }
        if !setup.state.ready { return tr("Silica ist noch nicht eingerichtet.", "Silica is not set up yet.", "Silica n’est pas encore installé.") }
        return settings.gameFolder.isEmpty ? tr("Zeig Silica den Ordner mit deinem Spiel.", "Show Silica the folder with your game.", "Indiquez à Silica le dossier de votre jeu.") : tr("Bereit", "Ready", "Prêt")
    }

    var body: some View {
        ZStack(alignment: .topLeading) {
            BarShape().fill(Theme.ink)
            if let p = building {
                // The bar's own edge fills up as the build goes on.
                BarShape().fill(Theme.pink)
                    .mask(alignment: .leading) { Rectangle().frame(width: Theme.width * (p.fraction ?? 0)) }
                BarShape().fill(Theme.ink).offset(y: 5)
            }
            HStack(alignment: .center, spacing: 0) {
                if let p = building {
                    ProgressRow(progress: p, language: settings.language)
                } else {
                    HStack(spacing: 14) {
                        OptionItem(name: "Upscaler", options: settings.hasFSR4 ? upscalerOptions : [upscalerOptions[1]], value: $settings.upscaler,
                                   footer: settings.hasFSR4 ? nil : AnyView(FSR4Row(installer: fsr4, settings: settings,
                                                                                    blocked: !setup.state.ready || setup.running || updater.state == .updating)))
                        OptionItem(name: tr("Modus", "Mode", "Mode"), options: modeOptions, value: $settings.mode)
                        OptionItem(name: tr("Ausgabe", "Output", "Sortie"), options: outputOptions, value: $settings.output)
                        OptionItem(name: "Frame Generation", options: frameGenOptions, value: $settings.frameGenChoice)
                            .help(tr("Erzeugt Zwischenbilder. Das kostet GPU-Zeit, ohne sie sind es mehr echte Bilder.", "Makes in-between frames. That costs GPU time; without them there are more real frames.", "Crée des images intermédiaires. Cela coûte du temps GPU ; sans elles, il y a plus d’images réelles."))
                    }
                    .disabled(runner.running)
                }
                Spacer(minLength: 8)
                BarItem(name: tr("Technik", "Advanced", "Avancé"), value: settings.metal4 ? "Metal 4" : "Metal 3",
                        note: settings.gpuTimes ? tr("Messlauf an", "measuring run on", "mesure activée") : tr("Schalter und Läufe", "switches and runs", "options et parties"), active: workshop) { setupShown = false; workshop.toggle() }
                    .padding(.trailing, 14)
                StartButton(title: startTitle, running: runner.running || setup.running || fsr4.running || setupBlocked || updater.state == .updating, hasGame: !settings.gameFolder.isEmpty || !setup.state.ready) {
                    guard setup.state.ready else {
                        workshop = false
                        if setupShown { setup.start() } else { setupShown = true }
                        return
                    }
                    guard !settings.gameFolder.isEmpty else { return settings.chooseFolder() }
                    workshop = false
                    runner.start(settings)
                }
            }
            .padding(.leading, 16)
            .frame(height: 76)
            .padding(.top, 38)
            HStack(spacing: 14) {
                Text(status).font(.system(size: 13))
                    .foregroundStyle(settings.folderProblem == nil ? Theme.lilac : Theme.sun)
                    .lineLimit(1).truncationMode(.middle)
                Spacer(minLength: 12)
                if !settings.gameFolder.isEmpty {
                    Text((settings.gameFolder as NSString).abbreviatingWithTildeInPath).font(.system(size: 13))
                        .foregroundStyle(Theme.lilac).lineLimit(1).truncationMode(.head)
                    if !runner.running { LinkButton(title: tr("Spielordner ändern", "Change game folder", "Changer de dossier")) { settings.chooseFolder() } }
                }
            }
            .frame(height: 24)
            .padding(.horizontal, 28).padding(.top, 122)
        }
        .frame(height: Theme.barHeight)
    }
}

// MARK: - Workshop

/// A switch with its name and what it does.
struct SwitchRow: View {
    let title: String
    let detail: String
    @Binding var on: Bool

    var body: some View {
        Toggle(isOn: $on) {
            VStack(alignment: .leading, spacing: 3) {
                Text(title).font(.system(size: 15, weight: .semibold)).foregroundStyle(Theme.paper)
                Text(detail).font(.system(size: 13)).foregroundStyle(Theme.lilac)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .toggleStyle(.switch).tint(Theme.pink)
    }
}

/// The memory profile: the tested one, or one of the two by hand.
struct MemoryRow: View {
    @Binding var memory: String
    var gigabytes = Int((Double(ProcessInfo.processInfo.physicalMemory) / 1_073_741_824).rounded())

    private var choices: [Choice] { [Choice(label: "Auto", value: ""), Choice(label: "16 GB", value: "16gb"), Choice(label: "32 GB +", value: "32gb")] }

    var body: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 3) {
                Text(tr("Speicherprofil", "Memory profile", "Profil de mémoire")).font(.system(size: 15, weight: .semibold)).foregroundStyle(Theme.paper)
                Text(detail).font(.system(size: 13)).foregroundStyle(memory == "32gb" && gigabytes < 32 ? Theme.sun : Theme.lilac)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            HStack(spacing: 2) {
                ForEach(choices, id: \.self) { c in
                    Button { memory = c.value } label: {
                        Text(c.label).font(.system(size: 13, weight: .bold)).foregroundStyle(c.value == memory ? Theme.ink : Theme.paper)
                            .frame(width: 58, height: 26)
                            .background(c.value == memory ? Theme.paper : .clear, in: RoundedRectangle(cornerRadius: 4))
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain).accessibilityAddTraits(c.value == memory ? .isSelected : [])
                }
            }
            .padding(3).background(Theme.raised, in: RoundedRectangle(cornerRadius: 6))
        }
    }

    private var detail: String {
        switch memory {
        case "16gb": tr("Spart Speicher. Auch für 24 GB.", "Saves memory. For 24 GB too.", "Économise la mémoire. Aussi pour 24 Go.")
        case "32gb" where gigabytes < 32: tr("Zu viel für diesen Mac mit \(gigabytes) GB.", "Too much for this Mac with \(gigabytes) GB.", "Trop pour ce Mac avec \(gigabytes) Go.")
        case "32gb": tr("Test: lädt weniger nach. Bei Standbild zurück auf Auto.", "Test: reloads less. If it freezes, go back to Auto.", "Test : recharge moins. Si l’image se fige, revenez à Auto.")
        default: tr("Nimmt das erprobte Profil 16 GB.", "Takes the tested 16 GB profile.", "Prend le profil 16 GB, éprouvé.")
        }
    }
}

/// Text that opens something.
struct LinkButton: View {
    let title: String
    let action: () -> Void
    @Local private var hover = false

    var body: some View {
        Button(action: action) {
            Text(title).font(.system(size: 13, weight: .medium))
                .foregroundStyle(hover ? Theme.paper : Theme.sun).underline(hover)
                .padding(.vertical, 4).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
    }
}

/// The pages of the advanced window.
enum WorkshopPage: String, CaseIterable {
    case game, performance, runs

    var name: String {
        switch self {
        case .game: tr("Spiel", "Game", "Jeu")
        case .performance: tr("Leistung", "Performance", "Performances")
        case .runs: tr("Läufe", "Runs", "Parties")
        }
    }
}

/// A page's name in the advanced window's list.
struct PageButton: View {
    let title: String
    let selected: Bool
    let action: () -> Void
    @Local private var hover = false

    var body: some View {
        Button(action: action) {
            Text(title).font(Theme.poster(22)).foregroundStyle(selected || hover ? Theme.paper : Theme.lilac)
                .padding(.horizontal, 14).frame(width: 190, height: 42, alignment: .leading)
                .background(selected ? Theme.raised : .clear, in: RoundedRectangle(cornerRadius: 6))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

/// Technical switches and the last runs, in place of the art: one page at a time.
struct Workshop: View {
    @ObservedObject var settings: LauncherSettings
    @ObservedObject var runner: GameRunner
    @Binding var shown: Bool
    @ObservedObject var updater: Updater
    let installing: Bool
    let openSetup: () -> Void
    @AppStorage("workshopPage") private var page = WorkshopPage.game
    @Local private var logs: [URL] = []

    var body: some View {
        HStack(alignment: .top, spacing: 64) {
            sidebar
            VStack(alignment: .leading, spacing: 0) {
                switch page {
                case .game: gamePage
                case .performance: performancePage
                case .runs: runsPage
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.top, 48)
        }
        .padding(.leading, 30).padding(.trailing, 44).padding(.top, 44)
        .frame(width: Theme.width, height: Theme.artHeight, alignment: .topLeading)
        .background(Theme.ink)
        .overlay(alignment: .topTrailing) {
            Button { shown = false } label: {
                Image(systemName: "xmark").font(.system(size: 15, weight: .bold)).foregroundStyle(Theme.lilac)
                    .frame(width: 32, height: 32).contentShape(Rectangle())
            }
            .buttonStyle(.plain).keyboardShortcut(.cancelAction).accessibilityLabel(tr("Schließen", "Close", "Fermer"))
            .padding(.top, 44).padding(.trailing, 36)
        }
        .onAppear(perform: reload)
    }

    private var sidebar: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(tr("Technik", "Advanced", "Avancé")).font(Theme.poster(40)).foregroundStyle(Theme.paper)
                .padding(.leading, 14).padding(.bottom, 14)
            ForEach(WorkshopPage.allCases, id: \.self) { p in
                PageButton(title: p.name, selected: p == page) { page = p }
            }
            VStack(alignment: .leading, spacing: 2) {
                LinkButton(title: tr("Einrichtung", "Setup", "Installation"), action: openSetup)
                LinkButton(title: tr("Silica-Ordner zeigen", "Show Silica folder", "Afficher le dossier Silica")) { NSWorkspace.shared.activateFileViewerSelecting([repoRoot]) }
                LinkButton(title: tr("Startskript zeigen", "Show start script", "Afficher le script")) { NSWorkspace.shared.activateFileViewerSelecting([startScript]) }
                UpdateLink(updater: updater, blocked: runner.running || installing)
            }
            .padding(.leading, 14).padding(.top, 40)
        }
        .frame(width: 190, alignment: .leading)
    }

    /// The rows of a page with a line between them; locked while the game runs.
    private func rows<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        Group(subviews: content()) { all in
            ForEach(all) { row in
                row.padding(.vertical, 20)
                if row.id != all.last?.id { Rectangle().fill(Theme.raised).frame(height: 1) }
            }
        }
        .disabled(runner.running)
    }

    private var gamePage: some View {
        rows {
            SwitchRow(title: "HDR", detail: tr("Nur auf Displays mit HDR. Aus: normales Bild (SDR).", "Only on displays with HDR. Off: the ordinary picture (SDR).", "Seulement sur les écrans HDR. Désactivé : image normale (SDR)."), on: $settings.hdr)
            SwitchRow(title: "Metal 4", detail: tr("Bei schwarzem Bild oder Standbildern ausschalten.", "Turn it off if the picture is black or freezes.", "À désactiver si l’image est noire ou se fige."), on: $settings.metal4)
            SwitchRow(title: tr("Ohne Wine", "Without Wine", "Sans Wine"),
                      detail: tr("Silica startet das Spiel selbst. Gleiche Spielstände.", "Silica starts the game itself. The same saves.", "Silica lance lui-même le jeu. Mêmes sauvegardes."), on: $settings.withoutWine)
            SwitchRow(title: tr("Mac-Mikrofon bei Bluetooth-Kopfhörern", "Mac microphone with Bluetooth headphones", "Micro du Mac avec un casque Bluetooth"),
                      detail: tr("Besserer Ton im Spiel. Eingabe in Discord auf „Standard“ stellen.", "Better sound in the game. Set Discord’s input to “Default”.", "Meilleur son en jeu. Réglez l’entrée de Discord sur « Par défaut »."),
                      on: $settings.macMicrophone)
        }
    }

    private var performancePage: some View {
        rows {
            MemoryRow(memory: $settings.memory)
            SwitchRow(title: tr("Pipelines vor dem Start bauen", "Build pipelines before the start", "Construire les pipelines avant le démarrage"),
                      detail: tr("Weniger Hänger. Dauert beim ersten Mal rund 6 Minuten.", "Fewer hitches. Takes about 6 minutes the first time.", "Moins de saccades. Environ 6 minutes la première fois."), on: $settings.prebuild)
            SwitchRow(title: tr("Texturkompression (Test)", "Texture compression (test)", "Compression des textures (test)"),
                      detail: tr("Spart Speicher, sobald du einmal 5 Minuten gespielt hast.", "Saves memory once you have played for 5 minutes.", "Économise la mémoire après une partie de 5 minutes."), on: $settings.texCompress)
            SwitchRow(title: tr("GPU-Zeiten messen", "Measure GPU times", "Mesurer les temps GPU"),
                      detail: tr("Schreibt alle 5 Sekunden Messwerte ins Log.", "Writes measurements to the log every 5 seconds.", "Écrit des mesures dans le journal toutes les 5 secondes."), on: $settings.gpuTimes)
        }
    }

    private var runsPage: some View {
        VStack(alignment: .leading, spacing: 10) {
            if logs.isEmpty {
                Text(tr("Noch kein Lauf. Nach dem ersten Start steht hier sein Log.", "No run yet. After the first start its log is listed here.", "Aucune partie. Après le premier démarrage, son journal apparaît ici."))
                    .font(.system(size: 13)).foregroundStyle(Theme.lilac)
            }
            ForEach(logs, id: \.self) { log in
                HStack(spacing: 20) {
                    Text(runName(log)).font(.system(size: 14)).monospacedDigit().foregroundStyle(Theme.paper)
                    Spacer()
                    LinkButton(title: tr("Öffnen", "Open", "Ouvrir")) { NSWorkspace.shared.open(log) }
                    LinkButton(title: tr("Im Finder", "In Finder", "Dans le Finder")) { NSWorkspace.shared.activateFileViewerSelecting([log]) }
                }
            }
        }
        .padding(.top, 20)
    }

    /// "play-2026-12-23-2130.log" as "23.12.2026, 21:30", in English as "2026-12-23, 21:30", in French as "23/12/2026, 21:30".
    private func runName(_ log: URL) -> String {
        let p = log.deletingPathExtension().lastPathComponent.split(separator: "-").map(String.init)
        guard p.count == 5, p[4].count == 4 else { return log.lastPathComponent }
        return tr("\(p[3]).\(p[2]).\(p[1])", "\(p[1])-\(p[2])-\(p[3])", "\(p[3])/\(p[2])/\(p[1])") + ", \(p[4].prefix(2)):\(p[4].suffix(2))"
    }

    private func reload() {
        let files = (try? FileManager.default.contentsOfDirectory(at: logFolder, includingPropertiesForKeys: nil)) ?? []
        logs = files
            .filter { $0.lastPathComponent.hasPrefix("play-") && $0.pathExtension == "log" }
            .sorted { $0.lastPathComponent > $1.lastPathComponent }
            .prefix(10).map { $0 }
    }
}

// MARK: - Window

/// The languages side by side; the one in use is bright.
struct LanguagePicker: View {
    @Binding var language: Language

    var body: some View {
        HStack(spacing: 2) {
            ForEach(Language.allCases, id: \.self) { l in
                Button { language = l } label: {
                    Text(l.rawValue.uppercased()).font(.system(size: 13, weight: .bold))
                        .foregroundStyle(l == language ? Theme.ink : Theme.paper)
                        .frame(width: 38, height: 26)
                        .background(l == language ? Theme.paper : .clear, in: RoundedRectangle(cornerRadius: 4))
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain).help(l.name).accessibilityLabel(l.name)
                .accessibilityAddTraits(l == language ? .isSelected : [])
            }
        }
        .padding(3)
        .background(Theme.ink.opacity(0.55), in: RoundedRectangle(cornerRadius: 6))
    }
}

/// Opens the invitation to Silica's Discord server in the browser or in Discord.
struct DiscordButton: View {
    private static let invitation = URL(string: "https://discord.gg/vgKuZRHGtu")!
    @Local private var hover = false

    var body: some View {
        Button { NSWorkspace.shared.open(Self.invitation) } label: {
            Label("Discord", systemImage: "bubble.left.and.bubble.right.fill").font(.system(size: 13, weight: .bold))
                .foregroundStyle(hover ? Theme.ink : Theme.paper)
                .padding(.horizontal, 12).frame(height: 32)
                .background(hover ? Theme.paper : Theme.ink.opacity(0.55), in: RoundedRectangle(cornerRadius: 6))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .help(tr("Dem Silica-Server auf Discord beitreten", "Join the Silica server on Discord", "Rejoindre le serveur Silica sur Discord"))
    }
}

/// Our own picture (drawn by Artwork.swift when build.sh makes the app) with the name on it; a plain gradient where the
/// picture is missing, as in Xcode's previews.
struct ArtView: View {
    private static let art = Bundle.main.url(forResource: "Background", withExtension: "png").flatMap(NSImage.init(contentsOf:))

    var body: some View {
        ZStack(alignment: .topLeading) {
            if let art = Self.art {
                Image(nsImage: art).resizable().interpolation(.high).scaledToFill().accessibilityHidden(true)
            } else {
                LinearGradient(colors: [Theme.ink, Theme.raised, Theme.sun], startPoint: .top, endPoint: .bottom)
            }
            Text("Silica").font(Theme.poster(132)).foregroundStyle(Theme.paper)
                .padding(.leading, 40).padding(.top, 92)
        }
    }
}

struct LauncherView: View {
    @StateObject private var settings = LauncherSettings()
    @StateObject private var runner: GameRunner
    @StateObject private var setup: SetupRunner
    @StateObject private var updater: Updater
    @StateObject private var fsr4 = FSR4Installer()
    @Local private var workshop: Bool
    @Local private var setupShown: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    init(runner: GameRunner? = nil, setup: SetupRunner? = nil, updater: Updater? = nil, workshop: Bool = false) {
        let setup = setup ?? SetupRunner()
        _setup = StateObject(wrappedValue: setup)
        _setupShown = Local(initialValue: !setup.state.ready && !workshop)
        _runner = StateObject(wrappedValue: runner ?? GameRunner())
        _updater = StateObject(wrappedValue: updater ?? Updater())
        _workshop = Local(initialValue: workshop)
    }

    var body: some View {
        ZStack(alignment: .top) {
            Theme.ink
            ArtView().frame(width: Theme.width, height: Theme.artHeight).clipped()
                .overlay(alignment: .topTrailing) {
                    HStack(spacing: 12) {
                        UpdateButton(updater: updater, blocked: runner.running || setup.running || fsr4.running)
                        DiscordButton()
                        LanguagePicker(language: $settings.language)
                    }
                    .padding(.top, 36).padding(.trailing, 28)
                }
            if workshop {
                Workshop(settings: settings, runner: runner, shown: $workshop, updater: updater, installing: fsr4.running) { workshop = false; setupShown = true }
                    .transition(reduceMotion ? .opacity : .move(edge: .bottom))
            }
            if setupShown {
                SetupPage(settings: settings, setup: setup, shown: $setupShown, blocked: fsr4.running)
                    .transition(reduceMotion ? .opacity : .move(edge: .bottom))
            }
            ControlBar(settings: settings, runner: runner, setup: setup, updater: updater, fsr4: fsr4, workshop: $workshop, setupShown: $setupShown)
                .frame(maxHeight: .infinity, alignment: .bottom)
        }
        .animation(.easeOut(duration: 0.28), value: workshop)
        .animation(.easeOut(duration: 0.28), value: setupShown)
        // Each way needs its own parts.
        .onChange(of: settings.withoutWine) { setup.refresh() }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in Task { await updater.check() } }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.willTerminateNotification)) { _ in setup.stop(); fsr4.stop(); runner.restoreMicrophone() }
        .onAppear { if !runner.running { runner.restoreMicrophone() } }
        .ignoresSafeArea()
        .frame(width: Theme.width, height: Theme.height)
        .preferredColorScheme(.dark)
    }
}

struct LauncherPreview: PreviewProvider {
    static var previews: some View { LauncherView() }
}

#if !SNAPSHOT
@main
struct SilicaLauncherApp: App {
    var body: some Scene {
        WindowGroup("Silica Launcher") {
            LauncherView()
        }
        .windowStyle(.hiddenTitleBar)
        .windowResizability(.contentSize)
    }
}
#endif
