//! `floor-watch run`: a real camera or recording, YOLOX, and a daily report.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use common_types::DetectError;
use floor_watch::{Alert, DailyReport, DetectorNote, FloorWatch, Pipeline, Step, WatchConfig};
use inference_engine::YoloxDetector;
use ingestion_cctv::{FfmpegOptions, FfmpegSource, VideoInput};

const HELP: &str = "\
floor-watch run --areas <file.json> --model <yolox.onnx> --report <out.json> --source <camera or file>

  --source  rtsp://, rtsps://, http:// or https:// address, /dev/videoN, or a video file.
            Leave it out to read it from FLOOR_WATCH_SOURCE, so that a camera
            password does not end up in the shell history.
  --start   When a recording began, like 2026-12-23T08:00:00+05:30.
            Without it a file counts as starting now.

Needs ffmpeg, and ORT_DYLIB_PATH set to the ONNX Runtime library.
The report is written as JSON and, beside it, as plain text. A live camera runs
until Ctrl-C. Its report is saved every five minutes, and each finished day gets
a file of its own.";

const SAVE_EVERY: Duration = Duration::from_secs(300);

type Failure = Box<dyn std::error::Error>;

struct Options {
    source: String,
    model: PathBuf,
    areas: PathBuf,
    report: PathBuf,
    start: Option<DateTime<Utc>>,
}

impl Options {
    fn read(mut args: impl Iterator<Item = String>) -> Result<Self, Failure> {
        if args.next().as_deref() != Some("run") {
            return Err(HELP.into());
        }
        let (mut source, mut model, mut areas, mut report, mut start) =
            (None, None, None, None, None);
        while let Some(name) = args.next() {
            let slot = match name.as_str() {
                "--source" => &mut source,
                "--model" => &mut model,
                "--areas" => &mut areas,
                "--report" => &mut report,
                "--start" => &mut start,
                _ => return Err(HELP.into()),
            };
            *slot = Some(
                args.next()
                    .ok_or_else(|| format!("{name} needs a value."))?,
            );
        }
        let need = |v: Option<String>, name: &str| v.ok_or_else(|| format!("{name} is missing."));
        let start = match start {
            Some(s) => Some(
                DateTime::parse_from_rfc3339(&s)
                    .map_err(|_| "--start must look like 2026-12-23T08:00:00+05:30.")?
                    .to_utc(),
            ),
            None => None,
        };
        Ok(Self {
            source: need(
                source.or_else(|| std::env::var("FLOOR_WATCH_SOURCE").ok()),
                "--source",
            )?,
            model: need(model, "--model")?.into(),
            areas: need(areas, "--areas")?.into(),
            report: need(report, "--report")?.into(),
            start,
        })
    }
}

fn detector_note(model: &str) -> DetectorNote {
    let mut limits = vec![
        "It misses people who are mostly hidden, cut off by the edge of the picture, or very small."
            .to_string(),
        "It can take a dummy or a hanging coat for a person.".to_string(),
    ];
    if model == "yolox_s" {
        limits.insert(
            0,
            "On a test recording of a yard it found 90 of the 103 people counted by eye."
                .to_string(),
        );
    }
    DetectorNote {
        name: format!("the model {model}"),
        limits,
    }
}

fn save(report: &DailyReport, path: &Path) -> Result<(), Failure> {
    // Written aside first: a crash must not leave half a report.
    let aside = path.with_extension("tmp");
    std::fs::write(&aside, serde_json::to_string_pretty(report)?)?;
    std::fs::rename(&aside, path)?;
    std::fs::write(path.with_extension("txt"), report.to_text())?;
    Ok(())
}

fn tell(alerts: &[Alert]) {
    for a in alerts {
        println!("ALERT {}", a.message);
    }
}

fn day_file(report: &Path, day: &DailyReport) -> PathBuf {
    let stem = report.file_stem().unwrap_or_default().to_string_lossy();
    report.with_file_name(format!("{stem}-{}.json", day.date))
}

/// Ctrl-C, or the polite signal a service manager sends.
async fn asked_to_stop() {
    #[cfg(unix)]
    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
        return;
    }
    // An error here means that Ctrl-C can't be heard, not that it was pressed.
    if tokio::signal::ctrl_c().await.is_err() {
        std::future::pending::<()>().await;
    }
}

async fn run(o: Options) -> Result<(), Failure> {
    let config = WatchConfig::from_json(
        &std::fs::read_to_string(&o.areas)
            .map_err(|e| format!("The areas file {} can't be read: {e}", o.areas.display()))?,
    )?;
    let detector = YoloxDetector::load(&o.model).map_err(|e| match e {
        DetectError::Backend(why) => why,
        other => other.to_string(),
    })?;
    let model = o.model.file_stem().unwrap_or_default().to_string_lossy();
    let [width, height] = config.picture;
    let mut video = FfmpegOptions::new(config.pictures_per_second, width, height);
    video.recorded_at = o.start;
    let floor = FloorWatch::new(config, detector_note(&model))?;
    let input = VideoInput::parse(&o.source)?;
    println!("Watching {input}. Press Ctrl-C to stop.");
    let source = FfmpegSource::open(floor.camera().clone(), input, video)?;
    let live = source.is_live();
    let mut pipeline = Pipeline::start(source, detector, floor, live).await?;

    let began = Instant::now();
    let mut saved = Instant::now();
    let mut pictures = 0u32;
    // One listener for the whole run. A new one per picture would miss a
    // Ctrl-C that arrives while the model is computing.
    let mut stop = std::pin::pin!(asked_to_stop());
    loop {
        let step = tokio::select! {
            biased;
            () = &mut stop => break,
            step = pipeline.step() => step?,
        };
        let finished = match step {
            Step::Ended => break,
            Step::Watched {
                alerts,
                finished_day,
            } => {
                pictures += 1;
                tell(&alerts);
                finished_day
            }
            Step::Trouble { what, finished_day } => {
                eprintln!("Not watching: {what}");
                finished_day
            }
        };
        if let Some(day) = finished {
            save(&day, &day_file(&o.report, &day))?;
        }
        if live && saved.elapsed() >= SAVE_EVERY {
            if let Some(r) = pipeline.floor().report_so_far() {
                save(&r, &o.report)?;
            }
            saved = Instant::now();
        }
    }
    let Some(report) = pipeline.floor().report_so_far() else {
        return Err("No picture came from the camera, so there is no report.".into());
    };
    save(&report, &o.report)?;
    println!("\n{}", report.to_text());
    println!(
        "Looked at {pictures} pictures, {:.1} a second. Saved {}.",
        f64::from(pictures) / began.elapsed().as_secs_f64().max(0.001),
        o.report.display()
    );
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    let result = match Options::read(std::env::args().skip(1)) {
        Ok(o) => run(o).await,
        Err(e) => Err(e),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
