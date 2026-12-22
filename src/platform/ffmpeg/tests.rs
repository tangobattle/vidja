use super::*;

/// The command lines are the ones the module states: the picture's, at the video's size and a tick's rate, and a
/// sound track's, at its rate.
#[test]
fn the_command_lines_are_as_stated() {
    let said = |arguments: Vec<OsString>| arguments.iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ");
    let (video, audio) = (Video { width: 480, height: 320, frame_time: (4389, 262_144) }, Audio { sample_rate: 48_000, tracks: 2 });
    assert_eq!(
        said(picture_arguments(&video)),
        "-hide_banner -nostdin -loglevel error \
         -f rawvideo -pixel_format nv12 -video_size 480x320 -framerate 262144/4389 -i pipe:0 \
         -c:v libx264 -preset medium -tune animation -crf 16 -g 120 -bf 0 \
         -x264-params aud=1:colorprim=bt709:transfer=bt709:colormatrix=bt709:range=tv \
         -f h264 pipe:1"
    );
    assert_eq!(
        said(sound_arguments(&audio)),
        "-hide_banner -nostdin -loglevel error -f f32le -sample_rate 48000 -ch_layout stereo -i pipe:0 -c:a aac -b:a 192000 \
         -f adts pipe:1"
    );
}

/// The ffmpeg found: `$NETTAI_FFMPEG` as it is, else the one beside the
/// program before the path's, else the path's; never one in a relative
/// folder of the path; found nowhere, the place beside the program.
#[test]
fn ffmpeg_is_found_beside_the_program_first() {
    let dir = scratch("find");
    let name = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    let (program, installed, here) = (dir.join("program"), dir.join("installed"), dir.join("here"));
    for folder in [&program, &installed, &here] {
        std::fs::create_dir_all(folder).unwrap();
    }
    std::fs::write(installed.join(name), "").unwrap();
    std::fs::write(here.join(name), "").unwrap();
    let path = |dirs: &[&Path]| std::env::join_paths(dirs).unwrap();
    assert_eq!(found_ffmpeg(Some("mine".into()), Some(&program), &path(&[&installed]), &[]), PathBuf::from("mine"));
    // Nothing beside the program: the path's.
    assert_eq!(found_ffmpeg(None, Some(&program), &path(&[&installed]), &[]), installed.join(name));
    // Bundled beside the program: that one, before the path's.
    std::fs::write(program.join(name), "").unwrap();
    assert_eq!(found_ffmpeg(None, Some(&program), &path(&[&installed]), &[]), program.join(name));
    std::fs::remove_file(program.join(name)).unwrap();
    // A relative folder of the path is passed by, though it has one (the
    // scratch folder, from the working directory: up to the root and down).
    #[cfg(unix)]
    {
        let cwd = std::env::current_dir().unwrap();
        let mut relative: PathBuf = std::iter::repeat_n("..", cwd.components().count() - 1).collect();
        relative.push(here.strip_prefix("/").unwrap());
        assert!(relative.is_relative() && relative.join(name).is_file());
        assert_eq!(found_ffmpeg(None, Some(&program), &path(&[&relative]), &[]), program.join(name));
    }
    // A package manager's folder, after the path's.
    let usual = installed.to_str().unwrap();
    assert_eq!(found_ffmpeg(None, Some(&program), &path(&[]), &[usual]), installed.join(name));
    // Found nowhere: the place beside the program.
    assert_eq!(found_ffmpeg(None, Some(&program), &path(&[]), &[]), program.join(name));
    let _ = std::fs::remove_dir_all(&dir);
}

/// One of these tests at a time: each starts a child, and a stand-in
/// written while another test's child is between its fork and its exec
/// can't be run on Linux ("text file busy").
fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A video as the tests' stand-ins take it: a picture of 2 by 2 (6 bytes of NV12), one sound track.
fn small() -> (Video, Option<Audio>) {
    (Video { width: 2, height: 2, frame_time: (4389, 262_144) }, Some(Audio { sample_rate: 48_000, tracks: 1 }))
}

/// An ffmpeg that isn't there is said as that.
#[test]
fn no_ffmpeg_is_said() {
    let _turn = one_at_a_time();
    let dir = scratch("none");
    let (video, audio) = small();
    assert!(matches!(Ffmpeg::start(&dir.join("no-such-ffmpeg"), video, audio), Err(Error::NoFfmpeg(_))));
    let _ = std::fs::remove_dir_all(dir);
}

/// A folder of this test's own under the system's temporary one.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("vidja-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The encoder's dealings with its children, with stand-ins for ffmpeg (shell scripts that take its arguments): one
/// that keeps what it is written, one that fails saying why, one that says the disk is full, one that closes its
/// input, one that never ends.
#[cfg(unix)]
mod with_a_stand_in {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A program in `dir` that runs `script` (a shell's, its arguments ffmpeg's), as ffmpeg.
    fn stand_in(dir: &Path, script: &str) -> PathBuf {
        let program = dir.join("stand-in-ffmpeg");
        std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        program
    }

    /// The stand-in started, and written `frames` frames of the small stream (what writing them said).
    fn fed(program: &Path, frames: usize) -> (Box<dyn Codecs>, Result<(), Error>) {
        let (video, audio) = small();
        let mut ffmpeg: Box<dyn Codecs> = Box::new(Ffmpeg::start(program, video, audio).unwrap());
        let sound = [[0.25f32, -0.25]; 804];
        let written = (0..frames).try_for_each(|_| ffmpeg.frame(vec![7u8; 6], &[&sound[..]]).map(drop));
        (ffmpeg, written)
    }

    /// Each child is written its own track and nothing else: the picture's child the frames' NV12 one after
    /// another, each sound track's child that track's samples, 32-bit little-endian floats, left then right.
    #[test]
    fn each_child_is_written_its_own_track() {
        let _turn = one_at_a_time();
        let dir = scratch("tracks");
        // (Each keeps its input in a file named for its input's format, and the track's place for a sound's.)
        let keeper = stand_in(&dir, &format!("case \"$6\" in rawvideo) cat > '{0}/picture';; *) cat > \"{0}/sound.$$\";; esac", dir.display()));
        let (video, _) = small();
        let audio = Some(Audio { sample_rate: 48_000, tracks: 2 });
        let mut ffmpeg: Box<dyn Codecs> = Box::new(Ffmpeg::start(&keeper, video, audio).unwrap());
        let (left, right) = ([[0.25f32, -0.5]; 3], [[1.0f32, 0.125]; 2]);
        for n in 0..4u8 {
            ffmpeg.frame(vec![n; 6], &[&left[..], &right[..]]).unwrap();
        }
        // (Nothing came back: the stand-in says nothing.)
        let finished = ffmpeg.finish();
        assert!(matches!(&finished, Ok(coded) if coded.is_empty()), "{finished:?}");
        let picture = std::fs::read(dir.join("picture")).unwrap();
        assert_eq!(picture, (0..4u8).flat_map(|n| [n; 6]).collect::<Vec<_>>());
        let bytes = |sound: &[[f32; 2]]| -> Vec<u8> { (0..4).flat_map(|_| sound.iter().flatten().flat_map(|s| s.to_le_bytes())).collect() };
        let mut sounds: Vec<Vec<u8>> = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("sound.")).map(|e| std::fs::read(e.path()).unwrap()).collect();
        sounds.sort_by_key(Vec::len);
        assert_eq!(sounds, [bytes(&right), bytes(&left)]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An ffmpeg that fails is said with its exit code and what it wrote to its standard error, whether it fails at
    /// the end or closes its input in mid-stream; one that says the disk is full is the disk's error.
    #[test]
    fn a_failure_is_said_with_what_ffmpeg_said() {
        let _turn = one_at_a_time();
        let dir = scratch("failed");
        // At the end, having read everything.
        let (ffmpeg, written) = fed(&stand_in(&dir, "cat > /dev/null; echo 'Unknown encoder libx264' >&2; exit 8"), 30);
        written.unwrap();
        match ffmpeg.finish() {
            Err(Error::FfmpegFailed { code: Some(8), log }) => assert_eq!(log, "Unknown encoder libx264\n"),
            other => panic!("{other:?}"),
        }
        // In mid-stream: the pipe closes under the writer.
        let (_, written) = fed(&stand_in(&dir, "echo 'pipe:0: Invalid data found when processing input' >&2; exit 183"), 20_000);
        match written {
            Err(Error::FfmpegFailed { code: Some(183), log }) => assert_eq!(log, "pipe:0: Invalid data found when processing input\n"),
            other => panic!("{other:?}"),
        }
        // The disk full.
        let (ffmpeg, written) = fed(&stand_in(&dir, "cat > /dev/null; echo 'Error writing trailer: No space left on device' >&2; exit 228"), 30);
        written.unwrap();
        match ffmpeg.finish() {
            Err(Error::Disk(e)) => assert!(e.to_string().contains("No space left on device")),
            other => panic!("{other:?}"),
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Canceled, the child is stopped, one that would never end too.
    #[test]
    fn canceled_the_child_is_stopped() {
        let _turn = one_at_a_time();
        let dir = scratch("canceled");
        let (ffmpeg, written) = fed(&stand_in(&dir, "exec sleep 600"), 1);
        written.unwrap();
        let started = std::time::Instant::now();
        ffmpeg.cancel();
        assert!(started.elapsed().as_secs() < 60, "the child wasn't stopped");
        let _ = std::fs::remove_dir_all(dir);
    }
}
