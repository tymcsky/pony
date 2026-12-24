Pony is a coding agent for the terminal, the desktop and your phone. It reads and changes the files of a project, runs commands, and asks before it does anything that is not harmless. It works with Claude, with other services, and with models on your own computer.

## Downloads

| For | File |
|---|---|
| **Windows**, the desktop app and the terminal | `Pony-VERSION-windows-x64-setup.exe` |
| Windows, only the terminal | `pony-VERSION-windows-x64.zip` |
| **Linux**, the terminal | `pony-VERSION-linux-x64.tar.gz`, for Ubuntu 22.04, Debian 12 or later |
| **Mac** with an Apple chip, the terminal | `pony-VERSION-macos-arm64.tar.gz` |
| **Android** 8 or later, 64-bit ARM | `Pony-VERSION-android.apk`, which connects to Pony on your computer |

- The files are not signed, except for the Android app. **Windows** warns about them: choose "More info" and "Run anyway".
- On a **Mac**, allow the unpacked program once with `xattr -d com.apple.quarantine pony`.
- On **Linux**, also install `bubblewrap`, which Pony needs for its sandbox.

## Start

You need a model: either an [Anthropic API key](https://platform.claude.com/settings/keys), which you save with `pony auth login`, or a [local model](https://github.com/tymcsky/pony#local-models). Then run `pony` in a project folder, or open the desktop app. The [README](https://github.com/tymcsky/pony#readme) explains the rest. For the phone, choose Phone in the settings of the desktop app, or run `pony phone on`, and scan the code.

## What was tested

The automatic tests pass on Windows, Linux and macOS. On Windows, they also install the desktop app and do a whole task in it. There is no desktop app for Linux or macOS yet.

## License

You may download and use Pony. It has no open-source license, so all other rights stay with its author. `THIRD-PARTY.txt` has the licenses of the software that it contains.
