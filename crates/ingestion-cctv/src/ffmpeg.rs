//! Real video through the system's `ffmpeg`: network cameras, a USB camera
//! or a recording, decoded to BGR frames of a chosen size and rate.
//!
//! What has been tried: the tests cover recordings and HTTP video. RTSP is not
//! covered by any test. It was tried by hand once against a small home-made
//! server on the same machine (login, H.264 over TCP, a stall and a reconnect),
//! and never against a real camera. USB cameras have not been tried at all.
//!
//! The address goes to `ffmpeg` as a command-line argument, so while a camera
//! runs, its password is visible to other users of the same machine in the
//! process list. It never appears in errors, logs or `Debug` output.

use std::fmt;
use std::io::{BufReader, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};
use std::thread::JoinHandle;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use common_types::{CameraId, EdgeStamp, FrameView, PixelFormat};
use tokio::sync::mpsc::{Receiver, Sender, channel};

use crate::error::CctvError;
use crate::source::{SourceAdapter, SourceProps};

/// Largest side accepted for the decoded picture, to bound memory.
const MAX_SIDE: u32 = 4096;

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputKind {
    Rtsp,
    Http,
    UsbCamera,
    Recording,
}

/// A checked video address. `Debug` and `Display` never show a network
/// address, because it may carry a password.
#[derive(Clone, PartialEq, Eq)]
pub struct VideoInput {
    kind: InputKind,
    address: String,
}

impl VideoInput {
    /// Accepts `rtsp://`, `rtsps://`, `http://`, `https://`, `/dev/videoN` or
    /// the path of a video file.
    pub fn parse(text: &str) -> Result<Self, CctvError> {
        let refuse = |why: &str| Err(CctvError::UnsupportedSource(why.to_string()));
        if text.trim().is_empty() {
            return refuse("the address is empty");
        }
        if text.chars().any(char::is_control) {
            return refuse("the address holds a line break or another control character");
        }
        let kind = match text.split_once("://") {
            Some((scheme, rest)) => {
                let kind = match scheme.to_ascii_lowercase().as_str() {
                    "rtsp" | "rtsps" => InputKind::Rtsp,
                    "http" | "https" => InputKind::Http,
                    _ => {
                        return refuse(
                            "only rtsp, rtsps, http and https addresses, /dev/video devices and video files are allowed",
                        );
                    }
                };
                if rest.is_empty() || rest.starts_with('/') {
                    return refuse("the address has no camera name in it");
                }
                kind
            }
            None if is_usb_camera(text) => InputKind::UsbCamera,
            None => InputKind::Recording,
        };
        Ok(Self {
            kind,
            address: text.to_string(),
        })
    }

    /// Arguments that open this input. Fixed options are chosen here; the
    /// address is only ever the value after `-i`.
    fn arguments(&self) -> Vec<String> {
        let (options, address): (&[&str], String) = match self.kind {
            // The whitelists stop a playlist or a redirect from making ffmpeg
            // read other things, such as local files.
            InputKind::Rtsp => (
                &[
                    "-protocol_whitelist",
                    "rtsp,rtsps,rtp,srtp,udp,tcp,tls,http,https,httpproxy,crypto",
                    "-rtsp_transport",
                    "tcp",
                ],
                self.address.clone(),
            ),
            InputKind::Http => (
                &["-protocol_whitelist", "http,https,httpproxy,tcp,tls,crypto"],
                self.address.clone(),
            ),
            InputKind::UsbCamera => (&["-f", "v4l2"], self.address.clone()),
            // `file:` keeps names like `-x.avi` or `concat:a` plain file names.
            InputKind::Recording => (
                &["-protocol_whitelist", "file"],
                format!("file:{}", self.address),
            ),
        };
        let mut args: Vec<String> = options.iter().map(ToString::to_string).collect();
        args.extend(["-i".to_string(), address]);
        args
    }
}

fn is_usb_camera(text: &str) -> bool {
    text.strip_prefix("/dev/video")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

impl fmt::Display for VideoInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            InputKind::Rtsp => f.write_str("network camera (RTSP, address hidden)"),
            InputKind::Http => f.write_str("network video (HTTP, address hidden)"),
            InputKind::UsbCamera | InputKind::Recording => f.write_str(&self.address),
        }
    }
}

impl fmt::Debug for VideoInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VideoInput({self})")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FfmpegOptions {
    /// Frames per second handed on, whatever the camera sends.
    pub fps: f32,
    /// The picture is fitted into this size without changing its shape. Any
    /// space left over is black, on the right or below.
    pub width: u32,
    pub height: u32,
    /// No frame for this long means the camera has stalled.
    pub stall_after: Duration,
    /// When a recording was made. Its frames then get times counted from here
    /// and none is skipped. `None` means live: frames get the time they arrive,
    /// late ones are dropped, and a lost camera is opened again. A file is
    /// always a recording; with `None` it counts from the moment it is opened.
    pub recorded_at: Option<DateTime<Utc>>,
    pub program: PathBuf,
}

impl FfmpegOptions {
    pub fn new(fps: f32, width: u32, height: u32) -> Self {
        Self {
            fps,
            width,
            height,
            stall_after: Duration::from_secs(10),
            recorded_at: None,
            program: PathBuf::from("ffmpeg"),
        }
    }
}

/// How frames get their time.
#[derive(Debug, Clone, Copy)]
enum Clock {
    Live,
    Recording { start: DateTime<Utc> },
}

/// Decodes one camera or recording in a child process.
///
/// After an error a live source starts `ffmpeg` again on the next call; a
/// recording ends. The caller decides how long to wait in between.
pub struct FfmpegSource {
    camera: CameraId,
    input: VideoInput,
    options: FfmpegOptions,
    clock: Clock,
    running: Option<Running>,
    /// Frames numbered on across restarts.
    next_pts: u64,
    ended: bool,
}

struct Running {
    child: Child,
    frames: Receiver<FrameView>,
    last_words: Option<JoinHandle<Vec<u8>>>,
    got_frame: bool,
}

impl Drop for Running {
    fn drop(&mut self) {
        // Both fail only if the child is already gone.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl FfmpegSource {
    pub fn open(
        camera: CameraId,
        input: VideoInput,
        options: FfmpegOptions,
    ) -> Result<Self, CctvError> {
        let (w, h) = (options.width, options.height);
        if w < 64 || h < 36 {
            return Err(CctvError::FrameTooSmall {
                width: w,
                height: h,
            });
        }
        let refuse = |why: String| Err(CctvError::UnsupportedSource(why));
        if w > MAX_SIDE || h > MAX_SIDE {
            return refuse(format!("a side may have at most {MAX_SIDE} pixels"));
        }
        if !(options.fps > 0.0 && options.fps <= 60.0) {
            return refuse("the frame rate must be above 0 and at most 60".to_string());
        }
        if options.stall_after.is_zero() {
            return refuse("the stall time must be above 0".to_string());
        }
        if input.kind == InputKind::Recording && !Path::new(&input.address).is_file() {
            return refuse(format!("there is no video file at {input}"));
        }
        let clock = match options.recorded_at {
            Some(start) => Clock::Recording { start },
            None if input.kind == InputKind::Recording => Clock::Recording { start: Utc::now() },
            None => Clock::Live,
        };
        let mut source = Self {
            camera,
            input,
            options,
            clock,
            running: None,
            next_pts: 0,
            ended: false,
        };
        // Started here so that a missing ffmpeg is known at once.
        source.running = Some(source.start()?);
        Ok(source)
    }

    pub fn is_live(&self) -> bool {
        matches!(self.clock, Clock::Live)
    }

    fn start(&self) -> Result<Running, CctvError> {
        let o = &self.options;
        let filter = format!(
            "fps={fps},scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:0:0",
            fps = o.fps,
            w = o.width,
            h = o.height,
        );
        let mut child = Command::new(&o.program)
            .args(["-nostdin", "-hide_banner", "-loglevel", "error"])
            .args(self.input.arguments())
            .args(["-map", "0:v:0", "-vf", &filter])
            .args(["-pix_fmt", "bgr24", "-f", "rawvideo", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| match e.kind() {
                ErrorKind::NotFound => CctvError::FfmpegMissing(o.program.clone()),
                kind => self.lost(&format!("ffmpeg could not be started ({kind})")),
            })?;

        let (send, frames) = channel(1);
        if let Some(stdout) = child.stdout.take() {
            let reader = FrameReader {
                camera: self.camera.clone(),
                size: (o.width, o.height),
                fps: f64::from(o.fps),
                clock: self.clock,
                next_pts: self.next_pts,
            };
            std::thread::spawn(move || reader.run(stdout, &send));
        }
        let last_words = child.stderr.take().map(|e| std::thread::spawn(|| tail(e)));
        Ok(Running {
            child,
            frames,
            last_words,
            got_frame: false,
        })
    }

    fn lost(&self, reason: &str) -> CctvError {
        CctvError::CameraLost {
            camera: self.camera.to_string(),
            reason: reason.to_string(),
        }
    }

    /// Why the stream is over. `None` is the normal end of a recording.
    async fn why_ended(&self, mut run: Running) -> Option<CctvError> {
        // The output is closed, so the child is exiting; don't wait for long.
        let mut status = None;
        for _ in 0..50 {
            status = run.child.try_wait().ok().flatten();
            if status.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let clean = status.is_some_and(|s| s.success());
        if clean && run.got_frame && !self.is_live() {
            return None;
        }
        let _ = run.child.kill();
        let words = run
            .last_words
            .take()
            .and_then(|t| t.join().ok())
            .unwrap_or_default();
        let words = String::from_utf8_lossy(&words).replace(&self.input.address, "");
        Some(self.lost(plain_reason(&words, run.got_frame)))
    }
}

#[async_trait]
impl SourceAdapter for FfmpegSource {
    async fn next_frame(&mut self) -> Option<Result<FrameView, CctvError>> {
        if self.ended {
            return None;
        }
        if self.running.is_none() {
            match self.start() {
                Ok(run) => self.running = Some(run),
                Err(e) => return Some(Err(e)),
            }
        }
        // `running` stays in place while waiting, so a caller may give up on
        // this future and ask again.
        let run = self.running.as_mut()?;
        let waited = tokio::time::timeout(self.options.stall_after, run.frames.recv()).await;
        if let Ok(Some(frame)) = waited {
            self.next_pts = frame.ts.stream_pts + 1;
            run.got_frame = true;
            return Some(Ok(frame));
        }
        let run = self.running.take()?;
        self.ended = !self.is_live();
        if waited.is_err() {
            return Some(Err(CctvError::CameraStalled {
                camera: self.camera.to_string(),
                seconds: self.options.stall_after.as_secs(),
            }));
        }
        self.why_ended(run).await.map(Err)
    }

    fn props(&self) -> SourceProps {
        SourceProps {
            fps: self.options.fps,
            width: self.options.width,
            height: self.options.height,
        }
    }
}

struct FrameReader {
    camera: CameraId,
    size: (u32, u32),
    fps: f64,
    clock: Clock,
    next_pts: u64,
}

impl FrameReader {
    /// Reads whole frames until the stream or the receiver is gone.
    fn run(mut self, stdout: ChildStdout, send: &Sender<FrameView>) {
        let bytes = 3 * self.size.0 as usize * self.size.1 as usize;
        let mut stdout = BufReader::with_capacity(1 << 16, stdout);
        loop {
            let mut data = vec![0u8; bytes];
            if stdout.read_exact(&mut data).is_err() {
                return;
            }
            let pts = self.next_pts;
            self.next_pts += 1;
            let utc = match self.clock {
                Clock::Live => Utc::now(),
                Clock::Recording { start } => {
                    let ms = (pts as f64 * 1000.0 / self.fps).round() as i64;
                    start + chrono::Duration::milliseconds(ms)
                }
            };
            let frame = FrameView {
                camera_id: self.camera.clone(),
                ts: EdgeStamp::new(utc, pts, 0, true),
                width: self.size.0,
                height: self.size.1,
                format: PixelFormat::Bgr8,
                data,
            };
            let gone = match self.clock {
                // Still busy with the last frame: skip this one rather than
                // fall further and further behind the camera.
                Clock::Live => send
                    .try_send(frame)
                    .is_err_and(|e| matches!(e, tokio::sync::mpsc::error::TrySendError::Closed(_))),
                Clock::Recording { .. } => send.blocking_send(frame).is_err(),
            };
            if gone {
                return;
            }
        }
    }
}

/// Reads ffmpeg's messages to the end, so it never blocks on them, and keeps
/// the last few kilobytes.
fn tail(mut stderr: ChildStderr) -> Vec<u8> {
    const KEEP: usize = 4096;
    let mut kept = Vec::new();
    let mut chunk = [0u8; 1024];
    while let Ok(n @ 1..) = stderr.read(&mut chunk) {
        kept.extend_from_slice(&chunk[..n]);
        if kept.len() > KEEP {
            kept.drain(..kept.len() - KEEP);
        }
    }
    kept
}

/// ffmpeg repeats the full address, password included, in its messages. So
/// they are matched against known causes and never passed on.
fn plain_reason(words: &str, got_frame: bool) -> &'static str {
    let words = words.to_ascii_lowercase();
    let has = |s: &str| words.contains(s);
    if has("401 unauthorized") || has("authorization failed") || has("403 forbidden") {
        "it refused the user name or password"
    } else if has("404 not found") || has("no such file") {
        "there is no video at this address"
    } else if has("connection refused") || has("no route to host") || has("unreachable") {
        "it can't be reached on the network"
    } else if has("failed to resolve") || has("name or service not known") {
        "its network name is not known"
    } else if has("timed out") {
        "it did not answer in time"
    } else if has("matches no streams") || has("invalid data") {
        "what it sends is not a video"
    } else if got_frame {
        "the video broke off"
    } else {
        "ffmpeg could not open it"
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    const SECRET: &str = "rtsp://admin:hunter2@10.0.0.9:554/ch1?token=abc";

    #[test]
    fn only_known_kinds_of_address_are_accepted() {
        for ok in [
            SECRET,
            "RTSPS://cam/1",
            "http://cam/video.mjpg",
            "https://cam/a.m3u8",
            "/dev/video0",
            "clips/yard.avi",
        ] {
            VideoInput::parse(ok).unwrap();
        }
        for bad in [
            "",
            "  ",
            "ftp://host/a",
            "file:///etc/passwd",
            "gopher://x",
            "rtsp://",
            "http:///x",
            "rtsp://cam/1\n-y",
        ] {
            assert!(VideoInput::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn an_address_can_never_become_an_option_or_another_protocol() {
        for name in ["-y", "-i", "concat:a|b", "data:x", "pipe:0"] {
            let args = VideoInput::parse(name).unwrap().arguments();
            let i = args.iter().position(|a| a == "-i").unwrap();
            assert_eq!(args[i + 1], format!("file:{name}"));
            assert_eq!(args.len(), i + 2, "nothing follows the address");
        }
        // Not a device number, so just a file name.
        let odd = VideoInput::parse("/dev/video0 -y").unwrap();
        assert_eq!(odd.arguments().last().unwrap(), "file:/dev/video0 -y");
    }

    #[test]
    fn passwords_stay_out_of_everything_printable() {
        let input = VideoInput::parse(SECRET).unwrap();
        let bad = VideoInput::parse("admin:hunter2@ftp://10.0.0.9/a").unwrap_err();
        let shown = format!("{input} {input:?} {bad} {bad:?}");
        for part in ["admin", "hunter2", "10.0.0.9", "token", "abc"] {
            assert!(!shown.contains(part), "{shown}");
        }
    }

    #[test]
    fn reasons_are_plain_words() {
        let r = |w| plain_reason(w, false);
        assert_eq!(
            r("[rtsp] method DESCRIBE failed: 401 Unauthorized"),
            "it refused the user name or password"
        );
        assert_eq!(
            r("Error opening input: Connection refused"),
            "it can't be reached on the network"
        );
        assert_eq!(r("something new"), "ffmpeg could not open it");
        assert_eq!(plain_reason("", true), "the video broke off");
    }
}
