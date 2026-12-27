//! Sinks that write down what would be seen and heard.

use gst::glib;
use gst::prelude::*;
use gstreamer as gst;
use gstreamer_base as gst_base;
use gstreamer_base::subclass::prelude::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

/// One picture, or one piece of sound.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shown {
    pub at: Instant,
    /// Which sink it was: each pipeline has its own.
    pub sink: u32,
    pub size: (i32, i32),
    /// Average brightness, or loudness.
    pub level: u32,
}

static SHOWN: LazyLock<Mutex<HashMap<String, Vec<Shown>>>> = LazyLock::new(Mutex::default);

pub fn shown(tag: &str) -> Vec<Shown> {
    SHOWN.lock().unwrap().get(tag).cloned().unwrap_or_default()
}

pub fn clear(tag: &str) {
    SHOWN.lock().unwrap().remove(tag);
}

#[derive(Default)]
pub struct NoteSink {
    tag: Mutex<String>,
    number: AtomicU32,
    size: Mutex<(i32, i32)>,
}

#[glib::object_subclass]
impl ObjectSubclass for NoteSink {
    const NAME: &'static str = "PruebaSink";
    type Type = Element;
    type ParentType = gst_base::BaseSink;
}

glib::wrapper! {
    pub struct Element(ObjectSubclass<NoteSink>)
        @extends gst_base::BaseSink, gst::Element, gst::Object;
}

impl ObjectImpl for NoteSink {
    fn properties() -> &'static [glib::ParamSpec] {
        static PROPERTIES: LazyLock<Vec<glib::ParamSpec>> =
            LazyLock::new(|| vec![glib::ParamSpecString::builder("tag").build()]);
        &PROPERTIES
    }

    fn set_property(&self, _: usize, value: &glib::Value, _: &glib::ParamSpec) {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        *self.tag.lock().unwrap() = value.get().unwrap();
        self.number
            .store(NEXT.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
    }

    fn property(&self, _: usize, _: &glib::ParamSpec) -> glib::Value {
        self.tag.lock().unwrap().to_value()
    }
}

impl GstObjectImpl for NoteSink {}

impl ElementImpl for NoteSink {
    fn metadata() -> Option<&'static gst::subclass::ElementMetadata> {
        static DATA: LazyLock<gst::subclass::ElementMetadata> = LazyLock::new(|| {
            gst::subclass::ElementMetadata::new("Test sink", "Sink", "Takes notes", "uxplay-rs")
        });
        Some(&DATA)
    }

    fn pad_templates() -> &'static [gst::PadTemplate] {
        static TEMPLATES: LazyLock<Vec<gst::PadTemplate>> = LazyLock::new(|| {
            let mut caps = gst::Caps::new_empty();
            let both = caps.make_mut();
            both.append("video/x-raw,format=I420".parse().unwrap());
            let sound = "audio/x-raw,format=S16LE,layout=interleaved";
            both.append(sound.parse().unwrap());
            let always = gst::PadPresence::Always;
            let sink = gst::PadDirection::Sink;
            vec![gst::PadTemplate::new("sink", sink, always, &caps).unwrap()]
        });
        &TEMPLATES
    }
}

impl BaseSinkImpl for NoteSink {
    fn set_caps(&self, caps: &gst::Caps) -> Result<(), gst::LoggableError> {
        let format = caps.structure(0).unwrap();
        let side = |name: &str| format.get::<i32>(name).unwrap_or_default();
        *self.size.lock().unwrap() = (side("width"), side("height"));
        self.parent_set_caps(caps)
    }

    fn render(&self, buffer: &gst::Buffer) -> Result<gst::FlowSuccess, gst::FlowError> {
        let at = Instant::now();
        let size = *self.size.lock().unwrap();
        let data = buffer.map_readable().unwrap();
        let level = if size.0 > 0 {
            let luma = &data[..data.len() * 2 / 3];
            luma.iter().map(|b| u64::from(*b)).sum::<u64>() / luma.len().max(1) as u64
        } else {
            let samples = data.as_chunks::<2>().0.iter();
            let count = samples.len().max(1) as u64;
            let loud = |s: &[u8; 2]| u64::from(i16::from_le_bytes(*s).unsigned_abs());
            samples.map(loud).sum::<u64>() / count
        };
        let note = Shown {
            at,
            sink: self.number.load(Ordering::Relaxed),
            size,
            level: u32::try_from(level).unwrap(),
        };
        let tag = self.tag.lock().unwrap().clone();
        SHOWN.lock().unwrap().entry(tag).or_default().push(note);
        Ok(gst::FlowSuccess::Ok)
    }
}

/// Makes the element `pruebasink` available.
pub fn register() {
    gst::init().unwrap();
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        gst::Element::register(None, "pruebasink", gst::Rank::NONE, Element::static_type())
            .unwrap();
    });
}
