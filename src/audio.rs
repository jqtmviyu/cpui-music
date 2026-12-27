//! 音频引擎：rodio 0.23 解码 + 自持 cpal 输出流，空闲时挂起硬件声卡。

use std::fs::File;
use std::num::NonZero;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rodio::Player;
use rodio::decoder::DecoderBuilder;
use rodio::source::{EmptyCallback, Zero};
use rodio::cpal;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use crate::ports::AudioPort;

/// 播放状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaybackState {
    #[default]
    Stopped,
    Playing,
    Paused,
}

/// 播放器处理的一首曲目引用。
#[derive(Debug, Clone, PartialEq)]
pub struct TrackRef {
    pub id: i64,
    pub path: PathBuf,
    pub duration_ms: u64,
}

/// 引擎快照：UI 读取的只读状态。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EngineSnapshot {
    pub generation: u64,
    pub state: PlaybackState,
    pub current: Option<i64>,
    pub position_ms: u64,
    pub duration_ms: u64,
    /// 自上次取走以来自然结束的曲目 id。
    pub ended: Vec<i64>,
    /// 自上次取走以来启动失败的曲目 `(id, 原因)`。
    pub failed: Vec<(i64, String)>,
    /// 设备无法打开等致命错误。
    pub fatal: Option<String>,
}

/// 发往引擎线程的命令。
#[derive(Debug, Clone)]
pub enum EngineCommand {
    /// 切歌：以 `current` 开始播放，若 `next` 有值则无缝预载；`start` 为起始位置。
    Play { generation: u64, current: TrackRef, next: Option<TrackRef>, start: Duration },
    /// 在队列末尾补一首预载曲目（与当前 generation 匹配时生效）。
    Enqueue { generation: u64, next: TrackRef },
    Pause,
    Resume,
    Stop,
    Seek(Duration),
    SetVolume(f32),
}

/// 使用真实 rodio 引擎的端口实现。
pub struct RodioAudio {
    tx: Sender<EngineCommand>,
    snap: Arc<Mutex<EngineSnapshot>>,
    waker: Arc<Mutex<Option<cpui::Waker>>>,
}

impl RodioAudio {
    /// 启动引擎线程并返回端口；设备打开失败写入快照 `fatal`。
    pub fn start(waker: Option<cpui::Waker>) -> RodioAudio {
        let (tx, rx) = channel();
        let snap = Arc::new(Mutex::new(EngineSnapshot::default()));
        let snap2 = snap.clone();
        let waker_slot: Arc<Mutex<Option<cpui::Waker>>> = Arc::new(Mutex::new(waker));
        let waker2 = waker_slot.clone();
        std::thread::spawn(move || engine_loop(rx, snap2, waker2));
        RodioAudio { tx, snap, waker: waker_slot }
    }
}

impl AudioPort for RodioAudio {
    fn send(&self, cmd: EngineCommand) {
        let _ = self.tx.send(cmd);
    }
    fn snapshot(&self) -> EngineSnapshot {
        self.snap.lock().map(|s| s.clone()).unwrap_or_default()
    }
    fn take_events(&self) -> (Vec<i64>, Vec<(i64, String)>) {
        match self.snap.lock() {
            Ok(mut s) => (std::mem::take(&mut s.ended), std::mem::take(&mut s.failed)),
            Err(_) => (Vec::new(), Vec::new()),
        }
    }
    fn set_waker(&self, w: cpui::Waker) {
        if let Ok(mut slot) = self.waker.lock() {
            *slot = Some(w);
        }
    }
}

/// 构造带字节长度与格式提示的解码器，启用 seek 与 gapless。
pub fn open_decoder(path: &Path, hint: &str) -> Result<rodio::Decoder<File>, String> {
    let file = File::open(path).map_err(|e| crate::i18n::tr_fmt(crate::i18n::Key::ErrOpenFile, &[("e", &e.to_string())]))?;
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    DecoderBuilder::new()
        .with_data(file)
        .with_byte_len(len)
        .with_hint(hint)
        .with_seekable(true)
        .with_gapless(true)
        .build()
        .map_err(|e| crate::i18n::tr_fmt(crate::i18n::Key::ErrDecode, &[("e", &e.to_string())]))
}

fn hint_for(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

/// 解码一首曲目并在结束后通过回调通知引擎线程。
fn append_one(
    player: &Player,
    track: &TrackRef,
    ended: &Arc<Mutex<Vec<i64>>>,
) -> Result<(), String> {
    let dec = open_decoder(&track.path, &hint_for(&track.path))?;
    player.append(dec);
    let id = track.id;
    let ev = ended.clone();
    player.append(EmptyCallback::new(Box::new(move || {
        if let Ok(mut e) = ev.lock() {
            e.push(id);
        }
    })));
    Ok(())
}

fn wake_now(waker: &Arc<Mutex<Option<cpui::Waker>>>) {
    if let Some(w) = waker.lock().ok().and_then(|w| w.clone()) {
        w.wake();
    }
}

/// 自持 cpal 硬件流：平时挂起（`pause`）让 CoreAudio 线程零唤醒，播放时才 `play`。
struct AudioOutput {
    _device: cpal::Device,
    stream: cpal::Stream,
    _mixer: rodio::mixer::Mixer,
    player: Option<Player>,
    running: bool,
}

fn build_audio_output() -> Result<AudioOutput, String> {
    let device = cpal::default_host().default_output_device().ok_or_else(|| crate::i18n::tr(crate::i18n::Key::ErrNoOutputDevice))?;
    let supported = device.default_output_config().map_err(|e| crate::i18n::tr_fmt(crate::i18n::Key::ErrReadAudioConfig, &[("e", &e.to_string())]))?;
    let sample_format = supported.sample_format();
    let config: cpal::StreamConfig = supported.config();
    let channels = NonZero::new(config.channels.max(1)).unwrap();
    let rate = NonZero::new(config.sample_rate.max(1)).unwrap();
    let (mixer, source) = rodio::mixer::mixer(channels, rate);
    // 挂一个常驻静音 Zero 源，防止 mixer 在空队列时被声卡流摘除
    let keep_alive = Player::connect_new(&mixer);
    keep_alive.append(Zero::new(channels, rate));

    let err_cb = |_e| {};
    let stream = match sample_format {
        cpal::SampleFormat::F32 => {
            let mut src = source;
            device.build_output_stream(
                config,
                move |data: &mut [f32], _| {
                    for d in data.iter_mut() {
                        *d = src.next().unwrap_or(0.0);
                    }
                },
                err_cb,
                None,
            )
        }
        cpal::SampleFormat::I16 => {
            let mut src = source;
            device.build_output_stream(
                config,
                move |data: &mut [i16], _| {
                    for d in data.iter_mut() {
                        *d = (src.next().unwrap_or(0.0) * 32767.0) as i16;
                    }
                },
                err_cb,
                None,
            )
        }
        cpal::SampleFormat::U16 => {
            let mut src = source;
            device.build_output_stream(
                config,
                move |data: &mut [u16], _| {
                    for d in data.iter_mut() {
                        *d = ((src.next().unwrap_or(0.0) * 0.5 + 0.5) * 65535.0) as u16;
                    }
                },
                err_cb,
                None,
            )
        }
        other => return Err(crate::i18n::tr_fmt(crate::i18n::Key::ErrUnsupportedSampleFormat, &[("other", &other.to_string())])),
    }
    .map_err(|e| crate::i18n::tr_fmt(crate::i18n::Key::ErrOpenStream, &[("e", &e.to_string())]))?;

    Ok(AudioOutput { _device: device, stream, _mixer: mixer, player: None, running: false })
}

impl AudioOutput {
    /// 新开一首：drop 旧 Player（连旧预载队列一起停干净），在 mixer 上建全新队列，避免 clear 的异步竞态。
    fn fresh_player(&mut self) -> &Player {
        if let Some(old) = self.player.take() {
            drop(old);
        }
        self.player = Some(Player::connect_new(&self._mixer));
        self.player.as_ref().unwrap()
    }

    fn start_playback(&mut self) {
        if let Some(p) = &self.player {
            p.play();
        }
        if !self.running {
            let _ = self.stream.play();
            self.running = true;
        }
    }

    fn pause_playback(&mut self) {
        if let Some(p) = &self.player {
            p.pause();
        }
        if self.running {
            let _ = self.stream.pause();
            self.running = false;
        }
    }

    /// 停掉一切播放并清空当前播放器（不挂起流也可调用，stop 语义）。
    fn stop_playback(&mut self) {
        self.pause_playback();
        if let Some(old) = self.player.take() {
            drop(old);
        }
    }
}

fn engine_loop(
    rx: Receiver<EngineCommand>,
    snap: Arc<Mutex<EngineSnapshot>>,
    waker: Arc<Mutex<Option<cpui::Waker>>>,
) {
    let mut output: Option<AudioOutput> = None;
    let ended_signal: Arc<Mutex<Vec<i64>>> = Arc::new(Mutex::new(Vec::new()));
    let mut preloaded: Option<(u64, TrackRef)> = None;

    loop {
        // 命令与自然结束这类离散事件立即唤醒界面；播放进度由 UI 的 1Hz 定时器去快照读取。
        let mut discrete = false;
        let is_playing = snap.lock().map(|s| s.state == PlaybackState::Playing).unwrap_or(false);
        // 播放中 50ms 轮询一次位置；暂停/停止时阻塞在通道上，0 空转
        let cmd = if is_playing {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(c) => Some(c),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => break,
            }
        };

        if let Some(cmd) = cmd {
            discrete = true;
            match cmd {
                EngineCommand::Play { generation, current, next, start } => {
                    if output.is_none() {
                        match build_audio_output() {
                            Ok(o) => output = Some(o),
                            Err(e) => {
                                if let Ok(mut s) = snap.lock() {
                                    s.fatal = Some(crate::i18n::tr_fmt(crate::i18n::Key::ErrOpenOutput, &[("e", &e.to_string())]));
                                }
                                wake_now(&waker);
                                return;
                            }
                        }
                    }
                    let out = output.as_mut().unwrap();
                    out.pause_playback();
                    preloaded = None;
                    ended_signal.lock().map(|mut e| e.clear()).ok();
                    out.fresh_player();
                    let appended = {
                        let player_ref = out.player.as_ref().unwrap();
                        append_one(player_ref, &current, &ended_signal).map(|_| {
                            if let Some(next) = &next {
                                if append_one(player_ref, next, &ended_signal).is_ok() {
                                    preloaded = Some((generation, next.clone()));
                                }
                            }
                        })
                    };
                    match appended {
                        Ok(()) => {
                            // 必须先启动硬件流再 try_seek：try_seek 会阻塞等音频回调线程执行，
                            // 流挂着 pause 时调用会永久死锁。
                            out.start_playback();
                            if !start.is_zero() {
                                if let Some(p) = &out.player {
                                    let _ = p.try_seek(start);
                                }
                            }
                            if let Ok(mut s) = snap.lock() {
                                s.generation = generation;
                                s.current = Some(current.id);
                                s.duration_ms = current.duration_ms;
                                s.position_ms = start.as_millis() as u64;
                                s.state = PlaybackState::Playing;
                            }
                        }
                        Err(reason) => {
                            let id = current.id;
                            out.pause_playback();
                            if let Ok(mut s) = snap.lock() {
                                s.generation = generation;
                                s.current = Some(id);
                                s.duration_ms = current.duration_ms;
                                s.position_ms = 0;
                                s.state = PlaybackState::Stopped;
                                s.failed.push((id, reason));
                            }
                        }
                    }
                }
                EngineCommand::Enqueue { generation, next } => {
                    if let Some(out) = &output {
                        let same = snap.lock().map(|s| s.generation == generation && s.state != PlaybackState::Stopped).unwrap_or(false);
                        if same {
                            if let Some(p) = &out.player {
                                if append_one(p, &next, &ended_signal).is_ok() {
                                    preloaded = Some((generation, next));
                                }
                            }
                        }
                    }
                }
                EngineCommand::Pause => {
                    if let Some(out) = &mut output {
                        out.pause_playback();
                        if let Ok(mut s) = snap.lock() {
                            if s.state == PlaybackState::Playing {
                                s.state = PlaybackState::Paused;
                            }
                        }
                    }
                }
                EngineCommand::Resume => {
                    if let Some(out) = &mut output {
                        if let Ok(mut s) = snap.lock() {
                            if s.state == PlaybackState::Paused {
                                eprintln!("[eng] appended, start_playback");
                            out.start_playback();
                            eprintln!("[eng] started");
                                s.state = PlaybackState::Playing;
                            }
                        }
                    }
                }
                EngineCommand::Stop => {
                    if let Some(out) = &mut output {
                        out.stop_playback();
                    }
                    ended_signal.lock().map(|mut e| e.clear()).ok();
                    preloaded = None;
                    if let Ok(mut s) = snap.lock() {
                        s.state = PlaybackState::Stopped;
                        s.position_ms = 0;
                    }
                }
                EngineCommand::Seek(pos) => {
                    if let Some(out) = &mut output {
                        let target = if let Ok(s) = snap.lock() {
                            let t = if s.duration_ms > 0 { pos.min(Duration::from_millis(s.duration_ms)) } else { pos };
                            t
                        } else {
                            pos
                        };
                        // 暂停态下 seek 时流是挂起的：先临时开流，seek 完成再挂回，避免 try_seek 阻塞死锁
                        let was_running = out.running;
                        if !was_running {
                            let _ = out.stream.play();
                            out.running = true;
                        }
                        if let Some(p) = &out.player {
                            let _ = p.try_seek(target);
                        }
                        if !was_running {
                            out.pause_playback();
                        }
                                        if let Ok(mut s) = snap.lock() {
                            s.position_ms = target.as_millis() as u64;
                        }
                    }
                }
                EngineCommand::SetVolume(gain) => {
                    if let Some(out) = &output {
                        if let Some(p) = &out.player {
                            p.set_volume(gain);
                        }
                    }
                }
            }
        }

        // 处理自然结束信号：预载的下一首在响就把当前切到下一首，否则停并挂起声卡
        let ended_now = ended_signal.lock().map(|mut e| std::mem::take(&mut *e)).unwrap_or_default();
        if !ended_now.is_empty() {
            let mut stop_output = false;
            if let Ok(mut s) = snap.lock() {
                for id in ended_now {
                    if s.current == Some(id) {
                        if let Some((_, next)) = preloaded.take_if(|(g, _)| *g == s.generation) {
                            s.current = Some(next.id);
                            s.duration_ms = next.duration_ms;
                            s.position_ms = 0;
                            s.state = PlaybackState::Playing;
                        } else {
                            s.state = PlaybackState::Stopped;
                            stop_output = true;
                        }
                        s.ended.push(id);
                    }
                }
            }
            if stop_output {
                if let Some(out) = &mut output {
                    out.pause_playback();
                }
            }
            wake_now(&waker);
        }

        // 轮询位置（暂停态位置不变，不必每轮读取）
        let mut suspend_after = false;
        if let Ok(mut s) = snap.lock() {
            if s.state == PlaybackState::Playing {
                let pos = output.as_ref().and_then(|o| o.player.as_ref()).map(|p| p.get_pos()).unwrap_or(Duration::ZERO).as_millis() as u64;
                s.position_ms = pos;
                // 兜底：回调未到时若队列已空也视为自然结束
                if let Some(out) = &output {
                    if out.player.as_ref().map(|p| p.empty()).unwrap_or(true) && s.current.is_some() {
                        if let Some(id) = s.current {
                            let already = s.ended.last() == Some(&id);
                            if !already {
                                if let Some((_, next)) = preloaded.take_if(|(g, _)| *g == s.generation) {
                                    s.current = Some(next.id);
                                    s.duration_ms = next.duration_ms;
                                    s.position_ms = 0;
                                } else {
                                    s.state = PlaybackState::Stopped;
                                    suspend_after = true;
                                }
                                s.ended.push(id);
                                discrete = true;
                            }
                        }
                    }
                }
            }
        }
        if suspend_after {
            if let Some(out) = &mut output {
                out.pause_playback();
            }
        }
        // 只有命令、自然结束或失败才唤醒界面；进度位置由 UI 的 1Hz 定时器读取快照，
        // 避免每 50ms 一次 wake 触发整窗重绘。
        if discrete {
            wake_now(&waker);
        }
    }
}
