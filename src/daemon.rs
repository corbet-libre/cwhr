//! The event loop around the rules: facts in (the desk socket, `stream on|off`, the human's pin), one dumb action out
//! (`kiosk on|off`). It wakes on a message, and otherwise only at a bounded one-shot retry deadline after clck could not be
//! reached; there is no interval.
//!
//! Re-asserting: the desired kiosk state is also re-sent on every desk SNAPSHOT (a reconnect of the sensor is an event), so a
//! kiosk daemon that restarted in between (and came back "off") is told again without any polling.

use crate::desk::{device_state, Event, State};
use crate::rules::{kiosk_wanted, presence, Inputs, Presence};
use serde::Serialize;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

pub const CATEGORY: &str = "displays";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Report {
    pub presence: &'static str,
    pub reason: &'static str,
    pub kiosk: bool,
    /// The last desired kiosk state clck confirmed (`None`: not yet).
    pub delivered: Option<bool>,
    pub stream: bool,
    pub display: Option<&'static str>,
    pub pin: Option<&'static str>,
}

pub enum Msg {
    Desk(Event),
    Stream(bool),
    Pin(Option<Presence>),
    State(Sender<Report>),
    Shutdown,
}

/// Where the action goes (clck's control socket in the daemon, a recorder in tests).
pub trait KioskSink {
    /// `true`: delivered.
    fn set(&mut self, on: bool) -> bool;
}

pub struct Retry {
    pub initial: Duration,
    pub max_tries: u32,
}

impl Default for Retry {
    fn default() -> Retry {
        Retry {
            initial: Duration::from_secs(2),
            max_tries: 5,
        }
    }
}

fn state_str(s: State) -> &'static str {
    match s {
        State::Here => "here",
        State::Elsewhere => "elsewhere",
        State::Unknown => "unknown",
    }
}

pub fn run(
    rx: Receiver<Msg>,
    sink: &mut dyn KioskSink,
    device: &str,
    retry: &Retry,
    log: &dyn Fn(&str),
) {
    let mut inputs = Inputs {
        display: None,
        stream: false,
        pin: None,
    };
    let mut delivered: Option<bool> = None;
    let mut last_presence: Option<Presence> = None;
    let mut tries = 0u32;
    let mut retry_at: Option<Instant> = None;

    // Present until shown otherwise: the first action is `kiosk off` (idempotent), so a stale "on" of a kiosk daemon that
    // outlived a previous cwhr is cleared at start.
    let mut force = true;
    let mut first = true;
    loop {
        let msg = if std::mem::take(&mut first) {
            None // the start evaluation, before any event
        } else {
            match retry_at {
                Some(at) => match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                    Ok(m) => Some(m),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                },
                None => match rx.recv() {
                    Ok(m) => Some(m),
                    Err(_) => return,
                },
            }
        };
        match msg {
            Some(Msg::Shutdown) => return,
            Some(Msg::Desk(Event::Snapshot(entries))) => {
                inputs.display = device_state(&entries, CATEGORY, device).or(Some(State::Unknown));
                force = true; // a (re)connect re-asserts the desired state
            }
            Some(Msg::Desk(Event::Verdict(e))) => {
                if e.category == CATEGORY && e.device == device {
                    inputs.display = Some(e.state);
                }
            }
            Some(Msg::Desk(Event::Lost)) => inputs.display = None,
            Some(Msg::Stream(on)) => inputs.stream = on,
            Some(Msg::Pin(p)) => inputs.pin = p,
            Some(Msg::State(reply)) => {
                let (p, why) = presence(&inputs);
                let _ = reply.send(Report {
                    presence: p.as_str(),
                    reason: why,
                    kiosk: kiosk_wanted(p),
                    delivered,
                    stream: inputs.stream,
                    display: inputs.display.map(state_str),
                    pin: inputs.pin.map(Presence::as_str),
                });
                continue;
            }
            None => {} // the retry deadline
        }
        let (p, why) = presence(&inputs);
        if last_presence != Some(p) {
            log(&format!("presence: {} ({why})", p.as_str()));
            last_presence = Some(p);
            tries = 0;
        }
        let want = kiosk_wanted(p);
        let due = retry_at.is_some_and(|t| Instant::now() >= t);
        if delivered != Some(want) || force || due {
            force = false;
            if sink.set(want) {
                delivered = Some(want);
                tries = 0;
                retry_at = None;
            } else {
                tries += 1;
                if tries <= retry.max_tries {
                    retry_at = Some(Instant::now() + retry.initial * 2u32.pow(tries - 1));
                } else {
                    // Give up until the next event: clck is not there (not started yet, restarting); its absence shows
                    // nothing, which is the safe state.
                    retry_at = None;
                    tries = 0;
                    log("kiosk: clck did not answer; waiting for the next event");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desk::Entry;
    use std::sync::mpsc::channel;
    use std::sync::{Arc, Mutex};
    use std::thread;

    struct Rec {
        calls: Arc<Mutex<Vec<bool>>>,
        /// the next N calls fail
        fail: Arc<Mutex<u32>>,
    }
    impl KioskSink for Rec {
        fn set(&mut self, on: bool) -> bool {
            self.calls.lock().unwrap().push(on);
            let mut f = self.fail.lock().unwrap();
            if *f > 0 {
                *f -= 1;
                false
            } else {
                true
            }
        }
    }

    fn entry(state: State) -> Entry {
        Entry {
            category: "displays".into(),
            device: "dell".into(),
            state,
            cause: String::new(),
        }
    }

    struct Rig {
        tx: Sender<Msg>,
        calls: Arc<Mutex<Vec<bool>>>,
        fail: Arc<Mutex<u32>>,
        h: Option<thread::JoinHandle<()>>,
    }
    impl Rig {
        fn new(fail: u32) -> Rig {
            let (tx, rx) = channel();
            let calls = Arc::new(Mutex::new(Vec::new()));
            let failc = Arc::new(Mutex::new(fail));
            let mut sink = Rec {
                calls: calls.clone(),
                fail: failc.clone(),
            };
            let h = thread::spawn(move || {
                run(
                    rx,
                    &mut sink,
                    "dell",
                    &Retry {
                        initial: Duration::from_millis(20),
                        max_tries: 3,
                    },
                    &|_| {},
                )
            });
            Rig {
                tx,
                calls,
                fail: failc,
                h: Some(h),
            }
        }
        fn send(&self, m: Msg) {
            self.tx.send(m).unwrap();
        }
        fn state(&self) -> Report {
            let (r, rr) = channel();
            self.tx.send(Msg::State(r)).unwrap();
            rr.recv_timeout(Duration::from_secs(5)).unwrap()
        }
        /// Messages are processed in order, so a state query after them sees their effect.
        fn calls(&self) -> Vec<bool> {
            self.state();
            self.calls.lock().unwrap().clone()
        }
        fn finish(mut self) -> Vec<bool> {
            self.tx.send(Msg::Shutdown).unwrap();
            self.h.take().unwrap().join().unwrap();
            let c = self.calls.lock().unwrap().clone();
            let _ = &self.fail;
            c
        }
    }

    #[test]
    fn away_shows_the_kiosk_and_coming_back_hides_it() {
        let r = Rig::new(0);
        r.send(Msg::Desk(Event::Snapshot(vec![entry(State::Here)])));
        r.send(Msg::Desk(Event::Verdict(entry(State::Elsewhere))));
        assert_eq!(r.state().presence, "away");
        r.send(Msg::Desk(Event::Verdict(entry(State::Here))));
        assert_eq!(r.state().presence, "here");
        // start (off), the snapshot re-asserts off, away -> on, back -> off
        assert_eq!(r.finish(), vec![false, false, true, false]);
    }

    #[test]
    fn a_stream_while_away_hides_the_kiosk_and_its_end_shows_it_again() {
        let r = Rig::new(0);
        r.send(Msg::Desk(Event::Snapshot(vec![entry(State::Elsewhere)])));
        r.send(Msg::Stream(true));
        assert_eq!(r.state().presence, "remote");
        r.send(Msg::Stream(false));
        assert_eq!(r.state().presence, "away");
        assert_eq!(r.finish(), vec![false, true, false, true]);
    }

    #[test]
    fn losing_the_sensor_is_present_and_hides_the_kiosk() {
        let r = Rig::new(0);
        r.send(Msg::Desk(Event::Snapshot(vec![entry(State::Elsewhere)])));
        r.send(Msg::Desk(Event::Lost));
        let s = r.state();
        assert_eq!((s.presence, s.display), ("here", None));
        assert_eq!(r.finish(), vec![false, true, false]);
    }

    #[test]
    fn a_reconnect_reasserts_the_desired_state_without_a_change() {
        let r = Rig::new(0);
        r.send(Msg::Desk(Event::Snapshot(vec![entry(State::Elsewhere)])));
        r.send(Msg::Desk(Event::Lost));
        r.send(Msg::Desk(Event::Snapshot(vec![entry(State::Elsewhere)])));
        assert_eq!(r.state().presence, "away");
        // the second snapshot sends `on` again although the desired state was reached before the loss
        assert_eq!(r.finish(), vec![false, true, false, true]);
    }

    #[test]
    fn the_pin_wins_and_auto_returns_to_the_rules() {
        let r = Rig::new(0);
        r.send(Msg::Desk(Event::Snapshot(vec![entry(State::Here)])));
        r.send(Msg::Pin(Some(Presence::Away)));
        assert_eq!(r.state().pin, Some("away"));
        r.send(Msg::Pin(None));
        assert_eq!(r.state().presence, "here");
        assert_eq!(r.finish(), vec![false, false, true, false]);
    }

    #[test]
    fn a_missing_device_in_the_snapshot_is_unknown_not_away() {
        let r = Rig::new(0);
        r.send(Msg::Desk(Event::Snapshot(vec![])));
        let s = r.state();
        assert_eq!((s.presence, s.display), ("here", Some("unknown")));
        r.finish();
    }

    #[test]
    fn an_unrelated_device_changes_nothing() {
        let r = Rig::new(0);
        r.send(Msg::Desk(Event::Snapshot(vec![entry(State::Here)])));
        let mut other = entry(State::Elsewhere);
        other.device = "other".into();
        r.send(Msg::Desk(Event::Verdict(other)));
        assert_eq!(r.state().presence, "here");
        r.finish();
    }

    #[test]
    fn an_unreachable_clck_is_retried_a_bounded_number_of_times_then_left_for_the_next_event() {
        let r = Rig::new(100); // clck never answers
        r.send(Msg::Desk(Event::Snapshot(vec![entry(State::Elsewhere)])));
        thread::sleep(Duration::from_millis(600)); // 20+40+80 ms of retries, then silence
        let n = r.calls().len();
        thread::sleep(Duration::from_millis(300));
        assert_eq!(
            r.calls().len(),
            n,
            "no more attempts after the bound: nothing wakes it"
        );
        assert_eq!(r.state().delivered, None);
        // clck is back; the next event delivers
        *r.fail.lock().unwrap() = 0;
        r.send(Msg::Stream(false));
        let s = r.state();
        assert_eq!(s.delivered, Some(true));
        assert_eq!(r.calls().last(), Some(&true));
        r.finish();
    }

    #[test]
    fn a_retry_that_succeeds_stops_retrying() {
        let r = Rig::new(2);
        r.send(Msg::Desk(Event::Snapshot(vec![entry(State::Elsewhere)])));
        thread::sleep(Duration::from_millis(400));
        let c = r.calls();
        assert_eq!(r.state().delivered, Some(true));
        thread::sleep(Duration::from_millis(200));
        assert_eq!(r.calls(), c, "delivered: the timer is gone");
        r.finish();
    }
}
