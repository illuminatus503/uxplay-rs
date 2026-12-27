//! HLS playlists. The client (YouTube) hands over its playlists one by one; they are filtered,
//! rewritten to point to this server, and stored for the player to download.

use std::fmt::Write;

/// Most media playlists taken from one master playlist.
const MAX_MEDIA_PLAYLISTS: usize = 1000;

/// Tallest video allowed for one codec: up to 30, and up to 60 frames per second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaxHeight {
    pub fps30: u32,
    pub fps60: u32,
}

const UNLIMITED: MaxHeight = MaxHeight {
    fps30: 2160,
    fps60: 2160,
};

/// The `-custom` option: `"AVC:1080,720;HEVC:0;VP9:0;AV1:0"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodecLimits {
    pub avc: MaxHeight,
    pub hevc: MaxHeight,
    pub vp9: MaxHeight,
    pub av1: MaxHeight,
}

impl std::str::FromStr for CodecLimits {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let mut limits = Self {
            avc: UNLIMITED,
            hevc: UNLIMITED,
            vp9: UNLIMITED,
            av1: UNLIMITED,
        };
        for item in text.split(';').map(str::trim).filter(|i| !i.is_empty()) {
            let (codec, heights) = item
                .split_once(':')
                .ok_or_else(|| format!("\"{item}\" is not CODEC:HEIGHT"))?;
            let (fps30, fps60) = heights.split_once(',').unwrap_or((heights, heights));
            let parse = |h: &str| {
                h.trim()
                    .parse()
                    .map_err(|_| format!("invalid height \"{h}\""))
            };
            let max = MaxHeight {
                fps30: parse(fps30)?,
                fps60: parse(fps60)?,
            };
            if max.fps60 > max.fps30 {
                return Err(format!(
                    "\"{item}\": the second height must not exceed the first"
                ));
            }
            match codec.trim() {
                "AVC" => limits.avc = max,
                "HEVC" => limits.hevc = max,
                "VP9" => limits.vp9 = max,
                "AV1" => limits.av1 = max,
                other => return Err(format!("unknown codec \"{other}\"")),
            }
        }
        Ok(limits)
    }
}

/// Languages wanted for the sound and the subtitles, in order of preference.
#[derive(Debug, Clone, Default)]
pub struct Languages {
    /// `-lang`: languages asked for by the user.
    pub audio: Vec<String>,
    /// `-slang`: subtitle languages asked for by the user.
    pub subtitles: Vec<String>,
    /// Languages of the system.
    pub system: Vec<String>,
}

/// One `NAME=value` of an attribute list. The value keeps its quotes.
#[derive(Clone, Copy)]
struct Attribute<'a> {
    name: &'a str,
    raw: &'a str,
}

impl<'a> Attribute<'a> {
    fn value(&self) -> &'a str {
        let raw = self.raw;
        raw.strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(raw)
    }
}

/// Splits an attribute list. `None` if it is malformed.
fn attributes(mut list: &str) -> Option<Vec<Attribute<'_>>> {
    let mut found = Vec::new();
    while !list.is_empty() {
        let (name, rest) = list.split_once('=')?;
        if name.is_empty() || name.contains(',') {
            return None;
        }
        let end = match rest.strip_prefix('"') {
            Some(quoted) => quoted.find('"')? + 2,
            None => rest.find(',').unwrap_or(rest.len()),
        };
        let (raw, after) = rest.split_at_checked(end)?;
        found.push(Attribute { name, raw });
        list = match after.strip_prefix(',') {
            Some(more) => more,
            None if after.is_empty() => after,
            None => return None,
        };
    }
    Some(found)
}

fn attribute<'a>(attributes: &[Attribute<'a>], name: &str) -> Option<&'a str> {
    let found = attributes.iter().find(|a| a.name == name)?;
    Some(found.value()).filter(|v| !v.is_empty())
}

const STREAM_INF: &str = "#EXT-X-STREAM-INF:";
const MEDIA: &str = "#EXT-X-MEDIA:";

/// Whether a video stream is within the limits.
fn playable(info: &str, limits: &CodecLimits) -> bool {
    let attributes = attributes(info).unwrap_or_default();
    let get = |name| attribute(&attributes, name);
    let codec = get("CODECS").unwrap_or_default();
    let max = match codec.get(..4) {
        Some("avc1") => limits.avc,
        Some("hvc1" | "hev1") => limits.hevc,
        Some("vp09") => limits.vp9,
        Some("av01") => limits.av1,
        _ => return false,
    };
    // An upright video of 1080x1920 is as much work as a wide one, and is also called "1080p".
    let height = get("RESOLUTION")
        .and_then(|r| {
            let (width, height) = r.split_once('x')?;
            Some(width.parse::<u32>().ok()?.min(height.parse().ok()?))
        })
        .unwrap_or(0);
    let fps = get("FRAME-RATE")
        .and_then(|f| f.parse::<f32>().ok())
        .unwrap_or_else(|| {
            // Without a frame rate, H.264 level 4.2 or higher suggests 60.
            let level = codec.strip_prefix("avc1.").and_then(|c| c.get(4..6));
            let level = level.and_then(|l| u8::from_str_radix(l, 16).ok());
            if level.is_some_and(|l| l >= 0x2a) {
                60.0
            } else {
                30.0
            }
        });
    let max = if fps <= 30.0 { max.fps30 } else { max.fps60 };
    fps <= 60.0 && height <= max
}

/// Keeps the streams of only one video codec: the one with the tallest picture, or the most
/// widely supported one if several are equal. YouTube uses MPEG-TS segments for some codecs and
/// fMP4 for others, and `hlsdemux2` fails when it adapts from one container to the other.
pub fn single_codec(master: &str) -> String {
    const CODECS: [&[&str]; 4] = [&["avc1", "avc3"], &["hvc1", "hev1"], &["vp09"], &["av01"]];
    // Position in `CODECS` and height of a stream.
    let describe = |info: &str| {
        let attributes = attributes(info)?;
        let codecs = attribute(&attributes, "CODECS")?;
        let known = |c: &str| {
            let name = c.trim().get(..4)?;
            CODECS.iter().position(|names| names.contains(&name))
        };
        let height = attribute(&attributes, "RESOLUTION")
            .and_then(|r| r.split_once('x')?.1.parse::<u32>().ok())
            .unwrap_or(0);
        Some((codecs.split(',').find_map(known)?, height))
    };
    let mut best: Option<(usize, u32)> = None;
    for (codec, height) in master
        .lines()
        .filter_map(|line| describe(line.strip_prefix(STREAM_INF)?))
    {
        if best.is_none_or(|(c, h)| height > h || (height == h && codec < c)) {
            best = Some((codec, height));
        }
    }
    let Some((best, _)) = best else {
        return master.to_owned();
    };
    let mut out = String::with_capacity(master.len());
    let mut skip_uri = false;
    for line in master.lines() {
        if let Some(info) = line.strip_prefix(STREAM_INF) {
            skip_uri = describe(info).is_none_or(|(codec, _)| codec != best);
            if skip_uri {
                continue;
            }
        } else if skip_uri && !line.is_empty() && !line.starts_with('#') {
            skip_uri = false;
            continue;
        }
        let _ = writeln!(out, "{line}");
    }
    out
}

/// Removes from a master playlist the streams and renditions whose playlist is `uri`.
fn without_uri(master: &str, uri: &str) -> String {
    let quoted = format!("\"{uri}\"");
    let mut out = String::with_capacity(master.len());
    let mut lines = master.lines().peekable();
    while let Some(line) = lines.next() {
        if line.starts_with(STREAM_INF) && lines.peek() == Some(&uri) {
            lines.next();
        } else if !(line.starts_with(MEDIA) && line.contains(&quoted)) {
            let _ = writeln!(out, "{line}");
        }
    }
    out
}

/// Removes the streams that exceed the limits from a master playlist.
pub fn filter_codecs(master: &str, limits: &CodecLimits) -> String {
    let mut out = String::with_capacity(master.len());
    let mut lines = master.lines().filter(|line| !line.is_empty());
    while let Some(line) = lines.next() {
        if let Some(info) = line.strip_prefix(STREAM_INF) {
            let Some(uri) = lines.next() else { break };
            if playable(info, limits) {
                let _ = writeln!(out, "{line}\n{uri}");
            }
        } else {
            let _ = writeln!(out, "{line}");
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Audio,
    Subtitles,
}

/// A `#EXT-X-MEDIA` line for sound or subtitles.
struct Rendition<'a> {
    kind: Kind,
    language: Option<&'a str>,
    default: bool,
    autoselect: bool,
    attributes: Vec<Attribute<'a>>,
}

fn rendition(line: &str) -> Option<Rendition<'_>> {
    let attributes = attributes(line.strip_prefix(MEDIA)?)?;
    let get = |name| attribute(&attributes, name);
    let valid = |l: &&str| {
        l.len() <= 35
            && l.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    };
    Some(Rendition {
        kind: match get("TYPE")? {
            "AUDIO" => Kind::Audio,
            "SUBTITLES" => Kind::Subtitles,
            _ => return None,
        },
        language: get("LANGUAGE").filter(valid),
        default: get("DEFAULT") == Some("YES"),
        autoselect: get("AUTOSELECT") != Some("NO"),
        attributes,
    })
}

/// Whether `wanted` ("pt") covers `offered` ("pt", "pt-BR", "PT_br").
fn covers(wanted: &str, offered: &str) -> bool {
    let normal = |b: u8| {
        if b == b'_' {
            b'-'
        } else {
            b.to_ascii_lowercase()
        }
    };
    let (wanted, offered) = (wanted.as_bytes(), offered.as_bytes());
    let same = wanted
        .iter()
        .zip(offered)
        .all(|(a, b)| normal(*a) == normal(*b));
    let next = offered.get(wanted.len()).copied().map(normal);
    !wanted.is_empty() && same && wanted.len() <= offered.len() && matches!(next, None | Some(b'-'))
}

/// First offered language that is covered by a wanted one.
fn exact_match<'a>(wanted: &[String], offered: &[&'a str]) -> Option<&'a str> {
    wanted
        .iter()
        .find_map(|w| offered.iter().copied().find(|o| covers(w, o)))
}

/// Like [`exact_match`], but tries "en-US-ca", then "en-US", then "en".
fn loose_match<'a>(wanted: &[String], offered: &[&'a str]) -> Option<&'a str> {
    wanted.iter().find_map(|tag| {
        let mut tag = tag.as_str();
        loop {
            if let Some(found) = offered.iter().copied().find(|o| covers(tag, o)) {
                return Some(found);
            }
            tag = tag.rsplit_once('-')?.0;
        }
    })
}

/// Keeps one sound and one subtitle language of a master playlist, and marks them so that the
/// player selects the sound, and the subtitles only if they are useful: if the user asked for
/// them, or if the sound is not in a language of the system.
pub fn select_languages(master: &str, wanted: &Languages) -> String {
    let lines: Vec<_> = master.lines().map(|line| (line, rendition(line))).collect();
    let offered = |kind, autoselect: bool| -> Vec<&str> {
        let all = lines.iter().filter_map(|(_, r)| r.as_ref());
        all.filter(|r| r.kind == kind && (r.autoselect || !autoselect))
            .filter_map(|r| r.language)
            .collect()
    };

    let requested = exact_match(&wanted.audio, &offered(Kind::Audio, false));
    let system = || loose_match(&wanted.system, &offered(Kind::Audio, true));
    let known = requested.or_else(system);
    let default = || {
        let all = lines.iter().filter_map(|(_, r)| r.as_ref());
        all.filter(|r| r.kind == Kind::Audio && r.default && r.autoselect)
            .filter_map(|r| r.language)
            .next_back()
    };
    let audio = known.or_else(default);

    let subtitle_wish = if wanted.subtitles.is_empty() {
        &wanted.audio
    } else {
        &wanted.subtitles
    };
    let requested = exact_match(subtitle_wish, &offered(Kind::Subtitles, false));
    let system = || loose_match(&wanted.system, &offered(Kind::Subtitles, true));
    let subtitles = requested.or_else(system);
    let asked_for = requested.is_some() && !wanted.subtitles.is_empty();
    let foreign = known.is_none();
    let show_subtitles = match subtitles {
        Some(_) => asked_for || foreign,
        // None is known, but the sound is not understood either: leave the choice to the player.
        None => foreign && !offered(Kind::Audio, true).is_empty(),
    };

    let mut out = String::with_capacity(master.len());
    for (line, rendition) in &lines {
        let Some(rendition) = rendition else {
            let _ = writeln!(out, "{line}");
            continue;
        };
        let (selected, enabled) = match rendition.kind {
            Kind::Audio => (audio, true),
            Kind::Subtitles => (subtitles, show_subtitles),
        };
        if selected.is_some() && rendition.language.is_some_and(|l| Some(l) != selected) {
            continue;
        }
        out.push_str(MEDIA);
        let keep = |a: &&Attribute<'_>| !matches!(a.name, "DEFAULT" | "AUTOSELECT");
        for attribute in rendition.attributes.iter().filter(keep) {
            let _ = write!(out, "{}={},", attribute.name, attribute.raw);
        }
        let yes = if enabled { "YES" } else { "NO" };
        let _ = writeln!(out, "DEFAULT={yes},AUTOSELECT={yes}");
    }
    out
}

/// Distinct URIs in a master playlist that start with `prefix` and end with "m3u8", in order.
pub fn media_uris(master: &str, prefix: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    if prefix.is_empty() {
        return found;
    }
    for (at, _) in master.match_indices(prefix) {
        let rest = master.get(at..).unwrap_or_default();
        let uri = rest.split(['"', '\n', '\r']).next().unwrap_or_default();
        let Some(end) = uri.find("m3u8") else {
            continue;
        };
        let uri = uri.get(..end + 4).unwrap_or_default();
        if found.len() < MAX_MEDIA_PLAYLISTS && !found.iter().any(|f| f == uri) {
            found.push(uri.to_owned());
        }
    }
    found
}

/// Total duration of a media playlist, in seconds.
pub fn duration(playlist: &str) -> f64 {
    let durations = playlist
        .lines()
        .filter_map(|line| line.strip_prefix("#EXTINF:")?.split(',').next());
    durations
        .filter_map(|d| d.trim().parse::<f64>().ok())
        .filter(|d| d.is_finite() && *d >= 0.0)
        .sum()
}

/// Expands YouTube's `#YT-EXT-CONDENSED-URL` media playlists: a segment "PREFIXa/b/c" stands
/// for "BASE-URI/param0/a/param1/b/param2/c". Other playlists are returned unchanged. `None` if
/// the condensed playlist is malformed.
pub fn expand_condensed(playlist: &str) -> Option<String> {
    const TAG: &str = "#YT-EXT-CONDENSED-URL:";
    let header = playlist
        .lines()
        .take_while(|line| !line.starts_with("#EXTINF"))
        .find_map(|line| line.strip_prefix(TAG));
    let Some(header) = header else {
        return Some(playlist.to_owned());
    };
    let attributes = attributes(header)?;
    let base = attribute(&attributes, "BASE-URI")?;
    let prefix = attribute(&attributes, "PREFIX")?;
    let params: Vec<&str> = attribute(&attributes, "PARAMS")?.split(',').collect();
    // A long header with many short segments must not grow without limit.
    const MAX_LEN: usize = 64 * 1024 * 1024;

    let mut out = String::with_capacity(playlist.len() * 2);
    for line in playlist.lines() {
        if line.starts_with('#') || line.is_empty() {
            out.push_str(line);
        } else {
            let mut values = line.strip_prefix(prefix)?.splitn(params.len(), '/');
            out.push_str(base);
            for param in &params {
                let _ = write!(out, "/{param}/{}", values.next()?);
            }
        }
        out.push('\n');
        if out.len() > MAX_LEN {
            return None;
        }
    }
    Some(out)
}

/// The playlists of one video, collected from the client.
#[derive(Debug, Clone)]
pub struct Playlists {
    /// What the URIs of the client start with.
    remote_prefix: String,
    /// What the URIs of this server start with.
    local_prefix: String,
    master: Option<String>,
    media: Vec<(String, Option<String>)>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    /// Ask the client for this URI.
    Fetch(String),
    /// Everything is here.
    Play,
}

const MASTER_PATH: &str = "/master.m3u8";

impl Playlists {
    /// The player will find the playlists under `local_prefix`. `None` if `location` is not the
    /// URI of a master playlist.
    pub fn new(location: &str, local_prefix: String) -> Option<Self> {
        let (prefix, _) = location.split_once(MASTER_PATH)?;
        (!prefix.is_empty()).then(|| Self {
            remote_prefix: prefix.to_owned(),
            local_prefix,
            master: None,
            media: Vec::new(),
        })
    }

    /// Where the player finds the master playlist.
    pub fn local_location(&self) -> String {
        format!("{}{MASTER_PATH}", self.local_prefix)
    }

    /// Stores what the client sent for `uri`. `None` if it is not a playlist that was asked for.
    pub fn store(
        &mut self,
        uri: &str,
        playlist: &str,
        limits: Option<&CodecLimits>,
        languages: &Languages,
    ) -> Option<Next> {
        if playlist.lines().next()? != "#EXTM3U" {
            return None;
        }
        if uri.contains(MASTER_PATH) {
            let master = match limits {
                Some(limits) => filter_codecs(playlist, limits),
                None => playlist.to_owned(),
            };
            let master = select_languages(&single_codec(&master), languages);
            let uris = media_uris(&master, &self.remote_prefix);
            self.media = uris.into_iter().map(|uri| (uri, None)).collect();
            self.master = Some(master.replace(&self.remote_prefix, &self.local_prefix));
        } else {
            let (_, stored) = self.media.iter_mut().find(|(known, _)| known == uri)?;
            *stored = Some(playlist.to_owned());
        }
        Some(self.next())
    }

    /// Goes on without a playlist that the client could not get. `None` if it is essential.
    pub fn skip(&mut self, uri: &str) -> Option<Next> {
        let local = uri.replace(&self.remote_prefix, &self.local_prefix);
        let master = without_uri(self.master.as_ref()?, &local);
        let before = self.media.len();
        self.media.retain(|(known, _)| known != uri);
        if self.media.len() == before || !master.contains(STREAM_INF) {
            return None;
        }
        self.master = Some(master);
        Some(self.next())
    }

    fn next(&self) -> Next {
        let missing = self.media.iter().find(|(_, playlist)| playlist.is_none());
        missing.map_or(Next::Play, |(uri, _)| Next::Fetch(uri.clone()))
    }

    /// The playlist that the player asks for with `GET path`.
    pub fn get(&self, path: &str) -> Option<String> {
        if path == MASTER_PATH {
            return self.master.clone();
        }
        let matches = |uri: &str| uri.strip_prefix(&self.remote_prefix) == Some(path);
        let (_, playlist) = self.media.iter().find(|(uri, _)| matches(uri))?;
        expand_condensed(playlist.as_ref()?)
    }

    /// Duration of the first media playlist.
    pub fn duration(&self) -> f64 {
        let first = self
            .media
            .first()
            .and_then(|(_, playlist)| playlist.as_ref());
        first.map_or(0.0, |playlist| duration(playlist))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const MASTER: &str = "#EXTM3U\r\n\
#EXT-X-INDEPENDENT-SEGMENTS\n\
#EXT-X-MEDIA:URI=\"mlhls://localhost/a/es/index.m3u8\",TYPE=AUDIO,GROUP-ID=\"234\",LANGUAGE=\"es\",NAME=\"Español, original\",DEFAULT=YES,AUTOSELECT=YES\n\
#EXT-X-MEDIA:URI=\"mlhls://localhost/a/en/index.m3u8\",TYPE=AUDIO,GROUP-ID=\"234\",LANGUAGE=\"en-US\",NAME=\"English\",DEFAULT=NO,AUTOSELECT=YES\n\
#EXT-X-MEDIA:URI=\"mlhls://localhost/s/en/index.m3u8\",TYPE=SUBTITLES,GROUP-ID=\"vtt\",LANGUAGE=\"en\",NAME=\"English\",DEFAULT=NO,AUTOSELECT=YES\n\
#EXT-X-STREAM-INF:BANDWIDTH=1,CODECS=\"avc1.4D401E,mp4a.40.2\",RESOLUTION=640x360,FRAME-RATE=30\n\
mlhls://localhost/v/360/index.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=2,CODECS=\"avc1.64002A\",RESOLUTION=1920x1080,FRAME-RATE=60\n\
mlhls://localhost/v/1080/index.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=3,CODECS=\"vp09.00.51.08\",RESOLUTION=3840x2160,FRAME-RATE=60\n\
mlhls://localhost/v/2160/index.m3u8\n";

    fn languages(audio: &[&str], subtitles: &[&str], system: &[&str]) -> Languages {
        let owned = |list: &[&str]| list.iter().map(|l| (*l).to_owned()).collect();
        Languages {
            audio: owned(audio),
            subtitles: owned(subtitles),
            system: owned(system),
        }
    }

    #[test]
    fn limits() {
        let live: CodecLimits = "AVC:1080;HEVC:0;VP9:0;AV1:0".parse().unwrap();
        let text = filter_codecs(MASTER, &live);
        assert!(text.contains("v/360") && text.contains("v/1080") && !text.contains("v/2160"));
        let low: CodecLimits = "AVC:1080,720;VP9:0".parse().unwrap();
        let text = filter_codecs(MASTER, &low);
        assert!(text.contains("v/360") && !text.contains("v/1080"));
        // Upright.
        let text = filter_codecs(&MASTER.replace("1920x1080", "1080x1920"), &live);
        assert!(text.contains("v/1080"));
        for bad in ["AVC", "AVC:x", "AVC:720,1080", "XYZ:1"] {
            assert!(bad.parse::<CodecLimits>().is_err(), "{bad}");
        }
    }

    #[test]
    fn containers_are_not_mixed() {
        // VP9 is the tallest here, so the H.264 streams, which are MPEG-TS, go.
        let text = single_codec(MASTER);
        assert!(text.contains("v/2160") && !text.contains("v/360") && !text.contains("v/1080"));
        assert_eq!(text.matches(STREAM_INF).count(), 1);
        assert_eq!(text.matches(MEDIA).count(), 3);
        let equal = MASTER.replace("3840x2160", "1920x1080");
        let text = single_codec(&equal);
        assert!(!text.contains("v/2160") && text.contains("v/360") && text.contains("v/1080"));
        assert_eq!(single_codec("#EXTM3U\nx\n"), "#EXTM3U\nx\n");
    }

    #[test]
    fn missing_streams_are_removed() {
        let location = "mlhls://localhost/master.m3u8";
        let wanted = languages(&[], &[], &["es"]);
        let live = "AVC:1080;VP9:0".parse().unwrap();
        let mut lists = Playlists::new(location, "http://localhost:1/7".into()).unwrap();
        assert_eq!(lists.skip(location), None);
        lists.store(location, MASTER, Some(&live), &wanted).unwrap();
        assert!(lists.skip("mlhls://localhost/v/360/index.m3u8").is_some());
        assert!(lists.skip("mlhls://localhost/s/en/index.m3u8").is_some());
        let master = lists.get("/master.m3u8").unwrap();
        assert!(!master.contains("v/360") && !master.contains("SUBTITLES"));
        assert!(master.contains("http://localhost:1/7/v/1080/index.m3u8"));
        // Without the last video there is nothing to play.
        assert_eq!(lists.skip("mlhls://localhost/v/1080/index.m3u8"), None);
    }

    #[test]
    fn language_choice() {
        let audio = |text: &str| text.lines().filter(|l| l.contains("TYPE=AUDIO")).count();
        // Sound in the language of the system: no subtitles.
        let text = select_languages(MASTER, &languages(&[], &[], &["es-ES"]));
        assert_eq!(audio(&text), 1);
        assert!(text.contains("a/es/") && text.contains("NAME=\"Español, original\","));
        assert!(text.contains("NAME=\"English\",DEFAULT=YES") || text.contains("s/en/"));
        // Request.
        let text = select_languages(MASTER, &languages(&["fr", "en"], &[], &["es"]));
        assert!(text.contains("a/en/") && !text.contains("a/es/"));
        assert!(text.contains("LANGUAGE=\"en\",NAME=\"English\",DEFAULT=NO,AUTOSELECT=NO"));
        // Foreign sound: the default, with subtitles only if there are any that are known.
        let text = select_languages(MASTER, &languages(&[], &["en"], &["de"]));
        assert!(text.contains("a/es/"));
        assert!(text.contains("LANGUAGE=\"en\",NAME=\"English\",DEFAULT=YES,AUTOSELECT=YES"));
    }

    #[test]
    fn language_tags() {
        assert!(covers("pt", "pt") && covers("pt", "pt-BR") && covers("pt-BR", "PT_br"));
        assert!(!covers("pt", "ptt") && !covers("pt-BR", "pt") && !covers("", "pt"));
    }

    #[test]
    fn condensed() {
        let text = "#EXTM3U\n#YT-EXT-CONDENSED-URL:BASE-URI=\"https://h/v\",PARAMS=\"sq,goap,mt\",PREFIX=\"s/\"\n\
                    #EXTINF:5.0,\ns/0/x=1/17\n#EXTINF:4.5,\ns/1/x=2/18/more\n#EXT-X-ENDLIST\n";
        let expanded = expand_condensed(text).unwrap();
        assert!(expanded.contains("\nhttps://h/v/sq/0/goap/x=1/mt/17\n"));
        assert!(expanded.contains("\nhttps://h/v/sq/1/goap/x=2/mt/18/more\n#EXT-X-ENDLIST\n"));
        assert_eq!(duration(text), 9.5);
        assert_eq!(
            expand_condensed(&text.replace("s/1/x=2/18/more", "s/1")),
            None
        );
        assert_eq!(expand_condensed(&text.replace("BASE-URI", "BASE")), None);
        assert_eq!(expand_condensed("#EXTM3U\nx\n").unwrap(), "#EXTM3U\nx\n");
    }

    #[test]
    fn collection() {
        let live = "AVC:1080;HEVC:0;VP9:0;AV1:0".parse().unwrap();
        let wanted = languages(&[], &[], &["es"]);
        let location = "mlhls://localhost/master.m3u8";
        let mut lists = Playlists::new(location, "http://localhost:7301".into()).unwrap();
        assert_eq!(lists.get("/master.m3u8"), None);
        let mut next = lists.store(location, MASTER, Some(&live), &wanted).unwrap();
        let mut fetched = Vec::new();
        while let Next::Fetch(uri) = next {
            next = lists
                .store(&uri, "#EXTM3U\n#EXTINF:2,\nx\n", None, &wanted)
                .unwrap();
            fetched.push(uri);
        }
        assert_eq!(fetched.len(), 4);
        let master = lists.get("/master.m3u8").unwrap();
        assert!(master.contains("\nhttp://localhost:7301/v/1080/index.m3u8\n"));
        assert!(!master.contains("mlhls"));
        assert!(lists.get("/v/1080/index.m3u8").is_some());
        assert_eq!(lists.get("/v/2160/index.m3u8"), None);
        assert_eq!(lists.duration(), 2.0);
        assert_eq!(
            lists.store("mlhls://localhost/other", "#EXTM3U\n", None, &wanted),
            None
        );
        assert_eq!(lists.store(location, "<html>", None, &wanted), None);
        assert!(Playlists::new("mlhls://localhost/x", String::new()).is_none());
    }

    proptest! {
        #[test]
        fn any_playlist_is_safe(text in "(#EXT-X-MEDIA:|#EXT-X-STREAM-INF:|#YT-EXT-CONDENSED-URL:|#EXTINF|TYPE=AUDIO|LANGUAGE=|CODECS=\"avc1.é|[A-Z=\",\r\n/:é]){0,60}") {
            let limits = "AVC:1080".parse().unwrap();
            let _ = select_languages(&filter_codecs(&text, &limits), &languages(&["en"], &[], &["é"]));
            let _ = without_uri(&single_codec(&text), "/");
            let _ = expand_condensed(&text);
            let _ = media_uris(&text, "/");
        }
    }
}
