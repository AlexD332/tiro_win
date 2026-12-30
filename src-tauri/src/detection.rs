//! Runs meeting detection (ADR-0003): feeds the core `Detector` with capture streams, windows, prompt answers and
//! the recording state, and shows its Detection prompts as desktop notifications. The platform half is `signals.rs`.
//! Tested by hand.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use tiro_core::detection::{Action, Detector, Event, Window};
use tauri::{AppHandle, Manager};

use crate::recorder::{self, AppState};
use crate::signals::Signals;
use crate::tray;

/// How often to refresh the window list while a browser stream waits for a meeting window.
const WINDOW_POLL: Duration = Duration::from_secs(2);

/// What the platform and the recording tell the Driver.
pub enum Input {
    Detector(Event),
    Windows(Vec<Window>),
    Answer { id: u32, action: String },
    Dismissed { id: u32 },
}

#[derive(Clone, Copy)]
enum PromptKind {
    Start,
    Stop,
}

/// Starts detection on its own thread, which lives as long as the app.
pub fn spawn(app: AppHandle) {
    std::thread::Builder::new()
        .name("meeting-detection".into())
        .spawn(move || {
            if let Err(e) = run(&app) {
                tracing::warn!("meeting detection is off: {e}");
            }
        })
        .expect("spawn meeting detection");
}

fn run(app: &AppHandle) -> Result<(), String> {
    let (tx, rx) = mpsc::channel();
    let mut signals = Signals::new(app, tx)?;

    let mut driver = Driver { app, signals: &mut signals, prompt: None };
    let mut detector = Detector::new();
    let mut recording = false;
    let mut windows_requested: Option<Instant> = None;
    let mut windows_warned = false;
    loop {
        driver.signals.pump(Duration::from_millis(100))?;
        let now = Instant::now();
        let mut events = Vec::new();
        for input in rx.try_iter() {
            events.extend(driver.event_for(input));
        }
        let is_recording = app.state::<AppState>().active.lock().unwrap().is_some();
        if is_recording != recording {
            recording = is_recording;
            events.push(Event::Recording(recording));
        }
        // `handle` ticks after each event, so tick on its own only when nothing happened.
        let actions: Vec<Action> = if events.is_empty() {
            detector.tick(now)
        } else {
            events.into_iter().flat_map(|e| detector.handle(e, now)).collect()
        };
        for action in actions {
            driver.carry_out(action);
        }

        if detector.wants_windows() && windows_requested.is_none_or(|at| now.duration_since(at) >= WINDOW_POLL) {
            windows_requested = Some(now);
            if let Err(e) = driver.signals.request_windows() {
                if !windows_warned {
                    tracing::warn!("cannot read window titles, so browser meetings go undetected: {e}");
                    windows_warned = true;
                }
            }
        }
    }
}

struct Driver<'a> {
    app: &'a AppHandle,
    signals: &'a mut Signals,
    /// The notification showing a prompt, if any.
    prompt: Option<(u32, PromptKind)>,
}

impl Driver<'_> {
    /// Turns an answer to the prompt showing into Accept or Decline; answers to older notifications are ignored.
    fn event_for(&mut self, input: Input) -> Option<Event> {
        match input {
            Input::Detector(event) => Some(event),
            Input::Windows(windows) => Some(Event::Windows(windows)),
            Input::Answer { id, action } => {
                let (_, kind) = self.prompt.filter(|(shown, _)| *shown == id)?;
                self.prompt = None;
                match (kind, action.as_str()) {
                    (PromptKind::Start, "record") | (PromptKind::Stop, "stop") => Some(Event::Accept),
                    (PromptKind::Stop, "keep") => Some(Event::Decline),
                    _ => None,
                }
            }
            Input::Dismissed { id } => {
                let (_, kind) = self.prompt.filter(|(shown, _)| *shown == id)?;
                self.prompt = None;
                // Closing the start prompt says no; closing the stop prompt is no answer, so it still auto-stops.
                matches!(kind, PromptKind::Start).then_some(Event::Decline)
            }
        }
    }

    fn carry_out(&mut self, action: Action) {
        match action {
            Action::ShowStartPrompt(app) => self.show(
                PromptKind::Start,
                "Meeting detected — record?",
                &format!("{} seems to be in a meeting.", app.name()),
                &[("record", "Record")],
            ),
            Action::ShowStopPrompt => self.show(
                PromptKind::Stop,
                "Stop recording?",
                "The meeting seems to have ended. Recording stops in a minute unless you keep it going.",
                &[("stop", "Stop now"), ("keep", "Keep recording")],
            ),
            Action::DismissPrompt => self.dismiss(),
            Action::StartRecording(app) => tray::start_recording(self.app, Some(app)),
            Action::StopRecording => recorder::stop(self.app, &self.app.state::<AppState>()),
        }
    }

    fn show(&mut self, kind: PromptKind, summary: &str, body: &str, actions: &[(&str, &str)]) {
        self.dismiss();
        match self.signals.notify(summary, body, actions) {
            Ok(id) => self.prompt = Some((id, kind)),
            Err(e) => tracing::warn!("could not show the Detection prompt: {e}"),
        }
    }

    fn dismiss(&mut self) {
        if let Some((id, _)) = self.prompt.take() {
            self.signals.close(id);
        }
    }
}
