use std::sync::Arc;

use egui::Ui;

use crate::models::{HttpEntry, Mark, MarkColor, Marks};
use crate::ui::dialog;
use crate::ui::kit::*;

pub fn menu(ui: &mut Ui, entries: &[Arc<HttpEntry>], marks: &Marks) {
    type Render = fn(&[Arc<HttpEntry>], &Marks) -> String;
    let formats: [(&str, &str, Render); 4] = [
        ("JSON with full messages", "json", to_json),
        ("HAR for browsers and other tools", "har", to_har),
        ("CSV table", "csv", to_csv),
        ("Plain text log", "log", to_log),
    ];
    for (label, extension, render) in formats {
        if item(ui, label, false) {
            save(ui.ctx(), "ajproxy_history", extension, || {
                render(entries, marks)
            });
        }
    }
}

/// Asks where to save and reports the outcome as a toast.
pub fn save(ctx: &egui::Context, name: &str, extension: &str, content: impl FnOnce() -> String) {
    let kind = extension.to_uppercase();
    let Some(path) = dialog::save(&format!("{name}.{extension}"), (&kind, &[extension])) else {
        return;
    };
    match std::fs::write(&path, content()) {
        Ok(()) => toast(ctx, say("Saved to {}", &[&path.display()])),
        Err(e) => toast_error(ctx, format!("Could not save {}: {e}", path.display())),
    }
}

/// Adds traffic that was exported as JSON or HAR to the history.
pub fn open(ctx: &egui::Context, marks: &mut Marks) {
    let Some(path) = dialog::open("Open exported traffic", ("JSON or HAR", &["json", "har"]))
    else {
        return;
    };
    let entries = std::fs::read(&path)
        .map_err(|error| error.to_string())
        .and_then(|text| from_file(&text));
    match entries {
        Ok(entries) => {
            let count = entries.len();
            let (entries, found): (Vec<_>, Vec<_>) = entries.into_iter().unzip();
            let added = crate::proxy::history::import_entries(entries);
            for (entry, mark) in added.iter().zip(found) {
                marks.set(entry, mark);
            }
            toast(ctx, say("{} opened", &[&plural(count, "request")]));
        }
        Err(error) => toast_error(ctx, format!("Could not open {}: {error}", path.display())),
    }
}

fn from_file(text: &[u8]) -> Result<Vec<(HttpEntry, Mark)>, String> {
    // Our own files are lists, HAR files are objects.
    let start = text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(text);
    match start.trim_ascii_start().first() {
        Some(b'{') => crate::har::read(text),
        _ => from_json(text),
    }
}

fn to_har(entries: &[Arc<HttpEntry>], marks: &Marks) -> String {
    let with_mark = |entry: &'_ Arc<HttpEntry>| mark_of(marks, entry);
    crate::har::write(entries.iter().map(|e| (e.as_ref(), with_mark(e))))
}

/// An entry in a file, together with its mark if it has one.
#[derive(serde::Serialize, serde::Deserialize)]
struct Exported<Entry> {
    #[serde(flatten)]
    entry: Entry,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    color: Option<MarkColor>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    note: String,
}

fn from_json(text: &[u8]) -> Result<Vec<(HttpEntry, Mark)>, String> {
    let entries: Vec<Exported<HttpEntry>> = serde_json::from_slice(text)
        .map_err(|error| format!("this is not exported traffic ({error})"))?;
    let split = |e: Exported<HttpEntry>| {
        let (color, note) = (e.color, e.note);
        (e.entry, Mark { color, note })
    };
    Ok(entries.into_iter().map(split).collect())
}

fn to_json(entries: &[Arc<HttpEntry>], marks: &Marks) -> String {
    let exported = |entry: &Arc<HttpEntry>| {
        let Mark { color, note } = mark_of(marks, entry);
        Exported {
            entry: entry.clone(),
            color,
            note,
        }
    };
    let entries: Vec<_> = entries.iter().map(exported).collect();
    serde_json::to_string_pretty(&entries).unwrap_or_default()
}

fn mark_of(marks: &Marks, entry: &HttpEntry) -> Mark {
    marks.get(entry.id).cloned().unwrap_or_default()
}

pub fn csv_row(cells: &[&str]) -> String {
    let quoted: Vec<String> = cells
        .iter()
        .map(|c| format!("\"{}\"", c.replace('"', "\"\"")))
        .collect();
    quoted.join(",") + "\n"
}

fn to_csv(entries: &[Arc<HttpEntry>], marks: &Marks) -> String {
    let mut out =
        String::from("ID,Timestamp,Method,Host,Path,Status,Length,DurationMs,URL,Color,Note\n");
    for e in entries {
        let mark = mark_of(marks, e);
        out += &csv_row(&[
            &e.id.to_string(),
            &e.timestamp,
            &e.method,
            &e.host,
            &e.path,
            &e.status_code.to_string(),
            &e.length.to_string(),
            &e.duration_ms.to_string(),
            &e.url,
            mark.color.map_or("", MarkColor::name),
            &mark.note,
        ]);
    }
    out
}

fn to_log(entries: &[Arc<HttpEntry>], marks: &Marks) -> String {
    let line = "=".repeat(72);
    entries
        .iter()
        .map(|e| {
            let note = match mark_of(marks, e).note {
                note if note.is_empty() => note,
                note => format!("Note: {note}\n"),
            };
            format!(
                "{line}\n#{} {} {} -> {}\n{note}\n--- REQUEST ---\n{}\n\n--- RESPONSE ---\n{}\n\n",
                e.id,
                e.method,
                e.url,
                e.status_label(),
                e.raw_request(),
                if e.status_code == 0 {
                    e.error.clone()
                } else {
                    e.raw_response()
                }
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exported_traffic_can_be_read_again() {
        let entry = HttpEntry {
            id: 7,
            url: "https://a.test/".into(),
            request_body: b"a=1".to_vec(),
            response_body: vec![0xff, 0x00, 0x10],
            ..Default::default()
        };
        let mark = Mark {
            color: Some(MarkColor::Blue),
            note: "say \"hi\"".into(),
        };
        let mut marks = Marks::default();
        marks.set(&entry, mark.clone());
        let entries = [Arc::new(entry)];
        for marks in [&marks, &Marks::default()] {
            let read = from_json(to_json(&entries, marks).as_bytes()).unwrap();
            assert_eq!(read[0].0.request_body, b"a=1");
            assert_eq!(read[0].0.response_body, [0xff, 0x00, 0x10]);
            assert_eq!(read[0].1, mark_of(marks, &entries[0]));
        }
        assert!(to_csv(&entries, &marks).ends_with("\"Blue\",\"say \"\"hi\"\"\"\n"));
        assert!(to_log(&entries, &marks).contains("\nNote: say \"hi\"\n"));
        assert!(from_json(b"[1, 2]").is_err());
    }

    #[test]
    fn csv_escapes_quotes() {
        assert_eq!(
            csv_row(&["a,b", "say \"hi\""]),
            "\"a,b\",\"say \"\"hi\"\"\"\n"
        );
    }
}
