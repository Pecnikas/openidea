# Vendored crates

Each folder has an `OPENIDEA.md` with origin, version and what was left out. Patches to vendored sources are
marked with `OpenIDEA:` in the code and listed here, one line per purpose (file, what, why).

## gpui-component 0.12.0

| file | what | why |
|---|---|---|
| `src/input/popovers/completion_menu.rs` | 16 px kind icon (6 px gap) before each label, matched characters bold instead of blue, keyword rows bold | completion popup parity (B28): kind icons, bold match, keywords bold |

## gpui-base 0.12.0

| file | what | why |
|---|---|---|
| `src/input/base/state.rs`, `base/element.rs`, `base/tab_stops.rs`, `editor/display_map/inline_line.rs` | `InlayHint` (offset + label) on the state: `set_inlay_hints`, shifted through every edit, drawn as an empty-range inline fragment; tab stops of the piece after a hint start at its x; a click on a hint resolves to its offset | inlay hints (B13) |
| `src/input/editor/lsp/{mod,semantic_tokens}.rs`, `editor/mod.rs`, `base/kind.rs`, `base/state.rs` | the semantic token cache survives an edit and is moved through it (`adjust_annotations` gets the old text); `semantic_tokens_cache()` | colours keep their place until the next answer |
