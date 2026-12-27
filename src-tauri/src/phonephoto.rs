//! The user's own photo of the phone, shown in the window's sidebar. Olink
//! keeps one copy beside the settings; it never leaves this computer.

use std::io::Read;
use std::path::Path;

use base64::Engine;

const MAX_MB: u64 = 10;

/// The image type, from the file's first bytes. Only formats every web view
/// draws, and not SVG, which can hold more than a picture.
fn mime(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if b.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if b.len() > 12 && b.starts_with(b"RIFF") && &b[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

fn data_url(b: &[u8]) -> Option<String> {
    Some(format!("data:{};base64,{}", mime(b)?, base64::engine::general_purpose::STANDARD.encode(b)))
}

/// Read a picked photo, checking that it is one.
fn read(file: &Path) -> Result<Vec<u8>, String> {
    let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let cant = |e: std::io::Error| crate::i18n::t("error.cant_read", &[("name", &name), ("error", &e.to_string())]);
    // A pipe or device could block or never end.
    if !std::fs::metadata(file).map_err(cant)?.is_file() {
        return Err(crate::i18n::t("error.not_regular", &[("name", &name)]));
    }
    let mut b = Vec::new();
    std::fs::File::open(file).map_err(cant)?.take((MAX_MB << 20) + 1).read_to_end(&mut b).map_err(cant)?;
    if b.len() as u64 > MAX_MB << 20 {
        return Err(crate::i18n::t("error.photo_size", &[("max", &MAX_MB.to_string())]));
    }
    if mime(&b).is_none() {
        return Err(crate::i18n::t("error.photo_type", &[]));
    }
    Ok(b)
}

/// Keep a copy of the picked photo; returns it as a `data:` URL.
pub fn keep(file: &Path) -> Result<String, String> {
    let b = read(file)?;
    let to = crate::settings::photo_path();
    let tmp = to.with_extension("tmp");
    let save = || -> std::io::Result<()> {
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&tmp, &b)?;
        std::fs::rename(&tmp, &to)
    };
    save().map_err(|e| crate::i18n::t("error.photo_save", &[("error", &e.to_string())]))?;
    Ok(data_url(&b).unwrap_or_default())
}

/// The kept photo as a `data:` URL, or empty.
pub fn load() -> String {
    read(&crate::settings::photo_path()).ok().and_then(|b| data_url(&b)).unwrap_or_default()
}

pub fn remove() -> Result<(), String> {
    match std::fs::remove_file(crate::settings::photo_path()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(crate::i18n::t("error.photo_save", &[("error", &e.to_string())])),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_photos_are_taken() {
        assert_eq!(mime(b"\x89PNG\r\n\x1a\nrest"), Some("image/png"));
        assert_eq!(mime(b"\xff\xd8\xff\xe0"), Some("image/jpeg"));
        assert_eq!(mime(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(mime(b"<svg xmlns='http://www.w3.org/2000/svg'>"), None);
        assert_eq!(mime(b""), None);
        assert_eq!(data_url(b"\xff\xd8\xff").unwrap(), "data:image/jpeg;base64,/9j/");
    }

    #[test]
    fn picked_files_are_checked() {
        let dir = std::env::temp_dir().join(format!("olink-photo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.png");
        std::fs::write(&f, b"not a picture").unwrap();
        assert!(read(&f).is_err());
        std::fs::write(&f, b"\x89PNG\r\n\x1a\n").unwrap();
        assert!(read(&f).is_ok());
        let mut big = b"\x89PNG\r\n\x1a\n".to_vec();
        big.resize((MAX_MB as usize) << 20, 0);
        std::fs::write(&f, &big).unwrap();
        assert!(read(&f).is_ok());
        big.push(0);
        std::fs::write(&f, &big).unwrap();
        assert!(read(&f).is_err());
        assert!(read(&dir).is_err());
        assert!(read(Path::new("/dev/zero")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
