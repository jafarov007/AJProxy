//! What the program tells about things that went wrong in the background.

use crate::testing::*;
use crate::ui::kit::icon;

/// A program that only accepts the certificate of the server itself.
fn strict(window: &Window, site: &Site, path: &str) -> Answer {
    let proxy = format!("http://127.0.0.1:{}", window.port());
    let server = site.certificate();
    let server = server.to_str().unwrap();
    curl(
        &[
            &["-x", &proxy, "--cacert", server, &site.url(path)],
            &OLD_TLS[..],
        ]
        .concat(),
    )
}

fn file() -> String {
    std::fs::read_to_string(crate::storage::dir().join("problems.log")).unwrap_or_default()
}

#[test]
#[ignore = "a scenario"]
fn programs_that_refuse_the_certificate_are_named() {
    let site = Site::https();
    let mut window = Window::open();
    window.settle();
    window.must_not_see(&["problem"]);
    for _ in 0..2 {
        assert_eq!(strict(&window, &site, "/pinned").status, 0);
    }
    window.wait_for("1 problem");
    window.click("1 problem");
    window.wait_for("2 times");
    window.must_see(&[
        "A program refused the certificate of AJProxy for 127.0.0.1",
        // What it says depends on the version of the program.
        "Its reason: ",
    ]);
    assert!(file().contains("refused the certificate of AJProxy for 127.0.0.1"));

    window.click("Copy all");
    assert!(window.copied.contains("(2x)"), "{}", window.copied);
    window.click("Pass it on undecrypted");
    window.must_see(&["127.0.0.1 is no longer decrypted"]);
    window.must_not_see(&["Pass it on undecrypted"]);
    assert_eq!(strict(&window, &site, "/pinned").status, 200);
    window.go("Settings");
    window.click("6 hosts");
    window.must_see(&["ytimg.com", "127.0.0.1"]);
    window.key(egui::Key::Escape);

    window.click("1 problem");
    window.click("Clear");
    window.must_not_see(&["problem", "What went wrong"]);
}

#[test]
#[ignore = "a scenario"]
fn unused_connections_are_no_problem() {
    use std::io::{Read, Write};
    let site = Site::https();
    let mut window = Window::open();
    for _ in 0..3 {
        let mut client = std::net::TcpStream::connect(("127.0.0.1", window.port())).unwrap();
        write!(client, "CONNECT {} HTTP/1.1\r\n\r\n", site.host()).unwrap();
        // All of it, or Windows takes the end for an error and forgets the rest.
        let answer = "HTTP/1.1 200 Connection Established\r\n\r\n";
        client.read_exact(&mut vec![0; answer.len()]).unwrap();
        // The start of a TLS message, and then nothing.
        client.write_all(&[22, 3, 1, 1, 0, 1]).unwrap();
    }
    window.wait("the note", |_| {
        file().matches("No TLS connection for 127.0.0.1").count() == 3
    });
    window.settle();
    window.must_not_see(&["problem"]);
}

#[test]
#[ignore = "a scenario"]
fn an_error_of_the_program_is_told_and_the_rest_goes_on() {
    crate::problems::watch_for_crashes();
    let site = Site::http();
    let mut window = Window::open();
    let _ = std::thread::spawn(|| panic!("a secret from the traffic")).join();
    window.wait_for("1 problem");
    window.click(icon::WARNING);
    window.must_see(&["An error in AJProxy itself", "problems.rs:"]);
    window.must_not_see(&["secret"]);
    assert!(file().contains("An error in AJProxy itself") && !file().contains("secret"));
    window.key(egui::Key::Escape);
    window.visit(&[site.url("/goes-on")]);
}

#[test]
#[ignore = "a scenario"]
fn no_file_tells_the_hosts_when_nothing_is_kept() {
    let site = Site::https();
    let mut window = Window::open();
    strict(&window, &site, "/pinned");
    window.wait("the file", |_| !file().is_empty());
    window.go("Settings");
    window.click("Keep traffic and open tabs between starts");
    strict(&window, &site, "/pinned");
    window.wait_for("1 problem");
    window.click("1 problem");
    window.wait_for("2 times");
    assert_eq!(file(), "");
}
