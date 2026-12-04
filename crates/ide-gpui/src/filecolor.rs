//! File Color of a tab: a scope named after the file plus a File Colors entry, as the web's `platform/fileColors.ts` keeps them.

use ide_core::settings::{FileColor, FileColorSettings, NamedScope, Settings};

pub const NAMES: [(&str, &str); 7] = [
    ("blue", "Blue"),
    ("green", "Green"),
    ("orange", "Orange"),
    ("rose", "Rose"),
    ("violet", "Violet"),
    ("yellow", "Yellow"),
    ("gray", "Gray"),
];

/// A pattern for exactly `rel`, or None when it has characters a pattern cannot hold.
pub fn pattern(rel: &str) -> Option<String> {
    let bad = |c: char| c.is_whitespace() || "()|&!*[]".contains(c);
    (!rel.is_empty() && !rel.contains(bad)).then(|| format!("file:{rel}"))
}

/// The colour `rel` was given through its own scope, lower case.
pub fn own(settings: &Settings, rel: &str) -> Option<String> {
    let pattern = pattern(rel)?;
    settings.scopes.iter().find(|s| s.name == rel && s.pattern == pattern)?;
    let found = settings.file_colors.colors.iter().find(|c| c.scope == rel)?;
    Some(found.color.to_lowercase())
}

/// The scopes and File Colors with `rel` given `color` in front, or with its scope and colour removed.
pub fn with_own(settings: &Settings, rel: &str, color: Option<&str>) -> Option<(Vec<NamedScope>, FileColorSettings)> {
    let pattern = pattern(rel)?;
    let mut scopes: Vec<NamedScope> = settings.scopes.iter().filter(|s| s.name != rel).cloned().collect();
    let mut colors = settings.file_colors.clone();
    colors.colors.retain(|c| c.scope != rel);
    if let Some(color) = color {
        scopes.push(NamedScope { name: rel.into(), pattern });
        colors.colors.insert(0, FileColor { scope: rel.into(), color: color.into() });
    }
    Some((scopes, colors))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_goes_in_front_and_clearing_removes_it() {
        let s = Settings::default();
        let (scopes, file_colors) = with_own(&s, "src/a.rs", Some("blue")).unwrap();
        let s = Settings { scopes, file_colors, ..s };
        assert_eq!(own(&s, "src/a.rs").as_deref(), Some("blue"));
        assert_eq!(s.file_colors.colors[0].scope, "src/a.rs");
        let (scopes, file_colors) = with_own(&s, "src/a.rs", None).unwrap();
        let s = Settings { scopes, file_colors, ..s };
        assert_eq!(own(&s, "src/a.rs"), None);
        assert!(with_own(&s, "a b.rs", Some("blue")).is_none());
    }
}
