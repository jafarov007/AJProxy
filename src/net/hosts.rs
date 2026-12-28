//! Which hosts a setting is about.

/// The rule for every field in which hosts can be chosen:
///
/// - `example.com` stands for this host and everything below it, as does
///   `*.example.com`. It does not stand for `notexample.com` or
///   `example.com.evil.net`, which belong to others.
/// - Any other `*` stands for any text, as in `api-*.example.com`.
/// - With a port, as in `example.com:8443`, only that port counts.
pub fn matches(pattern: &str, host: &str) -> bool {
    let (pattern, host) = (clean(pattern), clean(host));
    let (name, port) = split_port(&host);
    let (wanted, wanted_port) = split_port(&pattern);
    if wanted_port.is_some() && wanted_port != port {
        return false;
    }
    let wanted = wanted.strip_prefix("*.").unwrap_or(wanted);
    if wanted.is_empty() {
        return false;
    }
    if fits(wanted, name) {
        return true;
    }
    // Addresses have nothing below them.
    let is_address = name.starts_with('[') || name.parse::<std::net::Ipv4Addr>().is_ok();
    !is_address
        && name
            .match_indices('.')
            .any(|(dot, _)| fits(wanted, &name[dot + 1..]))
}

/// The hosts in a text. People separate them in many ways.
pub fn split(text: &str) -> Vec<String> {
    text.split([',', ';', ' ', '\t', '\r', '\n'])
        .filter(|host| !host.is_empty())
        .map(str::to_string)
        .collect()
}

/// Without the sign that changes nothing.
pub fn short(host: &str) -> &str {
    host.strip_prefix("*.").unwrap_or(host)
}

/// What somebody wrote, as it comes into a list, or what is wrong with it.
pub fn check(text: &str, list: &[String]) -> Result<String, String> {
    // Often a copied address.
    let host = text.split_once("://").map_or(text, |(_, rest)| rest);
    let host = host.split(['/', '?', '#']).next().unwrap_or_default();
    // Before the last dot goes, or half a host would stand for all of them.
    let host = clean(short(host));
    let is_known = |c: char| c.is_alphanumeric() || "-_.*:[]".contains(c);
    let (name, port) = split_port(&host);
    let is_port = port.is_none_or(|port| port.parse::<u16>().is_ok_and(|port| port != 0));
    if name.is_empty() || !is_port || !host.chars().all(is_known) || host.contains("..") {
        return Err(format!("{text} is not a host"));
    }
    match list.iter().find(|own| matches(own, &host)) {
        Some(own) if short(own).eq_ignore_ascii_case(&host) => {
            Err(format!("{host} is in the list already"))
        }
        Some(own) => Err(format!("{} already stands for {host}", short(own))),
        None => Ok(host),
    }
}

fn clean(host: &str) -> String {
    host.trim().trim_end_matches('.').to_lowercase()
}

/// IPv6 addresses are in brackets, so their colons are no ports.
fn split_port(host: &str) -> (&str, Option<&str>) {
    match host.rsplit_once(':') {
        Some((name, port)) if !port.contains(']') && !name.contains(':') | name.ends_with(']') => {
            (name, Some(port))
        }
        _ => (host, None),
    }
}

fn fits(pattern: &str, text: &str) -> bool {
    let Some((start, rest)) = pattern.split_once('*') else {
        return pattern == text;
    };
    let Some(text) = text.strip_prefix(start) else {
        return false;
    };
    (0..=text.len())
        .filter(|at| text.is_char_boundary(*at))
        .any(|at| fits(rest, &text[at..]))
}

#[cfg(test)]
mod tests {
    use super::{check, matches, split};

    #[test]
    fn hosts_are_taken_as_people_write_them() {
        let none = [];
        for (text, host) in [
            ("Example.com", "example.com"),
            ("*.example.com", "example.com"),
            ("https://shop.test/cart?id=1", "shop.test"),
            ("http://shop.test:8443", "shop.test:8443"),
            ("api-*.shop.test", "api-*.shop.test"),
            ("[::1]:443", "[::1]:443"),
            ("192.168.1.1", "192.168.1.1"),
        ] {
            assert_eq!(check(text, &none).as_deref(), Ok(host));
        }
        for text in [
            "",
            "*.",
            "https://",
            "a b",
            "shop.test:0",
            "a..b",
            "me@shop.test",
        ] {
            assert!(check(text, &none).is_err(), "{text}");
        }
        let list = ["*.shop.test".to_string()];
        let error = |text| check(text, &list).unwrap_err();
        assert_eq!(error("shop.test"), "shop.test is in the list already");
        assert_eq!(
            error("a.shop.test"),
            "shop.test already stands for a.shop.test"
        );
        assert!(check("eshop.test", &list).is_ok());
        assert_eq!(
            split(" a.test,b.test;\n c.test ,"),
            ["a.test", "b.test", "c.test"]
        );
    }

    #[test]
    fn hosts_of_others_never_match() {
        for host in [
            "example.com",
            "api.example.com",
            "A.B.Example.com",
            "example.com:8443",
        ] {
            assert!(matches("example.com", host), "{host}");
            assert!(matches(" *.Example.com ", host), "{host}");
        }
        for host in [
            "notexample.com",
            "example.com.evil.net",
            "example.co",
            "com",
            "",
        ] {
            assert!(!matches("example.com", host), "{host}");
            assert!(!matches("*.example.com", host), "{host}");
        }
        assert!(!matches("", "example.com"));
        assert!(!matches("api.example.com", "example.com"));
    }

    #[test]
    fn stars_ports_and_addresses() {
        assert!(matches("*", "anything.test"));
        assert!(matches("api-*.example.com", "api-eu.example.com"));
        assert!(!matches("api-*.example.com", "www.example.com"));
        assert!(matches("*google*", "www.google.de"));
        assert!(matches("example.com:8443", "example.com:8443"));
        assert!(!matches("example.com:8443", "example.com"));
        assert!(!matches("example.com:8443", "example.com:443"));
        assert!(matches("10.0.0.1", "10.0.0.1:80"));
        assert!(!matches("0.0.1", "10.0.0.1"));
        assert!(matches("[::1]", "[::1]:8080"));
        assert!(!matches("[::1]", "[::2]"));
        assert!(matches("[::1]:80", "[::1]:80") && !matches("[::1]:80", "[::1]:81"));
    }
}
