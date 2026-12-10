use base64::{engine::general_purpose::STANDARD, Engine};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};

const MAX_BYTES: u64 = 20 * 1024 * 1024;

struct CachedWallpaper {
    path: PathBuf,
    modified: SystemTime,
    len: u64,
    url: String,
}

static CACHE: Mutex<Option<CachedWallpaper>> = Mutex::new(None);

fn mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else if bytes.starts_with(b"BM") {
        Some("image/bmp")
    } else {
        None
    }
}

fn read_cached(path: &Path, cache: &mut Option<CachedWallpaper>) -> Option<String> {
    let file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    let len = meta.len();
    if !meta.is_file() || !(1..=MAX_BYTES).contains(&len) {
        return None;
    }
    let modified = meta.modified().ok()?;
    if let Some(cached) = cache {
        if cached.path == path && cached.modified == modified && cached.len == len {
            return Some(cached.url.clone());
        }
    }
    let mut bytes = Vec::with_capacity(len as usize);
    // A file may grow or be replaced while Windows is updating the wallpaper.
    (&file).take(len + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 != len || file.metadata().ok()?.modified().ok()? != modified {
        return None;
    }
    let mut url = format!("data:{};base64,", mime(&bytes)?);
    STANDARD.encode_string(bytes, &mut url);
    *cache = Some(CachedWallpaper {
        path: path.to_owned(),
        modified,
        len,
        url: url.clone(),
    });
    Some(url)
}

#[cfg(windows)]
fn registry_path() -> Option<PathBuf> {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Control Panel\Desktop")
        .ok()?;
    let path: std::ffi::OsString = key.get_value("WallPaper").ok()?;
    Some(PathBuf::from(path))
}

#[cfg(not(windows))]
fn registry_path() -> Option<PathBuf> {
    None
}

fn desktop_wallpaper() -> Option<String> {
    let mut cache = CACHE.lock().ok()?;
    let transcoded = std::env::var_os("APPDATA")
        .map(|p| PathBuf::from(p).join(r"Microsoft\Windows\Themes\TranscodedWallpaper"));
    let url = transcoded
        .and_then(|p| read_cached(&p, &mut cache))
        .or_else(|| registry_path().and_then(|p| read_cached(&p, &mut cache)));
    if url.is_none() {
        *cache = None;
    }
    url
}

#[tauri::command]
pub async fn get_desktop_wallpaper() -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(desktop_wallpaper)
        .await
        .map_err(|e| format!("读取桌面壁纸失败：{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn rejects_file_with_only_partial_png_signature() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wallpaper");
        fs::write(&path, b"\x89PNGjunk").unwrap();
        assert!(read_cached(&path, &mut None).is_none());
    }

    #[test]
    fn recognizes_magic_and_rejects_truncated_webp() {
        assert_eq!(mime(b"\xff\xd8\xff"), Some("image/jpeg"));
        assert_eq!(mime(b"\x89PNG\r\n\x1a\n"), Some("image/png"));
        assert_eq!(mime(b"RIFF1234WEBP"), Some("image/webp"));
        assert_eq!(mime(b"BM"), Some("image/bmp"));
        for bytes in [&b"RIFF"[..], b"RIFF1234WAVE", b"WEBP", b""] {
            assert_eq!(mime(bytes), None);
        }
    }

    #[test]
    fn encodes_base64_and_refreshes_changed_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("TranscodedWallpaper");
        let mut cache = None;
        for (bytes, expected) in [
            (&b"BM"[..], "Qk0="),
            (b"BM!", "Qk0h"),
            (b"BM!!", "Qk0hIQ=="),
        ] {
            fs::write(&path, bytes).unwrap();
            let url = format!("data:image/bmp;base64,{expected}");
            assert_eq!(read_cached(&path, &mut cache).as_ref(), Some(&url));
            assert_eq!(read_cached(&path, &mut cache).as_ref(), Some(&url));
        }
    }

    #[test]
    fn cache_distinguishes_path_and_modification_time_at_equal_length() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        let timestamp = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let write = |path: &Path, bytes: &[u8], time| {
            fs::write(path, bytes).unwrap();
            fs::OpenOptions::new()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(time)
                .unwrap();
        };
        let mut cache = None;
        write(&first, b"BM1", timestamp);
        write(&second, b"BM2", timestamp);
        let original = read_cached(&first, &mut cache).unwrap();
        let switched = read_cached(&second, &mut cache).unwrap();
        assert_ne!(original, switched);
        write(
            &second,
            b"BM1",
            timestamp + std::time::Duration::from_secs(2),
        );
        assert_eq!(read_cached(&second, &mut cache).unwrap(), original);
    }

    #[test]
    fn missing_invalid_and_oversized_files_return_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wallpaper");
        let mut cache = None;
        assert!(read_cached(&path, &mut cache).is_none());
        fs::write(&path, b"invalid").unwrap();
        assert!(read_cached(&path, &mut cache).is_none());
        fs::write(&path, b"BM").unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(MAX_BYTES + 1)
            .unwrap();
        assert!(read_cached(&path, &mut cache).is_none());
    }
}
