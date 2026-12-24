// FSR 4 is an extra: the launcher offers it in the upscaler's list and installs it with tools/macos/fsr4/install.sh.

import AppKit
import SwiftUI

/// Runs the install script and follows it by its log.
@MainActor
final class FSR4Installer: ObservableObject {
    @Published var running = false
    @Published var step = Phrase("", "", "")
    /// Why the last try did not work; empty when it did or there was none.
    @Published var problem = ""

    static let log = repoRoot.appendingPathComponent("target/fsr4-install.log")
    private var process: Process?
    private var poll: Timer?

    /// The compilers for its shaders come with Xcode only, not with the command line tools.
    static var xcode: URL? { NSWorkspace.shared.urlForApplication(withBundleIdentifier: "com.apple.dt.Xcode") }

    /// The script's own lines, by what is in them, and what they mean.
    private static let steps: [(mark: String, name: Phrase)] = [
        ("Metal toolchain", Phrase("Apples Metal-Werkzeuge laden", "Downloading Apple's Metal tools", "Téléchargement des outils Metal d’Apple")),
        ("downloading the port", Phrase("FSR 4 laden", "Downloading FSR 4", "Téléchargement de FSR 4")),
        ("compiling graphs", Phrase("FSR 4 für deinen Mac bauen", "Building FSR 4 for your Mac", "Construction de FSR 4 pour votre Mac")),
        ("runs on this GPU", Phrase("Auf deiner GPU prüfen", "Testing on your GPU", "Test sur votre GPU")),
        ("building the bridge", Phrase("Verbindung zu Metal bauen", "Building the Metal bridge", "Construction du pont Metal")),
    ]

    func start(_ settings: LauncherSettings) {
        guard !running else { return }
        problem = ""
        step = Phrase("Startet", "Starting", "Démarrage")
        do {
            process = try runScript(repoRoot.appendingPathComponent("tools/macos/fsr4/install.sh"), shell: "/bin/sh", log: Self.log,
                                    extra: Self.xcode.map { ["DEVELOPER_DIR": $0.path + "/Contents/Developer"] } ?? [:]) { [weak self] ok in
                Task { @MainActor in self?.finish(ok, settings) }
            }
        } catch { problem = error.localizedDescription; return }
        running = true
        poll = Timer.scheduledTimer(withTimeInterval: 0.5, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.read() }
        }
    }

    func stop() {
        guard let p = process, p.isRunning else { return }
        kill(-p.processIdentifier, SIGTERM)
    }

    private func read() {
        guard running else { return }
        let last = logLines(Self.log).reversed().lazy.compactMap { line in
            line.hasPrefix("fsr4:") ? Self.steps.first { line.contains($0.mark) }?.name : nil
        }.first
        if let last { step = last }
    }

    private func finish(_ ok: Bool, _ settings: LauncherSettings) {
        poll?.invalidate()
        poll = nil
        process = nil
        running = false
        if ok && settings.hasFSR4 {
            settings.upscaler = "1"
        } else {
            let lines = logLines(Self.log)
            problem = lines.last { $0.hasPrefix("fsr4:") || $0.contains("error:") } ?? lines.last ?? Self.log.path
        }
        NSApp?.requestUserAttention(.informationalRequest)
    }
}

/// In the upscaler's list while FSR 4 is not there yet.
struct FSR4Row: View {
    @ObservedObject var installer: FSR4Installer
    let settings: LauncherSettings
    /// Something else is at work in Silica's folder, or the game runs.
    let blocked: Bool
    var hasXcode = FSR4Installer.xcode != nil

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .firstTextBaseline) {
                Text("FSR 4").font(Theme.poster(20)).foregroundStyle(Theme.lilac)
                Spacer(minLength: 12)
                if installer.running {
                    ProgressView().controlSize(.small)
                } else if hasXcode {
                    LinkButton(title: installer.problem.isEmpty ? tr("Installieren", "Install", "Installer") : tr("Noch einmal", "Try again", "Réessayer")) { installer.start(settings) }
                        .disabled(blocked).opacity(blocked ? 0.5 : 1)
                } else {
                    LinkButton(title: tr("Xcode laden", "Get Xcode", "Obtenir Xcode")) { NSWorkspace.shared.open(URL(string: "macappstore://apps.apple.com/app/id497799835")!) }
                }
            }
            Text(detail).font(.system(size: 13)).foregroundStyle(installer.problem.isEmpty || installer.running ? Theme.lilac : Theme.sun)
                .fixedSize(horizontal: false, vertical: true)
            if !installer.running && !installer.problem.isEmpty {
                LinkButton(title: tr("Protokoll öffnen", "Open log", "Ouvrir le journal")) { NSWorkspace.shared.open(FSR4Installer.log) }
            }
        }
        .padding(.leading, 37).padding(.trailing, 12).padding(.vertical, 8)
    }

    private var detail: String {
        if installer.running { return installer.step.text + " …" }
        if !installer.problem.isEmpty { return installer.problem }
        let what = tr("Schärferes Bild, lohnt sich vor allem auf dem M5. Auf M1 bis M4 ist MetalFX schneller.",
                      "Sharper picture, mainly worth it on an M5. On M1 to M4 MetalFX is faster.",
                      "Image plus nette, surtout intéressant sur M5. Sur M1 à M4, MetalFX est plus rapide.")
        return hasXcode ? what : what + " " + tr("Braucht Xcode: kostenlos im App Store laden und einmal öffnen.",
                                                 "Needs Xcode: get it free from the App Store and open it once.",
                                                 "Nécessite Xcode : gratuit sur l’App Store, à ouvrir une fois.")
    }
}
