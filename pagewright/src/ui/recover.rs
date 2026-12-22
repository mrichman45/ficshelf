//! Unsaved work is copied aside every so often, so that a crash or power cut loses little.
use super::doc::DocView;
use crate::surgery;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};

const EVERY: f64 = 30.;

#[derive(Serialize, Deserialize, Clone)]
pub struct Lost {
    pub title: String,
    pub path: Option<PathBuf>,
    /// The saved copy, filled in when it is found again
    #[serde(skip)]
    pub copy: PathBuf,
}
impl Lost {
    /// It is open again (or not wanted): forget the copy.
    pub fn forget(&self) {
        let _ = std::fs::remove_file(&self.copy);
        let _ = std::fs::remove_file(self.copy.with_extension("json"));
        if let Some(d) = self.copy.parent() {
            tidy(d);
        }
    }
}
/// Remove a session's folder once nothing is left in it.
fn tidy(dir: &Path) {
    let left = std::fs::read_dir(dir).map(|d| d.flatten().any(|e| e.file_name() != "lock")).unwrap_or(true);
    if !left {
        let _ = std::fs::remove_file(dir.join("lock"));
        let _ = std::fs::remove_dir(dir);
    }
}

enum Do {
    Write(u64, Arc<Vec<u8>>, Option<String>, bool, Lost),
    Remove(u64),
}
pub struct Recovery {
    dir: PathBuf,
    lock: Option<File>,
    tx: Option<mpsc::Sender<Do>>,
    worker: Option<std::thread::JoinHandle<()>>,
    /// What was last written for each document
    kept: HashMap<u64, usize>,
    next: f64,
}
impl Recovery {
    /// Start a session, and report what earlier ones left behind.
    pub fn start(root: &Path) -> (Recovery, Vec<Lost>) {
        let mut lost = vec![];
        for d in std::fs::read_dir(root).into_iter().flatten().flatten().map(|d| d.path()).filter(|d| d.is_dir()) {
            // Another window still running holds its lock.
            let free = match File::options().write(true).open(d.join("lock")) {
                Ok(f) => f.try_lock().is_ok(),
                Err(_) => true,
            };
            if !free {
                continue;
            }
            for f in std::fs::read_dir(&d).into_iter().flatten().flatten().map(|f| f.path()).filter(|f| f.extension().is_some_and(|e| e == "json")) {
                let copy = f.with_extension("pdf");
                if let (Some(l), true) = (std::fs::read(&f).ok().and_then(|b| serde_json::from_slice::<Lost>(&b).ok()), copy.exists()) {
                    lost.push(Lost { copy, ..l });
                }
            }
            tidy(&d);
        }
        let dir = root.join(format!("{}-{:08x}", std::process::id(), rand::random::<u32>()));
        let (tx, rx) = mpsc::channel::<Do>();
        let home = dir.clone();
        let worker = std::thread::spawn(move || {
            for job in rx {
                let name = |id: u64| home.join(format!("{id}.pdf"));
                match job {
                    Do::Write(id, data, password, purge, info) => {
                        let mut v = std::borrow::Cow::Borrowed(&*data);
                        if purge {
                            match surgery::purge_deleted(&v) {
                                Ok(p) => v = std::borrow::Cow::Owned(p),
                                Err(_) => continue,
                            }
                        }
                        // Never leave a readable copy of a locked file around.
                        if let Some(p) = password {
                            match surgery::encrypt(&v, &p) {
                                Ok(p) => v = std::borrow::Cow::Owned(p),
                                Err(_) => continue,
                            }
                        }
                        if crate::tools::write_atomic(&name(id), &v).is_ok() {
                            let _ = std::fs::write(name(id).with_extension("json"), serde_json::to_vec(&info).unwrap_or_default());
                        }
                    }
                    Do::Remove(id) => {
                        let _ = std::fs::remove_file(name(id));
                        let _ = std::fs::remove_file(name(id).with_extension("json"));
                    }
                }
            }
        });
        (Recovery { dir, lock: None, tx: Some(tx), worker: Some(worker), kept: HashMap::new(), next: 0. }, lost)
    }
    fn send(&self, d: Do) {
        if let Some(t) = &self.tx {
            let _ = t.send(d);
        }
    }
    /// Call often: drops copies no longer needed at once, writes new ones now and then.
    pub fn sync(&mut self, docs: &[DocView], time: f64) {
        let gone: Vec<u64> = self.kept.keys().copied().filter(|k| !docs.iter().any(|d| d.id == *k && d.dirty)).collect();
        for id in gone {
            self.kept.remove(&id);
            self.send(Do::Remove(id));
        }
        if time < self.next {
            return;
        }
        self.next = time + EVERY;
        for d in docs.iter().filter(|d| d.dirty && !d.read_only) {
            let v = d.version();
            if self.kept.get(&d.id) == Some(&v) {
                continue;
            }
            if self.lock.is_none() {
                let _ = std::fs::create_dir_all(&self.dir);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700));
                }
                self.lock = File::create(self.dir.join("lock")).ok().filter(|f| f.try_lock().is_ok());
                if self.lock.is_none() {
                    return;
                }
            }
            self.kept.insert(d.id, v);
            self.send(Do::Write(d.id, d.data().clone(), d.password.clone(), d.purges(), Lost { title: d.title.clone(), path: d.path.clone(), copy: PathBuf::new() }));
        }
    }
    /// Write again right away.
    pub fn hurry(&mut self) {
        self.next = 0.;
    }
}
impl Drop for Recovery {
    /// Copies of work that was never saved stay for next time.
    fn drop(&mut self) {
        self.tx = None;
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
        self.lock = None;
        tidy(&self.dir);
    }
}
