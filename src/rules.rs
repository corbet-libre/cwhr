//! The presence policy: a pure function of what this machine knows. The rules are data-shaped on purpose (a table in the
//! tests), so a second human, a second desk or a new location changes data, not control flow.
//!
//! Fail-safe = present: nothing unknown, unreadable or contradictory ever produces `Away`.

use crate::desk::State;

/// The human, as seen from THIS machine's seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    /// The shared devices are on this machine, or the evidence is missing (present until shown otherwise).
    Here,
    /// A remote stream is attached to this seat: somebody is using it from elsewhere.
    Remote,
    /// The shared devices are elsewhere and nobody streams in.
    Away,
}

impl Presence {
    pub fn as_str(self) -> &'static str {
        match self {
            Presence::Here => "here",
            Presence::Remote => "remote",
            Presence::Away => "away",
        }
    }
    pub fn parse(s: &str) -> Option<Presence> {
        match s {
            "here" => Some(Presence::Here),
            "remote" => Some(Presence::Remote),
            "away" => Some(Presence::Away),
            _ => None,
        }
    }
}

/// What the machine currently knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inputs {
    /// ckvm's verdict about the display; `None` while the desk socket is not connected (sensor gone: unknown).
    pub display: Option<State>,
    /// A Sunshine stream is attached.
    pub stream: bool,
    /// The human's pin, which always wins.
    pub pin: Option<Presence>,
}

/// The state and the reason for it (a suggestion with a reason, never a cage: the pin outranks it).
pub fn presence(i: &Inputs) -> (Presence, &'static str) {
    if let Some(p) = i.pin {
        return (p, "pinned by the human");
    }
    if i.stream {
        return (Presence::Remote, "a stream is attached");
    }
    match i.display {
        Some(State::Elsewhere) => (
            Presence::Away,
            "the display is elsewhere and no stream is attached",
        ),
        Some(State::Here) => (Presence::Here, "the display shows this machine"),
        Some(State::Unknown) => (Presence::Here, "the display relation is unknown: present"),
        None => (Presence::Here, "the desk sensor is not connected: present"),
    }
}

/// The one action: the kiosk is shown exactly while the human is away.
pub fn kiosk_wanted(p: Presence) -> bool {
    p == Presence::Away
}

#[cfg(test)]
mod tests {
    use super::*;

    fn i(display: Option<State>, stream: bool, pin: Option<Presence>) -> Inputs {
        Inputs {
            display,
            stream,
            pin,
        }
    }

    #[test]
    fn the_truth_table() {
        use Presence as P;
        use State as S;
        let table = [
            // display, stream, pin, expected
            (Some(S::Here), false, None, P::Here),
            (Some(S::Here), true, None, P::Remote),
            (Some(S::Elsewhere), false, None, P::Away),
            (Some(S::Elsewhere), true, None, P::Remote), // a stream attached while the KVM is away = present
            (Some(S::Unknown), false, None, P::Here),
            (Some(S::Unknown), true, None, P::Remote),
            (None, false, None, P::Here), // no sensor = present
            (None, true, None, P::Remote),
            // the pin always wins, in every combination
            (Some(S::Elsewhere), false, Some(P::Here), P::Here),
            (Some(S::Here), false, Some(P::Away), P::Away),
            (Some(S::Here), true, Some(P::Away), P::Away),
            (None, false, Some(P::Remote), P::Remote),
        ];
        for (display, stream, pin, want) in table {
            assert_eq!(
                presence(&i(display, stream, pin)).0,
                want,
                "{display:?} stream={stream} pin={pin:?}"
            );
        }
    }

    #[test]
    fn nothing_unknown_ever_produces_away() {
        for display in [None, Some(State::Unknown), Some(State::Here)] {
            for stream in [false, true] {
                assert_ne!(presence(&i(display, stream, None)).0, Presence::Away);
            }
        }
    }

    #[test]
    fn the_kiosk_is_wanted_only_while_away() {
        assert!(kiosk_wanted(Presence::Away));
        assert!(!kiosk_wanted(Presence::Here));
        assert!(!kiosk_wanted(Presence::Remote));
    }

    #[test]
    fn every_state_has_a_reason_and_round_trips() {
        for p in [Presence::Here, Presence::Remote, Presence::Away] {
            assert_eq!(Presence::parse(p.as_str()), Some(p));
        }
        assert_eq!(Presence::parse("auto"), None);
        assert!(!presence(&i(None, false, None)).1.is_empty());
    }
}
