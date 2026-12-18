//! The freeze watchdog: notices when the interface thread stops answering and writes it to the log, with how long it lasted and what
//! the user had just done. Nothing waits on the interface thread by design (AGENTS.md); this is how a place that still does is found.
//! The owner asked for an explorer that never freezes (2026-12-18), and the log then had no trace of any freeze at all: a freeze that
//! is not written down cannot be found.
//!
//! How: the interface thread moves a heartbeat forward every 50 ms (a timer on its own executor, so it only runs when the thread is
//! free); a plain thread looks at it every 50 ms. A heartbeat older than [`STALL`] is a freeze; when the heartbeat moves again the
//! freeze is over and one line goes to the log: "the interface did not answer for 840 ms, after: opened D:\Photos".

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Shorter than this is not noticed by people (a frame or a few).
const STALL: u64 = 250;
/// Longer than this is the PC sleeping or a debugger stopping the process, not a freeze.
const ASLEEP: u64 = 120_000;

static BEAT: AtomicU64 = AtomicU64::new(0);
static LAST: Mutex<Option<(Instant, String)>> = Mutex::new(None);

fn since_start() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// What the user just did, kept for the next freeze's line (a folder opened, a menu shown). Cheap: called on the interface thread.
pub fn note(what: impl Into<String>) {
    if let Ok(mut l) = LAST.lock() {
        *l = Some((Instant::now(), what.into()));
    }
}

fn last_action() -> String {
    match LAST.lock().ok().and_then(|l| l.clone()) {
        Some((at, what)) => format!("{what} ({} ms before)", at.elapsed().as_millis()),
        None => "nothing noted".into(),
    }
}

pub fn start(cx: &mut gpui_kit::App) {
    BEAT.store(since_start(), Ordering::Relaxed);
    cx.spawn(async move |cx| loop {
        BEAT.store(since_start(), Ordering::Relaxed);
        cx.background_executor().timer(Duration::from_millis(50)).await;
    })
    .detach();
    let _ = std::thread::Builder::new().name("stall-watch".into()).spawn(|| {
        // (the longest gap of the freeze under way, and what came before it, taken when it started)
        let mut stalled: Option<(u64, String)> = None;
        loop {
            std::thread::sleep(Duration::from_millis(50));
            let gap = since_start().saturating_sub(BEAT.load(Ordering::Relaxed));
            match &mut stalled {
                None if gap >= STALL => stalled = Some((gap, last_action())),
                Some((longest, _)) if gap >= STALL => *longest = (*longest).max(gap),
                Some((longest, after)) => {
                    if *longest < ASLEEP {
                        log::warn!("freeze: the interface did not answer for {longest} ms, after: {after}");
                    }
                    stalled = None;
                }
                None => {}
            }
        }
    });
}
