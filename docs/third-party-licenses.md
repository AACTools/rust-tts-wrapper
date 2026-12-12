# Optional speech engine licenses

The wrapper is distributed under the [MIT license](../LICENSE). The optional
engines have separate upstream code or service terms.

| Component | Source and license | How the wrapper uses it |
| --- | --- | --- |
| eSpeak NG Rust CLI | [espeak-ng-rs](https://github.com/eugenehp/espeak-ng-rs#licence), GPL-3.0-or-later | Runs as a separately installed subprocess. The [word-event patch and GPL text](../tools/espeak-ng-rs/) are available in this repository. |
| eSpeak NG voice data | [eSpeak NG upstream](https://github.com/espeak-ng/espeak-ng#license-information) | Read by the external CLI. Keep the license and notices supplied by the data package. |
| Google Translate language snapshot | [gtts_rs 0.1.0](https://crates.io/crates/gtts_rs/0.1.0), MIT, with additional IDs from the [TTS-Dataset catalog](https://github.com/willwade/TTS-Dataset/blob/main/data/raw/googletrans-voices.json) | The wrapper uses language IDs and names. Its build has no dependency on the crate or its playback stack. |
| Google Translate consumer endpoint | [Google terms](https://policies.google.com/terms) and [service crawler rules](https://translate.google.com/robots.txt) | Experimental opt-in HTTP integration. The crawler rules disallow the `/translate` prefix. Resolve permission before deploying automation against this endpoint. |

The Google Translate transport tests use
[`tone.mp3`](../tests/fixtures/tone.mp3), a generated 440 Hz sine wave.
