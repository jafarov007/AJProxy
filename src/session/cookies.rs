//! The cookies of a session, kept like a browser does.

use crate::extract::set_cookies;
use crate::models::Target;
use crate::net::message::{headers, set_header};

#[derive(Clone, Debug, PartialEq)]
struct Cookie {
    name: String,
    value: String,
    host: String,
    /// Also for hosts below that one.
    is_wide: bool,
    path: String,
    only_tls: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cookies(Vec<Cookie>);

impl Cookies {
    /// Takes over what a response to `path` sets, and returns whether that
    /// was anything new.
    pub fn learn(&mut self, target: &Target, path: &str, head: &str) -> bool {
        let before = self.0.clone();
        for (_, line) in headers(head).filter(|(n, _)| n.eq_ignore_ascii_case("set-cookie")) {
            let single = format!("X\r\nSet-Cookie: {line}");
            let Some((name, value)) = set_cookies(&single).next() else {
                continue;
            };
            let part = |wanted: &str| {
                line.split(';').skip(1).find_map(|part| {
                    let (name, value) = part.split_once('=').unwrap_or((part, ""));
                    let value = value.trim();
                    name.trim().eq_ignore_ascii_case(wanted).then_some(value)
                })
            };
            let host = target.host.to_lowercase();
            let domain = part("domain")
                .map(|domain| domain.trim_start_matches('.').to_lowercase())
                .filter(|domain| !domain.is_empty());
            let is_wide = domain.is_some();
            let domain = domain.unwrap_or_else(|| host.clone());
            if !is_below(&host, &domain) {
                continue;
            }
            let folder = match path.split('?').next().and_then(|path| path.rfind('/')) {
                Some(end @ 1..) => &path[..end],
                _ => "/",
            };
            let cookie = Cookie {
                name: name.to_string(),
                value: value.to_string(),
                host: domain,
                is_wide,
                path: part("path")
                    .filter(|path| path.starts_with('/'))
                    .unwrap_or(folder)
                    .to_string(),
                only_tls: part("secure").is_some(),
            };
            let is_same = |old: &Cookie| {
                (&old.name, &old.host, &old.path) == (&cookie.name, &cookie.host, &cookie.path)
            };
            let place = self.0.iter().position(is_same);
            match (is_over(part("max-age"), part("expires")), place) {
                (true, Some(place)) => drop(self.0.remove(place)),
                (true, None) => {}
                (false, Some(place)) => self.0[place] = cookie,
                (false, None) => self.0.push(cookie),
            }
        }
        self.0 != before
    }

    /// Those that belong to a request.
    fn fitting<'a>(
        &'a self,
        target: &'a Target,
        path: &'a str,
    ) -> impl Iterator<Item = &'a Cookie> {
        let host = target.host.to_lowercase();
        let path = path.split('?').next().unwrap_or("/");
        self.0.iter().filter(move |cookie| {
            let fits_host = host == cookie.host || cookie.is_wide && is_below(&host, &cookie.host);
            let folder = cookie.path.trim_end_matches('/');
            let fits_path = path
                .strip_prefix(folder)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
            fits_host && fits_path && (target.is_tls || !cookie.only_tls)
        })
    }

    /// Puts the cookies into a request. Others that it has stay.
    pub fn put_into(&self, target: &Target, path: &str, head: &mut String) {
        let mut cookies = vec![];
        for cookie in self.fitting(target, path) {
            put(&mut cookies, &cookie.name, &cookie.value);
        }
        if !cookies.is_empty() {
            set_cookies_in(head, &cookies);
        }
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|cookie| cookie.name.as_str())
    }
}

fn put(cookies: &mut Vec<(String, String)>, name: &str, value: &str) {
    match cookies.iter_mut().find(|(other, _)| other == name) {
        Some(cookie) => cookie.1 = value.to_string(),
        None => cookies.push((name.to_string(), value.to_string())),
    }
}

/// Sets cookies of a request, which may already have some.
pub fn set_cookies_in(head: &mut String, new: &[(String, String)]) {
    let mut cookies = vec![];
    for (_, line) in headers(head).filter(|(name, _)| name.eq_ignore_ascii_case("cookie")) {
        for cookie in line.split(';').map(str::trim).filter(|c| !c.is_empty()) {
            let (name, value) = cookie.split_once('=').unwrap_or((cookie, ""));
            cookies.push((name.to_string(), value.to_string()));
        }
    }
    for (name, value) in new {
        put(&mut cookies, name, value);
    }
    let line: Vec<_> = cookies
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    set_header(head, "Cookie", &line.join("; "));
}

fn is_below(host: &str, domain: &str) -> bool {
    host.strip_suffix(domain)
        .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
}

/// Servers delete a cookie by letting it end in the past.
fn is_over(max_age: Option<&str>, expires: Option<&str>) -> bool {
    if let Some(seconds) = max_age.and_then(|text| text.parse::<i64>().ok()) {
        return seconds <= 0;
    }
    // Some write `01-Jan-1970`.
    let expires = expires.map(|text| text.replace('-', " "));
    let time = expires.and_then(|text| jiff::fmt::rfc2822::parse(&text).ok());
    time.is_some_and(|time| time.timestamp() < jiff::Timestamp::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(url: &str) -> Target {
        Target::from_url(url).unwrap()
    }

    fn sent(cookies: &Cookies, url: &str, path: &str) -> String {
        let mut head = format!("GET {path} HTTP/1.1\r\nHost: x");
        cookies.put_into(&target(url), path, &mut head);
        crate::net::message::header(&head, "cookie")
            .unwrap_or("")
            .to_string()
    }

    #[test]
    fn cookies_only_go_where_they_belong() {
        let mut cookies = Cookies::default();
        let from = target("https://app.a.test");
        let head = "HTTP/1.1 200 OK\r\nSet-Cookie: s=1; Path=/; Secure; HttpOnly\r\nSet-Cookie: w=2; Domain=.a.test; Path=/\r\nSet-Cookie: p=3; Path=/admin\r\nSet-Cookie: d=4\r\nSet-Cookie: evil=5; Domain=b.test";
        assert!(cookies.learn(&from, "/login/start?x=/y/", head));
        assert!(!cookies.learn(&from, "/login/start", head), "nothing new");
        assert_eq!(sent(&cookies, "https://app.a.test", "/"), "s=1; w=2");
        assert_eq!(sent(&cookies, "http://app.a.test", "/"), "w=2");
        assert_eq!(sent(&cookies, "https://other.a.test", "/"), "w=2");
        assert_eq!(sent(&cookies, "https://nota.test", "/"), "");
        assert_eq!(sent(&cookies, "https://b.test", "/"), "");
        assert_eq!(sent(&cookies, "http://app.a.test", "/admin/x"), "w=2; p=3");
        assert_eq!(
            sent(&cookies, "http://app.a.test", "/administration"),
            "w=2"
        );
        assert_eq!(sent(&cookies, "http://app.a.test", "/login?a"), "w=2; d=4");
    }

    #[test]
    fn servers_change_and_delete_cookies() {
        let mut cookies = Cookies::default();
        let from = target("http://a.test");
        let mut learn = |line: &str| {
            let head = format!("HTTP/1.1 200 OK\r\nset-cookie: {line}");
            cookies.learn(&from, "/", &head);
            sent(&cookies, "http://a.test", "/")
        };
        assert_eq!(learn("a=1"), "a=1");
        assert_eq!(learn("b=x=y; Max-Age=100"), "a=1; b=x=y");
        assert_eq!(
            learn("a=2; Expires=Fri, 01 Jan 2100 00:00:00 GMT"),
            "a=2; b=x=y"
        );
        assert_eq!(learn("a=; Expires=Thu, 01 Jan 1970 00:00:00 GMT"), "b=x=y");
        assert_eq!(learn("b=; Max-Age=0"), "");
        assert_eq!(learn("c=; Expires=Thu, 01-Jan-1970 00:00:00 GMT"), "");
    }

    #[test]
    fn other_cookies_of_a_request_stay() {
        let mut head = "GET / HTTP/1.1\r\nCookie: lang=en; s=old\r\nX: y".to_string();
        set_cookies_in(
            &mut head,
            &[("s".into(), "new".into()), ("t".into(), "1".into())],
        );
        assert_eq!(
            head,
            "GET / HTTP/1.1\r\nCookie: lang=en; s=new; t=1\r\nX: y"
        );
    }
}
