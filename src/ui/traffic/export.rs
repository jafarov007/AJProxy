use std::sync::Arc;

use egui::Ui;

use crate::models::HttpEntry;
use crate::ui::widgets::*;

pub fn menu(ui: &mut Ui, entries: &[Arc<HttpEntry>]) {
    type Render = fn(&[Arc<HttpEntry>]) -> String;
    let formats: [(&str, &str, Render); 3] = [
        ("JSON with full messages", "json", to_json),
        ("CSV table", "csv", to_csv),
        ("Plain text log", "log", to_log),
    ];
    for (label, extension, render) in formats {
        if ui.button(label).clicked() {
            ui.close_menu();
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
    use super::csv_row;

    #[test]
    fn csv_escapes_quotes() {
        assert_eq!(
            csv_row(&["a,b", "say \"hi\""]),
            "\"a,b\",\"say \"\"hi\"\"\"\n"
        );
    }
}
