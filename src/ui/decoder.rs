use egui::Ui;

use super::widgets::*;
use crate::codec;
use crate::models::*;
use crate::theme::*;

pub fn render(ui: &mut Ui, state: &mut DecoderState) {
    let is_hash = matches!(
        state.encoding,
        EncodingType::MD5 | EncodingType::SHA1 | EncodingType::SHA256 | EncodingType::SHA512
    );
    ui.horizontal(|ui| {
        let changed = segmented(
            ui,
            &mut state.encoding,
            &[
                (EncodingType::Base64, "Base64"),
                (EncodingType::URL, "URL"),
                (EncodingType::HTML, "HTML"),
                (EncodingType::Hex, "Hex"),
                (EncodingType::JWT, "JWT"),
                (EncodingType::MD5, "MD5"),
                (EncodingType::SHA1, "SHA-1"),
                (EncodingType::SHA256, "SHA-256"),
                (EncodingType::SHA512, "SHA-512"),
            ],
        );
        if changed {
            state.error_msg.clear();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let decode = ui
                .add_enabled(!is_hash, primary("Decode"))
                .on_disabled_hover_text("A hash cannot be reversed");
            if decode.clicked() {
                let result = codec::decode(&state.encoding, &state.input);
                apply(state, result);
            }
            let label = if is_hash { "Hash" } else { "Encode" };
            let button = if is_hash {
                primary(label)
            } else {
                secondary(label)
            };
            if ui.add(button).clicked() {
                let result = codec::encode(&state.encoding, &state.input);
                apply(state, result);
            }
        });
    });
    if !state.error_msg.is_empty() {
        notice(ui, icon::WARNING, &state.error_msg, ACCENT_RED);
    }
    ui.add_space(2.0);

    let mut use_output = false;
    let mut clear = false;
    split(
        ui,
        "decoder_split",
        |ui| {
            pane_with(
                ui,
                "Input",
                &mut state.input,
                |ui, input| {
                    clear = icon_button(ui, icon::ERASER, "Clear input and output").clicked();
                    ui.label(muted(format!("{} characters", input.chars().count())));
                },
                |ui, input| {
                    plain_edit(ui, "decoder_input", input);
                },
            );
        },
        |ui| {
            pane(
                ui,
                "Output",
                |ui| {
                    if icon_button(ui, icon::COPY, "Copy output").clicked() {
                        copy(ui, state.output.clone(), "Output");
                    }
                    use_output =
                        icon_button(ui, icon::ARROWS_LEFT_RIGHT, "Swap input and output").clicked();
                    ui.label(muted(format!(
                        "{} characters",
                        state.output.chars().count()
                    )));
                },
                |ui| {
                    plain_edit(ui, "decoder_output", &mut state.output.as_str());
                },
            );
        },
    );
    if use_output {
        std::mem::swap(&mut state.input, &mut state.output);
        state.error_msg.clear();
    }
    if clear {
        state.input.clear();
        state.output.clear();
        state.error_msg.clear();
    }
}

fn apply(state: &mut DecoderState, result: Result<String, String>) {
    match result {
        Ok(output) => {
            state.output = output;
            state.error_msg.clear();
        }
        Err(error) => state.error_msg = error,
    }
}
