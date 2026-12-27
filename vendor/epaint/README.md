# epaint 0.27.2, changed for AJProxy

This is [epaint](https://crates.io/crates/epaint) 0.27.2 with these changes, each marked with `AJProxy` in the source:

- Font sizes are not rounded to whole pixels, so 12.5 differs from 13.
- Letters are drawn with quarter pixel steps, so the gaps between them are even.
- A line height moves the text to the middle of the line, as CSS does.
- `set_coverage_gamma` sets how strongly the edges of letters are drawn.

The original text follows.

# epaint - egui paint library

[![Latest version](https://img.shields.io/crates/v/epaint.svg)](https://crates.io/crates/epaint)
[![Documentation](https://docs.rs/epaint/badge.svg)](https://docs.rs/epaint)
[![unsafe forbidden](https://img.shields.io/badge/unsafe-forbidden-success.svg)](https://github.com/rust-secure-code/safety-dance/)
![MIT](https://img.shields.io/badge/license-MIT-blue.svg)
![Apache](https://img.shields.io/badge/license-Apache-blue.svg)

A bare-bones 2D graphics library for turning simple 2D shapes and text into textured triangles.

Made for [`egui`](https://github.com/emilk/egui/).
