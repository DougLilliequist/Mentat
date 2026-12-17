//! Which agent is selected in herdr, and what code it is busy with. Only ever asks: nothing here
//! changes a session.

use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

/// The pane that has the focus.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Agent {
    pub pane: String,
    /// "claude", "codex". A plain shell has none.
    pub name: Option<String>,
    /// idle, working, blocked, done or unknown.
    pub status: String,
    pub dir: Option<PathBuf>,
    pub work: Work,
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Work {
    /// The project it's in: that of the last file it edited or folder it went to.
    pub project: Option<PathBuf>,
    /// The last file it edited there, or else the folder it's in.
    pub at: Option<PathBuf>,
    /// What it edited since it was last spoken to, newest first.
    pub files: VecDeque<PathBuf>,
}

const MARKERS: &[&str] = &["Cargo.toml", "package.json", "pyproject.toml", "setup.py", "go.mod", "deno.json", "tsconfig.json", "CMakeLists.txt"];

/// The project a file or folder is in, if it is in one. A folder that merely holds projects isn't.
pub fn project_of(path: &Path) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let above = || path.ancestors().take_while(|a| Some(*a) != home.as_deref() && a.parent().is_some());
    above().find(|a| a.join(".git").exists()).or_else(|| above().find(|a| MARKERS.iter().any(|m| a.join(m).is_file()))).map(Path::to_path_buf)
}

impl Work {
    fn went(&mut self, dir: &Path) {
        if let Some(p) = project_of(dir)
            && (self.project.as_ref() != Some(&p) || self.at.is_none())
        {
            *self = Work { project: Some(p), at: Some(dir.to_path_buf()), files: VecDeque::new() };
        }
    }

    fn edited(&mut self, file: PathBuf) {
        let Some(p) = project_of(&file) else { return };
        if self.project.as_ref() != Some(&p) {
            self.files.clear();
            self.project = Some(p);
        }
        self.files.retain(|f| *f != file);
        self.files.push_front(file.clone());
        self.files.truncate(4);
        self.at = Some(file);
    }
}

/// Claude Code's own record of a session, read as it grows. Where a process was started says little: an
/// agent in ~/Tools may have been working in ~/Tools/mentat all day.
struct Transcript {
    id: String,
    path: PathBuf,
    read: u64,
    rest: Vec<u8>,
    dir: String,
    work: Work,
}

/// How far back to look in a session that was already going.
const TAIL: u64 = 6 << 20;

impl Transcript {
    fn find(home: &Path, id: &str) -> Option<Self> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return None;
        }
        let dirs = std::fs::read_dir(home.join(".claude/projects")).ok()?;
        let path = dirs.flatten().map(|d| d.path().join(format!("{id}.jsonl"))).find(|p| p.is_file())?;
        let read = std::fs::metadata(&path).ok()?.len().saturating_sub(TAIL);
        Some(Transcript { id: id.into(), path, read, rest: vec![], dir: String::new(), work: Work::default() })
    }

    fn follow(&mut self) -> std::io::Result<()> {
        let mut f = std::fs::File::open(&self.path)?;
        let len = f.metadata()?.len();
        if len <= self.read {
            self.read = len;
            return Ok(());
        }
        f.seek(SeekFrom::Start(self.read))?;
        f.take(len - self.read).read_to_end(&mut self.rest)?;
        self.read = len;
        let end = self.rest.iter().rposition(|b| *b == b'\n').map_or(0, |e| e + 1);
        let ready: Vec<u8> = self.rest.drain(..end).collect();
        for line in ready.split(|b| *b == b'\n') {
            // Starting in the middle of a file, the first line is only half of one.
            if let Ok(v) = serde_json::from_slice::<Value>(line) {
                self.take(&v);
            }
        }
        Ok(())
    }

    fn take(&mut self, v: &Value) {
        let content = &v["message"]["content"];
        if v["type"] == "user" && content.is_string() {
            self.work.files.clear();
        }
        if v["type"] != "assistant" && v["type"] != "user" {
            return;
        }
        if let Some(dir) = v["cwd"].as_str().filter(|d| *d != self.dir) {
            self.dir = dir.into();
            self.work.went(Path::new(dir));
        }
        for b in content.as_array().into_iter().flatten().filter(|b| b["type"] == "tool_use") {
            let path = match b["name"].as_str() {
                Some("Edit" | "Write" | "MultiEdit") => b["input"]["file_path"].as_str(),
                Some("NotebookEdit") => b["input"]["notebook_path"].as_str(),
                _ => None,
            };
            if let Some(p) = path.map(Path::new).filter(|p| p.is_absolute()) {
                self.work.edited(p.to_path_buf());
            }
        }
    }
}

#[cfg(unix)]
mod line {
    use super::*;
    use std::os::unix::net::UnixStream;

    fn send(socket: &Path, method: &str, params: Value, wait: Duration) -> std::io::Result<UnixStream> {
        let s = UnixStream::connect(socket)?;
        s.set_read_timeout(Some(wait))?;
        s.set_write_timeout(Some(wait))?;
        writeln!(&s, "{}", json!({ "id": "mentat", "method": method, "params": params }))?;
        Ok(s)
    }

    pub fn ask(socket: &Path, method: &str, params: Value) -> Option<Value> {
        let s = send(socket, method, params, Duration::from_secs(2)).ok()?;
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line).ok()?;
        serde_json::from_str::<Value>(&line).ok().map(|mut v| v["result"].take()).filter(|v| !v.is_null())
    }

    /// Something to wait on: herdr writes to it whenever the focus moves.
    pub fn subscribe(socket: &Path) -> Option<UnixStream> {
        let on = ["pane.focused", "tab.focused", "workspace.focused", "pane.agent_detected"].map(|t| json!({ "type": t }));
        send(socket, "events.subscribe", json!({ "subscriptions": on }), POLL).ok()
    }
}

/// Folders, files and status are looked at this often; the focus arrives by itself.
#[cfg(unix)]
const POLL: Duration = Duration::from_millis(700);

/// Follows the selected pane on a thread, until the receiver is dropped.
#[cfg(unix)]
pub fn follow(socket: PathBuf, home: PathBuf, wake: impl Fn() + Send + 'static) -> Receiver<Agent> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut events = None;
        let mut last: Option<Agent> = None;
        // One per session, so coming back to an agent doesn't read it all again.
        let mut sessions: Vec<Transcript> = vec![];
        loop {
            if events.is_none() {
                events = line::subscribe(&socket);
            }
            let now = line::ask(&socket, "pane.current", json!({})).map(|r| look(&r["pane"], &home, &mut sessions));
            // The same thing again now and then is how we find out that nobody listens any more.
            if let Some(a) = now {
                let news = last.as_ref() != Some(&a);
                if tx.send(a.clone()).is_err() {
                    return;
                }
                if news {
                    last = Some(a);
                    wake();
                }
            } else if tx.send(last.clone().unwrap_or_default()).is_err() {
                return;
            }
            match &mut events {
                Some(s) => match s.read(&mut [0; 4096]) {
                    Ok(0) => {
                        events = None;
                        std::thread::sleep(POLL);
                    }
                    Err(e) if !matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => events = None,
                    _ => {}
                },
                None => std::thread::sleep(POLL),
            }
        }
    });
    rx
}

#[cfg(not(unix))]
pub fn follow(_: PathBuf, _: PathBuf, _: impl Fn() + Send + 'static) -> Receiver<Agent> {
    channel().1
}

fn look(pane: &Value, home: &Path, sessions: &mut Vec<Transcript>) -> Agent {
    let text = |v: &Value| v.as_str().map(String::from);
    let session = &pane["agent_session"];
    let mut work = Work::default();
    if session["agent"] == "claude" && session["kind"] == "id" {
        let id = session["value"].as_str().unwrap_or_default();
        if !sessions.iter().any(|s| s.id == id) {
            sessions.extend(Transcript::find(home, id));
        }
        if let Some(s) = sessions.iter_mut().find(|s| s.id == id) {
            let _ = s.follow();
            work = s.work.clone();
        }
    }
    let dir = text(&pane["foreground_cwd"]).or(text(&pane["cwd"])).map(PathBuf::from);
    if work.project.is_none()
        && let Some(dir) = &dir
    {
        work.went(dir);
    }
    Agent { pane: text(&pane["pane_id"]).unwrap_or_default(), name: text(&pane["agent"]), status: text(&pane["agent_status"]).unwrap_or_default(), dir, work }
}

/// Where the program is, if it's installed. An app started from the Dock has a short PATH.
pub fn program() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let path = std::env::var_os("PATH").unwrap_or_default();
    let more = [home.join(".local/bin"), home.join(".cargo/bin"), "/opt/homebrew/bin".into(), "/usr/local/bin".into()];
    std::env::split_paths(&path).chain(more).map(|d| d.join("herdr")).find(|p| p.is_file())
}

pub fn socket() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config/herdr/herdr.sock")
}

#[cfg(all(test, unix))]
pub mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::sync::{Arc, Mutex};

    /// Stands in for herdr: answers `pane.current` with whatever the test put there.
    pub fn stand_in(socket: &Path, pane: Arc<Mutex<Value>>) {
        let l = UnixListener::bind(socket).unwrap();
        std::thread::spawn(move || {
            let mut kept = vec![];
            for s in l.incoming().flatten() {
                let mut line = String::new();
                BufReader::new(&s).read_line(&mut line).unwrap();
                let v: Value = serde_json::from_str(&line).unwrap();
                match v["method"].as_str() {
                    Some("pane.current") => writeln!(&s, "{}", json!({ "id": v["id"], "result": { "type": "pane_current", "pane": *pane.lock().unwrap() } })).unwrap(),
                    Some("events.subscribe") => kept.push(s),
                    m => panic!("only these two are ever asked, not {m:?}"),
                }
            }
        });
    }

    #[test]
    fn where_an_agent_is() {
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("mentat-agent-{}", std::process::id()));
        for d in ["a/src", "b/.git", "b/lib", ".claude/projects/x"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::write(dir.join("a/Cargo.toml"), "").unwrap();
        assert_eq!(project_of(&dir.join("a/src/main.rs")), Some(dir.join("a")));
        assert_eq!(project_of(&dir.join("b/lib")), Some(dir.join("b")));
        assert_eq!(project_of(&dir), None, "a folder of projects is not one");

        let log = dir.join(".claude/projects/x/s-1.jsonl");
        let d = |p: &str| dir.join(p).to_string_lossy().into_owned();
        let say = |v: Value| {
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&log).unwrap();
            writeln!(f, "{v}").unwrap();
        };
        let edit = |p: &str| json!({ "type": "assistant", "cwd": d(""), "message": { "content": [{ "type": "tool_use", "name": "Edit", "input": { "file_path": d(p) } }] } });
        let pane = json!({ "pane_id": "w1:p1", "agent": "claude", "agent_status": "working", "cwd": d(""), "agent_session": { "agent": "claude", "kind": "id", "value": "s-1" } });
        let mut sessions = vec![];
        let mut at = || look(&pane, &dir, &mut sessions).work;
        say(json!({ "type": "user", "cwd": d(""), "message": { "content": "hello" } }));
        assert_eq!(at(), Work::default());
        say(edit("a/src/main.rs"));
        assert_eq!((at().project, at().files.len()), (Some(dir.join("a")), 1), "started elsewhere, works here");
        say(edit("b/lib/x.js"));
        say(edit("b/lib/y.js"));
        let w = at();
        assert_eq!((w.project, w.at, w.files.len()), (Some(dir.join("b")), Some(dir.join("b/lib/y.js")), 2));
        say(json!({ "type": "user", "message": { "content": "next" } }));
        assert_eq!((at().project, at().files.len()), (Some(dir.join("b")), 0), "a new turn, same place");
        // No record to go by.
        let pane = json!({ "pane_id": "w1:p2", "agent": "codex", "agent_status": "idle", "cwd": d("a/src") });
        assert_eq!(look(&pane, &dir, &mut vec![]).work.project, Some(dir.join("a")));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
