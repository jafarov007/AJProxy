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
    use super::matches;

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
