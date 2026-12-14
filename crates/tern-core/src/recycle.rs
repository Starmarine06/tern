//! Reading the Recycle Bin directly.
//!
//! Each deleted item is a `$R…` file or folder holding the data, beside a `$I…`
//! record holding where it came from and when it went.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug)]
pub struct Deleted {
    /// Where the data is now.
    pub data: PathBuf,
    /// Where it was.
    pub original: PathBuf,
    pub size: u64,
    pub when: Option<SystemTime>,
    pub is_dir: bool,
}

/// Windows counts in 100 ns steps from 1601.
fn time(ticks: u64) -> Option<SystemTime> {
    const TO_1970: u64 = 116_444_736_000_000_000;
    let since = ticks.checked_sub(TO_1970)?;
    UNIX_EPOCH.checked_add(Duration::from_nanos(since.checked_mul(100)?))
}

/// The original path, size and deletion time from a `$I` record.
fn parse(record: &[u8]) -> Option<(PathBuf, u64, Option<SystemTime>)> {
    let word = |at: usize| Some(u64::from_le_bytes(record.get(at..at + 8)?.try_into().ok()?));
    let text = match word(0)? {
        // Windows 10 and later: the length, then the path.
        2 => {
            let len = u32::from_le_bytes(record.get(24..28)?.try_into().ok()?) as usize;
            record.get(28..28usize.checked_add(len.checked_mul(2)?)?)?
        }
        // Older: a fixed 260 characters.
        1 => record.get(24..24 + 520)?,
        _ => return None,
    };
    let units: Vec<u16> = text
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .take_while(|&c| c != 0)
        .collect();
    if units.is_empty() {
        return None;
    }
    let original = PathBuf::from(String::from_utf16_lossy(&units));
    Some((original, word(8)?, time(word(16)?)))
}

/// Everything in one `$Recycle.Bin` folder. Other users' folders can't be opened
/// and are skipped.
pub fn read_bin(bin: &Path) -> Vec<Deleted> {
    let mut found = Vec::new();
    let Ok(users) = fs::read_dir(bin) else {
        return found;
    };
    for user in users.flatten() {
        let Ok(items) = fs::read_dir(user.path()) else {
            continue;
        };
        for item in items.flatten() {
            let name = item.file_name().to_string_lossy().into_owned();
            let Some(rest) = name.strip_prefix("$I") else {
                continue;
            };
            let data = item.path().with_file_name(format!("$R{rest}"));
            // A record without its data has already been restored or removed.
            let Ok(meta) = fs::symlink_metadata(&data) else {
                continue;
            };
            let Some((original, size, when)) = fs::read(item.path()).ok().and_then(|r| parse(&r))
            else {
                continue;
            };
            found.push(Deleted {
                data,
                original,
                size,
                when,
                is_dir: meta.is_dir(),
            });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(path: &str, size: u64, ticks: u64) -> Vec<u8> {
        let mut bytes = Vec::new();
        for value in [2, size, ticks] {
            bytes.extend(u64::to_le_bytes(value));
        }
        let units: Vec<u16> = path.encode_utf16().chain([0]).collect();
        bytes.extend((units.len() as u32).to_le_bytes());
        bytes.extend(units.iter().flat_map(|u| u.to_le_bytes()));
        bytes
    }

    #[test]
    fn reads_records_and_skips_orphans_and_junk() {
        let bin = std::env::temp_dir().join(format!("tern-bin-{}", std::process::id()));
        let user = bin.join("S-1-5-21-1");
        fs::create_dir_all(&user).unwrap();
        fs::write(user.join("$Rab.txt"), "data").unwrap();
        let ticks = 116_444_736_000_000_000 + 10_000_000;
        fs::write(user.join("$Iab.txt"), record("C:\\a b\\ü.txt", 4, ticks)).unwrap();
        fs::write(user.join("$Igone.txt"), record("C:\\gone", 1, ticks)).unwrap();
        fs::write(user.join("$Rbad.txt"), "x").unwrap();
        fs::write(user.join("$Ibad.txt"), [9u8; 40]).unwrap();
        let found = read_bin(&bin);
        fs::remove_dir_all(&bin).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].original, Path::new("C:\\a b\\ü.txt"));
        assert_eq!(found[0].when, Some(UNIX_EPOCH + Duration::from_secs(1)));
        assert!(parse(&record("x", 1, ticks)[..20]).is_none());
    }
}
