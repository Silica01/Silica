# Without Wine (the default on macOS 27)

Silica starts the title itself. It is a native ARM64 program: it maps the title's image, answers the Windows and console functions the title calls with its own code, and draws through its own Metal backend. Only the title's x86-64 code is translated, by Apple's `CrossArchitecture.framework`. No Wine is built or started, and Rosetta is not needed.

In our test drives (M5, 16 GB, 1080p) it was about as fast as through Wine.

## What it needs

| What | Where it comes from |
|---|---|
| macOS 27, an M1 or newer | |
| Apple's command line tools, Homebrew | the setup page of the launcher has a button for each |
| Game Porting Toolkit 4.0 beta 4 or newer | [developer.apple.com](https://developer.apple.com/download/all/?q=game%20porting%20toolkit), free Apple account. Leave the `.dmg` unopened in `~/Downloads`. Tested with beta 4 |
| A signed loader (4 MB) | the setup downloads it by itself, see below |
| About 12 GB of free space | about 2 GB for the build, the rest for the translated shaders |

## Setup and start

With the launcher: open it and press **Set up**. By hand, from the top of the repository:

```bash
tools/macos/setup-native.sh
SILICA_GAME_EXE="/path/to/<title executable>.exe" tools/macos/start-game.zsh
```

The setup can be run again at any time; what is done is skipped. The first start translates the title's shaders and builds their pipelines before the game opens, about 6 minutes on an M5. After an update of Silica that changes the translation it does so once more.

## Saves and settings

They are in `~/Library/Application Support/Silica/data`, with Wine and without. The first start copies the newest ones of a Wine setup in the same checkout there; the old ones stay where they are. Nothing is copied back later, so saves made from then on are only in the new folder. `SILICA_DATA_DIR` names another folder.

## Back to Wine

Turn **Without Wine** off on the launcher's Advanced page, or put `SILICA_RUNTIME=wine` in front of the start script. That way has its own setup ([macos-arm64.md](macos-arm64.md)), which builds Wine, about 20 minutes.

## The loader

macOS lets a program run x86-64 code beside its own only if it carries an entitlement that Apple gives to paid developer accounts. Silica has none of its own. `tools/macos/fetch-arm64-loader.sh` therefore downloads the signed and notarized loader of a public MetalSharp Wine release, checks it against fixed checksums and its signature, and leaves it unchanged. It opens Silica's library where it would open Wine's. MetalSharp has no part in Silica: please do not take questions about Silica to them.

If you have a loader with that entitlement yourself, name it with `WINE_SIGNED_LOADER=/path/to/wine.app` or put it at `~/.config/silica-macos/wine.app` before the setup.

## When something is wrong

| What you see | What to do |
|---|---|
| The setup says the Game Porting Toolkit is missing | The `.dmg` has to be in `~/Downloads` under its own name (`Game_Porting_Toolkit…dmg`), 4.0 beta 4 or newer. `GPTK_DMG=<path>` names another place |
| The setup notes that the framework is another one than the tested | A newer toolkit may work. If the game does not start, put beta 4 into `~/Downloads`, delete `target/native-parts` and run the setup again |
| "no signed loader or no CrossArchitecture.framework" at the start | Run the setup again |
| The game does not start after an update of macOS | Turn **Without Wine** off, and [tell us](https://github.com/Silica01/Silica/issues/new/choose) with the log |
| Activity Monitor shows the game as "wine" | That is the loader's own file name. Wine is not running |

`SILICA_NOWINE_CHECK=1 tools/macos/nowine.sh "/path/to/<title executable>.exe"` loads the title and checks every function it needs without starting it; "ready" at the end is a pass.
