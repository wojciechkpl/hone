#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! docs/plans/honed-host-check-spec.md, H2/H6/H7 end to end: the real `honed` binary on a
//! loopback port, driven with raw HTTP so the `Host` header is exactly what the test sets.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const PATH_WITHOUT_BORE: &str = "/usr/bin:/bin";
const PLAIN_LINE: &str =
    "honed: answering to localhost and IP addresses; set HONE_ALLOWED_HOSTS to add a host name";
const STAR_WARNING: &str = "honed: warning: HONE_ALLOWED_HOSTS=* turns off the Host check, which protects against DNS rebinding";

struct Honed {
    child: Child,
    port: u16,
    err_path: PathBuf,
    _root: tempfile::TempDir,
}

impl Drop for Honed {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// True when a `bore` binary sits on the PATH the test gives honed (then the start-up line
/// may carry `bore.pub`).
fn bore_on_test_path() -> bool {
    PATH_WITHOUT_BORE
        .split(':')
        .any(|d| Path::new(d).join("bore").exists())
}

fn command(root: &Path, port: u16, allowed: Option<&str>, err_path: &Path) -> Command {
    let (home, wd) = (root.join("home"), root.join("wd"));
    std::fs::create_dir_all(home.join(".config/hone")).unwrap();
    std::fs::create_dir_all(&wd).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_honed"));
    c.arg(port.to_string())
        .env_clear()
        .env("HOME", &home)
        .env("PATH", PATH_WITHOUT_BORE)
        .env("HONE_EPHEMERAL", "1")
        .env("HONE_BIND", "127.0.0.1")
        .env("NO_COLOR", "1")
        .current_dir(&wd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(err_path).unwrap());
    if let Some(a) = allowed {
        c.env("HONE_ALLOWED_HOSTS", a);
    }
    c
}

fn start(allowed: Option<&str>) -> Honed {
    let root = tempfile::tempdir().unwrap();
    let port = free_port();
    let err_path = root.path().join("honed.err");
    let canonical = std::fs::canonicalize(root.path()).unwrap();
    let child = command(&canonical, port, allowed, &err_path)
        .spawn()
        .expect("spawn honed");
    let mut h = Honed {
        child,
        port,
        err_path,
        _root: root,
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        if let Some(s) = h.child.try_wait().unwrap() {
            panic!("honed exited early: {s:?}; stderr: {}", h.stderr());
        }
        assert!(
            Instant::now() < deadline,
            "honed never listened: {}",
            h.stderr()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    h
}

impl Honed {
    fn stderr(&self) -> String {
        std::fs::read_to_string(&self.err_path).unwrap_or_default()
    }

    /// Wait (briefly) until stderr has a line containing `needle`.
    fn wait_for_line(&self, needle: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let err = self.stderr();
            if let Some(l) = err.lines().find(|l| l.contains(needle)) {
                return l.to_owned();
            }
            assert!(
                Instant::now() < deadline,
                "no stderr line containing {needle:?}:\n{err}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Send `request` verbatim and return the status code of the response.
    fn raw_status(&self, request: &str) -> u16 {
        let mut s = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        s.write_all(request.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out.lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse().ok())
            .unwrap_or_else(|| panic!("no status line in {out:?}"))
    }

    /// Status code of `GET /health` with this exact `Host` header value.
    fn health_status(&self, host: &str) -> u16 {
        let mut s = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        write!(
            s,
            "GET /health HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out.lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse().ok())
            .unwrap_or_else(|| panic!("no status line in {out:?}"))
    }
}

#[test]
fn h7_default_start_up_line_and_h6_refusal_over_a_real_socket() {
    let h = start(None);
    let line = h.wait_for_line("honed: answering to");
    if bore_on_test_path() {
        assert!(
            line.starts_with("honed: answering to localhost, IP addresses and "),
            "{line}"
        );
    } else {
        assert_eq!(line, PLAIN_LINE);
    }
    let p = h.port;
    assert_eq!(h.health_status(&format!("localhost:{p}")), 200);
    assert_eq!(h.health_status(&format!("127.0.0.1:{p}")), 200);
    assert_eq!(h.health_status(&format!("[::1]:{p}")), 200);
    assert_eq!(h.health_status(&format!("evil.example:{p}")), 403);
    assert_eq!(h.health_status("evil.example"), 403);
}

#[test]
fn h2_a_configured_name_is_listed_in_the_line_and_admitted() {
    let h = start(Some("mac.tailnet.ts.net"));
    let line = h.wait_for_line("honed: answering to");
    if bore_on_test_path() {
        assert!(
            line.starts_with("honed: answering to localhost, IP addresses and mac.tailnet.ts.net"),
            "{line}"
        );
    } else {
        assert_eq!(
            line,
            "honed: answering to localhost, IP addresses and mac.tailnet.ts.net"
        );
    }
    let p = h.port;
    assert_eq!(h.health_status(&format!("mac.tailnet.ts.net:{p}")), 200);
    assert_eq!(h.health_status(&format!("MAC.tailnet.ts.net:{p}")), 200);
    assert_eq!(h.health_status(&format!("other.tailnet.ts.net:{p}")), 403);
    assert_eq!(h.health_status(&format!("evil.example:{p}")), 403);
}

#[test]
fn h2_star_prints_the_warning_and_turns_the_check_off() {
    let h = start(Some("*"));
    let line = h.wait_for_line("HONE_ALLOWED_HOSTS=*");
    assert_eq!(line, STAR_WARNING);
    assert!(
        !h.stderr().contains("honed: answering to"),
        "with `*` only the warning is printed:\n{}",
        h.stderr()
    );
    assert_eq!(h.health_status(&format!("evil.example:{}", h.port)), 200);
}

#[test]
fn h2_an_invalid_entry_exits_2_with_the_message() {
    let root = tempfile::tempdir().unwrap();
    let canonical = std::fs::canonicalize(root.path()).unwrap();
    let err_path = canonical.join("honed.err");
    let mut child = command(
        &canonical,
        free_port(),
        Some("https://mac.tailnet.ts.net"),
        &err_path,
    )
    .spawn()
    .expect("spawn honed");
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("honed kept running with an invalid HONE_ALLOWED_HOSTS");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(status.code(), Some(2), "{status:?}");
    let err = std::fs::read_to_string(&err_path).unwrap();
    assert!(
        err.contains(
            "honed: HONE_ALLOWED_HOSTS entry \"https://mac.tailnet.ts.net\" isn't a host name; give only the name, for example mac.tailnet.ts.net"
        ),
        "{err}"
    );
}

#[test]
fn h4_absolute_form_request_line_authority_must_be_allowed_too() {
    let h = start(None);
    let p = h.port;
    // Refused authority in the request line, allowed Host: refused.
    assert_eq!(
        h.raw_status(&format!(
            "GET http://evil.example:{p}/health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )),
        403
    );
    // Allowed authority, refused Host: refused.
    assert_eq!(
        h.raw_status(&format!(
            "GET http://localhost:{p}/health HTTP/1.1\r\nHost: evil.example\r\nConnection: close\r\n\r\n"
        )),
        403
    );
    // Both allowed: served.
    assert_eq!(
        h.raw_status(&format!(
            "GET http://localhost:{p}/health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )),
        200
    );
}

#[test]
fn h4_http_1_0_request_without_a_host_header_passes() {
    let h = start(None);
    assert_eq!(h.raw_status("GET /health HTTP/1.0\r\n\r\n"), 200);
}
