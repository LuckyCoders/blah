# Blah

![Blah: hold the key, speak while the bars move with your voice, then release to insert the transcript into your app.](Artwork/readme/banner.png)

A small local dictation app for macOS, Windows, and Android, inspired by [Hex](https://github.com/kitlangton/Hex). Hold a key (or tap the mic on Android), speak, and Blah inserts the transcript into your app. Transcription runs on your device.

Blah is written in Rust. [Rune](https://github.com/anomalyco/rune) draws the interface and [tinyasr](https://github.com/dkaraush/tinyasr) runs the speech models, the same ones Telegram uses for on-device transcription.

> [!WARNING]
> AI coding agents wrote this application. Use it at your own risk.

## Download

Get the latest build for macOS, Windows, or Android from [Releases](https://github.com/kopenkinda/blah/releases).

None of the builds are signed by Apple, Microsoft, or Google Play. On a Mac, open Blah once, then choose Open Anyway under Privacy & Security in System Settings. On Windows, choose More info and then Run anyway. On Android (Android 12 or later, arm64), allow installing from your browser or file manager once, then open Blah to grant microphone access, enable the keyboard, and download a model.

## Use

- Hold your dictation key to record. Release to transcribe and paste.
- Double-tap to record hands-free. Tap again to finish. Escape cancels.
- Turn on Live input in General to have the words typed into your app as you speak. Blah corrects them in place as it hears more, and Escape takes them back. If you click, press another key, or switch apps while you speak, Blah leaves the words where they are and puts the whole transcript on the clipboard.
- Click the menu bar icon to paste the last transcription, open Settings, or quit.
- Choose how Blah shows it is listening in General. Bars is a small dark pill whose bars jump with your voice, breathe while Blah works, and turn red-orange for a problem. Notch grows the MacBook notch downward, in black, with one word for the current state and colors for it: violet while listening, blue while transcribing, green when pasting, and red-orange for a problem.
- In General, click your dictation key and press a replacement. Letters, numbers, standalone modifiers, and combinations such as Ctrl+F9 work too.
- Arrange microphones by priority. Blah uses the first available one, remembers disconnected microphones, and adds new ones at the bottom.
- Add word or phrase corrections in Replacements, with Match case and Whole words options for each rule. Rules run from top to bottom on every transcript.
- Browse, search, and copy previous dictations in Transcript History.

Enable Microphone, Input Monitoring, and Accessibility when prompted. Settings opens by itself until those are allowed and a model is downloaded. After that Blah starts quietly in the menu bar.

The default key is Globe / Fn. Set "Press Globe key to" to "Do Nothing" in macOS Keyboard settings. A plain key such as P is reserved for dictation when pressed alone, and combinations such as Command-P still work. Escape cancels key selection, and Caps Lock cannot be used for hold-to-dictate.

If Blah cannot paste, the transcript stays on the clipboard.

### On Windows

Blah works the same way, with these differences:

- The default key is Right Ctrl. The Windows and Alt keys cannot be the dictation key, because Windows acts on them when they are pressed alone.
- There is nothing to allow. Blah lives in the notification area, next to the clock.
- Blah cannot paste into a window that runs as administrator. The transcript stays on the clipboard.
- With Live input on, the dictation key is Blah's alone, even if it is Ctrl or Shift. Otherwise the typed words would count as shortcuts.
- The Notch style hangs from the top center of the display. Bars and Drop are drawn without the glass material behind them.
- The recording sounds are Windows' own: Speech On, Speech Off, Speech Sleep, and Ding. Enable the key-sounds checkbox in Keyboard to hear the start and stop cues; choose the sounds and volume in Recording sounds.
- Settings, history, and models are in `%APPDATA%\Blah`.

## Models

In Settings → Models, download a model and choose Use. Each model is a pack of about 35 MB for a few related languages, so you pick the pack that has yours.

| Model | Languages |
| --- | --- |
| English, Russian, Ukrainian | English, Russian, Ukrainian |
| Spanish, Italian, Portuguese | English, Spanish, Italian, Portuguese |
| French, German | French, German |
| Turkish, Azerbaijani | Turkish, Azerbaijani |
| Indonesian, Malay | Indonesian, Malay |
| Hindi, Marathi, Urdu | Hindi, Marathi, Urdu |
| Arabic | Arabic, with eleven regional variants |
| Persian | English, Persian |
| Uzbek | English, Uzbek in Latin or Cyrillic |
| Chinese | Simplified or Traditional |
| Khmer | English, Khmer |

In General, check the languages you speak. With one checked, Blah always writes that language. With several, the model picks for each sentence, which costs that many times the work and can confuse close languages such as Russian and Ukrainian. Check only what you use.

The models write punctuation and capitals themselves, so there is no separate formatting step. Blah transcribes while you speak. Releasing the key only has to finish the last sentence, so a long dictation pastes about as fast as a short one.

The packs are Zipformer2 transducers of about 60 million parameters with 4-bit weights, trained by the tinyasr author. Blah downloads them from the [tinyasr repository](https://github.com/dkaraush/tinyasr#models), where each pack's accuracy is listed, and stores them in `~/Library/Application Support/Blah/Models`. Silero VAD, which tells speech from silence, downloads with the first pack.

## History

Blah keeps the latest 2,000 transcripts. New entries replace the oldest when the limit is reached. Audio is not saved.

History is stored as JSONL at:

```text
~/Library/Application Support/Blah/history.jsonl
```

Use the file menu in Transcript History to open it or reveal it in Finder. You can edit entries or delete whole lines with a text editor. Save edits before dictating again.

Settings are in `preferences.json` in the same folder.

## Build and sign

The Mac build requires an Apple silicon Mac, macOS 27, Xcode 27 for the app icon, Rust 1.100 or later, Python 3, and OpenSSL. From the cloned repository:

```sh
./scripts/run.sh
```

This builds, signs, installs into `/Applications/Blah.app`, and launches it. Use `./scripts/build.sh` to build and sign into `.build/Blah.app` without installing. The first build compiles Rune and takes several minutes.

Signing is automatic. The first build creates your own self-signed development certificate in a private keychain under `~/Library/Application Support/Blah/Signing`. Later builds reuse it so privacy permissions survive updates. Keep that directory private and intact. No paid Apple Developer account or notarization is needed for this local build. The scripts do not change system certificate trust or your default keychain.

For development, `cargo run` starts the app from the terminal, where macOS applies the terminal's privacy permissions. `cargo test` runs the tests. Debug builds can render the settings window without a display:

```sh
cargo run -- --list-scenes
cargo run -- --snap settings.png --scene models
```

Set `RUNE_DIRS_ROOT` to a scratch folder to keep such runs away from your real settings and history.

### Windows

Requires 64-bit Windows 10 or later and Rust 1.100 or later with the Visual Studio C++ build tools that rustup asks for.

```sh
cargo build --release
```

The app is the single file `target\release\blah.exe`. Put it anywhere and open it. It is not signed, so Windows may ask before opening a copy that was downloaded.

A Mac cannot build the Windows app, so GitHub builds macOS, Windows, and Android on every pull request and push to `main`, and publishes a GitHub Release automatically whenever the version in `Cargo.toml` increases.

### Android

Requires Android SDK (API 37), NDK `30.0.16248370`, Java 21 or later, and Rust with the `aarch64-linux-android` target.

```sh
cd android && ./gradlew assembleRelease
```

The APK is at `android/build/outputs/apk/release/Blah-release.apk`. Set `BLAH_KEYSTORE`, `BLAH_KEYSTORE_PASSWORD`, `BLAH_KEY_ALIAS`, and `BLAH_KEY_PASSWORD` to sign with a release keystore; otherwise it signs with the debug keystore.

## License

Blah's own code is [MIT](LICENSE). tinyasr and its models are GPL-3.0-or-later, so a built copy of Blah that you pass on to someone else falls under the GPL as a whole. See [third-party notices](THIRD_PARTY_NOTICES.md).
