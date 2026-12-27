use std::collections::BTreeMap;
use std::sync::Mutex;

use super::store::{
    NoiseFilterFlags, HEADER_INJECTION_RULES, MATCH_REPLACE_RULES, NOISE_FILTER_SETTINGS,
    PASSTHROUGH_HOSTS,
};
use crate::models::{HeaderInjectionRule, InterceptRule};
use crate::net::message::{header, Request};

pub fn is_passthrough_domain(target_host: &str) -> bool {
    let host_lower = target_host.to_lowercase();
    if host_lower.contains("googlevideo.com")
        || host_lower.contains("gvt1.com")
        || host_lower.contains("ytimg.com")
    {
        return true;
    }
    if let Ok(lock) = PASSTHROUGH_HOSTS.lock() {
        for pattern in lock.iter() {
            let clean_pat = pattern.trim_start_matches("*.").trim_start_matches('*');
            if !clean_pat.is_empty() && host_lower.contains(clean_pat) {
                return true;
            }
        }
    }
    false
}

/// Whether a message is hidden from the lists and never held. For requests
/// `content_type` is the type the browser is about to load, if known.
pub fn is_noise(flags: &NoiseFilterFlags, host: &str, path: &str, content_type: &str) -> bool {
    noise_kind(flags, host, path, content_type).is_some()
}

/// Which of the three filters hides a message.
pub fn noise_kind(
    flags: &NoiseFilterFlags,
    host: &str,
    path: &str,
    content_type: &str,
) -> Option<usize> {
    const CODE: [&str; 9] = [
        "js", "mjs", "cjs", "css", "woff", "woff2", "ttf", "otf", "eot",
    ];
    const MEDIA: [&str; 7] = ["png", "jpg", "jpeg", "gif", "svg", "ico", "webp"];
    const DOMAINS: [&str; 9] = [
        "google",
        "googleapis",
        "gstatic",
        "googletagmanager",
        "google-analytics",
        "googlesyndication",
        "googleadservices",
        "yandex",
        "yastatic",
    ];

    let file = path.split(['?', '#']).next().unwrap_or_default();
    let file = file.rsplit('/').next().unwrap_or_default();
    let extension = file
        .rsplit_once('.')
        .map(|(_, e)| e.to_lowercase())
        .unwrap_or_default();
    let kind = content_type.to_lowercase();
    let host = host.to_lowercase();

    let is_code = flags.filter_scripts_styles_fonts
        && (CODE.contains(&extension.as_str())
            || ["javascript", "ecmascript", "text/css"]
                .iter()
                .any(|t| kind.contains(t))
            || kind.starts_with("font/"));
    let is_media = flags.filter_images_media
        && (MEDIA.contains(&extension.as_str())
            || ["image/", "video/", "audio/"]
                .iter()
                .any(|t| kind.starts_with(t)));
    let is_noisy_host = flags.filter_noisy_domains
        && (host == "challenges.cloudflare.com"
            || host.split('.').any(|label| DOMAINS.contains(&label)));
    [is_code, is_media, is_noisy_host].iter().position(|is| *is)
}

/// How often each rule changed a request, by its content.
static USES: Mutex<BTreeMap<[String; 3], u64>> = Mutex::new(BTreeMap::new());

fn key_of_rule(rule: &InterceptRule) -> [String; 3] {
    [
        rule.match_type.clone(),
        rule.pattern.clone(),
        rule.action.clone(),
    ]
}

fn key_of_header(rule: &HeaderInjectionRule) -> [String; 3] {
    [
        format!("+{}", rule.scope),
        rule.header_name.clone(),
        rule.header_value.clone(),
    ]
}

fn count_use(key: [String; 3]) {
    if let Ok(mut uses) = USES.lock() {
        *uses.entry(key).or_default() += 1;
    }
}

fn uses(key: &[String; 3]) -> u64 {
    USES.lock()
        .map_or(0, |uses| uses.get(key).copied().unwrap_or(0))
}

pub fn uses_of_rule(rule: &InterceptRule) -> u64 {
    uses(&key_of_rule(rule))
}

pub fn uses_of_header(rule: &HeaderInjectionRule) -> u64 {
    uses(&key_of_header(rule))
}

#[cfg(test)]
pub fn pretend_uses(rule: &InterceptRule, header: &HeaderInjectionRule, counts: [u64; 2]) {
    let mut uses = USES.lock().unwrap();
    uses.insert(key_of_rule(rule), counts[0]);
    uses.insert(key_of_header(header), counts[1]);
}

/// Browsers announce what a request is for in Sec-Fetch-Dest. The Accept
/// header is no use here, since it lists images for ordinary pages too.
pub fn is_noise_request(host: &str, path: &str, head: &str) -> bool {
    let kind = match header(head, "sec-fetch-dest").unwrap_or_default() {
        "script" | "worker" | "serviceworker" => "text/javascript",
        "style" => "text/css",
        "font" => "font/",
        "image" => "image/",
        "video" => "video/",
        "audio" => "audio/",
        _ => "",
    };
    NOISE_FILTER_SETTINGS
        .lock()
        .is_ok_and(|flags| is_noise(&flags, host, path, kind))
}

pub fn apply_match_replace_rules(mut request: Request) -> Request {
    let Ok(rules) = MATCH_REPLACE_RULES.lock() else {
        return request;
    };
    for rule in rules.iter().filter(|r| r.enabled && !r.pattern.is_empty()) {
        if apply_rule(&mut request, rule) {
            count_use(key_of_rule(rule));
        }
    }
    request
}

/// Returns whether there was something to replace.
fn apply_rule(request: &mut Request, rule: &InterceptRule) -> bool {
    let before = request.clone();
    let line_end = request.head.find("\r\n").unwrap_or(request.head.len());
    let (line, headers) = request.head.split_at(line_end);
    let kind = rule.match_type.as_str();
    let replace = |text: &str, applies: bool| {
        if applies {
            text.replace(&rule.pattern, &rule.action)
        } else {
            text.to_string()
        }
    };
    let line = replace(line, matches!(kind, "URL / Path" | "Anywhere"));
    let headers = replace(headers, matches!(kind, "Header" | "Anywhere"));
    if matches!(kind, "Request Body" | "Anywhere") {
        request.body = replace_bytes(
            &request.body,
            rule.pattern.as_bytes(),
            rule.action.as_bytes(),
        );
    }
    request.head = line + headers.as_str();
    *request != before
}

/// Works on bytes, so binary bodies survive.
fn replace_bytes(data: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut at = 0;
    while at < data.len() {
        if data[at..].starts_with(from) {
            out.extend_from_slice(to);
            at += from.len();
        } else {
            out.push(data[at]);
            at += 1;
        }
    }
    out
}

/// Automatically inject custom HTTP headers into outgoing requests matching specific domains or all hosts (*).
pub fn apply_header_injection_rules(target_host: &str, mut headers: String) -> String {
    if let Ok(rules) = HEADER_INJECTION_RULES.lock() {
        for rule in rules.iter() {
            if rule.enabled && !rule.header_name.trim().is_empty() {
                let scope = rule.scope.trim();
                let matches_scope = scope == "*"
                    || scope.is_empty()
                    || target_host.to_lowercase().contains(&scope.to_lowercase());

                if matches_scope {
                    count_use(key_of_header(rule));
                    let header_line =
                        format!("{}: {}", rule.header_name.trim(), rule.header_value.trim());
                    let lower_name = rule.header_name.trim().to_lowercase();

                    // Replace existing header or append new header line
                    let mut lines: Vec<String> = headers.lines().map(|s| s.to_string()).collect();
                    let mut found = false;
                    for line in lines.iter_mut() {
                        if line.to_lowercase().starts_with(&format!("{}:", lower_name)) {
                            *line = header_line.clone();
                            found = true;
                            break;
                        }
                    }

                    if !found {
                        lines.push(header_line);
                    }

                    headers = lines.join("\r\n");
                    if !headers.ends_with("\r\n\r\n") && !headers.ends_with("\n\n") {
                        headers.push_str("\r\n");
                    }
                }
            }
        }
    }
    headers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_is_judged_by_file_type_and_host() {
        let noise = |host: &str, path: &str, kind: &str| {
            is_noise(&NoiseFilterFlags::default(), host, path, kind)
        };
        assert!(noise("a.test", "/app.JS?v=1", ""));
        assert!(noise("a.test", "/logo", "image/png"));
        assert!(noise("www.google.com", "/", "text/html"));
        assert!(!noise(
            "a.test",
            "/?next=https://google.com/a.js",
            "text/html"
        ));
        assert!(!noise("notgoogle.test", "/api/x.json", "application/json"));

        let page = "GET / HTTP/1.1\r\nAccept: text/html,image/avif\r\nSec-Fetch-Dest: document";
        assert!(!is_noise_request("a.test", "/", page));
        let image = "GET /x HTTP/1.1\r\nSec-Fetch-Dest: image";
        assert!(is_noise_request("a.test", "/x", image));
    }

    #[test]
    fn rules_touch_only_their_own_part() {
        let rule = |kind: &str| InterceptRule {
            enabled: true,
            match_type: kind.into(),
            pattern: "old".into(),
            action: "new!".into(),
        };
        let apply = |kind: &str| {
            let mut request = Request {
                head: "GET /old HTTP/1.1\r\nX: old".into(),
                body: b"\xffold\x00".to_vec(),
            };
            apply_rule(&mut request, &rule(kind));
            (request.head, request.body)
        };
        let (head, body) = (
            "GET /old HTTP/1.1\r\nX: old".to_string(),
            b"\xffold\x00".to_vec(),
        );
        assert_eq!(
            apply("URL / Path"),
            ("GET /new! HTTP/1.1\r\nX: old".into(), body.clone())
        );
        assert_eq!(
            apply("Header"),
            ("GET /old HTTP/1.1\r\nX: new!".into(), body)
        );
        assert_eq!(apply("Request Body"), (head, b"\xffnew!\x00".to_vec()));
    }
}
