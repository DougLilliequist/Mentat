//! HTTP between files: the routes a file serves and the requests it sends, found the same way in every language from its
//! highlighted code (code and strings apart, comments left out), and which request reaches which route. Only what has
//! evidence counts: a route needs a server (an `app`, a router, a decorator or an annotation) and a handler; a request
//! needs a known client (`fetch`, `axios`, `requests`, `http.Get`, `HttpClient`, …). A wrong cord is worse than none.

use crate::lang::{Lang, Line, Tok};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    /// `GET`, `POST`, …, or `*` for any.
    pub method: String,
    /// `/api/users/*`: `*` is one segment of any value, `**` the rest.
    pub path: String,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub method: String,
    /// The service called, for one outside the project; `None` for the app's own server (a bare path, localhost, or a
    /// base URL that isn't written in the file).
    pub host: Option<String>,
    pub path: String,
    pub line: usize,
}

impl Request {
    /// `GET /v1/charges`, as a cord or a list names it.
    pub fn label(&self) -> String {
        format!("{} {}", self.method, self.path)
    }
}

impl Route {
    pub fn label(&self) -> String {
        format!("{} {}", self.method, self.path)
    }
}

#[derive(Clone, Debug, PartialEq)]
enum T<'a> {
    Id(&'a str),
    /// A string's text, without its quotes.
    Str(&'a str),
    P(char),
}

struct Tk<'a> {
    t: T<'a>,
    line: usize,
}

fn lex(lines: &[Line]) -> Vec<Tk<'_>> {
    let mut out: Vec<Tk> = vec![];
    for (i, l) in lines.iter().enumerate() {
        let line = i + 1;
        for &(a, b, tok) in &l.spans {
            let text = &l.text[a..b];
            match tok {
                Tok::Comment => {}
                Tok::Str => {
                    // Python's f"…", r"…": the letters before the quote are part of the string.
                    if let Some(Tk { t: T::Id(p), .. }) = out.last()
                        && p.len() <= 2
                        && p.chars().all(|c| "fFrRbBuU".contains(c))
                        && l.text[..a].ends_with(*p)
                    {
                        out.pop();
                    }
                    let q = |c: char| matches!(c, '"' | '\'' | '`');
                    out.push(Tk { t: T::Str(text.trim_start_matches(q).trim_end_matches(q)), line });
                }
                Tok::Text | Tok::Key => {
                    let mut chars = text.char_indices().peekable();
                    while let Some((k, c)) = chars.next() {
                        if c.is_alphabetic() || c == '_' || c == '$' {
                            let mut end = k + c.len_utf8();
                            while let Some(&(j, d)) = chars.peek() {
                                if !(d.is_alphanumeric() || d == '_' || d == '$') {
                                    break;
                                }
                                end = j + d.len_utf8();
                                chars.next();
                            }
                            out.push(Tk { t: T::Id(&text[k..end]), line });
                        } else if c.is_ascii_digit() {
                            while chars.peek().is_some_and(|&(_, d)| d.is_alphanumeric() || d == '.') {
                                chars.next();
                            }
                        } else if !c.is_whitespace() {
                            out.push(Tk { t: T::P(c), line });
                        }
                    }
                }
            }
        }
    }
    out
}

/// Functions that send a request, whatever they are called on.
const CLIENT_FN: &[&str] = &[
    "fetch", "$fetch", "ofetch", "usefetch", "uselazyfetch", "urlopen", "websocket", "eventsource", "getasync", "postasync",
    "putasync", "deleteasync", "patchasync", "getstringasync", "getfromjsonasync", "postasjsonasync", "putasjsonasync",
    "getforobject", "getforentity", "postforobject", "postforentity", "newrequest", "newrequestwithcontext", "axios", "ky", "got",
    "superagent",
];
/// Of those, the names common enough that the object they are on must be the page's own (`cache.fetch` is a lookup).
const GLOBAL_FN: &[&str] = &["fetch", "$fetch", "ofetch", "usefetch", "uselazyfetch", "websocket", "eventsource", "axios", "ky", "got", "superagent"];
const GLOBALS: &[&str] = &["this", "window", "globalthis", "self", "event"];
/// What clients are called; also any variable made from one (`axios.create`, `httpx.Client`).
const CLIENT_OBJ: &[&str] = &[
    "axios", "ky", "got", "superagent", "requests", "httpx", "http", "https", "$http", "httparty", "faraday", "restclient", "aiohttp", "reqwest", "ureq",
    "af", "alamofire",
];
/// What a client's call that sends a request is called.
const SENDS: &[&str] = &["get", "post", "put", "patch", "delete", "del", "head", "options", "request", "fetch"];
/// actix's route attributes: `#[get("/x")]`.
const RUST_ROUTES: &[&str] = &["get", "post", "put", "patch", "delete", "head"];
/// What makes a client, for the variables named after them.
const CLIENT_MAKERS: &[&str] = &["create", "extend"];
/// Makers that make a client whatever they are called on (`httpx.Client()`, `new HttpClient()`).
const CLIENT_TYPES: &[&str] = &["client", "asyncclient", "session", "clientsession", "httpclient", "newclient"];
/// What servers and routers are called; also any variable made from one (`express()`, `FastAPI()`, `chi.NewRouter()`).
const SERVER_OBJ: &[&str] = &["app", "router", "mux", "fastify", "bp", "blueprint", "route", "$app", "$router", "api_router"];
const SERVER_MAKERS: &[&str] =
    &["express", "router", "flask", "fastapi", "apirouter", "blueprint", "hono", "fastify", "koa", "newrouter", "newservemux", "webapplication"];
/// Makers with common names, which make a server only from a web framework (`echo.New()`, `gin.Default()`, `AppFactory::create()`).
const GENERIC_MAKERS: &[&str] = &["new", "default", "create", "build", "application", "createbuilder"];
const FRAMEWORKS: &[&str] = &["echo", "gin", "fiber", "chi", "mux", "sinatra", "appfactory", "webapplication", "builder", "express", "hono", "koa"];
/// Calls that register a route, with the method they serve.
const VERBS: &[(&str, &str)] = &[
    ("get", "GET"), ("post", "POST"), ("put", "PUT"), ("patch", "PATCH"), ("delete", "DELETE"), ("del", "DELETE"), ("head", "HEAD"),
    ("options", "OPTIONS"), ("all", "*"), ("any", "*"), ("match", "*"), ("route", "*"), ("handle", "*"), ("handlefunc", "*"),
    ("mapget", "GET"), ("mappost", "POST"), ("mapput", "PUT"), ("mapdelete", "DELETE"), ("mappatch", "PATCH"), ("mapmethods", "*"),
    ("api_route", "*"), ("websocket", "WS"), ("getmapping", "GET"), ("postmapping", "POST"), ("putmapping", "PUT"),
    ("deletemapping", "DELETE"), ("patchmapping", "PATCH"), ("requestmapping", "*"), ("path", "*"), ("re_path", "*"),
    ("httpget", "GET"), ("httppost", "POST"), ("httpput", "PUT"), ("httpdelete", "DELETE"), ("httppatch", "PATCH"),
];
/// Register a route whatever object they are on.
const SERVER_ONLY: &[&str] = &["handlefunc", "handle", "mapget", "mappost", "mapput", "mapdelete", "mappatch", "mapmethods", "api_route"];
/// Words that start a handler among the arguments.
const HANDLER: &[&str] = &["function", "fn", "func", "lambda", "async", "proc", "do", "to", "controller", "action", "view"];

fn verb(name: &str) -> Option<&'static str> {
    VERBS.iter().find(|v| v.0 == name).map(|v| v.1)
}

fn method_of_call(name: &str) -> String {
    let m = ["get", "post", "put", "patch", "delete"].into_iter().find(|v| name.starts_with(v) || name.ends_with(v));
    match name {
        "websocket" => "WS".into(),
        "eventsource" => "SSE".into(),
        _ => m.map_or("GET".into(), str::to_uppercase),
    }
}

/// The routes a file serves and the requests it sends.
pub fn scan(lang: Lang, lines: &[Line]) -> (Vec<Route>, Vec<Request>) {
    let t = lex(lines);
    let id = |i: usize| id_at(&t, i);
    let p = |i: usize, c: char| is_p(&t, i, c);
    let decorates = matches!(lang, Lang::Python | Lang::Java | Lang::Kotlin | Lang::Scala | Lang::Js | Lang::Ts | Lang::Tsx);
    // Strings named once in the file (`const API = "https://…"`), and clients and servers made in it.
    let mut consts: BTreeMap<&str, String> = BTreeMap::new();
    let mut clients: BTreeMap<String, Option<String>> = CLIENT_OBJ.iter().map(|c| (c.to_string(), None)).collect();
    let mut servers: BTreeSet<String> = SERVER_OBJ.iter().map(|s| s.to_string()).collect();
    for i in 0..t.len() {
        let Some(name) = id(i) else { continue };
        // name [: type] = / := …
        let mut j = i + 1;
        if p(j, ':') && !p(j + 1, '=') {
            j += 1;
            while j < t.len() && j < i + 6 && !p(j, '=') {
                j += 1;
            }
        }
        if p(j, ':') && p(j + 1, '=') {
            j += 1;
        }
        if !p(j, '=') || p(j + 1, '=') || p(j + 1, '>') {
            continue;
        }
        j += 1;
        if let Some(Tk { t: T::Str(s), .. }) = t.get(j)
            && !matches!(t.get(j + 1), Some(Tk { t: T::P('+' | '.' | '%'), .. }))
        {
            consts.insert(name, s.to_string());
            continue;
        }
        // new X(…), X(…), a.b.X(…): what made it.
        let mut k = j + usize::from(id(j) == Some("new"));
        let mut last = None;
        while let Some(w) = id(k) {
            last = Some(w.to_lowercase());
            if p(k + 1, '.') || (p(k + 1, ':') && p(k + 2, ':')) {
                k += if p(k + 1, '.') { 2 } else { 3 };
            } else {
                break;
            }
        }
        let (Some(maker), true) = (last, p(k + 1, '(')) else { continue };
        let first = id(j).map(str::to_lowercase).unwrap_or_default();
        if (CLIENT_OBJ.contains(&first.as_str()) && (CLIENT_MAKERS.contains(&maker.as_str()) || CLIENT_TYPES.contains(&maker.as_str()))) || CLIENT_TYPES.contains(&maker.as_str()) {
            let base = arg_named(&t, k + 1, &["baseurl", "base_url", "prefixurl", "baseaddress"]).map(|s| s.to_string());
            clients.insert(name.to_lowercase(), base);
        } else if SERVER_MAKERS.contains(&maker.as_str()) || (GENERIC_MAKERS.contains(&maker.as_str()) && FRAMEWORKS.contains(&first.as_str())) {
            servers.insert(name.to_lowercase());
        }
    }
    let mut routes = vec![];
    let mut requests = vec![];
    // A prefix for the whole file (`APIRouter(prefix="/api")`, a controller's `@RequestMapping("/api")`).
    let mut prefix = String::new();
    // A controller's own prefix, for the annotations on its methods only.
    let mut class_prefix = String::new();
    for i in 0..t.len() {
        let line = t[i].line;
        // @app.get("/x"), @GetMapping("/x"), [HttpGet("x")], [Route("api/[controller]")], #[get("/x")]
        let at = (p(i, '@') && decorates)
            || (p(i, '[') && lang == Lang::CSharp && starts_statement(&t, i))
            || (p(i, '[') && lang == Lang::Rust && p(i.wrapping_sub(1), '#'));
        if at && let Some(chain) = chain_at(&t, i + 1) {
            let name = chain.names.last().map(|n| n.to_lowercase()).unwrap_or_default();
            let path = if p(chain.end, '(') { first_str(&t, chain.end) } else { Some(String::new()) };
            let on_server = chain.names.len() > 1 && servers.contains(&chain.names[chain.names.len() - 2].to_lowercase());
            let annotation = chain.names.len() == 1 && (name.contains("mapping") || name.starts_with("http") || name == "route" || (lang == Lang::Rust && RUST_ROUTES.contains(&name.as_str())));
            let known = verb(&name).is_some() && (on_server || annotation) && path.as_ref().is_some_and(|p| !on_server || p.starts_with('/'));
            let jaxrs = name == "path" && chain.names.len() == 1 && p(i, '@') && path.as_ref().is_some_and(|p| p.starts_with('/'));
            if let (true, Some(path)) = (known || jaxrs, path) {
                let after = if p(chain.end, '(') { skip_parens(&t, chain.end) + 1 } else { chain.end };
                if let Some(class) = class_after(&t, after) {
                    // On the class: a prefix for its methods.
                    class_prefix = path.replace("[controller]", &class.trim_end_matches("Controller").to_lowercase());
                    continue;
                }
                let method = kwarg_method(&t, chain.end).unwrap_or_else(|| verb(&name).unwrap_or("*").into());
                // `@router.get` takes the router's prefix; `@GetMapping` and `[HttpGet]` their class's.
                let base = if chain.names.len() > 1 { &prefix } else { &class_prefix };
                if let Some(r) = route(&method, &join(base, &path), line) {
                    routes.push(r);
                }
                continue;
            }
        }
        // APIRouter(prefix="/api"), Blueprint(…, url_prefix="/api")
        if let Some(w) = id(i)
            && matches!(w, "prefix" | "url_prefix")
            && p(i + 1, '=')
            && let Some(Tk { t: T::Str(s), .. }) = t.get(i + 2)
        {
            prefix = s.to_string();
        }
        // Rails: resources :users
        if let Some("resources" | "resource") = id(i)
            && lang == Lang::Ruby
            && p(i + 1, ':')
            && let Some(n) = id(i + 2)
            && starts_statement(&t, i)
        {
            routes.extend(route("*", &format!("/{n}"), line));
            routes.extend(route("*", &format!("/{n}/*"), line));
            continue;
        }
        // axum: `Router::new().route("/x", get(h))`, on from a call.
        let chained = lang == Lang::Rust && id(i) == Some("route") && p(i.wrapping_sub(1), '.') && p(i.wrapping_sub(2), ')');
        // Calls: a.b.c(…), A::b(…), $a->b(…), and Ruby's `get '/x' do`.
        if !chained && p(i.wrapping_sub(1), '.') || p(i.wrapping_sub(1), '>') || (p(i.wrapping_sub(1), ':') && p(i.wrapping_sub(2), ':')) || p(i.wrapping_sub(1), '@') {
            continue;
        }
        let Some(chain) = chain_at(&t, i) else { continue };
        let Some(callee) = chain.names.last().map(|n| n.to_lowercase()) else { continue };
        let object = (chain.names.len() > 1).then(|| chain.names[chain.names.len() - 2].to_lowercase());
        let paren = p(chain.end, '(');
        let bare = !paren && chain.names.len() == 1 && matches!(t.get(chain.end), Some(Tk { t: T::Str(_), .. })) && starts_statement(&t, i);
        if !paren && !bare {
            continue;
        }
        let sends = SENDS.contains(&callee.as_str());
        let global = object.as_ref().is_none_or(|o| GLOBALS.contains(&o.as_str()));
        let client = (CLIENT_FN.contains(&callee.as_str()) && (global || !GLOBAL_FN.contains(&callee.as_str())) && object.as_ref().is_none_or(|o| !servers.contains(o)))
            || (sends && object.as_ref().is_some_and(|o| clients.contains_key(o)));
        // A route needs its server: a known one, Sinatra's bare `get`, or the chain axum builds.
        let server_obj = match &object {
            None => lang == Lang::Ruby || chained,
            Some(o) => servers.contains(o) || (o == "http" && SERVER_ONLY.contains(&callee.as_str())),
        };
        let registers = SERVER_ONLY.contains(&callee.as_str()) || verb(&callee).is_some();
        // Most calls are neither: leave them before their arguments are read.
        if !(client || (server_obj && registers)) {
            continue;
        }
        let args = if paren { chain.end + 1 } else { chain.end };
        let close = if paren { skip_parens(&t, chain.end) } else { line_end(&t, args) };
        // Go's NewRequest("GET", url, …): the method first.
        let (method_arg, url_at) = match callee.as_str() {
            "newrequest" => (first_str(&t, chain.end), next_arg(&t, args, close)),
            "newrequestwithcontext" => {
                let m = next_arg(&t, args, close);
                (m.and_then(|m| str_at(&t, m)), m.and_then(|m| next_arg(&t, m, close)))
            }
            _ => (None, Some(args)),
        };
        let Some(url_at) = url_at else { continue };
        let Some((url, end)) = url_expr(&t, url_at, close, &consts) else { continue };
        let handler = || {
            let rest = &t[end.min(close)..close];
            let after = t.get(close + usize::from(paren)).map(|k| &k.t);
            has_handler(rest)
                || (!paren && after.is_some_and(|a| matches!(a, T::Id("do") | T::P('{'))))
                || (paren && matches!(after, Some(T::P('{')) | Some(T::Id("do"))) && t.get(close + 1).is_some_and(|k| k.line == t[close].line))
        };
        // Its path is the whole path, or `GET /x` (Go); Laravel's may leave out the first `/`.
        let routed = url.starts_with('/') || method_path(&url).is_some() || (lang == Lang::Php && object.as_deref() == Some("route"));
        if server_obj && routed && !client && (SERVER_ONLY.contains(&callee.as_str()) || (verb(&callee).is_some() && handler())) {
            let method = kwarg_method(&t, chain.end).unwrap_or_else(|| verb(&callee).unwrap_or("*").into());
            if let Some(r) = route(&method, &join(&prefix, &url), line) {
                routes.push(r);
            }
        } else if client {
            let base = object.as_ref().and_then(|o| clients.get(o).cloned().flatten());
            let url = match base {
                Some(b) if !url.contains("://") => format!("{}/{}", b.trim_end_matches('/'), url.trim_start_matches('/')),
                _ => url,
            };
            let method = method_arg.or_else(|| kwarg_method(&t, chain.end)).unwrap_or_else(|| method_of_call(&callee));
            if let Some(r) = request(&method, &url, line) {
                requests.push(r);
            }
        }
    }
    routes.dedup();
    requests.dedup();
    (routes, requests)
}

struct Chain<'a> {
    names: Vec<&'a str>,
    /// The token after it.
    end: usize,
}

/// `a.b.c`, `A::b`, `$a->b`, `this.http.get` from `i`.
fn chain_at<'a>(t: &[Tk<'a>], i: usize) -> Option<Chain<'a>> {
    let mut names = vec![];
    let mut k = i;
    while let Some(Tk { t: T::Id(n), .. }) = t.get(k) {
        names.push(*n);
        let pc = |j: usize, c: char| is_p(t, j, c);
        let next_id = |j: usize| id_at(t, j).is_some();
        if pc(k + 1, '.') && next_id(k + 2) {
            k += 2;
        } else if (pc(k + 1, ':') && pc(k + 2, ':') || pc(k + 1, '-') && pc(k + 2, '>')) && next_id(k + 3) {
            k += 3;
        } else {
            k += 1;
            break;
        }
    }
    (!names.is_empty()).then_some(Chain { names, end: k })
}

/// The token after the bracket that closes the one at `open`.
fn skip_parens(t: &[Tk], open: usize) -> usize {
    let mut depth = 0i32;
    for (k, tk) in t.iter().enumerate().skip(open) {
        match tk.t {
            T::P('(' | '[' | '{') => depth += 1,
            T::P(')' | ']' | '}') => {
                depth -= 1;
                if depth <= 0 {
                    return k;
                }
            }
            _ => {}
        }
    }
    t.len()
}

fn line_end(t: &[Tk], i: usize) -> usize {
    let line = t.get(i).map_or(0, |k| k.line);
    (i..t.len()).find(|&k| t[k].line != line).unwrap_or(t.len())
}

fn starts_statement(t: &[Tk], i: usize) -> bool {
    i == 0 || t[i - 1].line != t[i].line || matches!(t[i - 1].t, T::P(';' | '{'))
}

fn is_p(t: &[Tk], i: usize, c: char) -> bool {
    matches!(t.get(i), Some(Tk { t: T::P(x), .. }) if *x == c)
}

fn id_at<'a>(t: &[Tk<'a>], i: usize) -> Option<&'a str> {
    match t.get(i) {
        Some(Tk { t: T::Id(s), .. }) => Some(*s),
        _ => None,
    }
}

fn str_at(t: &[Tk], i: usize) -> Option<String> {
    match t.get(i) {
        Some(Tk { t: T::Str(s), .. }) => Some(s.to_string()),
        _ => None,
    }
}

/// The first string among the arguments of the call whose bracket is at `open`, at its own depth.
fn first_str(t: &[Tk], open: usize) -> Option<String> {
    let close = skip_parens(t, open);
    let mut depth = 0;
    for tk in t.get(open + 1..close).unwrap_or_default() {
        match &tk.t {
            T::P('(' | '[' | '{') => depth += 1,
            T::P(')' | ']' | '}') => depth -= 1,
            T::Str(s) if depth == 0 => return Some(s.to_string()),
            _ => {}
        }
    }
    None
}

/// Where the argument after the one at `i` starts.
fn next_arg(t: &[Tk], i: usize, close: usize) -> Option<usize> {
    let mut depth = 0;
    for (k, tk) in t.iter().enumerate().take(close).skip(i) {
        match tk.t {
            T::P('(' | '[' | '{') => depth += 1,
            T::P(')' | ']' | '}') => depth -= 1,
            T::P(',') if depth == 0 => return Some(k + 1),
            _ => {}
        }
    }
    None
}

/// A string given by one of `names` among the arguments (`baseURL: "…"`, `base_url="…"`).
fn arg_named<'a>(t: &'a [Tk], open: usize, names: &[&str]) -> Option<&'a str> {
    let close = skip_parens(t, open);
    (open..close).find_map(|k| match (&t[k].t, t.get(k + 1).map(|x| &x.t), t.get(k + 2).map(|x| &x.t)) {
        (T::Id(n), Some(T::P(':' | '=')), Some(T::Str(s))) if names.contains(&n.to_lowercase().as_str()) => Some(*s),
        _ => None,
    })
}

/// `method: 'POST'`, `methods=["POST"]`, `method = RequestMethod.POST` among the arguments.
fn kwarg_method(t: &[Tk], open: usize) -> Option<String> {
    if !matches!(t.get(open), Some(Tk { t: T::P('('), .. })) {
        return None;
    }
    let close = skip_parens(t, open);
    let at = (open..close).find(|&k| matches!(t[k].t, T::Id("method" | "methods")))?;
    t[at + 1..close.min(at + 8)].iter().find_map(|k| match &k.t {
        T::Str(s) => Some(s.to_uppercase()),
        T::Id(w) if verb(&w.to_lowercase()).is_some() && w.chars().all(|c| c.is_ascii_uppercase()) => Some(w.to_string()),
        _ => None,
    })
}

/// A handler among the rest of a call's arguments: a function, a lambda, a block, or a name of one.
fn has_handler(rest: &[Tk]) -> bool {
    let mut depth = 0;
    let mut start = false;
    for (k, tk) in rest.iter().enumerate() {
        match &tk.t {
            T::P(',') if depth == 0 => start = true,
            T::P('(' | '[' | '{') => {
                if start && depth == 0 && tk.t == T::P('[') {
                    return true;
                }
                depth += 1;
                start = false;
            }
            T::P(')' | ']' | '}') => depth -= 1,
            T::P('=' | '-') if matches!(rest.get(k + 1), Some(Tk { t: T::P('>'), .. })) => return true,
            T::Id(w) if HANDLER.contains(&w.to_lowercase().as_str()) => return true,
            T::Id(_) if start && depth == 0 => return true,
            _ => start = false,
        }
    }
    false
}

/// The URL an argument builds, from strings, the file's constants and `*` for anything else, and where it ends.
fn url_expr(t: &[Tk], i: usize, close: usize, consts: &BTreeMap<&str, String>) -> Option<(String, usize)> {
    let mut out = String::new();
    let mut any_str = false;
    // Parts are joined by `+` or `.`; anything else after one ends the URL (`get '/x' do`).
    let mut joined = true;
    let mut k = i;
    while k < close {
        let part = matches!(t[k].t, T::Str(_) | T::Id(_) | T::P('('));
        if part && !joined {
            break;
        }
        joined = !part;
        match &t[k].t {
            T::Str(s) => {
                out.push_str(&fill(s, consts));
                any_str = true;
            }
            T::Id(n) => match consts.get(n) {
                Some(v) => {
                    out.push_str(v);
                    any_str = true;
                }
                None if !out.ends_with('*') => out.push('*'),
                None => {}
            },
            T::P('+' | '.') => {}
            T::P('(') => {
                k = skip_parens(t, k);
                if !out.ends_with('*') {
                    out.push('*');
                }
            }
            // `"/x/%s" % id`: the string is all there is.
            T::P('%') => {
                k = (k..close).find(|&j| matches!(t[j].t, T::P(','))).unwrap_or(close);
                break;
            }
            _ => break,
        }
        k += 1;
    }
    any_str.then_some((out, k))
}

/// After an annotation: the name of the class it is on, if it is on one.
fn class_after(t: &[Tk], mut k: usize) -> Option<String> {
    const MODS: &[&str] = &["public", "private", "protected", "internal", "abstract", "sealed", "static", "final", "partial", "open", "data", "export", "default"];
    while k < t.len() {
        match &t[k].t {
            T::P(']') => k += 1,
            T::P('@') | T::P('[') => {
                k = chain_at(t, k + 1).map_or(k + 1, |c| if matches!(t.get(c.end), Some(Tk { t: T::P('('), .. })) { skip_parens(t, c.end) + 1 } else { c.end });
            }
            T::Id(w) if MODS.contains(w) => k += 1,
            T::Id("class" | "interface" | "object" | "record") => {
                return match t.get(k + 1) {
                    Some(Tk { t: T::Id(n), .. }) => Some(n.to_string()),
                    _ => None,
                };
            }
            _ => return None,
        }
    }
    None
}

/// A template's holes that name one of the file's constants, filled in: `f"{BASE}/chat"`, `${API}/users`.
fn fill(s: &str, consts: &BTreeMap<&str, String>) -> String {
    let mut out = s.to_string();
    if !s.contains(['{', '(']) {
        return out;
    }
    for (name, value) in consts {
        for hole in [format!("${{{name}}}"), format!("#{{{name}}}"), format!("{{{name}}}"), format!("\\({name})")] {
            out = out.replace(&hole, value);
        }
    }
    out
}

fn join(prefix: &str, path: &str) -> String {
    if prefix.is_empty() || path.contains("://") {
        return path.into();
    }
    format!("{}/{}", prefix.trim_end_matches('/'), path.trim_start_matches('/'))
}

/// `${id}`, `{id}`, `#{id}`, `\(id)`, `$id`, `%s`, `<int:id>`, `:id`, `[id]` all as `*`; `[...rest]` as `**`.
fn holes(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        let close = match (c, chars.peek()) {
            ('$' | '#', Some('{')) => {
                chars.next();
                Some('}')
            }
            ('\\', Some('(')) => {
                chars.next();
                Some(')')
            }
            ('{', _) => Some('}'),
            ('<', _) => Some('>'),
            ('[', _) => Some(']'),
            _ => None,
        };
        if let Some(close) = close {
            let inner: String = chars.by_ref().take_while(|&d| d != close).collect();
            out.push_str(if inner.starts_with("...") || inner.starts_with("[...") { "**" } else { "*" });
        } else if c == '$' && chars.peek().is_some_and(|d| d.is_alphabetic()) {
            while chars.peek().is_some_and(|d| d.is_alphanumeric() || *d == '_') {
                chars.next();
            }
            out.push('*');
        } else if c == '%' && chars.peek().is_some_and(|d| "sdvqfx".contains(*d)) {
            chars.next();
            out.push('*');
        } else {
            out.push(c);
        }
    }
    out
}

/// A route's or request's path as segments, `*` for any one and `**` for the rest.
fn segments(path: &str) -> String {
    let path = path.split(['?', '#']).next().unwrap_or("");
    let segs: Vec<&str> = path
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .map(|s| if s == "**" { "**" } else if s.contains('*') || s.starts_with(':') { "*" } else { s })
        .collect();
    format!("/{}", segs.join("/"))
}

/// Go 1.22's `"GET /users/{id}"`: the method, then the path.
fn method_path(s: &str) -> Option<(&str, &str)> {
    s.split_once(' ').filter(|(m, rest)| !m.is_empty() && m.chars().all(|c| c.is_ascii_uppercase()) && rest.starts_with('/'))
}

fn route(method: &str, path: &str, line: usize) -> Option<Route> {
    let path = holes(path);
    let (method, path) = match method_path(&path) {
        Some((m, rest)) => (m.to_string(), rest.to_string()),
        None => (method.to_uppercase(), path),
    };
    if path.contains("://") || path.contains(' ') {
        return None;
    }
    Some(Route { method, path: segments(&path), line })
}

fn request(method: &str, url: &str, line: usize) -> Option<Request> {
    let url = holes(url);
    let (whole, base) = (url.contains("://"), url.starts_with('*'));
    let (host, path) = match url.split_once("://") {
        Some((_, rest)) => {
            let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
            let host = host.rsplit('@').next().unwrap_or(host).split(':').next().unwrap_or(host).to_lowercase();
            let own = host.is_empty() || host.contains('*') || matches!(host.as_str(), "localhost" | "127.0.0.1" | "0.0.0.0" | "[::1]");
            (if own { None } else { Some(host) }, path.to_string())
        }
        // A base the file doesn't name (`${API}/users`): the path after it, to this app's routes.
        None if url.starts_with('*') => (None, url.split_once('/').map_or(String::new(), |x| x.1.to_string())),
        None => (None, url),
    };
    // A path of the app's own starts at its root: `fetch('data.json')` or `./model.bin` is a file next to the page.
    if host.is_none() && !path.starts_with('/') && !whole && !base {
        return None;
    }
    let path = segments(&path);
    if host.is_none() && path == "/" {
        return None;
    }
    Some(Request { method: method.to_uppercase(), host, path, line })
}

/// The routes a file serves by its path alone: Next.js (`pages/api`, `app/**/route.ts`), SvelteKit (`+server.ts`) and
/// Nuxt (`server/api`, `server/routes`). `exports` names the methods where the framework uses them.
pub fn file_routes(path: &str, exports: &[String]) -> Vec<Route> {
    let (stem, ext) = path.rsplit_once('.').unwrap_or((path, ""));
    if !matches!(ext, "js" | "ts" | "mjs" | "mts" | "jsx" | "tsx") {
        return vec![];
    }
    // The methods a handler exports. Only `pages/api` serves every method from one default export.
    let methods: Vec<String> = exports.iter().filter(|e| matches!(e.as_str(), "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS")).cloned().collect();
    let clean = |parts: &[&str]| -> String {
        let kept: Vec<&str> = parts.iter().copied().filter(|p| !(p.starts_with('(') && p.ends_with(')')) && !p.starts_with('@')).collect();
        kept.join("/")
    };
    let parts: Vec<&str> = stem.split('/').collect();
    let at = |name: &str| parts.iter().rposition(|p| *p == name);
    let url = if let Some(i) = parts.windows(2).position(|w| w == ["pages", "api"]) {
        let mut rest = parts[i + 1..].to_vec();
        if rest.last() == Some(&"index") {
            rest.pop();
        }
        return route("*", &clean(&rest), 1).into_iter().collect();
    } else if parts.last() == Some(&"route") && let Some(i) = at("app") {
        Some(clean(&parts[i + 1..parts.len() - 1]))
    } else if parts.last() == Some(&"+server") && let Some(i) = at("routes") {
        Some(clean(&parts[i + 1..parts.len() - 1]))
    } else if let Some(i) = parts.windows(2).position(|w| w == ["server", "api"] || w == ["server", "routes"]) {
        let mut rest = parts[i + 1..].to_vec();
        if rest.first() == Some(&"routes") {
            rest.remove(0);
        }
        // users/[id].get → GET /api/users/*
        let mut method = None;
        if let Some(last) = rest.last_mut()
            && let Some((name, m)) = last.rsplit_once('.')
            && verb(m).is_some()
        {
            method = Some(m.to_uppercase());
            *last = name;
        }
        if rest.last() == Some(&"index") {
            rest.pop();
        }
        let url = clean(&rest);
        return route(method.as_deref().unwrap_or("*"), &url, 1).into_iter().collect();
    } else {
        None
    };
    let Some(url) = url else { return vec![] };
    methods.iter().filter_map(|m| route(m, &url, 1)).collect()
}

/// How well a request's path fits a route's: the whole path (2), or its end, for a router mounted under a prefix that
/// lives in another file (1). `None` when it doesn't.
pub fn fits(req: &Request, route: &Route) -> Option<u8> {
    if !(route.method == "*" || req.method == route.method || (req.method == "GET" && route.method == "HEAD")) {
        return None;
    }
    let r: Vec<&str> = req.path.split('/').filter(|s| !s.is_empty()).collect();
    let s: Vec<&str> = route.path.split('/').filter(|s| !s.is_empty()).collect();
    let same = |a: &str, b: &str| a == "*" || b == "*" || a.eq_ignore_ascii_case(b);
    let whole = |r: &[&str], s: &[&str]| -> bool {
        match s.iter().position(|x| *x == "**") {
            Some(k) => r.len() > k && r.iter().zip(&s[..k]).all(|(a, b)| same(a, b)),
            None => r.len() == s.len() && r.iter().zip(s).all(|(a, b)| same(a, b)),
        }
    };
    if whole(&r, &s) {
        return Some(2);
    }
    // A mounted router: its own path with at least one fixed part, at the end of the request's.
    let fixed = s.iter().any(|x| !x.contains('*'));
    (fixed && r.len() > s.len() && whole(&r[r.len() - s.len()..], &s)).then_some(1)
}

/// Outside services a team pays for or logs in with, known by their libraries and their hosts.
pub struct Known {
    pub name: &'static str,
    pub kind: &'static str,
    /// Package names, lower case: the whole name, or its start before `/` or `.`; one ending in `/` is a scope.
    packages: &'static [&'static str],
    /// Host names, or the domains they end in.
    hosts: &'static [&'static str],
}

const fn k(name: &'static str, kind: &'static str, packages: &'static [&'static str], hosts: &'static [&'static str]) -> Known {
    Known { name, kind, packages, hosts }
}

/// The more particular first: Firebase Auth before Firebase.
pub const KNOWN: &[Known] = &[
    k("Stripe", "payments", &["stripe", "@stripe/", "github.com/stripe/stripe-go", "com.stripe", "stripe.net"], &["stripe.com"]),
    k("PayPal", "payments", &["@paypal/", "paypalrestsdk", "paypal-rest-sdk", "paypalcheckoutsdk", "com.paypal"], &["paypal.com"]),
    k("Braintree", "payments", &["braintree", "com.braintreegateway"], &["braintreegateway.com"]),
    k("Adyen", "payments", &["@adyen/", "adyen", "com.adyen"], &["adyen.com"]),
    k("Klarna", "payments", &["@klarna/"], &["klarna.com"]),
    k("Paddle", "payments", &["@paddle/"], &["paddle.com"]),
    k("Lemon Squeezy", "payments", &["@lemonsqueezy/"], &["lemonsqueezy.com"]),
    k("Mollie", "payments", &["@mollie/", "mollie"], &["mollie.com"]),
    k("Firebase Auth", "auth", &["firebase/auth", "@firebase/auth", "firebase-admin/auth", "firebase_admin.auth"], &["identitytoolkit.googleapis.com", "securetoken.googleapis.com"]),
    k("Auth0", "auth", &["@auth0/", "auth0", "com.auth0"], &["auth0.com"]),
    k("Clerk", "auth", &["@clerk/", "clerk"], &["clerk.com", "clerk.dev", "clerk.accounts.dev"]),
    k("Auth.js", "auth", &["next-auth", "@auth/"], &[]),
    k("Better Auth", "auth", &["better-auth"], &[]),
    k("Lucia", "auth", &["lucia", "@lucia-auth/"], &[]),
    k("Passport", "auth", &["passport"], &[]),
    k("Okta", "auth", &["@okta/", "okta", "com.okta"], &["okta.com", "oktapreview.com"]),
    k("Cognito", "auth", &["amazon-cognito-identity-js", "@aws-sdk/client-cognito-identity-provider", "@aws-amplify/auth"], &["amazoncognito.com"]),
    k("Keycloak", "auth", &["keycloak-js", "keycloak-connect", "python-keycloak", "keycloak", "org.keycloak"], &[]),
    k("WorkOS", "auth", &["@workos-inc/", "workos"], &["workos.com"]),
    k("Supabase", "backend", &["@supabase/", "supabase"], &["supabase.co"]),
    k("Firebase", "backend", &["firebase", "@firebase/", "firebase-admin", "firebase_admin", "com.google.firebase"], &["firebaseio.com", "firestore.googleapis.com"]),
    k("OpenAI", "AI", &["openai", "com.openai"], &["openai.com"]),
    k("Anthropic", "AI", &["@anthropic-ai/", "anthropic", "com.anthropic"], &["anthropic.com"]),
    k("Gemini", "AI", &["@google/generative-ai", "@google/genai", "google.generativeai", "google.genai"], &["generativelanguage.googleapis.com"]),
    k("Replicate", "AI", &["replicate"], &["replicate.com"]),
    k("Hugging Face", "AI", &["@huggingface/", "huggingface_hub"], &["huggingface.co"]),
    k("AWS", "cloud", &["aws-sdk", "@aws-sdk/", "boto3", "botocore", "github.com/aws/aws-sdk-go", "github.com/aws/aws-sdk-go-v2", "software.amazon.awssdk"], &["amazonaws.com"]),
    k("Twilio", "messaging", &["twilio", "com.twilio"], &["twilio.com"]),
    k("Slack", "messaging", &["@slack/", "slack_sdk", "slack-ruby-client"], &["slack.com"]),
    k("SendGrid", "email", &["@sendgrid/", "sendgrid"], &["sendgrid.com", "sendgrid.net"]),
    k("Resend", "email", &["resend"], &["resend.com"]),
    k("Postmark", "email", &["postmark", "postmarker"], &["postmarkapp.com"]),
    k("Mailgun", "email", &["mailgun.js", "mailgun"], &["mailgun.net"]),
    k("Sentry", "monitoring", &["@sentry/", "sentry_sdk", "sentry-ruby", "io.sentry"], &["sentry.io"]),
    k("PostHog", "analytics", &["posthog-js", "posthog-node", "posthog"], &["posthog.com"]),
    k("Segment", "analytics", &["@segment/", "analytics-node"], &["segment.io", "segment.com"]),
    k("Mixpanel", "analytics", &["mixpanel", "mixpanel-browser"], &["mixpanel.com"]),
    k("Algolia", "search", &["algoliasearch", "@algolia/"], &["algolia.net", "algolianet.com"]),
    k("Shopify", "commerce", &["@shopify/", "shopify_api"], &["myshopify.com", "shopify.com"]),
    k("Mapbox", "maps", &["mapbox-gl", "@mapbox/"], &["mapbox.com"]),
    k("Google Maps", "maps", &["@googlemaps/", "@react-google-maps/", "googlemaps"], &["maps.googleapis.com"]),
    k("Cloudinary", "media", &["cloudinary"], &["cloudinary.com"]),
    k("Pusher", "realtime", &["pusher", "pusher-js"], &["pusher.com", "pusherapp.com"]),
    k("Ably", "realtime", &["ably"], &["ably.io"]),
    k("Contentful", "content", &["contentful"], &["contentful.com"]),
    k("Sanity", "content", &["@sanity/", "next-sanity"], &["sanity.io"]),
    k("GitHub", "dev", &["@octokit/", "octokit"], &["api.github.com"]),
];

/// The service an import of `spec` reaches, if it is a known one. `./stripe` is the project's own file.
pub fn by_package(spec: &str) -> Option<&'static Known> {
    let s = spec.to_lowercase().replace('\\', ".");
    KNOWN.iter().find(|k| {
        k.packages.iter().any(|p| match p.strip_suffix('/') {
            Some(_) => s.starts_with(p),
            None => s == *p || s.strip_prefix(p).is_some_and(|r| r.starts_with(['/', '.', ':'])),
        })
    })
}

pub fn by_host(host: &str) -> Option<&'static Known> {
    KNOWN.iter().find(|k| k.hosts.iter().any(|h| host == *h || host.ends_with(&format!(".{h}"))))
}

/// The outside services a file calls: the known ones it imports a library of, and every host it sends a request to.
pub fn services(imports: &[crate::lang::Import], requests: &[Request]) -> BTreeMap<String, Vec<String>> {
    use crate::lang::ImportKind::*;
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut add = |name: &str, how: String| {
        let list = out.entry(name.to_string()).or_default();
        if !list.contains(&how) {
            list.push(how);
        }
    };
    for i in imports.iter().filter(|i| matches!(i.kind, Module | Path | Using | Package | SystemInclude)) {
        if let Some(k) = by_package(&i.spec) {
            add(k.name, format!("uses {}", i.spec));
        }
    }
    for r in requests {
        if let Some(h) = &r.host {
            add(by_host(h).map_or(h.as_str(), |k| k.name), r.label());
        }
    }
    out
}

/// `Stripe · payments`, as the panel and the agents' reports name a service.
pub fn service_line(name: &str) -> String {
    format!("{name} · {}", kind_of(name))
}

/// A service's kind by its name, as `by_package` and `by_host` name it; a host no one knows is just an API.
pub fn kind_of(name: &str) -> &'static str {
    KNOWN.iter().find(|k| k.name == name).map_or("API", |k| k.kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::{Lang, highlight};

    type Seen = (Vec<(String, String)>, Vec<(String, Option<String>, String)>);

    fn of(lang: Lang, src: &str) -> Seen {
        let (routes, reqs) = scan(lang, &highlight(lang, src));
        (routes.into_iter().map(|r| (r.method, r.path)).collect(), reqs.into_iter().map(|r| (r.method, r.host, r.path)).collect())
    }

    fn r(m: &str, p: &str) -> (String, String) {
        (m.into(), p.into())
    }

    #[test]
    fn servers() {
        let (routes, reqs) = of(Lang::Js, "const app = express();\napp.get('/api/users/:id', (req, res) => res.json({}));\nrouter.post(\"/login\", auth, login);\napp.use(express.json());\n");
        assert_eq!(routes, [r("GET", "/api/users/*"), r("POST", "/login")]);
        assert!(reqs.is_empty());
        let (routes, _) = of(Lang::Python, "router = APIRouter(prefix=\"/api\")\n\n@router.get(\"/items/{item_id}\")\ndef read(item_id: int):\n    pass\n\n@app.route('/x', methods=['POST'])\ndef x():\n    pass\n");
        assert_eq!(routes, [r("GET", "/api/items/*"), r("POST", "/api/x")]);
        let (routes, _) = of(Lang::Go, "func main() {\n\tr := chi.NewRouter()\n\thttp.HandleFunc(\"/health\", health)\n\tmux.HandleFunc(\"GET /users/{id}\", user)\n\tr.Get(\"/x\", h)\n}\n");
        assert_eq!(routes, [r("*", "/health"), r("GET", "/users/*"), r("GET", "/x")]);
        let (routes, _) = of(Lang::Java, "@RestController\n@RequestMapping(\"/api\")\npublic class UserController {\n  @GetMapping(\"/users/{id}\")\n  public User get() {}\n  @PostMapping\n  public void add() {}\n}\n");
        assert_eq!(routes, [r("GET", "/api/users/*"), r("POST", "/api")]);
        let (routes, _) = of(Lang::CSharp, "[ApiController]\n[Route(\"api/[controller]\")]\npublic class OrdersController : ControllerBase {\n  [HttpGet(\"{id}\")]\n  public Order Get(int id) {}\n}\napp.MapGet(\"/ping\", () => \"pong\");\n");
        assert_eq!(routes, [r("GET", "/api/orders/*"), r("GET", "/ping")]);
        let (routes, _) = of(Lang::Php, "<?php\nRoute::get('/users/{id}', [UserController::class, 'show']);\n$app->post('/login', function ($req, $res) {});\n");
        assert_eq!(routes, [r("GET", "/users/*"), r("POST", "/login")]);
        let (routes, _) = of(Lang::Ruby, "get '/hello/:name' do\n  'hi'\nend\nresources :photos\npost '/x', to: 'x#create'\n");
        assert_eq!(routes, [r("GET", "/hello/*"), r("*", "/photos"), r("*", "/photos/*"), r("POST", "/x")]);
    }

    #[test]
    fn clients() {
        let (routes, reqs) = of(Lang::Ts, "const API = 'https://api.stripe.com/v1';\nawait fetch(`/api/users/${id}`);\nfetch('/api/login', { method: 'POST', body });\naxios.get(API + '/charges');\nconst api = axios.create({ baseURL: 'https://api.github.com' });\napi.get(`/repos/${o}/${r}`);\nnew WebSocket('wss://stream.example.com/feed');\nstore.get('/not/a/request');\nfetch(url);\n");
        assert!(routes.is_empty(), "{routes:?}");
        let own = |m: &str, p: &str| (m.to_string(), None, p.to_string());
        let ext = |m: &str, h: &str, p: &str| (m.to_string(), Some(h.to_string()), p.to_string());
        assert_eq!(
            reqs,
            [
                own("GET", "/api/users/*"),
                own("POST", "/api/login"),
                ext("GET", "api.stripe.com", "/v1/charges"),
                ext("GET", "api.github.com", "/repos/*/*"),
                ext("WS", "stream.example.com", "/feed"),
            ]
        );
        let (_, reqs) = of(Lang::Python, "BASE = \"https://api.openai.com/v1\"\nr = requests.post(f\"{BASE}/chat/completions\", json=body)\nhttpx.get(\"http://localhost:8000/items/%s\" % i)\n");
        assert_eq!(reqs, [ext("POST", "api.openai.com", "/v1/chat/completions"), own("GET", "/items/*")]);
        let (routes, reqs) = of(Lang::Go, "resp, err := http.Get(\"https://api.example.org/status\")\nreq, _ := http.NewRequest(\"DELETE\", base+\"/users/\"+id, nil)\n");
        assert!(routes.is_empty());
        assert_eq!(reqs, [ext("GET", "api.example.org", "/status"), own("DELETE", "/users/*")]);
    }

    #[test]
    fn not_requests() {
        // Lookups that look like requests, and requests that are not code.
        let (_, reqs) = of(Lang::Ruby, "# HTTParty.get('https://api.stripe.com/v1/charges')\nRails.cache.fetch(\"/users/#{id}\") { find(id) }\n");
        assert!(reqs.is_empty(), "{reqs:?}");
        let (_, reqs) = of(Lang::Js, "const icons = new Map();\nicons.get('https://cdn.jsdelivr.net/x.svg');\nseen.delete('https://x.io/a');\ncache.fetch('/api/x');\n");
        assert!(reqs.is_empty(), "{reqs:?}");
        let (_, reqs) = of(Lang::Python, "URLS.get(\"https://example.com/a\")\n");
        assert!(reqs.is_empty(), "{reqs:?}");
        let (_, reqs) = of(Lang::Php, "<?php\n# $http->get('https://api.stripe.com/v1');\n#[Route('/x')]\nfunction x() {}\n");
        assert!(reqs.is_empty(), "{reqs:?}");
        // The page's own `fetch`, and Alamofire's.
        let (_, reqs) = of(Lang::Js, "window.fetch('/api/a');\nthis.fetch('/api/b');\n");
        assert_eq!(reqs.len(), 2);
        let (_, reqs) = of(Lang::Swift, "AF.request(\"https://httpbin.org/get\")\n");
        assert_eq!(reqs.len(), 1);
    }

    #[test]
    fn by_file() {
        let routes = |p: &str, e: &[&str]| file_routes(p, &e.iter().map(|s| s.to_string()).collect::<Vec<_>>()).into_iter().map(|r| (r.method, r.path)).collect::<Vec<_>>();
        assert_eq!(routes("src/pages/api/users/[id].ts", &[]), [r("*", "/api/users/*")]);
        assert_eq!(routes("app/(shop)/api/cart/route.ts", &["GET", "POST", "dynamic"]), [r("GET", "/api/cart"), r("POST", "/api/cart")]);
        assert_eq!(routes("src/routes/api/items/[...rest]/+server.ts", &["GET"]), [r("GET", "/api/items/**")]);
        assert_eq!(routes("server/api/users/[id].delete.ts", &[]), [r("DELETE", "/api/users/*")]);
        assert!(routes("src/app/page.tsx", &[]).is_empty());
        assert!(routes("app/routes/users/route.tsx", &["default", "loader"]).is_empty(), "a Remix page, not a Next.js handler");
        assert_eq!(routes("app/src/app/api/x/route.ts", &["GET"]), [r("GET", "/api/x")], "under the nearest app");
    }

    #[test]
    fn known_services() {
        let name = |s: &str| by_package(s).map(|k| k.name);
        assert_eq!(name("stripe"), Some("Stripe"));
        assert_eq!(name("@stripe/stripe-js"), Some("Stripe"));
        assert_eq!(name("github.com/stripe/stripe-go/v76/charge"), Some("Stripe"));
        assert_eq!(name("Stripe\\Checkout\\Session"), Some("Stripe"));
        assert_eq!(name("firebase/auth"), Some("Firebase Auth"));
        assert_eq!(name("firebase/firestore"), Some("Firebase"));
        assert_eq!(name("next-auth/react"), Some("Auth.js"));
        assert_eq!(name("./stripe"), None);
        assert_eq!(name("stripes"), None);
        assert_eq!(name("passport-local"), None, "a strategy, not passport");
        assert_eq!(by_host("api.stripe.com").map(|k| k.kind), Some("payments"));
        assert_eq!(by_host("dev-x.eu.auth0.com").map(|k| k.name), Some("Auth0"));
        assert!(by_host("notstripe.com").is_none());
    }

    #[test]
    fn fitting() {
        let req = |m: &str, p: &str| Request { method: m.into(), host: None, path: p.into(), line: 1 };
        let route = |m: &str, p: &str| Route { method: m.into(), path: p.into(), line: 1 };
        assert_eq!(fits(&req("GET", "/api/users/*"), &route("GET", "/api/users/*")), Some(2));
        assert_eq!(fits(&req("GET", "/api/users/42"), &route("*", "/api/users/*")), Some(2));
        assert_eq!(fits(&req("POST", "/api/users/42"), &route("GET", "/api/users/*")), None);
        assert_eq!(fits(&req("GET", "/api/items/a/b"), &route("GET", "/api/items/**")), Some(2));
        assert_eq!(fits(&req("GET", "/api/v1/users"), &route("GET", "/users")), Some(1), "a router mounted under /api/v1");
        assert_eq!(fits(&req("GET", "/api/users"), &route("GET", "/*")), None, "nothing fixed to go on");
    }
}
