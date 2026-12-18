//! The agent's side: an MCP server on stdio. It reads the project itself, so
//! questions are answered with or without a window, and passes anything
//! visual on to the window that has the project open.

use crate::link;
use crate::project::{Project, root_of};
use crate::resolve::{Graph, Wire, parent};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const GUIDE: &str = "\
Mentat is a live node patch of this code base. The person you work with may have it open: every file is a device, \
imports are cords, events are striped cords from emitter to listener, and files with errors glow light red. It shows one folder at a time: a folder inside it is one device they can enter, and what the \
folder uses from elsewhere stands around it. \
The patch follows the disk by itself, so never report an edit to it.

Read with it: `overview` first in an unfamiliar project, `inspect` before editing a file, `impact` before changing what \
a file exports, `trace` to see how two files connect. Cheaper than grepping for importers, and it includes event listeners.

Show with it: before creating files or rewiring several, send `plan`, and the person sees ghost devices and dashed cords \
where they will go; each turns solid when it lands on disk. `mark` the file you are on as working, then done, or review \
when you want eyes on it. `focus` to point while you explain. `look` tells you which file the person has selected, which is \
usually what they mean by \"this\". Keep marks to a few words.

The person can also ask for a component on the patch: a box with a few words in it, which reaches you in the prompt or \
in `look`. Decide where it belongs and say so with `component` before you write files: in the folder they chose it turns \
into the new file where they put it; elsewhere it moves there, and your note tells them why.";

struct Server {
    start: PathBuf,
    project: Option<Project>,
}

pub fn run(dir: Option<PathBuf>) {
    let start = dir.or_else(|| std::env::current_dir().ok()).unwrap_or_default();
    let mut server = Server { start: start.canonicalize().unwrap_or(start), project: None };
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(m) => server.handle(&m),
            Err(e) => Some(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": e.to_string() } })),
        };
        if let Some(r) = reply {
            let mut out = std::io::stdout().lock();
            if writeln!(out, "{r}").and_then(|_| out.flush()).is_err() {
                return;
            }
        }
    }
}

impl Server {
    fn handle(&mut self, m: &Value) -> Option<Value> {
        // Notifications carry no id and want no answer.
        let id = m.get("id")?.clone();
        let result = match m["method"].as_str().unwrap_or("") {
            "initialize" => json!({
                "protocolVersion": m["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "mentat", "version": env!("CARGO_PKG_VERSION") },
                "instructions": GUIDE,
            }),
            "ping" => json!({}),
            "tools/list" => json!({ "tools": tools() }),
            "tools/call" => {
                let (text, failed) = match self.call(m["params"]["name"].as_str().unwrap_or(""), &m["params"]["arguments"]) {
                    Ok(t) => (t, false),
                    Err(t) => (t, true),
                };
                json!({ "content": [{ "type": "text", "text": text }], "isError": failed })
            }
            other => {
                return Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("no method `{other}`") } }));
            }
        };
        Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }

    /// The open window's project if we are inside one, so both sides use the same paths.
    fn root(&self) -> PathBuf {
        let open = self.start.ancestors().find(|a| link::call(a, &json!({ "do": "look" })).is_some());
        open.map_or_else(|| root_of(&self.start), Path::to_path_buf)
    }

    fn graph(&mut self) -> (PathBuf, Graph) {
        let root = self.root();
        if self.project.as_ref().is_none_or(|p| p.root != root) {
            self.project = Some(Project::new(&root));
        }
        let p = self.project.as_mut().unwrap();
        p.refresh();
        // The window runs the check command; borrow what it found.
        let seen = link::call(&root, &json!({ "do": "look" }));
        p.checks = seen
            .iter()
            .flat_map(|s| s["view"]["checks"].as_object())
            .flatten()
            .map(|(path, q)| {
                let list = q.as_array().into_iter().flatten();
                let list = list.map(|q| crate::lang::Problem { line: q["line"].as_u64().unwrap_or(1) as usize, msg: q["msg"].as_str().unwrap_or("").into() });
                (path.clone(), list.collect())
            })
            .collect();
        let g = p.graph();
        (root, g)
    }

    fn call(&mut self, tool: &str, args: &Value) -> Result<String, String> {
        if tool == "open" {
            return self.open();
        }
        let (root, g) = self.graph();
        let one = |key: &str| -> Result<String, String> { find(&g, &root, args[key].as_str().ok_or(format!("`{key}` is missing"))?) };
        match tool {
            "overview" => Ok(overview(&root, &g)),
            "inspect" => Ok(inspect(&g, &one("path")?)),
            "impact" => Ok(impact(&g, &one("path")?)),
            "trace" => Ok(trace(&g, &one("from")?, &one("to")?)),
            "look" => Ok(look(&g, &send(&root, json!({ "do": "look" }))?)),
            "clear" => send(&root, json!({ "do": "clear" })).map(|_| "Cleared the plan, the marks and the focus.".into()),
            "focus" => {
                let paths: Vec<String> =
                    args["paths"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|p| place(&g, &root, p)).collect::<Result<_, _>>()?;
                send(&root, json!({ "do": "focus", "paths": paths, "line": args["line"] }))?;
                Ok(if paths.is_empty() { "Showing everything on their current level. Focus a folder to change level.".into() } else { format!("Showing {}.", paths.join(", ")) })
            }
            "mark" => {
                let raw = args["path"].as_str().ok_or("`path` is missing")?;
                // A folder is marked as a whole; a planned file can be marked before it exists.
                let path = place(&g, &root, raw).unwrap_or_else(|_| tidy(&root, raw));
                let state = args["state"].as_str().unwrap_or("note");
                let known = g.nodes.contains_key(&path) || g.nodes.keys().any(|k| crate::tree::within(&path, k));
                // Anything else would stay until `clear`, on nothing. Taking a mark off is always fine.
                if !known && state != "none" {
                    let now = send(&root, json!({ "do": "look" }))?;
                    if !now["plan"].as_array().into_iter().flatten().any(|n| n["path"] == path.as_str()) {
                        return Err(format!("{path} is neither on the patch nor in the plan, so it wasn't marked; plan it first if it is new"));
                    }
                }
                send(&root, json!({ "do": "mark", "path": path, "state": state, "text": args["text"] }))?;
                Ok(format!("Marked {path} as {state}."))
            }
            "plan" => plan(&g, &root, args),
            "component" => {
                let path = args["path"].as_str().map(|p| tidy(&root, p)).filter(|p| !p.is_empty());
                let fresh = path.as_ref().is_some_and(|p| !g.nodes.contains_key(p));
                let uses: Vec<String> = args["uses"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|p| find(&g, &root, p)).collect::<Result<_, _>>()?;
                send(&root, json!({ "do": "component", "id": args["id"], "path": path, "note": args["note"], "uses": uses, "fresh": fresh }))?;
                Ok(match path {
                    Some(p) if fresh => format!("It is {p} now, shown as planned until you write it."),
                    Some(p) => format!("It went into {p}."),
                    None => "Took it off the patch.".into(),
                })
            }
            other => Err(format!("no tool `{other}`")),
        }
    }

    fn open(&self) -> Result<String, String> {
        let root = self.root();
        if link::call(&root, &json!({ "do": "look" })).is_some() {
            return Ok(format!("{} is already open.", root.display()));
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let quiet = std::process::Stdio::null;
        let mut cmd = std::process::Command::new(exe);
        cmd.arg(&root).stdin(quiet()).stdout(quiet()).stderr(quiet());
        // Its own group, so the window outlives the agent session that opened it.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        // On Windows: a group of its own too, and no console of the agent's (DETACHED_PROCESS, CREATE_NEW_PROCESS_GROUP).
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0000_0008 | 0x0000_0200);
        let mut child = cmd.spawn().map_err(|e| e.to_string())?;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            if link::call(&root, &json!({ "do": "look" })).is_some() {
                return Ok(format!("Opened {}.", root.display()));
            }
            if let Ok(Some(status)) = child.try_wait() {
                return Err(format!("the window closed right away ({status})"));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err("the window is taking too long to open".into())
    }
}

fn send(root: &Path, cmd: Value) -> Result<Value, String> {
    let r = link::call(root, &cmd).ok_or_else(|| format!("Mentat isn't open on {}. Call `open` first, or ask the person to.", root.display()))?;
    match r["error"].as_str() {
        Some(e) => Err(e.into()),
        None => Ok(r),
    }
}

fn tidy(root: &Path, p: &str) -> String {
    Path::new(p).strip_prefix(root).unwrap_or(Path::new(p)).to_string_lossy().trim_start_matches("./").to_string()
}

/// Takes a full path, or the end of one when only one file ends that way.
fn find(g: &Graph, root: &Path, p: &str) -> Result<String, String> {
    let p = tidy(root, p);
    if g.nodes.contains_key(&p) {
        return Ok(p);
    }
    let tail = format!("/{p}");
    let hits: Vec<&String> = g.nodes.keys().filter(|k| k.ends_with(&tail)).collect();
    match hits.as_slice() {
        [one] => Ok(one.to_string()),
        [] => Err(format!("no file `{p}` on the patch (paths are relative to {})", root.display())),
        many => Err(format!("`{p}` could be {}", many.iter().take(6).map(|s| s.as_str()).collect::<Vec<_>>().join(", "))),
    }
}

/// A file as `find` takes it, or a folder.
fn place(g: &Graph, root: &Path, p: &str) -> Result<String, String> {
    let dir = tidy(root, p).trim_end_matches('/').to_string();
    if !dir.is_empty() && g.nodes.keys().any(|k| crate::tree::within(&dir, k)) { Ok(dir) } else { find(g, root, p) }
}

fn section(out: &mut String, title: &str, items: &[String], limit: usize) {
    if items.is_empty() {
        return;
    }
    let _ = writeln!(out, "\n{title} ({})", items.len());
    for i in items.iter().take(limit) {
        let _ = writeln!(out, "  {i}");
    }
    if items.len() > limit {
        let _ = writeln!(out, "  .. {} more", items.len() - limit);
    }
}

fn named(path: &str, names: &[String]) -> String {
    match names.len() {
        0 => path.into(),
        1..=8 => format!("{path}: {}", names.join(", ")),
        n => format!("{path}: {}, .. {} more", names[..8].join(", "), n - 8),
    }
}

fn overview(root: &Path, g: &Graph) -> String {
    let mut out = format!("{}\n{} files, {} cords\n", root.display(), g.nodes.len(), g.edges.len());
    let mut dirs: BTreeMap<&str, usize> = BTreeMap::new();
    for p in g.nodes.keys() {
        *dirs.entry(parent(p)).or_default() += 1;
    }
    let mut by_size: Vec<_> = dirs.into_iter().collect();
    by_size.sort_by_key(|d| std::cmp::Reverse(d.1));
    let folders: Vec<String> = by_size.iter().map(|(d, n)| format!("{}  {n}", if d.is_empty() { "." } else { d })).collect();
    let mut used: BTreeMap<&str, usize> = BTreeMap::new();
    for k in g.edges.keys().filter(|k| k.2 == Wire::Import) {
        *used.entry(&k.0).or_default() += 1;
    }
    let mut hubs: Vec<_> = used.into_iter().collect();
    hubs.sort_by_key(|h| std::cmp::Reverse(h.1));
    let hubs: Vec<String> = hubs.iter().take(12).map(|(p, n)| format!("{p}  used by {n}")).collect();
    let mut events: BTreeMap<&str, usize> = BTreeMap::new();
    for k in g.edges.keys().filter(|k| k.2 == Wire::Event) {
        *events.entry(&k.0).or_default() += 1;
    }
    let emitters: Vec<String> = events.iter().map(|(p, n)| format!("{p}  heard by {n}")).collect();
    // Outside services, and the files that call each: where payments, login and the rest are handled.
    let services: Vec<String> =
        g.services().iter().map(|(s, files)| format!("{}  {}", crate::http::service_line(s), files.iter().take(8).map(|f| f.0).collect::<Vec<_>>().join(", "))).collect();
    let routes: Vec<String> = g.nodes.iter().flat_map(|(p, n)| n.facts.routes.iter().map(move |r| format!("{}  {p}:{}", r.label(), r.line))).collect();
    let broken: Vec<String> =
        g.nodes.iter().flat_map(|(p, n)| n.problems.iter().map(move |q| format!("{p}:{}  {}", q.line, q.msg))).collect();
    section(&mut out, "Errors", &broken, 30);
    section(&mut out, "Folders", &folders, 20);
    section(&mut out, "Most used", &hubs, 12);
    section(&mut out, "Emitters", &emitters, 20);
    section(&mut out, "Services", &services, 30);
    section(&mut out, "Routes", &routes, 40);
    out
}

fn inspect(g: &Graph, p: &str) -> String {
    let n = &g.nodes[p];
    let mut out = format!("{p}\n{}, {} lines\n", n.facts.lang.label(), n.facts.lines.len());
    let side = |incoming: bool, kind: Wire| -> Vec<String> {
        let edges: Vec<_> = if incoming { g.incoming(p).collect() } else { g.outgoing(p).collect() };
        edges.into_iter().filter(|(k, _)| k.2 == kind).map(|(k, e)| named(if incoming { &k.0 } else { &k.1 }, &e.names)).collect()
    };
    let problems: Vec<String> = n.problems.iter().map(|q| format!("line {}: {}", q.line, q.msg)).collect();
    section(&mut out, "Errors", &problems, 20);
    section(&mut out, "Exports", &n.facts.exports, 40);
    section(&mut out, "Uses", &side(true, Wire::Import), 60);
    section(&mut out, "Used by", &side(false, Wire::Import), 60);
    section(&mut out, "Emits", &n.facts.emits.iter().cloned().collect::<Vec<_>>(), 40);
    section(&mut out, "Heard by", &side(false, Wire::Event), 60);
    section(&mut out, "Listens to", &side(true, Wire::Event), 60);
    let routes: Vec<String> = n.facts.routes.iter().map(|r| format!("{}  line {}", r.label(), r.line)).collect();
    section(&mut out, "Serves", &routes, 40);
    section(&mut out, "Called by", &side(false, Wire::Api), 60);
    section(&mut out, "Calls", &side(true, Wire::Api), 60);
    let services: Vec<String> = n.facts.services.iter().map(|(s, how)| format!("{}  {}", crate::http::service_line(s), how.join(", "))).collect();
    section(&mut out, "Services", &services, 30);
    out
}

fn impact(g: &Graph, p: &str) -> String {
    let mut next: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for k in g.edges.keys() {
        next.entry(&k.0).or_default().push(&k.1);
    }
    let mut depth: BTreeMap<&str, usize> = BTreeMap::from([(p, 0)]);
    let mut queue = VecDeque::from([p]);
    while let Some(at) = queue.pop_front() {
        for &to in next.get(at).into_iter().flatten() {
            if !depth.contains_key(to) {
                depth.insert(to, depth[at] + 1);
                queue.push_back(to);
            }
        }
    }
    if depth.len() == 1 {
        return format!("Nothing on the patch uses or listens to {p}.");
    }
    let mut out = format!("{} files depend on {p}, directly or through others.\n", depth.len() - 1);
    for d in 1..=depth.values().max().copied().unwrap_or(0) {
        let at: Vec<String> = depth.iter().filter(|x| *x.1 == d).map(|x| x.0.to_string()).collect();
        section(&mut out, &if d == 1 { "Directly".into() } else { format!("{d} steps away") }, &at, 40);
    }
    out
}

fn trace(g: &Graph, from: &str, to: &str) -> String {
    let walk = |from: &str, to: &str| -> Option<Vec<String>> {
        let mut came: BTreeMap<&str, (&str, Wire)> = BTreeMap::new();
        let mut queue = VecDeque::from([from]);
        while let Some(at) = queue.pop_front() {
            if at == to {
                let mut steps = vec![to.to_string()];
                let mut at = at;
                while at != from {
                    let (prev, kind) = came[at];
                    steps.push(match kind {
                        Wire::Event => "  ~ is heard by",
                        Wire::Api => "  ⇢ is called by",
                        Wire::Import => "  → is used by",
                    }.into());
                    steps.push(prev.into());
                    at = prev;
                }
                steps.reverse();
                return Some(steps);
            }
            for k in g.edges.keys().filter(|k| k.0 == at) {
                if k.1 != from && !came.contains_key(k.1.as_str()) {
                    came.insert(&k.1, (at, k.2));
                    queue.push_back(&k.1);
                }
            }
        }
        None
    };
    let found: Vec<String> = [walk(from, to), walk(to, from)].into_iter().flatten().map(|s| s.join("\n")).collect();
    if found.is_empty() { format!("No chain of cords connects {from} and {to}, in either direction.") } else { found.join("\n\n") }
}

/// What the plan still lacks, judged against the files as they are.
fn progress(g: &Graph, plan: &Value) -> Vec<String> {
    let mut left = vec![];
    for n in plan.as_array().into_iter().flatten() {
        let p = n["path"].as_str().unwrap_or("");
        if !g.nodes.contains_key(p) {
            left.push(format!("{p}  not written yet"));
            continue;
        }
        let uses = n["uses"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|u| (u, Wire::Import));
        let hears = n["listens"].as_array().into_iter().flatten().filter_map(|l| l["to"].as_str()).map(|u| (u, Wire::Event));
        for (from, kind) in uses.chain(hears) {
            if !g.edges.contains_key(&(from.into(), p.into(), kind)) {
                left.push(format!("{p}  doesn't {} {from} yet", if kind == Wire::Event { "listen to" } else { "use" }));
            }
        }
    }
    left
}

fn look(g: &Graph, s: &Value) -> String {
    let v = &s["view"];
    let mut out = String::new();
    match (v["reading"].as_str(), v["selected"].as_str()) {
        (Some(p), _) => {
            let _ = writeln!(out, "The person is reading {p}, lines {} to {}.", v["lines"][0], v["lines"][1]);
        }
        (_, Some(p)) => {
            let _ = writeln!(out, "The person has {p} selected.");
        }
        _ => out.push_str("The person has nothing selected.\n"),
    }
    if let Some(l) = v["level"].as_str().filter(|l| !l.is_empty()) {
        let _ = writeln!(out, "They are inside {l}/.");
    }
    let hidden: Vec<&str> = v["hidden"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if !hidden.is_empty() {
        let _ = writeln!(out, "They left {} files out of the patch. Focusing one brings them back.", hidden.join(" and "));
    }
    if let Some(f) = v["filter"].as_str().filter(|f| *f != "all") {
        let _ = writeln!(out, "They are filtering to {f} files.");
    }
    let marks: Vec<String> = s["marks"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| format!("{}  {}  {}", m["path"].as_str().unwrap_or(""), m["state"].as_str().unwrap_or(""), m["text"].as_str().unwrap_or("")))
        .collect();
    let wishes: Vec<String> = s["components"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|w| {
            let with: Vec<&str> = w["with"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            let with = if with.is_empty() { String::new() } else { format!(", with {}", with.join(", ")) };
            format!("{}  {}  (in {}/{with})", w["id"], w["text"].as_str().unwrap_or(""), w["dir"].as_str().filter(|d| !d.is_empty()).unwrap_or("."))
        })
        .collect();
    section(&mut out, "Components they ask for", &wishes, 40);
    section(&mut out, "Marks", &marks, 40);
    if s["plan"].as_array().is_some_and(|p| !p.is_empty()) {
        let left = progress(g, &s["plan"]);
        if left.is_empty() {
            out.push_str("\nEverything in the plan exists and is wired as planned.\n");
        }
        section(&mut out, "Left in the plan", &left, 60);
    }
    out
}

fn plan(g: &Graph, root: &Path, args: &Value) -> Result<String, String> {
    let raw = args["nodes"].as_array().ok_or("`nodes` is missing")?;
    let planned: Vec<String> = raw
        .iter()
        .map(|n| n["path"].as_str().filter(|p| !p.is_empty()).map(|p| tidy(root, p)).ok_or("every node needs a `path`".to_string()))
        .collect::<Result<_, _>>()?;
    // A plan may wire to files it is itself about to add.
    let resolve = |p: &str| -> Result<String, String> {
        let t = tidy(root, p);
        if planned.contains(&t) { Ok(t) } else { find(g, root, p).map_err(|e| format!("{e}; add it to the plan if it is new")) }
    };
    let mut nodes = vec![];
    for (n, path) in raw.iter().zip(&planned) {
        let uses: Vec<String> =
            n["uses"].as_array().into_iter().flatten().filter_map(Value::as_str).map(resolve).collect::<Result<_, _>>()?;
        let mut listens = vec![];
        for l in n["listens"].as_array().into_iter().flatten() {
            listens.push(json!({ "to": resolve(l["to"].as_str().unwrap_or(""))?, "event": l["event"] }));
        }
        nodes.push(json!({ "path": path, "note": n["note"], "functions": n["functions"], "uses": uses, "listens": listens }));
    }
    let s = send(root, json!({ "do": "plan", "nodes": nodes }))?;
    if nodes.is_empty() {
        return Ok("The plan is empty.".into());
    }
    let mut out = format!("The plan is on the patch: {} files.\n", nodes.len());
    section(&mut out, "Left to do", &progress(g, &s["plan"]), 60);
    Ok(out)
}

fn tools() -> Value {
    let path = |what: &str| json!({ "type": "string", "description": format!("{what}, relative to the project root. A unique ending like `bus.js` works too.") });
    let tool = |name: &str, what: &str, props: Value, required: &[&str], reads: bool| {
        json!({
            "name": name, "description": what,
            "inputSchema": { "type": "object", "properties": props, "required": required },
            "annotations": { "readOnlyHint": reads, "openWorldHint": false },
        })
    };
    json!([
        tool("overview", "The project at a glance: size, the errors, the biggest folders, the most used files, the emitters, the outside services (payments, auth, AI, ...) with the files that call them, and the HTTP routes it serves.", json!({}), &[], true),
        tool("inspect", "One file's relationships: exports, what it uses, what uses it and which symbols, events it emits and who listens, the HTTP routes it serves and who calls them, the routes and outside services it calls, and the errors in it.", json!({ "path": path("The file") }), &["path"], true),
        tool("impact", "Every file that depends on this one, directly or through others, including event listeners, by distance. Use before changing an export.", json!({ "path": path("The file") }), &["path"], true),
        tool("trace", "The shortest chain of imports and events between two files.", json!({ "from": path("One file"), "to": path("The other file") }), &["from", "to"], true),
        tool("look", "What the person sees in the window: the file they selected or are reading, the marks on the patch, and what the plan still lacks.", json!({}), &[], true),
        tool("focus", "Move the person's view. One folder enters it (good for showing a single feature or sketch), one file frames it with its neighbours, one file with a line opens its code there, several light them up together, none fits their current level.", json!({
            "paths": { "type": "array", "items": { "type": "string" } },
            "line": { "type": "integer", "minimum": 1 },
        }), &["paths"], false),
        tool("mark", "Put a short tag on a file where the person can see it. `working` animates its outline. `none` takes the mark off.", json!({
            "path": path("The file"),
            "state": { "type": "string", "enum": ["working", "review", "done", "note", "none"] },
            "text": { "type": "string", "description": "A few words." },
        }), &["path", "state"], false),
        tool("plan", "Show what you are about to build. Files that don't exist yet appear as dashed ghosts with dashed cords, and turn solid when you write them. List existing files you will change too, with a note and the functions you will change: the person sees that in place of the file's code while you work, then what you changed, until your turn is over. Replaces the previous plan; an empty list removes it.", json!({
            "nodes": { "type": "array", "items": { "type": "object", "properties": {
                "path": { "type": "string" },
                "note": { "type": "string", "description": "One sentence: for a new file what it is for, for one that exists what you will change. Shown in its box." },
                "functions": { "type": "array", "items": { "type": "string" }, "description": "In a file that exists: the functions you will change or add." },
                "uses": { "type": "array", "items": { "type": "string" }, "description": "Files it will import." },
                "listens": { "type": "array", "items": { "type": "object", "properties": {
                    "to": { "type": "string", "description": "The file that emits." },
                    "event": { "type": "string" },
                }, "required": ["to", "event"] } },
            }, "required": ["path"] } },
        }), &["nodes"], false),
        tool("component", "Say what becomes of a component the person put on the patch (`look` lists them). Call it as soon as you know, before you write files. A new file in the folder they chose: their box turns into it, right where it is. A better place, or a file that already does this: give that path, and the box goes there. Leave `path` out when it isn't needed at all.", json!({
            "id": { "type": "integer", "description": "Its number." },
            "path": { "type": "string", "description": "The main file it becomes or goes into, relative to the project root." },
            "note": { "type": "string", "description": "What it is for, or why it went elsewhere, in one sentence. Shown to the person." },
            "uses": { "type": "array", "items": { "type": "string" }, "description": "Existing files it will import." },
        }), &["id"], false),
        tool("clear", "Take the plan, the marks and the focus off the patch.", json!({}), &[], false),
        tool("open", "Open the Mentat window on this project if it isn't open.", json!({}), &[], false),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A whole session over the real socket, with a stand-in for the window.
    #[test]
    fn session() {
        let dir = std::env::temp_dir().join(format!("mentat-mcp-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let dir = dir.canonicalize().unwrap();
        std::fs::write(dir.join("src/bus.js"), "export const bus = {};").unwrap();
        std::fs::write(dir.join("src/a.js"), "import { bus } from './bus'; bus.emit('go'); export const a = 1;").unwrap();
        std::fs::write(dir.join("src/b.js"), "import { bus } from './bus'; import { a } from './a'; bus.on('go', a);").unwrap();
        // Started in a subfolder, as an agent may be.
        let mut s = Server { start: dir.join("src"), project: None };
        let mut call = |tool: &str, args: Value| {
            let r = s.handle(&json!({ "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": args } })).unwrap();
            let r = &r["result"];
            (r["content"][0]["text"].as_str().unwrap().to_string(), r["isError"] == true)
        };
        let (t, failed) = call("focus", json!({ "paths": ["a.js"] }));
        assert!(failed && t.contains("Call `open` first"), "{t}");

        let shared = link::Shared::default();
        let server = link::serve(&dir, shared.clone(), || {}).expect("socket");
        let (t, _) = call("inspect", json!({ "path": "a.js" }));
        assert!(t.starts_with("src/a.js") && t.contains("Heard by (1)\n  src/b.js: go") && t.contains("Used by (1)\n  src/b.js: a"), "{t}");
        assert!(call("impact", json!({ "path": "bus.js" })).0.starts_with("2 files depend"));
        assert!(call("trace", json!({ "from": "b.js", "to": "bus.js" })).0.contains("is used by"));
        assert!(call("plan", json!({ "nodes": [{ "path": "src/c.js", "uses": ["src/nope.js"] }] })).1);
        let (t, _) = call("plan", json!({ "nodes": [{ "path": "src/c.js", "note": "n", "uses": ["a.js"], "listens": [{ "to": "a.js", "event": "go" }] }] }));
        assert!(t.contains("src/c.js  not written yet"), "{t}");
        assert_eq!(shared.lock().plan["src/c.js"].uses, ["src/a.js"]);
        assert!(!call("mark", json!({ "path": "src/c.js", "state": "working", "text": "writing" })).1);
        std::fs::write(dir.join("src/c.js"), "import { a } from './a';").unwrap();
        let (t, _) = call("look", json!({}));
        assert!(t.contains("src/c.js  doesn't listen to src/a.js yet") && t.contains("working  writing"), "{t}");
        assert!(call("component", json!({ "id": 1 })).1);
        shared.lock().wishes.push(link::Wish { id: 1, text: "a blur".into(), dir: "src".into(), with: vec!["src/a.js".into()] });
        assert!(call("look", json!({})).0.contains("1  a blur  (in src/, with src/a.js)"));
        let (t, failed) = call("component", json!({ "id": 1, "path": "src/blur.js", "note": "softens", "uses": ["a.js"] }));
        assert!(!failed && t.contains("src/blur.js"), "{t}");
        assert_eq!(shared.lock().plan["src/blur.js"].uses, ["src/a.js"]);
        assert_eq!(shared.lock().placed.len(), 1);
        // A folder is marked as one; a mark on nothing is refused, and taking one off never is.
        assert!(!call("mark", json!({ "path": "src", "state": "working" })).1);
        assert!(shared.lock().marks.contains_key("src"));
        let (t, failed) = call("mark", json!({ "path": "src/gone.js", "state": "working" }));
        assert!(failed && !shared.lock().marks.contains_key("src/gone.js"), "{t}");
        let left = shared.lock().marks["src"].clone();
        shared.lock().marks.insert("src/gone.js".into(), left);
        assert!(!call("mark", json!({ "path": "src/gone.js", "state": "none" })).1);
        assert!(!shared.lock().marks.contains_key("src/gone.js"));
        // The calls above were an agent's; another window asking whether this one is there is none.
        assert!(shared.lock().heard.is_some());
        shared.lock().heard = None;
        assert!(link::serve(&dir, link::Shared::default(), || {}).is_none(), "one window for a project");
        assert!(shared.lock().heard.is_none());
        assert!(!call("clear", json!({})).1);
        assert!(shared.lock().marks.is_empty() && shared.lock().plan.is_empty());
        drop(server);
        assert!(call("look", json!({})).1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
