//! Helpers for the "folder" sync mode: atomic writes, change detection and cloud conflict copies.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// `(mtime, len)` of a file, used to detect external changes before saving.
pub type Fingerprint = (SystemTime, u64);

/// Write `bytes` to a temp file in the same directory, flush, then rename over `path`.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    let nonce = getrandom::u64().map_err(|e| io::Error::other(format!("rng: {e}")))?;
    let tmp = dir.join(format!(".{name}.{nonce:016x}.tmp"));
    let result = (|| {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// `(mtime, len)` of `path`.
pub fn file_fingerprint(path: &Path) -> io::Result<Fingerprint> {
    let md = fs::metadata(path)?;
    Ok((md.modified()?, md.len()))
}

const CONFLICT_MARKERS: &[&str] = &["(冲突", "冲突副本", "冲突", "conflicted copy", "conflict", " - copy", "副本"];

fn current_hostname() -> Option<String> {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn strip_numeric_suffix(s: &str) -> &str {
    let trimmed = s.trim_end();
    if let Some((head, tail)) = trimmed.rsplit_once('(') {
        if let Some(num) = tail.strip_suffix(')') {
            if !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) {
                return head.trim_end();
            }
        }
    }
    if let Some((head, tail)) = trimmed.rsplit_once('-') {
        if !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit()) {
            return head.trim_end();
        }
    }
    trimmed
}

fn is_onedrive_host_suffix(rest: &str, host: Option<&str>) -> bool {
    let Some(after_dash) = rest.strip_prefix('-') else {
        return false;
    };
    let core = strip_numeric_suffix(after_dash.trim());
    if core.is_empty() {
        return false;
    }
    if let Some(h) = host.map(str::trim).filter(|h| !h.is_empty()) {
        if core.eq_ignore_ascii_case(h) {
            return true;
        }
    }
    let lower = core.to_ascii_lowercase();
    if lower == "copy" {
        return true;
    }
    for prefix in ["desktop-", "laptop-", "win-"] {
        if let Some(suffix) = lower.strip_prefix(prefix) {
            if suffix.chars().any(|c| c.is_ascii_alphanumeric()) {
                return true;
            }
        }
    }
    false
}

fn is_conflict_name_with_host(stem: &str, ext: Option<&str>, candidate: &str, host: Option<&str>) -> bool {
    let Some(rest) = candidate.strip_prefix(stem) else {
        return false;
    };
    let rest = match ext {
        Some(ext) => match rest.strip_suffix(ext).and_then(|r| r.strip_suffix('.')) {
            Some(r) => r,
            None => return false,
        },
        None => rest,
    };
    if rest.is_empty() {
        return false;
    }
    let lower = rest.to_ascii_lowercase();
    if CONFLICT_MARKERS.iter().any(|m| lower.contains(m)) {
        return true;
    }
    if is_onedrive_host_suffix(rest, host) {
        return true;
    }
    // "Keepveil (1).kdbx", "Keepveil(2).kdbx"
    let t = rest.trim();
    t.strip_prefix('(')
        .and_then(|t| t.strip_suffix(')'))
        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

fn is_conflict_name(stem: &str, ext: Option<&str>, candidate: &str) -> bool {
    let host = current_hostname();
    is_conflict_name_with_host(stem, ext, candidate, host.as_deref())
}

/// Sibling files that look like cloud-provider conflict copies of `path`
/// (`Keepveil (冲突).kdbx`, `Keepveil (xxx's conflicted copy 2024-01-01).kdbx`, `Keepveil (1).kdbx`,
/// `Keepveil - Copy.kdbx`, `Keepveil 冲突副本.kdbx`...). Sorted by name.
pub fn conflict_copies(path: &Path) -> Vec<PathBuf> {
    let (Some(stem), Some(dir)) = (path.file_stem().and_then(|s| s.to_str()), path.parent()) else {
        return Vec::new();
    };
    let ext = path.extension().and_then(|e| e.to_str());
    let dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let own = path.file_name();
    let mut out: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
        .filter(|e| Some(e.file_name().as_os_str()) != own)
        .filter(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| is_conflict_name(stem, ext, n))
        })
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflict_names() {
        let k = Some("kdbx");
        assert!(is_conflict_name("Keepveil", k, "Keepveil (冲突).kdbx"));
        assert!(is_conflict_name("Keepveil", k, "Keepveil (张三's conflicted copy 2024-01-01).kdbx"));
        assert!(is_conflict_name("Keepveil", k, "Keepveil (Alice's Conflicted Copy).kdbx"));
        assert!(is_conflict_name("Keepveil", k, "Keepveil (1).kdbx"));
        assert!(is_conflict_name("Keepveil", k, "Keepveil - Copy.kdbx"));
        assert!(is_conflict_name("Keepveil", k, "Keepveil - copy (2).kdbx"));
        assert!(is_conflict_name("Keepveil", k, "Keepveil-Copy.kdbx"));
        assert!(is_conflict_name("Keepveil", k, "Keepveil 冲突副本.kdbx"));
        assert!(is_conflict_name_with_host("Keepveil", k, "Keepveil-DESKTOP-A1B2C3.kdbx", None));
        assert!(is_conflict_name_with_host("Keepveil", k, "Keepveil-LAPTOP-9Z8Y7X-2.kdbx", None));
        assert!(is_conflict_name_with_host("Keepveil", k, "Keepveil-MyMacBook.kdbx", Some("MyMacBook")));
        assert!(is_conflict_name_with_host("Keepveil", k, "Keepveil-MyMacBook-2.kdbx", Some("MyMacBook")));
        assert!(!is_conflict_name_with_host("Keepveil", k, "Keepveil.kdbx", Some("MyMacBook")));
        assert!(!is_conflict_name_with_host("Keepveil", k, "Keepveil.kdbx.bak", Some("MyMacBook")));
        assert!(!is_conflict_name_with_host("Keepveil", k, "Keepveil2.kdbx", Some("MyMacBook")));
        assert!(!is_conflict_name_with_host("Keepveil", k, "Other (1).kdbx", Some("MyMacBook")));
        assert!(!is_conflict_name_with_host("Keepveil", k, "Keepveil-Work.kdbx", Some("MyMacBook")));
        assert!(!is_conflict_name_with_host("Keepveil", k, "Keepveil-Test.kdbx", Some("MyMacBook")));
        assert!(!is_conflict_name_with_host("Keepveil", k, "Keepveil-2026.kdbx", Some("MyMacBook")));
    }

    #[test]
    fn atomic_write_and_fingerprint_and_copies() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("Keepveil.kdbx");
        atomic_write(&p, b"hello").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"hello");
        atomic_write(&p, b"hello world").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"hello world");
        let fp = file_fingerprint(&p).unwrap();
        assert_eq!(fp.1, 11);
        // no temp files left behind
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);

        fs::write(dir.path().join("Keepveil (冲突).kdbx"), b"x").unwrap();
        fs::write(dir.path().join("Keepveil (1).kdbx"), b"x").unwrap();
        fs::write(dir.path().join("Keepveil.kdbx.bak"), b"x").unwrap();
        let copies = conflict_copies(&p);
        let names: Vec<String> = copies
            .iter()
            .map(|c| c.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["Keepveil (1).kdbx", "Keepveil (冲突).kdbx"]);
    }
}
