// Silica Launcher: a window to pick the main switches and start the game.
// The chosen values are passed as environment variables to tools/macos/start-game.zsh,
// which keeps every other default. While the game runs the launcher hides itself and
// comes back when the game has quit.
//
// Open this folder in Xcode (Package.swift) for previews; build.sh makes the Desktop app.

import AppKit
import SwiftUI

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
        panel.message = "Wähle den Ordner, in dem \(executable) liegt."
        panel.prompt = "Auswählen"
        if !folder.isEmpty { panel.directoryURL = URL(fileURLWithPath: folder) }
        return panel.runModal() == .OK ? panel.url?.path : nil
    }
}

// MARK: - Look

/// Colors, type and sizes of the launcher in one place. The colors come from the key art: its frame, its sunset.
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
    /// How far the bar's upper edge climbs from left to right, like the cuts between the art's panels.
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

/// The start button: the left edge falls away as the V of the logo does.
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

/// The launcher's choices, kept between runs.
@MainActor
final class LauncherSettings: ObservableObject {
    @AppStorage("fsr4") var fsr4 = "1"
    @AppStorage("upscalerMode") var mode = "quality"
    @AppStorage("output") var output = "1920x1080"
    @AppStorage("frameGen") var frameGen = false
    @AppStorage("metal4") var metal4 = true
    @AppStorage("gpuTimes") var gpuTimes = false
    @AppStorage("texCompress") var texCompress = false
    @AppStorage("prebuild") var prebuild = false
    @AppStorage("gameFolder") private var chosenFolder = ""
    /// Why the folder chosen last was not taken.
    @Published var folderProblem = ""

    /// The game's folder: the chosen one, else the usual one if the game is there; empty when there is none.
    var gameFolder: String {
        if GameFolder.holdsGame(chosenFolder) { return chosenFolder }
        return GameFolder.holdsGame(GameFolder.usual) ? GameFolder.usual : ""
    }

    func chooseFolder() {
        guard let folder = GameFolder.ask(startingAt: gameFolder) else { return }
        guard GameFolder.holdsGame(folder) else {
            folderProblem = "In „\((folder as NSString).lastPathComponent)“ liegt keine \(GameFolder.executable). Wähle den Ordner mit dieser Datei."
            return
        }
        folderProblem = ""
        chosenFolder = folder
    }

    /// The choices as the start script's variables.
    var environment: [String: String] {
        var env = [
            "SILICA_GAME_EXE": GameFolder.winePath(gameFolder),
            "SILICA_FSR4": fsr4,
            "SILICA_UPSCALER_MODE": mode,
            "SILICA_OUTPUT": output,
            "SILICA_METALFX_FG": frameGen ? "1" : "0",
            "SILICA_METAL4_CMD": metal4 ? "1" : "0",
            "SILICA_METAL_TEX_COMPRESS": texCompress ? "1" : "0",
            "SILICA_PREWARM": prebuild ? "full" : "0",
        ]
        if gpuTimes { env["SILICA_METAL_GPU_TIMES"] = "1" }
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
    @Published var message = ""
    @Published var startedAt: Date?
    @Published var prebuild: PrebuildProgress?
    private var poll: Timer?

    func start(_ settings: LauncherSettings) {
        guard !running else { return }
        guard FileManager.default.isExecutableFile(atPath: startScript.path) else {
            message = "Startskript nicht gefunden: \(startScript.path)"
            return
        }
        guard !settings.gameFolder.isEmpty else {
            message = "Wähle zuerst deinen Spielordner."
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
                self.running = false
                let minutes = self.startedAt.map { Int(Date().timeIntervalSince($0) / 60) } ?? 0
                self.message = status == 0
                    ? "Spiel beendet nach \(minutes) min."
                    : "Spiel beendet (Status \(status)) nach \(minutes) min."
                NSApp.unhide(nil)
                NSApp.activate(ignoringOtherApps: true)
                NSApp.windows.first?.makeKeyAndOrderFront(nil)
            }
        }
        do {
            try p.run()
            running = true
            startedAt = Date()
            if settings.prebuild {
                // Kept in front while the pipelines are built: hidden once the game starts.
                message = "Pipelines werden geprüft …"
                prebuild = PrebuildProgress()
                startPolling()
            } else {
                message = "Spiel läuft …"
                NSApp.hide(nil)
            }
        } catch {
            message = "Start fehlgeschlagen: \(error.localizedDescription)"
        }
    }
}

/// What the pre-build (SILICA_PREWARM=full, tools/macos/silica.sh) has done, read from its log.
struct PrebuildProgress {
    var phase = "Spiel wird vorbereitet …"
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
            if line.hasPrefix("SILICA_END") { done = true; phase = "Fertig, Spiel startet …"; continue }
            if line.contains("pipelines    plan:") {
                let n = numbers(in: line.components(separatedBy: "plan:").last ?? "")
                if n.count >= 3 { (total, before, toMake) = (n[0], n[1], n[2]) }
                phase = toMake == 0 ? "Alle Pipelines schon gebaut" : "Pipelines werden gebaut"
                fraction = toMake == 0 ? 1 : 0
                continue
            }
            // "<file>: 13480 of 27145 pipelines to make (49%), 153 s; ..." / "...: 900 of 25889 containers (3%) ..."
            for (what, name) in [(" pipelines to make", "Pipelines werden gebaut"), (" containers", "Shader werden übersetzt")] {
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
        message = "Spiel läuft …"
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
    @State private var hover = false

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

let upscalerOptions = [
    Option(choice: upscalers[0], note: "schärfer", detail: "Das schärfere Bild."),
    Option(choice: upscalers[1], note: "schneller", detail: "Etwas schneller, rund 1,5 ms pro Bild."),
]
let modeOptions = [
    Option(choice: modes[0], note: "67 % pro Seite", detail: "Rendert mit 67 % pro Seite. Schönstes Bild."),
    Option(choice: modes[1], note: "58 % pro Seite", detail: "Rendert mit 58 % pro Seite."),
    Option(choice: modes[2], note: "50 % pro Seite", detail: "Rendert mit 50 % pro Seite. Schnellstes Bild."),
]
let outputOptions = outputs.map { c in
    Option(choice: c, note: c.value.replacingOccurrences(of: "x", with: " × "),
           detail: "Hochskaliert auf \(c.value.replacingOccurrences(of: "x", with: " × ")).")
}

/// A setting with a list that opens above the bar.
struct OptionItem: View {
    let name: String
    let options: [Option]
    @Binding var value: String
    @State private var open = false

    var body: some View {
        let now = options.first { $0.id == value }
        BarItem(name: name, value: now?.choice.label ?? value, note: now?.note ?? "", active: open) { open.toggle() }
            .popover(isPresented: $open, arrowEdge: .top) {
                VStack(alignment: .leading, spacing: 2) {
                    ForEach(options) { o in
                        Button { value = o.id; open = false } label: {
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
                }
                .padding(8).frame(width: 330)
                .background(Theme.ink)
            }
    }
}

/// The start button; while the game starts or runs it says so instead.
struct StartButton: View {
    let running: Bool
    let building: Bool
    let hasGame: Bool
    let action: () -> Void
    @State private var hover = false

    var body: some View {
        Button(action: action) {
            Text(building ? "Startet" : running ? "Läuft" : hasGame ? "Spielen" : "Ordner wählen")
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

    var body: some View {
        HStack(alignment: .center, spacing: 22) {
            Text(progress.fraction.map { "\(Int($0 * 100)) %" } ?? "…")
                .font(Theme.poster(56)).monospacedDigit().foregroundStyle(Theme.paper)
                .frame(minWidth: 128, alignment: .leading)
            VStack(alignment: .leading, spacing: 3) {
                Text(progress.phase).font(Theme.poster(22)).foregroundStyle(Theme.paper)
                Text(progress.total > 0
                     ? "\(progress.made) von \(progress.toMake) neu, \(progress.before) von \(progress.total) schon fertig"
                     : "Das dauert beim ersten Mal einige Minuten.")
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
    @Binding var workshop: Bool

    private var building: PrebuildProgress? {
        guard runner.running, let p = runner.prebuild, !p.done else { return nil }
        return p
    }

    private var status: String {
        if building != nil { return "Das Spiel startet danach von selbst." }
        if !settings.folderProblem.isEmpty { return settings.folderProblem }
        if !runner.message.isEmpty { return runner.message }
        return settings.gameFolder.isEmpty ? "Zeig Silica den Ordner mit deinem Spiel." : "Bereit"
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
                    ProgressRow(progress: p)
                } else {
                    HStack(spacing: 14) {
                        OptionItem(name: "Upscaler", options: upscalerOptions, value: $settings.fsr4)
                        OptionItem(name: "Modus", options: modeOptions, value: $settings.mode)
                        OptionItem(name: "Ausgabe", options: outputOptions, value: $settings.output)
                        BarItem(name: "Frame Generation", value: settings.frameGen ? "An" : "Aus",
                                note: settings.frameGen ? "mit Zwischenbildern" : "nur echte Bilder") { settings.frameGen.toggle() }
                            .help("Erzeugt Zwischenbilder. Das kostet GPU-Zeit, ohne sie sind es mehr echte Bilder.")
                    }
                    .disabled(runner.running)
                }
                Spacer(minLength: 8)
                BarItem(name: "Technik", value: settings.metal4 ? "Metal 4" : "Metal 3",
                        note: settings.gpuTimes ? "Messlauf an" : "Schalter und Läufe", active: workshop) { workshop.toggle() }
                    .padding(.trailing, 14)
                StartButton(running: runner.running, building: building != nil, hasGame: !settings.gameFolder.isEmpty) {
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
                    .foregroundStyle(settings.folderProblem.isEmpty ? Theme.lilac : Theme.sun)
                    .lineLimit(1).truncationMode(.middle)
                Spacer(minLength: 12)
                if !settings.gameFolder.isEmpty {
                    Text((settings.gameFolder as NSString).abbreviatingWithTildeInPath).font(.system(size: 13))
                        .foregroundStyle(Theme.lilac).lineLimit(1).truncationMode(.head)
                    if !runner.running { LinkButton(title: "Spielordner ändern") { settings.chooseFolder() } }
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

/// Text that opens something.
struct LinkButton: View {
    let title: String
    let action: () -> Void
    @State private var hover = false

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

/// Technical switches and the last runs, in place of the art.
struct Workshop: View {
    @ObservedObject var settings: LauncherSettings
    @ObservedObject var runner: GameRunner
    @Binding var shown: Bool
    @State private var logs: [URL] = []

    var body: some View {
        HStack(alignment: .top, spacing: 56) {
            VStack(alignment: .leading, spacing: 24) {
                Text("Technik").font(Theme.poster(40)).foregroundStyle(Theme.paper)
                Group {
                    SwitchRow(title: "Metal 4", detail: "Neuer Befehlsweg zur GPU. Aus nimmt den Weg über Metal 3.", on: $settings.metal4)
                    SwitchRow(title: "Pipelines vor dem Start bauen",
                              detail: "Beim ersten Mal rund 6 Minuten, danach nur fehlende. Weniger Hänger im Spiel.", on: $settings.prebuild)
                    SwitchRow(title: "Texturkompression (Test)",
                              detail: "Verlustfrei. Lernt im ersten Lauf (mindestens 5 Minuten spielen) und spart ab dem nächsten Start.",
                              on: $settings.texCompress)
                    SwitchRow(title: "GPU-Zeiten messen",
                              detail: "Schreibt alle 5 Sekunden die Zeiten pro Shader und Durchgang ins Log.", on: $settings.gpuTimes)
                }
                .disabled(runner.running)
                HStack(spacing: 22) {
                    LinkButton(title: "Silica-Ordner zeigen") { NSWorkspace.shared.activateFileViewerSelecting([repoRoot]) }
                    LinkButton(title: "Startskript zeigen") { NSWorkspace.shared.activateFileViewerSelecting([startScript]) }
                }
            }
            .frame(width: 470, alignment: .leading)

            VStack(alignment: .leading, spacing: 16) {
                HStack(alignment: .center) {
                    Text("Läufe").font(Theme.poster(40)).foregroundStyle(Theme.paper)
                    Spacer()
                    Button { shown = false } label: {
                        Image(systemName: "xmark").font(.system(size: 15, weight: .bold)).foregroundStyle(Theme.lilac)
                            .frame(width: 32, height: 32).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain).keyboardShortcut(.cancelAction).accessibilityLabel("Schließen")
                }
                if logs.isEmpty {
                    Text("Noch kein Lauf. Nach dem ersten Start steht hier sein Log.")
                        .font(.system(size: 13)).foregroundStyle(Theme.lilac)
                }
                VStack(spacing: 6) {
                    ForEach(logs, id: \.self) { log in
                        HStack(spacing: 16) {
                            Text(runName(log)).font(.system(size: 14)).monospacedDigit().foregroundStyle(Theme.paper)
                            Spacer()
                            LinkButton(title: "Öffnen") { NSWorkspace.shared.open(log) }
                            LinkButton(title: "Im Finder") { NSWorkspace.shared.activateFileViewerSelecting([log]) }
                        }
                    }
                }
            }
        }
        .padding(.horizontal, 44).padding(.top, 44)
        .frame(width: Theme.width, height: Theme.artHeight, alignment: .topLeading)
        .background(Theme.ink)
        .onAppear(perform: reload)
    }

    /// "play-2026-12-23-2130.log" as "23.12.2026, 21:30".
    private func runName(_ log: URL) -> String {
        let p = log.deletingPathExtension().lastPathComponent.split(separator: "-").map(String.init)
        guard p.count == 5, p[4].count == 4 else { return log.lastPathComponent }
        return "\(p[3]).\(p[2]).\(p[1]), \(p[4].prefix(2)):\(p[4].suffix(2))"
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

/// The game's own key art, read from the user's game folder (never copied into the repository), or the game's name on
/// a sunset where the art is missing.
struct ArtView: View {
    let folder: String
    @State private var keyArt: NSImage?

    var body: some View {
        picture.task(id: folder) { keyArt = folder.isEmpty ? nil : NSImage(contentsOfFile: folder + "/xbs_splash.png") }
    }

    @ViewBuilder private var picture: some View {
        if let keyArt {
            Image(nsImage: keyArt).resizable().interpolation(.high).scaledToFill()
                .accessibilityLabel("Grand Theft Auto VI")
        } else {
            LinearGradient(colors: [Theme.raised, Theme.pink, Theme.sun], startPoint: .top, endPoint: .bottom)
                .overlay { Text("GTA VI").font(Theme.poster(150)).foregroundStyle(Theme.paper) }
        }
    }
}

struct LauncherView: View {
    @StateObject private var settings = LauncherSettings()
    @StateObject private var runner: GameRunner
    @State private var workshop: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    init(runner: GameRunner? = nil, workshop: Bool = false) {
        _runner = StateObject(wrappedValue: runner ?? GameRunner())
        _workshop = State(initialValue: workshop)
    }

    var body: some View {
        ZStack(alignment: .top) {
            Theme.ink
            ArtView(folder: settings.gameFolder).frame(width: Theme.width, height: Theme.artHeight).clipped()
            if workshop {
                Workshop(settings: settings, runner: runner, shown: $workshop)
                    .transition(reduceMotion ? .opacity : .move(edge: .bottom))
            }
            ControlBar(settings: settings, runner: runner, workshop: $workshop)
                .frame(maxHeight: .infinity, alignment: .bottom)
        }
        .animation(.easeOut(duration: 0.28), value: workshop)
        .ignoresSafeArea()
        .frame(width: Theme.width, height: Theme.height)
        .preferredColorScheme(.dark)
    }
}

#Preview {
    LauncherView()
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
