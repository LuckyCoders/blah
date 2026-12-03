# Third-party notices

Blah's dictation gestures follow DK's Hex fork. Hex's MIT notice is included in LICENSE.

- Hex: https://github.com/kitlangton/Hex, copyright Christopher Langton, MIT.
- tinyasr, the speech recognition engine: https://github.com/dkaraush/tinyasr,
  copyright Dmytro Karaush, GPL-3.0-or-later. Blah links it, so a distributed build of
  Blah is covered by the GPL as a whole, and its source must be offered with it.
- Rune and rune-kit, the interface framework and components:
  https://github.com/anomalyco/rune, copyright Anomaly, MIT. Rune bundles the Inter
  typeface (SIL Open Font License 1.1) and lists its own dependencies in its
  THIRD_PARTY_NOTICES.md.
- Rust crates used directly: flate2, libc, objc2, objc2-app-kit, objc2-foundation,
  regex, serde, serde_json (each MIT or Apache-2.0), and ureq (MIT or Apache-2.0).
  `cargo tree` lists the full set, with licenses in each crate.

Model files are downloaded by the app and are not included in it:

- The Zipformer2 speech packs from https://github.com/dkaraush/tinyasr/tree/main/models,
  GPL-3.0-or-later. They were trained mainly on YODAS v3 (ESPnet, CC BY 3.0). The Uzbek
  pack was made with kotib.ai.
- Silero VAD: https://github.com/snakers4/silero-vad, MIT.

## VoiceOrbs Particles Orb license

The particle indicator adapts the sphere geometry and motion from
https://github.com/amunozdev/voiceorbs.

MIT License

Copyright (c) 2026 Alexis Munoz

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
