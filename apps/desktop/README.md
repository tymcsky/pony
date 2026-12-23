# Pony's desktop app

A window around the interface in [`apps/ui`](../ui), made with [Tauri](https://tauri.app). It has no
agent logic: sessions live in Pony's background process, and `crates/pony-app` answers what the
interface asks. The app is its own Cargo workspace, so that the rest of Pony builds without the
libraries that a window needs.

You need Rust and Node 22. On Linux, also install Tauri's
[system packages](https://tauri.app/start/prerequisites/#linux).

```
cargo build -p pony-cli                          # in the root of the repository
npm install --prefix apps/ui
cd apps/desktop
../ui/node_modules/.bin/tauri dev                # finds `pony` in the PATH
```

To make an installer, put `pony` where the bundler looks for it:

```
cargo build --release -p pony-cli                # in the root of the repository
mkdir -p apps/desktop/binaries
cp target/release/pony.exe apps/desktop/binaries/pony-x86_64-pc-windows-msvc.exe
cd apps/desktop
node ../ui/scripts/version.mjs --tauri version.json
../ui/node_modules/.bin/tauri build --config tauri.release.json --config version.json --bundles nsis
```

The version is the number of commits so far, such as 0.1.312. The settings show it with the last commit.

`e2e` does a whole task in the installed app, with a stand-in for the model:

```
npm install --prefix e2e
node e2e/run.mjs path/to/pony-desktop.exe
```

In an elevated terminal it cannot reach the window, unless a policy allows it as in
[`app.yml`](../../.github/workflows/app.yml).
