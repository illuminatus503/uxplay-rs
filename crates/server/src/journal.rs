//! What the log says about requests (`-d`): enough to understand what a client does, and nothing
//! about the person. No names, titles, addresses, or locations of videos.

use plist::{Dictionary, Value};
use std::fmt::Write;
use uxplay_protocol::http::Request;
use uxplay_protocol::plists::parse_dictionary;

const MAX_TARGET: usize = 80;

/// The target of a request, without what a location says about the video or the network.
pub fn target(request: &Request) -> String {
    let target = request.target.as_str();
    match target.split_once("://") {
        Some((scheme, _)) if !scheme.contains(['/', '?']) => format!("{scheme}:"),
        Some(_) => {
            let end = target.find('?').unwrap_or(0);
            target.chars().take(end.min(MAX_TARGET)).collect()
        }
        None => target.chars().take(MAX_TARGET).collect(),
    }
}

/// The beginning of a session id, which is a random number.
pub fn session(id: Option<&str>) -> String {
    id.map_or_else(|| "-".into(), |id| id.chars().take(8).collect())
}

fn number_or_flag(value: &Value) -> Option<String> {
    let number = || value.as_signed_integer().map(|n| n.to_string());
    value.as_boolean().map(|b| b.to_string()).or_else(number)
}

fn fields(text: &mut String, dict: &Dictionary, wanted: &[&str]) {
    for name in wanted {
        if let Some(value) = dict.get(name).and_then(number_or_flag) {
            let _ = write!(text, " {name}={value}");
        }
    }
    let known = |key: &&String| !wanted.contains(&key.as_str());
    let others: Vec<&str> = dict
        .keys()
        .filter(known)
        .map(|key| key.as_str())
        .filter(|key| key.len() < 40)
        .take(40)
        .collect();
    if !others.is_empty() {
        let _ = write!(text, " (also: {})", others.join(" "));
    }
}

/// What a `SETUP` or a `TEARDOWN` asks for: the interesting values, and the names of the others.
pub fn streams(request: &Request) -> String {
    let Some(dict) = parse_dictionary(&request.body) else {
        return " without a list".into();
    };
    let mut text = String::new();
    fields(&mut text, &dict, &["isScreenMirroringSession"]);
    let streams = dict.get("streams").and_then(Value::as_array);
    for stream in streams.into_iter().flatten().take(4) {
        text.push_str("; stream:");
        if let Some(stream) = stream.as_dictionary() {
            let wanted = [
                "type",
                "ct",
                "usingScreen",
                "isMedia",
                "sr",
                "spf",
                "audioFormat",
                "latencyMin",
                "latencyMax",
            ];
            fields(&mut text, stream, &wanted);
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use uxplay_protocol::http::Protocol;
    use uxplay_protocol::plists::{dictionary, to_binary};

    #[test]
    fn nothing_personal() {
        let of = |text: &str| target(&Request::new("GET", text, Protocol::Http));
        assert_eq!(of("rtsp://192.0.2.1/123"), "rtsp:");
        assert_eq!(of("/rate?value=1.0"), "/rate?value=1.0");
        assert_eq!(of("/x?url=https://example.invalid/film"), "/x");
        assert_eq!(of(&"a".repeat(500)).len(), MAX_TARGET);
        assert_eq!(session(Some("01234567-89ab")), "01234567");

        let mut request = Request::new("SETUP", "rtsp://192.0.2.1/1", Protocol::Rtsp);
        let stream = dictionary([
            ("type", 96u64.into()),
            ("ct", 2u64.into()),
            ("usingScreen", false.into()),
            ("title", "secret".into()),
        ]);
        request.body = to_binary(dictionary([
            ("name", "secret".into()),
            ("isScreenMirroringSession", true.into()),
            ("streams", Value::Array(vec![Value::Dictionary(stream)])),
        ]));
        assert_eq!(
            streams(&request),
            " isScreenMirroringSession=true (also: name streams); stream: type=96 ct=2 \
             usingScreen=false (also: title)"
        );
    }
}
