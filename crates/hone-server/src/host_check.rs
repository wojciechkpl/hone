//! The `Host` check: `honed` answers only to host names it knows, so a DNS-rebinding page
//! can't drive it. See `docs/plans/honed-host-check-spec.md`.

use std::net::{Ipv4Addr, Ipv6Addr};

use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::error::ServerError;
use crate::state::AppState;

const STAR_WARNING: &str = "honed: warning: HONE_ALLOWED_HOSTS=* turns off the Host check, which protects against DNS rebinding";

/// An invalid `HONE_ALLOWED_HOSTS` entry.
#[derive(Debug, thiserror::Error)]
pub enum HostAllowlistError {
    #[error(
        "HONE_ALLOWED_HOSTS entry \"{entry}\" isn't a host name; give only the name, for example mac.tailnet.ts.net"
    )]
    BadEntry { entry: String },
}

/// The host names `honed` answers to: localhost names and IP literals always, plus the
/// extra names it was given.
#[derive(Clone, Debug, Default)]
pub struct HostAllowlist {
    /// Normalised exact names or `*.suffix` wildcards, in order, without duplicates.
    extras: Vec<String>,
    all: bool,
}

/// A request host, parsed.
#[derive(Debug, PartialEq, Eq)]
enum Host {
    Ip,
    Name(String),
}

fn is_localhost(name: &str) -> bool {
    name == "localhost" || name.ends_with(".localhost")
}

/// Lower-case, drop one trailing dot, and require labels of `[a-z0-9-]`, none empty.
fn normalise_name(raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    let name = lower.strip_suffix('.').unwrap_or(&lower);
    let valid = !name.is_empty()
        && name
            .split('.')
            .all(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
    valid.then(|| name.to_owned())
}

/// Parse a raw `Host` value (port allowed). `None` means malformed.
fn parse_host(raw: &str) -> Option<Host> {
    if raw.is_empty() || !raw.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        return None;
    }
    if let Some(rest) = raw.strip_prefix('[') {
        let (inner, after) = rest.split_once(']')?;
        inner.parse::<Ipv6Addr>().ok()?;
        match after {
            "" => {}
            p => {
                let port = p.strip_prefix(':')?;
                if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
            }
        }
        return Some(Host::Ip);
    }
    let host = match raw.rsplit_once(':') {
        Some((h, port)) => {
            if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            h
        }
        None => raw,
    };
    let name = normalise_name(host)?;
    if name.parse::<Ipv4Addr>().is_ok() {
        return Some(Host::Ip);
    }
    Some(Host::Name(name))
}

fn bad(entry: &str) -> HostAllowlistError {
    HostAllowlistError::BadEntry {
        entry: entry.to_owned(),
    }
}

impl HostAllowlist {
    /// H1 plus the entries of a `HONE_ALLOWED_HOSTS` value.
    pub fn parse(value: &str) -> Result<Self, HostAllowlistError> {
        value
            .split(',')
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .try_fold(Self::default(), Self::with_name)
    }

    /// What `honed` uses: H1, the optional `HONE_ALLOWED_HOSTS` value, and `HONE_BIND` when
    /// it is a name.
    pub fn for_daemon(
        allowed_hosts: Option<&str>,
        bind_host: &str,
    ) -> Result<Self, HostAllowlistError> {
        let list = Self::parse(allowed_hosts.unwrap_or(""))?;
        // A bind that isn't a usable name (an IP, `localhost`) adds nothing; a bad one fails
        // at bind time, not here.
        match normalise_name(bind_host.trim()) {
            Some(name) if name.parse::<Ipv4Addr>().is_err() && !is_localhost(&name) => {
                list.with_name(&name)
            }
            _ => Ok(list),
        }
    }

    /// Add one entry: an exact name, `*.suffix`, or `*`.
    pub fn with_name(mut self, entry: &str) -> Result<Self, HostAllowlistError> {
        let entry = entry.trim();
        if entry == "*" {
            self.all = true;
            return Ok(self);
        }
        if let Some(inner) = entry.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
            // An IPv6 literal: accepted, H1 already allows it.
            return inner
                .parse::<Ipv6Addr>()
                .map(|_| self)
                .map_err(|_| bad(entry));
        }
        if entry.parse::<Ipv6Addr>().is_ok() {
            // An unbracketed IPv6 literal: accepted, H1 already allows it.
            return Ok(self);
        }
        let (prefix, body) = match entry.strip_prefix("*.") {
            Some(rest) => ("*.", rest),
            None => ("", entry),
        };
        let name = normalise_name(body).ok_or_else(|| bad(entry))?;
        if prefix.is_empty() && name.parse::<Ipv4Addr>().is_ok() {
            return Ok(self);
        }
        let stored = format!("{prefix}{name}");
        if !self.extras.contains(&stored) {
            self.extras.push(stored);
        }
        Ok(self)
    }

    /// `host` is a raw `Host` header value, port allowed.
    pub fn allows(&self, host: &str) -> bool {
        if self.all {
            return true;
        }
        match parse_host(host) {
            None => false,
            Some(Host::Ip) => true,
            Some(Host::Name(name)) => {
                is_localhost(&name)
                    || self.extras.iter().any(|e| match e.strip_prefix('*') {
                        Some(dotted) => name.ends_with(dotted),
                        None => *e == name,
                    })
            }
        }
    }

    pub fn allows_all(&self) -> bool {
        self.all
    }

    /// Extra entries, normalised, in order, without duplicates.
    pub fn extra_names(&self) -> Vec<String> {
        self.extras.clone()
    }

    /// The start-up line, or the warning when `*` is set.
    pub fn startup_line(&self) -> String {
        if self.all {
            STAR_WARNING.to_owned()
        } else if self.extras.is_empty() {
            "honed: answering to localhost and IP addresses; set HONE_ALLOWED_HOSTS to add a host name".to_owned()
        } else {
            format!(
                "honed: answering to localhost, IP addresses and {}",
                self.extras.join(", ")
            )
        }
    }
}

/// The 403 text: the name is echoed only when it is at most 253 characters of `[a-z0-9.-]`.
fn refusal(raw: Option<&str>) -> ServerError {
    let echo = raw.and_then(|r| match parse_host(r) {
        Some(Host::Name(n)) if n.len() <= 253 => Some(n),
        _ => None,
    });
    ServerError::HostNotAllowed(match echo {
        Some(n) => format!(
            "Host not allowed: {n}. To reach honed by this name, add it to HONE_ALLOWED_HOSTS (comma-separated) and restart honed."
        ),
        None => "Host not allowed. To reach honed by a name, add it to HONE_ALLOWED_HOSTS (comma-separated) and restart honed.".to_owned(),
    })
}

/// Refuse requests whose host isn't allowed. `X-Forwarded-Host` is never read.
pub async fn host_check_middleware(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    if state.allowed_hosts.allows_all() {
        return next.run(request).await;
    }
    let mut hosts = request.headers().get_all(axum::http::header::HOST).iter();
    let header: Option<String> = match (hosts.next(), hosts.next()) {
        (Some(_), Some(_)) => return refusal(None).into_response(),
        (Some(v), None) => match v.to_str() {
            Ok(s) => Some(s.to_owned()),
            Err(_) => return refusal(None).into_response(),
        },
        (None, _) => None,
    };
    // An authority in the URI (absolute form, HTTP/2) must be allowed too.
    let authority = request.uri().authority().map(|a| a.host().to_owned());
    for h in header.iter().chain(authority.iter()) {
        if !state.allowed_hosts.allows(h) {
            return refusal(Some(h)).into_response();
        }
    }
    next.run(request).await
}
