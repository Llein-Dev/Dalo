//! Trình phát video trực tiếp đa nền tảng (Linux / macOS / Windows) cho GPUI Lightbox.
//!
//! Kiến trúc giải mã & trình chiếu trực tiếp thuần Rust:
//! - Giải mã khung hình BGRA trực tiếp qua `ffmpeg` (`-pix_fmt bgra -f rawvideo`) và đẩy thẳng
//!   vào `gpui::RenderImage` (GPU texture upload 0 lần đảo kênh màu).
//! - Giải mã & phát âm thanh đồng bộ đa nền tảng qua `cpal` (PipeWire/Pulse/ALSA trên Linux,
//!   CoreAudio trên macOS, WASAPI trên Windows).
//! - Hỗ trợ Play / Pause, Tua (Seek), Tắt tiếng (Mute), Phát lại (Replay) và dọn sạch toàn bộ
//!   tiến trình `ffmpeg` + stream `cpal` ngay khi đóng hoặc chuyển slide.

use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use gpui::RenderImage;
use image::{Frame, RgbaImage};
use smallvec::SmallVec;

/// Thông tin luồng video/audio thu được từ `ffprobe`.
#[derive(Clone, Debug)]
pub struct VideoProbe {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration: f64,
    pub has_audio: bool,
}

impl Default for VideoProbe {
    fn default() -> Self {
        Self {
            width: 640,
            height: 360,
            fps: 30.0,
            duration: 0.0,
            has_audio: true,
        }
    }
}

/// Ảnh chụp trạng thái hiện hành để GPUI `LightboxView` render ở 60/120Hz không khóa lâu.
#[derive(Clone, Default)]
pub struct VideoSnapshot {
    pub frame: Option<Arc<RenderImage>>,
    pub frame_seq: u64,
    pub width: u32,
    pub height: u32,
    pub position: f64,
    pub duration: f64,
    pub playing: bool,
    pub loading: bool,
    pub ended: bool,
    pub muted: bool,
    pub error: Option<String>,
}

struct SharedState {
    frame: Option<Arc<RenderImage>>,
    frame_seq: u64,
    width: u32,
    height: u32,
    position: f64,
    duration: f64,
    loading: bool,
    ended: bool,
    error: Option<String>,
}

impl Default for SharedState {
    fn default() -> Self {
        Self {
            frame: None,
            frame_seq: 0,
            width: 0,
            height: 0,
            position: 0.0,
            duration: 0.0,
            loading: false,
            ended: false,
            error: None,
        }
    }
}

/// Bộ điều khiển phát video trực tiếp (1 phiên phát hoạt động tại một thời điểm).
pub struct VideoPlayer {
    gen: Arc<AtomicU64>,
    playing: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    shared: Arc<Mutex<SharedState>>,
    current_path: Option<PathBuf>,
    current_probe: Option<VideoProbe>,
}

impl Default for VideoPlayer {
    fn default() -> Self {
        Self::new()
    }
}

impl VideoPlayer {
    pub fn new() -> Self {
        Self {
            gen: Arc::new(AtomicU64::new(0)),
            playing: Arc::new(AtomicBool::new(false)),
            muted: Arc::new(AtomicBool::new(false)),
            shared: Arc::new(Mutex::new(SharedState::default())),
            current_path: None,
            current_probe: None,
        }
    }

    pub fn snapshot(&self) -> VideoSnapshot {
        let g = self.shared.lock().ok();
        let playing = self.playing.load(Ordering::Relaxed);
        let muted = self.muted.load(Ordering::Relaxed);
        match g {
            Some(s) => VideoSnapshot {
                frame: s.frame.clone(),
                frame_seq: s.frame_seq,
                width: s.width,
                height: s.height,
                position: s.position,
                duration: s.duration,
                playing,
                loading: s.loading,
                ended: s.ended,
                muted,
                error: s.error.clone(),
            },
            None => VideoSnapshot {
                playing,
                muted,
                ..Default::default()
            },
        }
    }

    pub fn set_loading(&mut self, loading: bool) {
        if let Ok(mut s) = self.shared.lock() {
            s.loading = loading;
            if loading {
                s.error = None;
                s.ended = false;
            }
        }
    }

    pub fn set_error(&mut self, err: String) {
        self.playing.store(false, Ordering::SeqCst);
        if let Ok(mut s) = self.shared.lock() {
            s.loading = false;
            s.error = Some(err);
        }
    }

    /// Dừng hẳn phiên phát hiện tại và huỷ tiến trình giải mã nền.
    pub fn stop(&mut self) {
        self.gen.fetch_add(1, Ordering::SeqCst);
        self.playing.store(false, Ordering::SeqCst);
        self.current_path = None;
        self.current_probe = None;
        if let Ok(mut s) = self.shared.lock() {
            *s = SharedState::default();
        }
    }

    /// Mở file video cục bộ và bắt đầu phát trực tiếp từ mốc `start_sec`.
    pub fn open_file(&mut self, path: PathBuf, start_sec: f64) {
        let probe = probe_video(&path);
        self.current_path = Some(path.clone());
        self.current_probe = Some(probe.clone());
        self.start_pipeline(path, probe, start_sec.max(0.0));
    }

    pub fn toggle_play(&mut self) {
        let snap = self.snapshot();
        if snap.ended {
            if let (Some(path), Some(probe)) =
                (self.current_path.clone(), self.current_probe.clone())
            {
                self.start_pipeline(path, probe, 0.0);
                return;
            }
        }
        let next = !self.playing.load(Ordering::SeqCst);
        self.playing.store(next, Ordering::SeqCst);
    }

    pub fn toggle_mute(&mut self) {
        let next = !self.muted.load(Ordering::SeqCst);
        self.muted.store(next, Ordering::SeqCst);
    }

    pub fn seek(&mut self, target_sec: f64) {
        let (Some(path), Some(probe)) = (self.current_path.clone(), self.current_probe.clone())
        else {
            return;
        };
        let clamped = if probe.duration > 0.0 {
            target_sec.clamp(0.0, (probe.duration - 0.1).max(0.0))
        } else {
            target_sec.max(0.0)
        };
        self.start_pipeline(path, probe, clamped);
    }

    fn start_pipeline(&mut self, path: PathBuf, probe: VideoProbe, start_sec: f64) {
        let my_gen = self.gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.playing.store(true, Ordering::SeqCst);

        // Tính kích thước giải mã chẵn, tối đa rộng 1280px để vừa sắc nét vừa nhẹ CPU/GPU.
        let (dec_w, dec_h) = scaled_even_dims(probe.width, probe.height, 1280);
        let dec_fps = probe.fps.clamp(12.0, 30.0);

        if let Ok(mut s) = self.shared.lock() {
            s.width = dec_w;
            s.height = dec_h;
            s.duration = probe.duration;
            s.position = start_sec;
            s.loading = true;
            s.ended = false;
            s.error = None;
        }

        // 1. Luồng giải mã khung hình BGRA -> GPUI RenderImage
        {
            let gen_ref = Arc::clone(&self.gen);
            let playing_ref = Arc::clone(&self.playing);
            let shared_ref = Arc::clone(&self.shared);
            let path_v = path.clone();

            std::thread::Builder::new()
                .name("zalux-video-dec".to_string())
                .spawn(move || {
                    run_video_decode_loop(
                        path_v,
                        dec_w,
                        dec_h,
                        dec_fps,
                        start_sec,
                        probe.duration,
                        my_gen,
                        gen_ref,
                        playing_ref,
                        shared_ref,
                    );
                })
                .ok();
        }

        // 2. Luồng giải mã & phát âm thanh đồng bộ qua cpal (đa nền tảng Linux/macOS/Windows)
        if probe.has_audio {
            let gen_ref = Arc::clone(&self.gen);
            let playing_ref = Arc::clone(&self.playing);
            let muted_ref = Arc::clone(&self.muted);
            let path_a = path;

            std::thread::Builder::new()
                .name("zalux-video-aud".to_string())
                .spawn(move || {
                    run_audio_decode_loop(
                        path_a,
                        start_sec,
                        my_gen,
                        gen_ref,
                        playing_ref,
                        muted_ref,
                    );
                })
                .ok();
        }
    }
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn resolve_media_bin(name: &str) -> PathBuf {
    #[cfg(target_os = "windows")]
    let file_name = if name.to_ascii_lowercase().ends_with(".exe") {
        name.to_string()
    } else {
        format!("{name}.exe")
    };
    #[cfg(not(target_os = "windows"))]
    let file_name = name.to_string();

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join(&file_name);
            if sibling.is_file() {
                return sibling;
            }
            let in_bin = dir.join("bin").join(&file_name);
            if in_bin.is_file() {
                return in_bin;
            }
        }
    }
    PathBuf::from(name)
}

fn configure_hidden_command(cmd: &mut Command) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let _ = cmd;
}

pub fn scaled_even_dims(src_w: u32, src_h: u32, max_w: u32) -> (u32, u32) {
    let w = src_w.max(16);
    let h = src_h.max(16);
    let (tw, th) = if w > max_w {
        let ratio = max_w as f64 / w as f64;
        (max_w, ((h as f64 * ratio).round() as u32).max(16))
    } else {
        (w, h)
    };
    let ew = (tw & !1).max(16);
    let eh = (th & !1).max(16);
    (ew, eh)
}

/// Dò nhanh thông số video bằng `ffprobe` (không phụ thuộc OS).
pub fn probe_video(path: &Path) -> VideoProbe {
    let mut cmd = Command::new(resolve_media_bin("ffprobe"));
    configure_hidden_command(&mut cmd);
    cmd.args([
        "-v",
        "quiet",
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
    ])
    .arg(path)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());

    let Ok(out) = cmd.output() else {
        return VideoProbe::default();
    };
    if !out.status.success() {
        return VideoProbe::default();
    }
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else {
        return VideoProbe::default();
    };

    let mut probe = VideoProbe::default();
    probe.has_audio = false;

    if let Some(dur) = v
        .pointer("/format/duration")
        .and_then(|x| x.as_str())
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|d| d.is_finite() && *d > 0.0)
    {
        probe.duration = dur;
    }

    if let Some(streams) = v.get("streams").and_then(|x| x.as_array()) {
        for st in streams {
            let codec_type = st.get("codec_type").and_then(|x| x.as_str()).unwrap_or("");
            if codec_type == "video" && probe.width == 640 && probe.height == 360 {
                let mut w = st.get("width").and_then(|x| x.as_u64()).unwrap_or(640) as u32;
                let mut h = st.get("height").and_then(|x| x.as_u64()).unwrap_or(360) as u32;
                // Xử lý rotation metadata từ video quay dọc trên điện thoại (90° / 270°)
                let rot = st
                    .pointer("/tags/rotate")
                    .and_then(|x| x.as_str())
                    .and_then(|s| s.parse::<i32>().ok())
                    .or_else(|| {
                        st.get("side_data_list")
                            .and_then(|x| x.as_array())
                            .and_then(|arr| {
                                arr.iter()
                                    .find_map(|sd| sd.get("rotation").and_then(|r| r.as_i64()))
                            })
                            .map(|r| r as i32)
                    })
                    .unwrap_or(0);
                if rot.abs() % 180 == 90 {
                    std::mem::swap(&mut w, &mut h);
                }
                if w > 0 && h > 0 {
                    probe.width = w;
                    probe.height = h;
                }
                if let Some(fps_str) = st
                    .get("avg_frame_rate")
                    .or_else(|| st.get("r_frame_rate"))
                    .and_then(|x| x.as_str())
                {
                    if let Some((num, den)) = fps_str.split_once('/') {
                        if let (Ok(n), Ok(d)) = (num.parse::<f64>(), den.parse::<f64>()) {
                            if d > 0.0 && n > 0.0 {
                                let f = n / d;
                                if f.is_finite() && (5.0..=120.0).contains(&f) {
                                    probe.fps = f;
                                }
                            }
                        }
                    }
                }
                if probe.duration <= 0.0 {
                    if let Some(sdur) = st
                        .get("duration")
                        .and_then(|x| x.as_str())
                        .and_then(|s| s.parse::<f64>().ok())
                        .filter(|d| d.is_finite() && *d > 0.0)
                    {
                        probe.duration = sdur;
                    }
                }
            } else if codec_type == "audio" {
                probe.has_audio = true;
            }
        }
    }

    probe
}

#[allow(clippy::too_many_arguments)]
fn run_video_decode_loop(
    path: PathBuf,
    width: u32,
    height: u32,
    fps: f64,
    start_sec: f64,
    duration: f64,
    my_gen: u64,
    gen_ref: Arc<AtomicU64>,
    playing_ref: Arc<AtomicBool>,
    shared_ref: Arc<Mutex<SharedState>>,
) {
    let mut cmd = Command::new(resolve_media_bin("ffmpeg"));
    configure_hidden_command(&mut cmd);
    cmd.args(["-v", "error", "-nostdin"]);
    if start_sec > 0.05 {
        cmd.args(["-ss", &format!("{start_sec:.3}")]);
    }
    let vf = format!("scale={width}:{height}:flags=fast_bilinear,fps={fps:.3}");
    cmd.arg("-i")
        .arg(&path)
        .args([
            "-an",
            "-sn",
            "-dn",
            "-vf",
            &vf,
            "-pix_fmt",
            "bgra",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            if gen_ref.load(Ordering::SeqCst) == my_gen {
                playing_ref.store(false, Ordering::SeqCst);
                if let Ok(mut s) = shared_ref.lock() {
                    s.loading = false;
                    s.error = Some(format!(
                        "Không tìm thấy ffmpeg (cài ffmpeg vào PATH hoặc đặt cạnh zalux-r): {e}"
                    ));
                }
            }
            return;
        }
    };

    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return;
    };

    let frame_bytes = (width as usize) * (height as usize) * 4;
    let frame_period = Duration::from_secs_f64(1.0 / fps.max(1.0));
    let mut frame_idx: u64 = 0;
    let mut playback_origin = Instant::now();
    let mut paused_accum = Duration::ZERO;

    loop {
        if gen_ref.load(Ordering::SeqCst) != my_gen {
            break;
        }

        // Chờ mượt khi đang tạm dừng mà không đánh mất nhịp đồng bộ.
        if !playing_ref.load(Ordering::SeqCst) {
            let pause_start = Instant::now();
            while !playing_ref.load(Ordering::SeqCst) && gen_ref.load(Ordering::SeqCst) == my_gen {
                std::thread::sleep(Duration::from_millis(16));
            }
            paused_accum += pause_start.elapsed();
            if gen_ref.load(Ordering::SeqCst) != my_gen {
                break;
            }
        }

        let mut buf = vec![0u8; frame_bytes];
        if stdout.read_exact(&mut buf).is_err() {
            // Hết video (EOF)
            if gen_ref.load(Ordering::SeqCst) == my_gen {
                playing_ref.store(false, Ordering::SeqCst);
                if let Ok(mut s) = shared_ref.lock() {
                    s.loading = false;
                    s.ended = true;
                    if duration > 0.0 {
                        s.position = duration;
                    }
                }
            }
            break;
        }

        if frame_idx == 0 {
            playback_origin = Instant::now();
            paused_accum = Duration::ZERO;
        } else {
            let target = frame_period.mul_f64(frame_idx as f64);
            let elapsed = playback_origin.elapsed().saturating_sub(paused_accum);
            if target > elapsed {
                let mut rem = target - elapsed;
                while rem > Duration::ZERO && gen_ref.load(Ordering::SeqCst) == my_gen {
                    let step = rem.min(Duration::from_millis(12));
                    std::thread::sleep(step);
                    rem = rem.saturating_sub(step);
                }
            }
        }

        if gen_ref.load(Ordering::SeqCst) != my_gen {
            break;
        }

        if let Some(rgba) = RgbaImage::from_raw(width, height, buf) {
            let mut frames = SmallVec::<[Frame; 1]>::new();
            frames.push(Frame::new(rgba));
            let render_img = Arc::new(RenderImage::new(frames));
            let pos = start_sec + (frame_idx as f64 / fps.max(1.0));
            if let Ok(mut s) = shared_ref.lock() {
                s.frame = Some(render_img);
                s.frame_seq = s.frame_seq.wrapping_add(1);
                s.position = if duration > 0.0 {
                    pos.min(duration)
                } else {
                    pos
                };
                s.loading = false;
            }
        }

        frame_idx = frame_idx.saturating_add(1);
    }

    let _ = child.kill();
    let _ = child.wait();
}

fn run_audio_decode_loop(
    path: PathBuf,
    start_sec: f64,
    my_gen: u64,
    gen_ref: Arc<AtomicU64>,
    playing_ref: Arc<AtomicBool>,
    muted_ref: Arc<AtomicBool>,
) {
    let host = cpal::default_host();
    let Some(device) = host.default_output_device() else {
        return;
    };
    let Ok(def_cfg) = device.default_output_config() else {
        return;
    };
    let sample_rate = def_cfg.sample_rate().max(8000);
    let channels = def_cfg.channels().clamp(1, 2);
    let stream_cfg = cpal::StreamConfig {
        channels,
        sample_rate,
        buffer_size: cpal::BufferSize::Default,
    };

    let ring: Arc<Mutex<VecDeque<f32>>> = Arc::new(Mutex::new(VecDeque::with_capacity(
        (sample_rate as usize) * (channels as usize) / 2,
    )));
    let max_ring_samples = ((sample_rate as usize) * (channels as usize) / 4).max(4096);

    let ring_cb = Arc::clone(&ring);
    let play_cb = Arc::clone(&playing_ref);
    let mute_cb = Arc::clone(&muted_ref);
    let gen_cb = Arc::clone(&gen_ref);

    let stream = match device.build_output_stream(
        stream_cfg,
        move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
            let active = gen_cb.load(Ordering::Relaxed) == my_gen
                && play_cb.load(Ordering::Relaxed);
            let muted = mute_cb.load(Ordering::Relaxed);
            if !active {
                data.fill(0.0);
                return;
            }
            if let Ok(mut q) = ring_cb.lock() {
                for slot in data.iter_mut() {
                    let s = q.pop_front().unwrap_or(0.0);
                    *slot = if muted { 0.0 } else { s };
                }
            } else {
                data.fill(0.0);
            }
        },
        |_err| {},
        None,
    ) {
        Ok(s) => s,
        Err(_) => return,
    };

    if stream.play().is_err() {
        return;
    }

    let mut cmd = Command::new(resolve_media_bin("ffmpeg"));
    configure_hidden_command(&mut cmd);
    cmd.args(["-v", "error", "-nostdin"]);
    if start_sec > 0.05 {
        cmd.args(["-ss", &format!("{start_sec:.3}")]);
    }
    cmd.arg("-i")
        .arg(&path)
        .args([
            "-vn",
            "-sn",
            "-dn",
            "-f",
            "f32le",
            "-ac",
            &channels.to_string(),
            "-ar",
            &sample_rate.to_string(),
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let Ok(mut child) = cmd.spawn() else {
        return;
    };
    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return;
    };

    let mut raw = [0u8; 4096];
    loop {
        if gen_ref.load(Ordering::SeqCst) != my_gen {
            break;
        }
        if !playing_ref.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(16));
            continue;
        }
        // Backpressure: giữ bộ đệm nhỏ (~250ms) để đồng bộ chặt với video và dừng tức thì.
        let buffered = ring.lock().map(|q| q.len()).unwrap_or(0);
        if buffered >= max_ring_samples {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        }

        match stdout.read(&mut raw) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let usable = n - (n % 4);
                if usable == 0 {
                    continue;
                }
                if let Ok(mut q) = ring.lock() {
                    for chunk in raw[..usable].chunks_exact(4) {
                        q.push_back(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
                    }
                }
            }
        }
    }

    // Chờ xả nốt phần âm thanh còn lại trong ring buffer nếu chưa bị huỷ.
    while gen_ref.load(Ordering::SeqCst) == my_gen {
        let rem = ring.lock().map(|q| q.len()).unwrap_or(0);
        if rem == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(16));
    }

    let _ = child.kill();
    let _ = child.wait();
    drop(stream);
}

pub fn fmt_video_time(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    let m = total / 60;
    let s = total % 60;
    format!("{m}:{s:02}")
}
