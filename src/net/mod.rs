//! HTTP client used by every tool. It sends requests exactly as written and
//! keeps the order, case and duplicates of headers.

pub mod body;
pub mod client;
pub mod connection;
pub mod duplex;
pub mod message;

pub use client::Client;
pub use message::{Draft, Response};
