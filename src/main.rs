//! `cwhr daemon | state | stream on|off | pin here|remote|away|auto`.
#![forbid(unsafe_code)]

use cwhr::clck::{default_control, set_kiosk};
use cwhr::control;
use cwhr::daemon::{run, KioskSink, Msg, Retry};
use cwhr::desk::{self, Backoff};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::channel;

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

fn client(request: &str) -> ExitCode {
    let Some(path) = control::default_path() else {
        eprintln!("cwhr: no XDG_RUNTIME_DIR");
        return ExitCode::from(2);
    };
    match control::send(&path, request) {
        Ok(reply) => {
            println!("{reply}");
            if reply.contains(r#""ok":true"#) {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        Err(e) => {
            eprintln!("cwhr: no daemon answered on {}: {e}", path.display());
            ExitCode::from(1)
        }
    }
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
        ["stream", "on"] => client(r#"{"cmd":"stream","on":true}"#),
        ["stream", "off"] => client(r#"{"cmd":"stream","on":false}"#),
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
