//! Incremental parser and writer for the mixture of RTSP/1.0 and HTTP/1.1 that AirPlay clients
//! send to one port, and for the messages of the reversed ("PTTH") connection.

use std::fmt::Write;

/// Most bytes accepted before the end of the headers.
const MAX_HEAD: usize = 16 * 1024;
/// Largest accepted body. Cover art is the largest that clients send.
pub const MAX_BODY: usize = 16 * 1024 * 1024;
const MAX_HEADERS: usize = 20;
const MAX_NAME: usize = 64;
const MAX_VALUE: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Rtsp,
    Http,
}

impl Protocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rtsp => "RTSP/1.0",
            Self::Http => "HTTP/1.1",
        }
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("malformed request line")]
    RequestLine,
    #[error("malformed header")]
    Header,
    #[error("headers longer than {MAX_HEAD} bytes")]
    HeadTooLong,
    #[error("invalid Content-Length")]
    ContentLength,
    #[error("body longer than {MAX_BODY} bytes")]
    BodyTooLong,
    #[error("chunked bodies are not supported")]
    Chunked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub target: String,
    pub protocol: Protocol,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    /// A request without headers or body.
    pub fn new(method: &str, target: &str, protocol: Protocol) -> Self {
        Self {
            method: method.to_owned(),
            target: target.to_owned(),
            protocol,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    #[must_use]
    pub fn with_body(mut self, body: Vec<u8>) -> Self {
        self.body = body;
        self
    }

    /// Value of the first header with this name, in any case.
    pub fn header(&self, name: &str) -> Option<&str> {
        find(&self.headers, name)
    }

    pub fn has_binary_plist(&self) -> bool {
        self.header("Content-Type")
            .is_some_and(|t| t.contains("apple-binary-plist"))
    }

    /// Whether the headers exceed the limits for which UxPlay answers with status 431.
    pub fn headers_too_large(&self) -> bool {
        self.headers.len() > MAX_HEADERS
            || self
                .headers
                .iter()
                .any(|(name, value)| name.len() > MAX_NAME || value.len() > MAX_VALUE)
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut head = format!(
            "{} {} {}\r\n",
            self.method,
            self.target,
            self.protocol.as_str()
        );
        push_headers(&mut head, &self.headers);
        if !self.body.is_empty() {
            let _ = write!(head, "Content-Length: {}\r\n", self.body.len());
        }
        head.push_str("\r\n");
        [head.as_bytes(), &self.body].concat()
    }
}

fn find<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let (_, value) = headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name))?;
    Some(value)
}

fn push_headers(head: &mut String, headers: &[(String, String)]) {
    for (name, value) in headers {
        let _ = write!(head, "{name}: {value}\r\n");
    }
}

/// Position after the empty line that ends the headers.
fn head_length(data: &[u8]) -> Option<usize> {
    data.windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|at| at + 4)
}

fn parse_headers<'a>(lines: impl Iterator<Item = &'a str>) -> Result<Vec<(String, String)>, Error> {
    let mut headers = Vec::new();
    for line in lines.take_while(|line| !line.is_empty()) {
        let (name, value) = line.split_once(':').ok_or(Error::Header)?;
        if name.is_empty() || !name.bytes().all(is_token) {
            return Err(Error::Header);
        }
        let value = value.trim_matches([' ', '\t']);
        if value.chars().any(|c| c.is_control() && c != '\t') {
            return Err(Error::Header);
        }
        headers.push((name.to_owned(), value.to_owned()));
    }
    Ok(headers)
}

fn is_token(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

fn body_length(headers: &[(String, String)]) -> Result<usize, Error> {
    if find(headers, "Transfer-Encoding").is_some() {
        return Err(Error::Chunked);
    }
    let mut lengths = headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("Content-Length"));
    let Some((_, value)) = lengths.next() else {
        return Ok(0);
    };
    if lengths.next().is_some() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::ContentLength);
    }
    match value.parse::<usize>() {
        Ok(length) if length <= MAX_BODY => Ok(length),
        Ok(_) => Err(Error::BodyTooLong),
        Err(_) => Err(Error::ContentLength),
    }
}

/// A message head and the length of the body that follows it.
struct Head {
    start_line: String,
    headers: Vec<(String, String)>,
    length: usize,
    body_length: usize,
}

fn parse_head(data: &[u8]) -> Result<Option<Head>, Error> {
    let Some(length) = head_length(data) else {
        return if data.len() > MAX_HEAD {
            Err(Error::HeadTooLong)
        } else {
            Ok(None)
        };
    };
    if length > MAX_HEAD {
        return Err(Error::HeadTooLong);
    }
    let text = data.get(..length).unwrap_or_default();
    let text = String::from_utf8_lossy(text);
    let mut lines = text.split("\r\n");
    let start_line = lines.next().unwrap_or_default().to_owned();
    let headers = parse_headers(lines)?;
    Ok(Some(Head {
        start_line,
        body_length: body_length(&headers)?,
        headers,
        length,
    }))
}

/// Collects received bytes and splits them into messages.
#[derive(Default)]
pub struct Buffer {
    data: Vec<u8>,
    /// Bytes needed before there is any point in parsing again.
    wanted: usize,
}

impl Buffer {
    pub fn push(&mut self, data: &[u8]) {
        self.data.extend_from_slice(data);
    }

    /// Next complete message, or `None` if more data are needed.
    fn next_message(&mut self) -> Result<Option<(Head, Vec<u8>)>, Error> {
        let junk = self
            .data
            .iter()
            .take_while(|b| matches!(b, b'\r' | b'\n'))
            .count();
        if junk > 0 {
            self.data.drain(..junk);
        }
        if self.data.is_empty() || self.data.len() < self.wanted {
            return Ok(None);
        }
        let Some(head) = parse_head(&self.data)? else {
            return Ok(None);
        };
        let total = head.length + head.body_length;
        if self.data.len() < total {
            self.wanted = total;
            return Ok(None);
        }
        self.wanted = 0;
        let rest = self.data.split_off(total);
        let mut message = std::mem::replace(&mut self.data, rest);
        let body = message.split_off(head.length);
        Ok(Some((head, body)))
    }

    /// Next request on a normal connection.
    pub fn next_request(&mut self) -> Result<Option<Request>, Error> {
        let Some((head, body)) = self.next_message()? else {
            return Ok(None);
        };
        let mut words = head.start_line.split(' ');
        let (Some(method), Some(target), Some(version), None) =
            (words.next(), words.next(), words.next(), words.next())
        else {
            return Err(Error::RequestLine);
        };
        let protocol = match version {
            "RTSP/1.0" => Protocol::Rtsp,
            "HTTP/1.1" | "HTTP/1.0" => Protocol::Http,
            _ => return Err(Error::RequestLine),
        };
        let valid = |word: &str| !word.is_empty() && word.bytes().all(|b| b.is_ascii_graphic());
        if !valid(method) || !valid(target) {
            return Err(Error::RequestLine);
        }
        Ok(Some(Request {
            method: method.to_owned(),
            target: target.to_owned(),
            protocol,
            headers: head.headers,
            body,
        }))
    }

    /// Next response or event on a reversed connection: its first line and its body.
    pub fn next_event(&mut self) -> Result<Option<(String, Vec<u8>)>, Error> {
        Ok(self
            .next_message()?
            .map(|(head, body)| (head.start_line, body)))
    }
}

/// A response under construction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub reason: &'static str,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Whether to close the connection after sending this.
    pub disconnect: bool,
    /// Whether to say `Content-Length: 0` when there is no body.
    pub explicit_length: bool,
}

impl Response {
    pub fn new(status: u16, reason: &'static str) -> Self {
        Self {
            status,
            reason,
            headers: Vec::new(),
            body: Vec::new(),
            disconnect: false,
            explicit_length: false,
        }
    }

    pub fn ok() -> Self {
        Self::new(200, "OK")
    }

    pub fn bad_request() -> Self {
        Self::new(400, "Bad Request")
    }

    #[must_use]
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    #[must_use]
    pub fn body(mut self, content_type: &str, body: Vec<u8>) -> Self {
        self.body = body;
        self.header("Content-Type", content_type)
    }

    #[must_use]
    pub fn disconnect(mut self) -> Self {
        self.disconnect = true;
        self
    }

    pub fn encode(&self, protocol: Protocol) -> Vec<u8> {
        let mut head = format!("{} {} {}\r\n", protocol.as_str(), self.status, self.reason);
        push_headers(&mut head, &self.headers);
        // Clients rely on this: a reply has a length if it has a body or a type.
        let has = |name: &str| find(&self.headers, name).is_some();
        if !self.body.is_empty() || has("Content-Type") || self.explicit_length {
            let _ = write!(head, "Content-Length: {}\r\n", self.body.len());
        }
        head.push_str("\r\n");
        [head.as_bytes(), &self.body].concat()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn parse(data: &[u8]) -> Result<Option<Request>, Error> {
        let mut buffer = Buffer::default();
        buffer.push(data);
        buffer.next_request()
    }

    #[test]
    fn rtsp_request_in_pieces() {
        let text = b"SETUP rtsp://10.0.0.2/1 RTSP/1.0\r\nCSeq: 3\r\nContent-Length: 5\r\n\r\nhello";
        let mut buffer = Buffer::default();
        for byte in &text[..text.len() - 1] {
            buffer.push(&[*byte]);
            assert_eq!(buffer.next_request(), Ok(None));
        }
        buffer.push(b"oGET /info RTSP/1.0\r\n\r\n");
        let first = buffer.next_request().unwrap().unwrap();
        assert_eq!(first.method, "SETUP");
        assert_eq!(first.header("cseq"), Some("3"));
        assert_eq!(first.body, b"hello");
        let second = buffer.next_request().unwrap().unwrap();
        assert_eq!((second.target.as_str(), second.body.len()), ("/info", 0));
        assert_eq!(buffer.next_request(), Ok(None));
    }

    #[test]
    fn malformed_requests() {
        for (text, error) in [
            ("GET / HTTP/3\r\n\r\n", Error::RequestLine),
            ("GET /\r\n\r\n", Error::RequestLine),
            ("GET  / HTTP/1.1\r\n\r\n", Error::RequestLine),
            ("GET / HTTP/1.1\r\nno colon\r\n\r\n", Error::Header),
            ("GET / HTTP/1.1\r\n: x\r\n\r\n", Error::Header),
            ("GET / HTTP/1.1\r\n folded: x\r\n\r\n", Error::Header),
            (
                "GET / HTTP/1.1\r\nContent-Length: -1\r\n\r\n",
                Error::ContentLength,
            ),
            (
                "GET / HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\n",
                Error::ContentLength,
            ),
            (
                "GET / HTTP/1.1\r\nContent-Length: 99999999999999999999999\r\n\r\n",
                Error::ContentLength,
            ),
            (
                "GET / HTTP/1.1\r\nContent-Length: 99999999\r\n\r\n",
                Error::BodyTooLong,
            ),
            (
                "GET / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n",
                Error::Chunked,
            ),
        ] {
            assert_eq!(parse(text.as_bytes()), Err(error), "{text:?}");
        }
        assert_eq!(parse(&[b'a'; MAX_HEAD + 1]), Err(Error::HeadTooLong));
    }

    #[test]
    fn header_limits() {
        let mut request = Request::new("GET", "/", Protocol::Http);
        for _ in 0..MAX_HEADERS {
            request = request.with_header("Name", "value");
        }
        assert!(!request.headers_too_large());
        assert!(request.clone().with_header("x", "y").headers_too_large());
        request.headers.clear();
        assert!(
            request
                .with_header("x", &"y".repeat(1025))
                .headers_too_large()
        );
    }

    #[test]
    fn responses() {
        let text = |response: Response| String::from_utf8(response.encode(Protocol::Rtsp)).unwrap();
        assert_eq!(text(Response::ok()), "RTSP/1.0 200 OK\r\n\r\n");
        assert_eq!(
            text(Response::ok().body("text/plain", b"abc".to_vec())),
            "RTSP/1.0 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 3\r\n\r\nabc"
        );
        assert_eq!(
            text(Response::ok().header("Content-Type", "a/b")),
            "RTSP/1.0 200 OK\r\nContent-Type: a/b\r\nContent-Length: 0\r\n\r\n"
        );
    }

    #[test]
    fn events() {
        let mut buffer = Buffer::default();
        buffer.push(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n\r\nEVENT/1.0 200 OK\r\nContent-Length: 2\r\n\r\nab");
        assert_eq!(buffer.next_event().unwrap().unwrap().0, "HTTP/1.1 200 OK");
        assert_eq!(buffer.next_event().unwrap().unwrap().1, b"ab");
        assert_eq!(buffer.next_event(), Ok(None));
    }

    proptest! {
        #[test]
        fn any_bytes_are_safe(data in proptest::collection::vec(any::<u8>(), 0..2000)) {
            let mut buffer = Buffer::default();
            for chunk in data.chunks(97) {
                buffer.push(chunk);
                if !matches!(buffer.next_request(), Ok(Some(_))) { continue }
            }
        }

        #[test]
        fn round_trip(target in "/[a-z?=/]{0,40}", value in "[ -~]{0,60}",
                      body in proptest::collection::vec(any::<u8>(), 0..300)) {
            let request = Request::new("POST", &target, Protocol::Http)
                .with_header("X-Test", value.trim())
                .with_body(body);
            let mut parsed = parse(&request.encode()).unwrap().unwrap();
            parsed.headers.retain(|(name, _)| name != "Content-Length");
            prop_assert_eq!(parsed, request);
        }
    }
}
