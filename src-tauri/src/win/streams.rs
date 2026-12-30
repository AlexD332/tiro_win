//! Watches which programs are recording: every active audio session on every input device, polled. Each one
//! opening or closing becomes a stream Event, as PipeWire's streams do on Linux. Tested by hand.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::Sender;
use std::time::Duration;

use tiro_core::detection::{host_process, Event, StreamProps};
use windows::core::Interface;
use windows::Win32::Media::Audio::{
    eCapture, AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
    MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

use crate::win::{init_com, processes::processes};

const POLL: Duration = Duration::from_secs(2);

/// Sends `StreamOpened` and `StreamClosed` for every program recording audio, for the life of the app. A stream's
/// id is the recording process's.
pub fn watch(events: Sender<Event>) {
    std::thread::Builder::new()
        .name("audio-sessions".into())
        .spawn(move || {
            init_com();
            let mut open: HashSet<u32> = HashSet::new();
            let mut warned = false;
            loop {
                match recording_processes() {
                    Ok(now) => {
                        let closed = open.difference(&now.keys().copied().collect()).copied().collect::<Vec<_>>();
                        for id in closed {
                            open.remove(&id);
                            if events.send(Event::StreamClosed { id }).is_err() {
                                return;
                            }
                        }
                        for (id, props) in now {
                            if open.insert(id) && events.send(Event::StreamOpened { id, props }).is_err() {
                                return;
                            }
                        }
                    }
                    Err(e) => {
                        if !std::mem::replace(&mut warned, true) {
                            tracing::warn!("meeting detection cannot see which apps are recording: {e}");
                        }
                    }
                }
                std::thread::sleep(POLL);
            }
        })
        .expect("spawn the audio session watcher");
}

/// The programs recording right now, Tiro excluded.
fn recording_processes() -> windows::core::Result<HashMap<u32, StreamProps>> {
    let processes = processes();
    let mut recording = HashMap::new();
    // SAFETY: plain COM calls on interfaces that live for their block, on a thread that has joined COM.
    unsafe {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        for i in 0..devices.GetCount()? {
            let manager: IAudioSessionManager2 = devices.Item(i)?.Activate(CLSCTX_ALL, None)?;
            let sessions = manager.GetSessionEnumerator()?;
            for j in 0..sessions.GetCount()? {
                let session = sessions.GetSession(j)?;
                if session.GetState()? != AudioSessionStateActive {
                    continue;
                }
                let Ok(pid) = session.cast::<IAudioSessionControl2>()?.GetProcessId() else { continue };
                if pid == 0 || pid == std::process::id() {
                    continue;
                }
                let binary = host_process(pid, &processes).map(str::to_owned);
                recording.insert(pid, StreamProps { binary, app_name: None });
            }
        }
    }
    Ok(recording)
}
