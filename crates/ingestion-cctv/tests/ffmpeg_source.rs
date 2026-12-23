//! `FfmpegSource` against real child processes. The tests that decode video
//! need `ffmpeg` on the machine and say so when they skip.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use chrono::{DateTime, TimeZone, Utc};
use common_types::{CameraId, FrameView};
use ingestion_cctv::{CctvError, FfmpegOptions, FfmpegSource, SourceAdapter, VideoInput};

const PASSWORD: &str = "hunter2";

/// Stand-ins for ffmpeg. Written once, before any test starts a child: a
/// script that is open for writing in a freshly forked child can't be run.
struct Fakes {
    dir: tempfile::TempDir,
}

static FAKES: LazyLock<Fakes> = LazyLock::new(|| {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, body: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    // Two 64x36 frames, then silence.
    write(
        "stalls",
        "echo $$ > \"$0.pid\"\nhead -c 13824 /dev/zero\nexec sleep 60",
    );
    write("hangs", "echo $$ > \"$0.pid\"\nexec sleep 60");
    // One and a half frames, a message with the address in it, then failure.
    write(
        "breaks",
        "head -c 10368 /dev/zero\necho \"$* 401 unauthorised\" >&2\nexit 1",
    );
    write(
        "chatty",
        "yes 'some long warning' | head -c 500000 >&2\nhead -c 6912 /dev/zero",
    );
    std::fs::write(dir.path().join("clip.avi"), b"x").unwrap();
    Fakes { dir }
});

fn fake(name: &str) -> PathBuf {
    FAKES.dir.path().join(name)
}

fn start() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 23, 6, 0, 0).unwrap()
}

fn options(program: &Path) -> FfmpegOptions {
    FfmpegOptions {
        stall_after: Duration::from_millis(400),
        program: program.to_path_buf(),
        ..FfmpegOptions::new(5.0, 64, 36)
    }
}

fn open(address: &str, o: FfmpegOptions) -> Result<FfmpegSource, CctvError> {
    FfmpegSource::open(
        CameraId::try_new("yard").unwrap(),
        VideoInput::parse(address)?,
        o,
    )
}

/// A process that is gone or only waits to be cleared away.
fn is_dead(pid: &str) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .map_or(true, |s| s.rsplit(')').next().unwrap().starts_with(" Z"))
}

async fn wait_for_pid(file: &Path) -> String {
    let begun = Instant::now();
    loop {
        match std::fs::read_to_string(file) {
            Ok(s) if s.ends_with('\n') => return s.trim().to_string(),
            _ => assert!(begun.elapsed() < Duration::from_secs(10), "no child"),
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn a_stalled_camera_is_reported_and_opened_again() {
    let o = options(&fake("stalls"));
    let mut src = open(&format!("rtsp://u:{PASSWORD}@cam/1"), o).unwrap();
    assert!(src.is_live());
    // Two frames may come at once and the second is then dropped as late.
    let first = src.next_frame().await.unwrap().unwrap();
    assert_eq!((first.width, first.height), (64, 36));
    assert!(first.validate());
    let mut result = src.next_frame().await.unwrap();
    if result.is_ok() {
        result = src.next_frame().await.unwrap();
    }
    let err = result.err().unwrap();
    assert!(matches!(err, CctvError::CameraStalled { .. }), "{err}");
    let old = wait_for_pid(&fake("stalls.pid")).await;
    assert!(is_dead(&old), "the stalled child must be stopped");

    let again = src.next_frame().await.unwrap().unwrap();
    assert!(again.ts.stream_pts > first.ts.stream_pts);
    assert_ne!(wait_for_pid(&fake("stalls.pid")).await, old);
}

#[tokio::test]
async fn dropping_the_source_stops_the_child() {
    let src = open("http://cam/live", options(&fake("hangs"))).unwrap();
    let pid = wait_for_pid(&fake("hangs.pid")).await;
    assert!(!is_dead(&pid));
    drop(src);
    assert!(is_dead(&pid));
}

#[tokio::test]
async fn a_broken_stream_never_shows_the_password() {
    let o = options(&fake("breaks"));
    let mut src = open(&format!("rtsp://u:{PASSWORD}@cam/1"), o).unwrap();
    assert!(src.next_frame().await.unwrap().is_ok());
    let err = src.next_frame().await.unwrap().err().unwrap();
    assert_eq!(
        err.to_string(),
        "camera 'yard' stopped: the video broke off"
    );
    assert!(!format!("{err:?}").contains(PASSWORD));
}

#[tokio::test]
async fn a_recording_that_breaks_reports_once_and_then_ends() {
    let clip = fake("clip.avi");
    let mut src = open(clip.to_str().unwrap(), options(&fake("breaks"))).unwrap();
    assert!(src.next_frame().await.unwrap().is_ok());
    assert!(src.next_frame().await.unwrap().is_err());
    assert!(src.next_frame().await.is_none());
}

#[tokio::test]
async fn many_messages_do_not_block_the_video() {
    let clip = fake("clip.avi");
    let mut src = open(clip.to_str().unwrap(), options(&fake("chatty"))).unwrap();
    assert!(src.next_frame().await.unwrap().is_ok());
    assert!(src.next_frame().await.is_none());
}

#[test]
fn missing_program_missing_file_and_bad_sizes_are_clear() {
    let o = options(Path::new("/nowhere/ffmpeg"));
    let err = open("rtsp://cam/1", o.clone()).err().unwrap();
    assert!(matches!(err, CctvError::FfmpegMissing(_)));
    assert!(err.to_string().contains("Install ffmpeg"), "{err}");

    let err = open("no-such-clip.avi", o.clone()).err().unwrap();
    assert!(err.to_string().contains("no video file"), "{err}");

    let mut bad = o.clone();
    bad.fps = f32::NAN;
    assert!(open("rtsp://cam/1", bad).is_err());
    let mut bad = o;
    bad.width = 100_000;
    assert!(open("rtsp://cam/1", bad).is_err());
}

// ---- With the real ffmpeg --------------------------------------------------

fn have_ffmpeg() -> bool {
    LazyLock::force(&FAKES);
    let found = Command::new("ffmpeg")
        .arg("-version")
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !found {
        eprintln!("NOTICE: ffmpeg is not installed, so real decoding was not tested");
    }
    found
}

/// One second red, then one second blue, 128x36, without loss.
fn clip(dir: &Path) -> PathBuf {
    let path = dir.join("-clip:1.mkv");
    let status = Command::new("ffmpeg")
        .args(["-nostdin", "-loglevel", "error"])
        .args(["-f", "lavfi", "-i", "color=c=red:s=128x36:r=10:d=1"])
        .args(["-f", "lavfi", "-i", "color=c=blue:s=128x36:r=10:d=1"])
        .args(["-filter_complex", "[0][1]concat=n=2:v=1,format=bgr0"])
        .args(["-c:v", "ffv1"])
        .arg(format!("file:{}", path.display()))
        .status()
        .unwrap();
    assert!(status.success());
    path
}

fn real(width: u32, height: u32) -> FfmpegOptions {
    FfmpegOptions {
        recorded_at: Some(start()),
        ..FfmpegOptions::new(5.0, width, height)
    }
}

fn pixel(f: &FrameView, x: usize, y: usize) -> [u8; 3] {
    let i = 3 * (y * f.width as usize + x);
    [f.data[i], f.data[i + 1], f.data[i + 2]]
}

fn check_clip(frames: &[FrameView]) {
    assert_eq!(frames.len(), 10, "two seconds at 5 frames a second");
    for (i, f) in frames.iter().enumerate() {
        assert!(f.validate());
        let colour = pixel(f, 60, 10);
        let want = if i < 5 { [0, 0, 254] } else { [254, 0, 0] };
        let near = colour
            .iter()
            .zip(want)
            .all(|(&a, b): (&u8, i32)| (i32::from(a) - b).abs() < 6);
        assert!(near, "frame {i} is {colour:?} in BGR order");
        assert_eq!(pixel(f, 60, 60), [0, 0, 0], "black below the wide picture");
        assert_eq!((f.ts.utc - start()).num_milliseconds(), 200 * i as i64);
    }
}

async fn read_all(mut src: FfmpegSource) -> Vec<FrameView> {
    let mut out = Vec::new();
    while let Some(f) = src.next_frame().await {
        out.push(f.unwrap());
    }
    out
}

#[tokio::test]
async fn decodes_a_real_file_with_an_awkward_name() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = clip(dir.path());
    let src = open(path.to_str().unwrap(), real(128, 72)).unwrap();
    check_clip(&read_all(src).await);
}

#[tokio::test]
async fn a_file_that_is_no_video_says_so() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("broken.mp4");
    std::fs::write(&path, [0xA5u8, 0x03, 0x77, 0xFE].repeat(500)).unwrap();
    let mut src = open(path.to_str().unwrap(), real(128, 72)).unwrap();
    let err = src.next_frame().await.unwrap().err().unwrap();
    assert_eq!(
        err.to_string(),
        "camera 'yard' stopped: what it sends is not a video"
    );
    assert!(src.next_frame().await.is_none());
}

/// Answers every request with `head` and `body`, then keeps the line open.
fn serve(head: &'static str, body: Vec<u8>, hold: Duration) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            let body = body.clone();
            std::thread::spawn(move || {
                let _ = stream.read(&mut [0u8; 4096]);
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
                std::thread::sleep(hold);
            });
        }
    });
    address.to_string()
}

const OK: &str = "HTTP/1.0 200 OK\r\nContent-Type: video/x-matroska\r\n\r\n";

#[tokio::test]
async fn decodes_video_over_http() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let bytes = std::fs::read(clip(dir.path())).unwrap();
    let host = serve(OK, bytes, Duration::ZERO);
    let src = open(&format!("http://u:{PASSWORD}@{host}/v.mkv"), real(128, 72)).unwrap();
    check_clip(&read_all(src).await);
}

#[tokio::test]
async fn a_wrong_password_is_named_without_showing_it() {
    if !have_ffmpeg() {
        return;
    }
    let no = "HTTP/1.0 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"cam\"\r\n\r\n";
    let host = serve(no, Vec::new(), Duration::ZERO);
    let mut src = open(&format!("http://u:{PASSWORD}@{host}/v"), real(128, 72)).unwrap();
    let err = src.next_frame().await.unwrap().err().unwrap();
    assert!(err.to_string().contains("user name or password"), "{err}");
    assert!(!format!("{err:?}{err}").contains(PASSWORD));
}

#[tokio::test]
async fn a_camera_that_goes_quiet_trips_the_watchdog() {
    if !have_ffmpeg() {
        return;
    }
    let host = serve(OK, Vec::new(), Duration::from_secs(30));
    let mut o = FfmpegOptions::new(5.0, 128, 72);
    o.stall_after = Duration::from_secs(1);
    let mut src = open(&format!("http://{host}/live"), o).unwrap();
    let begun = Instant::now();
    let err = src.next_frame().await.unwrap().err().unwrap();
    assert!(matches!(err, CctvError::CameraStalled { .. }), "{err}");
    assert!(begun.elapsed() < Duration::from_secs(5));
}
