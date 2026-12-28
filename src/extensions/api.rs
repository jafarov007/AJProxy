//! What scripts can do.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use base64::Engine as _;
use rhai::{Array, Engine, EvalAltResult, ImmutableString, Map};

use super::{output, Finding};
use crate::models::{origin_form, HttpEntry};
use crate::net::message::{header, headers, remove_header, set_header, status_of, Request};

type Outcome<T> = Result<T, Box<EvalAltResult>>;

/// A request or response. Copies that a script makes share the content.
#[derive(Clone)]
pub struct Message(Arc<Mutex<Content>>);

struct Content {
    /// Responses use the same two parts.
    message: Request,
    host: String,
    url: String,
    is_changed: bool,
}

impl Message {
    pub fn request(request: &Request, host: &str, url: &str) -> Self {
        Self(Arc::new(Mutex::new(Content {
            message: request.clone(),
            host: host.to_string(),
            url: url.to_string(),
            is_changed: false,
        })))
    }

    pub fn response(response: &Request, host: &str, url: &str) -> Self {
        Self::request(response, host, url)
    }

    pub fn captured_request(entry: &HttpEntry) -> Self {
        let request = Request {
            head: entry.request_headers.clone(),
            body: entry.request_body.clone(),
        };
        Self::request(&request, &entry.host, &entry.url)
    }

    fn content(&self) -> MutexGuard<'_, Content> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self, change: impl FnOnce(&mut Request)) {
        let mut content = self.content();
        change(&mut content.message);
        content.is_changed = true;
    }

    /// The content, if a script changed it.
    pub fn into_changed(self) -> Option<Request> {
        let content = self.content();
        content.is_changed.then(|| content.message.clone())
    }
}

/// Replaces a word of the first line.
fn set_word(message: &mut Request, index: usize, value: &str) {
    let end = message.head.find('\r').unwrap_or(message.head.len());
    let line = message.head[..end].to_string();
    let mut words: Vec<&str> = line.splitn(3, ' ').collect();
    if let Some(word) = words.get_mut(index) {
        *word = value;
    }
    message.head.replace_range(..end, &words.join(" "));
}

struct Context {
    extension: String,
    host: String,
    url: String,
    entry_id: u32,
}

thread_local! {
    /// What the script that runs on this thread is about.
    static CONTEXT: RefCell<Option<Context>> = const { RefCell::new(None) };
}

pub fn set_context(extension: &str, (host, url, entry_id): (&str, &str, u32)) {
    CONTEXT.set(Some(Context {
        extension: extension.to_string(),
        host: host.to_string(),
        url: url.to_string(),
        entry_id,
    }));
}

fn log(text: &str) {
    CONTEXT.with_borrow(|context| {
        if let Some(context) = context {
            output().log(&context.extension, text);
        }
    });
}

fn report(severity: &str, title: &str, detail: &str) -> Outcome<()> {
    if !["high", "medium", "low", "info"].contains(&severity) {
        return Err("The severity must be \"high\", \"medium\", \"low\" or \"info\"".into());
    }
    CONTEXT.with_borrow(|context| {
        if let Some(context) = context {
            output().report(Finding {
                extension: context.extension.clone(),
                severity: severity.to_string(),
                title: title.to_string(),
                detail: detail.to_string(),
                host: context.host.clone(),
                url: context.url.clone(),
                entry_id: context.entry_id,
                count: 1,
            });
        }
    });
    Ok(())
}

/// Compiling a pattern is slow, and scripts use the same ones all the time.
fn regex(pattern: &str) -> Outcome<regex::Regex> {
    thread_local! {
        static KNOWN: RefCell<HashMap<String, regex::Regex>> = RefCell::default();
    }
    KNOWN.with_borrow_mut(|known| {
        if let Some(regex) = known.get(pattern) {
            return Ok(regex.clone());
        }
        let regex = regex::Regex::new(pattern).map_err(|error| error.to_string())?;
        if known.len() > 500 {
            known.clear();
        }
        known.insert(pattern.to_string(), regex.clone());
        Ok(regex)
    })
}

/// All matches, or their first group if the pattern has one.
fn find_all(text: &str, pattern: &str) -> Outcome<Array> {
    let regex = regex(pattern)?;
    let matches = regex.captures_iter(text).take(1_000);
    Ok(matches
        .filter_map(|found| found.get(1).or(found.get(0)))
        .map(|found| found.as_str().to_string().into())
        .collect())
}

pub fn engine() -> Engine {
    let mut engine = Engine::new();
    engine
        // No script may stop the traffic or fill the memory.
        .set_max_operations(5_000_000)
        .set_max_string_size(64 * 1024 * 1024)
        .set_max_array_size(100_000)
        .set_max_map_size(100_000)
        .set_module_resolver(rhai::module_resolvers::DummyModuleResolver::new())
        .on_print(log)
        .on_debug(|text, _, _| log(text));

    engine
        .register_type_with_name::<Message>("Message")
        .register_get("host", |m: &mut Message| m.content().host.clone())
        .register_get("url", |m: &mut Message| m.content().url.clone())
        .register_get_set(
            "method",
            |m: &mut Message| m.content().message.method().to_string(),
            |m: &mut Message, value: String| m.change(|message| set_word(message, 0, &value)),
        )
        .register_get_set(
            "path",
            |m: &mut Message| {
                // Without TLS, clients send proxies the whole URL.
                let line = origin_form(&m.content().message.head);
                line.split_whitespace().nth(1).unwrap_or("/").to_string()
            },
            |m: &mut Message, value: String| m.change(|message| set_word(message, 1, &value)),
        )
        .register_get_set(
            "status",
            |m: &mut Message| i64::from(status_of(&m.content().message.head)),
            |m: &mut Message, value: i64| {
                m.change(|message| set_word(message, 1, &value.to_string()))
            },
        )
        .register_get_set(
            "body",
            |m: &mut Message| String::from_utf8_lossy(&m.content().message.body).into_owned(),
            |m: &mut Message, value: String| m.change(|message| message.body = value.into()),
        )
        .register_get("headers", |m: &mut Message| -> Array {
            let pair = |(name, value): (&str, &str)| {
                let mut map = Map::new();
                map.insert("name".into(), name.to_string().into());
                map.insert("value".into(), value.to_string().into());
                map.into()
            };
            headers(&m.content().message.head).map(pair).collect()
        })
        .register_fn("header", |m: &mut Message, name: &str| {
            header(&m.content().message.head, name)
                .unwrap_or_default()
                .to_string()
        })
        .register_fn("has_header", |m: &mut Message, name: &str| {
            header(&m.content().message.head, name).is_some()
        })
        .register_fn(
            "set_header",
            |m: &mut Message, name: &str, value: &str| -> Outcome<()> {
                if [name, value].iter().any(|text| text.contains(['\r', '\n'])) {
                    return Err("A header cannot contain a line break".into());
                }
                m.change(|message| set_header(&mut message.head, name, value));
                Ok(())
            },
        )
        .register_fn("remove_header", |m: &mut Message, name: &str| {
            m.change(|message| remove_header(&mut message.head, name))
        });

    engine
        .register_fn("log", log)
        .register_fn("report", report)
        .register_fn("matches", |text: &str, pattern: &str| -> Outcome<bool> {
            Ok(regex(pattern)?.is_match(text))
        })
        .register_fn("find_all", find_all)
        .register_fn(
            "replace_all",
            |text: &str, pattern: &str, with: &str| -> Outcome<ImmutableString> {
                Ok(regex(pattern)?.replace_all(text, with).as_ref().into())
            },
        )
        .register_fn("base64_encode", |text: &str| {
            base64::engine::general_purpose::STANDARD.encode(text)
        })
        .register_fn("base64_decode", |text: &str| -> Outcome<String> {
            let text = text
                .trim_end_matches('=')
                .replace('-', "+")
                .replace('_', "/");
            base64::engine::general_purpose::STANDARD_NO_PAD
                .decode(text)
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .map_err(|error| error.to_string().into())
        });
    engine
}
