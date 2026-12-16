#!/usr/bin/env bash
# Builds the Treeline engine (crates/treeline-ffi) for Android phones and
# regenerates its Kotlin bindings. Needs: Rust with the Android targets,
# cargo-ndk, and the Android NDK (ANDROID_NDK_HOME set).
#
#   rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
#   cargo install cargo-ndk
#   export ANDROID_NDK_HOME=$HOME/Android/Sdk/ndk/<version>
#   scripts/build-android-rust.sh
set -euo pipefail
cd "$(dirname "$0")/.."

# 16 KB pages: required by newer Android versions and Google Play.
export RUSTFLAGS="${RUSTFLAGS:-} -C link-arg=-Wl,-z,max-page-size=16384"

cargo ndk -t arm64-v8a -t armeabi-v7a -t x86_64 --platform 26 \
  -o apps/android/app/src/main/jniLibs \
  build --release -p treeline-ffi

# Kotlin bindings, generated from the built library so they always match.
unset RUSTFLAGS
cargo build -p treeline-ffi
case "$(uname)" in Darwin) LIB=target/debug/libtreeline_ffi.dylib ;; *) LIB=target/debug/libtreeline_ffi.so ;; esac
cargo run -q -p treeline-ffi --bin uniffi-bindgen -- generate \
  --library "$LIB" --language kotlin --no-format \
  --out-dir apps/android/app/src/main/java

echo "Engine built into apps/android/app/src/main/jniLibs; bindings in apps/android/app/src/main/java/uniffi."
