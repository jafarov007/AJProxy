//! Finds the addresses in what a server answered.

use std::sync::LazyLock;

use html5gum::{DefaultEmitter, Token, Tokenizer};
use regex::Regex;
use url::Url;

use crate::net::message::header;

/// Longer addresses are not for people.
const LONGEST: usize = 2000;
/// Of one document. Real pages have fewer.
const MOST: usize = 5000;
const LONGEST_TEXT: usize = 100;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Form {
    pub method: String,
    pub fields: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// Something that a browser would open.
    Link,
    /// A path in a script or in data, which may not exist.
    Mention,
    Form(Form),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub url: Url,
    pub kind: Kind,
    /// What people read on it.
    pub text: String,
    /// The names that its looks have, which often tell what it does.
    pub looks: String,
    /// Whether the page asks before it follows it, or sends more than GET.
    pub is_action: bool,
}

#[derive(Default)]
pub struct Found {
    pub links: Vec<Link>,
    /// Whether scripts have to draw the page first.
    pub needs_scripts: bool,
}

/// `body` without the encodings of its transfer.
pub fn find(head: &str, body: &[u8], page: &Url) -> Found {
    let mut found = Found::default();
    let status = crate::net::message::status_of(head);
    let moved = header(head, "location").filter(|_| (300..400).contains(&status));
    found.links.extend(moved.and_then(|to| link(page, to)));
    for value in crate::net::message::headers(head)
        .filter(|(name, _)| name.eq_ignore_ascii_case("link"))
        .flat_map(|(_, value)| value.split('<').skip(1))
    {
        let to = value.split('>').next().unwrap_or_default();
        found.links.extend(link(page, to));
    }

    let text = String::from_utf8_lossy(body);
    let kind = header(head, "content-type").unwrap_or_default();
    let kind = kind.to_ascii_lowercase();
    let start = text.trim_start_matches(['\u{feff}', ' ', '\n', '\r', '\t']);
    let looks_like_html = || {
        let start: String = start.chars().take(15).collect();
        let start = start.to_ascii_lowercase();
        start.starts_with("<!doctype html") || start.starts_with("<html")
    };
    if page.path() == "/robots.txt" && !looks_like_html() {
        robots(&text, page, &mut found.links);
    } else if kind.contains("html") || looks_like_html() {
        html(&text, page, &mut found, false);
    } else if kind.contains("xml") || start.starts_with("<?xml") {
        xml(&text, page, &mut found.links);
    } else if kind.contains("javascript") || kind.contains("json") {
        mentions(&text, page, &mut found.links);
    }
    found.links.truncate(MOST);
    found
}

/// An address as it is written on a page, if it can be opened with HTTP.
fn address(base: &Url, text: &str) -> Option<Url> {
    let text = text.trim();
    if text.is_empty() || text.starts_with('#') || text.len() > LONGEST {
        return None;
    }
    let mut url = base.join(text).ok()?;
    if !matches!(url.scheme(), "http" | "https") || !url.has_host() {
        return None;
    }
    url.set_fragment(None);
    // A link must not log anybody in.
    let _ = url.set_username("");
    let _ = url.set_password(None);
    (url.as_str().len() <= LONGEST).then_some(url)
}

fn link(base: &Url, text: &str) -> Option<Link> {
    Some(Link {
        url: address(base, text)?,
        kind: Kind::Link,
        text: String::new(),
        looks: String::new(),
        is_action: false,
    })
}

/// Without scripts, a browser shows what is in `noscript`, and so does this.
fn html(text: &str, page: &Url, found: &mut Found, is_inside: bool) {
    let mut base = page.clone();
    let mut has_base = false;
    // The link and the form that are open, by their place in the list.
    let (mut open, mut form) = (None::<usize>, None::<usize>);
    let (mut is_script, mut is_noscript) = (false, false);
    let mut inside = vec![];
    let mut scripts = 0;
    let links = &mut found.links;
    let mut emitter = DefaultEmitter::default();
    // Otherwise the text of scripts would be taken for tags.
    emitter.naively_switch_states(true);
    for token in Tokenizer::new_with_emitter(text, emitter).flatten() {
        if links.len() > MOST {
            break;
        }
        let tag = match token {
            Token::StartTag(tag) => tag,
            Token::EndTag(tag) => {
                match &**tag.name {
                    b"a" => open = None,
                    b"form" => form = None,
                    b"script" => is_script = false,
                    b"noscript" => is_noscript = false,
                    _ => {}
                }
                continue;
            }
            Token::String(text) => {
                let text = String::from_utf8_lossy(&text);
                if is_script {
                    mentions(&text, page, links);
                } else if is_noscript {
                    inside.push(text.into_owned());
                } else if let Some(link) = open.and_then(|at| links.get_mut(at)) {
                    add_text(&mut link.text, &text);
                }
                continue;
            }
            _ => continue,
        };
        let value = |name: &str| {
            let value = tag.attributes.get(name.as_bytes())?;
            Some(String::from_utf8_lossy(value).into_owned())
        };
        let looks = [value("class"), value("id"), value("data-icon")];
        let looks = looks.into_iter().flatten().collect::<Vec<_>>().join(" ");
        // An icon or a picture inside of a link.
        if let Some(link) = open.and_then(|at| links.get_mut(at)) {
            link.looks += &format!(" {looks}");
            for name in ["alt", "title", "aria-label"] {
                add_text(&mut link.text, &value(name).unwrap_or_default());
            }
        }
        match &**tag.name {
            b"base" if !has_base => {
                if let Some(url) = value("href").and_then(|to| address(page, &to)) {
                    (base, has_base) = (url, true);
                }
            }
            b"a" | b"area" => {
                open = None;
                let Some(mut link) = value("href").and_then(|to| link(&base, &to)) else {
                    continue;
                };
                for name in ["title", "aria-label", "alt"] {
                    add_text(&mut link.text, &value(name).unwrap_or_default());
                }
                link.looks = looks;
                let asks = ["data-confirm", "data-turbo-confirm", "hx-confirm"];
                let method = ["data-method", "data-turbo-method"];
                link.is_action = asks.iter().any(|name| value(name).is_some())
                    || value("onclick").is_some_and(|code| code.contains("confirm("))
                    || method
                        .iter()
                        .filter_map(|name| value(name))
                        .any(|method| !method.eq_ignore_ascii_case("get"));
                open = (&**tag.name == b"a").then_some(links.len());
                links.push(link);
            }
            b"form" => {
                let to = value("action").unwrap_or_default();
                let url = match to.trim() {
                    "" => Some(page.clone()),
                    to => address(&base, to),
                };
                let method = value("method").unwrap_or_default().to_ascii_uppercase();
                let kind = Kind::Form(Form {
                    method: match method.as_str() {
                        "POST" => method,
                        _ => "GET".into(),
                    },
                    fields: vec![],
                });
                form = url.is_some().then_some(links.len());
                links.extend(url.map(|url| Link {
                    url,
                    kind,
                    text: String::new(),
                    looks,
                    is_action: true,
                }));
            }
            b"input" | b"select" | b"textarea" | b"button" => {
                let open = form.and_then(|at| links.get_mut(at));
                let Some(Link {
                    kind: Kind::Form(form),
                    text,
                    ..
                }) = open
                else {
                    continue;
                };
                let kind = value("type").unwrap_or_default().to_ascii_lowercase();
                let own = value("value").unwrap_or_default();
                if kind == "submit" {
                    add_text(text, &own);
                }
                if let Some(name) = value("name").filter(|name| !name.is_empty()) {
                    if form.fields.len() < 200 {
                        form.fields.push((name, own));
                    }
                }
            }
            b"script" => {
                is_script = true;
                if let Some(link) = value("src").and_then(|to| link(&base, &to)) {
                    scripts += 1;
                    links.push(link);
                }
            }
            b"noscript" => is_noscript = !is_inside,
            b"iframe" | b"frame" => {
                links.extend(value("src").and_then(|to| link(&base, &to)));
            }
            b"link" => {
                let rel = value("rel").unwrap_or_default().to_ascii_lowercase();
                // The others only prepare a connection or a picture.
                let is_page = ["next", "prev", "alternate", "canonical", "manifest"];
                if rel.split_whitespace().any(|word| is_page.contains(&word)) {
                    links.extend(value("href").and_then(|to| link(&base, &to)));
                }
            }
            b"meta" => {
                let is_refresh = value("http-equiv")
                    .is_some_and(|name| name.trim().eq_ignore_ascii_case("refresh"));
                let to = value("content").filter(|_| is_refresh).and_then(|text| {
                    let at = text.to_ascii_lowercase().find("url=")?;
                    let to = text.get(at + 4..)?.trim().trim_matches(['"', '\'']);
                    link(&base, to)
                });
                links.extend(to);
            }
            _ => {}
        }
    }
    for text in inside {
        html(&text, &base, found, true);
    }
    let links = &found.links;
    let is_real = |link: &&Link| link.kind == Kind::Link && !link.url.path().ends_with(".js");
    found.needs_scripts = scripts > 0 && links.iter().filter(is_real).count() < 3;
}

fn add_text(to: &mut String, text: &str) {
    for word in text.split_whitespace() {
        if to.len() + word.len() > LONGEST_TEXT {
            return;
        }
        if !to.is_empty() {
            to.push(' ');
        }
        *to += word;
    }
}

/// Site maps and feeds.
fn xml(text: &str, page: &Url, links: &mut Vec<Link>) {
    static PLACES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)<(?:loc|link|guid)>\s*(?:<!\[CDATA\[)?\s*([^<\]\s]+)|<link[^>]*\shref=.([^'\x22>]+)")
            .expect("a pattern that was tested")
    });
    for part in PLACES.captures_iter(text).take(MOST) {
        let to = part.get(1).or(part.get(2)).map_or("", |to| to.as_str());
        links.extend(link(page, &html_escape::decode_html_entities(to)));
    }
}

/// The paths that a site tells search engines about.
fn robots(text: &str, page: &Url, links: &mut Vec<Link>) {
    for line in text.lines().take(MOST) {
        let line = line.split('#').next().unwrap_or_default();
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "sitemap" => links.extend(link(page, value)),
            // A pattern is no address, but what is before it can be one.
            "allow" | "disallow" => {
                let end = value.find(['*', '$']).unwrap_or(value.len());
                let path = &value[..end];
                if path.starts_with('/') && path.len() > 1 {
                    let guess = link(page, path).map(|link| Link {
                        kind: Kind::Mention,
                        ..link
                    });
                    links.extend(guess);
                }
            }
            _ => {}
        }
    }
}

/// What looks like an address in a script or in data.
fn mentions(text: &str, page: &Url, links: &mut Vec<Link>) {
    static PLACES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"["'`]((?:https?://[A-Za-z0-9.\-:]+)?/[A-Za-z0-9_~%][A-Za-z0-9_~%./\-]*(?:\?[A-Za-z0-9_~%./\-=&\[\]]*)?)["'`]"#)
            .expect("a pattern that was tested")
    });
    let text = text.replace("\\/", "/").replace("\\u002F", "/");
    let text = text.replace("\\u002f", "/").replace("\\u0026", "&");
    for part in PLACES.captures_iter(&text) {
        if links.len() > MOST {
            return;
        }
        let found = link(page, &part[1]).map(|link| Link {
            kind: Kind::Mention,
            ..link
        });
        links.extend(found);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> Url {
        Url::parse("https://a.test/shop/index.html?x=1").unwrap()
    }

    fn found(kind: &str, body: &str) -> Found {
        let head = format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}");
        find(&head, body.as_bytes(), &page())
    }

    fn urls(found: &Found) -> Vec<&str> {
        found.links.iter().map(|link| link.url.as_str()).collect()
    }

    #[test]
    fn everything_that_a_browser_would_open() {
        let found = found(
            "text/html; charset=utf-8",
            r##"<!doctype html><HEAD><link rel=stylesheet href=/a.css><link rel="next" href="?page=2">
            <meta http-equiv=Refresh content="5; URL='/later'"></head>
            <A HREF='item/1?a=1&amp;b=2#top' title="First">One <b>item</b></a>
            <a href="#top">up</a> <a href="mailto:a@b.test">mail</a> <a href=" javascript:void(0) ">js</a>
            <a href="https://user:pw@other.test:8443/x">other</a> <a href="//cdn.test/y">cdn</a>
            <!-- <a href="/hidden">no</a> --><textarea><a href="/text">no</a></textarea>
            <iframe src=/frame></iframe><noscript><a href=/plain>Plain</a></noscript><area href=/map><a href="http://[bad">broken</a>
            <script src="/app.js"></script><script>go("/api/orders?open=1"); s = "<a href='/no'>"; // "//x"
            fetch('/api/items/' + id); r = "/"; b = '\/escaped\/path'</script>"##,
        );
        assert_eq!(
            urls(&found),
            [
                "https://a.test/shop/index.html?page=2",
                "https://a.test/later",
                "https://a.test/shop/item/1?a=1&b=2",
                "https://other.test:8443/x",
                "https://cdn.test/y",
                "https://a.test/frame",
                "https://a.test/map",
                "https://a.test/app.js",
                "https://a.test/api/orders?open=1",
                "https://a.test/no",
                "https://a.test/api/items/",
                "https://a.test/escaped/path",
                "https://a.test/plain",
            ]
        );
        assert_eq!(found.links[2].text, "First One item");
        assert_eq!(found.links[8].kind, Kind::Mention);
        assert!(!found.needs_scripts);
    }

    #[test]
    fn what_a_link_is_for() {
        let found = found(
            "text/html",
            r#"<base href="/admin/"><base href="/second/">
            <a href="x?id=7" class="btn btn-delete"><i class="fa fa-trash"></i></a>
            <a href="y" onclick="return confirm('Sure?')">Go</a>
            <a href="z" data-method="DELETE">Go</a> <a href="w" data-method="get">Go</a>
            <form action="save" method="post"><input name=a value=1><select name=b></select>
            <input type=submit value="Send it"></form><input name=outside>
            <form><input name=q></form>"#,
        );
        assert_eq!(found.links[0].url.as_str(), "https://a.test/admin/x?id=7");
        assert_eq!(found.links[0].looks, "btn btn-delete fa fa-trash");
        let is_action: Vec<bool> = found.links.iter().map(|link| link.is_action).collect();
        assert_eq!(is_action, [false, true, true, false, true, true]);
        let form = &found.links[4];
        assert_eq!(
            (form.url.path(), &form.text[..]),
            ("/admin/save", "Send it")
        );
        let fields = vec![("a".to_string(), "1".to_string()), ("b".into(), "".into())];
        let method = "POST".to_string();
        assert_eq!(form.kind, Kind::Form(Form { method, fields }));
        assert_eq!(found.links[5].url, page());
    }

    #[test]
    fn other_documents() {
        let map = "<?xml version='1.0'?><urlset><url><loc> https://a.test/p?a=1&amp;b=2 </loc></url><url><loc><![CDATA[https://a.test/q]]></loc></url></urlset>";
        assert_eq!(
            urls(&found("application/xml", map)),
            ["https://a.test/p?a=1&b=2", "https://a.test/q"]
        );
        let data = r#"{"next":"https:\/\/a.test\/list?page=2","image":"/i.png","n":"a/b","x":"/"}"#;
        assert_eq!(
            urls(&found("application/hal+json", data)),
            ["https://a.test/list?page=2", "https://a.test/i.png"]
        );
        assert!(found("text/plain", "\"/a\"").links.is_empty());

        let robots = Url::parse("https://a.test/robots.txt").unwrap();
        let text = "User-agent: *\nDisallow: /admin/ # secret\nDisallow: /*.pdf$\nDisallow: /tmp/*/x\nDisallow:\nSitemap: https://a.test/map.xml";
        let list = find("HTTP/1.1 200 OK", text.as_bytes(), &robots);
        assert_eq!(
            urls(&list),
            [
                "https://a.test/admin/",
                "https://a.test/tmp/",
                "https://a.test/map.xml"
            ]
        );
        let moved = find("HTTP/1.1 302 Found\r\nLocation: ../x#y", b"", &page());
        assert_eq!(urls(&moved), ["https://a.test/x"]);
        let not_moved = find("HTTP/1.1 200 OK\r\nLocation: /x", b"", &page());
        assert!(not_moved.links.is_empty());
        let empty = found(
            "text/html",
            "<div id=root></div><script src=/app.js></script>",
        );
        assert!(empty.needs_scripts);
    }

    /// Made to keep a reader busy, or to break it.
    #[test]
    fn hostile_pages_take_no_time() {
        let many = |part: &str| part.repeat(4_000_000 / part.len());
        for text in [
            many("<a href=\""),
            many("<a href=/x>"),
            many("<"),
            many("&"),
            many("<form><input name=x>"),
            many("<noscript>"),
            many("<noscript></noscript>"),
            many("<textarea>"),
            many("\"/a"),
            format!("<script>{}", many("\"/a\\/")),
            format!("<a href=/>{}", many("<b title=x>word ")),
            format!(
                "<a {}>",
                (0..200_000).map(|i| format!("a{i}=1 ")).collect::<String>()
            ),
        ] {
            let started = std::time::Instant::now();
            for kind in ["text/html", "text/xml", "application/json"] {
                assert!(found(kind, &text).links.len() <= MOST);
            }
            let took = started.elapsed().as_secs();
            assert!(took < 20, "{} took {took} s", &text[..20]);
        }
        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/html";
        find(head, b"\xff\xfe<a href=\"\xc3\x28\">\0", &page());
    }
}
