//! Captures Meeting screenshots while recording: polls the meeting window (through `grabber.rs`) and
//! writes the frames the core `KeepRule` keeps to `screenshots/` in the Meeting folder. Runs on its own thread
//! and never affects the recording. Tested by hand.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tiro_core::detection::{meeting_window, MeetingApp};
use tiro_core::screenshots::{file_name, mark_thinned, thin, Frame, KeepRule, DIR, POLL, WINDOW_REFRESH};
use tiro_core::store::Meeting;

use crate::grabber::Grabber;

pub const SCREENSHOTS_EVENT: &str = "screenshots";

const NO_WINDOW: &str = "No meeting window found, so no screenshots.";
const NOT_AUTHORIZED: &str = "Screenshots aren't authorized; reinstall Tiro or see the README.";
#[cfg(target_os = "linux")]
const FAILING: &str = "Screenshots are failing, so none are being saved. Tiro's log says why: journalctl --user -t tiro";
#[cfg(windows)]
const FAILING: &str = r"Screenshots are failing, so none are being saved. Tiro's log says why: %LOCALAPPDATA%\tiro-data\tiro.log";
/// Captures or saves that fail in a row before the Live view is told; one alone is usually a window closing.
const FAILURES_BEFORE_REPORT: u32 = 3;

/// Tells the Live view why no screenshots are being taken, or that they are again (`problem: None`).
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScreenshotsEvent<'a> {
    meeting_id: &'a str,
    problem: Option<&'static str>,
}

/// Screenshot capture for the Meeting being recorded; it ends at `stop`, within one poll.
pub struct Capture {
    stop: Arc<AtomicBool>,
}

impl Capture {
    /// `app` is the meeting app detected, `None` for a manual start. `zero` is the Meeting's time zero, taken
    /// as the pipeline starts reading audio, so screenshot times line up with Segment times.
    pub fn start(handle: AppHandle, meeting_id: String, dir: &Path, app: Option<MeetingApp>, zero: Instant) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let poller = Poller {
            handle,
            meeting_id,
            meeting_dir: dir.to_owned(),
            screenshots_dir: dir.join(DIR),
            app,
            zero,
            stop: stop.clone(),
            reported: None,
            warned: false,
            failures: 0,
        };
        let spawned = std::thread::Builder::new().name("meeting-screenshots".into()).spawn(move || poller.run());
        if let Err(e) = spawned {
            tracing::warn!("could not start screenshot capture: {e}");
        }
        Self { stop }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Thins, once, the Screenshots of Meetings recorded before ticket 26's rule, many of which show cameras alone.
/// Runs on its own thread, as it decodes every Screenshot of each Meeting.
pub fn thin_in_background(meetings: Vec<Meeting>) {
    let spawned = std::thread::Builder::new().name("thin-screenshots".into()).spawn(move || {
        for meeting in meetings {
            match thin(&meeting.dir) {
                Ok(0) => {}
                Ok(deleted) => tracing::info!("thinned {deleted} screenshots from {}", meeting.id),
                Err(e) => tracing::warn!("could not thin the screenshots of {}: {e}", meeting.id),
            }
        }
    });
    if let Err(e) = spawned {
        tracing::warn!("could not start thinning screenshots: {e}");
    }
}

struct Poller {
    handle: AppHandle,
    meeting_id: String,
    meeting_dir: PathBuf,
    screenshots_dir: PathBuf,
    app: Option<MeetingApp>,
    zero: Instant,
    stop: Arc<AtomicBool>,
    /// What the Live view was last told.
    reported: Option<Option<&'static str>>,
    /// A failed capture is logged once per Meeting.
    warned: bool,
    /// Captures or saves failed in a row since the last one that worked.
    failures: u32,
}

impl Poller {
    fn run(mut self) {
        let mut grabber = match Grabber::new() {
            Ok(grabber) => grabber,
            Err(e) => return tracing::warn!("no screenshots: {e}"),
        };

        let mut rule = KeepRule::default();
        let mut index = 0u32;
        let mut window: Option<String> = None;
        let mut listed: Option<Instant> = None;
        while !self.stop.load(Ordering::Relaxed) {
            let polled = Instant::now();
            if listed.is_none_or(|at| polled.duration_since(at) >= WINDOW_REFRESH) {
                listed = Some(polled);
                if let Some(windows) = grabber.windows() {
                    window = meeting_window(&windows, self.app, window.as_deref()).map(|w| w.id.clone());
                    let problem = if window.is_none() { Some(NO_WINDOW) } else { self.failing() };
                    self.report(problem);
                }
            }

            if let Some(id) = &window {
                let at_ms = self.zero.elapsed().as_millis() as u64;
                match grabber.capture(id) {
                    Ok(capture) => match capture.keep(&mut rule, at_ms) {
                        None => self.succeeded(),
                        Some(webp) => {
                            // These Screenshots are kept by the current rule, so startup thinning skips them.
                            let marked = if index == 0 { mark_thinned(&self.meeting_dir) } else { Ok(()) };
                            match marked.and_then(|()| write_atomically(&self.screenshots_dir, &file_name(index, at_ms), &webp)) {
                                Ok(()) => {
                                    index += 1;
                                    self.succeeded();
                                }
                                Err(e) => self.failed(&format!("could not save a screenshot: {e}")),
                            }
                        }
                    },
                    Err(CaptureError::NotAuthorized) => {
                        self.report(Some(NOT_AUTHORIZED));
                        return;
                    }
                    Err(CaptureError::Hidden) => {}
                    Err(CaptureError::Failed(e)) => {
                        self.failed(&format!("a screenshot failed: {e}"));
                        // The window may have closed; look for the meeting window again at the next poll.
                        listed = None;
                    }
                }
            }
            std::thread::sleep(POLL.saturating_sub(polled.elapsed()));
        }
    }

    fn report(&mut self, problem: Option<&'static str>) {
        if self.reported == Some(problem) {
            return;
        }
        self.reported = Some(problem);
        let event = ScreenshotsEvent { meeting_id: &self.meeting_id, problem };
        let _ = self.handle.emit(SCREENSHOTS_EVENT, event);
    }

    /// Why the meeting window found gets no screenshots: a run of failed captures or saves, if there is one.
    fn failing(&self) -> Option<&'static str> {
        (self.failures >= FAILURES_BEFORE_REPORT).then_some(FAILING)
    }

    fn succeeded(&mut self) {
        self.failures = 0;
        self.report(None);
    }

    /// Logs the first failure of the Meeting, and tells the Live view once failures keep coming.
    fn failed(&mut self, message: &str) {
        if !std::mem::replace(&mut self.warned, true) {
            tracing::warn!("{message} (further screenshot errors in this Meeting are not logged)");
        }
        self.failures = self.failures.saturating_add(1);
        if let Some(problem) = self.failing() {
            self.report(Some(problem));
        }
    }
}

pub enum CaptureError {
    /// The system refuses every capture. Only KWin does.
    #[cfg_attr(windows, allow(dead_code))]
    NotAuthorized,
    /// The window draws nothing at the moment, being minimized or hung. Only Windows says so.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    Hidden,
    Failed(String),
}

/// One frame of a window, BGRA.
pub struct Captured {
    pub data: Vec<u8>,
    pub width: usize,
    pub height: usize,
    pub stride: usize,
}

impl Captured {
    /// The frame as WebP if the rule keeps it, cropped to the window without its client-side shadow.
    fn keep(&self, rule: &mut KeepRule, at_ms: u64) -> Option<Vec<u8>> {
        let frame = Frame { data: &self.data, width: self.width, height: self.height, stride: self.stride };
        let frame = frame.crop(frame.opaque_bounds()?);
        rule.offer(frame.thumbnail(), at_ms)?;
        Some(frame.encode_webp())
    }
}

/// Writes under a temporary name first, so a half-written file never looks like a screenshot.
fn write_atomically(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let partial = dir.join(format!("{name}.partial"));
    std::fs::write(&partial, bytes)?;
    std::fs::rename(partial, dir.join(name))
}
