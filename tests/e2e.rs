//! The real `cwhr` binary against a fake desk server (what ckvm serves) and a fake clck control socket: the whole chain
//! desk verdict -> presence -> `kiosk on|off`, the Sunshine hook (`cwhr stream on|off`) and the human's pin.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

fn wait(what: &str, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(10) {
        if f() {
            return;
        }
        thread::sleep(Duration::from_millis(30));
    }
    panic!("timed out waiting for {what}");
}

struct Guard(Option<Child>, PathBuf);
impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(c) = &mut self.0 {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = std::fs::remove_dir_all(&self.1);
    }
}

/// A fake clck: records every `kiosk` request, answers ok.
fn fake_clck(path: &Path) -> Arc<Mutex<Vec<bool>>> {
    let l = UnixListener::bind(path).unwrap();
    let got = Arc::new(Mutex::new(Vec::new()));
    let g = got.clone();
    thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { continue };
            let mut line = String::new();
            let _ = BufReader::new(c.try_clone().unwrap()).read_line(&mut line);
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim()) {
                if let Some(on) = v["on"].as_bool() {
                    g.lock().unwrap().push(on);
                }
            }
            let _ = c.write_all(b"{\"ok\":true,\"kiosk\":\"x\"}\n");
        }
    });
    got
}

/// A fake desk server: the snapshot on connect, then whatever the test pushes.
fn fake_desk(path: &Path, state: &'static str) -> Arc<Mutex<Vec<UnixStream>>> {
    let l = UnixListener::bind(path).unwrap();
    let clients = Arc::new(Mutex::new(Vec::new()));
    let cl = clients.clone();
    thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { continue };
            let snap = format!(
                "{{\"t\":\"snapshot\",\"verdicts\":[{{\"category\":\"displays\",\"device\":\"dell-u4323qe\",\"state\":\"{state}\",\"cause\":\"t\"}}]}}\n"
            );
            let _ = c.write_all(snap.as_bytes());
            cl.lock().unwrap().push(c);
        }
    });
    clients
}

fn push_verdict(clients: &Arc<Mutex<Vec<UnixStream>>>, state: &str) {
    let line = format!(
        "{{\"t\":\"verdict\",\"category\":\"displays\",\"device\":\"dell-u4323qe\",\"state\":\"{state}\",\"cause\":\"t\"}}\n"
    );
    for c in clients.lock().unwrap().iter_mut() {
        c.write_all(line.as_bytes()).unwrap();
    }
}

#[test]
fn a_verdict_a_stream_and_a_pin_drive_the_kiosk() {
    let rt = std::env::temp_dir().join(format!("cwhr-e2e-{}", std::process::id()));
    std::fs::create_dir_all(&rt).unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&rt, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let mut guard = Guard(None, rt.clone());
    let kiosk = fake_clck(&rt.join("clck-control.sock"));
    let desk = fake_desk(&rt.join("desk.sock"), "here");

    let bin = env!("CARGO_BIN_EXE_cwhr");
    let cmd = |args: &[&str]| -> (bool, String) {
        let o = Command::new(bin)
            .args(args)
            .env("XDG_RUNTIME_DIR", &rt)
            .output()
            .unwrap();
        (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
        )
    };
    let state = || -> serde_json::Value {
        let (_, out) = cmd(&["state"]);
        serde_json::from_str(out.trim()).unwrap_or_default()
    };

    guard.0 = Some(
        Command::new(bin)
            .args(["daemon", "--desk-socket"])
            .arg(rt.join("desk.sock"))
            .arg("--clck-control")
            .arg(rt.join("clck-control.sock"))
            .env("XDG_RUNTIME_DIR", &rt)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait("the daemon", || state()["presence"] == "here");
    wait("the snapshot", || state()["display"] == "here");
    assert_eq!(
        kiosk.lock().unwrap().last(),
        Some(&false),
        "present: the kiosk is off"
    );

    // the KVM moves away: the kiosk comes on
    push_verdict(&desk, "elsewhere");
    wait("away", || state()["presence"] == "away");
    wait("kiosk on", || kiosk.lock().unwrap().last() == Some(&true));

    // Sunshine: a stream attaches (`cwhr stream on` is its do-command): present again, kiosk off
    assert!(cmd(&["stream", "on"]).0);
    wait("remote", || state()["presence"] == "remote");
    wait("kiosk off", || kiosk.lock().unwrap().last() == Some(&false));
    assert!(cmd(&["stream", "off"]).0);
    wait("away again", || state()["presence"] == "away");
    wait("kiosk on again", || {
        kiosk.lock().unwrap().last() == Some(&true)
    });

    // the human's pin wins, and `auto` gives the rules back
    assert!(cmd(&["pin", "here"]).0);
    wait("pinned here", || {
        state()["presence"] == "here" && state()["pin"] == "here"
    });
    wait("kiosk off by the pin", || {
        kiosk.lock().unwrap().last() == Some(&false)
    });
    assert!(cmd(&["pin", "auto"]).0);
    wait("away by the rules", || state()["presence"] == "away");
    wait("kiosk on by the rules", || {
        kiosk.lock().unwrap().last() == Some(&true)
    });

    // the sensor is gone: unknown = present, kiosk off
    desk.lock().unwrap().clear(); // drops the connections
    wait("present without a sensor", || {
        state()["presence"] == "here" && state()["display"].is_null()
    });
    wait("kiosk off without a sensor", || {
        kiosk.lock().unwrap().last() == Some(&false)
    });

    // bad input is refused and changes nothing
    let mut s = UnixStream::connect(rt.join("cwhr.sock")).unwrap();
    s.write_all(b"{\"cmd\":\"kiosk\",\"on\":true}\n").unwrap();
    let mut reply = String::new();
    s.read_to_string(&mut reply).unwrap();
    assert!(reply.contains("\"ok\":false"), "{reply}");
    drop(guard);
}

/// Sunshine abandons a stream whose `do` command fails: the hook must succeed whatever state the daemon is in, quickly,
/// while the operator's own commands keep telling the truth (`state` without a daemon fails).
#[test]
fn the_sunshine_hook_never_blocks_a_stream() {
    let rt = std::env::temp_dir().join(format!("cwhr-hook-{}", std::process::id()));
    std::fs::create_dir_all(&rt).unwrap();
    let guard = Guard(None, rt.clone());
    fn run(args: &[&str], runtime: Option<&Path>) -> (Option<i32>, Duration, String) {
        let mut c = Command::new(env!("CARGO_BIN_EXE_cwhr"));
        c.args(args).env_remove("XDG_RUNTIME_DIR");
        if let Some(r) = runtime {
            c.env("XDG_RUNTIME_DIR", r);
        }
        let t = Instant::now();
        let o = c.output().unwrap();
        (
            o.status.code(),
            t.elapsed(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    }

    // no daemon: the hook succeeds and says so on stderr; the operator's `state` fails
    for arg in ["on", "off"] {
        let (code, _, err) = run(&["stream", arg], Some(&rt));
        assert_eq!(code, Some(0), "stream {arg} without a daemon: {err}");
        assert!(err.contains("not affected"), "{err}");
    }
    assert_eq!(run(&["state"], Some(&rt)).0, Some(1));

    // no runtime directory at all: still the hook succeeds
    assert_eq!(run(&["stream", "on"], None).0, Some(0));
    assert_eq!(run(&["state"], None).0, Some(2));

    // a daemon that accepts and never answers: the hook gives up at its own deadline and succeeds
    let _stuck = {
        let l = UnixListener::bind(rt.join("cwhr.sock")).unwrap();
        thread::spawn(move || {
            let mut held = Vec::new();
            for c in l.incoming().flatten() {
                held.push(c); // never read, never answered
            }
        })
    };
    let (code, took, err) = run(&["stream", "on"], Some(&rt));
    assert_eq!(code, Some(0), "{err}");
    assert!(took < Duration::from_millis(2500), "the hook took {took:?}");
    assert!(err.contains("not affected"), "{err}");

    // a usage error is still a usage error
    assert_eq!(run(&["stream", "sideways"], Some(&rt)).0, Some(2));
    drop(guard);
}
