# Optional speech engine licenses

The wrapper's own source is available under the [MIT license](../LICENSE).
Standard release artifacts omit the native eSpeak feature. Builds that enable
it link GPL-covered code and are intended for GPL-compatible distribution.

| Component | Source and license | How the wrapper uses it |
| --- | --- | --- |
| Native eSpeak NG | [espeak-ng-rs](https://github.com/eugenehp/espeak-ng-rs#licence), GPL-3.0-or-later | Linked only when the `espeak-ng` Cargo feature is enabled. See the [GPL text](../scripts/licences/GPL-3.0-or-later.txt). |
| eSpeak NG voice data | [eSpeak NG upstream](https://github.com/espeak-ng/espeak-ng#license-information) | Installed separately. Keep the license and notices supplied by the data package. |
| Google Translate language snapshot | [gtts_rs 0.1.0](https://crates.io/crates/gtts_rs/0.1.0), MIT, with additional IDs from the [TTS-Dataset catalog](https://github.com/willwade/TTS-Dataset/blob/main/data/raw/googletrans-voices.json) | The wrapper uses language IDs and names. Its build has no dependency on the crate or its playback stack. |
| Google Translate consumer endpoint | [Google terms](https://policies.google.com/terms) and [service crawler rules](https://translate.google.com/robots.txt) | Experimental opt-in HTTP integration. The crawler rules disallow the `/translate` prefix. Resolve permission before deploying automation against this endpoint. |

The Google Translate transport tests use
[`tone.mp3`](../tests/fixtures/tone.mp3), a generated 440 Hz sine wave.


When distributing a build with `espeak-ng` enabled, distribute the combined
work under GPL-3.0-or-later, keep applicable notices, provide the GPL text,
and make the corresponding source available under GPL terms. An application
distributed as a combined work with that build must also meet those terms.
This includes applications linked through the wrapper's C ABI. Package the
native variant separately from the standard MIT wrapper artifacts.
`cargo build --all-features` enables native eSpeak on desktop targets. Use
explicit features when building standard artifacts.

Generate third-party notices for the native variant with
`python3 scripts/generate-third-party-notices.py --include-gpl-espeak`.
