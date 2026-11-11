//! cwhr's own control socket (`$XDG_RUNTIME_DIR/cwhr.sock`, mode 0600): one JSON line in, one reply out.
//!
//! ```text
//! {"cmd":"stream","on":true}       Sunshine says a stream attached/detached (global_prep_cmd do/undo: `cwhr stream on|off`)
//! {"cmd":"pin","state":"away"}     the human's pin: here | remote | away | auto (removes it)
//! {"cmd":"state"}                  presence, the reason, the kiosk wish, what clck confirmed
//! ```

use crate::daemon::{Msg, Report};
use crate::rules::Presence;
use serde::Deserialize;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::time::{Duration, Instant};

pub const MAX_LINE: usize = 256;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    cmd: String,
    #[serde(default)]
    on: Option<bool>,
    #[serde(default)]
    state: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Stream(bool),
    Pin(Option<Presence>),
    State,
}

pub fn parse_line(line: &str) -> Result<Command, String> {
    if line.len() > MAX_LINE {
        return Err("request too long".into());
    }
    let r: Request = serde_json::from_str(line.trim()).map_err(|_| "not a command".to_string())?;
    match (r.cmd.as_str(), r.on, r.state.as_deref()) {
        ("stream", Some(on), None) => Ok(Command::Stream(on)),
        ("stream", None, _) => Err("stream needs \"on\": true or false".into()),
        ("pin", None, Some("auto")) => Ok(Command::Pin(None)),
        ("pin", None, Some(s)) => Presence::parse(s)
            .map(|p| Command::Pin(Some(p)))
            .ok_or_else(|| format!("unknown pin state {s:?}")),
        ("pin", _, None) => Err("pin needs \"state\"".into()),
        ("state", None, None) => Ok(Command::State),
        (other, _, _) => Err(format!("unknown command {other:?}")),
    }
}

pub fn default_path() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|d| !d.is_empty())
        .map(|d| PathBuf::from(d).join("cwhr.sock"))
}

/// Bind: a stale socket is replaced, a live one or a file that is not a socket is refused.
pub fn bind(path: &Path) -> std::io::Result<UnixListener> {
    if let Ok(m) = std::fs::symlink_metadata(path) {
        if !m.file_type().is_socket() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("{} exists and is not a socket", path.display()),
            ));
        }
        if UnixStream::connect(path).is_ok() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AddrInUse,
                format!("{} is served by another cwhr", path.display()),
            ));
        }
        std::fs::remove_file(path)?;
    }
    let l = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(l)
}

/// One request, bounded in size and in total time.
fn read_request(s: &mut UnixStream) -> Option<String> {
    const WHOLE: Duration = Duration::from_millis(250);
    let deadline = Instant::now() + WHOLE;
    s.set_write_timeout(Some(WHOLE)).ok()?;
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    while buf.len() <= MAX_LINE {
        let left = deadline.checked_duration_since(Instant::now())?;
        s.set_read_timeout(Some(left.max(Duration::from_millis(1))))
            .ok()?;
        match s.read(&mut byte) {
            Ok(0) => break,
            Ok(_) if byte[0] == b'\n' => break,
            Ok(_) => buf.push(byte[0]),
            Err(_) => return None,
        }
    }
    String::from_utf8(buf).ok()
}

/// Serve for ever (own thread): every valid command becomes a loop message; `state` waits for the loop's report.
pub fn serve(listener: UnixListener, tx: Sender<Msg>) {
    for conn in listener.incoming() {
        let Ok(mut s) = conn else { continue };
        let reply = match read_request(&mut s).as_deref().map(parse_line) {
            None => r#"{"ok":false,"error":"no request"}"#.to_string(),
            Some(Err(e)) => serde_json::json!({"ok": false, "error": e}).to_string(),
            Some(Ok(Command::Stream(on))) => {
                let _ = tx.send(Msg::Stream(on));
                r#"{"ok":true}"#.to_string()
            }
            Some(Ok(Command::Pin(p))) => {
                let _ = tx.send(Msg::Pin(p));
                r#"{"ok":true}"#.to_string()
            }
            Some(Ok(Command::State)) => {
                let (rtx, rrx) = channel::<Report>();
                let _ = tx.send(Msg::State(rtx));
                match rrx.recv_timeout(Duration::from_secs(2)) {
                    Ok(r) => {
                        let mut v = serde_json::to_value(&r).unwrap_or_default();
                        v["ok"] = true.into();
                        v.to_string()
                    }
                    Err(_) => r#"{"ok":false,"error":"the loop did not answer"}"#.to_string(),
                }
            }
        };
        let _ = s.write_all(reply.as_bytes());
        let _ = s.write_all(b"\n");
    }
}

/// Client: send one request line, return the reply line.
pub fn send(path: &Path, request: &str) -> std::io::Result<String> {
    let mut s = UnixStream::connect(path)?;
    s.set_read_timeout(Some(Duration::from_secs(3)))?;
    s.write_all(request.as_bytes())?;
    s.write_all(b"\n")?;
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line)?;
    Ok(line.trim_end().to_string())
}

/// `send` with ONE deadline over everything, the connect included (a daemon whose accept queue is full would block
/// `connect` for good). The request runs on a helper thread; when the time is up the caller moves on and the thread ends
/// with the process. Used by the Sunshine hook, which must never hold a stream back.
pub fn send_within(path: &Path, request: &str, total: Duration) -> std::io::Result<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (path, request) = (path.to_path_buf(), request.to_string());
    std::thread::spawn(move || {
        let _ = tx.send(send(&path, &request));
    });
    rx.recv_timeout(total).unwrap_or_else(|_| {
        Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            format!("no answer within {total:?}"),
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_parse_and_everything_else_is_refused() {
        assert_eq!(
            parse_line(r#"{"cmd":"stream","on":true}"#),
            Ok(Command::Stream(true))
        );
        assert_eq!(
            parse_line(r#"{"cmd":"stream","on":false}"#),
            Ok(Command::Stream(false))
        );
        assert_eq!(parse_line(r#"{"cmd":"state"}"#), Ok(Command::State));
        assert_eq!(
            parse_line(r#"{"cmd":"pin","state":"away"}"#),
            Ok(Command::Pin(Some(Presence::Away)))
        );
        assert_eq!(
            parse_line(r#"{"cmd":"pin","state":"auto"}"#),
            Ok(Command::Pin(None))
        );
        assert!(parse_line(r#"{"cmd":"pin","state":"sleeping"}"#).is_err());
        assert!(parse_line(r#"{"cmd":"pin"}"#).is_err());
        assert!(parse_line(r#"{"cmd":"stream"}"#).is_err());
        assert!(parse_line(r#"{"cmd":"kiosk","on":true}"#).is_err());
        assert!(parse_line(r#"{"cmd":"state","extra":1}"#).is_err());
        assert!(parse_line("stream on").is_err());
        assert!(parse_line(&format!(r#"{{"cmd":"state","pad":"{}"}}"#, "x".repeat(400))).is_err());
    }
}
