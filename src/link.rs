//! The line between the window and the agent: a per-project Unix socket that
//! takes one JSON command per connection and answers with one JSON line.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MarkState {
    Working,
    Review,
    Done,
    Note,
}

impl MarkState {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "working" => Self::Working,
            "review" => Self::Review,
            "done" => Self::Done,
            "note" => Self::Note,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Review => "review",
            Self::Done => "done",
            Self::Note => "note",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Mark {
    pub state: MarkState,
    pub text: String,
    /// When the window first showed it.
    pub since: Option<f64>,
    /// Put there by the window for a planned change to a file that exists; it ends when the file is written.
    pub updating: bool,
}

impl Mark {
    /// A planned change to a file that exists, not yet written.
    pub fn is_updating(&self) -> bool {
        self.updating && self.state == MarkState::Working
    }
}

/// A file the agent means to write, or wires it means to add to one that exists.
#[derive(Clone, Debug, Default)]
pub struct Planned {
    pub note: String,
    /// What it will change in a file that exists.
    pub functions: Vec<String>,
    pub uses: Vec<String>,
    /// (emitter, event name).
    pub listens: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
pub struct Focus {
    pub paths: Vec<String>,
    pub line: Option<usize>,
}

/// A component the person asked for on the patch, and nobody placed yet.
#[derive(Clone, Debug)]
pub struct Wish {
    pub id: u64,
    pub text: String,
    /// The folder they put it in.
    pub dir: String,
    pub with: Vec<String>,
}

/// What an agent made of one.
#[derive(Clone, Debug)]
pub struct Placed {
    pub id: u64,
    pub path: Option<String>,
    pub note: String,
    /// Nobody said so; it's the first file that came after.
    pub guessed: bool,
}

#[derive(Default)]
pub struct State {
    pub wishes: Vec<Wish>,
    pub placed: Vec<Placed>,
    pub marks: BTreeMap<String, Mark>,
    pub plan: BTreeMap<String, Planned>,
    /// Goes up whenever the plan changes, so the patch knows to lay itself out again.
    pub plan_version: u64,
    /// When an agent last called over the socket: its turn is still on.
    pub heard: Option<std::time::Instant>,
    pub focus: Option<Focus>,
    /// What the person sees, published by the window.
    pub view: Value,
}

#[derive(Clone, Default)]
pub struct Shared(Arc<Mutex<State>>);

impl Shared {
    pub fn lock(&self) -> MutexGuard<'_, State> {
        // A panic elsewhere leaves plain data behind, not a broken invariant.
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn apply(&self, cmd: &Value) -> Value {
        let mut s = self.lock();
        let str_of = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let list = |v: &Value| v.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>();
        match cmd["do"].as_str().unwrap_or("") {
            "look" => {}
            "focus" => s.focus = Some(Focus { paths: list(&cmd["paths"]), line: cmd["line"].as_u64().map(|l| l as usize) }),
            "mark" => {
                let path = str_of(&cmd["path"]);
                match MarkState::parse(cmd["state"].as_str().unwrap_or("")) {
                    Some(state) => {
                        s.marks.insert(path, Mark { state, text: str_of(&cmd["text"]), since: None, updating: false });
                    }
                    None => {
                        s.marks.remove(&path);
                    }
                }
            }
            "plan" => {
                s.plan = cmd["nodes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|n| {
                        let listens = n["listens"].as_array().into_iter().flatten().map(|l| (str_of(&l["to"]), str_of(&l["event"]))).collect();
                        (str_of(&n["path"]), Planned { note: str_of(&n["note"]), functions: list(&n["functions"]), uses: list(&n["uses"]), listens })
                    })
                    .filter(|(p, _)| !p.is_empty())
                    .collect();
                s.plan_version += 1;
            }
            "component" => {
                let Some(k) = s.wishes.iter().position(|w| Some(w.id) == cmd["id"].as_u64()) else {
                    return json!({ "error": format!("no component {} is waiting", cmd["id"]) });
                };
                let id = s.wishes.remove(k).id;
                let path = Some(str_of(&cmd["path"])).filter(|p| !p.is_empty());
                // New or not, it's planned: a ghost until written, or a file that shows it is being updated.
                if let Some(p) = path.as_ref().filter(|_| cmd["fresh"] == true || !str_of(&cmd["note"]).is_empty()) {
                    let n = s.plan.entry(p.clone()).or_default();
                    (n.note, n.uses) = (str_of(&cmd["note"]), list(&cmd["uses"]));
                    s.plan_version += 1;
                }
                s.placed.push(Placed { id, path, note: str_of(&cmd["note"]), guessed: false });
            }
            "clear" => {
                s.marks.clear();
                s.plan.clear();
                s.plan_version += 1;
                s.focus = Some(Focus { paths: vec![], line: None });
            }
            other => return json!({ "error": format!("unknown command `{other}`") }),
        }
        let marks: Vec<Value> = s.marks.iter().map(|(p, m)| json!({ "path": p, "state": m.state.label(), "text": m.text })).collect();
        let plan: Vec<Value> = s
            .plan
            .iter()
            .map(|(p, n)| {
                let listens: Vec<Value> = n.listens.iter().map(|(t, e)| json!({ "to": t, "event": e })).collect();
                json!({ "path": p, "note": n.note, "functions": n.functions, "uses": n.uses, "listens": listens })
            })
            .collect();
        let wishes: Vec<Value> = s.wishes.iter().map(|w| json!({ "id": w.id, "text": w.text, "dir": w.dir, "with": w.with })).collect();
        json!({ "view": s.view, "marks": marks, "plan": plan, "components": wishes })
    }
}

/// Holds sockets and the list of linked projects.
pub fn home() -> PathBuf {
    if let Some(h) = std::env::var_os("MENTAT_HOME") {
        return h.into();
    }
    user_home().unwrap_or_default().join(".mentat")
}

/// The user's home folder, on Unix and on Windows.
pub fn user_home() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from)
}

/// A path as people write it: `~/code/x`, not the home folder's whole path, which also names the user on a shared screen.
pub fn shown(p: &Path) -> String {
    let home = user_home().map(|h| h.canonicalize().unwrap_or(h));
    match home.as_deref().and_then(|h| p.strip_prefix(h).ok()) {
        Some(rest) => std::path::Path::new("~").join(rest).to_string_lossy().into_owned(),
        None => p.to_string_lossy().into_owned(),
    }
}

/// Stands for a project in the name of a file. Short and stable: a socket path can't exceed about 100 bytes.
pub fn id(root: &Path) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in root.to_string_lossy().bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

#[cfg_attr(not(unix), allow(dead_code))]
fn socket_path(root: &Path) -> PathBuf {
    home().join(format!("{}.sock", id(root)))
}

/// Where a window on Windows says which port it listens on, and the key it wants.
fn port_path(root: &Path) -> PathBuf {
    home().join(format!("{}.port", id(root)))
}

/// Removes the socket, or the port file, when the window closes or switches project.
pub struct Server(PathBuf);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// One command in, one answer out. With a `key`, only a command that carries it.
fn answer(read: impl std::io::Read, mut write: impl Write, shared: &Shared, key: Option<&str>) {
    let mut line = String::new();
    if BufReader::new(read).read_line(&mut line).is_err() {
        return;
    }
    let reply = match serde_json::from_str::<Value>(&line) {
        Ok(cmd) if key.is_some_and(|k| cmd["key"] != k) => json!({ "error": "that is not this window's key" }),
        Ok(cmd) => {
            // An agent's call, from outside: the window's own calls, a check driving it, and another window asking
            // whether this one is there, are none.
            if cmd["probe"] != true {
                shared.lock().heard = Some(std::time::Instant::now());
            }
            shared.apply(&cmd)
        }
        Err(e) => json!({ "error": e.to_string() }),
    };
    let _ = writeln!(write, "{reply}");
}

fn ask(read: impl std::io::Read, mut write: impl Write, cmd: &Value) -> Option<Value> {
    writeln!(write, "{cmd}").ok()?;
    let mut line = String::new();
    BufReader::new(read).read_line(&mut line).ok()?;
    serde_json::from_str(&line).ok()
}

/// Unix: a socket in `home()`, which only this user can open.
#[cfg(unix)]
pub fn serve(root: &Path, shared: Shared, wake: impl Fn() + Send + 'static) -> Option<Server> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use std::os::unix::net::UnixListener;
    let path = socket_path(root);
    if call(root, &json!({ "do": "look", "probe": true })).is_some() {
        return None; // another window already speaks for this project
    }
    // Only this user may steer the window or read what it shows.
    let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(home());
    let _ = std::fs::set_permissions(home(), std::fs::Permissions::from_mode(0o700));
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).ok()?;
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
            answer(&stream, &stream, &shared, None);
            wake();
        }
    });
    Some(Server(path))
}

/// `None` when no window has this project open.
#[cfg(unix)]
pub fn call(root: &Path, cmd: &Value) -> Option<Value> {
    let stream = std::os::unix::net::UnixStream::connect(socket_path(root)).ok()?;
    stream.set_read_timeout(Some(std::time::Duration::from_secs(3))).ok()?;
    ask(&stream, &stream, cmd)
}

#[cfg(not(unix))]
pub fn serve(root: &Path, shared: Shared, wake: impl Fn() + Send + 'static) -> Option<Server> {
    serve_tcp(root, shared, wake)
}

#[cfg(not(unix))]
pub fn call(root: &Path, cmd: &Value) -> Option<Value> {
    call_tcp(root, cmd)
}

/// Windows: a port on this machine only. Any program here can reach a port, so each command carries a key from the port
/// file, which is in the user's own folder.
#[cfg_attr(unix, allow(dead_code))]
fn serve_tcp(root: &Path, shared: Shared, wake: impl Fn() + Send + 'static) -> Option<Server> {
    if call_tcp(root, &json!({ "do": "look", "probe": true })).is_some() {
        return None; // another window already speaks for this project
    }
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).ok()?;
    let key = new_key();
    let path = port_path(root);
    std::fs::create_dir_all(home()).ok()?;
    std::fs::write(&path, format!("{} {key}", listener.local_addr().ok()?.port())).ok()?;
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
            answer(&stream, &stream, &shared, Some(&key));
            wake();
        }
    });
    Some(Server(path))
}

#[cfg_attr(unix, allow(dead_code))]
fn call_tcp(root: &Path, cmd: &Value) -> Option<Value> {
    let file = std::fs::read_to_string(port_path(root)).ok()?;
    let (port, key) = file.trim().split_once(' ')?;
    let at = std::net::SocketAddr::from(([127, 0, 0, 1], port.parse().ok()?));
    let stream = std::net::TcpStream::connect_timeout(&at, std::time::Duration::from_secs(1)).ok()?;
    stream.set_read_timeout(Some(std::time::Duration::from_secs(3))).ok()?;
    let mut cmd = cmd.clone();
    cmd["key"] = json!(key);
    ask(&stream, &stream, &cmd)
}

/// 128 bits no other program can guess: the standard library seeds each `RandomState` from the system.
#[cfg_attr(unix, allow(dead_code))]
fn new_key() -> String {
    use std::hash::{BuildHasher, Hasher};
    let part = || {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
        h.finish()
    };
    format!("{:016x}{:016x}", part(), part())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The link Windows uses, run here too: it answers with the key, refuses without it, and one window speaks for a project.
    #[test]
    fn tcp_link() {
        let root = std::env::temp_dir().join(format!("mentat-tcp-{}", std::process::id()));
        let shared = Shared::default();
        let server = serve_tcp(&root, shared.clone(), || {}).expect("a port");
        let marked = call_tcp(&root, &json!({ "do": "mark", "path": "src/a.js", "state": "working", "text": "on it" })).expect("an answer");
        assert!(marked["error"].is_null(), "{marked}");
        assert_eq!(shared.lock().marks.len(), 1);
        let file = std::fs::read_to_string(port_path(&root)).unwrap();
        let port: u16 = file.split(' ').next().unwrap().parse().unwrap();
        let stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let refused = ask(&stream, &stream, &json!({ "do": "clear" })).expect("an answer");
        assert!(refused["error"].is_string(), "{refused}");
        assert_eq!(shared.lock().marks.len(), 1, "a command without the key changes nothing");
        assert!(serve_tcp(&root, Shared::default(), || {}).is_none(), "a second window leaves the project to the first");
        drop(server);
        assert!(call_tcp(&root, &json!({ "do": "look" })).is_none(), "gone with its window");
        assert!(new_key() != new_key());
    }
}
