use std::sync::Arc;

use egui::Ui;

use crate::models::HttpEntry;
use crate::ui::kit::*;

pub fn menu(ui: &mut Ui, entries: &[Arc<HttpEntry>]) {
    type Render = fn(&[Arc<HttpEntry>]) -> String;
    let formats: [(&str, &str, Render); 3] = [
        ("JSON with full messages", "json", to_json),
        ("CSV table", "csv", to_csv),
        ("Plain text log", "log", to_log),
    ];
    for (label, extension, render) in formats {
        if item(ui, label, false) {
            save(ui.ctx(), "ajproxy_history", extension, || render(entries));
        }
    }
}

/// Asks where to save and reports the outcome as a toast.
pub fn save(ctx: &egui::Context, name: &str, extension: &str, content: impl FnOnce() -> String) {
    let Some(path) = rfd::FileDialog::new()
        .set_file_name(format!("{name}.{extension}"))
        .add_filter(extension.to_uppercase(), &[extension])
        .save_file()
    else {
        return;
    };
    match std::fs::write(&path, content()) {
        Ok(()) => toast(ctx, format!("Saved to {}", path.display())),
        Err(e) => toast_error(ctx, format!("Could not save {}: {e}", path.display())),
    }
}

/// Adds traffic that was exported as JSON to the history.
pub fn open(ctx: &egui::Context) {
    let dialog = rfd::FileDialog::new()
        .set_title("Open exported traffic")
        .add_filter("JSON", &["json"]);
    let Some(path) = dialog.pick_file() else {
        return;
    };
    let entries = std::fs::read(&path)
        .map_err(|error| error.to_string())
        .and_then(|text| from_json(&text));
    match entries {
        Ok(entries) => {
            let count = entries.len();
            crate::proxy::store::import_entries(entries);
            toast(ctx, format!("{} opened", plural(count, "request")));
        }
        Err(error) => toast_error(ctx, format!("Could not open {}: {error}", path.display())),
    }
}

fn from_json(text: &[u8]) -> Result<Vec<HttpEntry>, String> {
    serde_json::from_slice(text).map_err(|error| format!("this is not exported traffic ({error})"))
}

fn to_json(entries: &[Arc<HttpEntry>]) -> String {
    serde_json::to_string_pretty(entries).unwrap_or_default()
}

pub fn csv_row(cells: &[&str]) -> String {
    let quoted: Vec<String> = cells
        .iter()
        .map(|c| format!("\"{}\"", c.replace('"', "\"\"")))
        .collect();
    quoted.join(",") + "\n"
}

fn to_csv(entries: &[Arc<HttpEntry>]) -> String {
    let mut out = String::from("ID,Timestamp,Method,Host,Path,Status,Length,DurationMs,URL\n");
    for e in entries {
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
        ]);
    }
    out
}

fn to_log(entries: &[Arc<HttpEntry>]) -> String {
    let line = "=".repeat(72);
    entries
        .iter()
        .map(|e| {
            format!(
                "{line}\n#{} {} {} -> {}\n\n--- REQUEST ---\n{}\n\n--- RESPONSE ---\n{}\n\n",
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
        let read = from_json(to_json(&[Arc::new(entry)]).as_bytes()).unwrap();
        assert_eq!(read[0].request_body, b"a=1");
        assert_eq!(read[0].response_body, [0xff, 0x00, 0x10]);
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
