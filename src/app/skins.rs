//! Lantern's own skins, built into the binary so every copy has them: Night,
//! the default, and the generator's other themes. All original artwork,
//! drawn in code by `crates/lantern-skin/examples/make_default_skin.rs`.
//!
//! The settings name a built-in skin as `builtin:<name>`, not a path, so it
//! survives the app moving; Night is remembered as no skin at all, as before.

use std::path::{Path, PathBuf};

use lantern_skin::Skin;

/// Name and bytes, in menu order, the default first.
pub const BUILTIN: [(&str, &[u8]); 7] = [
    ("Night", include_bytes!("../../assets/default-skin.wsz")),
    (
        "Fireflies",
        include_bytes!("../../assets/skins/lantern-fireflies.wsz"),
    ),
    (
        "Aurora",
        include_bytes!("../../assets/skins/lantern-aurora.wsz"),
    ),
    (
        "Dusk",
        include_bytes!("../../assets/skins/lantern-dusk.wsz"),
    ),
    (
        "Cave",
        include_bytes!("../../assets/skins/lantern-cave.wsz"),
    ),
    (
        "Temple",
        include_bytes!("../../assets/skins/lantern-temple.wsz"),
    ),
    (
        "Chroma",
        include_bytes!("../../assets/skins/lantern-chroma.wsz"),
    ),
];

const SCHEME: &str = "builtin:";

/// Built-in skin `i`, parsed.
pub fn builtin(i: usize) -> Option<Skin> {
    let (name, bytes) = BUILTIN.get(i)?;
    lantern_skin::parse(bytes)
        .inspect_err(|e| eprintln!("the built-in skin {name} is damaged: {e}"))
        .ok()
}

/// What the settings remember for built-in skin `i`.
pub fn setting(i: usize) -> Option<PathBuf> {
    (i > 0).then(|| PathBuf::from(format!("{SCHEME}{}", BUILTIN[i].0.to_lowercase())))
}

/// Which built-in skin a remembered `path` names, if it names one.
pub fn index(path: Option<&Path>) -> Option<usize> {
    let Some(path) = path else { return Some(0) };
    let name = path.to_str()?.strip_prefix(SCHEME)?;
    BUILTIN
        .iter()
        .position(|(n, _)| n.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_parses() {
        for (i, (name, _)) in BUILTIN.iter().enumerate() {
            assert!(builtin(i).is_some(), "{name}");
        }
    }

    #[test]
    fn settings_name_them_round_trip() {
        for i in 0..BUILTIN.len() {
            assert_eq!(index(setting(i).as_deref()), Some(i));
        }
        assert_eq!(index(Some(Path::new("/skins/My Skin.wsz"))), None);
    }
}
