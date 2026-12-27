//! Property lists of the video ("AirPlay streaming") requests.

use crate::http::{Protocol, Request};
use crate::info::XML_TYPE;
use crate::plists::{as_f64, dictionary, parse_dictionary, string, to_xml, uint};
use plist::{Dictionary, Value};

/// Body of `POST /play`.
#[derive(Debug, Clone, PartialEq)]
pub struct Play {
    pub uuid: String,
    pub location: String,
    pub start: f64,
    /// Program that sends the video.
    pub client: Option<String>,
}

impl Play {
    pub fn parse(body: &[u8]) -> Option<Self> {
        Self::from_dictionary(&parse_dictionary(body)?)
    }

    fn from_dictionary(dict: &Dictionary) -> Option<Self> {
        let start = dict.get("Start-Position-Seconds").and_then(as_f64);
        Some(Self {
            uuid: string(dict, "uuid")?.to_owned(),
            location: string(dict, "Content-Location")?.to_owned(),
            start: start.filter(|s| s.is_finite() && *s >= 0.0).unwrap_or(0.0),
            client: string(dict, "clientProcName").map(str::to_owned),
        })
    }
}

/// Body of `POST /action`.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Stop showing this video, which may be asked for again.
    Remove {
        uuid: String,
    },
    /// Play another video, after the current one if there is one.
    Insert(Play),
    /// The playlist that was asked for with [`request`].
    Playlist {
        uri: String,
        text: String,
    },
    /// The client could not get the playlist.
    Failed {
        uri: String,
        status: u32,
    },
    Unknown(String),
}

impl Action {
    pub fn parse(body: &[u8]) -> Option<Self> {
        let dict = parse_dictionary(body)?;
        let params = dict.get("params")?.as_dictionary()?;
        Some(match string(&dict, "type")? {
            "playlistRemove" => {
                let item = params.get("item")?.as_dictionary()?;
                Self::Remove {
                    uuid: string(item, "uuid")?.to_owned(),
                }
            }
            "playlistInsert" => {
                let item = params.get("item")?.as_dictionary()?;
                Self::Insert(Play::from_dictionary(item)?)
            }
            "unhandledURLResponse" => {
                let uri = string(params, "FCUP_Response_URL")?.to_owned();
                let status = uint(params, "FCUP_Response_StatusCode").unwrap_or(0);
                let data = params.get("FCUP_Response_Data").and_then(Value::as_data);
                match data {
                    Some(data) if status < 400 => Self::Playlist {
                        uri,
                        text: String::from_utf8_lossy(data).into_owned(),
                    },
                    _ => Self::Failed { uri, status },
                }
            }
            other => Self::Unknown(other.to_owned()),
        })
    }
}

/// Request for a playlist, sent to the client over the reversed connection.
pub fn request(uri: &str, session_id: &str, request_id: u64) -> Vec<u8> {
    // Values that a real Apple TV sends.
    const USER_AGENT: &str =
        "AppleCoreMedia/1.0.0.11B554a (Apple TV; U; CPU OS 7_0_4 like Mac OS X; en_us";
    let headers = dictionary([
        ("X-Playback-Session-Id", session_id.into()),
        ("User-Agent", USER_AGENT.into()),
    ]);
    let request = dictionary([
        ("FCUP_Response_ClientInfo", 1u64.into()),
        ("FCUP_Response_ClientRef", 40_030_004u64.into()),
        ("FCUP_Response_RequestID", request_id.into()),
        ("FCUP_Response_URL", uri.into()),
        ("sessionID", 1u64.into()),
        ("FCUP_Response_Headers", Value::Dictionary(headers)),
    ]);
    let body = dictionary([
        ("sessionID", 1u64.into()),
        ("type", "unhandledURLRequest".into()),
        ("request", Value::Dictionary(request)),
    ]);
    event(session_id, body)
}

fn event(session_id: &str, body: Dictionary) -> Vec<u8> {
    Request::new("POST", "/event", Protocol::Http)
        .with_header("X-Apple-Session-ID", session_id)
        .with_header("Content-Type", XML_TYPE)
        .with_body(to_xml(body))
        .encode()
}

/// Request that tells the client the state of a video: "loading", "playing" or "paused". The
/// button for play and pause of the YouTube app follows it. A video that plays has its duration
/// and position here.
pub fn state(
    name: &str,
    uuid: &str,
    session_id: &str,
    number: u64,
    clock: Option<(f64, f64)>,
) -> Vec<u8> {
    let mut params = dictionary([("uuid", uuid.into())]);
    if let Some((duration, position)) = clock.filter(|(duration, _)| *duration > 0.0) {
        let all = || {
            let range = [
                ("start", Value::Real(0.0)),
                ("duration", Value::Real(duration)),
            ];
            Value::Array(vec![Value::Dictionary(dictionary(range))])
        };
        params.extend(dictionary([
            ("duration", Value::Real(duration)),
            ("position", Value::Real(position.clamp(0.0, duration))),
            ("rate", Value::Real(1.0)),
            ("readyToPlay", true.into()),
            ("stallCount", 0u64.into()),
            ("playbackBufferEmpty", false.into()),
            ("playbackBufferFull", true.into()),
            ("playbackLikelyToKeepUp", true.into()),
            ("loadedTimeRanges", all()),
            ("seekableTimeRanges", all()),
        ]));
    }
    let body = dictionary([
        ("category", "video".into()),
        ("sessionID", number.into()),
        ("state", name.into()),
        ("params", Value::Dictionary(params)),
    ]);
    event(session_id, body)
}

/// Requests that tell the client that a video played to its end. Without them the YouTube app
/// waits for ever after an advertisement. `number` is another one for each video. The sequence
/// is the one of java-airplay, which UxPlay's pull request #659 tried with an iPhone.
pub fn ended(uuid: &str, session_id: &str, number: u64) -> Vec<Vec<u8>> {
    let state = |state: &str, reason: Option<&str>| {
        let params = dictionary([("uuid", uuid.into())]);
        let mut body = dictionary([
            ("category", "video".into()),
            ("sessionID", number.into()),
            ("state", state.into()),
            ("params", Value::Dictionary(params)),
        ]);
        if let Some(reason) = reason {
            body.insert("reason".into(), reason.into());
        }
        event(session_id, body)
    };
    let typed = |kind: &str, session: Value, uuid: Option<&str>| {
        let mut body = dictionary([
            ("category", "video".into()),
            ("sessionID", session),
            ("type", kind.into()),
        ]);
        if let Some(uuid) = uuid {
            body.insert("uuid".into(), uuid.into());
        }
        event(session_id, body)
    };
    vec![
        state("loading", None),
        typed("itemPlayedToEnd", number.into(), Some(uuid)),
        state("stopped", Some("ended")),
        typed("itemRemoved", session_id.into(), Some(uuid)),
        typed("currentItemChanged", number.into(), None),
        state("stopped", None),
    ]
}

/// State of a video, in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Playback {
    pub duration: f64,
    pub position: f64,
    pub rate: f64,
    pub ready: bool,
    pub buffer_empty: bool,
    pub buffer_full: bool,
    /// Start and duration of the part to which the client can move.
    pub seekable: (f64, f64),
}

/// Body of the answer to `GET /playback-info`.
pub fn playback_info(state: &Playback) -> Vec<u8> {
    let range = |start: f64, duration: f64| {
        let range = dictionary([
            ("duration", Value::Real(duration)),
            ("start", Value::Real(start)),
        ]);
        Value::Array(vec![Value::Dictionary(range)])
    };
    let flag = |yes: bool| Value::from(u64::from(yes));
    let ahead = (state.duration - state.position).max(0.0);
    to_xml(dictionary([
        ("duration", Value::Real(state.duration)),
        ("position", Value::Real(state.position)),
        ("rate", Value::Real(state.rate)),
        ("readyToPlay", flag(state.ready)),
        ("playbackBufferEmpty", flag(state.buffer_empty)),
        ("playbackBufferFull", flag(state.buffer_full)),
        ("playbackLikelyToKeepUp", flag(true)),
        ("loadedTimeRanges", range(state.position, ahead)),
        (
            "seekableTimeRanges",
            range(state.seekable.0, state.seekable.1),
        ),
    ]))
}

/// Body that says that a property was accepted.
pub fn no_error() -> Vec<u8> {
    to_xml(dictionary([("errorCode", 0u64.into())]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plists::to_binary;

    #[test]
    fn play() {
        let body = to_binary(dictionary([
            ("uuid", "u".into()),
            ("Content-Location", "mlhls://localhost/master.m3u8".into()),
            ("Start-Position-Seconds", Value::Real(12.5)),
        ]));
        let play = Play::parse(&body).unwrap();
        assert_eq!((play.uuid.as_str(), play.start), ("u", 12.5));
        assert_eq!(Play::parse(b"nonsense"), None);
        assert_eq!(
            Play::parse(&to_binary(dictionary([("uuid", "u".into())]))),
            None
        );
    }

    #[test]
    fn actions() {
        let action = |kind: &str, params| {
            let params = Value::Dictionary(params);
            Action::parse(&to_binary(dictionary([
                ("type", kind.into()),
                ("params", params),
            ])))
        };
        let response = |status: u64| {
            dictionary([
                ("FCUP_Response_URL", "x".into()),
                ("FCUP_Response_StatusCode", status.into()),
                ("FCUP_Response_Data", Value::Data(b"#EXTM3U".to_vec())),
            ])
        };
        let (uri, text) = ("x".to_owned(), "#EXTM3U".to_owned());
        let playlist = Action::Playlist { uri, text };
        assert_eq!(action("unhandledURLResponse", response(0)), Some(playlist));
        let failed = action("unhandledURLResponse", response(404));
        assert!(matches!(failed, Some(Action::Failed { status: 404, .. })));
        let item = Value::Dictionary(dictionary([("uuid", "u".into())]));
        let removed = action("playlistRemove", dictionary([("item", item)]));
        assert_eq!(removed, Some(Action::Remove { uuid: "u".into() }));
        assert_eq!(action("playlistRemove", dictionary([])), None);
    }

    #[test]
    fn requests() {
        let text = String::from_utf8(request("mlhls://localhost/a&b", "S-1", 3)).unwrap();
        assert!(text.starts_with("POST /event HTTP/1.1\r\nX-Apple-Session-ID: S-1\r\n"));
        assert!(text.contains("<string>mlhls://localhost/a&amp;b</string>"));
        let state = Playback {
            duration: 10.0,
            position: 4.0,
            ..Playback::default()
        };
        let text = String::from_utf8(playback_info(&state)).unwrap();
        assert!(text.contains("<real>6</real>") || text.contains("<real>6.0</real>"));
    }
}
