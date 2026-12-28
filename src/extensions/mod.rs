//! Extensions are scripts that see, and may change, the traffic. They run in
//! a sandbox without access to files, programs or the network.

mod api;

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock};
use std::time::{Duration, Instant};

use rhai::{Engine, Scope, AST};

use crate::models::HttpEntry;
use crate::net::message::Request;
use api::Message;

const BUILT_IN: [(&str, &str); 3] = [
    ("no-cache", include_str!("built_in/no-cache.rhai")),
    ("secrets", include_str!("built_in/secrets.rhai")),
    (
        "security-headers",
        include_str!("built_in/security-headers.rhai"),
    ),
];
const TEMPLATE: &str = include_str!("built_in/template.rhai");
const MAX_FINDINGS: usize = 2_000;
const MAX_LOG: usize = 500;

/// What an extension reacts to.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hooks {
    pub request: bool,
    pub response: bool,
    pub captured: bool,
}

pub struct Extension {
    /// File name without its ending, also used in the settings.
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub source: String,
    pub is_built_in: bool,
    pub hooks: Hooks,
    /// The script, or why it cannot run.
    script: Result<AST, String>,
}

impl Extension {
    pub fn new(id: &str, source: &str, is_built_in: bool) -> Self {
        // `// name: Example` at the top of the file.
        let info = |key: &str| {
            source
                .lines()
                .map_while(|line| line.trim().strip_prefix("//"))
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.trim() == key)
                .map(|(_, value)| value.trim().to_string())
                .filter(|value| !value.is_empty())
        };
        let script = engine().compile(source).map_err(|error| error.to_string());
        let mut hooks = Hooks::default();
        for function in script.iter().flat_map(|script| script.iter_functions()) {
            match (function.name, function.params.len()) {
                ("on_request", 1) => hooks.request = true,
                ("on_response", 2) => hooks.response = true,
                ("on_captured", 2) => hooks.captured = true,
                _ => {}
            }
        }
        let script = match script {
            Ok(_) if hooks == Hooks::default() => Err(
                "There is no on_request(request), on_response(request, response) or \
                     on_captured(request, response) function"
                    .into(),
            ),
            script => script,
        };
        Self {
            name: info("name").unwrap_or_else(|| id.to_string()),
            version: info("version").unwrap_or_default(),
            author: info("author").unwrap_or_default(),
            description: info("description").unwrap_or_default(),
            id: id.to_string(),
            source: source.to_string(),
            is_built_in,
            hooks,
            script,
        }
    }

    pub fn error(&self) -> Option<&str> {
        self.script.as_ref().err().map(String::as_str)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub extension: String,
    /// `high`, `medium`, `low` or `info`.
    pub severity: String,
    pub title: String,
    pub detail: String,
    pub host: String,
    /// The first request that showed it.
    pub url: String,
    pub entry_id: u32,
    pub count: usize,
}

/// What extensions have to say.
#[derive(Default)]
pub struct Output {
    pub findings: Vec<Finding>,
    pub log: Vec<(String, String)>,
    /// The last error of each extension while it was running.
    pub errors: HashMap<String, String>,
    /// How much each extension had to do since the start.
    pub usage: HashMap<String, Usage>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Usage {
    pub messages: usize,
    pub time: Duration,
}

static ACTIVE: RwLock<Vec<Arc<Extension>>> = RwLock::new(Vec::new());

pub fn output() -> MutexGuard<'static, Output> {
    static OUTPUT: OnceLock<Mutex<Output>> = OnceLock::new();
    let output = OUTPUT.get_or_init(Mutex::default);
    output.lock().unwrap_or_else(PoisonError::into_inner)
}

fn engine() -> &'static Engine {
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    ENGINE.get_or_init(api::engine)
}

pub fn dir() -> PathBuf {
    crate::storage::dir().join("extensions")
}

/// Reads all extensions, the included ones first.
pub fn load() -> Vec<Arc<Extension>> {
    let mut own: Vec<_> = std::fs::read_dir(dir())
        .into_iter()
        .flatten()
        .flatten()
        .map(|file| file.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "rhai")
        })
        .filter_map(|path| {
            let source = std::fs::read_to_string(&path).ok()?;
            Some(Extension::new(
                &path.file_stem()?.to_string_lossy(),
                &source,
                false,
            ))
        })
        .collect();
    own.sort_by(|a, b| a.id.cmp(&b.id));
    BUILT_IN
        .iter()
        // A file of the same name replaces an included extension.
        .filter(|(id, _)| !own.iter().any(|extension| extension.id == *id))
        .map(|(id, source)| Extension::new(id, source, true))
        .collect::<Vec<_>>()
        .into_iter()
        .chain(own)
        .map(Arc::new)
        .collect()
}

pub fn save(id: &str, source: &str) -> io::Result<()> {
    std::fs::create_dir_all(dir())?;
    std::fs::write(dir().join(id).with_extension("rhai"), source)
}

/// Creates a file with an example, or a copy of `source`, and returns its id.
pub fn create(name: &str, source: Option<&str>) -> io::Result<String> {
    let id = (1..)
        .map(|number| format!("{name}-{number}"))
        .find(|id| !dir().join(id).with_extension("rhai").exists())
        .unwrap_or_default();
    save(&id, source.unwrap_or(TEMPLATE))?;
    Ok(id)
}

/// Decides which extensions see new traffic.
pub fn set_active(extensions: &[Arc<Extension>], enabled: &[String]) {
    let active = extensions
        .iter()
        .filter(|extension| extension.script.is_ok() && enabled.contains(&extension.id))
        .cloned()
        .collect();
    *ACTIVE.write().unwrap_or_else(PoisonError::into_inner) = active;
}

fn active(wanted: fn(&Hooks) -> bool) -> Vec<Arc<Extension>> {
    let active = ACTIVE.read().unwrap_or_else(PoisonError::into_inner);
    active
        .iter()
        .filter(|extension| wanted(&extension.hooks))
        .cloned()
        .collect()
}

/// Runs one function. Errors are shown with the extension and do not stop
/// the traffic.
fn call(
    extension: &Extension,
    function: &str,
    entry: (&str, &str, u32),
    args: impl rhai::FuncArgs,
) -> bool {
    let Ok(script) = &extension.script else {
        return false;
    };
    api::set_context(&extension.name, entry);
    let started = Instant::now();
    let result = engine().call_fn::<rhai::Dynamic>(&mut Scope::new(), script, function, args);
    let time = started.elapsed();
    let mut output = output();
    let usage = output.usage.entry(extension.id.clone()).or_default();
    usage.messages += 1;
    usage.time += time;
    match result {
        Ok(_) => {
            output.errors.remove(&extension.id);
            true
        }
        Err(error) => {
            output
                .errors
                .insert(extension.id.clone(), error.to_string());
            false
        }
    }
}

/// Lets extensions change a request before it is held or sent.
pub fn change_request(mut request: Request, host: &str, url: &str) -> Request {
    for extension in active(|hooks| hooks.request) {
        let message = Message::request(&request, host, url);
        if call(&extension, "on_request", (host, url, 0), (message.clone(),)) {
            if let Some(changed) = message.into_changed() {
                let has_new_body = changed.body != request.body;
                request = changed;
                if has_new_body {
                    request.fix_content_length();
                }
            }
        }
    }
    request
}

/// Whether responses have to be received completely before they are sent on.
pub fn change_responses() -> bool {
    !active(|hooks| hooks.response).is_empty()
}

/// Lets extensions change a response. The body is not compressed. Returns
/// `None` if nothing changed.
pub fn change_response(entry: &HttpEntry, head: &str, body: &[u8]) -> Option<Request> {
    let mut response = Request {
        head: head.to_string(),
        body: body.to_vec(),
    };
    let mut has_changed = false;
    for extension in active(|hooks| hooks.response) {
        let request = Message::captured_request(entry);
        let message = Message::response(&response, &entry.host, &entry.url);
        let context = (entry.host.as_str(), entry.url.as_str(), entry.id);
        if call(
            &extension,
            "on_response",
            context,
            (request, message.clone()),
        ) {
            if let Some(changed) = message.into_changed() {
                response = changed;
                has_changed = true;
            }
        }
    }
    has_changed.then_some(response)
}

/// Shows a finished message to extensions that only watch. They run on their
/// own thread and do not slow down the traffic.
pub fn captured(entry: &Arc<HttpEntry>) {
    static QUEUE: OnceLock<SyncSender<Arc<HttpEntry>>> = OnceLock::new();
    if active(|hooks| hooks.captured).is_empty() {
        return;
    }
    let queue = QUEUE.get_or_init(|| {
        let (sender, queue) = sync_channel::<Arc<HttpEntry>>(5_000);
        std::thread::spawn(move || {
            for entry in queue {
                inspect(&entry);
            }
        });
        sender
    });
    if queue.try_send(entry.clone()).is_err() {
        output().log("AJProxy", "Extensions are too slow, a message was skipped");
    }
}

fn inspect(entry: &HttpEntry) {
    for extension in active(|hooks| hooks.captured) {
        let response = Request {
            head: entry.response_headers.clone(),
            body: entry.response_body.clone(),
        };
        let response = Message::response(&response, &entry.host, &entry.url);
        let context = (entry.host.as_str(), entry.url.as_str(), entry.id);
        call(
            &extension,
            "on_captured",
            context,
            (Message::captured_request(entry), response),
        );
    }
}

impl Output {
    fn log(&mut self, extension: &str, text: &str) {
        if self.log.len() >= MAX_LOG {
            self.log.remove(0);
        }
        self.log.push((extension.to_string(), text.to_string()));
        crate::proxy::store::wake_ui();
    }

    /// The same finding on many pages of a host is listed once.
    fn report(&mut self, finding: Finding) {
        let known = self.findings.iter().position(|known| {
            known.extension == finding.extension
                && known.title == finding.title
                && known.detail == finding.detail
                && known.host == finding.host
        });
        match known {
            Some(known) => self.findings[known].count += 1,
            None if self.findings.len() < MAX_FINDINGS => self.findings.push(finding),
            None => return,
        }
        crate::proxy::store::wake_ui();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs without the shared list, as other tests send traffic, too.
    fn run(source: &str, function: &str, args: impl rhai::FuncArgs) -> Extension {
        let extension = Extension::new("test", source, false);
        assert_eq!(extension.error(), None);
        assert!(
            call(
                &extension,
                function,
                ("a.test", "https://a.test/x", 7),
                args
            ),
            "{:?}",
            output().errors
        );
        extension
    }

    fn message(head: &str, body: &[u8]) -> Request {
        Request {
            head: head.into(),
            body: body.to_vec(),
        }
    }

    #[test]
    fn messages_can_be_read_and_changed() {
        let request = message(
            "GET http://a.test/a HTTP/1.1\r\nHost: a.test\r\nX-A: 1",
            b"",
        );
        let shared = Message::request(&request, "a.test", "https://a.test/a");
        let source = r#"
            // name: Example
            // version: 1.2
            fn on_request(request) {
                if request.host == "a.test" && request.header("x-a") == "1" {
                    request.method = "POST";
                    request.path += "?b";
                    request.remove_header("X-A");
                    request.set_header("X-B", base64_encode("hi"));
                    request.body = "text";
                }
            }"#
        .trim_start();
        let extension = run(source, "on_request", (shared.clone(),));
        assert_eq!(
            (extension.name.as_str(), extension.version.as_str()),
            ("Example", "1.2")
        );
        assert_eq!(
            extension.hooks,
            Hooks {
                request: true,
                ..Default::default()
            }
        );
        let changed = shared.into_changed().unwrap();
        let head = "POST /a?b HTTP/1.1\r\nHost: a.test\r\nX-B: aGk=";
        assert_eq!(changed, message(head, b"text"));
    }

    #[test]
    fn unchanged_messages_keep_their_bytes() {
        let response = message("HTTP/1.1 200 OK", &[0, 255]);
        let shared = Message::response(&response, "a.test", "");
        run(
            "fn on_response(request, response) { if response.body.len() == 0 { throw } }",
            "on_response",
            (shared.clone(), shared.clone()),
        );
        assert!(shared.into_changed().is_none());
    }

    #[test]
    fn broken_and_endless_scripts_are_reported() {
        assert!(Extension::new("a", "fn on_request(", false)
            .error()
            .is_some());
        assert!(Extension::new("a", "let x = 1;", false)
            .error()
            .unwrap()
            .contains("on_request"));
        let endless = Extension::new("endless", "fn on_request(r) { loop {} }", false);
        let request = Message::request(&message("GET / HTTP/1.1", b""), "", "");
        assert!(!call(&endless, "on_request", ("", "", 0), (request,)));
        assert!(output().errors.contains_key("endless"));
        // Nothing outside of the script is reachable.
        assert!(Extension::new(
            "a",
            "import \"/etc/passwd\" as x; fn on_request(r) {}",
            false
        )
        .script
        .map_or(true, |script| engine().run_ast(&script).is_err()));
    }

    #[test]
    fn included_extensions_work() {
        for (id, source) in BUILT_IN.iter().chain([&("template", TEMPLATE)]) {
            let extension = Extension::new(id, source, true);
            assert_eq!(extension.error(), None, "{id}");
            assert!(!extension.description.is_empty(), "{id}");
        }
        let find = |id: &str, headers: &str, body: &str| {
            let source = BUILT_IN.iter().find(|(name, _)| *name == id).unwrap().1;
            let response = message(&format!("HTTP/1.1 200 OK\r\n{headers}"), body.as_bytes());
            let request = message("GET / HTTP/1.1\r\nHost: a.test", b"");
            let request = Message::request(&request, "a.test", "https://a.test/x");
            let response = Message::response(&response, "a.test", "https://a.test/x");
            let name = run(source, "on_captured", (request, response)).name;
            let mut output = output();
            let found: Vec<_> = output
                .findings
                .iter()
                .filter(|f| f.extension == name)
                .cloned()
                .collect();
            output.findings.retain(|f| f.extension != name);
            found
        };
        let html = "Content-Type: text/html\r\nSet-Cookie: id=1; Path=/";
        let found = find("security-headers", html, "");
        assert!(found
            .iter()
            .any(|f| f.title.contains("Content-Security-Policy")));
        assert!(found
            .iter()
            .any(|f| f.title.contains("HttpOnly") && f.entry_id == 7));
        let body = "x = 'AKIAIOSFODNN7EXAMPLE'";
        assert_eq!(find("secrets", "Content-Type: text/plain", body).len(), 1);
        assert_eq!(
            find("secrets", "Content-Type: text/plain", "nothing").len(),
            0
        );
    }
}
