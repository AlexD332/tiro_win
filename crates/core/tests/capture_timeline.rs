use std::io::Read;
use std::sync::mpsc;
use std::time::Duration;

use tiro_core::capture_timeline::{ChannelReader, Timeline};

const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

#[test]
fn a_track_keeping_up_with_the_clock_gets_no_silence() {
    let mut timeline = Timeline::new(16_000);
    timeline.captured(16_000);
    assert_eq!(timeline.silence_owed(ms(1_000)), 0);
    assert_eq!(timeline.silence_owed(ms(1_199)), 0);
}

#[test]
fn a_silent_track_is_filled_to_just_behind_the_clock() {
    let mut timeline = Timeline::new(16_000);
    assert_eq!(timeline.silence_owed(ms(1_000)), 15_200);
    assert_eq!(timeline.silence_owed(ms(1_000)), 0);
    assert_eq!(timeline.silence_owed(ms(2_000)), 16_000);
}

#[test]
fn audio_after_a_gap_lands_where_it_was_heard() {
    let mut timeline = Timeline::new(16_000);
    let filled = timeline.silence_owed(ms(60_000));
    assert_eq!(filled, 16_000 * 60 - 800);
}

#[test]
fn a_track_ahead_of_the_clock_gets_no_silence() {
    let mut timeline = Timeline::new(16_000);
    timeline.captured(32_000);
    assert_eq!(timeline.silence_owed(ms(1_000)), 0);
}

#[test]
fn the_reader_joins_chunks_and_ends_when_capture_stops() {
    let (tx, rx) = mpsc::channel();
    tx.send(vec![1, 2, 3]).unwrap();
    tx.send(Vec::new()).unwrap();
    tx.send(vec![4, 5]).unwrap();
    drop(tx);
    let mut reader = ChannelReader::new(rx);
    let mut two = [0; 2];
    assert_eq!(reader.read(&mut two).unwrap(), 2);
    assert_eq!(two, [1, 2]);
    let mut rest = Vec::new();
    reader.read_to_end(&mut rest).unwrap();
    assert_eq!(rest, [3, 4, 5]);
}
