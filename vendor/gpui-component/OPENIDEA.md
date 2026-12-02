# gpui-component (vendored copy)

Source of `gpui-component` 0.12.0 from crates.io (https://github.com/longbridge/gpui-component, Apache-2.0, `LICENSE-APACHE` kept),
pulled in by `gpui-kit` 0.12.0 for the native front end (`crates/ide-gpui`).

Changes against the published crate: the `tests/`, `benches/` and `examples/` folders and the `[[test]]`/`[[bench]]`
sections of `Cargo.toml` that point to them were left out. Source patches are listed in `vendor/README.md`.
Wired in with `[patch.crates-io]` in the root `Cargo.toml`.
