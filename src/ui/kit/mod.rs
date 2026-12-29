//! Building blocks of the design. Sizes are the ones of the approved images.

mod buttons;
mod code;
mod diagrams;
mod fields;
mod hosts;
mod menus;
mod panes;
mod places;
mod tables;
mod tabs;
mod text;

use egui::{
    pos2, vec2, Align, Align2, Color32, CursorIcon, FontId, Galley, Id, Layout, Mesh, Pos2, Rangef,
    Rect, Response, Rounding, ScrollArea, Sense, Shape, Stroke, TextEdit, Ui, Vec2, Widget,
};
use std::sync::Arc;

pub use buttons::*;
pub use code::*;
pub use diagrams::*;
pub use fields::*;
pub use hosts::*;
pub use menus::*;
pub use panes::*;
pub use places::*;
pub use tables::*;
pub use tabs::*;
pub use text::*;

pub use super::icons::icon;
pub use super::icons::icon_fill;
pub use super::toast::{copy, toast, toast_error};
pub use crate::insight::Counts;
pub use crate::lang::{own, say, t};
pub use crate::theme::{font, mark_color, mix, pal, status_class, status_text, W};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_short_and_grouped() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(1284), "1,284");
        assert_eq!(thousands(1_000_000), "1,000,000");
        assert_eq!(plural(1, "request"), "1 request");
        assert_eq!(short_size(1126), "1.1 KB");
        assert_eq!(format_size(1023), "1023 B");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(3 * 1_048_576), "3.0 MB");
        assert_eq!(short_size(22 * 1024), "22 KB");
        assert_eq!(short_size(10_066_330), "9.6 MB");
        assert_eq!(short_duration(2100), "2.1 s");
    }

    #[test]
    fn the_rest_goes_to_the_flexible_parts() {
        let parts = ranges(Rangef::new(0.0, 100.0), &[20.0, 0.0, 30.0], 5.0);
        assert_eq!(parts[1], Rangef::new(25.0, 65.0));
        assert_eq!(parts[2], Rangef::new(70.0, 100.0));
    }
}
