<!-- release: 2.3.0 -->
## Android voice keyboard

Blah now runs on Android (Android 12 or later, arm64) as a native voice keyboard powered by the same on-device Rust engine and model catalog as the desktop app.

- Tap the mic to start and tap again to finish, or hold and release. Words stream into the text field as you speak and settle when you stop.
- Download, switch, and delete language packs inside the Blah app, with per-language checkboxes.
- Pick from three keyboard appearances in Settings: Android (Material You), One UI, and Liquid Glass. Liquid Glass uses AGSL optical glass shaders ported from the desktop Bars indicator over live window blur.
- Properly clears system navigation and keyboard-switcher bars under both gesture and three-button navigation.

## Recording indicator fixes and animations

- Added indicator appear and disappear animations (`None`, `Fade`, `Zoom`) under General → Recording indicator, respecting Reduce Motion.
- Fixed active display detection and kept the macOS indicator panel on the active Space under Stage Manager and full-screen transitions.

## Downloads

- **macOS**, Apple silicon: `Blah-macos-arm64.zip`. Unzip and move Blah to Applications.
- **Windows**, 64-bit, Windows 10 or later: `Blah-windows-x64.zip`. Unzip and open `Blah.exe`.
- **Android**, Android 12 or later, arm64: `Blah-android-arm64.apk`. Install the APK, open Blah to allow microphone access, turn on the Blah keyboard in system settings, and download a model.

None of the builds are signed by Apple, Microsoft, or Google Play. On a Mac, open Blah once, then choose Open Anyway under Privacy & Security in System Settings. On Windows, choose More info and then Run anyway. On Android, allow installs from your browser or file manager once.

Blah's own code is MIT. tinyasr and its models are GPL-3.0-or-later, so these builds fall under the GPL as a whole. The source is this repository at the `v2.3.0` tag.
