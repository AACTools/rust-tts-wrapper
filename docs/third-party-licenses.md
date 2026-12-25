# Optional speech engine licenses

The wrapper's own source is available under the [MIT license](../LICENSE).
Standard release artifacts omit the native eSpeak feature. Builds that enable
it link the `espeak-ng` 0.4.0 library, which is MIT OR Apache-2.0; the
eSpeak NG voice data remains GPL-3.0-or-later and is loaded separately.

| Component | Source and license | How the wrapper uses it |
| --- | --- | --- |
| Native eSpeak NG | [espeak-ng-rs](https://github.com/eugenehp/espeak-ng-rs#licence) 0.4.0, MIT OR Apache-2.0 | Linked only when the `espeak-ng` Cargo feature is enabled; the wrapper does not embed bundled data. |
| eSpeak NG voice data | [eSpeak NG upstream](https://github.com/espeak-ng/espeak-ng#license-information), GPL-3.0-or-later | Installed separately and loaded via `dataPath`. Keep the license and notices supplied by the data package; see the [GPL text](../scripts/licences/GPL-3.0-or-later.txt). |
| Google Translate language snapshot | [gtts_rs 0.1.0](https://crates.io/crates/gtts_rs/0.1.0), MIT, with additional IDs from the [TTS-Dataset catalog](https://github.com/willwade/TTS-Dataset/blob/main/data/raw/googletrans-voices.json) | The wrapper uses language IDs and names. Its build has no dependency on the crate or its playback stack. |
| Google Translate consumer endpoint | [Google terms](https://policies.google.com/terms) and [service crawler rules](https://translate.google.com/robots.txt) | Experimental opt-in HTTP integration. The crawler rules disallow the `/translate` prefix. Resolve permission before deploying automation against this endpoint. |

The Google Translate transport tests use
[`tone.mp3`](../tests/fixtures/tone.mp3), a generated 440 Hz sine wave.


When distributing a build with `espeak-ng` enabled, the linked library is
MIT OR Apache-2.0. If you also distribute eSpeak NG voice data with it,
meet the GPL-3.0-or-later terms for the data: keep applicable notices,
provide the GPL text, and make the corresponding data source available
under GPL terms. Package the native variant separately from the standard
MIT wrapper artifacts.
`cargo build --all-features` enables native eSpeak on desktop targets. Use
explicit features when building standard artifacts.

Generate third-party notices for the native variant with
`python3 scripts/generate-third-party-notices.py --include-gpl-espeak`.
