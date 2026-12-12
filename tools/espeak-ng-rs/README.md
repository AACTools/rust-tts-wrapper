# eSpeak NG Rust CLI word events

`word-events.patch` applies to the published [espeak-ng 0.3.0 source
archive](https://static.crates.io/crates/espeak-ng/espeak-ng-0.3.0.crate)
from [eugenehp/espeak-ng-rs](https://github.com/eugenehp/espeak-ng-rs).
The upstream source and this patch are available under GPL-3.0-or-later.
See [COPYING](COPYING).

From this checkout, build the standalone patched executable:

~~~sh
patch_file="$PWD/tools/espeak-ng-rs/word-events.patch"
build_dir=$(mktemp -d)
curl -fsSL https://static.crates.io/crates/espeak-ng/espeak-ng-0.3.0.crate -o "$build_dir/espeak-ng.crate"
printf '%s  %s\n' 77cfecfb115abbc618f27c9b7f6d520d65e6a99f1f8d42e0f45f2b651fd32f01 "$build_dir/espeak-ng.crate" | sha256sum -c -
tar -xzf "$build_dir/espeak-ng.crate" -C "$build_dir"
patch -d "$build_dir/espeak-ng-0.3.0" -p1 < "$patch_file"
cargo install --locked --no-default-features --bin espeak-ng-rs \
  --path "$build_dir/espeak-ng-0.3.0" --root "$build_dir/install"
"$build_dir/install/bin/espeak-ng-rs" --help
~~~

Set `executablePath` to the resulting binary. Install voice data separately
and set `dataPath` if the CLI cannot discover it. When the wrapper detects
`--word-events` in CLI help, it can request native plain-text word onsets.
Standard output remains WAV, and stderr carries tab-separated records:

~~~text
espeak-word-v1<TAB>audio milliseconds<TAB>source UTF-8 byte offset
~~~

The wrapper checks the offsets against the input and audio times against the
WAV. The next onset supplies a display end time. SSML, word expansions, and
ambiguous offsets fall back to estimates. The CLI buffers the utterance before
writing output.

The Rust wrapper communicates with this binary over pipes. Its Cargo build
and release binaries contain neither the executable nor eSpeak voice data.
