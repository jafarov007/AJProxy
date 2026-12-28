//! The tabs of the Repeater.

#[derive(serde::Serialize, serde::Deserialize)]
pub struct RepeaterTab {
    pub name: String,
    pub target_host: String,
    pub target_port: String,
    pub is_tls: bool,
    pub draft: crate::net::Draft,
    pub fix_content_length: bool,
    #[serde(skip)]
    pub in_flight: Option<crate::repeater::InFlight>,
    /// Everything that was sent, the oldest first.
    #[serde(skip)]
    pub sends: Vec<RepeaterSend>,
    /// Number of the send whose response is shown.
    #[serde(skip)]
    pub shown: Option<usize>,
    /// Number of the send that the others are compared with.
    #[serde(skip, default = "first_send")]
    pub against: Option<usize>,
    /// Edits that were left for an earlier send.
    #[serde(skip)]
    pub unsent: Option<crate::net::Draft>,
    /// Number and text of the captured request this started from.
    #[serde(default)]
    pub origin: Option<(u32, String)>,
    /// Its body, if that is no text.
    #[serde(default)]
    pub origin_body: Option<Vec<u8>>,
    /// Sends exactly what is written, whatever sessions there are.
    #[serde(default)]
    pub without_session: bool,
    /// Whether it is sent at the same moment as others.
    #[serde(default)]
    pub in_group: bool,
    /// How often it is sent then.
    #[serde(default = "once")]
    pub copies: String,
    #[serde(skip)]
    pub view: super::MessageView,
    #[serde(skip)]
    pub is_raw: bool,
}

fn once() -> String {
    "1".into()
}

fn first_send() -> Option<usize> {
    Some(1)
}

pub struct RepeaterSend {
    pub number: usize,
    pub draft: crate::net::Draft,
    pub target: String,
    pub answer: Option<RepeaterAnswer>,
}

/// An answer, prepared for display.
pub struct RepeaterAnswer {
    pub text: String,
    /// The same with the numbers of its fields instead of names, if it has
    /// messages of gRPC. Other tools compare this one.
    pub numbered: Option<String>,
    /// The same with JSON spread over several lines.
    pub indented: Option<String>,
    pub status: u16,
    /// How the call ended, if it is one of gRPC.
    pub call: Option<crate::grpc::Status>,
    pub size: usize,
    pub duration_ms: u64,
    pub is_error: bool,
    /// The session it was sent with, and what that did.
    pub session: Option<(String, crate::session::Note)>,
    /// How it was sent together with others.
    pub spread: Option<crate::net::together::Spread>,
}

impl RepeaterAnswer {
    pub fn failed(error: String, duration_ms: u64) -> Self {
        Self {
            text: error,
            numbered: None,
            indented: None,
            status: 0,
            call: None,
            size: 0,
            duration_ms,
            is_error: true,
            session: None,
            spread: None,
        }
    }
}

impl RepeaterTab {
    pub fn find(&self, number: usize) -> Option<&RepeaterSend> {
        self.sends.iter().find(|send| send.number == number)
    }

    /// How often it is sent with the group, if that is written properly.
    pub fn copies(&self) -> Option<usize> {
        let copies = self.copies.trim().parse().ok();
        copies.filter(|copies| (1..=100).contains(copies))
    }

    pub fn blank(number: usize) -> Self {
        Self {
            name: format!("Request {number}"),
            target_host: String::new(),
            target_port: "443".into(),
            is_tls: true,
            draft: crate::net::Draft {
                text: "GET / HTTP/1.1\r\nHost: example.com\r\nAccept: */*\r\n\r\n".into(),
                binary_body: None,
            },
            fix_content_length: true,
            in_flight: None,
            sends: vec![],
            shown: None,
            against: Some(1),
            unsent: None,
            origin: None,
            origin_body: None,
            without_session: false,
            in_group: false,
            copies: once(),
            view: Default::default(),
            is_raw: false,
        }
    }

    pub fn target(&self) -> super::http::Target {
        super::http::Target {
            host: self.target_host.trim().to_string(),
            port: self.target_port.trim().to_string(),
            is_tls: self.is_tls,
        }
    }
}
