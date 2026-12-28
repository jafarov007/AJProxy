use super::store::{
    NoiseFilterFlags, HEADER_INJECTION_RULES, MATCH_REPLACE_RULES, NOISE_FILTER_SETTINGS,
    PASSTHROUGH_HOSTS,
};
use crate::models::InterceptRule;
use crate::net::message::Request;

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

pub fn is_filtered_noise_request(url: &str, path: &str, headers: &str) -> bool {
    let flags = match NOISE_FILTER_SETTINGS.lock() {
        Ok(f) => f.clone(),
        Err(_) => NoiseFilterFlags::default(),
    };

    let url_lower = url.to_lowercase();
    let path_lower = path.to_lowercase();
    let headers_lower = headers.to_lowercase();

    let clean_path = path_lower.split('?').next().unwrap_or(&path_lower);
    let clean_path = clean_path.split('#').next().unwrap_or(clean_path);

    if flags.filter_scripts_styles_fonts {
        if clean_path.ends_with(".js")
            || clean_path.ends_with(".mjs")
            || clean_path.ends_with(".cjs")
            || clean_path.ends_with(".css")
            || clean_path.ends_with(".woff")
            || clean_path.ends_with(".woff2")
            || clean_path.ends_with(".ttf")
            || clean_path.ends_with(".otf")
            || clean_path.ends_with(".eot")
            || path_lower.contains(".js?")
            || path_lower.contains(".js#")
            || path_lower.contains(".css?")
            || path_lower.contains(".css#")
            || headers_lower.contains("javascript")
            || headers_lower.contains("text/css")
            || headers_lower.contains("ecmascript")
            || headers_lower.contains("font/")
        {
            return true;
        }
    }

    if flags.filter_images_media {
        if clean_path.ends_with(".png")
            || clean_path.ends_with(".jpg")
            || clean_path.ends_with(".jpeg")
            || clean_path.ends_with(".gif")
            || clean_path.ends_with(".svg")
            || clean_path.ends_with(".ico")
            || clean_path.ends_with(".webp")
            || path_lower.contains(".png?")
            || path_lower.contains(".jpg?")
            || path_lower.contains(".jpeg?")
            || path_lower.contains(".gif?")
            || path_lower.contains(".svg?")
            || path_lower.contains(".ico?")
            || headers_lower.contains("image/")
        {
            return true;
        }
    }

    if flags.filter_noisy_domains {
        if url_lower.contains("challenges.cloudflare.com")
            || url_lower.contains("google.")
            || url_lower.contains("googleapis.")
            || url_lower.contains("gstatic.")
            || url_lower.contains("googletagmanager.")
            || url_lower.contains("google-analytics.")
            || url_lower.contains("googlesyndication.")
            || url_lower.contains("googleadservices.")
            || url_lower.contains(".google")
            || url_lower.contains("yandex.")
            || url_lower.contains("yastatic.")
            || url_lower.contains("mc.yandex")
            || url_lower.contains(".yandex")
        {
            return true;
        }
    }

    false
}

pub fn apply_match_replace_rules(mut request: Request) -> Request {
    let Ok(rules) = MATCH_REPLACE_RULES.lock() else {
        return request;
    };
    for rule in rules.iter().filter(|r| r.enabled && !r.pattern.is_empty()) {
        apply_rule(&mut request, rule);
    }
    request
}

fn apply_rule(request: &mut Request, rule: &InterceptRule) {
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
    request.head = line + &headers;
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
