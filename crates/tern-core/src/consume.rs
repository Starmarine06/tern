//! Unpacking a zip while it shrinks, so the disk never holds both copies.
//!
//! Entries are taken from the end of the file backwards. Once a batch is safely
//! written out (and its checksums matched) the zip is cut back past it and its
//! index is rewritten, so at every pause the zip on disk is a complete, valid
//! archive of whatever hasn't been unpacked yet. The extra space needed is one
//! batch, not the whole archive.

use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use zip::ZipArchive;

/// Free this many bytes of the zip before rewriting its index.
const BATCH_BYTES: u64 = 32 * 1024 * 1024;

const CD_SIG: u32 = 0x0201_4b50;
const EOCD_SIG: u32 = 0x0605_4b50;
const Z64_EOCD_SIG: u32 = 0x0606_4b50;
const Z64_LOC_SIG: u32 = 0x0706_4b50;

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(b[at..at + 2].try_into().unwrap())
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// The raw index of a zip, split into one byte blob per entry.
struct Index {
    records: Vec<Vec<u8>>,
    comment: Vec<u8>,
    zip64: bool,
}

fn read_index(file: &mut fs::File) -> io::Result<Index> {
    let len = file.metadata()?.len();
    let tail_len = len.min(22 + 65_535 + 20 + 56 + 1_048_576);
    file.seek(SeekFrom::Start(len - tail_len))?;
    let mut tail = vec![0; tail_len as usize];
    file.read_exact(&mut tail)?;
    let eocd = (0..tail.len().saturating_sub(21))
        .rev()
        .find(|&i| {
            u32_at(&tail, i) == EOCD_SIG
                && i + 22 + u16_at(&tail, i + 20) as usize <= tail.len()
        })
        .ok_or_else(|| bad("no end-of-archive record"))?;
    // Some tools (tar) pad after the end record; that padding is dropped.
    let comment = tail[eocd + 22..eocd + 22 + u16_at(&tail, eocd + 20) as usize].to_vec();
    let mut count = u64::from(u16_at(&tail, eocd + 10));
    let mut size = u64::from(u32_at(&tail, eocd + 12));
    let mut offset = u64::from(u32_at(&tail, eocd + 16));
    let mut zip64 = false;
    if eocd >= 20 && u32_at(&tail, eocd - 20) == Z64_LOC_SIG {
        zip64 = true;
        let at = u64_at(&tail, eocd - 20 + 8);
        file.seek(SeekFrom::Start(at))?;
        let mut rec = [0u8; 56];
        file.read_exact(&mut rec)?;
        if u32_at(&rec, 0) != Z64_EOCD_SIG {
            return Err(bad("bad zip64 record"));
        }
        count = u64_at(&rec, 32);
        size = u64_at(&rec, 40);
        offset = u64_at(&rec, 48);
    }
    if offset.checked_add(size).is_none_or(|end| end > len) {
        return Err(bad("index runs past the end of the file"));
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut raw = vec![0; size as usize];
    file.read_exact(&mut raw)?;
    let mut records = Vec::new();
    let mut at = 0;
    while at < raw.len() {
        if at + 46 > raw.len() || u32_at(&raw, at) != CD_SIG {
            return Err(bad("unreadable index entry"));
        }
        let n = 46
            + u16_at(&raw, at + 28) as usize
            + u16_at(&raw, at + 30) as usize
            + u16_at(&raw, at + 32) as usize;
        if at + n > raw.len() {
            return Err(bad("unreadable index entry"));
        }
        records.push(raw[at..at + n].to_vec());
        at += n;
    }
    if records.len() as u64 != count {
        return Err(bad("index entry count doesn't match"));
    }
    Ok(Index {
        records,
        comment,
        zip64,
    })
}

/// Writes `records` and a fresh end record at `at`, then cuts the file there.
fn write_index(file: &mut fs::File, at: u64, index: &Index, records: &[&Vec<u8>]) -> io::Result<()> {
    let size: u64 = records.iter().map(|r| r.len() as u64).sum();
    let count = records.len() as u64;
    let mut out = Vec::with_capacity(size as usize + 128);
    for r in records {
        out.extend_from_slice(r);
    }
    let big = index.zip64 || count > 0xFFFE || size > 0xFFFF_FFFE || at > 0xFFFF_FFFE;
    if big {
        let z64_at = at + size;
        out.extend_from_slice(&Z64_EOCD_SIG.to_le_bytes());
        out.extend_from_slice(&44u64.to_le_bytes());
        out.extend_from_slice(&45u16.to_le_bytes());
        out.extend_from_slice(&45u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&at.to_le_bytes());
        out.extend_from_slice(&Z64_LOC_SIG.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&z64_at.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
    }
    let small16 = |v: u64| if big { 0xFFFF } else { v as u16 };
    let small32 = |v: u64| if big { 0xFFFF_FFFF } else { v as u32 };
    out.extend_from_slice(&EOCD_SIG.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&small16(count).to_le_bytes());
    out.extend_from_slice(&small16(count).to_le_bytes());
    out.extend_from_slice(&small32(size).to_le_bytes());
    out.extend_from_slice(&small32(at).to_le_bytes());
    out.extend_from_slice(&(index.comment.len() as u16).to_le_bytes());
    out.extend_from_slice(&index.comment);

    file.seek(SeekFrom::Start(at))?;
    file.write_all(&out)?;
    file.set_len(at + out.len() as u64)?;
    file.sync_all()
}

struct Item {
    index: usize,
    start: u64,
    name: PathBuf,
    is_dir: bool,
}

/// Unpacks every entry of `archive` into `into` and takes each one out of the
/// zip as it goes; the zip is deleted when it's empty. Returns how many entries
/// were unpacked. If anything fails part way, the zip still holds exactly what
/// wasn't unpacked yet. Nothing is overwritten: a clash is reported before any
/// change is made.
pub fn extract_and_remove(archive: &Path, into: &Path) -> io::Result<usize> {
    run(archive, into, BATCH_BYTES, usize::MAX)
}

fn run(archive: &Path, into: &Path, batch_bytes: u64, limit: usize) -> io::Result<usize> {
    let mut rw = fs::OpenOptions::new().read(true).write(true).open(archive)?;
    let index = read_index(&mut rw)?;
    let mut zip = ZipArchive::new(fs::File::open(archive)?).map_err(io::Error::other)?;
    if zip.len() != index.records.len() {
        return Err(bad("index doesn't match"));
    }

    // Check everything up front, while no change has been made.
    let mut items = Vec::with_capacity(zip.len());
    for i in 0..zip.len() {
        let f = zip.by_index_raw(i).map_err(io::Error::other)?;
        if f.encrypted() {
            return Err(io::Error::other(format!("{} is password protected", f.name().unwrap_or_default())));
        }
        let Some(name) = f.enclosed_name() else {
            return Err(io::Error::other(format!("{} has an unsafe path", f.name().unwrap_or_default())));
        };
        if !f.is_dir() && into.join(&name).exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} already exists", into.join(&name).display()),
            ));
        }
        items.push(Item {
            index: i,
            start: f.header_start(),
            name,
            is_dir: f.is_dir(),
        });
    }
    items.sort_by_key(|i| std::cmp::Reverse(i.start));
    if items.windows(2).any(|w| w[0].start == w[1].start) {
        return Err(bad("entries share the same data"));
    }
    fs::create_dir_all(into)?;

    let mut gone = vec![false; items.len()];
    let mut done = 0;
    let mut pending = 0u64;
    let mut cut = 0u64;
    let total = items.len();
    for (n, item) in items.iter().enumerate() {
        if done >= limit {
            break;
        }
        let mut file = zip.by_index(item.index).map_err(io::Error::other)?;
        let target = into.join(&item.name);
        if item.is_dir {
            fs::create_dir_all(&target)?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = fs::File::create_new(&target)?;
            let copied = io::copy(&mut file, &mut out).and_then(|_| out.sync_all());
            if let Err(e) = copied {
                drop(out);
                let _ = fs::remove_file(&target);
                return Err(e);
            }
        }
        pending += file.compressed_size() + 64;
        drop(file);
        gone[item.index] = true;
        cut = item.start;
        done += 1;
        if pending >= batch_bytes && n + 1 < total {
            flush(&mut rw, &index, &gone, cut)?;
            pending = 0;
        }
    }
    if done == total {
        drop(zip);
        drop(rw);
        fs::remove_file(archive)?;
    } else if done > 0 && pending > 0 {
        flush(&mut rw, &index, &gone, cut)?;
    }
    Ok(done)
}

/// Cuts the zip back to `cut` and writes an index of the entries not yet gone.
fn flush(rw: &mut fs::File, index: &Index, gone: &[bool], cut: u64) -> io::Result<()> {
    let left: Vec<&Vec<u8>> = index
        .records
        .iter()
        .enumerate()
        .filter(|(i, _)| !gone[*i])
        .map(|(_, r)| r)
        .collect();
    write_index(rw, cut, index, &left)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;

    fn make(path: &Path, files: &[(&str, usize)]) {
        let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
        for (name, size) in files {
            if name.ends_with('/') {
                zip.add_directory(*name, SimpleFileOptions::default()).unwrap();
            } else {
                zip.start_file(*name, SimpleFileOptions::default()).unwrap();
                let body: Vec<u8> = (0..*size).map(|i| (i % 251) as u8).collect();
                zip.write_all(&body).unwrap();
            }
        }
        zip.finish().unwrap();
    }

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tern-consume-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    const FILES: &[(&str, usize)] = &[
        ("a.txt", 1000),
        ("sub/", 0),
        ("sub/b.bin", 50_000),
        ("sub/deep/c.txt", 7),
        ("d.bin", 300_000),
    ];

    #[test]
    fn unpacks_everything_and_deletes_the_zip() {
        let root = scratch("all");
        let zip = root.join("t.zip");
        make(&zip, FILES);
        let out = root.join("out");
        assert_eq!(extract_and_remove(&zip, &out).unwrap(), FILES.len());
        assert!(!zip.exists());
        for (name, size) in FILES.iter().filter(|(n, _)| !n.ends_with('/')) {
            assert_eq!(fs::metadata(out.join(name)).unwrap().len() as usize, *size);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn zip_stays_valid_and_shrinks_at_every_pause() {
        let root = scratch("steps");
        let zip = root.join("t.zip");
        make(&zip, FILES);
        let out = root.join("out");
        let mut size = fs::metadata(&zip).unwrap().len();
        let mut left = FILES.len();
        // batch of 0 flushes after every entry; limit 1 pauses after each.
        while left > 1 {
            assert_eq!(run(&zip, &out, 0, 1).unwrap(), 1);
            left -= 1;
            let now = fs::metadata(&zip).unwrap().len();
            assert!(now < size, "zip didn't shrink");
            size = now;
            let z = ZipArchive::new(fs::File::open(&zip).unwrap()).unwrap();
            assert_eq!(z.len(), left);
            // what's left must still read back correctly
            let mut z = z;
            for i in 0..z.len() {
                io::copy(&mut z.by_index(i).unwrap(), &mut io::sink()).unwrap();
            }
        }
        assert_eq!(run(&zip, &out, 0, 1).unwrap(), 1);
        assert!(!zip.exists());
        assert_eq!(fs::metadata(out.join("d.bin")).unwrap().len(), 300_000);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_clash_changes_nothing() {
        let root = scratch("clash");
        let zip = root.join("t.zip");
        make(&zip, FILES);
        let before = fs::read(&zip).unwrap();
        let out = root.join("out");
        fs::create_dir_all(out.join("sub")).unwrap();
        fs::write(out.join("sub/b.bin"), b"mine").unwrap();
        assert!(extract_and_remove(&zip, &out).is_err());
        assert_eq!(fs::read(&zip).unwrap(), before);
        assert_eq!(fs::read(out.join("sub/b.bin")).unwrap(), b"mine");
        assert!(!out.join("d.bin").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn copes_with_padding_after_the_end_record() {
        let root = scratch("pad");
        let zip = root.join("t.zip");
        make(&zip, FILES);
        let mut f = fs::OpenOptions::new().append(true).open(&zip).unwrap();
        f.write_all(&[0; 5000]).unwrap();
        drop(f);
        assert_eq!(extract_and_remove(&zip, &root.join("out")).unwrap(), FILES.len());
        assert!(!zip.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn keeps_the_archive_comment() {
        let root = scratch("comment");
        let zip = root.join("t.zip");
        let mut w = zip::ZipWriter::new(fs::File::create(&zip).unwrap());
        w.set_comment("keep me").unwrap();
        for n in ["x.txt", "y.txt"] {
            w.start_file(n, SimpleFileOptions::default()).unwrap();
            w.write_all(&[7; 5000]).unwrap();
        }
        w.finish().unwrap();
        run(&zip, &root.join("out"), 0, 1).unwrap();
        let z = ZipArchive::new(fs::File::open(&zip).unwrap()).unwrap();
        assert_eq!(z.comment(), b"keep me");
        fs::remove_dir_all(root).unwrap();
    }
}
