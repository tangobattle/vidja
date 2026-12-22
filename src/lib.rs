//! Frames and sound made an MP4, coded by the platform's own codecs and written the same way on every platform. The
//! platform's part is the codecs and nothing more:
//!
//! | Where | The picture's H.264 | The sound's AAC |
//! |---|---|---|
//! | macOS, iOS | VideoToolbox | AudioToolbox |
//! | Windows (x64, arm64) | Media Foundation | Media Foundation |
//! | Android | MediaCodec | MediaCodec |
//! | A browser | WebCodecs | WebCodecs (Opus where it has no AAC) |
//! | Linux, other Unix desktops | ffmpeg (x264), run as a child | ffmpeg |
//!
//! Only Linux needs anything installed or bundled.
//!
//! - **What goes in** ([`Encoder::frame`]): each frame's picture as NV12, BT.709 in the video range ([`nv12`] makes
//!   it), and each sound track's samples with it, 48 kHz stereo floats ([`Resampler`] makes them).
//! - **What comes out**: an MP4, its samples written to any [`Write`] as they are made and its head, the index of
//!   them, made last ([`Made`]), for the host to put before them. No fragmented MP4: one every player and editor
//!   takes, that tells its length and seeks at once.
//! - **In step**: a frame's time is its count on an exact time base ([`Video::frame_time`]) and a sample's its count
//!   at 48 kHz, so nothing drifts over any length; and what each AAC encoder puts before the sound (its priming) is
//!   known or measured, and left out of what is shown.
//!
//! ```no_run
//! # #[cfg(not(target_arch = "wasm32"))] {
//! use vidja::{Audio, Encoder, Settings, Video};
//! let video = Video { width: 480, height: 320, frame_time: (1, 60) };
//! let audio = Some(Audio { sample_rate: vidja::RATE, tracks: 1 });
//! let mut encoder = Encoder::start(Settings { video, audio, info: Default::default(), ffmpeg: None }, Vec::new())?;
//! let (mut picture, mut nv12) = (vec![0u32; 480 * 320], Vec::new());
//! for _ in 0..60 {
//!     vidja::nv12(&[&picture], 480, 320, &mut nv12);
//!     nv12 = encoder.frame(nv12, &[&[[0.0; 2]; 800]])?;
//! }
//! let made = encoder.finish()?;
//! let file = [made.head, made.body].concat();
//! # }
//! # Ok::<(), vidja::Error>(())
//! ```

// (Unsafe only where Apple's and Windows' media frameworks are called: `platform::apple`, `platform::windows`.)
#![deny(unsafe_code)]

mod aac;
mod assemble;
mod codecs;
mod h264;
mod mp4;
mod platform;
mod resample;
mod yuv;

pub use codecs::{Audio, Video};
pub use mp4::Made;
#[cfg(web)]
pub use platform::web::{Spawn, Work};
pub use resample::{RATE, Resampler};
pub use yuv::nv12;

use std::fmt;
use std::io::{self, Write};
use std::path::PathBuf;

/// What a video is, before its first frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub video: Video,
    /// The sound (none: the picture alone).
    pub audio: Option<Audio>,
    pub info: Info,
    /// The ffmpeg to run, where the codecs are ffmpeg's (Linux). None: one beside the program, else the one on the
    /// path. Elsewhere it is nothing.
    pub ffmpeg: Option<PathBuf>,
}

/// What a video says of itself besides its frames. The first sound track is the default one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Info {
    /// The picture's track's name: the program's that made it, say.
    pub name: String,
    /// The sound tracks' titles, by track (an empty one, or one past these: the track has none).
    pub titles: Vec<String>,
    /// The chapters, in the order they start.
    pub chapters: Vec<Chapter>,
}

/// A chapter: from a frame of the picture, for some frames, under a title.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chapter {
    /// Its first frame (the frames counted from 0), and how many it has.
    pub start: u64,
    pub frames: u64,
    pub title: String,
}

/// Why a video wasn't made. The variant is what a host tells its user; what it says (`Display`) is the detail, for a
/// log.
#[derive(Debug)]
pub enum Error {
    /// Writing the video failed (the writer's own error).
    Write(io::Error),
    /// The disk is full.
    Disk(io::Error),
    /// `ffmpeg` couldn't be started: it isn't installed, or isn't where the settings say.
    NoFfmpeg(io::Error),
    /// `ffmpeg` ran and failed: its exit code (none: a signal ended it) and the last of what it wrote to its standard
    /// error.
    FfmpegFailed { code: Option<i32>, log: String },
    /// The platform's codecs refused or failed, or what they made can't be an MP4's: what was said.
    Encoder(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::Write(e) => write!(f, "the video couldn't be written: {e}"),
            Error::Disk(e) => write!(f, "the video's file couldn't be written: {e}"),
            Error::NoFfmpeg(e) => write!(f, "ffmpeg couldn't be started: {e}"),
            Error::FfmpegFailed { code: Some(code), log } => write!(f, "ffmpeg failed (exit code {code}): {}", log.trim()),
            Error::FfmpegFailed { code: None, log } => write!(f, "ffmpeg was stopped: {}", log.trim()),
            Error::Encoder(said) => write!(f, "the encoder: {said}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Write(e) | Error::Disk(e) | Error::NoFfmpeg(e) => Some(e),
            Error::FfmpegFailed { .. } | Error::Encoder(_) => None,
        }
    }
}

/// An MP4 being made: the frames to the platform's codecs, what they make made the MP4's ([`assemble`]) and muxed
/// into the writer as it comes. Used on the thread it was started on. Dropped before it is finished, the codecs are
/// stopped, and what was written is the caller's to let go.
pub struct Encoder<W: Write> {
    codecs: Option<Box<dyn codecs::Codecs>>,
    assembler: assemble::Assembler,
    muxer: Option<mp4::Muxer<W>>,
    /// The bytes of a frame's NV12.
    picture: usize,
    /// The samples each sound track was given, which it is shown as long as.
    given: Vec<u64>,
}

impl<W: Write> Encoder<W> {
    /// Start the platform's codecs on a video written to `to`.
    #[cfg(not(web))]
    pub fn start(settings: Settings, to: W) -> Result<Encoder<W>, Error> {
        let picture = checked(&settings)?;
        #[cfg(ffmpeg)]
        let codecs = platform::start(settings.video, settings.audio, settings.ffmpeg.clone())?;
        #[cfg(not(ffmpeg))]
        let codecs = platform::start(settings.video, settings.audio)?;
        Ok(Encoder::with(codecs, settings, picture, to))
    }

    /// Start the browser's codecs on a video written to `to`, on a thread `spawn` starts: they answer on an event
    /// loop. The encoder itself waits for them, so it is used on a thread that may wait, a worker; or on the page's,
    /// through [`Encoder::has_room`] and [`Encoder::poll_finish`], which don't. There `spawn` may start the work on the
    /// page's own event loop.
    #[cfg(web)]
    pub fn start(settings: Settings, to: W, spawn: Spawn) -> Result<Encoder<W>, Error> {
        let picture = checked(&settings)?;
        let codecs = platform::start(settings.video, settings.audio, spawn)?;
        Ok(Encoder::with(codecs, settings, picture, to))
    }

    fn with(codecs: Box<dyn codecs::Codecs>, Settings { video, audio, info, .. }: Settings, picture: usize, to: W) -> Encoder<W> {
        Encoder {
            codecs: Some(codecs),
            assembler: assemble::Assembler::new(video, audio),
            muxer: Some(mp4::Muxer::new(to, info.name, info.titles, placed(info.chapters, &video))),
            picture,
            given: vec![0; audio.map_or(0, |a| a.tracks)],
        }
    }

    /// The next frame: its picture as NV12 ([`nv12`]), and the sound each track plays with it. May wait while the
    /// codecs are behind. Gives back a buffer for a next frame's picture: this one's, or one the codecs are done with
    /// (an empty one where they have none yet).
    ///
    /// In a browser only a worker may wait; a page asks [`Encoder::has_room`] first.
    pub fn frame(&mut self, nv12: Vec<u8>, sound: &[&[[f32; 2]]]) -> Result<Vec<u8>, Error> {
        if nv12.len() != self.picture || sound.len() != self.given.len() {
            return Err(Error::Encoder(format!(
                "a frame of {} bytes and {} sound tracks, not {} and {}",
                nv12.len(),
                sound.len(),
                self.picture,
                self.given.len()
            )));
        }
        for (given, sound) in self.given.iter_mut().zip(sound) {
            *given += sound.len() as u64;
        }
        let codecs = self.codecs.as_mut().expect("coding till finished");
        let spare = codecs.frame(nv12, sound)?;
        let made = codecs.coded()?;
        self.muxed(made)?;
        Ok(spare)
    }

    /// What the MP4's samples are written to: to take what is there so far, say, where it is a `Vec`.
    pub fn writer_mut(&mut self) -> &mut W {
        self.muxer.as_mut().expect("muxing till finished").writer_mut()
    }

    /// The chapters, where they are known only once the frames are: in place of [`Info::chapters`].
    pub fn set_chapters(&mut self, chapters: Vec<Chapter>) {
        let chapters = placed(chapters, self.assembler.video());
        self.muxer.as_mut().expect("muxing till finished").set_chapters(chapters);
    }

    /// Whether the next frame would be taken at once: what a page, which may not wait, asks before giving it one, its
    /// event loop left to run in between (the codecs answer there).
    #[cfg(web)]
    pub fn has_room(&self) -> bool {
        self.codecs.as_ref().is_some_and(|c| c.has_room())
    }

    /// [`Encoder::finish`] for a page, which may not wait: called again, its event loop left to run in between, till it
    /// gives back the video.
    #[cfg(web)]
    pub fn poll_finish(&mut self) -> Result<Option<Made<W>>, Error> {
        let Some(rest) = self.codecs.as_mut().expect("finished once").poll_finish()? else {
            let made = self.codecs.as_mut().expect("finished once").coded()?;
            self.muxed(made)?;
            return Ok(None);
        };
        self.codecs = None;
        self.muxed(rest)?;
        self.made().map(Some)
    }

    /// No more frames: the codecs' last, and the writer given back with every sample in it and the head the file
    /// starts with, which goes before them.
    pub fn finish(mut self) -> Result<Made<W>, Error> {
        let codecs = self.codecs.take().expect("finished once");
        let rest = codecs.finish()?;
        self.muxed(rest)?;
        self.made()
    }

    /// The video, every sample muxed.
    fn made(&mut self) -> Result<Made<W>, Error> {
        self.assembler.finish()?;
        let mut muxer = self.muxer.take().expect("finished once");
        // (Each sound track as long as it was given: its last frame's padding left out.)
        for (t, &samples) in self.given.iter().enumerate() {
            muxer.shown(1 + t, samples);
        }
        muxer.finish()
    }

    fn muxed(&mut self, coded: Vec<codecs::Coded>) -> Result<(), Error> {
        let muxer = self.muxer.as_mut().expect("muxing till finished");
        self.assembler.take(coded)?.into_iter().try_for_each(|e| muxer.event(e))
    }
}

impl<W: Write> Drop for Encoder<W> {
    /// Let go of before it finished: the codecs are stopped.
    fn drop(&mut self) {
        if let Some(codecs) = self.codecs.take() {
            codecs.cancel();
        }
    }
}

/// Chapters as the MP4 says them, from their first frames' times in `video`.
fn placed(chapters: Vec<Chapter>, video: &Video) -> Vec<mp4::Chapter> {
    let frame = video.frame_time.0 as f64 / video.frame_time.1 as f64;
    chapters.into_iter().map(|c| mp4::Chapter { title: c.title, start: c.start as f64 * frame }).collect()
}

/// The bytes of a frame's NV12, of settings every platform's codecs can take; or why they can't.
fn checked(Settings { video, audio, .. }: &Settings) -> Result<usize, Error> {
    let Video { width, height, frame_time: (frame, timescale) } = *video;
    // (An MP4 says a picture's sides in 16 bits.)
    if [width, height].iter().any(|&side| side == 0 || side % 2 != 0 || side > u16::MAX as u32) {
        return Err(Error::Encoder(format!("a picture of {width}x{height}: 4:2:0 has even sides")));
    }
    if frame == 0 || timescale == 0 {
        return Err(Error::Encoder(format!("a frame of {frame}/{timescale} s")));
    }
    if let Some(audio) = audio.filter(|a| a.sample_rate != RATE) {
        return Err(Error::Encoder(format!("sound at {} Hz: the codecs take {RATE}", audio.sample_rate)));
    }
    Ok(width as usize * height as usize * 3 / 2)
}
