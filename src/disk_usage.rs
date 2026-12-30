//! Size of each server folder, measured in background threads. The UI never
//! waits for it: `tick` starts a measurement when one is due, `drain` picks up
//! finished ones. A server is measured at most once a minute and never twice at once.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard, OnceLock,
        mpsc::{Receiver, Sender, channel},
    },
    time::{Duration, Instant},
};

use crate::models::ServerId;

const EVERY: Duration = Duration::from_secs(60);

struct State {
    tx: Sender<(ServerId, u64)>,
    rx: Receiver<(ServerId, u64)>,
    last: HashMap<ServerId, Instant>,
    busy: HashSet<ServerId>,
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();

fn state() -> MutexGuard<'static, State> {
    STATE
        .get_or_init(|| {
            let (tx, rx) = channel();
            Mutex::new(State {
                tx,
                rx,
                last: HashMap::new(),
                busy: HashSet::new(),
            })
        })
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Starts a measurement for every server whose folder is due. Returns at once.
pub fn tick(servers: &[(ServerId, PathBuf)]) {
    let mut st = state();
    for (id, dir) in servers {
        let due = st.last.get(id).is_none_or(|at| at.elapsed() >= EVERY);
        if !due || st.busy.contains(id) {
            continue;
        }
        st.last.insert(id.clone(), Instant::now());
        st.busy.insert(id.clone());
        let tx = st.tx.clone();
        let (id, dir) = (id.clone(), dir.clone());
        std::thread::spawn(move || {
            let bytes = folder_size(&dir);
            let _ = tx.send((id, bytes));
        });
    }
}

/// Finished measurements since the last call: (server, bytes).
pub fn drain() -> Vec<(ServerId, u64)> {
    let mut st = state();
    let mut done = Vec::new();
    while let Ok((id, bytes)) = st.rx.try_recv() {
        st.busy.remove(&id);
        done.push((id, bytes));
    }
    done
}

/// Total size of all files under `root`. Symbolic links are not followed.
pub fn folder_size(root: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.path().symlink_metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(entry.path());
            } else if meta.is_file() {
                total += meta.len();
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::folder_size;

    #[test]
    fn sums_nested_files_and_ignores_missing_folders() {
        let root = std::env::temp_dir().join(format!("aether-disk-test-{}", std::process::id()));
        let nested = root.join("world").join("region");
        std::fs::create_dir_all(&nested).expect("dirs");
        std::fs::write(root.join("server.jar"), vec![0u8; 100]).expect("file");
        std::fs::write(nested.join("r.0.0.mca"), vec![0u8; 50]).expect("file");
        assert_eq!(folder_size(&root), 150);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(folder_size(&root), 0);
    }
}
