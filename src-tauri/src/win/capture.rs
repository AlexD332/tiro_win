//! WASAPI capture: one thread per Track, raw 16 kHz mono s16le into a channel the pipeline reads. You is a
//! microphone; Others is the default output, captured by loopback. Windows resamples to the rate asked for.
//! Tested by hand.

use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::Serialize;
use tiro_core::capture_timeline::{ChannelReader, Timeline};
use tiro_core::transcript::Track;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE, WAVEFORMATEX,
    WAVE_FORMAT_PCM,
};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, STGM_READ};

use crate::recorder::SAMPLE_RATE;
use crate::win::{init_com, wide};

/// How much audio Windows may hold for us, in 100 ns units: one second.
const BUFFER: i64 = 10_000_000;
/// How often captured audio is collected.
const POLL: Duration = Duration::from_millis(10);
/// How often to look whether Windows' default device has changed.
const FOLLOW_DEFAULT_EVERY: Duration = Duration::from_secs(1);
/// How long to wait before trying to open a lost device again.
const REOPEN_AFTER: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Serialize)]
pub struct Microphone {
    /// The endpoint id, as the settings keep it.
    pub name: String,
    pub description: String,
}

/// The running capture threads; dropping the session stops them.
pub struct Session {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl Session {
    /// Ends capture: each Track's reader gets what is left, then ends.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

pub type Inputs = Vec<(Track, Box<dyn Read + Send>)>;

/// Starts both Tracks of ADR-0002. You is `mic` (an endpoint id), or Windows' default input when `None` or when
/// that microphone is gone; Others is the default output. There is no echo cancelling here: without headphones,
/// the pipeline's echo dedupe is what drops the remote voices the mic picks up.
pub fn start(mic: Option<&str>) -> io::Result<(Session, Inputs)> {
    let mut session = Session { stop: Arc::new(AtomicBool::new(false)), threads: Vec::new() };
    let mut inputs: Inputs = Vec::new();
    // The one time zero both Tracks are kept against.
    let zero = Instant::now();
    for (track, source) in [(Track::You, Source::Microphone(mic.map(str::to_owned))), (Track::Others, Source::Loopback)] {
        let (audio, reader) = mpsc::channel();
        let (opened, open) = mpsc::channel();
        let stop = session.stop.clone();
        let thread = std::thread::Builder::new()
            .name("wasapi-capture".into())
            .spawn(move || capture(&source, zero, &stop, &audio, &opened))?;
        session.threads.push(thread);
        open.recv()
            .map_err(|_| io::Error::other("audio capture ended as it started"))?
            .map_err(|e| io::Error::other(format!("could not record {}: {e}", if track == Track::You { "the microphone" } else { "the computer's sound" })))?;
        inputs.push((track, Box::new(ChannelReader::new(reader))));
    }
    Ok((session, inputs))
}

/// Active audio inputs.
pub fn list_microphones() -> io::Result<Vec<Microphone>> {
    init_com();
    let listed = || -> windows::core::Result<Vec<Microphone>> {
        // SAFETY: plain COM calls on interfaces that live for the whole block.
        unsafe {
            let devices = enumerator()?.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
            let mut microphones = Vec::new();
            for i in 0..devices.GetCount()? {
                let device = devices.Item(i)?;
                let name = device_id(&device)?;
                let property = device.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName);
                let description = property.map(|p| p.to_string()).ok().filter(|d| !d.is_empty()).unwrap_or_else(|| name.clone());
                microphones.push(Microphone { name, description });
            }
            Ok(microphones)
        }
    };
    listed().map_err(io::Error::other)
}

enum Source {
    /// The endpoint id, `None` to follow the default input.
    Microphone(Option<String>),
    /// What the default output plays.
    Loopback,
}

/// An open, started stream. Stops when dropped.
struct Stream {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    /// The device it was opened on.
    id: String,
    /// Whether it should move when Windows' default device does.
    follows_default: bool,
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: the client is live until this returns.
        let _ = unsafe { self.client.Stop() };
    }
}

fn enumerator() -> windows::core::Result<IMMDeviceEnumerator> {
    // SAFETY: the calling thread has joined COM.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

fn device_id(device: &IMMDevice) -> windows::core::Result<String> {
    // SAFETY: GetId allocates a string that is ours to copy and then free.
    unsafe {
        let id: PWSTR = device.GetId()?;
        let text = String::from_utf16_lossy(id.as_wide());
        CoTaskMemFree(Some(id.0 as *const _));
        Ok(text)
    }
}

fn default_device(source: &Source) -> windows::core::Result<IMMDevice> {
    let flow = match source {
        Source::Microphone(_) => eCapture,
        Source::Loopback => eRender,
    };
    // SAFETY: a plain COM call.
    unsafe { enumerator()?.GetDefaultAudioEndpoint(flow, eConsole) }
}

fn open(source: &Source) -> windows::core::Result<Stream> {
    let chosen = match source {
        Source::Microphone(Some(id)) => {
            let id = wide(id);
            // SAFETY: `id` is NUL-terminated and outlives the calls.
            let device = unsafe {
                enumerator()?.GetDevice(PCWSTR(id.as_ptr())).and_then(|d| Ok((d.GetState()?, d)))
            };
            match device {
                Ok((state, device)) if state == DEVICE_STATE_ACTIVE => Some(device),
                _ => {
                    tracing::warn!("the chosen microphone isn't connected; recording the default one");
                    None
                }
            }
        }
        _ => None,
    };
    let follows_default = chosen.is_none();
    let device = match chosen {
        Some(device) => device,
        None => default_device(source)?,
    };
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 1,
        nSamplesPerSec: SAMPLE_RATE,
        nAvgBytesPerSec: SAMPLE_RATE * 2,
        nBlockAlign: 2,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    let mut flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    if matches!(source, Source::Loopback) {
        flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
    }
    // SAFETY: `format` is a complete PCM format that outlives Initialize.
    unsafe {
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER, 0, &format, None)?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        Ok(Stream { client, capture, id: device_id(&device)?, follows_default })
    }
}

/// Sends every packet waiting; `false` once nothing reads the channel.
fn drain(stream: &Stream, timeline: &mut Timeline, audio: &Sender<Vec<u8>>) -> windows::core::Result<bool> {
    // SAFETY: each buffer is read within its `frames` (mono s16le: two bytes a frame) and released before the next.
    unsafe {
        while stream.capture.GetNextPacketSize()? > 0 {
            let mut data = std::ptr::null_mut();
            let (mut frames, mut flags) = (0, 0);
            stream.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
            let bytes = frames as usize * 2;
            let chunk = if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                vec![0; bytes]
            } else {
                std::slice::from_raw_parts(data, bytes).to_vec()
            };
            stream.capture.ReleaseBuffer(frames)?;
            timeline.captured(frames as usize);
            if audio.send(chunk).is_err() {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// One Track, until `stop`. A device lost mid-Meeting is reopened (the default one, if it was following that),
/// and the gap is silence.
fn capture(
    source: &Source,
    zero: Instant,
    stop: &AtomicBool,
    audio: &Sender<Vec<u8>>,
    opened: &Sender<Result<(), String>>,
) {
    init_com();
    let mut stream = match open(source) {
        Ok(stream) => Some(stream),
        Err(e) => {
            let _ = opened.send(Err(e.message()));
            return;
        }
    };
    let _ = opened.send(Ok(()));
    let mut timeline = Timeline::new(SAMPLE_RATE);
    let mut checked = Instant::now();
    let mut lost: Option<Instant> = None;
    while !stop.load(Ordering::Relaxed) {
        if let Some(open_stream) = &stream {
            match drain(open_stream, &mut timeline, audio) {
                Ok(true) => {}
                Ok(false) => return,
                Err(e) => {
                    tracing::warn!("audio capture lost its device, trying again: {}", e.message());
                    stream = None;
                    lost = Some(Instant::now());
                }
            }
        }
        if checked.elapsed() >= FOLLOW_DEFAULT_EVERY {
            checked = Instant::now();
            let moved = stream.as_ref().is_some_and(|s| {
                s.follows_default && default_device(source).and_then(|d| device_id(&d)).is_ok_and(|id| id != s.id)
            });
            if moved {
                stream = None;
                lost = None;
            }
        }
        if stream.is_none() && lost.is_none_or(|at| at.elapsed() >= REOPEN_AFTER) {
            match open(source) {
                Ok(reopened) => stream = Some(reopened),
                Err(_) => lost = Some(Instant::now()),
            }
        }
        let silence = timeline.silence_owed(zero.elapsed());
        if silence > 0 && audio.send(vec![0; silence * 2]).is_err() {
            return;
        }
        std::thread::sleep(POLL);
    }
    // What arrived between the last poll and Stop.
    if let Some(stream) = &stream {
        let _ = drain(stream, &mut timeline, audio);
    }
}
