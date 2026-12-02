//! Results the build can reuse from the previous one: highlighted code blocks,
//! QR codes, and which preview card each `og/` image already holds. Each is a
//! pure function of its input, and computing them is most of what a cold build
//! spends (compiling syntect's grammars dominates), so they're kept in
//! `target/site-cache/memo.bin` between builds.
//!
//! The file starts with a fingerprint of the generator binary, so rebuilding
//! the generator (new syntect, new theme classes) throws the whole cache away
//! instead of serving stale markup. Only entries a build used are written back.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, RwLock};
use std::time::UNIX_EPOCH;

use anyhow::Result;

/// `(kind, input)` -> (output, used by this build).
type Entries = HashMap<(String, String), (String, AtomicBool)>;

static ENTRIES: LazyLock<RwLock<Entries>> = LazyLock::new(RwLock::default);
static DIRTY: AtomicBool = AtomicBool::new(false);

/// The cached output for `(kind, input)`, or `compute`'s, which is then cached.
pub fn get_or_insert(kind: &str, input: &str, compute: impl FnOnce() -> String) -> String {
    try_get_or_insert(kind, input, || Ok(compute())).expect("infallible")
}

pub fn try_get_or_insert(kind: &str, input: &str, compute: impl FnOnce() -> Result<String>) -> Result<String> {
    let key = (kind.to_string(), input.to_string());
    if let Some((output, used)) = ENTRIES.read().unwrap().get(&key) {
        used.store(true, Ordering::Relaxed);
        return Ok(output.clone());
    }
    let output = compute()?;
    ENTRIES.write().unwrap().insert(key, (output.clone(), AtomicBool::new(true)));
    DIRTY.store(true, Ordering::Relaxed);
    Ok(output)
}

pub fn contains(kind: &str, input: &str) -> bool {
    ENTRIES.read().unwrap().contains_key(&(kind.to_string(), input.to_string()))
}

/// Replace the in-memory cache with the file at `path`. A missing, stale or
/// unreadable file just means a cold build.
pub fn load(path: &Path) {
    let mut entries = Entries::new();
    if let Ok(bytes) = fs::read(path) {
        let mut fields = Fields(&bytes);
        if fields.next() == Some(fingerprint().as_bytes()) {
            let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
            while let (Some(kind), Some(input), Some(output)) = (fields.next(), fields.next(), fields.next()) {
                entries.insert((text(kind), text(input)), (text(output), AtomicBool::new(false)));
            }
        }
    }
    *ENTRIES.write().unwrap() = entries;
    DIRTY.store(false, Ordering::Relaxed);
}

/// Write back the entries this build used, if it computed anything new or left anything unused.
pub fn save(path: &Path) -> Result<()> {
    let entries = ENTRIES.read().unwrap();
    let all_used = entries.values().all(|(_, used)| used.load(Ordering::Relaxed));
    if !DIRTY.swap(false, Ordering::Relaxed) && all_used {
        return Ok(());
    }
    let mut buf = Vec::new();
    let mut field = |b: &[u8]| {
        buf.extend_from_slice(&(b.len() as u32).to_le_bytes());
        buf.extend_from_slice(b);
    };
    field(fingerprint().as_bytes());
    for ((kind, input), (output, _)) in entries.iter().filter(|(_, (_, used))| used.load(Ordering::Relaxed)) {
        field(kind.as_bytes());
        field(input.as_bytes());
        field(output.as_bytes());
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, buf)?;
    Ok(())
}

fn fingerprint() -> String {
    let exe = std::env::current_exe().and_then(fs::metadata);
    let stamp = exe.as_ref().ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok());
    format!("site-memo-v1 {} {}", exe.map_or(0, |m| m.len()), stamp.map_or(0, |d| d.as_nanos()))
}

/// Length-prefixed fields of the cache file.
struct Fields<'a>(&'a [u8]);

impl<'a> Iterator for Fields<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<&'a [u8]> {
        let len = u32::from_le_bytes(self.0.get(..4)?.try_into().ok()?) as usize;
        let field = self.0.get(4..4 + len)?;
        self.0 = &self.0[4 + len..];
        Some(field)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_drops_unused_entries() {
        let path = std::env::temp_dir().join(format!("site-memo-{}.bin", std::process::id()));
        load(&path);
        assert_eq!(get_or_insert("k", "a", || "A".into()), "A");
        assert_eq!(get_or_insert("k", "b", || "B".into()), "B");
        save(&path).unwrap();

        load(&path);
        assert!(contains("k", "a") && contains("k", "b"));
        assert_eq!(get_or_insert("k", "a", || unreachable!()), "A");
        save(&path).unwrap(); // "b" went unused this time

        load(&path);
        assert!(contains("k", "a") && !contains("k", "b"));
        fs::remove_file(&path).unwrap();
    }
}
