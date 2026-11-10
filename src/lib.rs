//! cwhr: "where is the human?" for ONE physical machine. Layer 3 of the desk suite (cddc, ckvm, cwhr, cdsk).
//!
//! It turns two facts this machine can see into one presence state and one dumb action:
//!
//! * ckvm's verdict about the shared display (`here` / `elsewhere` / `unknown`), read from the desk socket another daemon
//!   of the SAME physical machine serves (`desk`);
//! * whether a Sunshine stream is attached (told by Sunshine itself through `cwhr stream on|off`, `control`).
//!
//! `rules` is the whole policy (a pure function); `daemon` is the event loop around it; `clck` sends the one action
//! (`kiosk on|off`) to clck's lock-less kiosk. Event-based: no interval anywhere, only a bounded one-shot retry when clck
//! could not be reached. Nothing here talks to another machine.
#![forbid(unsafe_code)]

pub mod clck;
pub mod control;
pub mod daemon;
pub mod desk;
pub mod rules;
