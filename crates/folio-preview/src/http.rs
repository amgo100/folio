//! The requests the server takes: parsing them, and the checks of the
//! session token, the `Host` header and the websocket's origin, with the
//! external addresses an editor forwards to the preview (D-397-1).

use std::fmt::Write as _;
use std::sync::{Arc, Mutex, PoisonError};

/// The longest request head the server reads.
pub(crate) const MAX_HEAD: usize = 16 * 1024;

/// The most headers a request may have.
const MAX_HEADERS: usize = 64;

/// A new session token: 32 random bytes, in hexadecimal.
pub(crate) fn token() -> Result<String, getrandom::Error> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)?;
    let mut text = String::with_capacity(64);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    Ok(text)
}

/// A parsed request head.
#[derive(Debug, Clone, Default, Eq, PartialEq)]
pub(crate) struct Request {
    pub(crate) method: String,
    /// The path, without the query.
    pub(crate) path: String,
    /// The query's parameters, in order, undecoded.
    pub(crate) query: Vec<(String, String)>,
    /// The headers, names in lower case.
    pub(crate) headers: Vec<(String, String)>,
}

impl Request {
    /// Parses a request head; `Ok(None)` when more bytes are needed.
    pub(crate) fn parse(bytes: &[u8]) -> Result<Option<(Self, usize)>, ()> {
        let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
        let mut request = httparse::Request::new(&mut headers);
        let len = match request.parse(bytes) {
            Ok(httparse::Status::Complete(len)) => len,
            Ok(httparse::Status::Partial) => return Ok(None),
            Err(_) => return Err(()),
        };
        let target = request.path.ok_or(())?;
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let query = query
            .split('&')
            .filter(|pair| !pair.is_empty())
            .map(|pair| {
                let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                (k.to_owned(), v.to_owned())
            })
            .collect();
        let headers = request
            .headers
            .iter()
            .map(|h| {
                let value = String::from_utf8_lossy(h.value).trim().to_owned();
                (h.name.to_ascii_lowercase(), value)
            })
            .collect();
        Ok(Some((
            Self {
                method: request.method.ok_or(())?.to_owned(),
                path: path.to_owned(),
                query,
                headers,
            },
            len,
        )))
    }

    /// The value of a header, by its lower-case name, when it is there
    /// once.
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        let mut values = self.headers.iter().filter(|(n, _)| n == name);
        let first = values.next()?;
        values.next().is_none().then_some(first.1.as_str())
    }

    /// The value of a query parameter, when it is there once.
    pub(crate) fn param(&self, name: &str) -> Option<&str> {
        let mut values = self.query.iter().filter(|(n, _)| n == name);
        let first = values.next()?;
        values.next().is_none().then_some(first.1.as_str())
    }

    /// Whether the request carries the session token.
    pub(crate) fn has_token(&self, token: &str) -> bool {
        self.param("token")
            .is_some_and(|given| same(given.as_bytes(), token.as_bytes()))
    }

    /// Whether the `Host` header names this server, on its port, or one of
    /// the external addresses the server accepts.
    pub(crate) fn host_is_local(&self, port: u16, externals: &Externals) -> bool {
        self.header("host").is_some_and(|host| {
            local_hosts(port)
                .iter()
                .any(|h| h.eq_ignore_ascii_case(host))
                || externals.any(|e| e.names_host(host))
        })
    }

    /// Whether the websocket's origin is the preview's own, local or one of
    /// the external addresses the server accepts, or there is none, as from
    /// a program rather than a page in a browser. A forwarding proxy may
    /// write its local target in place of the address the browser used, and
    /// keep the browser's scheme: a Codespace sends `https://localhost:<port>`.
    /// So the local addresses pass over `https` too once the editor has
    /// named an `https` address.
    pub(crate) fn origin_allowed(&self, port: u16, externals: &Externals) -> bool {
        let origins: Vec<&str> = self
            .headers
            .iter()
            .filter(|(n, _)| n == "origin")
            .map(|(_, v)| v.as_str())
            .collect();
        match origins.as_slice() {
            [] => true,
            [origin] => {
                let local = |scheme: &str| {
                    local_hosts(port)
                        .iter()
                        .any(|host| origin.eq_ignore_ascii_case(&format!("{scheme}://{host}")))
                };
                local("http")
                    || externals.any(|e| e.is_origin(origin))
                    || (local("https") && externals.any(|e| e.secure))
            }
            _ => false,
        }
    }

    /// Whether the request asks for a websocket.
    pub(crate) fn is_upgrade(&self) -> bool {
        self.header("upgrade")
            .is_some_and(|v| v.eq_ignore_ascii_case("websocket"))
            && self.header("connection").is_some_and(|v| {
                v.split(',')
                    .any(|part| part.trim().eq_ignore_ascii_case("upgrade"))
            })
    }
}

/// The hosts, with the port, that name the server; without it too on
/// port 80, which browsers leave out.
fn local_hosts(port: u16) -> Vec<String> {
    let mut hosts = vec![format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if port == 80 {
        hosts.extend(["127.0.0.1".into(), "localhost".into()]);
    }
    hosts
}

/// The most external addresses one server accepts at a time: a session whose
/// port is forwarded again and again names a new one each time.
pub(crate) const MAX_EXTERNAL: usize = 8;

/// An external address through which an editor reaches the preview: a port
/// that VS Code Remote forwards to `localhost:<another port>`, or a name
/// such as a Codespace's `*.app.github.dev` (D-397-1). Its host, and the
/// origin of a page loaded from it, are accepted as well as the local ones.
#[derive(Debug, Clone, Eq, PartialEq)]
pub(crate) struct External {
    /// Whether the scheme is `https`.
    secure: bool,
    /// The host, in lower case; an IPv6 address in brackets.
    host: String,
    /// The port, when the address names one other than its scheme's
    /// default.
    port: Option<u16>,
}

impl External {
    /// Reads the scheme and authority of an absolute `http` or `https`
    /// URI, as `vscode.env.asExternalUri` gives it. Refuses user
    /// information, an empty host, a host with characters no host name or
    /// IP address has, and a port out of range. The errors leave the URI
    /// out, since it holds the session token.
    pub(crate) fn parse(uri: &str) -> Result<Self, String> {
        let invalid =
            |why: &str| format!("the external address is not one the preview can accept: {why}");
        let (scheme, rest) = uri
            .split_once("://")
            .ok_or_else(|| invalid("it is not an absolute URI"))?;
        let secure = match scheme.to_ascii_lowercase().as_str() {
            "http" => false,
            "https" => true,
            _ => return Err(invalid("its scheme is not `http` or `https`")),
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if authority.contains('@') {
            return Err(invalid("it holds user information"));
        }
        let (host, port) = if let Some(after) = authority.strip_prefix('[') {
            let (address, port) = after
                .split_once(']')
                .ok_or_else(|| invalid("its IPv6 address is not closed"))?;
            if address.is_empty()
                || !address
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.')
            {
                return Err(invalid("its IPv6 address is not valid"));
            }
            let port = match port {
                "" => None,
                p => Some(
                    p.strip_prefix(':')
                        .ok_or_else(|| invalid("its port is not valid"))?,
                ),
            };
            (format!("[{address}]"), port)
        } else {
            let (host, port) = match authority.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (authority, None),
            };
            if host.is_empty() {
                return Err(invalid("it names no host"));
            }
            if !host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
            {
                return Err(invalid("its host is not a host name or IP address"));
            }
            (host.to_owned(), port)
        };
        let port = match port {
            None => None,
            Some(p) => {
                let valid = !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit());
                match p.parse::<u16>() {
                    Ok(n) if valid && n != 0 => Some(n),
                    _ => return Err(invalid("its port is not valid")),
                }
            }
        };
        let default = if secure { 443 } else { 80 };
        Ok(Self {
            secure,
            host: host.to_ascii_lowercase(),
            port: port.filter(|&p| p != default),
        })
    }

    /// The port browsers use for the address.
    fn port(&self) -> u16 {
        self.port.unwrap_or(if self.secure { 443 } else { 80 })
    }

    /// Whether a `Host` header names this address: with its port, or
    /// without it on the scheme's default port, which browsers leave out.
    fn names_host(&self, header: &str) -> bool {
        let with_port = format!("{}:{}", self.host, self.port());
        header.eq_ignore_ascii_case(&with_port)
            || (self.port.is_none() && header.eq_ignore_ascii_case(&self.host))
    }

    /// Whether an `Origin` header is that of a page loaded from this
    /// address, which browsers write without the scheme's default port.
    fn is_origin(&self, origin: &str) -> bool {
        let scheme = if self.secure { "https" } else { "http" };
        let expected = match self.port {
            Some(port) => format!("{scheme}://{}:{port}", self.host),
            None => format!("{scheme}://{}", self.host),
        };
        origin.eq_ignore_ascii_case(&expected)
    }

    /// Whether this address is one of the local ones the server always
    /// accepts on `port`.
    fn is_local(&self, port: u16) -> bool {
        !self.secure
            && self.port() == port
            && matches!(self.host.as_str(), "127.0.0.1" | "localhost")
    }
}

/// The external addresses one server accepts, shared between the server
/// and the [`Preview`](crate::Preview) that adds to them. They belong to
/// that server alone and go with it.
#[derive(Debug, Clone, Default)]
pub(crate) struct Externals(Arc<Mutex<Vec<External>>>);

impl Externals {
    /// Accepts the host and origin of an external address for the server on
    /// `port` as well as its local ones. An address that is one of the
    /// local ones takes no place. Past [`MAX_EXTERNAL`] addresses, the one
    /// named longest ago is accepted no more.
    pub(crate) fn accept(&self, port: u16, external: External) {
        if external.is_local(port) {
            return;
        }
        let mut accepted = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        accepted.retain(|e| *e != external);
        if accepted.len() >= MAX_EXTERNAL {
            accepted.remove(0);
        }
        accepted.push(external);
    }

    /// Whether an accepted address passes the test.
    fn any(&self, test: impl Fn(&External) -> bool) -> bool {
        let accepted = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        accepted.iter().any(test)
    }
}

/// Compares two byte strings in time that depends only on their lengths.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A response with a body.
pub(crate) fn response(
    status: &str,
    content_type: &str,
    extra: &[(&str, &str)],
    body: &[u8],
) -> Vec<u8> {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n\
         X-Content-Type-Options: nosniff\r\nConnection: close\r\n",
        body.len()
    );
    for (name, value) in extra {
        let _ = write!(head, "{name}: {value}\r\n");
    }
    head.push_str("\r\n");
    let mut bytes = head.into_bytes();
    bytes.extend_from_slice(body);
    bytes
}

/// A response that says what is wrong, in plain text.
pub(crate) fn error(status: &str) -> Vec<u8> {
    response(status, "text/plain; charset=utf-8", &[], status.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Request {
        Request::parse(text.as_bytes()).unwrap().unwrap().0
    }

    #[test]
    fn tokens_are_random_and_long() {
        let (a, b) = (token().unwrap(), token().unwrap());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
    }

    #[test]
    fn checks() {
        let none = Externals::default();
        let request = parse(
            "GET /ws?token=abc&x=1 HTTP/1.1\r\nHost: 127.0.0.1:8000\r\n\
             Origin: http://localhost:8000\r\nUpgrade: websocket\r\n\
             Connection: keep-alive, Upgrade\r\n\r\n",
        );
        assert_eq!(request.path, "/ws");
        assert!(request.has_token("abc"));
        assert!(!request.has_token("abd"));
        assert!(!request.has_token("ab"));
        assert!(request.host_is_local(8000, &none));
        assert!(!request.host_is_local(8001, &none));
        assert!(request.origin_allowed(8000, &none));
        assert!(!request.origin_allowed(8001, &none));
        assert!(request.is_upgrade());

        let default_port =
            parse("GET / HTTP/1.1\r\nHost: localhost\r\nOrigin: http://127.0.0.1\r\n\r\n");
        assert!(default_port.host_is_local(80, &none));
        assert!(default_port.origin_allowed(80, &none));
        assert!(!default_port.host_is_local(8080, &none));
        assert!(!default_port.origin_allowed(8080, &none));

        let foreign = parse(
            "GET / HTTP/1.1\r\nHost: evil.example:8000\r\nOrigin: http://evil.example\r\n\r\n",
        );
        assert!(!foreign.host_is_local(8000, &none));
        assert!(!foreign.origin_allowed(8000, &none));
        assert!(!foreign.has_token(""));

        let twice = parse("GET /?token=a&token=a HTTP/1.1\r\nHost: localhost:1\r\n\r\n");
        assert!(!twice.has_token("a"));
        assert!(twice.origin_allowed(1, &none));
    }

    /// Accepts an address, as an editor names it, for a server on `port`.
    fn accept(externals: &Externals, port: u16, uri: &str) {
        externals.accept(port, External::parse(uri).unwrap());
    }

    #[test]
    fn external_addresses_are_parsed() {
        let codespace = External::parse("https://Name-8000.app.github.dev/?token=abc").unwrap();
        assert_eq!(
            codespace,
            External {
                secure: true,
                host: "name-8000.app.github.dev".into(),
                port: None,
            }
        );
        // A scheme's default port written out is the same address.
        assert_eq!(
            External::parse("https://name-8000.app.github.dev:443").unwrap(),
            codespace
        );
        let forwarded = External::parse("http://localhost:61234/?token=abc").unwrap();
        assert_eq!(forwarded.port, Some(61234));
        let ipv6 = External::parse("http://[::1]:5000/").unwrap();
        assert_eq!(ipv6.host, "[::1]");
        for bad in [
            "localhost:5000",
            "ftp://localhost:5000/",
            "http://user@localhost:5000/",
            "http://user:pass@evil.example/",
            "http:///path",
            "http://:5000/",
            "http://localhost:0/",
            "http://localhost:65536/",
            "http://localhost:+80/",
            "http://localhost:/",
            "http://*.app.github.dev/",
            "http://evil example/",
            "http://[::1/",
            "http://[]/",
            "http://[::1]x/",
        ] {
            assert!(External::parse(bad).is_err(), "{bad} is refused");
            let error = External::parse(&format!("{bad}?token=secret"));
            assert!(!error.unwrap_err().contains("secret"), "{bad}");
        }
    }

    #[test]
    fn external_hosts_and_origins_are_accepted_for_their_server_only() {
        let codespace = parse(
            "GET /ws?token=abc HTTP/1.1\r\nHost: name-8000.app.github.dev\r\n\
             Origin: https://name-8000.app.github.dev\r\n\r\n",
        );
        let forwarded = parse(
            "GET / HTTP/1.1\r\nHost: LOCALHOST:61234\r\nOrigin: http://localhost:61234\r\n\r\n",
        );
        let (first, second) = (Externals::default(), Externals::default());
        assert!(!codespace.host_is_local(2, &first));
        assert!(!codespace.origin_allowed(2, &first));
        accept(&first, 2, "https://name-8000.app.github.dev/?token=abc");
        accept(&first, 2, "http://localhost:61234/?token=abc");
        assert!(codespace.host_is_local(2, &first));
        assert!(codespace.origin_allowed(2, &first));
        assert!(forwarded.host_is_local(2, &first));
        assert!(forwarded.origin_allowed(2, &first));
        // The local ones still are.
        assert!(parse("GET / HTTP/1.1\r\nHost: 127.0.0.1:2\r\n\r\n").host_is_local(2, &first));
        // Another server's addresses are not, even on the same port, as a
        // server that binds it after the first stopped.
        assert!(!codespace.host_is_local(2, &second));
        assert!(!forwarded.origin_allowed(2, &second));

        // Refused: another host, the right host on another port, a name
        // that ends or starts like the accepted one; and the accepted host
        // as an origin under the other scheme.
        for (host, origin, host_refused) in [
            ("evil.example", "http://evil.example", true),
            (
                "name-8000.app.github.dev:8443",
                "https://name-8000.app.github.dev:8443",
                true,
            ),
            ("localhost:61235", "http://localhost:61235", true),
            (
                "other-8000.app.github.dev",
                "https://other-8000.app.github.dev",
                true,
            ),
            (
                "evil.name-8000.app.github.dev",
                "https://evil.name-8000.app.github.dev",
                true,
            ),
            (
                "name-8000.app.github.dev.evil.example",
                "https://name-8000.app.github.dev.evil.example",
                true,
            ),
            (
                "name-8000.app.github.dev",
                "http://name-8000.app.github.dev",
                false,
            ),
            ("localhost:61234", "https://localhost:61234", false),
        ] {
            let request = parse(&format!(
                "GET / HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\n\r\n"
            ));
            assert!(
                !request.origin_allowed(2, &first),
                "the origin {origin} is refused"
            );
            assert_eq!(!request.host_is_local(2, &first), host_refused, "{host}");
        }
    }

    #[test]
    fn local_origins_pass_over_https_behind_an_https_address() {
        // As a proxy that writes its local target in both headers sends it.
        let from = |origin: &str| {
            parse(&format!(
                "GET /ws HTTP/1.1\r\nHost: localhost:8000\r\nOrigin: {origin}\r\n\r\n"
            ))
        };
        let rewritten = from("https://localhost:8000");
        let externals = Externals::default();
        assert!(rewritten.host_is_local(8000, &externals));
        assert!(!rewritten.origin_allowed(8000, &externals));
        accept(&externals, 8000, "http://localhost:61234/");
        assert!(!rewritten.origin_allowed(8000, &externals));
        accept(&externals, 8000, "https://name-8000.app.github.dev/");
        assert!(rewritten.origin_allowed(8000, &externals));
        assert!(from("http://localhost:8000").origin_allowed(8000, &externals));
        // Another port, or no port, is another server's page.
        assert!(!from("https://localhost:8001").origin_allowed(8000, &externals));
        assert!(!from("https://localhost").origin_allowed(8000, &externals));
    }

    #[test]
    fn external_addresses_are_bounded() {
        let externals = Externals::default();
        let count = || externals.0.lock().unwrap().len();
        // A local address is no external one, and takes no place.
        accept(&externals, 4, "http://127.0.0.1:4/");
        accept(&externals, 4, "http://localhost:4/");
        assert_eq!(count(), 0);
        // The same address again takes no place either.
        for _ in 0..2 {
            for i in 0..MAX_EXTERNAL {
                accept(&externals, 4, &format!("http://localhost:{}/", 5000 + i));
            }
        }
        assert_eq!(count(), MAX_EXTERNAL);
        // The first is named again, so the second is the oldest, whose
        // place the next address takes.
        accept(&externals, 4, "http://localhost:5000/");
        accept(&externals, 4, "http://localhost:6000/");
        assert_eq!(count(), MAX_EXTERNAL);
        let accepted = |port: u16| {
            parse(&format!("GET / HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"))
                .host_is_local(4, &externals)
        };
        assert!(accepted(5000) && accepted(5002) && accepted(6000));
        assert!(!accepted(5001));
    }

    #[test]
    fn partial_and_bad_heads() {
        assert_eq!(Request::parse(b"GET / HTTP/1.1\r\nHost: a"), Ok(None));
        assert!(Request::parse(b"\x00\x01 nonsense\r\n\r\n").is_err());
    }
}
