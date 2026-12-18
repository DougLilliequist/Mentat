//! The other git worktrees of the linked project. Agents often work in one of their own, so the change a person waits for may
//! be in a sibling folder, not in the one on screen. Only reads: `git worktree list` and file times.

use notify::{RecursiveMode, Watcher};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// How long a worktree counts as just changed.
pub const FRESH: Duration = Duration::from_secs(10 * 60);
/// How often the list is read again.
const EVERY: Duration = Duration::from_secs(15);
/// A change in a worktree that was this long without one starts a stretch of work there.
pub const QUIET: Duration = Duration::from_secs(2 * 60);

/// Work that starts in one worktree: its first changed source files after `QUIET`.
#[derive(Clone, Debug, PartialEq)]
pub struct Work {
    /// The worktree, as `root_of` would give it.
    pub tree: PathBuf,
    /// Relative, with `/`.
    pub files: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Worktree {
    pub path: PathBuf,
    pub branch: Option<String>,
    /// When a file in it last changed, or was moved.
    pub changed: Option<SystemTime>,
    pub fresh: bool,
}

impl Worktree {
    /// Its folder name, without what it shares with the main one: `dgpu-structview` next to `dgpu` is `structview`.
    pub fn short(&self, main: &Path) -> String {
        let name = self.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let base = main.file_name().unwrap_or_default().to_string_lossy();
        let cut = name.strip_prefix(base.as_ref()).map(|r| r.trim_start_matches(['-', '_', '.'])).filter(|r| !r.is_empty());
        cut.map_or(name.clone(), str::to_string)
    }

    pub fn branch_name(&self) -> &str {
        self.branch.as_deref().unwrap_or("detached")
    }

    /// Its branch and where it is.
    pub fn tip(&self) -> String {
        format!("{}\n{}", self.branch_name(), self.path.display())
    }
}

/// The main worktree of `root`, when `root` is a worktree beside it: its `.git` is a file that points into
/// `<main>/.git/worktrees/<name>`. Known at once, while the list is still being read.
pub fn main_of(root: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(root.join(".git")).ok()?;
    let dir = root.join(text.strip_prefix("gitdir:")?.trim());
    let git = dir.parent().filter(|w| w.file_name().is_some_and(|n| n == "worktrees"))?.parent()?;
    git.file_name().is_some_and(|n| n == ".git").then(|| git.parent()).flatten().map(Path::to_path_buf)
}

/// Every worktree of the repository `root` belongs to, the main one first. Empty when it isn't one, or git isn't there.
pub fn list(root: &Path) -> Vec<Worktree> {
    let Ok(out) = std::process::Command::new("git").arg("-C").arg(root).args(["worktree", "list", "--porcelain"]).output() else {
        return vec![];
    };
    if !out.status.success() {
        return vec![];
    }
    parse(&String::from_utf8_lossy(&out.stdout))
}

fn parse(text: &str) -> Vec<Worktree> {
    let mut all = vec![];
    for block in text.split("\n\n") {
        let mut path = None;
        let mut branch = None;
        let mut gone = false;
        for line in block.lines() {
            if let Some(p) = line.strip_prefix("worktree ") {
                path = Some(PathBuf::from(p));
            } else if let Some(b) = line.strip_prefix("branch ") {
                branch = Some(b.trim_start_matches("refs/heads/").to_string());
            } else if line.starts_with("prunable") || line == "bare" {
                gone = true;
            }
        }
        if let Some(path) = path.filter(|p| !gone && p.is_dir()) {
            all.push(Worktree { path, branch, changed: None, fresh: false });
        }
    }
    all
}

/// The newest change under `dir`: files and folders, so a move counts too. Ignored files (builds, node_modules) don't.
fn last_change(dir: &Path) -> Option<SystemTime> {
    ignore::WalkBuilder::new(dir)
        .hidden(true)
        .max_depth(Some(12))
        .build()
        .filter_map(Result::ok)
        .filter_map(|e| e.metadata().ok())
        .filter_map(|m| m.modified().ok())
        .max()
}

/// Reads the worktrees of `root` now, then again every few seconds, until the handle is dropped.
/// `wake` is called only when what the lists show changes: the project menu, and the list beside the terminal.
pub struct Watch {
    pub list: Arc<Mutex<Vec<Worktree>>>,
    /// Work seen since the window last took it.
    pub work: Arc<Mutex<Vec<Work>>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub fn watch(root: &Path, wake: impl Fn() + Send + 'static) -> Watch {
    let list: Arc<Mutex<Vec<Worktree>>> = Arc::default();
    let work: Arc<Mutex<Vec<Work>>> = Arc::default();
    let stop = Arc::new(AtomicBool::new(false));
    let (root, out, found, done) = (root.to_path_buf(), list.clone(), work.clone(), stop.clone());
    std::thread::spawn(move || {
        // Each worktree is watched as well: the list is read now and then, but work is seen as it happens.
        let (tx, changed) = channel::<PathBuf>();
        let mut watchers: HashMap<PathBuf, (PathBuf, notify::RecommendedWatcher)> = HashMap::new();
        let mut last: HashMap<PathBuf, Instant> = HashMap::new();
        let mut next = Instant::now();
        while !done.load(Ordering::Relaxed) {
            if Instant::now() >= next {
                next = Instant::now() + EVERY;
                let mut now = self::list(&root);
                // One worktree alone is the project itself: nothing to show.
                if now.len() > 1 {
                    let at = SystemTime::now();
                    for w in &mut now {
                        w.changed = last_change(&w.path);
                        w.fresh = w.changed.is_some_and(|c| at.duration_since(c).unwrap_or_default() < FRESH);
                    }
                } else {
                    now.clear();
                }
                watchers.retain(|p, _| now.iter().any(|w| w.path == *p));
                for w in &now {
                    if !watchers.contains_key(&w.path) {
                        let tx = tx.clone();
                        let watcher = notify::recommended_watcher(move |e: notify::Result<notify::Event>| {
                            if let Ok(e) = e
                                && !e.kind.is_access()
                            {
                                e.paths.into_iter().for_each(|p| drop(tx.send(p)));
                            }
                        });
                        if let Ok(mut watcher) = watcher
                            && watcher.watch(&w.path, RecursiveMode::Recursive).is_ok()
                        {
                            // Events may name the folder as the system sees it.
                            let real = w.path.canonicalize().unwrap_or(w.path.clone());
                            watchers.insert(w.path.clone(), (real, watcher));
                        }
                    }
                }
                let shown = |l: &[Worktree]| l.iter().map(|w| (w.path.clone(), w.branch.clone(), w.fresh)).collect::<Vec<_>>();
                let news = {
                    let mut l = out.lock().unwrap();
                    let news = shown(&l) != shown(&now);
                    *l = now;
                    news
                };
                if news {
                    wake();
                }
            }
            let first = match changed.recv_timeout(Duration::from_millis(250)) {
                Ok(p) => p,
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => continue,
            };
            // One save is several events, and a branch switch thousands.
            let mut paths = vec![first];
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(400)
                && let Ok(p) = changed.recv_timeout(Duration::from_millis(40))
            {
                paths.push(p);
            }
            let mut by_tree: HashMap<PathBuf, BTreeSet<String>> = HashMap::new();
            for p in &paths {
                // The deepest: a worktree may live inside another's folder.
                let tree = watchers
                    .iter()
                    .filter_map(|(path, (real, _))| p.strip_prefix(path).or_else(|_| p.strip_prefix(real)).ok().map(|rel| (real, rel)))
                    .min_by_key(|(_, rel)| rel.components().count());
                if let Some((real, rel)) = tree.filter(|(_, rel)| source(rel)) {
                    by_tree.entry(real.clone()).or_default().insert(rel.to_string_lossy().replace('\\', "/"));
                }
            }
            if by_tree.is_empty() {
                continue;
            }
            let mut news = false;
            {
                let mut l = out.lock().unwrap();
                for w in l.iter_mut().filter(|w| watchers.get(&w.path).is_some_and(|(real, _)| by_tree.contains_key(real))) {
                    news |= !w.fresh;
                    (w.changed, w.fresh) = (Some(SystemTime::now()), true);
                }
            }
            // Only the start of work is news; the saves after it only keep it going.
            let mut f = found.lock().unwrap();
            for (tree, files) in by_tree {
                if last.insert(tree.clone(), Instant::now()).is_none_or(|t| t.elapsed() > QUIET) {
                    f.push(Work { tree, files: files.into_iter().collect() });
                    news = true;
                }
            }
            drop(f);
            if news {
                wake();
            }
        }
    });
    Watch { list, work, stop }
}

/// A file Mentat reads, outside what is built, installed or hidden.
fn source(rel: &Path) -> bool {
    crate::lang::Lang::of(rel).is_some()
        && !rel.components().any(|c| {
            let c = c.as_os_str().to_string_lossy();
            c.starts_with('.') || crate::project::skipped(&c)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_porcelain_list() {
        let dir = std::env::temp_dir();
        let d = dir.to_string_lossy();
        let text = format!(
            "worktree {d}\nHEAD 4551b50\nbranch refs/heads/main\n\nworktree /nowhere/gone\nHEAD 1\nbranch refs/heads/x\nprunable gitdir file points to non-existent location\n\nworktree {d}\nHEAD 2\ndetached\n"
        );
        let l = parse(&text);
        assert_eq!(l.len(), 2, "{l:?}");
        assert_eq!(l[0].branch.as_deref(), Some("main"));
        assert_eq!(l[1].branch, None);
        let w = |p: &str| Worktree { path: p.into(), branch: None, changed: None, fresh: false };
        assert_eq!(w("/a/dgpu-structview").short(Path::new("/a/dgpu")), "structview");
        assert_eq!(w("/a/dgpu").short(Path::new("/a/dgpu")), "dgpu");
        assert_eq!(w("/a/other").short(Path::new("/a/dgpu")), "other");
    }

    /// `MENTAT_WORKTREES=~/some/repo cargo test --release worktree -- --nocapture`: what one pass costs there.
    #[test]
    fn one_pass() {
        let Ok(root) = std::env::var("MENTAT_WORKTREES") else { return };
        let t = std::time::Instant::now();
        let l = list(Path::new(&root));
        let listed = t.elapsed();
        for w in &l {
            let t = std::time::Instant::now();
            let c = last_change(&w.path);
            println!("{:>30} {:>6.1} ms  {:?}", w.path.display(), t.elapsed().as_secs_f64() * 1000.0, c.and_then(|c| c.elapsed().ok()).map(|d| d.as_secs() / 60));
        }
        println!("git worktree list: {:.1} ms, all: {:.1} ms", listed.as_secs_f64() * 1000.0, t.elapsed().as_secs_f64() * 1000.0);
    }

    /// A real repository with a second worktree, and a file moved in it.
    #[test]
    fn finds_the_sibling_that_changed() {
        let base = std::env::temp_dir().join(format!("mentat-wt-{}", std::process::id()));
        let main = base.join("proj");
        std::fs::create_dir_all(main.join("src/deep")).unwrap();
        std::fs::write(main.join("src/deep/a.js"), "export const a = 1;\n").unwrap();
        let git = |dir: &Path, args: &[&str]| {
            let ok = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().map(|o| o.status.success());
            assert!(ok.unwrap_or(false), "git {args:?}");
        };
        git(&main, &["init", "-q", "-b", "main"]);
        git(&main, &["-c", "user.name=t", "-c", "user.email=t@t", "add", "."]);
        git(&main, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "one"]);
        git(&main, &["worktree", "add", "-q", "-b", "side", "../proj-side"]);
        let side = base.join("proj-side");
        git(&side, &["mv", "src/deep/a.js", "src/a.js"]);
        let canon = |p: &Path| p.canonicalize().unwrap();
        assert_eq!(main_of(&side).map(|m| canon(&m)), Some(canon(&main)), "the sibling knows its main worktree");
        assert_eq!(main_of(&main), None, "the main one is no sibling");

        let woke = Arc::new(AtomicBool::new(false));
        let w = woke.clone();
        let watch = watch(&side, move || w.store(true, Ordering::Relaxed));
        for _ in 0..100 {
            if woke.load(Ordering::Relaxed) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let l = watch.list.lock().unwrap().clone();
        drop(watch);
        let _ = std::fs::remove_dir_all(&base);
        assert!(woke.load(Ordering::Relaxed), "never woke");
        assert_eq!(l.len(), 2, "{l:?}");
        assert!(l[0].path.ends_with("proj") && l[1].path.ends_with("proj-side"), "{l:?}");
        assert_eq!(l[1].branch.as_deref(), Some("side"));
        assert!(l.iter().all(|w| w.fresh), "just made, both are fresh: {l:?}");
        assert_eq!(l[1].short(&l[0].path), "side");
    }
}
