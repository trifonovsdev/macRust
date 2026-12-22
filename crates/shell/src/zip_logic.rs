//! Writes the ZIP archives of the Finder's "Compress". Names are UTF-8 (flag
//! bit 11), so Cyrillic ones survive in Explorer, 7-Zip and macOS alike.
//! Files that may pass 4 GB get ZIP64 records.

use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use flate2::{Compression, Crc, write::DeflateEncoder};

const UTF8: u16 = 1 << 11;
const STORED: u16 = 0;
const DEFLATED: u16 = 8;
const MAX32: u64 = u32::MAX as u64;
/// Declared size from which an entry reserves room for 64-bit sizes: deflate
/// can grow data a little, and a file can grow while it is read.
const ZIP64_FROM: u64 = 0xF000_0000;

/// One thing to store: where it is, and its name in the archive.
pub struct Item {
    pub path: PathBuf,
    pub name: String,
    pub dir: bool,
    pub len: u64,
}

/// Everything under `roots`, folders before what they hold. Links are left
/// out: they can lead back into the folder that holds them.
pub fn collect(roots: &[PathBuf], cancelled: &mut dyn FnMut() -> bool) -> io::Result<Vec<Item>> {
    let mut out = Vec::new();
    let mut todo: Vec<(PathBuf, String)> = roots
        .iter()
        .rev()
        .filter_map(|p| Some((p.clone(), p.file_name()?.to_string_lossy().into_owned())))
        .collect();
    while let Some((path, name)) = todo.pop() {
        if cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let m = std::fs::symlink_metadata(&path)?;
        if m.file_type().is_symlink() {
            continue;
        }
        if m.is_dir() {
            let mut inside: Vec<_> = std::fs::read_dir(&path)?.collect::<io::Result<_>>()?;
            inside.sort_by_key(|e| std::cmp::Reverse(e.file_name()));
            for e in inside {
                todo.push((e.path(), format!("{name}/{}", e.file_name().to_string_lossy())));
            }
            out.push(Item { path, name: format!("{name}/"), dir: true, len: 0 });
        } else {
            out.push(Item { path, name, dir: false, len: m.len() });
        }
    }
    Ok(out)
}

struct Written {
    name: String,
    dir: bool,
    method: u16,
    crc: u32,
    packed: u64,
    len: u64,
    at: u64,
    stamp: (u16, u16),
}

/// MS-DOS time and date of a local wall-clock time.
pub fn dos_stamp(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> (u16, u16) {
    if !(1980..=2107).contains(&y) {
        return (0, 0x21); // 1980-01-01
    }
    (((h << 11) | (mi << 5) | (s / 2)) as u16, (((y - 1980) as u32) << 9 | (mo << 5) | d) as u16)
}

struct Le(Vec<u8>);

impl Le {
    fn u16(mut self, v: u16) -> Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn u32(mut self, v: u32) -> Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn u64(mut self, v: u64) -> Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn stamp(self, (t, d): (u16, u16)) -> Self {
        self.u16(t).u16(d)
    }
}

fn local_header(e: &Written, wide: bool) -> Vec<u8> {
    let sizes = |v: u64| if wide { u32::MAX } else { v as u32 };
    let mut h = Le(Vec::new())
        .u32(0x0403_4B50)
        .u16(if wide { 45 } else { 20 })
        .u16(UTF8)
        .u16(e.method)
        .stamp(e.stamp)
        .u32(e.crc)
        .u32(sizes(e.packed))
        .u32(sizes(e.len))
        .u16(e.name.len() as u16)
        .u16(if wide { 20 } else { 0 });
    h.0.extend(e.name.as_bytes());
    if wide {
        h = h.u16(1).u16(16).u64(e.len).u64(e.packed);
    }
    h.0
}

fn central_header(e: &Written) -> Vec<u8> {
    let over = |v: u64| v >= MAX32;
    let mut extra = Le(Vec::new());
    for v in [e.len, e.packed, e.at] {
        if over(v) {
            extra = extra.u64(v);
        }
    }
    let low = |v: u64| if over(v) { u32::MAX } else { v as u32 };
    let extra_len = if extra.0.is_empty() { 0 } else { extra.0.len() as u16 + 4 };
    let need = if extra_len > 0 { 45 } else { 20 };
    let mut h = Le(Vec::new())
        .u32(0x0201_4B50)
        .u16(need)
        .u16(need)
        .u16(UTF8)
        .u16(e.method)
        .stamp(e.stamp)
        .u32(e.crc)
        .u32(low(e.packed))
        .u32(low(e.len))
        .u16(e.name.len() as u16)
        .u16(extra_len)
        .u16(0)
        .u16(0)
        .u16(0)
        .u32(if e.dir { 0x10 } else { 0x20 })
        .u32(low(e.at));
    h.0.extend(e.name.as_bytes());
    if extra_len > 0 {
        h = h.u16(1).u16(extra.0.len() as u16);
        h.0.extend(extra.0);
    }
    h.0
}

/// Counts what goes through, for the sizes in the headers.
struct Counted<W> {
    inner: W,
    n: u64,
}

impl<W: Write> Write for Counted<W> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(b)?;
        self.n += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Writes `items` to `out`. `progress` gets the bytes read so far and stops
/// the work by returning false (`ErrorKind::Interrupted`).
pub fn write(
    out: File,
    items: &[Item],
    stamp: impl Fn(&Path) -> (u16, u16),
    progress: &mut dyn FnMut(u64) -> bool,
) -> io::Result<File> {
    let mut w = BufWriter::with_capacity(1 << 18, out);
    let mut done: Vec<Written> = Vec::with_capacity(items.len());
    let mut at = 0u64;
    let mut read = 0u64;
    let mut buf = vec![0u8; 1 << 17];
    for it in items {
        if it.name.len() > u16::MAX as usize {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "name too long"));
        }
        let method = if it.dir || it.len == 0 { STORED } else { DEFLATED };
        let mut e = Written { name: it.name.clone(), dir: it.dir, method, crc: 0, packed: 0, len: 0, at, stamp: stamp(&it.path) };
        let wide = it.len >= ZIP64_FROM;
        w.write_all(&local_header(&e, wide))?;
        if method == DEFLATED {
            let mut file = File::open(&it.path)?;
            let mut crc = Crc::new();
            let mut z = DeflateEncoder::new(Counted { inner: &mut w, n: 0 }, Compression::default());
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                crc.update(&buf[..n]);
                z.write_all(&buf[..n])?;
                e.len += n as u64;
                read += n as u64;
                if !progress(read) {
                    return Err(io::ErrorKind::Interrupted.into());
                }
            }
            e.packed = z.finish()?.n;
            e.crc = crc.sum();
            if !wide && (e.len >= MAX32 || e.packed >= MAX32) {
                return Err(io::Error::other("the file grew while it was read"));
            }
            // The sizes were not known when the header went out.
            w.seek(SeekFrom::Start(at))?;
            w.write_all(&local_header(&e, wide))?;
            w.seek(SeekFrom::End(0))?;
        } else if !progress(read) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        at = w.stream_position()?;
        done.push(e);
    }
    let start = at;
    for e in &done {
        w.write_all(&central_header(e))?;
    }
    let end = w.stream_position()?;
    let (n, size) = (done.len() as u64, end - start);
    if n >= u16::MAX as u64 || start >= MAX32 || size >= MAX32 {
        let tail = Le(Vec::new())
            .u32(0x0606_4B50)
            .u64(44)
            .u16(45)
            .u16(45)
            .u32(0)
            .u32(0)
            .u64(n)
            .u64(n)
            .u64(size)
            .u64(start)
            .u32(0x0706_4B50)
            .u32(0)
            .u64(end)
            .u32(1);
        w.write_all(&tail.0)?;
    }
    let short = |v: u64| v.min(u16::MAX as u64) as u16;
    let tail = Le(Vec::new())
        .u32(0x0605_4B50)
        .u16(0)
        .u16(0)
        .u16(short(n))
        .u16(short(n))
        .u32(size.min(MAX32) as u32)
        .u32(start.min(MAX32) as u32)
        .u16(0);
    w.write_all(&tail.0)?;
    w.into_inner().map_err(|e| e.into_error())
}

/// macOS' name for the archive: "photo.png.zip", "Archive.zip", then "Archive 2.zip".
pub fn archive_name(names: &[&str], several: &str, taken: impl Fn(&str) -> bool) -> String {
    let stem = if let [one] = names { one } else { several };
    let first = format!("{stem}.zip");
    if !taken(&first) {
        return first;
    }
    (2..10_000).map(|i| format!("{stem} {i}.zip")).find(|n| !taken(n)).unwrap_or(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("macrust-zip-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn u16_at(b: &[u8], i: usize) -> usize {
        u16::from_le_bytes([b[i], b[i + 1]]) as usize
    }
    fn u32_at(b: &[u8], i: usize) -> usize {
        u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as usize
    }

    /// Reads the archive back through its central directory, as an unpacker does.
    fn unpack(b: &[u8]) -> Vec<(String, Vec<u8>)> {
        let end = b.len() - 22;
        assert_eq!(u32_at(b, end), 0x0605_4B50);
        let mut at = u32_at(b, end + 16);
        let mut out = Vec::new();
        for _ in 0..u16_at(b, end + 10) {
            assert_eq!(u32_at(b, at), 0x0201_4B50);
            let (method, crc, packed, len) = (u16_at(b, at + 10), u32_at(b, at + 16), u32_at(b, at + 20), u32_at(b, at + 24));
            let n = u16_at(b, at + 28);
            let name = String::from_utf8(b[at + 46..at + 46 + n].to_vec()).unwrap();
            let local = u32_at(b, at + 42);
            assert_eq!(u32_at(b, local), 0x0403_4B50);
            // The patched local header says the same as the directory.
            assert_eq!((u32_at(b, local + 14), u32_at(b, local + 18), u32_at(b, local + 22)), (crc, packed, len));
            let from = local + 30 + u16_at(b, local + 26) + u16_at(b, local + 28);
            let raw = &b[from..from + packed];
            let mut data = Vec::new();
            if method == 8 {
                flate2::read::DeflateDecoder::new(raw).read_to_end(&mut data).unwrap();
            } else {
                data.extend_from_slice(raw);
            }
            let mut c = Crc::new();
            c.update(&data);
            assert_eq!((data.len(), c.sum() as usize), (len, crc), "{name}");
            out.push((name, data));
            at += 46 + n + u16_at(b, at + 30);
        }
        assert_eq!(at, end);
        out
    }

    #[test]
    fn a_folder_comes_back_as_it_went_in() {
        let d = dir("round");
        let root = d.join("Отчёт");
        std::fs::create_dir_all(root.join("пусто")).unwrap();
        let big: Vec<u8> = (0..400_000u32).map(|i| (i * 7 % 251) as u8).collect();
        std::fs::write(root.join("данные.bin"), &big).unwrap();
        std::fs::write(root.join("empty.txt"), b"").unwrap();
        let items = collect(&[root], &mut || false).unwrap();
        let mut seen = 0;
        let f = File::create(d.join("a.zip")).unwrap();
        write(f, &items, |_| dos_stamp(2026, 12, 22, 10, 30, 5), &mut |n| {
            seen = n;
            true
        })
        .unwrap();
        let got = unpack(&std::fs::read(d.join("a.zip")).unwrap());
        let names: Vec<&str> = got.iter().map(|g| g.0.as_str()).collect();
        assert_eq!(names, ["Отчёт/", "Отчёт/empty.txt", "Отчёт/данные.bin", "Отчёт/пусто/"]);
        assert_eq!(got[2].1, big);
        assert_eq!(seen, big.len() as u64);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn cancelling_stops_at_once() {
        let d = dir("cancel");
        std::fs::write(d.join("x"), vec![1u8; 1 << 20]).unwrap();
        let items = collect(&[d.join("x")], &mut || false).unwrap();
        let mut calls = 0;
        let r = write(File::create(d.join("a.zip")).unwrap(), &items, |_| (0, 0x21), &mut |_| {
            calls += 1;
            false
        });
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(calls, 1);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn large_entries_carry_their_sizes_in_zip64_fields() {
        let e = Written {
            name: "a".into(),
            dir: false,
            method: DEFLATED,
            crc: 1,
            packed: 5 << 30,
            len: 6 << 30,
            at: 7 << 30,
            stamp: (0, 0x21),
        };
        let c = central_header(&e);
        assert_eq!((u32_at(&c, 20), u32_at(&c, 24), u32_at(&c, 42)), (u32::MAX as usize, u32::MAX as usize, u32::MAX as usize));
        let x = 46 + 1;
        assert_eq!((u16_at(&c, x), u16_at(&c, x + 2)), (1, 24));
        assert_eq!(u64::from_le_bytes(c[x + 4..x + 12].try_into().unwrap()), 6 << 30);
        let l = local_header(&e, true);
        assert_eq!(l.len(), 30 + 1 + 20);
    }

    #[test]
    fn names_like_macos() {
        assert_eq!(archive_name(&["photo.png"], "Archive", |_| false), "photo.png.zip");
        assert_eq!(archive_name(&["a", "b"], "Archive", |n| n == "Archive.zip"), "Archive 2.zip");
        assert_eq!(dos_stamp(2026, 12, 22, 10, 30, 5), (10 << 11 | 30 << 5 | 2, 46 << 9 | 12 << 5 | 22));
        assert_eq!(dos_stamp(1970, 1, 1, 0, 0, 0), (0, 0x21));
    }
}
