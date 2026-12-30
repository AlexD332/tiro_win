//! Detection's view of Windows: audio sessions, the window list, and prompts as toast notifications with buttons.
//! Stands in for `signals.rs`. Tested by hand.

use std::collections::HashMap;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use tauri::AppHandle;

use crate::detection::Input;
use crate::win::{init_com, streams, toast, window_list};

pub struct Signals {
    inputs: Sender<Input>,
    /// The prompts showing, by the id given out for them.
    toasts: HashMap<u32, toast::Toast>,
    last_id: u32,
}

impl Signals {
    pub fn new(_app: &AppHandle, inputs: Sender<Input>) -> Result<Self, String> {
        init_com();
        let (events, opened) = mpsc::channel();
        streams::watch(events);
        let detector = inputs.clone();
        std::thread::spawn(move || {
            for event in opened {
                if detector.send(Input::Detector(event)).is_err() {
                    break;
                }
            }
        });
        Ok(Self { inputs, toasts: HashMap::new(), last_id: 0 })
    }

    pub fn pump(&mut self, wait: Duration) -> Result<(), String> {
        std::thread::sleep(wait);
        Ok(())
    }

    pub fn request_windows(&mut self) -> Result<(), String> {
        let windows = window_list::list().map_err(|e| e.message())?;
        let _ = self.inputs.send(Input::Windows(windows));
        Ok(())
    }

    /// Shows a prompt that stays until answered or closed; `actions` are (id, label) pairs.
    pub fn notify(&mut self, title: &str, body: &str, actions: &[(&str, &str)]) -> Result<u32, String> {
        self.last_id += 1;
        let id = self.last_id;
        let (answers, dismissals) = (self.inputs.clone(), self.inputs.clone());
        let toast = toast::show(
            title,
            body,
            actions,
            true,
            move |action| {
                let _ = answers.send(Input::Answer { id, action });
            },
            move || {
                let _ = dismissals.send(Input::Dismissed { id });
            },
        )
        .map_err(|e| e.message())?;
        self.toasts.insert(id, toast);
        Ok(id)
    }

    pub fn close(&mut self, id: u32) {
        if let Some(toast) = self.toasts.remove(&id) {
            toast.hide();
        }
    }
}
