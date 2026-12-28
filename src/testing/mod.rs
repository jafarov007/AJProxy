//! Tests that use AJProxy the way people do.
//!
//! `scenarios` click through the pages of the real program in a window that
//! only exists in memory, while real clients send traffic through its proxy.
//! `pages` draws every page and compares it with an earlier picture.

mod client;
#[cfg(target_os = "linux")]
mod desktop_bus;
pub mod holes;
mod maze;
pub mod members;
mod orders_graphql;
pub mod orders_grpc;
mod other_proxy;
mod pages;
mod sample;
mod scenarios;
mod site;
mod window;

use std::sync::atomic::{AtomicBool, Ordering};

pub use client::*;
pub use other_proxy::OtherProxy;
pub use site::{read_rest, Site, PAGE};
pub use window::Window;

static DRAWS_PAGES: AtomicBool = AtomicBool::new(false);

/// Whether pictures are being drawn, which have to look the same every time.
pub fn draws_pages() -> bool {
    DRAWS_PAGES.load(Ordering::Relaxed)
}
