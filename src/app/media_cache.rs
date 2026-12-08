//! Bộ nhớ đệm ảnh GPU bất đồng bộ (`Arc<gpui::RenderImage>`) thay thế hoàn toàn
//! giao thức `zasset://` của WebKitGTK.
//!
//! Thiết kế tách biệt 3 kho LRU độc lập để không bao giờ đuổi lẫn nhau:
//! - `AVATARS` (1024 mục): avatar hội thoại & thành viên
//! - `EMOJIS` (2560 mục): toàn bộ ô emoji Zalo cắt từ `emoji-sprite.webp` theo đúng `parse_pos_pct`
//! - `MEDIA` (512 mục): ảnh chat, thumbnail video, GIF, sticker tĩnh & động (multi-frame)
//!
//! Có khử trùng inflight (waiter fan-out) và backoff lỗi hợp lý, không chặn luồng UI GPUI.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use base64::Engine as _;
use gpui::RenderImage;
use image::{Delay, Frame, RgbaImage};
use smallvec::SmallVec;

use crate::api;

const MAX_AVATAR_ENTRIES: usize = 640;
const MAX_MEDIA_ENTRIES: usize = 160;
const MAX_EMOJI_ENTRIES: usize = 2200;
const MAX_STICKER_ENTRIES: usize = 96;
const FAIL_BACKOFF_SECS: u64 = 10;

/// Dữ liệu khung hình giải mã sẵn cho sticker (tĩnh = 1 khung, động sprite/GIF = N khung)
/// để UI tự điều khiển phát mượt đúng 3 lượt khi rê chuột (không phụ thuộc vòng lặp vô hạn).
pub struct StickerFrames {
    pub frames: Vec<Arc<RenderImage>>,
    pub delay_ms: u32,
}

type ReadyCb = Box<dyn FnOnce(String) + Send + 'static>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pool {
    Avatar,
    Media,
}

struct LruPool {
    cap: usize,
    entries: HashMap<String, (Arc<RenderImage>, u64)>,
}

impl LruPool {
    fn new(cap: usize) -> Self {
        Self {
            cap,
            entries: HashMap::new(),
        }
    }

    fn get(&mut self, key: &str, tick: u64) -> Option<Arc<RenderImage>> {
        if let Some((img, last)) = self.entries.get_mut(key) {
            *last = tick;
            return Some(img.clone());
        }
        None
    }

    fn insert(&mut self, key: String, img: Arc<RenderImage>, tick: u64) {
        self.entries.insert(key, (img, tick));
        if self.entries.len() > self.cap {
            // Đuổi ~10% mục ít dùng nhất để tránh quét O(N) mỗi lần insert.
            let drop_n = (self.cap / 10).max(1);
            let mut ages: Vec<(u64, String)> = self
                .entries
                .iter()
                .map(|(k, (_, t))| (*t, k.clone()))
                .collect();
            ages.sort_unstable_by_key(|(t, _)| *t);
            for (_, old_k) in ages.into_iter().take(drop_n) {
                self.entries.remove(&old_k);
            }
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
    }
}

struct CacheInner {
    avatars: LruPool,
    media: LruPool,
    emojis: LruPool,
    stickers: HashMap<String, (Arc<StickerFrames>, u64)>,
    inflight: HashMap<String, Vec<ReadyCb>>,
    failed: HashMap<String, (std::time::Instant, u8)>,
}

impl CacheInner {
    fn new() -> Self {
        Self {
            avatars: LruPool::new(MAX_AVATAR_ENTRIES),
            media: LruPool::new(MAX_MEDIA_ENTRIES),
            emojis: LruPool::new(MAX_EMOJI_ENTRIES),
            stickers: HashMap::new(),
            inflight: HashMap::new(),
            failed: HashMap::new(),
        }
    }

    fn insert_sticker(&mut self, key: String, val: Arc<StickerFrames>, tick: u64) {
        self.stickers.insert(key, (val, tick));
        if self.stickers.len() > MAX_STICKER_ENTRIES {
            let drop_n = (MAX_STICKER_ENTRIES / 10).max(1);
            let mut ages: Vec<(u64, String)> = self
                .stickers
                .iter()
                .map(|(k, (_, t))| (*t, k.clone()))
                .collect();
            ages.sort_unstable_by_key(|(t, _)| *t);
            for (_, old_k) in ages.into_iter().take(drop_n) {
                self.stickers.remove(&old_k);
            }
        }
    }

    fn pool_mut(&mut self, pool: Pool) -> &mut LruPool {
        match pool {
            Pool::Avatar => &mut self.avatars,
            Pool::Media => &mut self.media,
        }
    }
}

static CACHE: OnceLock<Mutex<CacheInner>> = OnceLock::new();
static LOGO_IMG: OnceLock<Option<Arc<RenderImage>>> = OnceLock::new();
static TICK: AtomicU64 = AtomicU64::new(1);

#[inline]
fn next_tick() -> u64 {
    TICK.fetch_add(1, Ordering::Relaxed)
}

fn cache() -> &'static Mutex<CacheInner> {
    CACHE.get_or_init(|| Mutex::new(CacheInner::new()))
}

pub fn clear_cache() {
    if let Ok(mut g) = cache().lock() {
        g.avatars.clear();
        g.media.clear();
        g.stickers.clear();
        // Giữ lại `g.emojis` vì bộ emoji Zalo dùng chung mọi tài khoản.
        g.inflight.clear();
        g.failed.clear();
    }
}

/// Chuyển RGBA8 thành BGRA8 (định dạng nội bộ của `gpui::RenderImage`).
#[inline]
pub fn rgba_to_bgra_in_place(buf: &mut [u8]) {
    for px in buf.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
}

/// Tạo `Arc<RenderImage>` từ buffer RGBA8 (tự đảo sang BGRA).
pub fn render_image_from_rgba(
    width: u32,
    height: u32,
    mut rgba: Vec<u8>,
) -> Option<Arc<RenderImage>> {
    if width == 0 || height == 0 || rgba.len() < (width as usize * height as usize * 4) {
        return None;
    }
    rgba_to_bgra_in_place(&mut rgba);
    let img = RgbaImage::from_raw(width, height, rgba)?;
    let mut frames = SmallVec::<[Frame; 1]>::new();
    frames.push(Frame::new(img));
    Some(Arc::new(RenderImage::new(frames)))
}

/// Tạo `Arc<RenderImage>` từ khung RGB24 (từ `LiveVideoDecoder` của cuộc gọi 1-1 / nhóm).
pub fn render_image_from_rgb24(width: u32, height: u32, rgb: &[u8]) -> Option<Arc<RenderImage>> {
    let pixels = width as usize * height as usize;
    if pixels == 0 || rgb.len() < pixels * 3 {
        return None;
    }
    let mut bgra = Vec::with_capacity(pixels * 4);
    for px in rgb[..pixels * 3].chunks_exact(3) {
        bgra.push(px[2]);
        bgra.push(px[1]);
        bgra.push(px[0]);
        bgra.push(255);
    }
    let img = RgbaImage::from_raw(width, height, bgra)?;
    let mut frames = SmallVec::<[Frame; 1]>::new();
    frames.push(Frame::new(img));
    Some(Arc::new(RenderImage::new(frames)))
}

/// Ngưỡng an toàn kết cấu GPU (Vulkan maxImageDimension2D tối thiểu 4096) khi giải mã ảnh gốc
/// siêu lớn (ảnh 12K/Panorama); ảnh chụp màn hình HD/2K/4K (≤ 4096px) giữ nguyên 100% pixel gốc.
const MAX_ORIG_GPU_DIM: u32 = 4096;

/// Giải mã PNG/JPEG/WebP/GIF bytes thành `Arc<RenderImage>` (không downscale, giữ nguyên pixel).
pub fn decode_bytes_to_render_image(bytes: &[u8], rotate_deg: u32) -> Option<Arc<RenderImage>> {
    decode_bytes_to_render_image_sized(bytes, 0, rotate_deg)
}

/// Giải mã PNG/JPEG/WebP/GIF bytes thành `Arc<RenderImage>` trong 1 lượt duy nhất (single-pass):
/// - `target_w == 0` (Lightbox): giữ NGUYÊN 100% độ phân giải gốc (chỉ giới hạn `MAX_ORIG_GPU_DIM`
///   4096px để tránh lỗi upload texture GPU).
/// - `target_w > 0`: downscale ngay trong RAM khi ảnh gốc rộng hơn `target_w` (không bao giờ upscale),
///   dùng `Triangle` cho avatar/thumb nhỏ (`≤ 256px`, nhanh gấp ~8× Lanczos3) và `CatmullRom` cho
///   preview chat (`> 256px`, chữ sắc nét và nhanh gấp ~4× Lanczos3).
pub fn decode_bytes_to_render_image_sized(
    bytes: &[u8],
    target_w: u32,
    rotate_deg: u32,
) -> Option<Arc<RenderImage>> {
    if rotate_deg % 360 == 0 && bytes.len() >= 6 && (&bytes[..6] == b"GIF89a" || &bytes[..6] == b"GIF87a") {
        use image::AnimationDecoder as _;
        if let Ok(dec) = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes)) {
            let mut frames = SmallVec::<[Frame; 1]>::new();
            for mut f in dec.into_frames().flatten().take(48) {
                let buf = f.buffer_mut();
                rgba_to_bgra_in_place(buf.as_mut());
                frames.push(f);
            }
            if !frames.is_empty() {
                return Some(Arc::new(RenderImage::new(frames)));
            }
        }
    }
    let dyn_img = image::load_from_memory(bytes).ok()?;
    let dyn_img = match rotate_deg % 360 {
        90 => dyn_img.rotate90(),
        180 => dyn_img.rotate180(),
        270 => dyn_img.rotate270(),
        _ => dyn_img,
    };
    let (iw, ih) = (dyn_img.width(), dyn_img.height());
    let dyn_img = if target_w == 0 {
        if iw > MAX_ORIG_GPU_DIM || ih > MAX_ORIG_GPU_DIM {
            dyn_img.resize(
                MAX_ORIG_GPU_DIM,
                MAX_ORIG_GPU_DIM,
                image::imageops::FilterType::CatmullRom,
            )
        } else {
            dyn_img
        }
    } else if iw > target_w {
        let filter = if target_w <= 256 {
            image::imageops::FilterType::Triangle
        } else {
            image::imageops::FilterType::CatmullRom
        };
        dyn_img.resize(target_w, u32::MAX, filter)
    } else {
        dyn_img
    };
    let rgba = dyn_img.to_rgba8();
    let (w, h) = rgba.dimensions();
    render_image_from_rgba(w, h, rgba.into_raw())
}

/// Viền đệm trong suốt (px) bọc quanh mỗi khung hình sticker để triệt tiêu lỗi tràn
/// texture atlas (bilinear bleed tạo vạch dọc/ngang 1px) trên shader `gpui-pre-wgpu`.
const STICKER_ATLAS_PAD: u32 = 2;

fn pad_bgra_transparent(src: &RgbaImage, pad: u32) -> RgbaImage {
    if pad == 0 {
        return src.clone();
    }
    let (w, h) = src.dimensions();
    let nw = w + pad * 2;
    let nh = h + pad * 2;
    let mut out = vec![0u8; (nw as usize) * (nh as usize) * 4];
    let src_raw = src.as_raw();
    let row_bytes = (w as usize) * 4;
    let dst_stride = (nw as usize) * 4;
    let x_off = (pad as usize) * 4;
    for y in 0..(h as usize) {
        let s0 = y * row_bytes;
        let d0 = (y + pad as usize) * dst_stride + x_off;
        out[d0..d0 + row_bytes].copy_from_slice(&src_raw[s0..s0 + row_bytes]);
    }
    RgbaImage::from_raw(nw, nh, out).unwrap_or_else(|| src.clone())
}

/// Cắt sprite sheet sticker ngang thành nhiều `Frame` để GPUI tự chạy animation.
pub fn decode_sprite_sticker(
    bytes: &[u8],
    total_frames: usize,
    duration_ms: u32,
) -> Option<Arc<RenderImage>> {
    if total_frames <= 1 {
        return decode_bytes_to_render_image(bytes, 0);
    }
    let dyn_img = image::load_from_memory(bytes).ok()?;
    let rgba = dyn_img.to_rgba8();
    let (full_w, full_h) = rgba.dimensions();
    let frame_w = full_w / (total_frames as u32).max(1);
    if frame_w == 0 || full_h == 0 {
        return decode_bytes_to_render_image(bytes, 0);
    }
    let per_frame_ms = (duration_ms / total_frames as u32).clamp(40, 250);
    let delay = Delay::from_numer_denom_ms(per_frame_ms, 1);
    let mut frames = SmallVec::<[Frame; 1]>::with_capacity(total_frames);
    for idx in 0..total_frames {
        let x0 = idx as u32 * frame_w;
        let sub = image::imageops::crop_imm(&rgba, x0, 0, frame_w, full_h).to_image();
        let mut raw = sub.into_raw();
        rgba_to_bgra_in_place(&mut raw);
        if let Some(bgra_img) = RgbaImage::from_raw(frame_w, full_h, raw) {
            let padded = pad_bgra_transparent(&bgra_img, STICKER_ATLAS_PAD);
            frames.push(Frame::from_parts(padded, 0, 0, delay));
        }
    }
    if frames.is_empty() {
        None
    } else {
        Some(Arc::new(RenderImage::new(frames)))
    }
}

/// Logo Zalux nhúng sẵn dạng `Arc<RenderImage>`.
pub fn zalux_logo() -> Option<Arc<RenderImage>> {
    LOGO_IMG
        .get_or_init(|| decode_bytes_to_render_image(include_bytes!("../../assets/zalux.png"), 0))
        .clone()
}

fn pool_for_width(width: u32) -> Pool {
    if width > 0 && width <= 256 {
        Pool::Avatar
    } else {
        Pool::Media
    }
}

/// Tra nhanh ảnh đã có sẵn trong RAM cache theo key `(src, width, rotate_deg)`.
pub fn get_cached(src: &str, width: u32, rotate_deg: u32) -> Option<Arc<RenderImage>> {
    if src.is_empty() {
        return None;
    }
    let key = make_key(src, width, rotate_deg);
    let pool = pool_for_width(width);
    let t = next_tick();
    if let Ok(mut g) = cache().lock() {
        if let Some(img) = g.pool_mut(pool).get(&key, t) {
            return Some(img);
        }
    }
    // Với `data:image/...` (như QR login) giải mã đồng bộ 1 lần rồi cache ngay.
    if let Some(rest) = src.strip_prefix("data:image/") {
        if let Some((_, b64)) = rest.split_once(";base64,") {
            if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64.trim()) {
                if let Some(img) = decode_bytes_to_render_image(&bytes, rotate_deg) {
                    if let Ok(mut g) = cache().lock() {
                        g.pool_mut(pool).insert(key, img.clone(), t);
                    }
                    return Some(img);
                }
            }
        }
    }
    None
}

/// Đảm bảo ảnh được tải bất đồng bộ trên Tokio pool; trả `Some` nếu đã nằm trong RAM,
/// hoặc đăng ký `on_ready` (gọi khi xong; nếu key đang inflight vẫn không tải trùng).
pub fn request_image(
    src: String,
    width: u32,
    rotate_deg: u32,
    on_ready: impl FnOnce(String) + Send + 'static,
) -> Option<Arc<RenderImage>> {
    if src.is_empty() {
        return None;
    }
    if let Some(hit) = get_cached(&src, width, rotate_deg) {
        return Some(hit);
    }
    let key = make_key(&src, width, rotate_deg);
    let pool = pool_for_width(width);
    let t = next_tick();
    {
        let mut g = cache().lock().ok()?;
        if let Some(hit) = g.pool_mut(pool).get(&key, t) {
            return Some(hit);
        }
        if let Some((ts, _)) = g.failed.get(&key) {
            if ts.elapsed().as_secs() < FAIL_BACKOFF_SECS {
                return None;
            }
        }
        if let Some(waiters) = g.inflight.get_mut(&key) {
            // Đang tải sẵn: chỉ giữ tối đa 2 waiter tránh tích tụ theo frame.
            if waiters.len() < 2 {
                waiters.push(Box::new(on_ready));
            }
            return None;
        }
        g.inflight.insert(key.clone(), vec![Box::new(on_ready)]);
    }

    let src_bg = src.clone();
    let key_bg = key.clone();
    super::spawn_bg(async move {
        let bytes = fetch_raw_bytes(&src_bg, width).await;
        let decoded = match bytes {
            Some(b) => tokio::task::spawn_blocking(move || {
                decode_bytes_to_render_image_sized(&b, width, rotate_deg)
            })
            .await
            .ok()
            .flatten(),
            None => None,
        };
        let waiters = if let Ok(mut g) = cache().lock() {
            let ws = g.inflight.remove(&key_bg).unwrap_or_default();
            if let Some(img) = decoded {
                g.failed.remove(&key_bg);
                g.pool_mut(pool).insert(key_bg.clone(), img, next_tick());
            } else {
                let retries = g.failed.get(&key_bg).map(|(_, n)| *n).unwrap_or(0);
                g.failed
                    .insert(key_bg.clone(), (std::time::Instant::now(), retries.saturating_add(1)));
            }
            ws
        } else {
            Vec::new()
        };
        for cb in waiters {
            cb(key_bg.clone());
        }
    });
    None
}

/// Tra nhanh ô emoji đã có trong RAM cache (không chạm đĩa / không giải mã trên luồng UI).
pub fn get_cached_emoji_cell(pos: &str) -> Option<Arc<RenderImage>> {
    if pos.trim().is_empty() {
        return None;
    }
    let key = format!("emoji:{pos}");
    let t = next_tick();
    cache().lock().ok()?.emojis.get(&key, t)
}

/// Yêu cầu giải mã ô emoji Zalo bất đồng bộ (không chặn luồng UI GPUI khi mở picker 1000+ emoji).
pub fn request_emoji_cell(
    pos: String,
    on_ready: impl FnOnce(String) + Send + 'static,
) -> Option<Arc<RenderImage>> {
    if pos.trim().is_empty() {
        return None;
    }
    if let Some(hit) = get_cached_emoji_cell(&pos) {
        return Some(hit);
    }
    let key = format!("emoji:{pos}");
    {
        let mut g = cache().lock().ok()?;
        if let Some(hit) = g.emojis.get(&key, next_tick()) {
            return Some(hit);
        }
        if let Some((ts, _)) = g.failed.get(&key) {
            if ts.elapsed().as_secs() < FAIL_BACKOFF_SECS {
                return None;
            }
        }
        if let Some(waiters) = g.inflight.get_mut(&key) {
            if waiters.len() < 2 {
                waiters.push(Box::new(on_ready));
            }
            return None;
        }
        g.inflight.insert(key.clone(), vec![Box::new(on_ready)]);
    }
    let key_bg = key.clone();
    super::spawn_bg(async move {
        let decoded = tokio::task::spawn_blocking(move || {
            let png = api::emoji_cell_png_for_pos(&pos)?;
            decode_bytes_to_render_image(&png, 48)
        })
        .await
        .ok()
        .flatten();
        let waiters = if let Ok(mut g) = cache().lock() {
            let ws = g.inflight.remove(&key_bg).unwrap_or_default();
            if let Some(img) = decoded {
                g.failed.remove(&key_bg);
                g.emojis.insert(key_bg.clone(), img, next_tick());
            } else {
                let retries = g.failed.get(&key_bg).map(|(_, n)| *n).unwrap_or(0);
                g.failed
                    .insert(key_bg.clone(), (std::time::Instant::now(), retries.saturating_add(1)));
            }
            ws
        } else {
            Vec::new()
        };
        for cb in waiters {
            cb(key_bg.clone());
        }
    });
    None
}

/// Lấy ảnh ô emoji Zalo theo chuỗi `pos` dạng CSS phần trăm (vd `"12.00% 45.00%"`),
/// dùng đúng `api::emoji_cell_png_for_pos` (khớp 1:1 `EMOJI_SPRITE_META` của bản gốc).
pub fn emoji_cell_image(pos: &str) -> Option<Arc<RenderImage>> {
    if pos.trim().is_empty() {
        return None;
    }
    let key = format!("emoji:{pos}");
    let t = next_tick();
    if let Ok(mut g) = cache().lock() {
        if let Some(img) = g.emojis.get(&key, t) {
            return Some(img);
        }
    }
    let png = api::emoji_cell_png_for_pos(pos)?;
    let img = decode_bytes_to_render_image(&png, 48)?;
    if let Ok(mut g) = cache().lock() {
        g.emojis.insert(key, img.clone(), t);
    }
    Some(img)
}

/// Giải mã sprite sheet ngang hoặc ảnh GIF/WebP/PNG thành danh sách từng khung hình độc lập `StickerFrames`.
fn decode_sticker_frames_from_sprite(bytes: &[u8], total_frames: usize) -> Option<Arc<StickerFrames>> {
    let dyn_img = image::load_from_memory(bytes).ok()?;
    let rgba = dyn_img.to_rgba8();
    let (full_w, full_h) = rgba.dimensions();
    let count = total_frames.max(1);
    let frame_w = full_w / (count as u32).max(1);
    if frame_w == 0 || full_h == 0 {
        return None;
    }
    let mut frames = Vec::with_capacity(count);
    for idx in 0..count {
        let x0 = idx as u32 * frame_w;
        let sub = image::imageops::crop_imm(&rgba, x0, 0, frame_w, full_h).to_image();
        let mut raw = sub.into_raw();
        rgba_to_bgra_in_place(&mut raw);
        if let Some(bgra_img) = RgbaImage::from_raw(frame_w, full_h, raw) {
            let padded = pad_bgra_transparent(&bgra_img, STICKER_ATLAS_PAD);
            let mut sv = SmallVec::<[Frame; 1]>::new();
            sv.push(Frame::new(padded));
            frames.push(Arc::new(RenderImage::new(sv)));
        }
    }
    if frames.is_empty() {
        return None;
    }
    let delay_ms = (1000 / (count as u32).clamp(6, 15)).clamp(65, 120);
    Some(Arc::new(StickerFrames { frames, delay_ms }))
}

fn decode_sticker_frames_from_bytes(bytes: &[u8]) -> Option<Arc<StickerFrames>> {
    if bytes.len() >= 6 && (&bytes[..6] == b"GIF89a" || &bytes[..6] == b"GIF87a") {
        use image::AnimationDecoder as _;
        if let Ok(dec) = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes)) {
            let mut frames = Vec::new();
            let mut delay_ms = 85u32;
            for mut f in dec.into_frames().flatten().take(48) {
                let (num, den) = f.delay().numer_denom_ms();
                if num > 0 && den > 0 {
                    delay_ms = (num / den).clamp(45, 220);
                }
                let buf = f.buffer_mut();
                rgba_to_bgra_in_place(buf.as_mut());
                let padded = pad_bgra_transparent(buf, STICKER_ATLAS_PAD);
                let mut sv = SmallVec::<[Frame; 1]>::new();
                sv.push(Frame::new(padded));
                frames.push(Arc::new(RenderImage::new(sv)));
            }
            if !frames.is_empty() {
                return Some(Arc::new(StickerFrames { frames, delay_ms }));
            }
        }
    }
    let dyn_img = image::load_from_memory(bytes).ok()?;
    let rgba = dyn_img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut raw = rgba.into_raw();
    rgba_to_bgra_in_place(&mut raw);
    let bgra_img = RgbaImage::from_raw(w, h, raw)?;
    let padded = pad_bgra_transparent(&bgra_img, STICKER_ATLAS_PAD);
    let mut sv = SmallVec::<[Frame; 1]>::new();
    sv.push(Frame::new(padded));
    let single = Arc::new(RenderImage::new(sv));
    Some(Arc::new(StickerFrames {
        frames: vec![single],
        delay_ms: 90,
    }))
}

/// Tra nhanh bộ khung hình sticker đã có sẵn trong RAM.
pub fn get_cached_sticker_frames(sticker_id: i64, size: u32) -> Option<Arc<StickerFrames>> {
    if sticker_id <= 0 {
        return None;
    }
    let key = format!("sticker-frames:{sticker_id}:{size}");
    let t = next_tick();
    let mut g = cache().lock().ok()?;
    if let Some((sf, last)) = g.stickers.get_mut(&key) {
        *last = t;
        return Some(sf.clone());
    }
    None
}

/// Yêu cầu tải sticker dạng từng khung hình (`StickerFrames`) bất đồng bộ:
/// - Ưu tiên sprite sheet động trực tiếp (`api::sticker_sprite_raw_bytes`, không qua base64)
/// - Fallback sticker WebP/PNG/GIF cỡ chuẩn `130`
/// - Tự động thử lại tối đa 2 lần sau 2.2s nếu lỗi mạng thoáng qua (không bao giờ kẹt chờ hover!).
pub fn request_sticker_frames(
    sticker_id: i64,
    size: u32,
    on_ready: impl FnOnce(String) + Send + 'static,
) -> Option<Arc<StickerFrames>> {
    if sticker_id <= 0 {
        return None;
    }
    let key = format!("sticker-frames:{sticker_id}:{size}");
    let t = next_tick();
    {
        let mut g = cache().lock().ok()?;
        if let Some((hit, last)) = g.stickers.get_mut(&key) {
            *last = t;
            return Some(hit.clone());
        }
        if let Some((ts, retries)) = g.failed.get(&key) {
            let wait_secs = if *retries >= 2 { FAIL_BACKOFF_SECS } else { 2 };
            if ts.elapsed().as_secs() < wait_secs {
                return None;
            }
        }
        if let Some(waiters) = g.inflight.get_mut(&key) {
            if waiters.len() < 4 {
                waiters.push(Box::new(on_ready));
            }
            return None;
        }
        g.inflight.insert(key.clone(), vec![Box::new(on_ready)]);
    }
    let key_bg = key.clone();
    super::spawn_bg(async move {
        let mut decoded: Option<Arc<StickerFrames>> = None;
        if let Some((bytes, frames)) = api::sticker_sprite_raw_bytes(sticker_id).await {
            if frames > 1 {
                decoded = tokio::task::spawn_blocking(move || {
                    decode_sticker_frames_from_sprite(&bytes, frames as usize)
                })
                .await
                .ok()
                .flatten();
            }
        }
        if decoded.is_none() {
            let cdn_size = if matches!(size, 100 | 130 | 240) { size } else { 130 };
            let url = api::sticker_url(sticker_id, cdn_size);
            if let Some(bytes) = fetch_raw_bytes(&url, cdn_size).await {
                decoded = tokio::task::spawn_blocking(move || decode_sticker_frames_from_bytes(&bytes))
                    .await
                    .ok()
                    .flatten();
            }
        }
        let (waiters, retry_needed) = if let Ok(mut g) = cache().lock() {
            let ws = g.inflight.remove(&key_bg).unwrap_or_default();
            if let Some(sf) = decoded {
                g.failed.remove(&key_bg);
                g.insert_sticker(key_bg.clone(), sf, next_tick());
                (ws, false)
            } else {
                let retries = g.failed.get(&key_bg).map(|(_, n)| *n).unwrap_or(0);
                let next_r = retries.saturating_add(1);
                g.failed
                    .insert(key_bg.clone(), (std::time::Instant::now(), next_r));
                (ws, next_r <= 2)
            }
        } else {
            (Vec::new(), false)
        };
        if retry_needed {
            // Đợi 2.2s rồi đánh thức UI tự retry tải lại sticker mà không cần người dùng rê chuột!
            tokio::time::sleep(std::time::Duration::from_millis(2200)).await;
        }
        for cb in waiters {
            cb(key_bg.clone());
        }
    });
    None
}

/// Yêu cầu tải sticker (tự nhận diện sticker động qua `api::sticker_sprite_meta`).
pub fn request_sticker(
    sticker_id: i64,
    size: u32,
    on_ready: impl FnOnce(String) + Send + 'static,
) -> Option<Arc<RenderImage>> {
    if sticker_id <= 0 {
        return None;
    }
    let key = format!("sticker:{sticker_id}:{size}");
    let t = next_tick();
    {
        let mut g = cache().lock().ok()?;
        if let Some(hit) = g.media.get(&key, t) {
            return Some(hit);
        }
        if let Some((ts, _)) = g.failed.get(&key) {
            if ts.elapsed().as_secs() < FAIL_BACKOFF_SECS {
                return None;
            }
        }
        if let Some(waiters) = g.inflight.get_mut(&key) {
            if waiters.len() < 2 {
                waiters.push(Box::new(on_ready));
            }
            return None;
        }
        g.inflight.insert(key.clone(), vec![Box::new(on_ready)]);
    }
    let key_bg = key.clone();
    super::spawn_bg(async move {
        let mut decoded: Option<Arc<RenderImage>> = None;
        if let Some(meta) = api::sticker_sprite_meta(sticker_id).await {
            if meta.frames > 1 && !meta.uri.is_empty() {
                if let Some(bytes) = fetch_raw_bytes(&meta.uri, 0).await {
                    let frames = meta.frames as usize;
                    let duration_ms = (meta.frames * 90).clamp(400, 2400);
                    decoded = tokio::task::spawn_blocking(move || {
                        decode_sprite_sticker(&bytes, frames, duration_ms)
                    })
                    .await
                    .ok()
                    .flatten();
                }
            }
        }
        if decoded.is_none() {
            // Luôn chuẩn hoá về size 130 (cỡ gốc CDN Zalo) để tránh HTTP 200 5-byte rỗng với sticker GIF (vd. eid=5).
            let cdn_size = if matches!(size, 100 | 130 | 240) { size } else { 130 };
            let url = api::sticker_url(sticker_id, cdn_size);
            if let Some(bytes) = fetch_raw_bytes(&url, cdn_size).await {
                decoded =
                    tokio::task::spawn_blocking(move || decode_bytes_to_render_image(&bytes, 0))
                        .await
                        .ok()
                        .flatten();
            }
        }
        let waiters = if let Ok(mut g) = cache().lock() {
            let ws = g.inflight.remove(&key_bg).unwrap_or_default();
            if let Some(img) = decoded {
                g.failed.remove(&key_bg);
                g.media.insert(key_bg.clone(), img, next_tick());
            } else {
                let retries = g.failed.get(&key_bg).map(|(_, n)| *n).unwrap_or(0);
                g.failed
                    .insert(key_bg.clone(), (std::time::Instant::now(), retries.saturating_add(1)));
            }
            ws
        } else {
            Vec::new()
        };
        for cb in waiters {
            cb(key_bg.clone());
        }
    });
    None
}

async fn fetch_raw_bytes(src: &str, width: u32) -> Option<Vec<u8>> {
    if let Some(rest) = src.strip_prefix("data:image/") {
        if let Some((_, b64)) = rest.split_once(";base64,") {
            return base64::engine::general_purpose::STANDARD
                .decode(b64.trim())
                .ok();
        }
    }
    if src.starts_with("http://")
        || src.starts_with("https://")
        || src.starts_with("zasset://")
        || src.starts_with("/zasset/")
    {
        return api::photo_thumb_bytes(src, width).await;
    }
    let path = src.strip_prefix("file://").unwrap_or(src);
    tokio::fs::read(path).await.ok()
}

fn make_key(src: &str, width: u32, rotate_deg: u32) -> String {
    // Dùng `api::img_cache_key` để bỏ tham số chữ ký tạm (`?t=`, `?key=`, `?sig=`),
    // đồng thời giữ nguyên `width == 0` -> `#orig` tách biệt hoàn toàn với preview `#m`/`#s`.
    let norm = if src.starts_with("http://") || src.starts_with("https://") {
        api::img_cache_key(src, width)
    } else {
        let bucket = api::img_bucket(width);
        format!("{bucket}:{src}")
    };
    format!("{}:{norm}", rotate_deg % 360)
}
