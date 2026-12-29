// swift-tools-version:6.0
// Opens the launcher as a project in Xcode (File > Open > this folder): build, run (Cmd+R) and SwiftUI previews.
// build.sh still makes the "Silica Launcher.app" on the Desktop from the same source.
import PackageDescription

let package = Package(
    name: "SilicaLauncher",
    platforms: [.macOS(.v15)],
    targets: [
        .executableTarget(
            name: "SilicaLauncher",
            path: ".",
            exclude: ["build.sh", "Artwork.swift"],
            sources: ["GameLauncher.swift", "Setup.swift", "Update.swift", "FSR4.swift", "Microphone.swift"]
        )
    ],
    swiftLanguageModes: [.v5]
)
