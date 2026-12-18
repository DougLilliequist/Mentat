//! The project on disk: scans it, watches it, and hands out a fresh graph
//! whenever something changed.

use crate::lang::{Facts, Lang, Problem, analyze_at};
use crate::resolve::{Config, Files, Graph, build, is_config, parse_checker};
use notify::{RecursiveMode, Watcher};
use rayon::prelude::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant, SystemTime};

const SKIP: &[&str] = &["node_modules", "target", "dist", "build", "out", "vendor", "__pycache__", "venv", "coverage"];
const MAX_BYTES: u64 = 1 << 20;

type Stamp = (SystemTime, u64);

pub struct Project {
    pub root: PathBuf,
    stamps: BTreeMap<String, Stamp>,
    files: Files,
    cfg: Config,
    pub checks: BTreeMap<String, Vec<Problem>>,
}

impl Project {
    pub fn new(root: &Path) -> Self {
        // Change events carry real paths, so the root must be one too.
        let root = root.canonicalize().unwrap_or(root.to_path_buf());
        Project { root, stamps: BTreeMap::new(), files: Files::new(), cfg: Config::default(), checks: BTreeMap::new() }
    }

    pub fn graph(&self) -> Graph {
        build(&self.root, &self.files, &self.cfg, &self.checks)
    }

    /// Rereads what changed since the last call. Returns whether anything did.
    pub fn refresh(&mut self) -> bool {
        self.refresh_with(&|_, _| {})
    }

    /// `progress` gets (done, total) from several threads at once.
    pub fn refresh_with(&mut self, progress: &(dyn Fn(usize, usize) + Sync)) -> bool {
        let walk = ignore::WalkBuilder::new(&self.root)
            .require_git(false)
            .filter_entry(|e| !(e.depth() > 0 && e.file_type().is_some_and(|t| t.is_dir()) && skipped(&e.file_name().to_string_lossy())))
            .build();
        let mut stamps = BTreeMap::new();
        let mut changed = false;
        let mut configs = vec![];
        let mut stale: Vec<(String, PathBuf, Lang)> = vec![];
        for e in walk.flatten() {
            let name = e.file_name().to_string_lossy();
            let config = is_config(&name);
            let lang = Lang::of(e.path()).filter(|_| !name.contains(".min."));
            if !e.file_type().is_some_and(|t| t.is_file()) || (lang.is_none() && !config) {
                continue;
            }
            let (Ok(meta), Ok(rel)) = (e.metadata(), e.path().strip_prefix(&self.root)) else { continue };
            if meta.len() > MAX_BYTES {
                continue;
            }
            let rel = rel.to_string_lossy().replace('\\', "/");
            if config {
                configs.push((rel.clone(), e.path().to_path_buf()));
            }
            let stamp = (meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), meta.len());
            if self.stamps.get(&rel) != Some(&stamp) {
                changed = true;
                stale.extend(lang.map(|l| (rel.clone(), e.path().to_path_buf(), l)));
            }
            stamps.insert(rel, stamp);
        }
        let (done, total) = (AtomicUsize::new(0), stale.len());
        let read: Vec<(String, Option<Facts>)> = stale
            .into_par_iter()
            .map(|(rel, path, lang)| {
                // Unreadable means gone between the walk and now: the next change event settles it.
                let facts = std::fs::read(path).ok().and_then(|bytes| {
                    let src = String::from_utf8_lossy(&bytes);
                    (!bundled(&src)).then(|| analyze_at(lang, &src, &rel))
                });
                progress(done.fetch_add(1, Ordering::Relaxed) + 1, total);
                (rel, facts)
            })
            .collect();
        for (rel, facts) in read {
            match facts {
                Some(f) => self.files.insert(rel, Arc::new(f)),
                None => self.files.remove(&rel),
            };
        }
        changed |= stamps.len() != self.stamps.len();
        if changed {
            self.files.retain(|p, _| stamps.contains_key(p));
            self.cfg = Config::default();
            for (rel, path) in configs {
                self.cfg.add(&rel, &std::fs::read_to_string(path).unwrap_or_default());
            }
        }
        self.stamps = stamps;
        changed
    }

    #[cfg(test)]
    pub fn file(&self, p: &str) -> Option<&Arc<Facts>> {
        self.files.get(p)
    }
}

/// The project a folder belongs to: its repository, or the folder itself. Baking the whole project
/// is what lets a single sketch resolve its aliases and show what it uses from elsewhere.
pub fn root_of(dir: &Path) -> PathBuf {
    let dir = dir.canonicalize().unwrap_or(dir.to_path_buf());
    let home = crate::link::user_home();
    // A home folder kept in git is dotfiles, not a project.
    let repo = dir.ancestors().take_while(|a| Some(*a) != home.as_deref()).find(|a| a.join(".git").exists());
    repo.unwrap_or(&dir).to_path_buf()
}

pub fn skipped(dir: &str) -> bool {
    SKIP.contains(&dir)
}

/// Generated code reads as a few enormous lines.
fn bundled(src: &str) -> bool {
    src.len() > 20_000 && src.len() / src.lines().count().max(1) > 400
}

pub enum Update {
    /// The first read of the project: files done, files in all.
    Baking(usize, usize),
    Graph(Arc<Graph>),
}

/// What the window holds of a project it follows. Dropped, the thread, its watcher and the analysis go too,
/// without waiting for a change there.
pub struct Watch {
    rx: Receiver<Update>,
    stop: Arc<AtomicBool>,
}

impl Watch {
    pub fn try_iter(&self) -> std::sync::mpsc::TryIter<'_, Update> {
        self.rx.try_iter()
    }

    #[cfg(test)]
    pub fn recv_timeout(&self, t: Duration) -> Result<Update, RecvTimeoutError> {
        self.rx.recv_timeout(t)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Follows `root` on a thread until the receiver is dropped. `wake` runs after each send.
pub fn watch(root: &Path, check: Option<String>, wake: impl Fn() + Send + Sync + 'static) -> Watch {
    let (tx, rx) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let mut project = Project::new(root);
    std::thread::spawn(move || {
        let (changes, changed) = channel();
        let root = project.root.clone();
        let relevant = move |p: &PathBuf| {
            let rel = p.strip_prefix(&root).unwrap_or(p);
            !rel.components().any(|c| {
                let c = c.as_os_str().to_string_lossy();
                skipped(&c) || c == ".git" || c == ".svelte-kit"
            })
        };
        let mut watcher = notify::recommended_watcher(move |e: notify::Result<notify::Event>| {
            // An error means events were lost, so look again to be safe.
            if e.map_or(true, |e| !e.kind.is_access() && (e.paths.is_empty() || e.paths.iter().any(&relevant))) {
                let _ = changes.send(());
            }
        })
        .ok();
        // Watch before the first scan, so nothing slips in between.
        let watching = watcher.as_mut().is_some_and(|w| w.watch(&project.root, RecursiveMode::Recursive).is_ok());
        let checker = check.map(|c| spawn_checker(project.root.clone(), c));
        project.refresh_with(&|done, total| {
            if done % 8 == 0 {
                let _ = tx.send(Update::Baking(done, total));
                wake();
            }
        });
        let send = |p: &Project| {
            let ok = tx.send(Update::Graph(Arc::new(p.graph()))).is_ok();
            wake();
            ok
        };
        if !send(&project) {
            return;
        }
        if let Some((ask, _)) = &checker {
            let _ = ask.send(());
        }
        loop {
            if stopped.load(Ordering::Relaxed) {
                return;
            }
            let mut dirty = match changed.recv_timeout(Duration::from_millis(250)) {
                Ok(()) => {
                    // One save is several events, and a branch switch is thousands.
                    let start = Instant::now();
                    while start.elapsed() < Duration::from_millis(400) && changed.recv_timeout(Duration::from_millis(40)).is_ok() {}
                    project.refresh()
                }
                Err(RecvTimeoutError::Timeout) if watching => false,
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(500));
                    project.refresh()
                }
            };
            if let Some((ask, answers)) = &checker {
                if dirty {
                    let _ = ask.send(());
                }
                for found in answers.try_iter() {
                    dirty |= found != project.checks;
                    project.checks = found;
                }
            }
            if dirty && !send(&project) {
                return;
            }
        }
    });
    Watch { rx, stop }
}

type Checks = BTreeMap<String, Vec<Problem>>;

/// Runs the user's check command, again after each change, never two at once.
fn spawn_checker(root: PathBuf, cmd: String) -> (Sender<()>, Receiver<Checks>) {
    let (ask, asked) = channel();
    let (answer, answers) = channel();
    std::thread::spawn(move || {
        while asked.recv().is_ok() {
            while asked.try_recv().is_ok() {}
            let shell = if cfg!(windows) { ("cmd", "/C") } else { ("sh", "-c") };
            let Ok(out) = std::process::Command::new(shell.0).args([shell.1, &cmd]).current_dir(&root).output() else { continue };
            let text = [out.stdout, out.stderr].map(|b| String::from_utf8_lossy(&b).into_owned()).join("\n");
            if answer.send(parse_checker(&root, &text)).is_err() {
                return;
            }
        }
    });
    (ask, answers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolve::Wire;

    /// The whole live path: a new file, a break, a fix and a removal all reach the graph.
    #[test]
    fn follows_the_disk() {
        let dir = std::env::temp_dir().join(format!("mentat-watch-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("node_modules")).unwrap();
        std::fs::write(dir.join("a.js"), "export const a = 1;").unwrap();
        std::fs::write(dir.join("node_modules/x.js"), "").unwrap();
        let rx = watch(&dir, None, || {});
        let until = |what: &str, ok: &dyn Fn(&Graph) -> bool| {
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(10) {
                if rx.recv_timeout(Duration::from_secs(10)).is_ok_and(|u| matches!(u, Update::Graph(g) if ok(&g))) {
                    println!("{what}: {:?}", start.elapsed());
                    return;
                }
            }
            panic!("never saw: {what}");
        };
        until("first scan", &|g| g.nodes.len() == 1);
        std::fs::write(dir.join("b.js"), "import { a } from './a.js';").unwrap();
        until("new file wires up", &|g| g.edges.contains_key(&("a.js".into(), "b.js".into(), Wire::Import)));
        std::fs::write(dir.join("a.js"), "export const z = 1;").unwrap();
        until("break", &|g| !g.nodes["b.js"].problems.is_empty());
        std::fs::write(dir.join("a.js"), "export const a = 12;").unwrap();
        until("fix", &|g| g.nodes["b.js"].problems.is_empty());
        std::fs::remove_file(dir.join("b.js")).unwrap();
        until("removal", &|g| g.nodes.len() == 1 && g.edges.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `MENTAT_SCAN=/a:/b cargo test scan -- --nocapture`: what a real project looks like to us.
    #[test]
    fn scan() {
        for root in std::env::var("MENTAT_SCAN").unwrap_or_default().split(':').filter(|s| !s.is_empty()) {
            let t = Instant::now();
            let mut p = Project::new(Path::new(root));
            p.refresh();
            let parsed = t.elapsed();
            let g = p.graph();
            let events = g.edges.iter().filter(|e| e.0.2 == Wire::Event).collect::<Vec<_>>();
            println!("\n{root}: {} nodes, {} edges ({} event), parse {parsed:?}, total {:?}", g.nodes.len(), g.edges.len(), events.len(), t.elapsed());
            let wired: std::collections::BTreeSet<&str> = g.edges.keys().flat_map(|k| [k.0.as_str(), k.1.as_str()]).collect();
            let mut langs: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
            for (p, n) in &g.nodes {
                let e = langs.entry(n.facts.lang.label()).or_default();
                (e.0, e.1) = (e.0 + 1, e.1 + !wired.contains(p.as_str()) as usize);
            }
            println!("  {}", langs.iter().map(|(l, (n, alone))| format!("{l} {n} ({alone} without cords)")).collect::<Vec<_>>().join(", "));
            // HTTP: what each file serves and calls, and the cords between them (MENTAT_HTTP=1 lists them all).
            let api: Vec<_> = g.edges.iter().filter(|e| e.0.2 == Wire::Api).collect();
            let routes: usize = g.nodes.values().map(|n| n.facts.routes.len()).sum();
            let requests: usize = g.nodes.values().map(|n| n.facts.requests.len()).sum();
            let services: BTreeMap<&str, usize> = g.services().into_iter().map(|(s, files)| (s, files.len())).collect();
            println!("  http: {routes} routes, {requests} requests, {} api cords, services {services:?}", api.len());
            if std::env::var("MENTAT_HTTP").is_ok() {
                for (p, n) in &g.nodes {
                    for r in &n.facts.routes {
                        println!("    serves {p}:{} {}", r.line, r.label());
                    }
                    for r in &n.facts.requests {
                        println!("    sends {p}:{} {} {:?} {}", r.line, r.method, r.host, r.path);
                    }
                }
                for (k, e) in &api {
                    println!("    api {} → {} {:?}", k.0, k.1, e.names);
                }
            }
            for (k, e) in events.iter().take(12) {
                println!("  ~ {} → {} {:?}", k.0, k.1, e.names);
            }
            for (p, n) in g.nodes.iter().filter(|n| !n.1.problems.is_empty()).take(25) {
                println!("  ! {p}: {:?}", n.problems.iter().take(3).map(|p| (p.line, &p.msg)).collect::<Vec<_>>());
            }
            assert!(p.file("nope").is_none());
        }
    }

    /// `MENTAT_CALLS=/project:file,file cargo test calls_of -- --nocapture`: the function level of each file.
    #[test]
    fn calls_of() {
        let Ok(spec) = std::env::var("MENTAT_CALLS") else { return };
        let (root, files) = spec.split_once(':').unwrap();
        let mut p = Project::new(Path::new(root));
        p.refresh();
        let g = p.graph();
        let t = Instant::now();
        let all: usize = g.nodes.keys().map(|f| crate::calls::level(&g, f).edges.len()).sum();
        let funcs: usize = g.nodes.values().map(|n| n.facts.funcs.len()).sum();
        println!("{root}: {funcs} functions; every file's level in {:?}, {all} calls in all", t.elapsed());
        for f in files.split(',') {
            let t = Instant::now();
            let l = crate::calls::level(&g, f);
            println!("\n{f}: {} devices, {} cords, in {:?}", l.nodes.len(), l.edges.len(), t.elapsed());
            for (k, e) in &l.edges {
                println!("  {} → {}  {:?}", k.0, k.1, e.names);
            }
        }
    }
}
