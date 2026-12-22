//! The platform's own codecs, given a made-up video: what they make is the MP4 asked for, and (with ffmpeg and
//! ffprobe installed: `cargo test -- --ignored`) it plays as it was given.
#![cfg(not(target_arch = "wasm32"))]

use mp4_atom::{Codec, Decode, Ftyp, Moov, StszSamples};
use std::path::Path;
use std::process::Command;
use vidja::{Audio, Chapter, Encoder, Info, Resampler, Settings, Video};

const FRAMES: usize = 150;
const TRACKS: usize = 2;
const VIDEO: Video = Video { width: 480, height: 320, frame_time: (4389, 262_144) };

/// Frame `n`'s picture: flat tiles of color under a square that moves, as a game's are.
fn picture(n: usize) -> Vec<u32> {
    let (width, height) = (VIDEO.width as usize, VIDEO.height as usize);
    let at = |x: usize, y: usize| -> u32 {
        if (x / 32 + 480 - n / 8).is_multiple_of(15) && (4..6).contains(&(y / 32)) {
            return 0x00FF_D030;
        }
        [0x0020_4060, 0x0030_7050, 0x0070_3040][(x / 48 + y / 40) % 3]
    };
    (0..width * height).map(|i| at(i % width, i / width)).collect()
}

/// A track's sound at a console's 32768 Hz, some for each frame: a tone that comes and goes, another for each track.
fn sound(track: usize) -> Vec<[f32; 2]> {
    let length = FRAMES * 4389 / 8;
    (0..length)
        .map(|i| {
            let t = i as f32 / 32_768.0;
            let loud = 0.4 * (1.0 + (t * 9.0).sin()) / 2.0;
            // (A sweep: it lines up with itself in one place only.)
            let v = loud * ((300.0 + 200.0 * track as f32 + 400.0 * t) * t * std::f32::consts::TAU).sin();
            [v, v * 0.5]
        })
        .collect()
}

/// What the codecs were given, and the file they made.
struct Made {
    pictures: Vec<u8>,
    sounds: Vec<Vec<[f32; 2]>>,
    file: Vec<u8>,
}

fn made() -> Made {
    let info = Info { name: "a test".into(), titles: vec!["Lan".into(), "Chaud".into()], chapters: Vec::new() };
    let settings = Settings { video: VIDEO, audio: Some(Audio { sample_rate: vidja::RATE, tracks: TRACKS }), info, ffmpeg: None };
    let mut encoder = Encoder::start(settings, Vec::new()).unwrap();
    let heard: Vec<Vec<[f32; 2]>> = (0..TRACKS).map(sound).collect();
    let mut resamplers: Vec<Resampler> = (0..TRACKS).map(|_| Resampler::new(32_768)).collect();
    let (mut pictures, mut sounds, mut nv12) = (Vec::new(), vec![Vec::new(); TRACKS], Vec::new());
    for n in 0..FRAMES {
        vidja::nv12(&[&picture(n)], VIDEO.width as usize, VIDEO.height as usize, &mut nv12);
        pictures.extend_from_slice(&nv12);
        let of_frame: Vec<Vec<[f32; 2]>> = (0..TRACKS)
            .map(|t| {
                let mut out = resamplers[t].push(&heard[t][n * 4389 / 8..((n + 1) * 4389 / 8).min(heard[t].len())]);
                if n + 1 == FRAMES {
                    out.extend(resamplers[t].finish());
                }
                sounds[t].extend_from_slice(&out);
                out
            })
            .collect();
        nv12 = encoder.frame(nv12, &of_frame.iter().map(Vec::as_slice).collect::<Vec<_>>()).unwrap();
    }
    let chapter = |start, frames, title: &str| Chapter { start, frames, title: title.into() };
    encoder.set_chapters(vec![chapter(0, 60, "Round 1"), chapter(60, 90, "Round 2")]);
    let made = encoder.finish().unwrap();
    Made { pictures, sounds, file: [made.head, made.body].concat() }
}

/// The MP4: its head, then its samples; H.264 of every frame at the size asked, none reordered; each track's AAC,
/// shown from past its encoder's priming; their names and the chapters.
#[test]
fn the_platforms_codecs_make_the_mp4() {
    let file = made().file;
    let mut at = &file[..];
    Ftyp::decode(&mut at).unwrap();
    let moov = Moov::decode(&mut at).unwrap();
    assert_eq!(&at[4..8], b"mdat", "the samples follow the head");
    assert_eq!(moov.trak.len(), 1 + TRACKS);
    let samples = |t: usize| match &moov.trak[t].mdia.minf.stbl.stsz.samples {
        StszSamples::Identical { count, .. } => *count as usize,
        StszSamples::Different { sizes } => sizes.len(),
    };
    let shown = &moov.trak[0];
    let Codec::Avc1(avc1) = &shown.mdia.minf.stbl.stsd.codecs[0] else { panic!("the picture isn't H.264") };
    assert_eq!((avc1.visual.width, avc1.visual.height, avc1.avcc.length_size), (480, 320, 4));
    assert_eq!(samples(0), FRAMES);
    assert!(shown.edts.is_none() && shown.mdia.minf.stbl.ctts.is_none(), "no reordering: shown as decoded, from the first");
    assert_eq!(shown.mdia.hdlr.name, "a test");
    let keys = &shown.mdia.minf.stbl.stss.as_ref().expect("not every frame a key one").entries;
    assert!(keys[0] == 1 && keys.windows(2).all(|k| k[1] - k[0] <= 120), "{keys:?}");
    for (t, name) in ["Lan", "Chaud"].into_iter().enumerate() {
        let heard = &moov.trak[1 + t];
        assert!(matches!(heard.mdia.minf.stbl.stsd.codecs[0], Codec::Mp4a(_)));
        assert_eq!(heard.mdia.hdlr.name, name);
        // (How far in is the encoder's own; that it is right is `the_mp4_plays_as_given`'s.)
        let from = heard.edts.as_ref().and_then(|e| e.elst.as_ref()).and_then(|l| l.entries[0].media_time);
        assert!(from.is_some_and(|p| p <= 4096), "shown from {from:?}");
        // (150 frames are 120,549 samples at 48 kHz: 118 AAC frames, and the priming's.)
        assert!((118..=123).contains(&samples(1 + t)), "{} AAC frames", samples(1 + t));
    }
    let chapters = moov.udta.unwrap().chpl.unwrap().entries;
    assert_eq!(chapters.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), ["Round 1", "Round 2"]);
}

fn run(dir: &Path, program: &str, args: &[&str]) -> Vec<u8> {
    let out = Command::new(program).current_dir(dir).args(args).output().unwrap_or_else(|e| panic!("{program}: {e}"));
    // (Every run is at `-v error`: nothing said is nothing wrong.)
    assert!(out.status.success() && out.stderr.is_empty(), "{program} {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

/// It plays as it was given: every frame, close to its NV12 and tagged as what it is; each track as long as it was
/// given and at no lag from it.
#[test]
#[ignore = "needs ffmpeg and ffprobe"]
fn the_mp4_plays_as_given() {
    let given = made();
    let dir = std::env::temp_dir().join(format!("vidja-plays-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("made.mp4"), &given.file).unwrap();
    let entries = "stream=codec_name,width,height,pix_fmt,color_range,color_space,color_primaries,color_transfer,r_frame_rate,nb_read_frames,start_time";
    let probed = run(&dir, "ffprobe", &["-v", "error", "-count_frames", "-select_streams", "v", "-show_entries", entries, "-of", "default=nw=1", "made.mp4"]);
    let probed = String::from_utf8(probed).unwrap();
    for want in [
        "codec_name=h264", "width=480", "height=320", "pix_fmt=yuv420p", "color_range=tv", "color_space=bt709", "color_primaries=bt709",
        "color_transfer=bt709", "r_frame_rate=262144/4389", "nb_read_frames=150", "start_time=0.000000",
    ] {
        assert!(probed.lines().any(|line| line == want), "no {want} in:\n{probed}");
    }
    // (Of the frames themselves: a stream's `has_b_frames` is a guess where its header doesn't say, as Windows' don't.)
    let types = run(&dir, "ffprobe", &["-v", "error", "-select_streams", "v", "-show_entries", "frame=pict_type", "-of", "csv=p=0", "made.mp4"]);
    let types = String::from_utf8(types).unwrap();
    assert!(types.contains('P') && !types.contains('B'), "the frames' types: {types}");
    let quiet = ["-v", "error", "-nostdin", "-i", "made.mp4"];
    let decoded = run(&dir, "ffmpeg", &[&quiet[..], &["-map", "0:v", "-f", "rawvideo", "-pix_fmt", "nv12", "-fps_mode", "passthrough", "-"]].concat());
    assert_eq!(decoded.len(), given.pictures.len());
    let off = decoded.iter().zip(&given.pictures).map(|(a, b)| a.abs_diff(*b) as u64).sum::<u64>() as f64 / decoded.len() as f64;
    eprintln!("{} bytes; the pictures are {off:.3} off a byte", given.file.len());
    assert!(off < 3.0, "the pictures are {off} off a byte");
    for (t, sound) in given.sounds.iter().enumerate() {
        let heard: Vec<f32> = run(&dir, "ffmpeg", &[&quiet[..], &["-map", &format!("0:a:{t}"), "-f", "f32le", "-"]].concat())
            .chunks_exact(8)
            .map(|s| f32::from_le_bytes(s[..4].try_into().unwrap()))
            .collect();
        // (An edit's length is in the movie's milliseconds: to within one. An ffmpeg before 7 plays the last AAC
        // frame to its end.)
        assert!((sound.len() - 48..=sound.len() + 1024 + 48).contains(&heard.len()), "track {t}: {} samples decoded of {}", heard.len(), sound.len());
        let along = |lag: i64| -> f64 { (4000..sound.len() as i64 - 4000).map(|n| heard[(n + lag) as usize] as f64 * sound[n as usize][0] as f64).sum() };
        let best = (-2200..=2200).max_by(|&a, &b| along(a).total_cmp(&along(b))).unwrap();
        assert_eq!(best, 0, "track {t} is {best} samples off the sound given");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// Pictures as large as a host asks for: two consoles' at ten times the frame.
#[test]
fn large_pictures_are_taken() {
    for (width, height) in [(4800, 1600), (5120, 3840)] {
        let settings = Settings { video: Video { width, height, ..VIDEO }, audio: None, info: Info::default(), ffmpeg: None };
        let mut encoder = Encoder::start(settings, Vec::new()).unwrap_or_else(|e| panic!("{width}x{height}: {e}"));
        for _ in 0..3 {
            encoder.frame(vec![128; (width * height * 3 / 2) as usize], &[]).unwrap_or_else(|e| panic!("{width}x{height}: {e}"));
        }
        encoder.finish().unwrap_or_else(|e| panic!("{width}x{height}: {e}"));
    }
}

/// What no platform's codecs take is refused before they start.
#[test]
fn what_cant_be_made_is_refused() {
    let refused = |video: Video, rate: u32| {
        let settings = Settings { video, audio: Some(Audio { sample_rate: rate, tracks: 1 }), info: Info::default(), ffmpeg: None };
        Encoder::start(settings, Vec::new()).err().expect("refused").to_string()
    };
    assert_eq!(refused(Video { width: 481, ..VIDEO }, 48_000), "the encoder: a picture of 481x320: 4:2:0 has even sides");
    assert_eq!(refused(Video { height: 0, ..VIDEO }, 48_000), "the encoder: a picture of 480x0: 4:2:0 has even sides");
    assert_eq!(refused(VIDEO, 32_768), "the encoder: sound at 32768 Hz: the codecs take 48000");
}
