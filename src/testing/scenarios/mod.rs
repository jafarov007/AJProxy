//! What people do with AJProxy, from the click to the bytes at the server.
//!
//! The program keeps its state in one place, so every scenario runs in a
//! process of its own, with an empty home folder. `every_scenario` starts
//! them all, several at once:
//!
//! `cargo test every_scenario`, or only some with `SCENARIOS=repeater`.
//!
//! One that fails leaves a picture of its window and all that it wrote in
//! `target/scenarios`.

mod access;
mod capture;
mod crawler;
mod extensions;
mod graphql;
mod grpc;
mod history;
mod http3;
mod intercept;
mod intruder;
mod load;
mod looks;
mod probe;
mod problems;
mod programs;
mod projects;
mod repeater;
mod scanner;
mod sessions;
mod settings;
mod start;
mod targets;
mod tools;
#[cfg(target_os = "linux")]
mod transparent;
mod upstream;
mod websockets;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const HERE: &str = "ajproxy::testing::scenarios::";
/// The computers of GitHub are slow.
fn time_limit() -> Duration {
    Duration::from_secs(if std::env::var_os("CI").is_some() {
        400
    } else {
        150
    })
}

/// Starts one scenario, or a part of one, with this home folder.
pub fn process(name: &str, home: &Path, ports: usize) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    let name = name.trim_start_matches("ajproxy::");
    command
        .args([
            name,
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("SCENARIO", name.rsplit("::").next().unwrap())
        .env("SCENARIO_PORTS", ports.to_string())
        .stdin(Stdio::null());
    if name.contains("::looks::") {
        // Some pages show local times.
        command.env("TZ", "UTC");
    }
    command
}

fn names() -> Vec<String> {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--list", "--ignored", "--format", "terse"])
        .output()
        .unwrap();
    let wanted = std::env::var("SCENARIOS").unwrap_or_default();
    let here = HERE.trim_start_matches("ajproxy::");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.strip_suffix(": test"))
        // Parts of a scenario are started by the scenario.
        .filter(|name| name.starts_with(here) && !name.contains("::part_"))
        .filter(|name| wanted.split(',').any(|wanted| name.contains(wanted)))
        .map(str::to_string)
        .collect()
}

/// Returns what went wrong.
fn run(name: &str, number: usize) -> Result<(), String> {
    let home = std::env::temp_dir().join(format!("ajproxy-{}-{number}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    let log: PathBuf = home.join("output.txt");
    let file = std::fs::File::create(&log).unwrap();
    let mut child = process(name, &home, 20_000 + number * 40)
        .stdout(file.try_clone().unwrap())
        .stderr(file)
        .spawn()
        .unwrap();
    let started = Instant::now();
    let status = loop {
        match child.try_wait().unwrap() {
            Some(status) => break Some(status),
            None if started.elapsed() > time_limit() => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    let output = std::fs::read_to_string(&log).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&home);
    match status {
        Some(status) if status.success() && output.contains("1 passed") => Ok(()),
        Some(_) => Err(output),
        None => Err(format!(
            "took longer than {} s\n{output}",
            time_limit().as_secs()
        )),
    }
}

#[test]
fn every_scenario() {
    let names = names();
    assert!(!names.is_empty(), "no scenario has this name");
    let next = AtomicUsize::new(0);
    let results = Mutex::new(vec![]);
    let workers = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(2, 10);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let number = next.fetch_add(1, Ordering::Relaxed);
                let Some(name) = names.get(number) else {
                    return;
                };
                let started = Instant::now();
                let result = run(name, number);
                results
                    .lock()
                    .unwrap()
                    .push((number, result, started.elapsed()));
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|(number, ..)| *number);
    let here = HERE.trim_start_matches("ajproxy::");
    let mut report = String::new();
    let mut failures = String::new();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/scenarios");
    std::fs::create_dir_all(&folder).unwrap();
    for (number, result, time) in &results {
        let name = names[*number].trim_start_matches(here);
        let word = if result.is_ok() { "ok" } else { "FAILED" };
        report += &format!("{word} {name} {}\n", time.as_millis());
        let own = folder.join(format!("{}.txt", name.replace("::", "-")));
        match result {
            Ok(()) => drop(std::fs::remove_file(own)),
            Err(output) => {
                std::fs::write(own, output).unwrap();
                failures += &format!("\n──── {name}\n{output}\n");
            }
        }
    }
    std::fs::write(folder.join("report.txt"), &report).unwrap();
    assert!(failures.is_empty(), "{failures}");
}
