//! Home, XDG directories, host name, and path normalisation.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(var) {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => home().join(fallback),
    }
}

pub fn config_dir() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("memhub")
}

pub fn data_dir() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share").join("memhub")
}

pub fn state_dir() -> PathBuf {
    xdg("XDG_STATE_HOME", ".local/state").join("memhub")
}

pub fn local_hostname() -> String {
    if let Ok(h) = std::env::var("MEMHUB_HOSTNAME")
        && !h.is_empty()
    {
        return h;
    }
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .or_else(|_| std::fs::read_to_string("/etc/hostname"))
        .map(|s| s.trim().to_string())
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "localhost".into())
}

/// Turn `~/x`, `/home/u/x` or `x` into an absolute path under `home`.
pub fn resolve(home: &Path, p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/") {
        home.join(rest)
    } else if p == "~" {
        home.to_path_buf()
    } else if Path::new(p).is_absolute() {
        PathBuf::from(p)
    } else {
        home.join(p)
    }
}

/// Home-relative form of an absolute path. Fails for paths outside home, which
/// memhub never manages.
pub fn rel_to_home(home: &Path, p: &Path) -> Result<String> {
    match p.strip_prefix(home) {
        Ok(r) => {
            let s = r.to_string_lossy().to_string();
            if s.is_empty() || s.split('/').any(|c| c == "..") {
                bail!("not a file under home: {}", p.display());
            }
            Ok(s)
        }
        Err(_) => bail!("path is outside the home directory: {}", p.display()),
    }
}

pub fn tilde(home: &Path, p: &Path) -> String {
    match p.strip_prefix(home) {
        Ok(r) => format!("~/{}", r.display()),
        Err(_) => p.display().to_string(),
    }
}

/// Days-since-epoch to (y, m, d), proleptic Gregorian.
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// "2026-10-28" in UTC.
pub fn date_utc(unix: u64) -> String {
    let (y, m, d) = civil((unix / 86_400) as i64);
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(date_utc(0), "1970-01-01");
        assert_eq!(date_utc(1_793_145_600), "2026-10-28");
    }

    #[test]
    fn resolving() {
        let h = Path::new("/home/u");
        assert_eq!(
            resolve(h, "~/.codex/AGENTS.md"),
            PathBuf::from("/home/u/.codex/AGENTS.md")
        );
        assert_eq!(
            resolve(h, ".codex/AGENTS.md"),
            PathBuf::from("/home/u/.codex/AGENTS.md")
        );
        assert_eq!(
            rel_to_home(h, Path::new("/home/u/.x/y.md")).unwrap(),
            ".x/y.md"
        );
        assert!(rel_to_home(h, Path::new("/etc/passwd")).is_err());
    }
}
