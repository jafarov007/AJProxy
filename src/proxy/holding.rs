//! Messages that are held until the user forwards or drops them.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;
use std::time::Instant;

use super::{history, hosts};
use crate::models::WsDirection;
use crate::net::Draft;
use crate::proxy::websocket::protocol::WsRawFrame;
use crate::wake::wake_ui;

/// The threads of the proxy ask here, and wait. The window answers.
pub struct Queue<Item, Decision> {
    waiting: Mutex<Vec<(Item, Sender<Decision>)>>,
}

pub static REQUESTS: Queue<HeldMessage, HttpDecision> = Queue::new();
pub static FRAMES: Queue<HeldFrame, FrameDecision> = Queue::new();

/// A request, or the response to one.
#[derive(Clone)]
pub struct HeldMessage {
    pub id: u32,
    pub method: String,
    pub host: String,
    pub path: String,
    pub url: String,
    /// Set when a response is held instead of a request.
    pub response_status: Option<u16>,
    pub draft: Draft,
    pub since: Instant,
}

pub enum HttpDecision {
    /// Carries the message when the user changed it.
    Forward(Option<Draft>),
    Drop,
}

/// A WebSocket message.
#[derive(Clone)]
pub struct HeldFrame {
    pub id: u64,
    pub connection_id: u32,
    pub direction: WsDirection,
    pub frame: WsRawFrame,
    pub since: Instant,
}

pub enum FrameDecision {
    /// Carries opcode and payload when the user changed the message.
    Forward(Option<(u8, Vec<u8>)>),
    Drop,
}

impl<Item: Clone, Decision> Queue<Item, Decision> {
    const fn new() -> Self {
        Self {
            waiting: Mutex::new(Vec::new()),
        }
    }

    /// Waits for the decision about an item. There is none if holding is
    /// turned off meanwhile, or if nobody is left to decide.
    pub fn ask(&self, item: Item, is_on: impl Fn() -> bool) -> Option<Decision> {
        let (sender, decision) = channel();
        {
            let mut waiting = self.waiting.lock().ok()?;
            // The window first turns holding off and then answers everything
            // here, so nothing may be added after that.
            if !is_on() {
                return None;
            }
            waiting.push((item, sender));
        }
        wake_ui();
        decision.recv().ok()
    }

    pub fn list(&self) -> Vec<Item> {
        self.waiting.lock().map_or_else(
            |_| Vec::new(),
            |waiting| waiting.iter().map(|(item, _)| item.clone()).collect(),
        )
    }

    pub fn len(&self) -> usize {
        self.waiting.lock().map_or(0, |waiting| waiting.len())
    }

    pub fn answer(&self, which: impl Fn(&Item) -> bool, mut decide: impl FnMut(&Item) -> Decision) {
        if let Ok(mut waiting) = self.waiting.lock() {
            waiting.retain(|(item, sender)| {
                let is_chosen = which(item);
                if is_chosen {
                    let _ = sender.send(decide(item));
                }
                !is_chosen
            });
        }
    }

    /// Ends the waiting without a decision.
    pub fn release(&self, which: impl Fn(&Item) -> bool) {
        if let Ok(mut waiting) = self.waiting.lock() {
            waiting.retain(|(item, _)| !which(item));
        }
    }

    /// Only shows an item, nobody waits for it.
    #[cfg(test)]
    pub fn pretend(&self, item: Item) {
        self.waiting.lock().unwrap().push((item, channel().0));
    }
}

impl Queue<HeldMessage, HttpDecision> {
    pub fn answer_one(&self, id: u32, decision: HttpDecision) {
        let mut decision = Some(decision);
        let decide = |_: &HeldMessage| decision.take().unwrap_or(HttpDecision::Forward(None));
        self.answer(|item| item.id == id, decide);
    }
}

static HOLDS_HTTP: AtomicBool = AtomicBool::new(false);
static HOLDS_REQUESTS: AtomicBool = AtomicBool::new(true);
static HOLDS_RESPONSES: AtomicBool = AtomicBool::new(false);
static HOLDS_FRAMES: AtomicBool = AtomicBool::new(false);
/// Without any, the messages of all hosts are held.
static FRAME_HOSTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// A request and its response are held separately, so each gets its own id.
pub fn next_id() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub fn hold_http(is_on: bool) {
    HOLDS_HTTP.store(is_on, Ordering::SeqCst);
}

/// Chooses what is held while holding is on.
pub fn choose_http(requests: bool, responses: bool) {
    HOLDS_REQUESTS.store(requests, Ordering::SeqCst);
    HOLDS_RESPONSES.store(responses, Ordering::SeqCst);
}

pub fn holds_http() -> bool {
    HOLDS_HTTP.load(Ordering::SeqCst)
}

pub fn holds_requests() -> bool {
    holds_http() && HOLDS_REQUESTS.load(Ordering::SeqCst)
}

pub fn holds_responses() -> bool {
    holds_http() && HOLDS_RESPONSES.load(Ordering::SeqCst)
}

pub fn hold_frames(is_on: bool) {
    HOLDS_FRAMES.store(is_on, Ordering::SeqCst);
}

pub fn holds_frames() -> bool {
    HOLDS_FRAMES.load(Ordering::SeqCst)
}

pub fn holds_frames_of(connection_id: u32) -> bool {
    let chosen = frame_hosts();
    holds_frames()
        && (chosen.is_empty()
            || history::host_of(connection_id)
                .is_none_or(|host| chosen.iter().any(|h| hosts::matches(h, &host))))
}

pub fn frame_hosts() -> Vec<String> {
    FRAME_HOSTS
        .lock()
        .map(|hosts| hosts.clone())
        .unwrap_or_default()
}

pub fn choose_frame_hosts(chosen: Vec<String>) {
    if let Ok(mut hosts) = FRAME_HOSTS.lock() {
        *hosts = chosen;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn nobody_waits_after_holding_was_turned_off() {
        let queue: Arc<Queue<u32, u32>> = Arc::new(Queue::new());
        for round in 0..200 {
            let is_on = Arc::new(AtomicBool::new(true));
            let askers: Vec<_> = (0..4)
                .map(|item| {
                    let (queue, is_on) = (queue.clone(), is_on.clone());
                    std::thread::spawn(move || queue.ask(item, || is_on.load(Ordering::SeqCst)))
                })
                .collect();
            if round % 2 == 0 {
                std::thread::yield_now();
            }
            is_on.store(false, Ordering::SeqCst);
            queue.answer(|_| true, |item| item * 10);
            for (item, asker) in askers.into_iter().enumerate() {
                let decision = asker.join().unwrap();
                assert!(decision.is_none_or(|d| d == item as u32 * 10));
            }
            assert_eq!(queue.len(), 0);
        }
    }

    #[test]
    fn only_the_chosen_ones_are_answered() {
        let queue: Queue<u32, u32> = Queue::new();
        std::thread::scope(|scope| {
            let askers = [1, 2, 3].map(|item| {
                scope.spawn({
                    let queue = &queue;
                    move || queue.ask(item, || true)
                })
            });
            while queue.len() < 3 {
                std::thread::yield_now();
            }
            queue.answer(|item| *item == 2, |_| 20);
            queue.release(|item| *item == 3);
            assert_eq!(queue.list(), [1]);
            queue.answer(|_| true, |_| 10);
            let answers = askers.map(|asker| asker.join().unwrap());
            assert_eq!(answers, [Some(10), Some(20), None]);
        });
    }
}
