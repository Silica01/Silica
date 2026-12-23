// The launcher's update button: whether the repository this app was built from has something newer, and bringing it here.
// The game's own program and the Metal bridge are built again by the next start, which sees that their sources are newer.

import AppKit
import SwiftUI

@MainActor
final class Updater: ObservableObject {
    enum State: Equatable { case idle, checking, current, available, updating, offline, failed }

    @Published var state = State.idle
    /// What is new, one line per commit.
    @Published var news: [String] = []
    /// Why an update did not work.
    @Published var problem = ""

    /// The commit this app was built from (build.sh); without it, or without a place to update from, there are no updates.
    private let built: String
    private let app: URL
    private(set) var possible = false
    private var lastCheck = Date.distantPast

    static let log = repoRoot.appendingPathComponent("target/update.log")

    init(built: String? = nil, app: URL = Bundle.main.bundleURL) {
        self.built = built ?? Bundle.main.object(forInfoDictionaryKey: "SilicaCommit") as? String ?? ""
        self.app = app
        let config = (try? String(contentsOf: repoRoot.appendingPathComponent(".git/config"), encoding: .utf8)) ?? ""
        possible = !self.built.isEmpty && config.contains("[remote \"origin\"]")
    }

    /// Looks for something newer. By itself (`asked` false) at most every half hour.
    func check(asked: Bool = false) async {
        guard possible, state != .checking, state != .updating else { return }
        guard asked || Date().timeIntervalSince(lastCheck) > 1800 else { return }
        lastCheck = Date()
        let before = state
        state = .checking
        guard await git("fetch", "--quiet", "origin", "main").ok else {
            state = before == .available ? .available : asked ? .offline : .idle
            return
        }
        // Compared with the app's own commit, not the folder's: an update that stopped halfway is still offered.
        if await git("merge-base", "--is-ancestor", "FETCH_HEAD", built).ok {
            news = []
            state = .current
        } else {
            news = await git("log", "--no-merges", "--format=%s", "-8", "\(built)..FETCH_HEAD").text.split(separator: "\n").map(String.init)
            state = .available
        }
    }

    /// Gets the new version, builds the launcher again in its place and opens it.
    func update(reopen: Bool = true) async {
        guard possible, state == .available || state == .failed else { return }
        state = .updating
        let pulled = await git("pull", "--quiet", "--ff-only", "origin", "main")
        guard pulled.ok else { return fail(pulled.text) }
        let made = await Self.run("/bin/bash", [repoRoot.appendingPathComponent("tools/macos/game-launcher/build.sh").path,
                                                app.deletingLastPathComponent().path])
        try? made.text.write(to: Self.log, atomically: true, encoding: .utf8)
        guard made.ok else { return fail(made.text) }
        state = .current
        if reopen { restart() }
    }

    private func fail(_ text: String) {
        let lines = text.split(separator: "\n").map(String.init)
        problem = lines.first { $0.contains("error:") || $0.contains("fatal:") } ?? lines.last ?? ""
        state = .failed
    }

    private func restart() {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/bin/sh")
        p.arguments = ["-c", "while kill -0 \"$1\" 2>/dev/null; do sleep 0.2; done; exec open \"$2\"", "sh",
                       String(ProcessInfo.processInfo.processIdentifier),
                       app.deletingLastPathComponent().appendingPathComponent("Silica Launcher.app").path]
        guard (try? p.run()) != nil else { return }
        NSApp.terminate(nil)
    }

    private func git(_ arguments: String...) async -> (ok: Bool, text: String) {
        await Self.run("/usr/bin/git", ["-C", repoRoot.path] + arguments)
    }

    private nonisolated static func run(_ tool: String, _ arguments: [String]) async -> (ok: Bool, text: String) {
        await withCheckedContinuation { done in
            DispatchQueue.global(qos: .userInitiated).async {
                let p = Process(), pipe = Pipe()
                p.executableURL = URL(fileURLWithPath: tool)
                p.arguments = arguments
                p.environment = ProcessInfo.processInfo.environment.merging(["GIT_TERMINAL_PROMPT": "0", "LC_ALL": "C"]) { $1 }
                p.standardInput = FileHandle.nullDevice
                p.standardOutput = pipe
                p.standardError = pipe
                do { try p.run() } catch { return done.resume(returning: (false, error.localizedDescription)) }
                let data = pipe.fileHandleForReading.readDataToEndOfFile()
                p.waitUntilExit()
                done.resume(returning: (p.terminationStatus == 0, String(decoding: data, as: UTF8.self)))
            }
        }
    }
}

/// Over the picture, only when there is something to get.
struct UpdateButton: View {
    @ObservedObject var updater: Updater
    let blocked: Bool

    var body: some View {
        if updater.state == .available || updater.state == .updating || updater.state == .failed {
            Button { Task { await updater.update() } } label: {
                HStack(spacing: 8) {
                    if updater.state == .updating { ProgressView().controlSize(.small).tint(Theme.ink) } else { Image(systemName: "arrow.down.circle.fill") }
                    Text(title)
                }
                .font(.system(size: 13, weight: .bold)).foregroundStyle(Theme.ink)
                .padding(.horizontal, 14).frame(height: 32)
                .background(Theme.sun, in: RoundedRectangle(cornerRadius: 6)).contentShape(Rectangle())
            }
            .buttonStyle(.plain).disabled(blocked || updater.state == .updating).opacity(blocked ? 0.6 : 1)
            .help(hint)
        }
    }

    private var title: String {
        switch updater.state {
        case .updating: tr("Wird aktualisiert …", "Updating …", "Mise à jour…")
        case .failed: tr("Update hat nicht geklappt, noch einmal", "Update failed, try again", "Échec de la mise à jour, réessayer")
        default: tr("Update laden", "Update", "Mettre à jour")
        }
    }

    private var hint: String {
        if blocked { return tr("Beende zuerst das Spiel.", "Quit the game first.", "Quittez d’abord le jeu.") }
        return updater.state == .failed ? updater.problem : updater.news.map { "• " + $0 }.joined(separator: "\n")
    }
}

/// On the Advanced page: looks now and says what came of it, or gets what is there.
struct UpdateLink: View {
    @ObservedObject var updater: Updater
    let blocked: Bool

    var body: some View {
        if updater.possible {
            LinkButton(title: title) {
                Task {
                    if updater.state == .available { if !blocked { await updater.update() } } else { await updater.check(asked: true) }
                }
            }
        }
    }

    private var title: String {
        switch updater.state {
        case .checking: tr("Sucht …", "Checking …", "Recherche…")
        case .current: tr("Silica ist aktuell", "Silica is up to date", "Silica est à jour")
        case .available, .failed: tr("Update verfügbar", "Update available", "Mise à jour disponible")
        case .updating: tr("Wird aktualisiert …", "Updating …", "Mise à jour…")
        case .offline: tr("Keine Verbindung", "No connection", "Pas de connexion")
        case .idle: tr("Nach Update suchen", "Check for updates", "Rechercher une mise à jour")
        }
    }
}
