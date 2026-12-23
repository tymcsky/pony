# Pony's Android app

The interface in [`apps/ui`](../ui) in a WebView, with [`crates/pony-phone`](../../crates/pony-phone)
as a native library for the connection. Kotlin has only what needs Android: the window, scanning the
code, notifications, and staying awake while an agent works. It needs Android 8 or later on a 64-bit
ARM phone.

You need Rust, Node 22, a JDK of version 17 or later, and the Android SDK with an NDK:

```
sdkmanager "platforms;android-36" "build-tools;36.0.0" "ndk;28.2.13676358"
export ANDROID_HOME=path/to/the/sdk
node build.mjs                   # prints where the APK is
adb install -r app/build/outputs/apk/release/app-release.apk
```

Android only installs an update that has the same signature as the app before it. Without a key of your
own, the build uses the debug key of this computer. Make one and keep it safe, outside the repository:

```
keytool -genkeypair -keystore pony.jks -alias pony -keyalg RSA -keysize 4096 -validity 10000
export PONY_KEYSTORE=path/to/pony.jks PONY_KEYSTORE_PASSWORD=...
```

`--emulator` adds the library for an emulator on a PC, and `--debug` makes an app whose WebView can be
opened in Chrome under `chrome://inspect`.

## Without a phone

`npm run dev` in `apps/ui`, then `cargo run -p pony-phone --example bridge -- /tmp/phone` shows the
phone's interface in a browser. It pairs with a real computer. A whole task runs this way in
[`apps/desktop/e2e/phone.mjs`](../desktop/e2e/phone.mjs).
