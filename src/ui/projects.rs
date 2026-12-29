//! Projects, which keep the traffic and the tabs of each job apart.

use egui::{pos2, vec2, Rect, Ui};

use super::kit::*;
use super::settings::{controls, PAD, ROW};
use crate::models::AppSettings;
use crate::storage;

/// Shown for the project without a name.
const FIRST: &str = "Default";

fn title(name: &str) -> String {
    match name {
        "" => FIRST.to_string(),
        name => own(name),
    }
}

fn cache() -> egui::Id {
    egui::Id::new("projects")
}

/// All projects, looked up once in a while.
fn all(ui: &Ui) -> Vec<String> {
    #[cfg(test)]
    if crate::testing::draws_pages() {
        return vec![String::new()];
    }
    let now = ui.input(|i| i.time);
    let known: Option<(f64, Vec<String>)> = ui.data(|d| d.get_temp(cache()));
    if let Some((_, names)) = known.filter(|(at, _)| now - at < 2.0) {
        return names;
    }
    let mut names = vec![String::new()];
    names.extend(storage::projects());
    ui.data_mut(|d| d.insert_temp(cache(), (now, names.clone())));
    names
}

fn look_again(ui: &Ui) {
    ui.data_mut(|d| d.remove::<(f64, Vec<String>)>(cache()));
}

/// Names the open project in the top bar, once there are several. Returns
/// the one to open.
pub fn chip(ui: &mut Ui, settings: &AppSettings) -> Option<String> {
    let names = all(ui);
    if names.len() < 2 || !settings.keep_traffic {
        return None;
    }
    let mut open = None;
    let current: String = match title(&settings.project) {
        name if name.chars().count() > 24 => name.chars().take(23).chain(['\u{2026}']).collect(),
        name => name.to_string(),
    };
    let button = btn(current).icon(icon::FOLDER_OPEN).caret();
    menu(ui, "project", button.fill(pal().top_button), |ui| {
        for name in names {
            if item(ui, &title(&name), name == settings.project) {
                open = Some(name);
            }
        }
    });
    open
}

/// All projects with their size, and a field for a new one.
pub fn list(
    ui: &mut Ui,
    space: Rect,
    mut y: f32,
    settings: &AppSettings,
    open: &mut Option<String>,
) -> f32 {
    let names = all(ui);
    for name in names.iter().filter(|_| names.len() > 1) {
        let is_open = *name == settings.project;
        let place = Rect::from_min_size(
            pos2(space.left() + PAD, y),
            vec2(space.width() - 2.0 * PAD, 27.0),
        );
        flow(ui, place, 9.0, |ui| {
            let choice = radio(ui, is_open, &title(name));
            if choice.hint("Open this project").clicked() {
                *open = Some(name.clone());
            }
        });
        flow_right(ui, place, 9.0, |ui| {
            if is_open || name.is_empty() {
                ui.add_space(39.0);
            } else {
                delete_button(ui, name);
            }
            muted(ui, saved_size(ui, name));
        });
        y += 27.0;
    }
    let id = ui.id().with("new_project");
    let mut name: String = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    controls(
        ui,
        space,
        y,
        |_| {},
        |ui, _| {
            let input = field(240.0).icon(icon::FOLDER_OPEN).hint("New project");
            let entered = input.show(ui, &mut name).lost_focus()
                && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let hint = "Keeps its traffic, tabs and marks apart from the others";
            if ui.add(btn("Create")).hint(hint).clicked() || entered {
                let new = name.trim().to_string();
                let is_known = names
                    .iter()
                    .any(|known| title(known).to_lowercase() == new.to_lowercase());
                match storage::project_name_problem(&new) {
                    Some(problem) => toast_error(ui.ctx(), problem),
                    None if is_known => toast_error(ui.ctx(), "There is such a project already"),
                    None => {
                        *open = Some(new);
                        name.clear();
                        look_again(ui);
                    }
                }
            }
        },
    );
    ui.data_mut(|d| d.insert_temp(id, name));
    y + ROW + 13.0
}

fn delete_button(ui: &mut Ui, name: &str) {
    menu(ui, ("delete", name), icon_btn(icon::TRASH).ghost(), |ui| {
        muted(ui, "This deletes all its traffic and tabs.");
        ui.add_space(4.0);
        if ui.add(btn("Delete project").danger()).clicked() {
            match storage::delete_project(name) {
                Ok(()) => toast(ui.ctx(), say("{} deleted", &[&name])),
                Err(error) => {
                    toast_error(ui.ctx(), format!("{name} could not be deleted: {error}"))
                }
            }
            look_again(ui);
            close_popup(ui);
        }
    });
}

/// Size of the files of a project, looked up every few seconds.
pub fn saved_size(ui: &Ui, project: &str) -> String {
    #[cfg(test)]
    if crate::testing::draws_pages() {
        return "24 MB".into();
    }
    let id = egui::Id::new(("saved_size", project));
    let now = ui.input(|i| i.time);
    let known: Option<(f64, u64)> = ui.data(|d| d.get_temp(id));
    let size = match known.filter(|(at, _)| now - at < 5.0) {
        Some((_, size)) => size,
        None => {
            let files = std::fs::read_dir(storage::project_dir(project));
            let size = files
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|file| file.metadata().ok())
                .filter(|data| data.is_file())
                .map(|data| data.len())
                .sum();
            ui.data_mut(|d| d.insert_temp(id, (now, size)));
            size
        }
    };
    match size >> 20 {
        0 => short_size(size as usize),
        megabytes => format!("{} MB", thousands(megabytes as usize)),
    }
}
