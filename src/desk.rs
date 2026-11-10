//! The reader side of ckvm's desk socket (ckvm 0.1.5+, `ckvm::desk`): JSON lines, server to client only, a snapshot on
//! connect and a delta per change. The wire types are restated here (about forty lines) instead of depending on the whole
//! ckvm crate for them; `the_wire_format_is_ckvms` pins the strings, and the shared message crate waits for its name.
//!
//! A connection that drops is "the sensor is gone": the follower reports ONE [`Event::Lost`] per loss and retries with a
//! bounded backoff; the next snapshot is the reconnect's event.

use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Here,
    Elsewhere,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub category: String,
    pub device: String,
    pub state: State,
    pub cause: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum Msg {
    Snapshot { verdicts: Vec<Entry> },
    Verdict(Entry),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Snapshot(Vec<Entry>),
    Verdict(Entry),
    Lost,
}

pub struct Backoff {
    pub initial: Duration,
    pub max: Duration,
    pub healthy_after: Duration,
}

impl Default for Backoff {
    fn default() -> Backoff {
        Backoff {
            initial: Duration::from_secs(1),
            max: Duration::from_secs(30),
            healthy_after: Duration::from_secs(30),
        }
    }
}

fn read_from(stream: UnixStream, f: &mut dyn FnMut(Event) -> bool) {
    for l in BufReader::new(stream).lines() {
        let Ok(l) = l else { return };
        let ev = match serde_json::from_str::<Msg>(&l) {
            Ok(Msg::Snapshot { verdicts }) => Event::Snapshot(verdicts),
            Ok(Msg::Verdict(e)) => Event::Verdict(e),
            // A line this reader does not understand is skipped: a newer server must not take an older reader down.
            Err(_) => continue,
        };
        if !f(ev) {
            return;
        }
    }
}

/// Follow `path` for ever; returns only when `f` returns false.
pub fn follow(path: &Path, backoff: &Backoff, mut f: impl FnMut(Event) -> bool) {
    let mut delay = backoff.initial;
    let mut lost_reported = false;
    loop {
        let began = Instant::now();
        let mut stop = false;
        if let Ok(stream) = UnixStream::connect(path) {
            read_from(stream, &mut |ev| {
                lost_reported = false;
                let go = f(ev);
                stop = !go;
                go
            });
        }
        if stop {
            return;
        }
        if !lost_reported {
            lost_reported = true;
            if !f(Event::Lost) {
                return;
            }
        }
        if began.elapsed() >= backoff.healthy_after {
            delay = backoff.initial;
        }
        std::thread::sleep(delay);
        delay = (delay * 2).min(backoff.max);
    }
}

/// The state of one device in a list of entries.
pub fn device_state(entries: &[Entry], category: &str, device: &str) -> Option<State> {
    entries
        .iter()
        .find(|e| e.category == category && e.device == device)
        .map(|e| e.state)
}

/// `$XDG_STATE_HOME/ckvm/desk.sock`, else `~/.local/state/ckvm/desk.sock`.
pub fn default_socket() -> Option<PathBuf> {
    std::env::var_os("XDG_STATE_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .map(|d| d.join("ckvm/desk.sock"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wire_format_is_ckvms() {
        // The same strings ckvm's own test pins (src/desk.rs, the_wire_format_is_stable).
        let v = Msg::Verdict(Entry {
            category: "displays".into(),
            device: "dell".into(),
            state: State::Elsewhere,
            cause: "c".into(),
        });
        assert_eq!(
            serde_json::to_string(&v).unwrap(),
            r#"{"t":"verdict","category":"displays","device":"dell","state":"elsewhere","cause":"c"}"#
        );
        let s: Msg = serde_json::from_str(
            r#"{"t":"snapshot","verdicts":[{"category":"displays","device":"dell","state":"unknown","cause":""}]}"#,
        )
        .unwrap();
        assert!(matches!(s, Msg::Snapshot { verdicts } if verdicts[0].state == State::Unknown));
    }

    #[test]
    fn a_device_is_found_by_category_and_name() {
        let e = vec![Entry {
            category: "displays".into(),
            device: "dell".into(),
            state: State::Here,
            cause: String::new(),
        }];
        assert_eq!(device_state(&e, "displays", "dell"), Some(State::Here));
        assert_eq!(device_state(&e, "displays", "other"), None);
        assert_eq!(device_state(&e, "audio", "dell"), None);
    }
}
