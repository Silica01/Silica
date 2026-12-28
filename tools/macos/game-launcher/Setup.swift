// The launcher's setup page: what this Mac still needs, a button for each thing the user has to do, and one that runs
// tools/macos/setup-native.sh, which gathers and builds what is missing. With the switch "Without Wine" off it is
// setup-arm64.sh, which builds Wine too.

import AppKit
import SwiftUI

// MARK: - What is there

/// What the setup needs and what it has made, as found on this Mac.
struct SetupState {
    /// The launcher's switch (LauncherSettings.withoutWine): each way needs its own parts.
    var withoutWine = true
    var system = 27
    var commandLineTools = false
    var homebrew = false
    var shaderConverter = false
    /// Apple's installer for it, when it lies in Downloads.
    var shaderConverterPackage: URL?
    var translator = false
    var freeGB = 0
    var wine = false
    var silica = false
    /// The runtime of our own has been built (tools/macos/arm64-lib.sh).
    var native = false

    var neededGB: Int { withoutWine ? 12 : 20 }

    /// Everything the game's start needs has been built.
    var ready: Bool { withoutWine ? native : wine && silica }
    var enoughSpace: Bool { (withoutWine ? native : wine) || freeGB >= neededGB }
    /// The setup script can run through.
    var canRun: Bool { system >= 27 && commandLineTools && homebrew && (withoutWine ? translator : shaderConverter) && enoughSpace }

    static func look() -> SetupState {
        let files = FileManager.default
        func there(_ path: String) -> Bool { files.fileExists(atPath: path) }
        func built(_ path: String) -> Bool { there(repoRoot.appendingPathComponent("target/" + path).path) }
        let downloads = files.homeDirectoryForCurrentUser.appendingPathComponent("Downloads")
        let names = (try? files.contentsOfDirectory(atPath: downloads.path)) ?? []
        let crossOver = ["/Applications", files.homeDirectoryForCurrentUser.path + "/Applications"]
            .map { $0 + "/CrossOver Preview.app/Contents/SharedSupport/CrossOver/lib/apple_gptk/external/D3DMetal.framework/Versions/A/Resources/libmetalirconverter.dylib" }

        var s = SetupState()
        s.withoutWine = UserDefaults.standard.object(forKey: "withoutWine") == nil || UserDefaults.standard.bool(forKey: "withoutWine")
        s.system = ProcessInfo.processInfo.operatingSystemVersion.majorVersion
        s.commandLineTools = there("/Library/Developer/CommandLineTools/usr/bin/clang") || there("/Applications/Xcode.app")
        s.homebrew = there("/opt/homebrew/bin/brew")
        s.shaderConverter = there("/usr/local/lib/libmetalirconverter.dylib") || crossOver.contains(where: there)
        s.shaderConverterPackage = names.first {
            let n = $0.lowercased()
            return n.contains("shader") && n.contains("converter") && (n.hasSuffix(".pkg") || n.hasSuffix(".dmg"))
        }.map(downloads.appendingPathComponent)
        let staged = ["native-parts", "wine-arm64"].contains { built($0 + "/lib/external/CrossArchitecture.framework") }
        s.translator = staged
            || names.contains { $0.hasPrefix("Game_Porting_Toolkit") && $0.hasSuffix(".dmg") }
        let space = try? repoRoot.resourceValues(forKeys: [.volumeAvailableCapacityKey]).volumeAvailableCapacity
        s.freeGB = (space ?? 0) / 1_073_741_824
        s.wine = built("wine-arm64/bin/wine")
        s.silica = built("arm64ec-pc-windows-msvc/release/silica.exe") && built("metal-arm64/aarch64-unix/silica_metal.so")
            && (built("wineprefix-arm64-play-crossarch") || built("wineprefix-arm64-play"))
        s.native = staged && built("arm64-test/lib/ntdll.so")
        return s
    }
}

// MARK: - Running it

/// Starts one of the repository's scripts in the background, its output in `log`. `done` says whether it went well; it is
/// called off the main thread.
func runScript(_ script: URL, shell: String, log: URL, extra: [String: String] = [:], done: @escaping @Sendable (Bool) -> Void) throws -> Process {
    let files = FileManager.default
    try files.createDirectory(at: log.deletingLastPathComponent(), withIntermediateDirectories: true)
    files.createFile(atPath: log.path, contents: nil)
    let out = try FileHandle(forWritingTo: log)
    var env = ProcessInfo.processInfo.environment
    // An app started from the Finder has only the system's folders in its path.
    env["PATH"] = "/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin"
    env["NONINTERACTIVE"] = "1"
    env["HOMEBREW_NO_ENV_HINTS"] = "1"
    env["TERM"] = "dumb"
    let p = Process()
    // A process group of its own, so that stopping reaches the compilers too.
    p.executableURL = URL(fileURLWithPath: "/usr/bin/perl")
    p.arguments = ["-e", "setpgrp(0, 0); exec @ARGV or exit 127", shell, script.path]
    p.environment = env.merging(extra) { $1 }
    p.currentDirectoryURL = repoRoot
    p.standardInput = FileHandle.nullDevice
    p.standardOutput = out
    p.standardError = out
    p.terminationHandler = { done($0.terminationReason == .exit && $0.terminationStatus == 0) }
    try p.run()
    return p
}

/// What such a script has said so far, without colours and empty lines.
func logLines(_ log: URL) -> [String] {
    let data = (try? Data(contentsOf: log)) ?? Data()
    return String(decoding: data, as: UTF8.self)
        .replacingOccurrences(of: "\u{1B}\\[[0-9;]*[A-Za-z]", with: "", options: .regularExpression)
        .split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
}

/// Runs the setup script and follows it by its log.
@MainActor
final class SetupRunner: ObservableObject {
    enum Outcome { case done, failed, stopped }

    @Published var state = SetupState.look()
    @Published var running = false
    @Published var step = 0
    @Published var line = ""
    @Published var outcome: Outcome?
    @Published var startedAt: Date?

    static let log = repoRoot.appendingPathComponent("target/setup.log")
    private var process: Process?
    private var poll: Timer?
    private var awake: NSObjectProtocol?

    /// The script's own "==>" lines, by what they begin with, and what they mean.
    var steps: [(marks: [String], name: Phrase)] { state.withoutWine ? Self.nativeSteps : Self.wineSteps }
    private static let nativeSteps: [(marks: [String], name: Phrase)] = [
        (["installing", "setting up Rust"], Phrase("Rust einrichten", "Setting up Rust", "Installation de Rust")),
        (["downloading llvm-mingw", "extracting llvm-mingw", "llvm-mingw already", "fetching a signed", "checking ", "staging "],
         Phrase("Bausteine laden", "Downloading parts", "Téléchargement des composants")),
        (["building Silica"], Phrase("Silica bauen", "Building Silica", "Construction de Silica")),
    ]
    private static let wineSteps: [(marks: [String], name: Phrase)] = [
        (["installing"], Phrase("Werkzeuge installieren", "Installing tools", "Installation des outils")),
        (["setting up Rust"], Phrase("Rust einrichten", "Setting up Rust", "Installation de Rust")),
        (["downloading llvm-mingw", "extracting llvm-mingw", "llvm-mingw already", "checking Microsoft", "Metal Shader Converter", "fetching a signed", "using "],
         Phrase("Bausteine laden", "Downloading parts", "Téléchargement des composants")),
        (["building native ARM64 Wine", "native ARM64 Wine 12 already"], Phrase("Wine bauen, das dauert am längsten", "Building Wine, the longest step", "Construction de Wine, l’étape la plus longue")),
        (["Apple CrossArchitecture", "checking ", "staging ", "configuring "], Phrase("Wine einrichten", "Setting up Wine", "Configuration de Wine")),
        (["building the native ARM64 Metal bridge", "native ARM64 Metal bridge", "building the native ARM64 FSR 4"], Phrase("Verbindung zu Metal bauen", "Building the Metal bridge", "Construction du pont Metal")),
        (["building and smoke-testing"], Phrase("Silica bauen und prüfen", "Building and testing Silica", "Construction et test de Silica")),
    ]

    /// The step a line of the log opens, if it opens one.
    func step(of line: String) -> Int? {
        guard line.hasPrefix("==> ") else { return nil }
        let text = line.dropFirst(4)
        return steps.firstIndex { $0.marks.contains { text.hasPrefix($0) } }
    }

    func refresh() { if !running { state = .look() } }

    func start() {
        refresh()
        guard !running, state.canRun else { return }
        (step, line, outcome) = (0, "", nil)
        do {
            process = try runScript(repoRoot.appendingPathComponent(state.withoutWine ? "tools/macos/setup-native.sh" : "tools/macos/setup-arm64.sh"), shell: "/bin/zsh", log: Self.log) { [weak self] ok in
                Task { @MainActor in self?.finish(ok) }
            }
        } catch { outcome = .failed; line = error.localizedDescription; return }
        running = true
        startedAt = Date()
        awake = ProcessInfo.processInfo.beginActivity(options: [.userInitiated, .idleSystemSleepDisabled], reason: "Silica setup")
        poll = Timer.scheduledTimer(withTimeInterval: 0.5, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.read() }
        }
    }

    func stop() {
        guard let p = process, p.isRunning else { return }
        outcome = .stopped
        kill(-p.processIdentifier, SIGTERM)
    }

    private func read() {
        let lines = logLines(Self.log)
        // Steps only go forward: a skipped one says so in passing.
        step = max(step, lines.compactMap(step(of:)).max() ?? 0)
        // What went wrong is the script's own "error:" line, not whatever came last.
        let problem = running ? nil : lines.last { $0.hasPrefix("error:") }
        line = problem ?? lines.last ?? ""
    }

    private func finish(_ ok: Bool) {
        poll?.invalidate()
        poll = nil
        process = nil
        running = false
        if let awake { ProcessInfo.processInfo.endActivity(awake) }
        awake = nil
        read()
        state = .look()
        if outcome != .stopped { outcome = ok && state.ready ? .done : .failed }
        if outcome != .stopped { NSApp?.requestUserAttention(.informationalRequest) }
    }
}

// MARK: - Page

/// One thing the setup needs: a mark, what it is, and what the user can do about it.
struct NeedRow: View {
    let met: Bool
    var optional = false
    let title: String
    let detail: String
    var action: (title: String, run: () -> Void)?

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Image(systemName: met ? "checkmark.circle.fill" : optional ? "circle.dashed" : "circle")
                .font(.system(size: 16, weight: .semibold)).foregroundStyle(met ? Theme.sun : Theme.lilac)
                .accessibilityLabel(met ? tr("Erledigt", "Done", "Terminé") : tr("Offen", "Open", "À faire"))
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.system(size: 15, weight: .semibold)).foregroundStyle(Theme.paper)
                if !met { Text(detail).font(.system(size: 13)).foregroundStyle(Theme.lilac).fixedSize(horizontal: false, vertical: true) }
            }
            Spacer(minLength: 12)
            if !met, let action { LinkButton(title: action.title, action: action.run) }
        }
    }
}

struct SetupPage: View {
    @ObservedObject var settings: LauncherSettings
    @ObservedObject var setup: SetupRunner
    @Binding var shown: Bool
    /// FSR 4 is being installed in the same folder.
    let blocked: Bool

    var body: some View {
        HStack(alignment: .top, spacing: 56) {
            VStack(alignment: .leading, spacing: 18) {
                Text(tr("Einrichtung", "Setup", "Installation")).font(Theme.poster(40)).foregroundStyle(Theme.paper)
                needs
            }
            .frame(width: 520, alignment: .leading)
            VStack(alignment: .leading, spacing: 14) {
                HStack(spacing: 16) {
                    Spacer()
                    LanguagePicker(language: $settings.language)
                    Button { shown = false } label: {
                        Image(systemName: "xmark").font(.system(size: 15, weight: .bold)).foregroundStyle(Theme.lilac)
                            .frame(width: 32, height: 32).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain).keyboardShortcut(.cancelAction).accessibilityLabel(tr("Schließen", "Close", "Fermer"))
                }
                .frame(height: 48)
                progress
            }
        }
        .padding(.horizontal, 44).padding(.top, 44)
        .frame(width: Theme.width, height: Theme.artHeight, alignment: .topLeading)
        .background(Theme.ink)
        .onAppear { setup.refresh() }
        // The user comes back from Apple's site or an installer.
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in setup.refresh() }
    }

    private func open(_ address: String) { NSWorkspace.shared.open(URL(string: address)!) }

    @ViewBuilder private var needs: some View {
        let s = setup.state
        let load = tr("Laden", "Download", "Télécharger")
        VStack(alignment: .leading, spacing: 14) {
            NeedRow(met: s.system >= 27, title: "macOS 27",
                    detail: tr("Dieser Mac hat macOS \(s.system). Dafür gibt es den Weg über Rosetta, siehe README.",
                               "This Mac has macOS \(s.system). For it there is the way over Rosetta, see the README.",
                               "Ce Mac a macOS \(s.system). Pour lui, il existe la voie par Rosetta, voir le README."))
            NeedRow(met: s.commandLineTools, title: tr("Apples Entwicklerwerkzeuge", "Apple's command line tools", "Outils de développement d’Apple"),
                    detail: tr("Kostenlos. macOS lädt sie selbst.", "Free. macOS downloads them itself.", "Gratuits. macOS les télécharge lui-même."),
                    action: (tr("Installieren", "Install", "Installer"), {
                        _ = try? Process.run(URL(fileURLWithPath: "/usr/bin/xcode-select"), arguments: ["--install"])
                    }))
            NeedRow(met: s.homebrew, title: "Homebrew",
                    detail: tr("Lade die .pkg-Datei und öffne sie.", "Download the .pkg file and open it.", "Téléchargez le fichier .pkg et ouvrez-le."),
                    action: (load, { open("https://github.com/Homebrew/brew/releases/latest") }))
            if !s.withoutWine {
                NeedRow(met: s.shaderConverter, title: "Metal Shader Converter",
                        detail: s.shaderConverterPackage == nil
                            ? tr("Von Apple, mit kostenlosem Apple-Konto. Laden und öffnen.", "From Apple, with a free Apple account. Download and open it.", "D’Apple, avec un compte Apple gratuit. À télécharger et à ouvrir.")
                            : tr("Liegt schon in deinen Downloads.", "Already in your Downloads.", "Déjà dans vos téléchargements."),
                        action: s.shaderConverterPackage.map { url in (tr("Öffnen", "Open", "Ouvrir"), { NSWorkspace.shared.open(url) }) }
                            ?? (load, { open("https://developer.apple.com/metal/shader-converter/") }))
            }
            NeedRow(met: s.translator, optional: !s.withoutWine, title: "Game Porting Toolkit 4.0",
                    detail: s.withoutWine
                        ? tr("Von Apple, mit kostenlosem Apple-Konto. Beta 4 oder neuer laden und die .dmg in den Downloads lassen.",
                             "From Apple, with a free Apple account. Download beta 4 or newer and leave the .dmg in Downloads.",
                             "D’Apple, avec un compte Apple gratuit. Téléchargez la bêta 4 ou plus récente et laissez le .dmg dans Téléchargements.")
                        : tr("Empfohlen, macht das Spiel schneller. Beta 4 oder neuer laden und die .dmg in den Downloads lassen.",
                             "Recommended, makes the game faster. Download beta 4 or newer and leave the .dmg in Downloads.",
                             "Recommandé, accélère le jeu. Téléchargez la bêta 4 ou plus récente et laissez le .dmg dans Téléchargements."),
                    action: (load, { open("https://developer.apple.com/download/all/?q=game%20porting%20toolkit") }))
            NeedRow(met: s.enoughSpace, title: tr("\(s.neededGB) GB freier Platz", "\(s.neededGB) GB of free space", "\(s.neededGB) Go d’espace libre"),
                    detail: tr("Gerade sind \(s.freeGB) GB frei.", "\(s.freeGB) GB are free right now.", "\(s.freeGB) Go sont libres en ce moment."))
            NeedRow(met: !settings.gameFolder.isEmpty, title: tr("Dein Spielordner", "Your game folder", "Le dossier de votre jeu"),
                    detail: settings.folderProblem?.text ?? tr("Deine eigene Kopie des Spiels.", "Your own copy of the game.", "Votre propre copie du jeu."),
                    action: (tr("Wählen", "Choose", "Choisir"), { settings.chooseFolder() }))
        }
        .disabled(setup.running)
    }

    @ViewBuilder private var progress: some View {
        if setup.running {
            Text(tr("Schritt \(setup.step + 1) von \(setup.steps.count)", "Step \(setup.step + 1) of \(setup.steps.count)", "Étape \(setup.step + 1) sur \(setup.steps.count)"))
                .font(Theme.poster(28)).monospacedDigit().foregroundStyle(Theme.paper)
            Text(setup.steps[setup.step].name.text).font(.system(size: 15, weight: .semibold)).foregroundStyle(Theme.paper)
            HStack(spacing: 4) {
                ForEach(0..<setup.steps.count, id: \.self) { i in
                    RoundedRectangle(cornerRadius: 2).fill(i < setup.step ? Theme.sun : i == setup.step ? Theme.pink : Theme.raised).frame(height: 6)
                }
            }
            .accessibilityHidden(true)
            if let started = setup.startedAt {
                TimelineView(.periodic(from: started, by: 30)) { now in
                    let minutes = max(0, Int(now.date.timeIntervalSince(started) / 60))
                    note(tr("Läuft seit \(minutes) min. Du kannst den Mac weiter benutzen.", "Running for \(minutes) min. You can go on using the Mac.", "En cours depuis \(minutes) min. Vous pouvez continuer à utiliser le Mac."))
                }
            }
            Text(setup.line).font(.system(size: 12, design: .monospaced)).foregroundStyle(Theme.lilac)
                .lineLimit(2).truncationMode(.middle).frame(height: 32, alignment: .topLeading)
            LinkButton(title: tr("Abbrechen", "Stop", "Arrêter")) { setup.stop() }
        } else {
            headline
            // The bar's large button starts the setup; this one is for a Mac that has it already.
            if setup.state.ready {
                LinkButton(title: tr("Erneut prüfen", "Check again", "Vérifier à nouveau")) { setup.start() }.disabled(blocked)
            }
            if setup.outcome == .failed || setup.outcome == .stopped {
                LinkButton(title: tr("Protokoll öffnen", "Open log", "Ouvrir le journal")) { NSWorkspace.shared.open(SetupRunner.log) }
            }
        }
    }

    @ViewBuilder private var headline: some View {
        if setup.outcome == .failed {
            title(tr("Das hat nicht geklappt", "That did not work", "Cela n’a pas fonctionné"))
            Text(setup.line).font(.system(size: 13)).foregroundStyle(Theme.sun).lineLimit(5).textSelection(.enabled)
            note(tr("Fertige Schritte bleiben. Du kannst es einfach noch einmal versuchen.", "Finished steps are kept. You can simply try again.", "Les étapes terminées sont conservées. Vous pouvez simplement réessayer."))
        } else if setup.state.ready {
            title(tr("Alles eingerichtet", "All set up", "Tout est installé"))
            note(tr("Du kannst spielen. Beim ersten Start werden noch die Shader übersetzt, das Bild ist dann eine Weile lückenhaft.",
                    "You can play. The first start still translates the shaders, so the picture has gaps for a while.",
                    "Vous pouvez jouer. Le premier démarrage traduit encore les shaders, l’image est donc incomplète pendant un moment."))
        } else if setup.state.canRun {
            title(tr("Bereit zum Einrichten", "Ready to set up", "Prêt pour l’installation"))
            note(setup.state.withoutWine ? nativeNote : tr("Silica baut jetzt alles auf deinem Mac. Das dauert eine Weile, allein Wine etwa 20 Minuten oder mehr.",
                    "Silica now builds everything on your Mac. That takes a while, Wine alone about 20 minutes or more.",
                    "Silica construit maintenant tout sur votre Mac. Cela prend un moment, environ 20 minutes ou plus rien que pour Wine."))
        } else {
            title(tr("Erst die offenen Punkte", "First the open items", "D’abord les points ouverts"))
            note(tr("Erledige links, was noch offen ist. Silica merkt von selbst, wenn etwas da ist.",
                    "Do what is still open on the left. Silica notices by itself when something is there.",
                    "Terminez ce qui reste à gauche. Silica remarque tout seul ce qui est installé."))
        }
    }

    private var nativeNote: String {
        tr("Silica baut jetzt alles auf deinem Mac. Das dauert ein paar Minuten.",
           "Silica now builds everything on your Mac. That takes a few minutes.",
           "Silica construit maintenant tout sur votre Mac. Cela prend quelques minutes.")
    }

    private func title(_ text: String) -> some View { Text(text).font(Theme.poster(28)).foregroundStyle(Theme.paper) }
    private func note(_ text: String) -> some View {
        Text(text).font(.system(size: 13)).foregroundStyle(Theme.lilac).fixedSize(horizontal: false, vertical: true)
    }
}
