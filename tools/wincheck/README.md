# Type-checking the Windows radio code from Linux

`crates/treeline-radio/src/windows` uses WinRT (Bluetooth LE and Wi-Fi
Direct). The Windows build in GitHub Actions compiles it for real. This
folder lets you catch mistakes earlier, on Linux, without a Windows target:

```bash
scripts/check-windows-radio.sh
```

It compiles that code against the real `windows` 0.62 bindings with
`--cfg windows`. Three small stand-ins make that possible, and none of them
is shipped:

- `tn/`: the parts of `treeline-net` the radio code calls (same signatures)
- `rs/`: the one `rand` function it uses
- `wl/`, `wst/`: copies of `windows-link` 0.2.1 and `windows-strings` 0.5.1
  (MIT/Apache-2.0) with the Windows-only link and `OsStr` lines swapped out,
  so they build on Linux

It checks types and API names only. It doesn't link or run anything.
