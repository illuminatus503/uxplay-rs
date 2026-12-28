//! Writing what a client sends into files, to study it (`-vdmp`, `-admp`, `-FPSdata`).

use crate::lock;
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tracing::{info, warn};
use uxplay_protocol::audio::Codec;
use uxplay_protocol::mirror;
use uxplay_protocol::plists::parse_dictionary;

/// Ends a file that is cut before new codec parameters, as `UxPlay` does.
const START_CODE: [u8; 4] = [0, 0, 0, 1];

/// Where to write, and how much.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The number and the extension are added to it.
    pub name: PathBuf,
    /// Largest number of packets for each file. `None`: no limit.
    pub limit: Option<u32>,
}

impl Target {
    fn file(&self, number: Option<u32>, extension: &str) -> PathBuf {
        let mut name = self.name.clone().into_os_string();
        if let Some(number) = number {
            name.push(format!(".{number}"));
        }
        name.push(format!(".{extension}"));
        name.into()
    }
}

/// A file that takes some packets.
#[derive(Debug, Default)]
struct Output {
    file: Option<File>,
    /// Files so far.
    number: u32,
    /// Of the current file, for sound.
    codec: Option<Codec>,
    /// Packets in the current file.
    packets: u32,
}

impl Output {
    fn open(&mut self, path: &Path) {
        self.packets = 0;
        self.file = match File::create(path) {
            Ok(file) => {
                info!("writing {}", path.display());
                Some(file)
            }
            Err(error) => {
                warn!("cannot write {}: {error}", path.display());
                None
            }
        };
    }

    fn write(&mut self, data: &[u8]) {
        if let Some(file) = &mut self.file
            && let Err(error) = file.write_all(data)
        {
            warn!("the file ends here: {error}");
            self.file = None;
        }
    }

    fn packet(&mut self, data: &[u8], limit: Option<u32>) {
        if limit.is_none_or(|limit| self.packets < limit) {
            self.packets = self.packets.saturating_add(1);
            self.write(data);
        }
    }
}

/// What is written. The default is nothing.
#[derive(Debug, Default)]
pub struct Dump {
    video: Option<(Target, Mutex<Output>)>,
    audio: Option<(Target, Mutex<Output>)>,
    statistics: bool,
}

impl Dump {
    pub fn new(video: Option<Target>, audio: Option<Target>, statistics: bool) -> Self {
        Self {
            video: video.map(|target| (target, Mutex::default())),
            audio: audio.map(|target| (target, Mutex::default())),
            statistics,
        }
    }

    /// Whether the files can be created, to say it at the start and not in the middle.
    pub fn check(&self) -> Result<(), (PathBuf, io::Error)> {
        let video = self.video.as_ref().map(|(target, _)| target);
        let audio = self.audio.as_ref().map(|(target, _)| target);
        for target in video.into_iter().chain(audio) {
            let folder = target.name.parent().filter(|p| !p.as_os_str().is_empty());
            rustix::fs::access(
                folder.unwrap_or(Path::new(".")),
                rustix::fs::Access::WRITE_OK,
            )
            .map_err(|error| (target.name.clone(), error.into()))?;
        }
        Ok(())
    }

    /// A picture, in Annex B format.
    pub fn video(&self, data: &[u8], codec: mirror::Codec) {
        let Some((target, output)) = &self.video else {
            return;
        };
        // SPS or VPS: the codec parameters are before the picture.
        let parameters = data.get(4).is_some_and(|unit| match codec {
            mirror::Codec::H264 => unit & 0x1f == 7,
            mirror::Codec::H265 => unit >> 1 == 32,
        });
        let mut output = lock(output);
        let again = parameters && target.limit.is_some();
        if again && output.file.is_some() {
            output.write(&START_CODE);
        }
        if again || output.number == 0 {
            output.number += 1;
            let extension = match codec {
                mirror::Codec::H264 => "h264",
                mirror::Codec::H265 => "h265",
            };
            let number = target.limit.map(|_| output.number);
            output.open(&target.file(number, extension));
        }
        output.packet(data, target.limit);
    }

    /// A packet of sound. Each change of format begins a file.
    pub fn audio(&self, data: &[u8], codec: Codec) {
        let Some((target, output)) = &self.audio else {
            return;
        };
        let mut output = lock(output);
        if output.codec.replace(codec) != Some(codec) {
            output.number += 1;
            let extension = match codec {
                Codec::Alac => "alac",
                Codec::AacEld => "aac",
                Codec::AacLc | Codec::Pcm => "aud",
            };
            let path = target.file(Some(output.number), extension);
            output.open(&path);
        }
        output.packet(data, target.limit);
    }

    /// What the client says each second about its own work, a property list.
    pub fn statistics(&self, data: &[u8]) {
        if self.statistics {
            match to_xml(data) {
                Some(text) => info!("{text}"),
                None => info!("{} bytes of unknown statistics", data.len()),
            }
        }
    }
}

fn to_xml(data: &[u8]) -> Option<String> {
    let mut text = Vec::new();
    let dict = plist::Value::Dictionary(parse_dictionary(data)?);
    dict.to_writer_xml(&mut text).ok()?;
    String::from_utf8(text).ok()
}

/// The last file of pictures ends as the others.
impl Drop for Dump {
    fn drop(&mut self) {
        if let Some((_, output)) = &self.video {
            lock(output).write(&START_CODE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uxplay_protocol::plists;

    #[test]
    fn statistics() {
        let report = plists::dictionary([("fps", 30u64.into())]);
        let text = to_xml(&plists::to_binary(report)).unwrap();
        assert!(text.contains("<key>fps</key>") && text.contains("<integer>30</integer>"));
        assert_eq!(to_xml(b"bplist00"), None);
    }

    #[test]
    fn files() {
        let folder = std::env::temp_dir().join(format!("uxplay-rs-dump-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let target = |name: &str, limit| {
            Some(Target {
                name: folder.join(name),
                limit,
            })
        };
        let read = |name: &str| std::fs::read(folder.join(name)).ok();

        let all = Dump::new(target("all", None), target("sound", Some(2)), false);
        all.check().unwrap();
        // With parameters, without them, and with them.
        let pictures = [
            *b"\0\0\0\x01\x67a",
            *b"\0\0\0\x01\x41b",
            *b"\0\0\0\x01\x67c",
        ];
        for data in &pictures {
            all.video(data, mirror::Codec::H264);
        }
        assert_eq!(read("all.h264").unwrap(), pictures.concat());
        for codec in [Codec::Alac, Codec::Alac, Codec::Alac, Codec::AacEld] {
            all.audio(b"xy", codec);
        }
        assert_eq!(read("sound.1.alac").unwrap(), b"xyxy");
        assert_eq!(read("sound.2.aac").unwrap(), b"xy");

        let some = Dump::new(target("some", Some(1)), None, false);
        for data in &pictures {
            some.video(data, mirror::Codec::H264);
        }
        let first = [pictures[0].as_slice(), &START_CODE].concat();
        assert_eq!(read("some.1.h264").unwrap(), first);
        assert_eq!(read("some.2.h264").unwrap(), pictures[2]);
        drop(some);
        let last = [pictures[2].as_slice(), &START_CODE].concat();
        assert_eq!(read("some.2.h264").unwrap(), last);
        // Nothing was asked for.
        Dump::default().video(b"abc", mirror::Codec::H264);
        Dump::default().statistics(b"abc");
        std::fs::remove_dir_all(&folder).unwrap();

        let nowhere = target("no/such/folder/file", None);
        assert!(Dump::new(nowhere, None, false).check().is_err());
    }
}
