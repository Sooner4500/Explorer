use crate::video::{
    AbLoopState, PlaybackSnapshot, SPEED_MAX, SPEED_MIN, VideoBackend, VideoPollResult,
    build_atempo_filter,
};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use eframe::egui::{Color32, ColorImage};
use serde_json::Value;
use std::collections::VecDeque;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const MAX_DECODE_DIM: u32 = 1920;
const VIDEO_QUEUE_CAPACITY: usize = 5;
const AUDIO_BUFFER_SECS: f32 = 0.45;
const SCRUB_DEBOUNCE: Duration = Duration::from_millis(60);
const SPEED_DEBOUNCE: Duration = Duration::from_millis(90);

#[derive(Debug, Clone)]
pub struct VideoProbe {
    pub duration: f64,
    pub display_width: u32,
    pub display_height: u32,
    pub decode_width: u32,
    pub decode_height: u32,
    pub fps: f64,
    pub has_audio: bool,
}

struct DecodedVideoFrame {
    pts: f64,
    image: ColorImage,
}

struct AudioShared {
    samples: Mutex<VecDeque<f32>>,
    max_samples: usize,
    paused: AtomicBool,
    muted: AtomicBool,
    volume_bits: AtomicU32,
    frames_played: AtomicU64,
    stream_ended: AtomicBool,
}

impl AudioShared {
    fn new(sample_rate: u32) -> Self {
        let max_samples = ((sample_rate as f32) * 2.0 * AUDIO_BUFFER_SECS).round() as usize;
        Self {
            samples: Mutex::new(VecDeque::with_capacity(max_samples)),
            max_samples: max_samples.max(4096),
            paused: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            volume_bits: AtomicU32::new(1.0_f32.to_bits()),
            frames_played: AtomicU64::new(0),
            stream_ended: AtomicBool::new(false),
        }
    }

    fn set_volume(&self, volume: f32) {
        self.volume_bits
            .store(volume.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    fn volume(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Ordering::Relaxed))
    }

    fn reset_buffer(&self) {
        if let Ok(mut q) = self.samples.lock() {
            q.clear();
        }
        self.frames_played.store(0, Ordering::Release);
        self.stream_ended.store(false, Ordering::Release);
    }

    fn fill_interleaved_f32(&self, out: &mut [f32], channels: usize) {
        if self.paused.load(Ordering::Relaxed) || channels == 0 {
            out.fill(0.0);
            return;
        }
        let muted = self.muted.load(Ordering::Relaxed);
        let vol = self.volume();
        let gain = if muted { 0.0 } else { vol * vol };

        let mut q = match self.samples.lock() {
            Ok(guard) => guard,
            Err(_) => {
                out.fill(0.0);
                return;
            }
        };

        let mut played_frames = 0_u64;
        for frame in out.chunks_exact_mut(channels) {
            if q.len() >= 2 {
                let l = q.pop_front().unwrap_or(0.0) * gain;
                let r = q.pop_front().unwrap_or(0.0) * gain;
                if channels == 1 {
                    frame[0] = (l + r) * 0.5;
                } else {
                    frame[0] = l;
                    frame[1] = r;
                    for extra in &mut frame[2..] {
                        *extra = 0.0;
                    }
                }
                played_frames += 1;
            } else {
                frame.fill(0.0);
            }
        }
        if played_frames > 0 {
            self.frames_played
                .fetch_add(played_frames, Ordering::Release);
        }
    }
}

struct AudioOutput {
    _stream: cpal::Stream,
    sample_rate: u32,
    shared: Arc<AudioShared>,
}

impl AudioOutput {
    fn try_open(volume: f32, muted: bool) -> Option<Self> {
        let host = cpal::default_host();
        let device = host.default_output_device()?;
        let config = device.default_output_config().ok()?;
        let sample_rate = config.sample_rate().0;
        let channels = usize::from(config.channels());
        let shared = Arc::new(AudioShared::new(sample_rate));
        shared.set_volume(volume);
        shared.muted.store(muted, Ordering::Relaxed);

        let err_fn = |_err| {};
        let stream_config: cpal::StreamConfig = config.clone().into();
        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => {
                let s = Arc::clone(&shared);
                device
                    .build_output_stream(
                        &stream_config,
                        move |data: &mut [f32], _| s.fill_interleaved_f32(data, channels),
                        err_fn,
                        None,
                    )
                    .ok()?
            }
            cpal::SampleFormat::I16 => {
                let s = Arc::clone(&shared);
                device
                    .build_output_stream(
                        &stream_config,
                        move |data: &mut [i16], _| {
                            let mut buf = vec![0.0_f32; data.len()];
                            s.fill_interleaved_f32(&mut buf, channels);
                            for (dst, src) in data.iter_mut().zip(buf) {
                                *dst = (src.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16;
                            }
                        },
                        err_fn,
                        None,
                    )
                    .ok()?
            }
            cpal::SampleFormat::U16 => {
                let s = Arc::clone(&shared);
                device
                    .build_output_stream(
                        &stream_config,
                        move |data: &mut [u16], _| {
                            let mut buf = vec![0.0_f32; data.len()];
                            s.fill_interleaved_f32(&mut buf, channels);
                            for (dst, src) in data.iter_mut().zip(buf) {
                                *dst = ((src.clamp(-1.0, 1.0) * 0.5 + 0.5) * f32::from(u16::MAX))
                                    as u16;
                            }
                        },
                        err_fn,
                        None,
                    )
                    .ok()?
            }
            _ => return None,
        };
        stream.play().ok()?;
        Some(Self {
            _stream: stream,
            sample_rate,
            shared,
        })
    }
}

struct RunningPipeline {
    stop_flag: Arc<AtomicBool>,
    video_child: Arc<Mutex<Option<Child>>>,
    audio_child: Arc<Mutex<Option<Child>>>,
    video_rx: Receiver<DecodedVideoFrame>,
    pending_frame: Option<DecodedVideoFrame>,
    video_eof: bool,
    uses_audio_clock: bool,
    base_pos: f64,
    wall_anchor: Instant,
    speed: f32,
}

impl RunningPipeline {
    fn shutdown(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        kill_child(&self.video_child);
        kill_child(&self.audio_child);
    }
}

impl Drop for RunningPipeline {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct ScrubPreviewState {
    target_pos: f64,
    last_spawn_at: Option<Instant>,
    inflight_rx: Option<Receiver<Option<ColorImage>>>,
    inflight_child: Arc<Mutex<Option<Child>>>,
}

pub struct FfmpegVideoBackend {
    repaint_ctx: eframe::egui::Context,
    ffmpeg_bin: PathBuf,
    ffprobe_bin: PathBuf,
    path: Option<PathBuf>,
    probe: Option<VideoProbe>,
    audio: Option<AudioOutput>,
    pipeline: Option<RunningPipeline>,
    scrub: Option<ScrubPreviewState>,
    pending_speed_restart: Option<Instant>,
    snapshot: PlaybackSnapshot,
}

impl FfmpegVideoBackend {
    pub fn new(
        repaint_ctx: eframe::egui::Context,
        volume: f32,
        muted: bool,
        loop_at_end: bool,
    ) -> Self {
        let snapshot = PlaybackSnapshot {
            volume: volume.clamp(0.0, 1.0),
            muted,
            loop_at_end,
            ..Default::default()
        };
        Self {
            repaint_ctx,
            ffmpeg_bin: resolve_tool("ffmpeg"),
            ffprobe_bin: resolve_tool("ffprobe"),
            path: None,
            probe: None,
            audio: None,
            pipeline: None,
            scrub: None,
            pending_speed_restart: None,
            snapshot,
        }
    }

    fn stop_pipeline(&mut self) {
        if let Some(mut p) = self.pipeline.take() {
            p.shutdown();
        }
        if let Some(audio) = &self.audio {
            audio.shared.reset_buffer();
            audio.shared.paused.store(true, Ordering::Release);
        }
    }

    fn cancel_scrub(&mut self) {
        if let Some(scrub) = self.scrub.take() {
            kill_child(&scrub.inflight_child);
        }
    }

    fn start_pipeline(&mut self, start_pos: f64) {
        self.stop_pipeline();
        self.cancel_scrub();
        self.pending_speed_restart = None;

        let (Some(path), Some(probe)) = (self.path.clone(), self.probe.clone()) else {
            return;
        };

        let clamped_start = if probe.duration > 0.0 {
            start_pos.clamp(0.0, (probe.duration - 0.05).max(0.0))
        } else {
            start_pos.max(0.0)
        };
        self.snapshot.position = clamped_start;

        let stop_flag = Arc::new(AtomicBool::new(false));
        let video_child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        let audio_child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));

        let (video_tx, video_rx) = mpsc::sync_channel::<DecodedVideoFrame>(VIDEO_QUEUE_CAPACITY);
        let speed = self.snapshot.speed;

        spawn_video_worker(
            self.ffmpeg_bin.clone(),
            path.clone(),
            probe.clone(),
            clamped_start,
            Arc::clone(&stop_flag),
            Arc::clone(&video_child),
            video_tx,
            self.repaint_ctx.clone(),
        );

        let mut uses_audio_clock = false;
        if probe.has_audio {
            if self.audio.is_none() {
                self.audio = AudioOutput::try_open(self.snapshot.volume, self.snapshot.muted);
            }
            if let Some(audio) = &self.audio {
                audio.shared.reset_buffer();
                audio.shared.set_volume(self.snapshot.volume);
                audio
                    .shared
                    .muted
                    .store(self.snapshot.muted, Ordering::Relaxed);
                audio
                    .shared
                    .paused
                    .store(self.snapshot.paused, Ordering::Release);
                spawn_audio_worker(
                    self.ffmpeg_bin.clone(),
                    path,
                    clamped_start,
                    speed,
                    audio.sample_rate,
                    Arc::clone(&stop_flag),
                    Arc::clone(&audio_child),
                    Arc::clone(&audio.shared),
                );
                uses_audio_clock = true;
            }
        }

        self.pipeline = Some(RunningPipeline {
            stop_flag,
            video_child,
            audio_child,
            video_rx,
            pending_frame: None,
            video_eof: false,
            uses_audio_clock,
            base_pos: clamped_start,
            wall_anchor: Instant::now(),
            speed,
        });
    }

    fn current_clock_position(&self) -> f64 {
        let Some(p) = &self.pipeline else {
            return self.snapshot.position;
        };
        if self.snapshot.paused {
            return p.base_pos;
        }
        if p.uses_audio_clock
            && let Some(audio) = &self.audio
        {
            let frames = audio.shared.frames_played.load(Ordering::Acquire);
            if frames > 0 {
                let played_secs = (frames as f64) / f64::from(audio.sample_rate.max(1));
                return p.base_pos + played_secs * f64::from(p.speed);
            }
            // Before the first audio samples reach the hardware callback, hold near base_pos
            // briefly (capped to 120ms) so video doesn't race ahead of audio startup.
            let startup_elapsed = p.wall_anchor.elapsed().as_secs_f64().min(0.12);
            return p.base_pos + startup_elapsed * f64::from(p.speed);
        }
        p.base_pos + p.wall_anchor.elapsed().as_secs_f64() * f64::from(p.speed)
    }

    fn spawn_scrub_frame(&mut self, target_pos: f64) {
        let (Some(path), Some(probe)) = (self.path.clone(), self.probe.clone()) else {
            return;
        };
        let ffmpeg_bin = self.ffmpeg_bin.clone();
        let repaint_ctx = self.repaint_ctx.clone();
        let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        let child_for_thread = Arc::clone(&child_slot);
        let (tx, rx) = mpsc::channel();

        if let Some(prev) = self.scrub.as_mut() {
            kill_child(&prev.inflight_child);
            prev.inflight_child = child_slot;
            prev.inflight_rx = Some(rx);
            prev.last_spawn_at = Some(Instant::now());
        } else {
            self.scrub = Some(ScrubPreviewState {
                target_pos,
                last_spawn_at: Some(Instant::now()),
                inflight_rx: Some(rx),
                inflight_child: child_slot,
            });
        }

        let _ = thread::Builder::new()
            .name("viewalpha-video-scrub".into())
            .spawn(move || {
                let img = decode_single_rgba_frame(
                    &ffmpeg_bin,
                    &path,
                    target_pos,
                    probe.decode_width,
                    probe.decode_height,
                    &child_for_thread,
                );
                let _ = tx.send(img);
                repaint_ctx.request_repaint();
            });
    }
}

impl Drop for FfmpegVideoBackend {
    fn drop(&mut self) {
        self.close();
    }
}

impl VideoBackend for FfmpegVideoBackend {
    fn open(&mut self, path: &Path, start_pos: f64) -> Result<(), String> {
        self.close();

        let probe = probe_video(&self.ffprobe_bin, path)?;
        self.path = Some(path.to_path_buf());
        self.snapshot.duration = probe.duration;
        self.snapshot.position = start_pos.max(0.0);
        self.snapshot.paused = false;
        self.snapshot.speed = 1.0;
        self.snapshot.ab_loop = AbLoopState::None;
        self.snapshot.width = probe.display_width;
        self.snapshot.height = probe.display_height;
        self.snapshot.fps = probe.fps;
        self.snapshot.has_audio = probe.has_audio;
        self.snapshot.status_note = None;
        self.probe = Some(probe);

        self.start_pipeline(start_pos);
        Ok(())
    }

    fn close(&mut self) {
        self.stop_pipeline();
        self.cancel_scrub();
        self.pending_speed_restart = None;
        self.path = None;
        self.probe = None;
        self.snapshot.duration = 0.0;
        self.snapshot.position = 0.0;
        self.snapshot.ab_loop = AbLoopState::None;
    }

    fn set_paused(&mut self, paused: bool) {
        if self.snapshot.paused == paused {
            return;
        }
        let now_pos = self.current_clock_position();
        self.snapshot.paused = paused;
        self.snapshot.position = now_pos;

        if let Some(p) = &mut self.pipeline {
            p.base_pos = now_pos;
            p.wall_anchor = Instant::now();
            if p.uses_audio_clock
                && let Some(audio) = &self.audio
            {
                audio.shared.frames_played.store(0, Ordering::Release);
                audio.shared.paused.store(paused, Ordering::Release);
            }
        } else if !paused && self.path.is_some() {
            // Restart from 0 if we had paused at EOF
            let restart_at =
                if self.snapshot.duration > 0.0 && now_pos >= self.snapshot.duration - 0.1 {
                    0.0
                } else {
                    now_pos
                };
            self.start_pipeline(restart_at);
        }
    }

    fn seek(&mut self, seconds: f64, scrubbing: bool) {
        let target = if self.snapshot.duration > 0.0 {
            seconds.clamp(0.0, self.snapshot.duration)
        } else {
            seconds.max(0.0)
        };
        self.snapshot.position = target;

        if scrubbing {
            self.stop_pipeline();
            let should_spawn = match &self.scrub {
                Some(s) => s
                    .last_spawn_at
                    .is_none_or(|t| t.elapsed() >= SCRUB_DEBOUNCE),
                None => true,
            };
            if let Some(s) = &mut self.scrub {
                s.target_pos = target;
            } else {
                self.scrub = Some(ScrubPreviewState {
                    target_pos: target,
                    last_spawn_at: None,
                    inflight_rx: None,
                    inflight_child: Arc::new(Mutex::new(None)),
                });
            }
            if should_spawn {
                self.spawn_scrub_frame(target);
            }
        } else {
            self.start_pipeline(target);
        }
    }

    fn set_volume(&mut self, volume: f32) {
        let clamped = volume.clamp(0.0, 1.0);
        self.snapshot.volume = clamped;
        if let Some(audio) = &self.audio {
            audio.shared.set_volume(clamped);
        }
    }

    fn set_muted(&mut self, muted: bool) {
        self.snapshot.muted = muted;
        if let Some(audio) = &self.audio {
            audio.shared.muted.store(muted, Ordering::Relaxed);
        }
    }

    fn set_speed(&mut self, speed: f32) {
        let clamped = speed.clamp(SPEED_MIN, SPEED_MAX);
        if (self.snapshot.speed - clamped).abs() < 0.002 {
            return;
        }
        let now_pos = self.current_clock_position();
        self.snapshot.position = now_pos;
        self.snapshot.speed = clamped;
        if self.path.is_some() && self.scrub.is_none() {
            self.pending_speed_restart = Some(Instant::now() + SPEED_DEBOUNCE);
        }
    }

    fn set_ab_loop(&mut self, ab_loop: AbLoopState) {
        self.snapshot.ab_loop = ab_loop;
        if let AbLoopState::Looping { a, b } = ab_loop
            && self.path.is_some()
            && self.scrub.is_none()
        {
            let pos = self.current_clock_position();
            if pos < a || pos >= b {
                self.start_pipeline(a);
            }
        }
    }

    fn set_loop_at_end(&mut self, loop_at_end: bool) {
        self.snapshot.loop_at_end = loop_at_end;
    }

    fn poll(&mut self) -> VideoPollResult {
        if let Some(due) = self.pending_speed_restart
            && Instant::now() >= due
        {
            self.pending_speed_restart = None;
            let pos = self.current_clock_position();
            self.start_pipeline(pos);
        }

        if let Some(scrub) = &mut self.scrub {
            let mut latest_frame = None;
            if let Some(rx) = &scrub.inflight_rx
                && let Ok(img) = rx.try_recv()
            {
                latest_frame = img;
                scrub.inflight_rx = None;
            }
            let target = scrub.target_pos;
            let needs_catchup = scrub.inflight_rx.is_none()
                && scrub
                    .last_spawn_at
                    .is_some_and(|t| t.elapsed() >= SCRUB_DEBOUNCE)
                && (self.snapshot.position - target).abs() > 0.01;
            if needs_catchup {
                self.spawn_scrub_frame(self.snapshot.position);
            }
            return VideoPollResult {
                frame: latest_frame,
                snapshot: self.snapshot.clone(),
                next_repaint_in: Some(Duration::from_millis(33)),
            };
        }

        let mut latest_frame: Option<ColorImage> = None;
        let mut next_repaint_in = self
            .pending_speed_restart
            .map(|due| due.saturating_duration_since(Instant::now()));

        if self.pipeline.is_some() {
            let clock_pos = self.current_clock_position();
            if self.snapshot.duration > 0.0 {
                self.snapshot.position = clock_pos.clamp(0.0, self.snapshot.duration);
            } else {
                self.snapshot.position = clock_pos.max(0.0);
            }

            if !self.snapshot.paused
                && let AbLoopState::Looping { a, b } = self.snapshot.ab_loop
                && clock_pos >= b
            {
                self.start_pipeline(a);
                return VideoPollResult {
                    frame: None,
                    snapshot: self.snapshot.clone(),
                    next_repaint_in: Some(Duration::from_millis(16)),
                };
            }

            let paused = self.snapshot.paused;
            let mut hit_eof = false;

            if let Some(p) = &mut self.pipeline {
                // Always pull at least the very first frame (even if paused after a seek)
                if p.pending_frame.is_none() && !p.video_eof {
                    match p.video_rx.try_recv() {
                        Ok(f) => p.pending_frame = Some(f),
                        Err(TryRecvError::Disconnected) => p.video_eof = true,
                        Err(TryRecvError::Empty) => {}
                    }
                }

                if paused {
                    if let Some(f) = p.pending_frame.take()
                        && f.pts <= p.base_pos + 0.2
                    {
                        latest_frame = Some(f.image);
                    }
                } else {
                    loop {
                        let due_now = p
                            .pending_frame
                            .as_ref()
                            .is_some_and(|f| f.pts <= clock_pos + 0.004);
                        if !due_now {
                            break;
                        }
                        if let Some(f) = p.pending_frame.take() {
                            latest_frame = Some(f.image);
                        }
                        match p.video_rx.try_recv() {
                            Ok(next) => p.pending_frame = Some(next),
                            Err(TryRecvError::Disconnected) => {
                                p.video_eof = true;
                                break;
                            }
                            Err(TryRecvError::Empty) => break,
                        }
                    }

                    if let Some(upcoming) = &p.pending_frame {
                        let wait_video_secs = (upcoming.pts - clock_pos).max(0.0);
                        let wait_real_secs = wait_video_secs / f64::from(p.speed.max(SPEED_MIN));
                        let delay = Duration::from_secs_f64(wait_real_secs.clamp(0.004, 0.05));
                        next_repaint_in =
                            Some(next_repaint_in.map_or(delay, |existing| existing.min(delay)));
                    } else if p.video_eof {
                        hit_eof = true;
                    } else {
                        let delay = Duration::from_millis(16);
                        next_repaint_in =
                            Some(next_repaint_in.map_or(delay, |existing| existing.min(delay)));
                    }
                }
            }

            if hit_eof && !self.snapshot.paused {
                if let AbLoopState::Looping { a, .. } = self.snapshot.ab_loop {
                    self.start_pipeline(a);
                } else if self.snapshot.loop_at_end {
                    self.start_pipeline(0.0);
                } else {
                    self.stop_pipeline();
                    if self.snapshot.duration > 0.0 {
                        self.snapshot.position = self.snapshot.duration;
                    }
                    self.snapshot.paused = true;
                }
                next_repaint_in = Some(Duration::from_millis(16));
            }
        }

        VideoPollResult {
            frame: latest_frame,
            snapshot: self.snapshot.clone(),
            next_repaint_in,
        }
    }
}

pub fn resolve_tool(name: &str) -> PathBuf {
    #[cfg(windows)]
    let file_name = format!("{name}.exe");
    #[cfg(not(windows))]
    let file_name = name.to_owned();

    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(&file_name);
        if sibling.is_file() {
            return sibling;
        }
    }
    PathBuf::from(file_name)
}

fn configure_no_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

fn kill_child(slot: &Arc<Mutex<Option<Child>>>) {
    if let Ok(mut guard) = slot.lock()
        && let Some(mut child) = guard.take()
    {
        let _ = child.kill();
        let _ = child.wait();
    }
}

pub fn probe_video(ffprobe_bin: &Path, path: &Path) -> Result<VideoProbe, String> {
    let mut cmd = Command::new(ffprobe_bin);
    cmd.args([
        "-v",
        "error",
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
    ])
    .arg(path)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    configure_no_window(&mut cmd);

    let out = cmd.output().map_err(|err| {
        if err.kind() == io::ErrorKind::NotFound {
            "ffprobe not found — install ffmpeg or place ffmpeg/ffprobe next to viewalpha-video (press V for external player)".to_owned()
        } else {
            format!("Failed to run ffprobe: {err}")
        }
    })?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("ffprobe failed: {}", stderr.trim()));
    }

    let json: Value = serde_json::from_slice(&out.stdout)
        .map_err(|err| format!("Invalid ffprobe JSON: {err}"))?;
    parse_probe_json(&json)
}

fn parse_probe_json(json: &Value) -> Result<VideoProbe, String> {
    let streams = json
        .get("streams")
        .and_then(Value::as_array)
        .ok_or_else(|| "No media streams found".to_owned())?;

    let video_stream = streams
        .iter()
        .find(|s| s.get("codec_type").and_then(Value::as_str) == Some("video"))
        .ok_or_else(|| "No video stream found".to_owned())?;

    let has_audio = streams
        .iter()
        .any(|s| s.get("codec_type").and_then(Value::as_str) == Some("audio"));

    let raw_w = video_stream
        .get("width")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let raw_h = video_stream
        .get("height")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    if raw_w == 0 || raw_h == 0 {
        return Err("Video stream has zero dimensions".to_owned());
    }

    let mut disp_w = f64::from(raw_w);
    let mut disp_h = f64::from(raw_h);
    if let Some(sar) = video_stream
        .get("sample_aspect_ratio")
        .and_then(Value::as_str)
        && let Some((num, den)) = parse_ratio(sar)
        && num > 0.0
        && den > 0.0
        && (num - den).abs() > 1e-4
    {
        disp_w *= num / den;
    }

    let rot = extract_rotation_degrees(video_stream);
    if (rot.abs() % 180) == 90 {
        std::mem::swap(&mut disp_w, &mut disp_h);
    }

    let display_width = (disp_w.round() as u32).max(2);
    let display_height = (disp_h.round() as u32).max(2);
    let (decode_width, decode_height) =
        fit_even_dimensions(display_width, display_height, MAX_DECODE_DIM);

    let fps = video_stream
        .get("avg_frame_rate")
        .and_then(Value::as_str)
        .and_then(parse_fraction)
        .filter(|v| (1.0..=240.0).contains(v))
        .or_else(|| {
            video_stream
                .get("r_frame_rate")
                .and_then(Value::as_str)
                .and_then(parse_fraction)
                .filter(|v| (1.0..=240.0).contains(v))
        })
        .unwrap_or(30.0)
        .clamp(1.0, 60.0);

    let duration = json
        .get("format")
        .and_then(|f| f.get("duration"))
        .and_then(parse_f64_value)
        .or_else(|| video_stream.get("duration").and_then(parse_f64_value))
        .unwrap_or(0.0)
        .max(0.0);

    Ok(VideoProbe {
        duration,
        display_width,
        display_height,
        decode_width,
        decode_height,
        fps,
        has_audio,
    })
}

fn fit_even_dimensions(w: u32, h: u32, max_dim: u32) -> (u32, u32) {
    let max_side = w.max(h);
    let (sw, sh) = if max_side > max_dim {
        let scale = f64::from(max_dim) / f64::from(max_side);
        (
            (f64::from(w) * scale).round() as u32,
            (f64::from(h) * scale).round() as u32,
        )
    } else {
        (w, h)
    };
    let even_w = (sw & !1).max(2);
    let even_h = (sh & !1).max(2);
    (even_w, even_h)
}

fn extract_rotation_degrees(stream: &Value) -> i32 {
    if let Some(rot) = stream
        .get("tags")
        .and_then(|t| t.get("rotate"))
        .and_then(parse_f64_value)
    {
        return rot.round() as i32;
    }
    if let Some(list) = stream.get("side_data_list").and_then(Value::as_array) {
        for item in list {
            if let Some(rot) = item.get("rotation").and_then(parse_f64_value) {
                return rot.round() as i32;
            }
        }
    }
    0
}

fn parse_ratio(s: &str) -> Option<(f64, f64)> {
    let (a, b) = s.split_once(':')?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

fn parse_fraction(s: &str) -> Option<f64> {
    if let Some((a, b)) = s.split_once('/') {
        let num: f64 = a.parse().ok()?;
        let den: f64 = b.parse().ok()?;
        if den > 0.0 { Some(num / den) } else { None }
    } else {
        s.parse().ok()
    }
}

fn parse_f64_value(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
}

#[allow(clippy::too_many_arguments)]
fn spawn_video_worker(
    ffmpeg_bin: PathBuf,
    path: PathBuf,
    probe: VideoProbe,
    start_pos: f64,
    stop_flag: Arc<AtomicBool>,
    child_slot: Arc<Mutex<Option<Child>>>,
    tx: SyncSender<DecodedVideoFrame>,
    repaint_ctx: eframe::egui::Context,
) {
    let _ = thread::Builder::new()
        .name("viewalpha-video-dec".into())
        .spawn(move || {
            let mut cmd = Command::new(&ffmpeg_bin);
            cmd.args(["-hide_banner", "-loglevel", "error"]);
            if start_pos > 0.001 {
                cmd.args(["-ss", &format!("{start_pos:.3}")]);
            }
            let vf = format!(
                "scale={}:{}:flags=fast_bilinear",
                probe.decode_width, probe.decode_height
            );
            cmd.arg("-i")
                .arg(&path)
                .args([
                    "-an",
                    "-sn",
                    "-dn",
                    "-fps_mode",
                    "cfr",
                    "-r",
                    &format!("{:.4}", probe.fps),
                    "-vf",
                    &vf,
                    "-pix_fmt",
                    "rgba",
                    "-f",
                    "rawvideo",
                    "-",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            configure_no_window(&mut cmd);

            let Ok(mut child) = cmd.spawn() else {
                return;
            };
            let Some(mut stdout) = child.stdout.take() else {
                let _ = child.kill();
                let _ = child.wait();
                return;
            };
            if let Ok(mut guard) = child_slot.lock() {
                *guard = Some(child);
            }

            let w = probe.decode_width as usize;
            let h = probe.decode_height as usize;
            let frame_bytes = w * h * 4;
            let mut buf = vec![0_u8; frame_bytes];
            let mut frame_idx: u64 = 0;

            while !stop_flag.load(Ordering::Relaxed) {
                if stdout.read_exact(&mut buf).is_err() {
                    break;
                }
                let pixels: Vec<Color32> = buf
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|px| Color32::from_rgba_unmultiplied(px[0], px[1], px[2], px[3]))
                    .collect();
                let image = ColorImage::new([w, h], pixels);
                let pts = start_pos + (frame_idx as f64) / probe.fps;
                frame_idx += 1;

                if tx.send(DecodedVideoFrame { pts, image }).is_err() {
                    break;
                }
                repaint_ctx.request_repaint();
            }

            kill_child(&child_slot);
            repaint_ctx.request_repaint();
        });
}

#[allow(clippy::too_many_arguments)]
fn spawn_audio_worker(
    ffmpeg_bin: PathBuf,
    path: PathBuf,
    start_pos: f64,
    speed: f32,
    sample_rate: u32,
    stop_flag: Arc<AtomicBool>,
    child_slot: Arc<Mutex<Option<Child>>>,
    shared: Arc<AudioShared>,
) {
    let _ = thread::Builder::new()
        .name("viewalpha-audio-dec".into())
        .spawn(move || {
            let mut cmd = Command::new(&ffmpeg_bin);
            cmd.args(["-hide_banner", "-loglevel", "error"]);
            if start_pos > 0.001 {
                cmd.args(["-ss", &format!("{start_pos:.3}")]);
            }
            cmd.arg("-i").arg(&path).args(["-vn", "-sn", "-dn"]);
            let atempo = build_atempo_filter(speed);
            if !atempo.is_empty() {
                cmd.args(["-af", &atempo]);
            }
            cmd.args([
                "-ac",
                "2",
                "-ar",
                &sample_rate.to_string(),
                "-f",
                "f32le",
                "-",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
            configure_no_window(&mut cmd);

            let Ok(mut child) = cmd.spawn() else {
                shared.stream_ended.store(true, Ordering::Release);
                return;
            };
            let Some(mut stdout) = child.stdout.take() else {
                let _ = child.kill();
                let _ = child.wait();
                shared.stream_ended.store(true, Ordering::Release);
                return;
            };
            if let Ok(mut guard) = child_slot.lock() {
                *guard = Some(child);
            }

            let mut raw = vec![0_u8; 4096 * 4];
            let mut carry = Vec::with_capacity(4);

            while !stop_flag.load(Ordering::Relaxed) {
                let n = match stdout.read(&mut raw) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                let mut slice_start = 0;
                let mut floats = Vec::with_capacity(n / 4 + 1);
                if !carry.is_empty() {
                    while carry.len() < 4 && slice_start < n {
                        carry.push(raw[slice_start]);
                        slice_start += 1;
                    }
                    if carry.len() == 4 {
                        floats.push(f32::from_le_bytes([carry[0], carry[1], carry[2], carry[3]]));
                        carry.clear();
                    }
                }
                let rem = &raw[slice_start..n];
                let (chunks, tail) = rem.as_chunks::<4>();
                for ch in chunks {
                    floats.push(f32::from_le_bytes(*ch));
                }
                carry.extend_from_slice(tail);

                let mut idx = 0;
                while idx < floats.len() && !stop_flag.load(Ordering::Relaxed) {
                    let pushed = if let Ok(mut q) = shared.samples.lock() {
                        let avail = shared.max_samples.saturating_sub(q.len());
                        if avail > 0 {
                            let take = avail.min(floats.len() - idx);
                            q.extend(&floats[idx..idx + take]);
                            idx += take;
                            true
                        } else {
                            false
                        }
                    } else {
                        break;
                    };
                    if !pushed {
                        thread::sleep(Duration::from_millis(8));
                    }
                }
            }

            shared.stream_ended.store(true, Ordering::Release);
            kill_child(&child_slot);
        });
}

fn decode_single_rgba_frame(
    ffmpeg_bin: &Path,
    path: &Path,
    seek_secs: f64,
    decode_w: u32,
    decode_h: u32,
    child_slot: &Arc<Mutex<Option<Child>>>,
) -> Option<ColorImage> {
    let mut cmd = Command::new(ffmpeg_bin);
    let vf = format!("scale={decode_w}:{decode_h}:flags=fast_bilinear");
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-ss",
        &format!("{:.3}", seek_secs.max(0.0)),
        "-i",
    ])
    .arg(path)
    .args([
        "-frames:v",
        "1",
        "-vf",
        &vf,
        "-pix_fmt",
        "rgba",
        "-f",
        "rawvideo",
        "-",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    configure_no_window(&mut cmd);

    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    if let Ok(mut guard) = child_slot.lock() {
        *guard = Some(child);
    }

    let w = decode_w as usize;
    let h = decode_h as usize;
    let mut buf = vec![0_u8; w * h * 4];
    let ok = stdout.read_exact(&mut buf).is_ok();
    kill_child(child_slot);
    if !ok {
        return None;
    }

    let pixels: Vec<Color32> = buf
        .as_chunks::<4>()
        .0
        .iter()
        .map(|px| Color32::from_rgba_unmultiplied(px[0], px[1], px[2], px[3]))
        .collect();
    Some(ColorImage::new([w, h], pixels))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn parses_rotated_ffprobe_json_and_caps_dimensions() {
        let raw = serde_json::json!({
            "format": { "duration": "123.45" },
            "streams": [
                {
                    "codec_type": "video",
                    "width": 3840,
                    "height": 2160,
                    "avg_frame_rate": "60000/1001",
                    "tags": { "rotate": "90" }
                },
                {
                    "codec_type": "audio"
                }
            ]
        });
        let probe = parse_probe_json(&raw).unwrap();
        assert!((probe.duration - 123.45).abs() < 1e-3);
        assert_eq!(probe.display_width, 2160);
        assert_eq!(probe.display_height, 3840);
        assert_eq!(probe.decode_width, 1080);
        assert_eq!(probe.decode_height, 1920);
        assert!((probe.fps - 59.94).abs() < 0.02);
        assert!(probe.has_audio);
    }

    #[test]
    fn probes_and_decodes_synthetic_mp4_when_ffmpeg_available() {
        let ffmpeg = resolve_tool("ffmpeg");
        let ffprobe = resolve_tool("ffprobe");
        if Command::new(&ffmpeg).arg("-version").output().is_err() {
            return;
        }

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("viewalpha_video_test_{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let mp4 = dir.join("sample.mp4");

        let status = Command::new(&ffmpeg)
            .args([
                "-y",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=duration=2:size=160x120:rate=15",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=2",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
            ])
            .arg(&mp4)
            .status()
            .unwrap();
        assert!(status.success(), "failed to generate synthetic test mp4");

        let probe = probe_video(&ffprobe, &mp4).unwrap();
        assert_eq!(probe.decode_width, 160);
        assert_eq!(probe.decode_height, 120);
        assert!(probe.duration >= 1.8 && probe.duration <= 2.3);
        assert!(probe.has_audio);

        let ctx = eframe::egui::Context::default();
        let mut backend = FfmpegVideoBackend::new(ctx, 0.8, true, true);
        backend.open(&mp4, 0.0).unwrap();

        let mut got_frame = None;
        for _ in 0..40 {
            let polled = backend.poll();
            if let Some(frame) = polled.frame {
                got_frame = Some(frame);
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        let frame = got_frame.expect("expected decoded video frame");
        assert_eq!(frame.size, [160, 120]);

        backend.seek(1.0, false);
        backend.close();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
