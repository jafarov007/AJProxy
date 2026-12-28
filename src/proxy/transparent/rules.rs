//! The commands that send the traffic of others to a listener. AJProxy only
//! shows them, and they only catch what was chosen. So the rest of the
//! computer stays online, also when AJProxy does not run.

/// Whose traffic it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// Programs of this computer that are started for this.
    Programs,
    /// Everything that comes in through this interface.
    Interface(String),
}

impl Source {
    pub fn title(&self) -> String {
        match self {
            Self::Programs => "A program on this computer".into(),
            Self::Interface(name) => {
                let is = |starts: &[&str]| starts.iter().any(|start| name.starts_with(start));
                let who = match () {
                    _ if is(&["docker", "br-", "podman", "cni", "lxc", "lxd"]) => "Containers",
                    _ if is(&["virbr", "vboxnet", "vmnet", "tap"]) => "Virtual machines",
                    _ => "Other devices",
                };
                format!("{who} behind {name}")
            }
        }
    }
}

/// Programs, and every interface that others could come through.
pub fn sources() -> Vec<Source> {
    let mut names: Vec<String> = match cfg!(test) {
        // Pictures must not depend on the computer.
        true => ["wlan0", "docker0", "virbr0"].map(String::from).into(),
        false => std::fs::read_dir("/sys/class/net")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            // One half of a pair belongs to a single container.
            .filter(|name| name != "lo" && !name.starts_with("veth"))
            .collect(),
    };
    names.sort();
    let interfaces = names.into_iter().map(Source::Interface);
    std::iter::once(Source::Programs)
        .chain(interfaces)
        .collect()
}

/// How the rule knows the programs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Group {
    /// By the slice of systemd that they are started in.
    Slice { user: u32 },
    /// By a group of users, where there is no systemd.
    Users,
}

impl Group {
    pub fn of_this_computer() -> Self {
        // As for the interfaces.
        match cfg!(test) {
            true => Self::Slice { user: 1000 },
            false => Self::found(),
        }
    }

    #[cfg(target_os = "linux")]
    fn found() -> Self {
        use std::os::unix::fs::MetadataExt;
        let user = std::fs::metadata("/proc/self").map_or(0, |own| own.uid());
        let folder = format!("/sys/fs/cgroup/user.slice/user-{user}.slice/user@{user}.service");
        match std::path::Path::new(&folder).is_dir() {
            true => Self::Slice { user },
            false => Self::Users,
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn found() -> Self {
        Self::Users
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commands {
    pub begin: String,
    /// Starts a program so that the rule catches it.
    pub start: Option<String>,
    pub end: String,
}

/// Without `with_http3`, that is refused, so that programs use HTTP/2 instead.
/// With it, only what begins now is sent on. The listener knows nothing of
/// connections that were there before, so those are refused as well.
pub fn commands(source: &Source, group: &Group, port: u16, with_http3: bool) -> Commands {
    let table = format!("ajproxy_{port}");
    let (prepare, hook, who, start) = match (source, group) {
        (Source::Programs, Group::Slice { user }) => (
            "systemctl --user start ajproxy.slice\n",
            "output",
            format!("socket cgroupv2 level 4 \"user.slice/user-{user}.slice/user@{user}.service/ajproxy.slice\""),
            Some("systemd-run --user --scope --slice=ajproxy.slice PROGRAM"),
        ),
        (Source::Programs, Group::Users) => (
            "sudo groupadd -f ajproxy\n",
            "output",
            "meta skgid ajproxy".to_string(),
            Some("sudo -g ajproxy PROGRAM"),
        ),
        // What is meant for this computer itself stays as it is.
        (Source::Interface(name), _) => (
            "",
            "prerouting",
            format!("iifname \"{name}\" fib daddr type != local"),
            None,
        ),
    };
    // Packets of others cannot be refused before their way is known.
    let later = match source {
        Source::Programs => "output",
        Source::Interface(_) => "forward",
    };
    let refusal = format!(
        "\x20 chain no_http3 {{\n\
         \x20   type filter hook {later} priority 0;\n\
         \x20   {who} \\\n\
         \x20     udp dport 443 reject\n\
         \x20 }}\n"
    );
    // The first bit says that this packet begins a connection.
    let http3 = format!(
        "\x20   {who} \\\n\
         \x20     udp dport 443 @th,64,1 1 redirect to :{port}\n"
    );
    let http3 = if with_http3 { &http3 } else { "" };
    // Naming the table first makes it possible to run it twice.
    let begin = format!(
        "{prepare}sudo nft -f - <<'END'\n\
         table inet {table}\n\
         delete table inet {table}\n\
         table inet {table} {{\n\
         \x20 chain take {{\n\
         \x20   type nat hook {hook} priority -100;\n\
         \x20   {who} \\\n\
         \x20     tcp dport {{ 80, 443 }} redirect to :{port}\n\
         {http3}\
         \x20 }}\n\
         {refusal}\
         }}\n\
         END"
    );
    Commands {
        begin,
        start: start.map(str::to_string),
        end: format!("sudo nft delete table inet {table}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_chosen_is_caught() {
        let rules = |source: &Source, group: &Group, word: &str, with_http3: bool| {
            let all = commands(source, group, 8081, with_http3);
            assert!(all.end.ends_with("ajproxy_8081"));
            let lines: Vec<_> = all.begin.lines().map(str::trim).collect();
            let at = lines.iter().position(|line| line.contains(word))?;
            Some(lines[at - 2..=at].join(" ").replace("\\ ", ""))
        };
        let rule = |source: &Source, group: &Group| {
            let rule = rules(source, group, "redirect", false).unwrap();
            let (hook, rule) = rule.split_once("; ").unwrap();
            assert!(hook.starts_with("type nat hook"));
            rule.to_string()
        };
        let slice = Group::Slice { user: 1000 };
        assert_eq!(
            rule(&Source::Programs, &slice),
            "socket cgroupv2 level 4 \"user.slice/user-1000.slice/user@1000.service/ajproxy.slice\" tcp dport { 80, 443 } redirect to :8081"
        );
        assert!(rule(&Source::Programs, &Group::Users).starts_with("meta skgid ajproxy tcp"));
        let phone = Source::Interface("wlan0".into());
        assert!(rule(&phone, &slice).starts_with("iifname \"wlan0\" fib daddr type != local tcp"));
        assert_eq!(commands(&phone, &slice, 1, false).start, None);

        // The same ones cannot use HTTP/3.
        let refusal = |source: &Source| rules(source, &slice, "reject", false).unwrap();
        assert_eq!(
            refusal(&phone),
            "type filter hook forward priority 0; iifname \"wlan0\" fib daddr type != local udp dport 443 reject"
        );
        let own = refusal(&Source::Programs);
        assert!(own.starts_with("type filter hook output priority 0; socket cgroupv2 level 4"));
        assert!(own.ends_with("ajproxy.slice\" udp dport 443 reject"));
        assert!(!commands(&phone, &slice, 1, false).begin.contains("@th"));

        // Or can, but for connections that are there already.
        let taken = rules(&phone, &slice, "@th", true).unwrap();
        assert!(taken.ends_with(
            "iifname \"wlan0\" fib daddr type != local udp dport 443 @th,64,1 1 redirect to :8081"
        ));
        let rest = rules(&phone, &slice, "reject", true).unwrap();
        assert_eq!(rest, refusal(&phone));
    }
}
