//! The one action: tell clck's lock-less kiosk daemon (`clck kioskd`) to show or hide the kiosk, over its control socket
//! (one JSON line, one reply). cwhr knows nothing else about clck, and clck knows nothing about presence.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// `$XDG_RUNTIME_DIR/clck-control.sock`, clck's default.
pub fn default_control() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|d| !d.is_empty())
        .map(|d| PathBuf::from(d).join("clck-control.sock"))
}

/// `kiosk on|off`. `true`: clck answered ok.
pub fn set_kiosk(path: &Path, on: bool) -> bool {
    let attempt = || -> std::io::Result<bool> {
        let mut s = UnixStream::connect(path)?;
        let wait = Some(Duration::from_secs(1));
        s.set_read_timeout(wait)?;
        s.set_write_timeout(wait)?;
        s.write_all(format!("{{\"cmd\":\"kiosk\",\"on\":{on}}}\n").as_bytes())?;
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line)?;
        let v: serde_json::Value = serde_json::from_str(line.trim())
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        Ok(v.get("ok").and_then(serde_json::Value::as_bool) == Some(true))
    };
    attempt().unwrap_or(false)
}
