//! HTTP client used by every tool. It sends requests exactly as written and
//! keeps the order, case and duplicates of headers.

pub mod body;
pub mod client;
pub mod connection;
pub mod convert;
pub mod duplex;
pub mod hosts;
pub mod http2;
pub mod http3;
pub mod identity;
pub mod message;
pub mod together;
pub mod upload;
pub mod upstream;

pub use client::Client;
pub use message::{Draft, Response};
