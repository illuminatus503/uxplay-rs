//! `uxplay-rs`: AirPlay receiver.

mod cli;
mod host;
mod screensaver;

use cli::{Limits, Log, Mac, Request, Settings};
use screensaver::ScreenSaver;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, mpsc};
use std::time::Duration;
use tracing::{error, info, warn};
use uxplay_discovery::{Announcement, Service};
use uxplay_media::{Event, GstPlayer};
use uxplay_protocol::hls::{CodecLimits, Languages};
use uxplay_protocol::info::Display;
use uxplay_protocol::service::{Access, Features, Receiver};
use uxplay_server::Server;
use uxplay_server::dump::Dump;
use uxplay_server::session::{Auth, Config, StreamPorts};

/// Longest time for ending in an orderly way.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// What wakes the main thread.
enum Notice {
    Player(Event),
    Stop,
}

fn main() -> ExitCode {
    let arguments: Vec<String> = match std::env::args_os()
        .skip(1)
        .map(std::ffi::OsString::into_string)
        .collect()
    {
        Ok(arguments) => arguments,
        Err(bad) => return fail(&format!("not valid UTF-8: {}", bad.display())),
    };
    let request = startup_file(&arguments).and_then(|file| cli::parse(&file, &arguments));
    let settings = match request {
        Ok(Request::Help) => {
            print!("{}", cli::HELP);
            return ExitCode::SUCCESS;
        }
        Ok(Request::Version) => {
            println!("uxplay-rs {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Ok(Request::Run(settings)) => settings,
        Err(error) => return fail(&error),
    };
    start_log(settings.log);
    match run(&settings) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            error!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn fail(error: &str) -> ExitCode {
    eprintln!("uxplay-rs: {error}");
    ExitCode::FAILURE
}

fn start_log(level: Log) {
    use tracing_subscriber::EnvFilter;
    let default = match level {
        Log::Info => "info",
        Log::Debug => "info,uxplay_server=debug,uxplay_media=debug,uxplay_discovery=debug",
        Log::Trace => "debug",
    };
    // RUST_LOG has priority.
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .with_writer(std::io::stderr)
        .init();
}

/// Arguments in the startup file, if there is one.
fn startup_file(arguments: &[String]) -> Result<Vec<String>, String> {
    let read = |path: &PathBuf| {
        std::fs::read_to_string(path)
            .map(|text| cli::startup_arguments(&text))
            .map_err(|error| format!("cannot read {}: {error}", path.display()))
    };
    if let Some(at) = arguments.iter().position(|a| a == "-rc") {
        let file = arguments.get(at + 1).ok_or("option -rc needs a file")?;
        return read(&file.into());
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    candidates.extend(std::env::var_os("UXPLAYRC").map(PathBuf::from));
    if let Some(home) = std::env::home_dir() {
        candidates.push(home.join(".uxplayrc"));
        candidates.push(home.join(".config/uxplayrc"));
    }
    let found = candidates.iter().find(|file| file.is_file());
    found.map_or_else(|| Ok(Vec::new()), read)
}

/// Limits that suit a Raspberry Pi.
fn raspberry_pi(model: u8, cooled: bool) -> &'static str {
    let hevc = uxplay_media::has_element("v4l2slh265dec");
    match (model, hevc, cooled) {
        (3, ..) => "AVC:1080,720;HEVC:480,0;VP9:480,0;AV1:0",
        (4, true, _) => "AVC:1080;HEVC:2160;VP9:720,0;AV1:0",
        (4, false, _) => "AVC:1080;HEVC:480,0;VP9:720,0;AV1:0",
        (_, true, false) => "AVC:1080;HEVC:2160;VP9:1080,720;AV1:0",
        (_, true, true) => "AVC:1080;HEVC:2160;VP9:2160,1080;AV1:0",
        (_, false, false) => "AVC:1080;HEVC:1080,720;VP9:1080,720;AV1:0",
        (_, false, true) => "AVC:1080;HEVC:2160,1080;VP9:2160,1080;AV1:0",
    }
}

fn codec_limits(settings: &Settings) -> Result<Option<CodecLimits>, String> {
    match settings.limits {
        None => Ok(None),
        Some(Limits::Given(limits)) => Ok(Some(limits)),
        Some(Limits::RaspberryPi(model, cooled)) => raspberry_pi(model, cooled).parse().map(Some),
    }
}

fn server_config(settings: &Settings, name: &str) -> Result<Config, String> {
    let device_id = match settings.mac {
        Mac::Given(id) => id,
        Mac::Random => host::random_mac()?,
        Mac::System => match host::system_mac() {
            Some(id) => id,
            None => host::random_mac()?,
        },
    };
    let identity = host::identity(settings.key.as_ref(), device_id)?;
    let (access, pairing) = match settings.auth {
        Auth::Open => (Access::Open, false),
        Auth::Pin(_) => (Access::Pin, true),
        Auth::Password(_) => (Access::Password, false),
    };
    let default_size = if settings.h265 {
        (3840, 2160)
    } else {
        (1920, 1080)
    };
    let (width, height) = settings.size.unwrap_or(default_size);
    let with_video = settings.media.video_sink.is_some();
    let languages = Languages {
        audio: settings.languages.clone(),
        subtitles: settings.subtitles.clone(),
        system: cli::system_languages(|name| std::env::var(name).ok()),
    };
    let dump = Dump::new(
        settings.video_dump.clone(),
        settings.audio_dump.clone(),
        settings.statistics,
    );
    dump.check()
        .map_err(|(name, error)| format!("cannot write {}: {error}", name.display()))?;
    let ([mirror, ..], [timing, audio_control, audio_data]) = (settings.tcp, settings.udp);
    Ok(Config {
        receiver: Receiver {
            name: name.to_owned(),
            device_id,
            public_key: identity.public_key(),
            features: Features::new(settings.hls, settings.h265, pairing),
            access,
        },
        identity,
        display: Display {
            width,
            height,
            refresh_rate: settings.refresh_rate,
            // Without a picture, the client need not send one.
            max_fps: if with_video { settings.max_fps } else { 1 },
            overscanned: settings.overscanned,
        },
        hls: settings.hls,
        limits: codec_limits(settings)?,
        languages,
        auth: settings.auth.clone(),
        allow_takeover: settings.takeover,
        audio_latency: settings.audio_latency,
        ports: StreamPorts {
            mirror,
            timing,
            audio_control,
            audio_data,
        },
        timeout: settings.timeout,
        volume: settings.volume,
        dump: Arc::new(dump),
    })
}

fn run(settings: &Settings) -> Result<(), String> {
    // First of all, so that a signal is never lost.
    let mut signals = Signals::new([SIGINT, SIGTERM, SIGHUP]).map_err(|e| e.to_string())?;
    let mut name = settings.name.clone();
    if settings.add_hostname {
        let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
        if let Some(host) = host.trim().split('.').next().filter(|h| !h.is_empty()) {
            name = format!("{name}@{host}");
        }
    }
    info!("uxplay-rs {}: \"{name}\"", env!("CARGO_PKG_VERSION"));
    let media = settings.media(&name);
    if media.keep_window && !media.uses_x11_window() {
        warn!("-nc has no effect without ximagesink or xvimagesink");
    }
    let mut missing = uxplay_media::missing_elements(&media).map_err(|e| e.to_string())?;
    if settings.hls {
        let is_missing = |name: &&str| !uxplay_media::has_element(name);
        let needed = ["playbin3", "souphttpsrc", "tsdemux", "avdec_h264"];
        missing.extend(
            needed
                .iter()
                .filter(|n| is_missing(n))
                .map(ToString::to_string),
        );
        if ["hlsdemux2", "hlsdemux"].iter().all(is_missing) {
            missing.push("hlsdemux2".into());
        }
    }
    if !missing.is_empty() {
        let missing = missing.join(", ");
        return Err(format!(
            "GStreamer elements that are not installed: {missing}"
        ));
    }
    let config = server_config(settings, &name)?;
    let receiver = config.receiver.clone();
    info!("device id {}", receiver.device_id);

    let (notices, inbox) = mpsc::channel();
    let sender = notices.clone();
    std::thread::spawn(move || {
        for _ in signals.forever() {
            if sender.send(Notice::Stop).is_err() {
                break;
            }
        }
    });

    let send = move |event| {
        let _ = notices.send(Notice::Player(event));
    };
    let player = Arc::new(GstPlayer::start(media, send).map_err(|e| e.to_string())?);
    let gate = Arc::new(host::Gate::new(settings)?);
    let [_, port, _] = settings.tcp;
    let addresses = [
        IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        IpAddr::V6(Ipv6Addr::UNSPECIFIED),
    ];
    let server = Server::start(config, &addresses, port, player, gate)
        .map_err(|error| format!("cannot listen on port {port}: {error}"))?;
    let beacon = settings.ble.as_ref();
    let beacon = beacon.map(|location| host::Beacon::write(location, server.port()));
    let _beacon = beacon.transpose()?;
    let services = vec![
        Service {
            name: receiver.raop_name(),
            kind: "_raop._tcp",
            port: server.port(),
            txt: receiver.raop_txt(),
        },
        Service {
            name: receiver.name.clone(),
            kind: "_airplay._tcp",
            port: server.port(),
            txt: receiver.airplay_txt(),
        },
    ];
    let host = format!("uxplay-{}", receiver.device_id.to_string().replace(':', ""));
    let announcement = Announcement::start(services, host).map_err(|e| e.to_string())?;
    let result = main_loop(settings, &inbox, &server);
    // Something in GStreamer or the network could hold us: then the system cleans up.
    std::thread::spawn(|| {
        std::thread::sleep(STOP_TIMEOUT);
        error!("it does not end by itself");
        std::process::exit(1);
    });
    // First nobody can find us, and then nobody is connected.
    drop(announcement);
    drop(server);
    result
}

fn main_loop(
    settings: &Settings,
    inbox: &mpsc::Receiver<Notice>,
    server: &Server,
) -> Result<(), String> {
    let mut result = Ok(());
    let mut screensaver = None;
    if settings.screensaver != cli::ScreenSaver::Normal && settings.media.video_sink.is_some() {
        screensaver = Some(ScreenSaver::new());
    }
    let always = settings.screensaver == cli::ScreenSaver::AlwaysOff;
    if let Some(screensaver) = screensaver.as_mut().filter(|_| always) {
        screensaver.inhibit(true);
    }
    while let Ok(notice) = inbox.recv() {
        match notice {
            Notice::Stop => {
                info!("stopping");
                break;
            }
            Notice::Player(Event::Crashed) => {
                result = Err("the player failed".into());
                break;
            }
            Notice::Player(Event::WindowClosed) => server.close_clients(),
            Notice::Player(Event::MirrorFailed) => {
                warn!("the client is disconnected, because its picture cannot be shown");
                server.close_clients();
            }
            Notice::Player(Event::Showing(showing)) => {
                if let Some(screensaver) = screensaver.as_mut().filter(|_| !always) {
                    screensaver.inhibit(showing);
                }
            }
        }
    }
    if let Some(screensaver) = &mut screensaver {
        screensaver.inhibit(false);
    }
    result
}
