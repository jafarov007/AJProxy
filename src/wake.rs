//! Tells the window about news, so that it does not have to ask all the time.

use std::sync::OnceLock;

static WAKER: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Set once by the window.
pub fn set_waker(waker: impl Fn() + Send + Sync + 'static) {
    let _ = WAKER.set(Box::new(waker));
}

pub fn wake_ui() {
    if let Some(waker) = WAKER.get() {
        waker();
    }
}
