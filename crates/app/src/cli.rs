//! The command line and the startup file, compatible with those of UxPlay.

use std::path::PathBuf;
use std::time::Duration;
use uxplay_media::{Options as Media, VolumeRange};
use uxplay_protocol::hls::CodecLimits;
use uxplay_protocol::service::DeviceId;
use uxplay_server::dump::Target;
use uxplay_server::session::Auth;

pub const HELP: &str = "\
uxplay-rs: AirPlay receiver for screen mirroring, music and YouTube videos.
Usage: uxplay-rs [options]    (they are those of UxPlay)

Name and network
  -n NAME          name of the receiver (default: UxPlay)
  -nh              do not add \"@hostname\" to the name
  -m [MAC]         device id, needed for several receivers on one computer; random without MAC
  -p [N]           ports N, N+1, N+2, or N1,N2,N3; without N, the traditional ones
  -p tcp N, -p udp N   the same for only one protocol
  -nohold          a new client replaces the one that is connected
  -reset N         end the session after N seconds of silence (default 15, 0 = never)
  -restrict [no]   accept only the clients given with -allow
  -allow ID, -block ID   accept or reject a client by its device id
Access
  -pin [NNNN]      the client must type a PIN the first time (random if it is not given)
  -reg [FILE]      remember the clients that typed it (default: ~/.uxplay.register)
  -key [FILE]      keep the key of the receiver in a file (default: ~/.uxplay.pem)
  -pw [PASSWORD]   the client must type a password each time (random if it is not given)
Picture
  -s WxH[@R]       size and refresh rate to ask for (default 1920x1080@60)
  -fps N           most frames per second (default 30)
  -o               say that the screen is overscanned
  -h265            accept H.265 (4K)
  -fs              full screen
  -vs SINK         GStreamer video sink with its options; 0 for no picture
  -vp, -vd, -vc    GStreamer parser, decoder and converter
  -avdec, -v4l2    decode in software, or with Video4Linux2
  -bt709           fix the colours of some Video4Linux2 decoders
  -srgb [no]       full colour range (on by default)
  -f H|V|I         flip horizontally, vertically or both; -r L|R rotate
  -nc [no]         keep the window after the client leaves
  -nofreeze        accepted; the picture never stays frozen after a client is lost
  -scrsv 0|1|2     keep the screen on: never, while there is video, always
  -vrtp PIPELINE   send the H.264 stream on instead of showing it
Sound
  -as SINK         GStreamer audio sink with its options; 0 (or -a) for no sound
  -vsync [MS|no]   synchronise the mirror and its sound, with an optional delay of the sound
  -async [MS|no]   the same for music (off by default)
  -al SECONDS      latency that is announced for music (default 0.25)
  -db LOW[:HIGH]   range of the volume control in decibels (default -30:0)
  -taper           half of the volume control sounds half as loud
  -vol 0.0-1.0     initial volume
  -ca [FILE]       show the cover of the music, or write it to a file
  -md FILE         write the description of the music to a file
  -dacp [FILE]     write the data for remote control to a file (default: ~/.uxplay.dacp)
  -artp PIPELINE   send the sound on instead of playing it
To study what a client sends
  -vdmp [N] [FILE] write the pictures of the mirror to FILE.h264 (default: videodump); with N, a
                   new FILE.1.h264, FILE.2.h264... for each change of format, of N pictures
  -admp [N] [FILE] write the sound to FILE.1.aac or .alac (default: audiodump), at most N packets
  -FPSdata         show what the client says about its own work
YouTube and other videos
  -hls [2|3]       accept videos, and the version of playbin that plays them
  -custom LIMITS   greatest height for each codec, like \"AVC:1080;HEVC:0;VP9:0;AV1:0\"
  -rpi MODEL       limits for a Raspberry Pi: 3, 30, 4, 40, 5, 50 (0 at the end: cooled)
  -lang, -slang LIST   preferred languages for sound and subtitles, like \"es:en\"
Other
  -ble [FILE]      write the file for uxplay-beacon.py (default: ~/.uxplay.ble)
  -rc FILE         startup file (default: $UXPLAYRC, ~/.uxplayrc, ~/.config/uxplayrc)
  -d [1]           debug messages (1: fewer)
  -v, -h           version, this help

Not supported: -mp4; and -p2p, which only exists on macOS
";

/// Everything that can be configured.
#[derive(Debug, Clone)]
pub struct Settings {
    pub name: String,
    pub add_hostname: bool,
    pub mac: Mac,
    pub tcp: [u16; 3],
    pub udp: [u16; 3],
    pub takeover: bool,
    pub timeout: Option<Duration>,
    pub restrict: bool,
    pub allowed: Vec<String>,
    pub blocked: Vec<String>,
    pub auth: Auth,
    pub register: Option<Location>,
    pub key: Option<Location>,
    pub size: Option<(u16, u16)>,
    pub refresh_rate: u16,
    pub max_fps: u16,
    pub overscanned: bool,
    pub h265: bool,
    pub bt709: bool,
    pub srgb: bool,
    pub flip: Option<Flip>,
    pub rotate: Option<Rotate>,
    pub screensaver: ScreenSaver,
    pub audio_latency: Duration,
    /// In the client's units.
    pub volume: f64,
    pub dacp: Option<Location>,
    pub ble: Option<Location>,
    pub hls: bool,
    pub limits: Option<Limits>,
    pub languages: Vec<String>,
    pub subtitles: Vec<String>,
    pub log: Log,
    pub video_dump: Option<Target>,
    pub audio_dump: Option<Target>,
    pub statistics: bool,
    pub media: Media,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mac {
    System,
    Random,
    Given(DeviceId),
}

/// A file, or the usual one for its purpose in the home directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    Default,
    File(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flip {
    Horizontal,
    Vertical,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rotate {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenSaver {
    Normal,
    OffWhileVideo,
    AlwaysOff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Log {
    Info,
    Debug,
    Trace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limits {
    Given(CodecLimits),
    /// Model of Raspberry Pi, and whether it is cooled.
    RaspberryPi(u8, bool),
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            name: "UxPlay".into(),
            add_hostname: true,
            mac: Mac::System,
            tcp: [0; 3],
            udp: [0; 3],
            takeover: false,
            timeout: Some(Duration::from_secs(15)),
            restrict: false,
            allowed: Vec::new(),
            blocked: Vec::new(),
            auth: Auth::Open,
            register: None,
            key: None,
            size: None,
            refresh_rate: 60,
            max_fps: 30,
            overscanned: false,
            h265: false,
            bt709: false,
            srgb: true,
            flip: None,
            rotate: None,
            screensaver: ScreenSaver::Normal,
            audio_latency: Duration::from_millis(250),
            volume: 0.0,
            dacp: None,
            ble: None,
            hls: false,
            limits: None,
            languages: Vec::new(),
            subtitles: Vec::new(),
            log: Log::Info,
            video_dump: None,
            audio_dump: None,
            statistics: false,
            media: Media::default(),
        }
    }
}

/// What the command line asks for.
#[derive(Debug)]
pub enum Request {
    Run(Box<Settings>),
    Help,
    Version,
}

struct Args<'a> {
    rest: std::slice::Iter<'a, String>,
}

impl<'a> Args<'a> {
    /// Value that may be left out: anything that does not look like an option.
    fn optional(&mut self) -> Option<&'a str> {
        let next = self.rest.as_slice().first()?;
        if next.starts_with('-') {
            return None;
        }
        self.rest.next().map(String::as_str)
    }

    fn required(&mut self, option: &str) -> Result<&'a str, String> {
        self.optional()
            .ok_or_else(|| format!("option {option} needs a value"))
    }

    /// Value that may begin with a minus sign, if it is accepted by `parse`.
    fn number<T>(&mut self, parse: impl Fn(&str) -> Option<T>) -> Option<T> {
        let value = parse(self.rest.as_slice().first()?)?;
        self.rest.next();
        Some(value)
    }

    /// `[N] [FILE]`
    fn dump(&mut self, option: &str, usual: &str) -> Result<Target, String> {
        let limit = self.number(|text| text.parse::<u32>().ok());
        if limit == Some(0) {
            return Err(format!("option {option} needs a number above 0"));
        }
        let name = self.optional().unwrap_or(usual).into();
        Ok(Target { name, limit })
    }

    /// Whether the option is switched on: "no" after it switches it off.
    fn switch(&mut self) -> bool {
        self.number(|text| (text == "no").then_some(())).is_none()
    }

    fn location(&mut self) -> Location {
        self.optional()
            .map_or(Location::Default, |file| Location::File(file.into()))
    }
}

/// Parses the arguments after those of the startup file, which they override.
pub fn parse(startup: &[String], arguments: &[String]) -> Result<Request, String> {
    let mut settings = Settings::default();
    for list in [startup, arguments] {
        let mut args = Args { rest: list.iter() };
        while let Some(option) = args.rest.next() {
            match option.as_str() {
                "-h" | "-help" | "--help" | "-?" => return Ok(Request::Help),
                "-v" | "--version" => return Ok(Request::Version),
                _ => settings.option(option, &mut args)?,
            }
        }
    }
    Ok(Request::Run(Box::new(settings)))
}

impl Settings {
    fn option(&mut self, option: &str, args: &mut Args<'_>) -> Result<(), String> {
        let invalid = |value: &str, wanted: &str| {
            format!("invalid value \"{value}\" for option {option}: {wanted}")
        };
        let media = &mut self.media;
        match option {
            "-rc" => {
                // Read before the others.
                args.required(option)?;
            }
            "-n" => self.name = args.required(option)?.to_owned(),
            "-nh" => self.add_hostname = false,
            "-m" => {
                self.mac = match args.optional() {
                    None => Mac::Random,
                    Some(text) => Mac::Given(
                        text.parse()
                            .map_err(|()| invalid(text, "it must be like 02:00:5e:10:20:30"))?,
                    ),
                };
            }
            "-p" => self.ports(option, args)?,
            "-nohold" => self.takeover = true,
            "-reset" => {
                let text = args.required(option)?;
                let seconds: u64 = text
                    .parse()
                    .map_err(|_| invalid(text, "a time in seconds"))?;
                self.timeout = (seconds > 0).then(|| Duration::from_secs(seconds));
            }
            "-restrict" => self.restrict = args.switch(),
            "-allow" => self.allowed.push(args.required(option)?.to_owned()),
            "-block" => self.blocked.push(args.required(option)?.to_owned()),
            "-pin" => {
                let pin = args.optional().map(|text| {
                    let number = text.parse::<u16>().ok().filter(|n| *n <= 9999);
                    number
                        .map(|n| format!("{n:04}"))
                        .ok_or_else(|| invalid(text, "four digits"))
                });
                self.auth = Auth::Pin(pin.transpose()?);
            }
            "-pw" => {
                let password = args.optional();
                if let Some(short) = password.filter(|p| p.len() < 4) {
                    return Err(invalid(short, "at least 4 characters"));
                }
                self.auth = Auth::Password(password.map(str::to_owned));
            }
            "-reg" => self.register = Some(args.location()),
            "-key" => self.key = Some(args.location()),
            "-s" => {
                let text = args.required(option)?;
                let (size, rate) = text.split_once('@').unwrap_or((text, "60"));
                let size = size.split_once('x').and_then(|(width, height)| {
                    let side = |s: &str| s.parse::<u16>().ok().filter(|n| (1..=9999).contains(n));
                    side(width).zip(side(height))
                });
                let rate = rate.parse::<u16>().ok().filter(|r| (1..=255).contains(r));
                let (Some(size), Some(rate)) = (size, rate) else {
                    return Err(invalid(text, "it must be like 1920x1080 or 1920x1080@60"));
                };
                (self.size, self.refresh_rate) = (Some(size), rate);
            }
            "-fps" => {
                let text = args.required(option)?;
                let fps = text.parse().ok().filter(|n| (1..=255).contains(n));
                self.max_fps = fps.ok_or_else(|| invalid(text, "a number from 1 to 255"))?;
            }
            "-o" => self.overscanned = true,
            "-h265" => self.h265 = true,
            "-fs" => media.fullscreen = true,
            "-vs" => {
                let sink = args.required(option)?;
                media.video_sink = (sink != "0").then(|| sink.to_owned());
            }
            "-vp" => media.parser = args.required(option)?.to_owned(),
            "-vd" => media.decoder = args.required(option)?.to_owned(),
            "-vc" => media.converter = args.required(option)?.to_owned(),
            "-avdec" => {
                media.parser = "h264parse".into();
                media.decoder = "avdec_h264".into();
                media.converter = "videoconvert".into();
            }
            "-v4l2" => {
                media.decoder = "v4l2h264dec".into();
                media.converter = "v4l2convert".into();
            }
            "-bt709" => self.bt709 = true,
            "-srgb" => self.srgb = args.switch(),
            "-f" => {
                self.flip = Some(match args.required(option)? {
                    "H" => Flip::Horizontal,
                    "V" => Flip::Vertical,
                    "I" => Flip::Both,
                    other => return Err(invalid(other, "H, V or I")),
                });
            }
            "-r" => {
                self.rotate = Some(match args.required(option)? {
                    "L" => Rotate::Left,
                    "R" => Rotate::Right,
                    other => return Err(invalid(other, "L or R")),
                });
            }
            "-nc" => media.keep_window = args.switch(),
            // This is always so: see the help.
            "-nofreeze" => {}
            "-scrsv" => {
                self.screensaver = match args.required(option)? {
                    "0" => ScreenSaver::Normal,
                    "1" => ScreenSaver::OffWhileVideo,
                    "2" => ScreenSaver::AlwaysOff,
                    other => return Err(invalid(other, "0, 1 or 2")),
                };
            }
            "-vrtp" => media.video_rtp = Some(args.required(option)?.to_owned()),
            "-artp" => media.audio_rtp = Some(args.required(option)?.to_owned()),
            "-as" => {
                let sink = args.required(option)?;
                media.audio_sink = (sink != "0").then(|| sink.to_owned());
            }
            "-a" => media.audio_sink = None,
            "-vsync" => (media.sync_mirror, media.mirror_sound_delay) = delay(option, args)?,
            "-async" => (media.sync_music, media.music_delay) = delay(option, args)?,
            "-al" => {
                let text = args.required(option)?;
                let seconds = text.parse().ok().filter(|s| (0.0..=10.0).contains(s));
                let seconds = seconds.ok_or_else(|| invalid(text, "seconds, from 0 to 10"))?;
                self.audio_latency = Duration::from_secs_f64(seconds);
            }
            "-db" => {
                let range = args.number(|text| {
                    let (low, high) = text.split_once(':').unwrap_or((text, "0"));
                    let number = |t: &str| t.parse::<f64>().ok().filter(|n| n.is_finite());
                    let (low, high) = (number(low)?, number(high)?);
                    (low < 0.0 && low < high).then_some((low, high))
                });
                let (low, high) = range.ok_or_else(|| {
                    format!("option {option} needs LOW or LOW:HIGH, with LOW below 0")
                })?;
                media.volume = VolumeRange {
                    low,
                    high,
                    ..media.volume
                };
            }
            "-taper" => media.volume.taper = true,
            "-vol" => {
                let text = args.required(option)?;
                let volume = text.parse().ok().filter(|v| (0.0..=1.0).contains(v));
                let volume: f64 =
                    volume.ok_or_else(|| invalid(text, "a number from 0.0 to 1.0"))?;
                self.volume = if volume == 0.0 {
                    -144.0
                } else {
                    30.0 * volume - 30.0
                };
            }
            "-ca" => match args.optional() {
                Some(file) => media.cover_file = Some(file.into()),
                None => media.show_cover = true,
            },
            "-md" => media.metadata_file = Some(args.required(option)?.into()),
            "-dacp" => self.dacp = Some(args.location()),
            "-ble" => {
                self.ble = Some(args.location());
                if self.ble == Some(Location::File("off".into())) {
                    self.ble = None;
                }
            }
            "-hls" => {
                self.hls = true;
                media.playbin = match args.optional() {
                    None | Some("3") => 3,
                    Some("2") => 2,
                    Some(other) => return Err(invalid(other, "2 or 3")),
                };
            }
            "-custom" => {
                let text = args.required(option)?;
                let limits = text.parse().map_err(|e: String| invalid(text, &e))?;
                self.limits = Some(Limits::Given(limits));
            }
            "-rpi" => {
                self.limits = Some(match args.required(option)? {
                    "3" => Limits::RaspberryPi(3, false),
                    "30" => Limits::RaspberryPi(3, true),
                    "4" => Limits::RaspberryPi(4, false),
                    "40" => Limits::RaspberryPi(4, true),
                    "5" => Limits::RaspberryPi(5, false),
                    "50" => Limits::RaspberryPi(5, true),
                    other => return Err(invalid(other, "3, 30, 4, 40, 5 or 50")),
                });
            }
            "-lang" => self.languages = languages(args.optional().unwrap_or_default()),
            "-slang" => self.subtitles = languages(args.optional().unwrap_or_default()),
            "-d" => {
                self.log = match args.optional() {
                    None => Log::Trace,
                    Some("1") => Log::Debug,
                    Some(other) => return Err(invalid(other, "1 or nothing")),
                };
            }
            "-vdmp" => self.video_dump = Some(args.dump(option, "videodump")?),
            "-admp" => self.audio_dump = Some(args.dump(option, "audiodump")?),
            "-FPSdata" => self.statistics = true,
            "-p2p" => return Err("option -p2p only exists on macOS, also in UxPlay".into()),
            "-mp4" => {
                return Err(format!(
                    "option {option} of UxPlay is not available in this version"
                ));
            }
            "-t" => return Err("option -t does not exist any more".into()),
            _ => return Err(format!("unknown option {option} (see -h)")),
        }
        Ok(())
    }

    fn ports(&mut self, option: &str, args: &mut Args<'_>) -> Result<(), String> {
        let Some(first) = args.optional() else {
            self.tcp = [7100, 7000, 7001];
            self.udp = [7011, 6001, 6000];
            return Ok(());
        };
        let parse = |text: &str| {
            let numbers: Option<Vec<u16>> = text
                .split(',')
                .map(|n| n.trim().parse().ok().filter(|p| *p >= 1024))
                .collect();
            let next = |port: u16| port.checked_add(1);
            let ports = match numbers.as_deref() {
                Some([a]) => next(*a).and_then(|b| Some([*a, b, next(b)?])),
                Some([a, b]) => next(*b).map(|c| [*a, *b, c]),
                Some([a, b, c]) => Some([*a, *b, *c]),
                _ => None,
            };
            ports
                .filter(|[a, b, c]| a != b && b != c && a != c)
                .ok_or_else(|| format!("invalid ports \"{text}\": N, N1,N2 or N1,N2,N3 from 1024"))
        };
        match first {
            "tcp" => self.tcp = parse(args.required(option)?)?,
            "udp" => self.udp = parse(args.required(option)?)?,
            ports => {
                self.tcp = parse(ports)?;
                self.udp = self.tcp;
            }
        }
        Ok(())
    }

    /// `videoflip` direction for the options -f and -r.
    pub fn direction(&self) -> Option<&'static str> {
        Some(match (self.flip, self.rotate) {
            (None, None) => return None,
            (None, Some(Rotate::Left)) => "90l",
            (None, Some(Rotate::Right)) => "90r",
            (Some(Flip::Both), None) => "180",
            (Some(Flip::Both), Some(Rotate::Left)) => "90r",
            (Some(Flip::Both), Some(Rotate::Right)) => "90l",
            (Some(Flip::Horizontal), None) => "horiz",
            (Some(Flip::Vertical), None) => "vert",
            (Some(Flip::Horizontal), Some(Rotate::Left))
            | (Some(Flip::Vertical), Some(Rotate::Right)) => "ul-lr",
            (Some(Flip::Horizontal), Some(Rotate::Right))
            | (Some(Flip::Vertical), Some(Rotate::Left)) => "ur-ll",
        })
    }

    /// The parts of the pipelines, with the changes that other options ask for.
    pub fn media(&self, name: &str) -> Media {
        let mut media = self.media.clone();
        name.clone_into(&mut media.title);
        media.flip = self.direction();
        if self.bt709 {
            media.parser += " ! capssetter caps=\"video/x-h264, colorimetry=bt709\"";
        }
        if self.srgb {
            let converter = &media.converter;
            media.converter =
                format!("{converter} ! video/x-raw,colorimetry=sRGB,format=RGBx ! {converter}");
        }
        if media.fullscreen
            && let Some(sink) = &mut media.video_sink
        {
            match sink.split_whitespace().next() {
                Some("waylandsink" | "vaapisink") => *sink += " fullscreen=true",
                Some("kmssink") => *sink += " force-modesetting=true",
                Some("ximagesink" | "xvimagesink") | None => {}
                Some(other) => tracing::warn!("-fs has no effect on {other}"),
            }
        }
        media
    }
}

/// Value of -vsync and -async: whether to synchronise, and the delay in nanoseconds.
fn delay(option: &str, args: &mut Args<'_>) -> Result<(bool, i64), String> {
    if !args.switch() {
        return Ok((false, 0));
    }
    let Some(ms) = args.number(|text| text.parse::<f64>().ok()) else {
        return Ok((true, 0));
    };
    if ms.abs() >= 1000.0 || ms.is_nan() {
        return Err(format!("the delay of {option} must be below 1000 ms"));
    }
    Ok((true, (ms * 1e6) as i64))
}

/// Splits "es:pt-BR".
fn languages(list: &str) -> Vec<String> {
    list.split(':')
        .map(|item| item.replace(' ', ""))
        .filter(|item| !item.is_empty())
        .collect()
}

/// Languages of the system, from its environment. There may be none.
pub fn system_languages(variable: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let set = |name: &str| variable(name).filter(|value| !value.is_empty());
    let list = set("LANGUAGE").unwrap_or_else(|| {
        let names = ["LC_ALL", "LC_MESSAGES", "LANG"];
        names.into_iter().find_map(set).unwrap_or_default()
    });
    let clean = |tag: String| {
        let tag = tag.split(['.', '@']).next().unwrap_or_default();
        tag.replace('_', "-")
    };
    let mut tags: Vec<String> = languages(&list).into_iter().map(clean).collect();
    tags.retain(|tag| !tag.is_empty() && tag != "C" && tag != "POSIX");
    tags
}

/// Arguments in a startup file: one option per line, without its first dash.
pub fn startup_arguments(text: &str) -> Vec<String> {
    let mut arguments = Vec::new();
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        for (i, word) in words(line).into_iter().enumerate() {
            arguments.push(if i == 0 { format!("-{word}") } else { word });
        }
    }
    arguments
}

/// Splits a line at spaces, except between quotes.
fn words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut rest = line.trim();
    while let Some(first) = rest.chars().next() {
        let quoted = rest.strip_prefix(['"', '\'']).and_then(|inner| {
            // The quote that ends a word has a space, or nothing, after it.
            let ends = |(at, _): &(usize, &str)| {
                let after = inner.get(at + 1..).unwrap_or_default();
                let escaped = inner.get(..*at).is_some_and(|b| b.ends_with('\\'));
                !escaped && (after.is_empty() || after.starts_with(' '))
            };
            let (end, _) = inner.match_indices(first).find(ends)?;
            Some((inner.get(..end)?, inner.get(end + 1..)?))
        });
        let (word, after) = quoted.unwrap_or_else(|| rest.split_once(' ').unwrap_or((rest, "")));
        if !word.is_empty() {
            words.push(word.to_owned());
        }
        rest = after.trim_start();
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(line: &[&str]) -> Result<Settings, String> {
        let arguments: Vec<String> = line.iter().map(|s| (*s).to_owned()).collect();
        match parse(&[], &arguments)? {
            Request::Run(settings) => Ok(*settings),
            other => Err(format!("{other:?}")),
        }
    }

    /// The command line that is in use on a real installation.
    #[test]
    fn living_room() {
        let settings = run(&[
            "-n",
            "Sala",
            "-nh",
            "-p",
            "7000",
            "-vc",
            "videoconvert n-threads=2 ! video/x-raw,format=I420,colorimetry=bt709",
            "-srgb",
            "no",
            "-vs",
            "xvimagesink",
            "-fs",
            "-vsync",
            "no",
            "-hls",
            "-custom",
            "AVC:1080;HEVC:0;VP9:0;AV1:0",
            "-scrsv",
            "1",
        ])
        .unwrap();
        assert_eq!(settings.name, "Sala");
        assert!(!settings.add_hostname && settings.hls);
        assert_eq!(
            (settings.tcp, settings.udp),
            ([7000, 7001, 7002], [7000, 7001, 7002])
        );
        assert_eq!(settings.screensaver, ScreenSaver::OffWhileVideo);
        let media = settings.media("Sala");
        assert!(media.fullscreen && media.uses_x11_window() && !media.sync_mirror);
        assert!(media.converter.starts_with("videoconvert n-threads=2 ! "));
        assert!(!media.converter.contains("sRGB"));
        assert_eq!(media.playbin, 3);
        let Some(Limits::Given(limits)) = settings.limits else {
            panic!("no limits")
        };
        assert_eq!((limits.avc.fps60, limits.vp9.fps30), (1080, 0));
    }

    #[test]
    fn raspberry_pi() {
        let settings = run(&[
            "-vs",
            "kmssink connector-id=33",
            "-fs",
            "-v4l2",
            "-bt709",
            "-srgb",
            "no",
            "-rpi",
            "3",
            "-reset",
            "0",
            "-m",
        ])
        .unwrap();
        assert_eq!(settings.limits, Some(Limits::RaspberryPi(3, false)));
        assert_eq!((settings.timeout, settings.mac), (None, Mac::Random));
        let media = settings.media("x");
        let sink = media.video_sink.as_deref();
        assert_eq!(sink, Some("kmssink connector-id=33 force-modesetting=true"));
        assert_eq!(media.converter, "v4l2convert");
        assert!(media.parser.contains("capssetter"));
    }

    #[test]
    fn values() {
        let settings = run(&["-vsync", "-50.5", "-async", "-db", "-40:5", "-vol", "0.5"]).unwrap();
        assert_eq!(settings.media.mirror_sound_delay, -50_500_000);
        assert!(settings.media.sync_music && settings.media.sync_mirror);
        assert_eq!(settings.media.volume.high, 5.0);
        assert_eq!(settings.volume, -15.0);
        let settings = run(&["-p", "tcp", "8000,9000", "-pin", "7", "-reg"]).unwrap();
        assert_eq!((settings.tcp, settings.udp), ([8000, 9000, 9001], [0; 3]));
        assert_eq!(settings.auth, Auth::Pin(Some("0007".into())));
        assert_eq!(settings.register, Some(Location::Default));
        let settings = run(&["-f", "I", "-r", "L", "-s", "1280x720@30", "-as", "0"]).unwrap();
        assert_eq!(settings.direction(), Some("90r"));
        assert_eq!(
            (settings.size, settings.refresh_rate),
            (Some((1280, 720)), 30)
        );
        assert_eq!(settings.media.audio_sink, None);
        let settings = run(&["-vdmp", "20", "a", "-admp", "-FPSdata"]).unwrap();
        let target = |name: &str, limit| {
            let name = name.into();
            Some(Target { name, limit })
        };
        assert_eq!(settings.video_dump, target("a", Some(20)));
        assert_eq!(settings.audio_dump, target("audiodump", None));
        assert!(settings.statistics);
    }

    /// Nothing is accepted and then ignored.
    #[test]
    fn errors() {
        let bad: &[&[&str]] = &[
            &["-mp4"],
            &["-p2p"],
            &["-vdmp", "0", "x"],
            &["-unknown"],
            &["name"],
            &["-n"],
            &["-m", "12:34"],
            &["-p", "80"],
            &["-p", "65535"],
            &["-p", "7000,7000"],
            &["-pin", "12345"],
            &["-pw", "abc"],
            &["-s", "0x0"],
            &["-hls", "4"],
            &["-custom", "AVC:x"],
            &["-rpi", "6"],
            &["-vsync", "5000"],
            &["-vsync", "nan"],
            &["-db", "5"],
            &["-vol", "2"],
            &["-al", "-1"],
            &["-scrsv", "3"],
        ];
        for line in bad {
            assert!(run(line).is_err(), "{line:?}");
        }
        let help = parse(&[], &["-h".to_owned()]).unwrap();
        assert!(matches!(help, Request::Help));
    }

    /// Every option that the help promises exists.
    #[test]
    fn help_is_complete() {
        let promised = HELP.split("Not supported").next().unwrap();
        for word in promised
            .split([' ', ',', '\n', '(', ')'])
            .filter(|w| w.starts_with('-') && w.contains(|c: char| c.is_alphabetic()))
        {
            if let Err(error) = run(&[word]) {
                assert!(!error.contains("unknown"), "{error}");
            }
        }
    }

    #[test]
    fn startup_file() {
        let text = "# comment\nn \"Living room\"\nnh\n\nvs kmssink\nlang 'es:en'\nvp 'a \"b\" c'\n";
        assert_eq!(
            startup_arguments(text),
            [
                "-n",
                "Living room",
                "-nh",
                "-vs",
                "kmssink",
                "-lang",
                "es:en",
                "-vp",
                "a \"b\" c"
            ]
        );
        let startup = startup_arguments("n File\nnh");
        let Request::Run(settings) = parse(&startup, &["-n".into(), "Line".into()]).unwrap() else {
            panic!("no settings")
        };
        assert_eq!(
            (settings.name.as_str(), settings.add_hostname),
            ("Line", false)
        );
    }

    #[test]
    fn environment() {
        let with = |list: &'static [(&str, &str)]| {
            system_languages(move |name| {
                let (_, value) = list.iter().find(|(n, _)| *n == name)?;
                Some((*value).to_owned())
            })
        };
        // #642: none of them is set.
        assert!(with(&[]).is_empty());
        assert!(with(&[("LANG", "C.UTF-8")]).is_empty());
        assert_eq!(with(&[("LANG", "es_ES.UTF-8")]), ["es-ES"]);
        assert_eq!(
            with(&[("LANG", "de_DE"), ("LANGUAGE", "es_ES:en")]),
            ["es-ES", "en"]
        );
        assert_eq!(with(&[("LANGUAGE", ""), ("LC_ALL", "fr_FR")]), ["fr-FR"]);
    }
}
