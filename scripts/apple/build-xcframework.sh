#!/usr/bin/env bash
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"
export MACOSX_DEPLOYMENT_TARGET=13.0
export IPHONEOS_DEPLOYMENT_TARGET=16.0
export CARGO_TARGET_DIR="$root/target"

targets=(
    aarch64-apple-darwin
    x86_64-apple-darwin
    aarch64-apple-ios
    aarch64-apple-ios-sim
    x86_64-apple-ios
)

rustup target add "${targets[@]}"
# --locked (GH #143): the XCFramework builds from the committed lock.
# #238: eSpeak NG (already listed) and Phonon (new) reach the iOS slices
# through scripts/build-ios-sherpa.sh below; the macOS slices build them
# here. See .cargo/config.toml for the device-target fullfp16 flag Phonon
# needs.
cargo build --locked --release --no-default-features --features cloud,sherpaonnx,sherpa-g2p,cloning,espeak-ng,phonon \
    --target aarch64-apple-darwin --target x86_64-apple-darwin
for target in aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios; do
    scripts/build-ios-sherpa.sh "$target" release
done

scripts/apple/package-xcframework.sh target/apple \
    target/aarch64-apple-darwin/release/librust_tts_wrapper.a \
    target/aarch64-apple-ios/release/librust_tts_wrapper.a \
    target/aarch64-apple-ios-sim/release/librust_tts_wrapper.a \
    target/x86_64-apple-darwin/release/librust_tts_wrapper.a \
    target/x86_64-apple-ios/release/librust_tts_wrapper.a
