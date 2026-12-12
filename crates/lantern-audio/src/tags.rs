//! Display metadata: titles, durations, bitrates.
//!
//! Symphonia decodes; lofty is better at tags and knows each format's
//! bitrate. Reading tags never fails outright — a file without them just
//! shows fewer facts — and is lenient, so one malformed frame does not
//! cost a file its other tags.

use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tags {
    /// "Artist - Title", or just the title.
    pub title: Option<String>,
    pub kbps: Option<u32>,
    pub duration_secs: Option<f64>,
}

/// A file's name without its extension, composed to NFC so a decomposed
/// "š" (as macOS file names often have it) draws as one letter.
pub fn stem_title(path: &Path) -> String {
    use unicode_normalization::UnicodeNormalization;
    path.file_stem()
        .map(|s| s.to_string_lossy().nfc().collect())
        .unwrap_or_default()
}

pub fn read(path: &Path) -> Tags {
    use lofty::config::{ParseOptions, ParsingMode};
    use lofty::prelude::*;

    let Ok(file) = lofty::probe::Probe::open(path).and_then(|p| {
        p.options(
            ParseOptions::new()
                .parsing_mode(ParsingMode::Relaxed)
                .read_cover_art(false),
        )
        .read()
    }) else {
        return Tags::default();
    };
    let props = file.properties();
    let title = file
        .primary_tag()
        .or_else(|| file.first_tag())
        .and_then(|tag| {
            let title = tag
                .title()
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())?;
            Some(match tag.artist().map(|a| a.trim().to_string()) {
                Some(artist) if !artist.is_empty() => format!("{artist} - {title}"),
                _ => title,
            })
        });
    Tags {
        title,
        kbps: props.audio_bitrate().filter(|&k| k > 0),
        duration_secs: Some(props.duration().as_secs_f64()).filter(|&d| d > 0.0),
    }
}

/// The track's cover art, as image file bytes (JPEG or PNG): the front
/// cover in its tags, or failing that any picture there, or failing that an
/// image beside it named as covers usually are (`cover.jpg`, `folder.png`…).
pub fn cover_art(path: &Path) -> Option<Vec<u8>> {
    embedded_art(path).or_else(|| folder_art(path))
}

fn embedded_art(path: &Path) -> Option<Vec<u8>> {
    use lofty::config::{ParseOptions, ParsingMode};
    use lofty::picture::PictureType;
    use lofty::prelude::*;

    let file = lofty::probe::Probe::open(path)
        .and_then(|p| {
            p.options(ParseOptions::new().parsing_mode(ParsingMode::Relaxed))
                .read()
        })
        .ok()?;
    let pictures: Vec<_> = file.tags().iter().flat_map(|t| t.pictures()).collect();
    pictures
        .iter()
        .find(|p| p.pic_type() == PictureType::CoverFront)
        .or_else(|| pictures.first())
        .map(|p| p.data().to_vec())
        .filter(|d| !d.is_empty())
}

/// Names a folder's cover image goes by, most telling first; matched
/// without regard to case.
const COVER_NAMES: [&str; 5] = ["cover", "folder", "front", "album", "albumart"];

fn folder_art(path: &Path) -> Option<Vec<u8>> {
    let dir = path.parent()?;
    let mut found: Vec<(usize, std::path::PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|e| {
            let p = e.path();
            let ext = p.extension()?.to_str()?.to_ascii_lowercase();
            if !matches!(ext.as_str(), "jpg" | "jpeg" | "png") {
                return None;
            }
            let stem = p.file_stem()?.to_str()?.to_ascii_lowercase();
            let rank = COVER_NAMES.iter().position(|n| stem == *n)?;
            Some((rank, p))
        })
        .collect();
    found.sort();
    found
        .into_iter()
        .find_map(|(_, p)| std::fs::read(p).ok())
        .filter(|d| !d.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_art_by_name() {
        let dir = std::env::temp_dir().join(format!("lantern-art-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let track = dir.join("01 song.mp3");
        std::fs::write(&track, b"not audio").unwrap();
        assert_eq!(cover_art(&track), None);
        std::fs::write(dir.join("Folder.JPG"), b"folder").unwrap();
        std::fs::write(dir.join("back.jpg"), b"back").unwrap();
        assert_eq!(cover_art(&track).as_deref(), Some(&b"folder"[..]));
        std::fs::write(dir.join("cover.png"), b"cover").unwrap();
        assert_eq!(cover_art(&track).as_deref(), Some(&b"cover"[..]));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
