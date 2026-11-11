//! `cwhr daemon | state | stream on|off | pin here|remote|away|auto`.
#![forbid(unsafe_code)]

use cwhr::clck::{default_control, set_kiosk};
use cwhr::control;
use cwhr::daemon::{run, KioskSink, Msg, Retry};
use cwhr::desk::{self, Backoff};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::channel;
use std::time::Duration;

struct Clck(PathBuf);
impl KioskSink for Clck {
    fn set(&mut self, on: bool) -> bool {
        set_kiosk(&self.0, on)
    }
}

fn usage() -> ExitCode {
    eprintln!(
        "usage: cwhr daemon [--desk-socket PATH] [--clck-control PATH] [--device ID]\n       cwhr state | stream on|off | pin here|remote|away|auto"
    );
    ExitCode::from(2)
}

/// One request to the daemon, the reply on stdout. `Err` carries the exit code: 2 without a runtime directory, 1 when
/// nobody answered or the daemon refused.
fn ask(request: &str, within: Option<Duration>) -> Result<(), u8> {
    let Some(path) = control::default_path() else {
        eprintln!("cwhr: no XDG_RUNTIME_DIR");
        return Err(2);
    };
    let reply = match within {
        Some(total) => control::send_within(&path, request, total),
        None => control::send(&path, request),
    };
    match reply {
        Ok(reply) => {
            println!("{reply}");
            if reply.contains(r#""ok":true"#) {
                Ok(())
            } else {
                Err(1)
            }
        }
        Err(e) => {
            eprintln!("cwhr: no daemon answered on {}: {e}", path.display());
            Err(1)
        }
    }
}

fn client(request: &str) -> ExitCode {
    match ask(request, None) {
        Ok(()) => ExitCode::SUCCESS,
        Err(code) => ExitCode::from(code),
    }
}

/// Sunshine's `do` / `undo` (`global_prep_cmd`). Sunshine abandons a stream whose `do` command fails, so this NEVER
/// fails: a daemon that is down or slow (the request has one 250 ms deadline) is reported on stderr and the stream goes
/// ahead. Fail-safe = present: cwhr must not be able to lock the human out of the streamed desktop. One second for
/// everything (the connect too): the loop answers in microseconds, so anything slower is a daemon that is not working.
fn hook(on: bool) -> ExitCode {
    let within = Some(Duration::from_secs(1));
    if ask(&format!(r#"{{"cmd":"stream","on":{on}}}"#), within).is_err() {
        eprintln!(
            "cwhr: stream {} was not recorded; the stream is not affected",
            if on { "on" } else { "off" }
        );
    }
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["state"] => client(r#"{"cmd":"state"}"#),
        ["stream", "on"] => hook(true),
        ["stream", "off"] => hook(false),
        ["pin", s @ ("here" | "remote" | "away" | "auto")] => {
            client(&format!("{{\"cmd\":\"pin\",\"state\":\"{s}\"}}"))
        }
        ["daemon", rest @ ..] => daemon(rest),
        _ => usage(),
    }
}

fn daemon(rest: &[&str]) -> ExitCode {
    let mut desk_socket = desk::default_socket();
    let mut clck_control = default_control();
    let mut device = "dell-u4323qe".to_string();
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        match (*a, it.next()) {
            ("--desk-socket", Some(p)) => desk_socket = Some(PathBuf::from(p)),
            ("--clck-control", Some(p)) => clck_control = Some(PathBuf::from(p)),
            ("--device", Some(d)) => device = d.to_string(),
            _ => return usage(),
        }
    }
    let (Some(desk_socket), Some(clck_control), Some(own)) =
        (desk_socket, clck_control, control::default_path())
    else {
        eprintln!("cwhr: need XDG_RUNTIME_DIR (or --desk-socket and --clck-control) and HOME/XDG_STATE_HOME");
        return ExitCode::from(2);
    };
    let listener = match control::bind(&own) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cwhr: control socket {}: {e}", own.display());
            return ExitCode::from(1);
        }
    };
    eprintln!(
        "cwhr: device {device}, desk socket {}, clck {}, control {}; on events only",
        desk_socket.display(),
        clck_control.display(),
        own.display()
    );
    let (tx, rx) = channel::<Msg>();
    {
        let tx = tx.clone();
        std::thread::spawn(move || control::serve(listener, tx));
    }
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            desk::follow(&desk_socket, &Backoff::default(), |ev| {
                tx.send(Msg::Desk(ev)).is_ok()
            })
        });
    }
    let mut sink = Clck(clck_control);
    run(rx, &mut sink, &device, &Retry::default(), &|m| {
        eprintln!("cwhr: {m}")
    });
    ExitCode::SUCCESS
}
