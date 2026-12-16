# Third-party notices

Treeline is proprietary software (see LICENSE.md), but it is built with open-source components made by others. Each is licensed under its own terms, listed here. Those licenses, not Treeline's, govern your use of those components. Their full license texts and copyright notices are included in each component's source package, and are available from us on request.

Where a component offers a choice of licenses ("A OR B"), Treeline uses it under the permissive option: MIT or Apache-2.0 where offered.

## Highlights

- **vodozemac** (Matrix.org Foundation), the Olm and Megolm encryption for DMs and group chats. Apache-2.0.
- **OpenH264** (Cisco Systems), H.264 video encoding and decoding, built from source. BSD-2-Clause.
- **libopus** (Xiph.Org and contributors), voice and audio. BSD-3-Clause.
- **Tauri**, the desktop app framework. MIT or Apache-2.0.
- **ed25519-dalek and curve25519-dalek** (dalek-cryptography), signatures and key agreement. BSD-3-Clause.
- **Open Peeps** (Pablo Stanley), the hand-drawn people around the fire in Voices (`apps/desktop/ui/figures.js`, `apps/android/app/src/main/assets/figures.json`), taken from the react-peeps package (MIT). CC0 1.0: dedicated to the public domain.
- **Roboto** (Google), the app font. Apache-2.0. **Noto Serif** (Google), the heading font. SIL Open Font License 1.1.
- **MPL-2.0 components** (symphonia-codec-aac, cssparser, selectors and others): used unmodified. Their source code is available from their public repositories, and from us on request.

## Android app libraries

| Component | License |
|---|---|
| AndroidX (Compose, Activity, Core, Lifecycle, Material 3, Media3 / ExoPlayer) | Apache-2.0 |
| Kotlin standard library and kotlinx.coroutines | Apache-2.0 |
| JNA (Java Native Access) | Apache-2.0 (dual-licensed with LGPL-2.1; used under Apache-2.0) |
| ZXing Android Embedded (QR scanning) | Apache-2.0 |
| UniFFI (generated bindings) | MPL-2.0 |

## Rust components, by license

### MIT OR Apache-2.0 (302)

aead 0.5.2, aead 0.6.1, aes 0.8.4, aes 0.9.4, android_system_properties 0.1.6, anstyle 1.0.14, anyhow 1.0.104, arrayvec 0.7.8, askama 0.16.1, askama_derive 0.16.1, askama_macros 0.16.1, askama_parser 0.16.1, atomic-polyfill 1.0.3, base64 0.21.7, base64 0.22.1, base64 0.23.1, basic-toml 0.1.10, bitflags 1.3.2, bitflags 2.13.2, blake2 0.10.6, block-buffer 0.10.4, block-buffer 0.12.1, block-padding 0.4.2, bs58 0.5.1, bumpalo 3.20.4, camino 1.2.6, cargo-platform 0.1.9, cargo-platform 0.3.3, cbc 0.2.1, cc 1.11.3, cfg-expr 0.15.8, cfg-if 1.0.5, chacha20 0.10.2, chrono 0.4.45, cipher 0.4.4, cipher 0.5.2, clap 4.6.9, clap_builder 4.6.7, clap_derive 4.6.9, clap_lex 1.1.2, cmake 0.1.58, cobs 0.3.0, cookie 0.18.2, core-foundation 0.10.1, core-foundation-sys 0.8.7, core-graphics 0.25.0, core-graphics-types 0.2.0, coreaudio-rs 0.14.2, cpubits 0.1.1, cpufeatures 0.2.17, cpufeatures 0.3.1, crc32fast 1.5.5, critical-section 1.2.0, crossbeam-channel 0.5.17, crossbeam-utils 0.8.23, crypto-common 0.1.7, crypto-common 0.2.2, ctr 0.9.2, curve25519-dalek-derive 0.1.1, dasp_sample 0.11.0, deranged 0.5.9, digest 0.10.7, digest 0.11.3, dirs 7.0.0, dirs-sys 0.5.0, displaydoc 0.2.7, dtoa 1.0.11, dyn-clone 1.0.20, either 1.19.0, embed_plist 1.2.2, embedded-io 0.4.0, embedded-io 0.6.1, erased-serde 0.4.11, errno 0.3.15, fdeflate 0.3.7, field-offset 0.3.6, find-msvc-tools 0.1.15, flate2 1.1.11, foreign-types 0.5.0, foreign-types-macros 0.2.4, foreign-types-shared 0.3.1, form_urlencoded 1.2.2, fs-err 3.3.2, futures 0.3.34, futures-channel 0.3.34, futures-core 0.3.34, futures-executor 0.3.34, futures-io 0.3.34, futures-macro 0.3.34, futures-sink 0.3.34, futures-task 0.3.34, futures-util 0.3.34, getrandom 0.2.17, getrandom 0.3.4, getrandom 0.4.3, gif 0.14.2, glob 0.3.4, hash32 0.2.1, hashbrown 0.12.3, hashbrown 0.17.1, heapless 0.7.17, heck 0.4.1, heck 0.5.0, hex 0.4.3, hkdf 0.12.4, hkdf 0.13.0, hmac 0.12.1, hmac 0.13.0, hpke 0.13.0, hpke 0.14.1, html5ever 0.39.0, html5ever 0.40.1, http 1.5.0, httparse 1.10.1, hybrid-array 0.4.15, iana-time-zone 0.1.65, iana-time-zone-haiku 0.1.2, ident_case 1.0.1, idna 1.1.0, image 0.25.10, image-webp 0.2.4, inout 0.1.4, inout 0.2.6, ipnet 2.12.2, itertools 0.15.0, itoa 1.0.19, jni 0.21.1, jni 0.22.4, jni-macros 0.22.4, jni-sys 0.3.1, jni-sys 0.4.1, jni-sys-macros 0.4.1, jobserver 0.1.35, js-sys 0.3.107, json-patch 4.2.0, jsonptr 0.7.1, keyboard-types 0.8.3, lazy_static 1.5.1, libc 0.2.191, lock_api 0.4.14, log 0.4.35, markup5ever 0.39.0, markup5ever 0.40.0, mime 0.3.18, minimal-lexical 0.2.1, nasm-rs 0.3.2, ndk 0.9.0, ndk-context 0.1.1, ndk-sys 0.6.0+11769913, num-complex 0.4.6, num-conv 0.2.2, num-derive 0.4.2, num-traits 0.2.19, once_cell 1.21.4, opaque-debug 0.3.1, opus 0.4.0, parking_lot 0.12.5, parking_lot_core 0.9.12, percent-encoding 2.3.2, pkg-config 0.3.34, plain 0.2.3, png 0.18.1, postcard 1.2.0, powerfmt 0.2.1, ppv-lite86 0.2.21, proc-macro-crate 1.3.1, proc-macro-crate 2.0.2, proc-macro-crate 3.5.0, proc-macro-error 1.0.4, proc-macro-error-attr 1.0.4, proc-macro2 1.0.107, qrcode 0.14.1, quick-error 2.0.1, quote 1.0.47, rand 0.10.4, rand 0.8.8, rand_chacha 0.3.1, rand_core 0.10.1, rand_core 0.6.4, rand_core 0.9.5, ref-cast 1.0.27, ref-cast-impl 1.0.27, regex 1.13.2, regex-automata 0.4.19, regex-lite 0.1.9, regex-syntax 0.8.12, reqwest 0.13.5, rustc_version 0.4.1, rustversion 1.0.23, scopeguard 1.2.0, semver 1.0.28, serde 1.0.229, serde-untagged 0.1.9, serde_bytes 0.11.19, serde_core 1.0.229, serde_derive 1.0.229, serde_derive_internals 0.29.1, serde_json 1.0.154, serde_repr 0.1.21, serde_spanned 0.6.9, serde_spanned 1.1.3, serde_with 3.25.0, serde_with_macros 3.25.0, serialize-to-javascript 0.1.2, serialize-to-javascript-impl 0.1.2, servo_arc 0.4.3, servo_arc 0.5.0, sha2 0.10.9, sha2 0.11.1, shlex 2.0.1, simdutf8 0.1.5, siphasher 1.0.4, smallvec 1.16.6, socket2 0.5.10, socket2 0.6.5, softbuffer 0.4.8, stable_deref_trait 1.2.1, static_assertions 1.1.0, string_cache 0.11.0, string_cache 0.9.0, string_cache_codegen 0.11.2, string_cache_codegen 0.6.1, swift-rs 1.0.9, syn 1.0.109, syn 2.0.119, syn 3.0.10, system-deps 6.2.2, tao-macros 0.1.4, tempfile 3.27.0, tendril 0.5.1, thiserror 1.0.69, thiserror 2.0.21, thiserror-impl 1.0.69, thiserror-impl 2.0.21, time 0.3.55, time-core 0.1.9, time-macros 0.2.32, toml 0.8.2, toml 1.2.1+spec-1.1.0, toml_datetime 0.6.3, toml_datetime 1.1.3+spec-1.1.0, toml_edit 0.19.15, toml_edit 0.20.2, toml_edit 0.25.19+spec-1.1.0, toml_parser 1.1.5+spec-1.1.0, toml_writer 1.2.0+spec-1.1.0, tray-icon 0.25.1, ttf-parser 0.25.1, typeid 1.0.3, typenum 1.20.1, unicode-segmentation 1.13.3, unicode-width 0.2.3, universal-hash 0.5.1, universal-hash 0.6.1, url 2.5.8, version_check 0.9.5, wasm-bindgen 0.2.130, wasm-bindgen-futures 0.4.80, wasm-bindgen-macro 0.2.130, wasm-bindgen-macro-support 0.2.130, wasm-bindgen-shared 0.2.130, wasm-streams 0.5.0, web-sys 0.3.107, web-time 1.1.0, web_atoms 0.2.6, web_atoms 0.3.0, weezl 0.1.12, winapi 0.3.9, winapi-i686-pc-windows-gnu 0.4.0, winapi-x86_64-pc-windows-gnu 0.4.0, windows 0.62.2, windows-collections 0.3.2, windows-core 0.62.2, windows-future 0.3.2, windows-implement 0.60.2, windows-interface 0.59.3, windows-link 0.2.1, windows-numerics 0.3.1, windows-result 0.4.1, windows-strings 0.5.1, windows-sys 0.45.0, windows-sys 0.52.0, windows-sys 0.61.2, windows-targets 0.42.2, windows-targets 0.52.6, windows-threading 0.2.1, windows-version 0.1.7, windows_aarch64_gnullvm 0.42.2, windows_aarch64_gnullvm 0.52.6, windows_aarch64_msvc 0.42.2, windows_aarch64_msvc 0.52.6, windows_i686_gnu 0.42.2, windows_i686_gnu 0.52.6, windows_i686_gnullvm 0.52.6, windows_i686_msvc 0.42.2, windows_i686_msvc 0.52.6, windows_x86_64_gnu 0.42.2, windows_x86_64_gnu 0.52.6, windows_x86_64_gnullvm 0.42.2, windows_x86_64_gnullvm 0.52.6, windows_x86_64_msvc 0.42.2, windows_x86_64_msvc 0.52.6

### MIT (126)

alsa-sys 0.4.0, atk 0.18.2, atk-sys 0.18.2, block2 0.6.2, bytes 1.12.2, cairo-rs 0.18.5, cairo-sys-rs 0.18.2, cargo_metadata 0.19.2, cargo_metadata 0.23.1, cfb 0.14.0, cfg_aliases 0.2.2, color_quant 1.1.0, combine 4.6.9, darling 0.20.11, darling 0.24.1, darling_core 0.20.11, darling_core 0.24.1, darling_macro 0.20.11, darling_macro 0.24.1, derive_more 2.1.1, derive_more-impl 2.1.1, dlopen2 0.8.2, dlopen2_derive 0.4.3, dom_query 0.28.0, dom_query 0.29.0, embed-resource 3.0.12, gdk 0.18.2, gdk-pixbuf 0.18.5, gdk-pixbuf-sys 0.18.0, gdk-sys 0.18.2, gdkwayland-sys 0.18.2, gdkx11 0.18.2, gdkx11-sys 0.18.2, generic-array 0.14.7, gio 0.18.4, gio-sys 0.18.1, glib 0.18.5, glib-macros 0.18.5, glib-sys 0.18.1, gobject-sys 0.18.0, goblin 0.8.2, gtk 0.18.2, gtk-sys 0.18.2, gtk3-macros 0.18.2, http-body 1.1.0, http-body-util 0.1.5, hyper 1.12.0, hyper-util 0.1.21, ico 0.6.0, infer 0.22.0, javascriptcore-rs 1.1.2, javascriptcore-rs-sys 1.1.1, libredox 0.1.25, memoffset 0.9.1, mio 1.2.5, new_debug_unreachable 1.0.6, nix 0.29.0, nom 7.1.3, objc2 0.6.5, objc2-encode 4.1.0, objc2-foundation 0.3.2, pango 0.18.3, pango-sys 0.18.0, phf 0.13.1, phf 0.14.0, phf_codegen 0.13.1, phf_codegen 0.14.0, phf_generator 0.13.1, phf_generator 0.14.0, phf_macros 0.13.1, phf_macros 0.14.0, phf_shared 0.13.1, phf_shared 0.14.0, plist 1.10.4, precomputed-hash 0.1.1, quick-xml 0.42.0, redox_syscall 0.5.18, redox_users 0.5.3, rfd 0.17.2, schemars 0.8.22, schemars 0.9.0, schemars 1.2.3, schemars_derive 0.8.22, scroll 0.12.0, scroll_derive 0.12.1, simd-adler32 0.3.10, slab 0.4.12, smawk 0.3.3, soup3 0.5.0, soup3-sys 0.5.0, spin 0.9.9, strsim 0.11.1, strum 0.26.3, strum_macros 0.26.4, synstructure 0.13.2, synstructure 0.14.0, tauri-winres 0.3.7, textwrap 0.16.4, tokio 1.54.1, tokio-macros 2.7.2, tokio-stream 0.1.19, tokio-util 0.7.20, tower 0.5.3, tower-http 0.6.11, tower-layer 0.3.3, tower-service 0.3.3, tracing 0.1.44, tracing-core 0.1.36, try-lock 0.2.5, urlpattern 0.6.0, version-compare 0.2.1, vswhom 0.1.0, vswhom-sys 0.1.3, want 0.3.2, webkit2gtk 2.0.2, webkit2gtk-sys 2.0.2, webview2-com 0.39.1, webview2-com-macros 0.8.1, webview2-com-sys 0.39.1, weedle2 5.0.0, winnow 0.5.40, winnow 1.0.5, winreg 0.56.0, x11 2.21.0, x11-dl 2.21.0, zmij 1.0.23

### Apache-2.0 OR MIT (73)

aes-gcm 0.10.3, alsa 0.11.0, atomic-waker 1.1.2, autocfg 1.5.1, base16ct 1.0.0, base64ct 1.8.3, bit-set 0.11.1, bit-set 0.8.0, bit-vec 0.10.2, bit-vec 0.8.0, cargo_toml 1.0.1, cesu8 1.1.0, chacha20 0.9.1, chacha20poly1305 0.10.1, chacha20poly1305 0.11.0, cmov 0.5.4, const-oid 0.10.3, const-oid 0.9.6, ctor 1.0.14, ctutils 0.4.8, custom_debug 0.6.2, custom_debug_derive 0.6.2, dbus 0.9.12, dbus-crossroads 0.5.3, dbus-tokio 0.7.6, der 0.7.10, ed25519 2.2.3, ed25519 3.0.0, equivalent 1.0.3, fastrand 2.5.0, ghash 0.5.1, idna_adapter 1.2.2, indexmap 1.9.3, indexmap 2.14.2, libappindicator 0.9.0, libappindicator-sys 0.9.0, libdbus-sys 0.2.7, link-section 0.19.4, macaddr 1.0.1, muda 0.20.0, pin-project 1.2.0, pin-project-internal 1.2.0, pin-project-lite 0.2.18, pkcs8 0.10.2, poly1305 0.8.0, poly1305 0.9.1, polyval 0.6.2, portable-atomic 1.15.0, portable-atomic-util 0.2.8, rustc-hash 2.1.3, serdect 0.4.3, signature 2.2.0, signature 3.0.0, simd_cesu8 1.2.0, snow 0.9.6, spki 0.7.3, tauri 2.12.7, tauri-build 2.7.6, tauri-codegen 2.7.6, tauri-macros 2.7.6, tauri-plugin 2.7.4, tauri-plugin-dialog 2.8.4, tauri-plugin-fs 2.7.1, tauri-runtime 2.12.4, tauri-runtime-wry 2.12.5, tauri-utils 2.10.4, utf8_iter 1.1.0, utf_types 1.0.0, uuid 1.29.3, window-vibrancy 0.8.1, wry 0.57.3, zeroize 1.9.2, zeroize_derive 1.5.0

### Zlib OR Apache-2.0 OR MIT (23)

bytemuck 1.25.2, dispatch2 0.3.1, objc2-app-kit 0.3.2, objc2-audio-toolbox 0.3.2, objc2-avf-audio 0.3.2, objc2-cloud-kit 0.3.2, objc2-core-audio 0.3.2, objc2-core-audio-types 0.3.2, objc2-core-data 0.3.2, objc2-core-foundation 0.3.2, objc2-core-graphics 0.3.2, objc2-core-image 0.3.2, objc2-core-location 0.3.2, objc2-core-text 0.3.2, objc2-exception-helper 0.1.1, objc2-io-surface 0.3.2, objc2-quartz-core 0.3.2, objc2-ui-kit 0.3.2, objc2-user-notifications 0.3.2, objc2-web-kit 0.3.2, safe_arch 1.2.0, tinyvec 1.13.3, wide 1.7.1

### MPL-2.0 (19)

cssparser 0.37.0, cssparser 0.38.0, cssparser-macros 0.7.1, dtoa-short 0.3.5, option-ext 0.2.0, selectors 0.38.0, selectors 0.41.0, symphonia-codec-aac 0.6.1, symphonia-common 0.6.1, symphonia-core 0.6.1, symphonia-metadata 0.6.1, uniffi 0.32.2, uniffi_bindgen 0.32.2, uniffi_core 0.32.2, uniffi_internal_macros 0.32.2, uniffi_macros 0.32.2, uniffi_meta 0.32.2, uniffi_pipeline 0.32.2, uniffi_udl 0.32.2

### Unicode-3.0 (18)

icu_collections 2.4.0, icu_locale_core 2.4.0, icu_normalizer 2.4.0, icu_normalizer_data 2.4.0, icu_properties 2.4.0, icu_properties_data 2.4.0, icu_provider 2.4.0, litemap 0.8.3, potential_utf 0.1.6, tinystr 0.8.5, writeable 0.6.4, yoke 0.8.4, yoke-derive 0.8.4, zerofrom 0.1.8, zerofrom-derive 0.1.8, zerotrie 0.2.5, zerovec 0.11.9, zerovec-derive 0.11.7

### Unlicense OR MIT (17)

aho-corasick 1.1.5, byteorder 1.5.0, byteorder-lite 0.1.0, jiff 0.2.46, jiff 1.0.1, jiff-core 0.1.8, jiff-core 1.0.1, jiff-static 0.2.46, jiff-static 1.0.1, jiff-tzdb 0.1.10, jiff-tzdb 1.0.0, jiff-tzdb-platform 0.1.3, jiff-tzdb-platform 1.0.0, memchr 2.8.3, same-file 1.0.6, walkdir 2.5.0, winapi-util 0.1.11

### Apache-2.0 (11)

ab_glyph 0.2.32, ab_glyph_rasterizer 0.1.10, cpal 0.18.2, matrix-pickle 0.2.3, matrix-pickle-derive 0.2.3, owned_ttf_parser 0.25.1, prost 0.14.6, prost-derive 0.14.6, sync_wrapper 1.0.2, tao 0.37.3, vodozemac 0.11.2

### BSD-3-Clause (10)

alloc-no-stdlib 3.0.0, alloc-stdlib 0.3.0, curve25519-dalek 4.1.3, curve25519-dalek 5.0.0, ed25519-dalek 2.2.0, ed25519-dalek 3.0.0, opusic-sys 0.7.7, subtle 2.6.1, x25519-dalek 2.0.1, x25519-dalek 3.0.0

### Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT (5)

linux-raw-sys 0.12.1, rustix 1.1.6, wasi 0.11.1+wasi-snapshot-preview1, wasip2 1.0.4+wasi-0.2.12, wit-bindgen 0.57.1

### MIT OR Apache-2.0 OR Zlib (4)

raw-window-handle 0.6.2, static_vcruntime 3.0.0, zune-core 0.5.3, zune-jpeg 0.5.15

### BSD-2-Clause (3)

bluer 0.17.4, openh264 0.9.10, openh264-sys2 0.9.10

### BSD-2-Clause OR Apache-2.0 OR MIT (2)

zerocopy 0.8.63, zerocopy-derive 0.8.63

### BSD-3-Clause OR Apache-2.0 (2)

moxcms 0.8.1, pxfm 0.1.30

### BSD-3-Clause OR MIT OR Apache-2.0 (2)

num_enum 0.7.6, num_enum_derive 0.7.6

### MIT OR Apache-2.0 OR BSD-1-Clause (2)

fiat-crypto 0.2.9, fiat-crypto 0.3.0

### MIT OR Apache-2.0 OR LGPL-2.1-or-later (2)

r-efi 5.3.0, r-efi 6.0.0

### MIT OR Zlib OR Apache-2.0 (2)

miniz_oxide 0.8.9, miniz_oxide 0.9.1

### Zlib (2)

foldhash 0.2.0, zlib-rs 0.6.8

### (MIT OR Apache-2.0) AND Unicode-3.0 (1)

unicode-ident 1.0.27

### 0BSD OR MIT OR Apache-2.0 (1)

adler2 2.0.1

### Apache-2.0  OR  MIT (1)

fnv 1.0.7

### Apache-2.0 AND MIT (1)

dpi 0.1.2

### Apache-2.0 WITH LLVM-exception (1)

target-lexicon 0.12.16

### BSD-2-Clause OR MIT OR Apache-2.0 (1)

mach2 0.6.0

### BSD-3-Clause AND MIT (1)

brotli 9.1.3

### BSD-3-Clause OR MIT (1)

brotli-decompressor 6.3.2

### CC0-1.0 OR MIT-0 OR Apache-2.0 (1)

dunce 1.0.5

### ISC (1)

libloading 0.7.4

### MIT OR BSD-3-Clause (1)

if-addrs 0.15.0
