//! The part of the test site for the crawler. It has everything that such
//! programs fall into. Addresses with `harm` in them must never be asked for.

use std::sync::atomic::{AtomicUsize, Ordering};

/// The type, the status, more headers and the page.
pub struct Page {
    pub kind: &'static str,
    pub status: &'static str,
    pub headers: Vec<(&'static str, String)>,
    pub body: String,
}

fn page(kind: &'static str, body: impl Into<String>) -> Page {
    Page {
        kind,
        status: "200 OK",
        headers: vec![],
        body: body.into(),
    }
}

fn html(body: impl Into<String>) -> Page {
    page("text/html; charset=utf-8", body)
}

fn moved(to: String) -> Page {
    Page {
        status: "302 Found",
        headers: vec![("Location", to)],
        ..html("")
    }
}

pub fn robots() -> Page {
    page(
        "text/plain",
        "User-agent: *\nDisallow: /maze/from-robots/\nDisallow: /maze/harm/logout\n",
    )
}

pub fn site_map(host: &str) -> Page {
    page(
        "application/xml",
        format!("<?xml version=\"1.0\"?><urlset><url><loc>http://{host}/maze/from-sitemap</loc></url></urlset>"),
    )
}

pub fn respond(query: &str, parts: &[&str], busy: &AtomicUsize) -> Page {
    let number = |text: &str| text.parse::<i64>().unwrap_or(0);
    match parts {
        [] => {
            let stranger = query.strip_prefix("stranger=").unwrap_or("9");
            let items: String = (1..=40)
                .map(|i| format!("<li><a href=/maze/item/{i}>Item {i}</a>\n"))
                .collect();
            // Broken as real pages are: nothing is closed, and quotes differ.
            html(format!(
                r##"<html><title>Maze</title><link rel=stylesheet href=/style.css>
<nav><a href="maze/a">A<a href='/maze/a#part'>A again<a href=/maze/moved>Moved</a>
<a href="/maze/out?to={stranger}">Elsewhere</a> <a href="http://127.0.0.1:{stranger}/harm">Partner</a>
<a href="mailto:a@acme.test">Mail</a><a href="javascript:harm()">Script</a>
<a href="/maze/harm/logout">Bye</a> <a href="/maze/harm?id=7">Sil</a> <a href="/maze/harm?id=8" class="icon-trash"></a>
<a href="/maze/harm?id=9" onclick="return confirm('Sure?')">Go</a> <a href="/maze/harm.pdf">Prices</a>
<ul>{items}</ul><a href="/maze/day/1">Calendar</a><iframe src="/maze/frame"></iframe>
<form action="/maze/harm-form" method=post><input name=name value="Ada Moss"><input type=hidden name=token value="t+1"></form>
<form action="/maze/harm-search"><input name=q></form>
<img src="/logo.png"><script src="/maze/app.js"></script><a href="unclosed"##
            ))
        }
        ["app.js"] => page(
            "text/javascript",
            "fetch('/maze/api/hidden'); fetch(`/maze/user/${id}`); post('/maze/harm/delete')",
        ),
        ["moved"] => moved("/maze/goal".into()),
        ["out"] => {
            let port = query.strip_prefix("to=").unwrap_or("9");
            moved(format!("http://127.0.0.1:{port}/harm"))
        }
        // Every day has a next one.
        ["day", day] => {
            let day = number(day);
            html(format!(
                "<a href=/maze/day/{}>Before</a><a href=/maze/day/{}>Next</a><a href=x/y/>In</a>",
                day - 1,
                day + 1
            ))
        }
        // Every page has a page below it, without any numbers.
        ["endless", rest @ ..] => {
            let letter = char::from(b'a' + (rest.len() % 26) as u8);
            html(format!(
                "<a href='/maze/endless/{}/{letter}'>On</a>",
                rest.join("/")
            ))
        }
        ["busy", times] => {
            let count = busy.fetch_add(1, Ordering::SeqCst) as i64;
            if count >= number(times) {
                return html("Here again");
            }
            let headers = match count {
                1 => vec![("Retry-After", "1".to_string())],
                _ => vec![],
            };
            Page {
                status: "503 Service Unavailable",
                headers,
                ..html("Too many")
            }
        }
        ["closed"] => Page {
            status: "429 Too Many Requests",
            headers: vec![("Retry-After", "3600".into())],
            ..html("Not today")
        },
        _ => html(format!(
            "<title>{}</title><a href=/maze>Home</a>",
            parts.join(" ")
        )),
    }
}
