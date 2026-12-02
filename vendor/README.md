# Vendored crates

Each folder has an `OPENIDEA.md` with origin, version and what was left out. Patches to vendored sources are
marked with `OpenIDEA:` in the code and listed here, one line per purpose (file, what, why).

## gpui-component 0.12.0

| file | what | why |
|---|---|---|
| `src/input/popovers/completion_menu.rs` | 16 px kind icon (6 px gap) before each label, matched characters bold instead of blue, keyword rows bold | completion popup parity (B28): kind icons, bold match, keywords bold |

## gpui-base 0.12.0

No patches.
