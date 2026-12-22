//! Earlier versions of a document, for undo. An edit usually changes a few kilobytes of a file that
//! may hold many megabytes of pictures, so versions are cut into pieces and equal pieces kept once.
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Weak};

pub struct Version(Vec<Arc<[u8]>>);
impl Version {
    pub fn bytes(&self) -> Vec<u8> {
        self.0.iter().flat_map(|p| p.iter().copied()).collect()
    }
}
#[derive(Default)]
pub struct Store {
    known: HashMap<u64, Weak<[u8]>>,
}
/// Pieces end where the bytes themselves say so, and so line up again after something is inserted.
fn cut(d: &[u8]) -> usize {
    const LEAST: usize = 4 << 10;
    const MOST: usize = 128 << 10;
    let mut h = 0u64;
    for (i, b) in d.iter().enumerate().take(MOST).skip(LEAST - 64) {
        h = (h << 1).wrapping_add((*b as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        if i >= LEAST && h >> 50 == 0 {
            return i + 1;
        }
    }
    d.len().min(MOST)
}
impl Store {
    pub fn keep(&mut self, mut d: &[u8]) -> Version {
        if self.known.len() > 1 << 14 {
            self.known.retain(|_, w| w.strong_count() > 0);
        }
        let mut v = vec![];
        while !d.is_empty() {
            let (a, rest) = d.split_at(cut(d));
            d = rest;
            let mut h = DefaultHasher::new();
            a.hash(&mut h);
            let k = h.finish();
            let old = self.known.get(&k).and_then(Weak::upgrade).filter(|o| **o == *a);
            v.push(old.unwrap_or_else(|| {
                let n: Arc<[u8]> = a.into();
                self.known.insert(k, Arc::downgrade(&n));
                n
            }));
        }
        Version(v)
    }
}
/// Memory these versions take together
pub fn size<'a>(v: impl Iterator<Item = &'a Version>) -> usize {
    let mut seen = std::collections::HashSet::new();
    v.flat_map(|v| &v.0).filter(|p| seen.insert(p.as_ptr())).map(|p| p.len()).sum()
}
/// Hand memory that is no longer used back to the system, which Linux otherwise puts off.
pub fn give_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        unsafe { malloc_trim(0) };
    }
}
