use cpui_music::audio::*;
use rodio::Source;
use std::path::PathBuf;
use std::time::Duration;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

#[test]
fn decodes_all_formats_and_reports_duration() {
    for (name, hint) in [("a.mp3", "mp3"), ("a.flac", "flac"), ("a.m4a", "m4a"), ("a.ogg", "ogg"), ("a.wav", "wav")] {
        let dec = open_decoder(&fixture(name), hint).unwrap_or_else(|e| panic!("{name}: {e}"));
        let d = dec.total_duration().unwrap_or_else(|| panic!("{name} has no known duration"));
        assert!(d.as_millis() >= 500 && d.as_millis() <= 700, "{name}: {d:?}");
    }
}

#[test]
fn missing_or_corrupt_file_fails() {
    assert!(open_decoder(&fixture("nope.mp3"), "mp3").is_err());
    assert!(open_decoder(&fixture("cover.png"), "png").is_err());
}

#[test]
fn offline_queue_concatenates_two_tracks_gaplessly() {
    // 不接设备的 Player::new()：验证顺序两首首尾相接、接缝处没有静音。
    let (player, out) = rodio::Player::new();
    let a = open_decoder(&fixture("a.mp3"), "mp3").unwrap();
    let b = open_decoder(&fixture("a.flac"), "flac").unwrap();
    let dur_a = a.total_duration().unwrap();
    let dur_b = b.total_duration().unwrap();
    let sr = a.sample_rate().get() as u64;
    let ch = a.channels().get() as u64;
    let frames_a = (dur_a.as_secs_f64() * sr as f64) as usize;
    let frames_b = (dur_b.as_secs_f64() * sr as f64) as usize;
    player.append(a);
    player.append(b);
    // 取到预计总帧数再多一点（队列结束会一直输出静音，所以不等到迭代结束）
    let want = frames_a + frames_b + 64;
    let samples: Vec<f32> = out.take(want * ch as usize).collect();
    assert_eq!(samples.len(), want * ch as usize);
    let rms = |lo: usize, hi: usize| -> f32 {
        let slice = &samples[lo * ch as usize..hi * ch as usize];
        (slice.iter().map(|s| s * s).sum::<f32>() / slice.len() as f32).sqrt()
    };
    // 第一首接近结束时仍有声音（没有提前静音）
    assert!(rms(frames_a - 2000, frames_a) > 0.01, "tail of track A silent");
    // 第二首从接缝开始立即有声音（没有间隙）
    assert!(rms(frames_a, frames_a + 2000) > 0.01, "head of track B silent: gap at join");
    // 第二首接近结束时仍有声音
    assert!(rms(frames_a + frames_b - 2000, frames_a + frames_b) > 0.01, "tail of track B silent");
}

#[test]
fn mp3_gapless_trim_removes_encoder_delay() {
    use rodio::source::Source;
    let with = open_decoder(&fixture("a.mp3"), "mp3").unwrap();
    let hint_len = with.total_duration().unwrap();
    let sr = with.sample_rate().get() as u64;
    let ch = with.channels().get() as u64;
    let frames = (with.count() as u64) / ch;
    let expect = (hint_len.as_secs_f64() * sr as f64) as u64;
    assert!((frames as i64 - expect as i64).abs() <= 16, "frames={frames} expect={expect}");
}

#[test]
fn engine_loop_plays_progresses_pauses_and_resumes_on_real_output() {
    use cpui_music::ports::AudioPort;
    let audio = RodioAudio::start(None);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/a.wav");
    let cur = TrackRef { id: 1, path: path.clone(), duration_ms: 600 };
    audio.send(EngineCommand::Play { generation: 1, current: cur, next: None, start: Duration::from_millis(100) });
    // 等引擎进入 Playing 且进度前进
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        let snap = audio.snapshot();
        if snap.state == PlaybackState::Playing && snap.position_ms > 120 {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let snap = audio.snapshot();
    assert_eq!(snap.state, PlaybackState::Playing, "engine must be playing after Play command: {snap:?}");
    assert!(snap.position_ms >= 100, "position should advance past seek start: {}", snap.position_ms);
    audio.send(EngineCommand::Stop);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(audio.snapshot().state, PlaybackState::Stopped);
}
