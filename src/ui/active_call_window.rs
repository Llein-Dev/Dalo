//! Cửa sổ OS độc lập (native 120Hz) cho cuộc gọi 1:1 và cuộc gọi nhóm —
//! thiết kế theo kiến trúc `Zalo Linux/plugins/zcall/`:
//! - **Linux (KDE Wayland / GNOME / X11)**: cửa sổ **GTK3 native** (`gtk::Window` +
//!   `gtk::DrawingArea` Cairo) vẽ thẳng buffer RGB từ `LiveVideoDecoder` (0ms độ trễ,
//!   không nén/giải JPEG, không mở WebKitGTK thứ 2 gây lỗi Wayland, kéo thả / resize 4 cạnh /
//!   phóng to / toàn màn hình / thu gọn nổi luôn trên cùng native 120Hz theo theme hệ thống).
//! - **Windows / macOS**: cửa sổ Dioxus độc lập với pipeline `zasset://` binary JPEG + `<canvas>`.
//!
//! Cả hai nền tảng đều dùng chung:
//! - Toán học `contain` chính xác tuyệt đối: video điện thoại dọc `9:16` không bị cắt,
//!   phóng to/resize không bao giờ stretch.
//! - Thuật toán xếp ô cuộc gọi nhóm kiểu Zoom (`fit_aspects_layout`, `gallery_layout`,
//!   `speaker_layout`), ẩn thành viên đã rời/không trả lời khỏi lưới, và chọn Micro/Loa/Camera.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use serde_json::json;

use crate::{CallUi, GroupMemberUi, GroupUi};

/// Nhãn 7 nút trên thanh điều khiển dock cuộc gọi, theo đúng thứ tự
/// `[mic, spk, cam, scr, dev, mem, end]`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn dock_label_texts(lang: crate::i18n::Lang) -> [&'static str; 7] {
    [
        crate::i18n::t(lang, "Micro", "Mic"),
        crate::i18n::t(lang, "Loa", "Speaker"),
        crate::i18n::t(lang, "Camera", "Camera"),
        crate::i18n::t(lang, "Màn hình", "Screen"),
        crate::i18n::t(lang, "Thiết bị", "Devices"),
        crate::i18n::t(lang, "Thành viên", "Members"),
        crate::i18n::t(lang, "Kết thúc", "End"),
    ]
}

#[derive(Clone, PartialEq, Default)]
pub enum ActiveCallSnapshot {
    #[default]
    None,
    OneToOne(CallUi),
    Group(GroupUi),
}

impl ActiveCallSnapshot {
    pub fn is_active(&self) -> bool {
        match self {
            Self::None => false,
            Self::OneToOne(c) => c.state != "incoming" && c.state != "incoming-ended",
            Self::Group(g) => g.state != "incoming" && g.state != "incoming-ended",
        }
    }

    pub fn is_ended(&self) -> bool {
        match self {
            Self::None => true,
            Self::OneToOne(c) => c.state == "ended" || c.state == "incoming-ended",
            Self::Group(g) => g.state == "ended" || g.state == "incoming-ended",
        }
    }

    pub fn window_title(&self) -> String {
        match self {
            Self::None => "Zalux Call".to_string(),
            Self::OneToOne(c) => {
                if c.name.trim().is_empty() {
                    "Zalux Call".to_string()
                } else {
                    format!("Zalux Call — {}", c.name.trim())
                }
            }
            Self::Group(g) => {
                if g.name.trim().is_empty() {
                    format!(
                        "Zalux Call — {}",
                        crate::i18n::tr("Cuộc gọi nhóm", "Group call")
                    )
                } else {
                    format!("Zalux Call — {}", g.name.trim())
                }
            }
        }
    }
}

/// Tính kích thước cửa sổ 1:1 theo tỉ lệ video đối phương (giống `bridge.js::fitSizeForVideo`).
pub fn fit_size_for_video(vw: u32, vh: u32, max_w: f64, max_h: f64) -> (f64, f64) {
    let max_w = max_w.max(480.0);
    let max_h = max_h.max(480.0);
    if vw == 0 || vh == 0 {
        return (460.0_f64.min(max_w), 560.0_f64.min(max_h));
    }
    let aspect = (vw as f64) / (vh as f64);
    if aspect >= 1.15 {
        return (860.0_f64.min(max_w), 560.0_f64.min(max_h));
    }
    const CHROME_H: f64 = 128.0;
    let height = 760.0_f64.min(max_h).max(520.0);
    let ideal_w = ((height - CHROME_H).max(280.0) * aspect).round();
    let width = ideal_w.clamp(420.0, 860.0_f64.min(max_w));
    (width, height)
}

/// Tính kích thước cửa sổ gọi nhóm theo số thành viên (giống `group-layout.js::windowSizeForCount`).
pub fn window_size_for_count(n: usize, max_w: f64, max_h: f64) -> (f64, f64) {
    let (w, h): (f64, f64) = if n <= 2 {
        (960.0, 560.0)
    } else if n <= 4 {
        (940.0, 600.0)
    } else if n <= 6 {
        (980.0, 640.0)
    } else if n <= 9 {
        (1100.0, 700.0)
    } else {
        (1200.0, 760.0)
    };
    (w.min(max_w).max(640.0), h.min(max_h).max(480.0))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TileRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Thuật toán xếp lưới tối ưu diện tích kiểu `Zalo Linux/plugins/zcall/ui/group-layout.js::gallery`.
pub fn gallery_layout(n: usize, w: f64, h: f64, gap: f64, aspect: f64) -> Vec<TileRect> {
    if n == 0 || w <= 0.0 || h <= 0.0 {
        return Vec::new();
    }
    let mut best: Option<(usize, usize, f64, f64, f64, usize)> = None;
    for c in 1..=n {
        let r = n.div_ceil(c);
        let cell_w = (w - (c as f64 - 1.0) * gap) / c as f64;
        let cell_h = (h - (r as f64 - 1.0) * gap) / r as f64;
        if cell_w <= 0.0 || cell_h <= 0.0 {
            continue;
        }
        let tw = cell_w.min(cell_h * aspect);
        let th = tw / aspect;
        let area = tw * th;
        let waste = r * c - n;
        let better = match best {
            None => true,
            Some((_, _, _, _, ba, bw)) => {
                area > ba + 0.5 || ((area - ba).abs() <= 0.5 && waste < bw)
            }
        };
        if better {
            best = Some((c, r, tw, th, area, waste));
        }
    }
    let Some((cols, rows, tw, th, _, _)) = best else {
        return Vec::new();
    };
    let tw = tw.floor().max(1.0);
    let th = th.floor().max(1.0);
    let total_h = rows as f64 * th + (rows as f64 - 1.0) * gap;
    let y0 = ((h - total_h) / 2.0).floor().max(0.0);
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let row = i / cols;
        let col = i % cols;
        let in_row = if row == rows - 1 {
            n - cols * (rows - 1)
        } else {
            cols
        };
        let row_w = in_row as f64 * tw + (in_row as f64 - 1.0) * gap;
        let x0 = ((w - row_w) / 2.0).floor().max(0.0);
        out.push(TileRect {
            x: x0 + col as f64 * (tw + gap),
            y: y0 + row as f64 * (th + gap),
            w: tw,
            h: th,
        });
    }
    out
}

/// Xếp ô giữ đúng tỉ lệ riêng của từng người (1–2 người) như `group-layout.js::fitAspects`.
pub fn fit_aspects_layout(aspects: &[f64], w: f64, h: f64, gap: f64) -> Vec<TileRect> {
    if aspects.is_empty() || w <= 0.0 || h <= 0.0 {
        return Vec::new();
    }
    let norm = |a: f64| if a > 0.05 { a } else { 16.0 / 9.0 };
    if aspects.len() == 1 {
        let a = norm(aspects[0]);
        let mut tw = w.min(h * a);
        let mut th = tw / a;
        if th > h {
            th = h;
            tw = th * a;
        }
        return vec![TileRect {
            x: ((w - tw) / 2.0).floor().max(0.0),
            y: ((h - th) / 2.0).floor().max(0.0),
            w: tw.floor().max(1.0),
            h: th.floor().max(1.0),
        }];
    }
    if aspects.len() == 2 {
        let a0 = norm(aspects[0]);
        let a1 = norm(aspects[1]);
        if h * (a0 + a1) + gap <= w {
            let w0 = (h * a0).floor();
            let w1 = (h * a1).floor();
            let x0 = ((w - (w0 + w1 + gap)) / 2.0).floor().max(0.0);
            return vec![
                TileRect { x: x0, y: 0.0, w: w0, h },
                TileRect { x: x0 + w0 + gap, y: 0.0, w: w1, h },
            ];
        }
        if w / a0 + w / a1 + gap <= h {
            let h0 = (w / a0).floor();
            let h1 = (w / a1).floor();
            let y0 = ((h - (h0 + h1 + gap)) / 2.0).floor().max(0.0);
            return vec![
                TileRect { x: 0.0, y: y0, w, h: h0 },
                TileRect { x: 0.0, y: y0 + h0 + gap, w, h: h1 },
            ];
        }
        let hh = ((w - gap) / (a0 + a1)).floor().max(1.0);
        let w0 = (hh * a0).floor().max(1.0);
        let w1 = (hh * a1).floor().max(1.0);
        let xx = ((w - (w0 + w1 + gap)) / 2.0).floor().max(0.0);
        let yy = ((h - hh) / 2.0).floor().max(0.0);
        return vec![
            TileRect { x: xx, y: yy, w: w0, h: hh },
            TileRect { x: xx + w0 + gap, y: yy, w: w1, h: hh },
        ];
    }
    let avg = aspects.iter().map(|&a| norm(a)).sum::<f64>() / aspects.len() as f64;
    gallery_layout(aspects.len(), w, h, gap, avg)
}

/// Speaker View: ô chính + dải thumbnail (phải khi cửa sổ ngang, dưới khi cửa sổ dọc).
pub fn speaker_layout(others: usize, w: f64, h: f64, gap: f64, aspect: f64) -> (TileRect, Vec<TileRect>) {
    let full = TileRect { x: 0.0, y: 0.0, w, h };
    if others == 0 || w <= 0.0 || h <= 0.0 {
        return (full, Vec::new());
    }
    let wide = w >= h * 1.15;
    let mut strip = Vec::new();
    if wide {
        let strip_w = (w * 0.22).clamp(144.0, 216.0).floor();
        let tile_h = (strip_w / aspect).floor().max(48.0);
        let fit = (((h + gap) / (tile_h + gap)).floor() as usize).max(1);
        let vis = others.min(fit);
        let total_h = vis as f64 * tile_h + (vis as f64 - 1.0) * gap;
        let y0 = ((h - total_h) / 2.0).floor().max(0.0);
        for i in 0..vis {
            strip.push(TileRect {
                x: w - strip_w,
                y: y0 + i as f64 * (tile_h + gap),
                w: strip_w,
                h: tile_h,
            });
        }
        let main = TileRect {
            x: 0.0,
            y: 0.0,
            w: (w - strip_w - gap).max(80.0),
            h,
        };
        (main, strip)
    } else {
        let strip_h = (h * 0.22).clamp(82.0, 126.0).floor();
        let tile_w = (strip_h * aspect).floor().max(64.0);
        let fit = (((w + gap) / (tile_w + gap)).floor() as usize).max(1);
        let vis = others.min(fit);
        let total_w = vis as f64 * tile_w + (vis as f64 - 1.0) * gap;
        let x0 = ((w - total_w) / 2.0).floor().max(0.0);
        for j in 0..vis {
            strip.push(TileRect {
                x: x0 + j as f64 * (tile_w + gap),
                y: h - strip_h,
                w: tile_w,
                h: strip_h,
            });
        }
        let main = TileRect {
            x: 0.0,
            y: 0.0,
            w,
            h: (h - strip_h - gap).max(80.0),
        };
        (main, strip)
    }
}

fn dispatch_action(payload: serde_json::Value) {
    let _ = crate::api::events_tx().send(("system-event".to_string(), payload));
}

fn fmt_elapsed(started_ms: i64, now: i64) -> String {
    if started_ms <= 0 {
        return String::new();
    }
    let elapsed = ((now - started_ms).max(0) / 1000) as u64;
    let h = elapsed / 3600;
    let m = (elapsed % 3600) / 60;
    let s = elapsed % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

fn initials_of(name: &str) -> String {
    let parts: Vec<&str> = name.split_whitespace().filter(|s| !s.is_empty()).collect();
    if let Some(last) = parts.last() {
        if let Some(ch) = last.chars().next() {
            return ch.to_uppercase().to_string();
        }
    }
    "Z".to_string()
}

// ===========================================================================
// LINUX: Cửa sổ GTK3 native + Cairo RGB 0ms (120Hz, 0 WebKitGTK overhead)
// ===========================================================================

/// Wrapper mod-level (máy không-Linux là no-op) cho cache bạn bè popover mời.
#[cfg(target_os = "linux")]
pub fn set_invite_friends_linux(list: Vec<(String, String, String)>) {
    linux_native::set_invite_friends(list);
}

#[cfg(not(target_os = "linux"))]
pub fn set_invite_friends_linux(_list: Vec<(String, String, String)>) {}

#[cfg(target_os = "linux")]
mod linux_native {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::Rc;
    use std::sync::Once;
    use std::time::Instant;

    use gtk::gdk_pixbuf::prelude::PixbufLoaderExt;
    use gtk::prelude::*;

    use crate::i18n::{self, tr};

    static FRAME_DIRTY: AtomicBool = AtomicBool::new(false);
    static MIC_LEVEL_BITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    static CSS_INSTALLED: Once = Once::new();

    /// Cache bạn bè cho popover mời (cập nhật từ main khi load contacts).
    pub fn set_invite_friends(list: Vec<(String, String, String)>) {
        *invite_friends().lock().unwrap() = list;
    }

    fn invite_friends() -> &'static std::sync::Mutex<Vec<(String, String, String)>> {
        static INV: std::sync::OnceLock<std::sync::Mutex<Vec<(String, String, String)>>> =
            std::sync::OnceLock::new();
        INV.get_or_init(|| std::sync::Mutex::new(Vec::new()))
    }

    fn shared_snap() -> &'static Mutex<ActiveCallSnapshot> {
        static SNAP: OnceLock<Mutex<ActiveCallSnapshot>> = OnceLock::new();
        SNAP.get_or_init(|| Mutex::new(ActiveCallSnapshot::None))
    }

    fn slot_seen_map() -> &'static Mutex<HashMap<String, Instant>> {
        static MAP: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
        MAP.get_or_init(|| Mutex::new(HashMap::new()))
    }

    const GTK_ACTIVE_CALL_CSS: &str = r#"
window.zlx-active-call {
    background-color: #080e1a;
    color: #f4f8ff;
}
.zlx-ac-topbar {
    background-color: rgba(8, 13, 24, 0.92);
    border-bottom: 1px solid rgba(255, 255, 255, 0.08);
    padding: 6px 12px;
}
.zlx-ac-name {
    color: #f4f8ff;
    font-size: 13.5px;
    font-weight: 700;
}
.zlx-ac-pill {
    background-color: rgba(255, 255, 255, 0.08);
    border: 1px solid rgba(255, 255, 255, 0.12);
    border-radius: 999px;
    padding: 2px 10px;
    color: #c5daf7;
    font-size: 11px;
    font-weight: 600;
}
.zlx-ac-pill.live {
    background-color: rgba(34, 197, 94, 0.16);
    border-color: rgba(34, 197, 94, 0.42);
    color: #86efac;
}
button.zlx-top-btn {
    background-image: none;
    background-color: rgba(255, 255, 255, 0.08);
    color: #dce8fa;
    border: 1px solid rgba(255, 255, 255, 0.11);
    box-shadow: none;
    border-radius: 8px;
    min-width: 30px;
    min-height: 28px;
    padding: 0 6px;
}
button.zlx-top-btn:hover {
    background-color: rgba(255, 255, 255, 0.17);
    color: #ffffff;
}
button.zlx-top-btn.active {
    background-color: rgba(11, 124, 255, 0.36);
    border-color: rgba(63, 155, 255, 0.65);
    color: #ffffff;
}
.zlx-ac-dock {
    background-color: rgba(8, 13, 24, 0.94);
    border-top: 1px solid rgba(255, 255, 255, 0.08);
    padding: 10px 14px 12px 14px;
}
.zlx-ac-dock.compact {
    padding: 6px 8px;
}
button.zlx-ac-circle {
    background-image: none;
    background-color: rgba(255, 255, 255, 0.11);
    color: #f4f8ff;
    border: 1px solid rgba(255, 255, 255, 0.15);
    box-shadow: none;
    border-radius: 999px;
    min-width: 46px;
    min-height: 46px;
    padding: 0;
}
button.zlx-ac-circle.compact {
    min-width: 34px;
    min-height: 34px;
}
button.zlx-ac-circle:hover {
    background-color: rgba(255, 255, 255, 0.20);
}
button.zlx-ac-circle.active {
    background-color: rgba(11, 124, 255, 0.38);
    border-color: rgba(63, 155, 255, 0.78);
}
button.zlx-ac-circle.off {
    background-color: rgba(255, 255, 255, 0.05);
    color: #9bb0ce;
}
button.zlx-ac-circle.end {
    background-image: linear-gradient(180deg, #ff545e 0%, #dc2626 100%);
    border: none;
    color: #ffffff;
}
.zlx-ac-lbl {
    color: #b7c9e2;
    font-size: 11px;
    font-weight: 500;
}
.zlx-ac-pop {
    background-color: #0d1628;
    color: #f4f8ff;
    padding: 12px;
}
.zlx-ac-pop-title {
    color: #f4f8ff;
    font-size: 13px;
    font-weight: 700;
}
.zlx-ac-pop-lbl {
    color: #9bb3d6;
    font-size: 11px;
    font-weight: 600;
}
"#;

    fn install_css() {
        CSS_INSTALLED.call_once(|| {
            if let Some(screen) = gtk::gdk::Screen::default() {
                let provider = gtk::CssProvider::new();
                let _ = provider.load_from_data(GTK_ACTIVE_CALL_CSS.as_bytes());
                gtk::StyleContext::add_provider_for_screen(
                    &screen,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
            }
        });
    }

    fn svg_icon(kind: &str, size: i32) -> gtk::Image {
        let inner = match kind {
            "mic" => r#"<path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3z"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><line x1="12" y1="19" x2="12" y2="22"/>"#,
            "mic-off" => r#"<line x1="2" y1="2" x2="22" y2="22"/><path d="M18.89 13.23A7.12 7.12 0 0 0 19 12v-2"/><path d="M5 10v2a7 7 0 0 0 12 5"/><path d="M15 9.34V5a3 3 0 0 0-5.68-1.33"/><path d="M9 9v3a3 3 0 0 0 5.12 2.12"/><line x1="12" y1="19" x2="12" y2="22"/>"#,
            "speaker" => r#"<polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"/><path d="M15.5 8.5a5 5 0 0 1 0 7"/><path d="M19 5a9 9 0 0 1 0 14"/>"#,
            "mute" => r#"<polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"/><line x1="22" y1="9" x2="16" y2="15"/><line x1="16" y1="9" x2="22" y2="15"/>"#,
            "video" => r#"<rect x="2" y="6" width="14" height="12" rx="2"/><polygon points="22 7 16 12 22 17 22 7"/>"#,
            "video-off" => r#"<path d="M10.66 6H14a2 2 0 0 1 2 2v2.34l1 1L22 7v10"/><path d="M16 16a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h2"/><line x1="2" y1="2" x2="22" y2="22"/>"#,
            "screen-share" => r#"<rect x="2" y="3" width="20" height="14" rx="2"/><line x1="8" y1="21" x2="16" y2="21"/><line x1="12" y1="17" x2="12" y2="21"/><polyline points="9 10 12 7 15 10"/><line x1="12" y1="7" x2="12" y2="13"/>"#,
            "sliders" => r#"<line x1="4" y1="21" x2="4" y2="14"/><line x1="4" y1="10" x2="4" y2="3"/><line x1="12" y1="21" x2="12" y2="12"/><line x1="12" y1="8" x2="12" y2="3"/><line x1="20" y1="21" x2="20" y2="16"/><line x1="20" y1="12" x2="20" y2="3"/><line x1="1" y1="14" x2="7" y2="14"/><line x1="9" y1="8" x2="15" y2="8"/><line x1="17" y1="16" x2="23" y2="16"/>"#,
            "users" => r#"<path d="M17 21v-2a4 4 0 0 0-4-4H5a4 4 0 0 0-4 4v2"/><circle cx="9" cy="7" r="4"/><path d="M23 21v-2a4 4 0 0 0-3-3.87"/><path d="M16 3.13a4 4 0 0 1 0 7.75"/>"#,
            "phone-off" => r#"<path d="M22 16.92v-2.2a2 2 0 0 0-1.45-1.92 17.6 17.6 0 0 0-17.1 0A2 2 0 0 0 2 14.72v2.2a1.5 1.5 0 0 0 1.84 1.46l3.2-.8a1.5 1.5 0 0 0 1.13-1.45v-1.2a12.5 12.5 0 0 1 7.66 0v1.2a1.5 1.5 0 0 0 1.13 1.45l3.2.8A1.5 1.5 0 0 0 22 16.92z"/>"#,
            "fullscreen-enter" => r#"<polyline points="15 3 21 3 21 9"/><polyline points="9 21 3 21 3 15"/><line x1="21" y1="3" x2="14" y2="10"/><line x1="3" y1="21" x2="10" y2="14"/>"#,
            "fullscreen-exit" => r#"<polyline points="4 14 10 14 10 20"/><polyline points="20 10 14 10 14 4"/><line x1="14" y1="10" x2="21" y2="3"/><line x1="3" y1="21" x2="10" y2="14"/>"#,
            "message" => r#"<path d="M21 11.5a8.38 8.38 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.38 8.38 0 0 1-3.8-.9L3 21l1.9-5.7a8.38 8.38 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.38 8.38 0 0 1 3.8-.9h.5a8.48 8.48 0 0 1 8 8v.5z"/>"#,
            "layout-grid" => r#"<rect x="3" y="3" width="7" height="7" rx="1"/><rect x="14" y="3" width="7" height="7" rx="1"/><rect x="3" y="14" width="7" height="7" rx="1"/><rect x="14" y="14" width="7" height="7" rx="1"/>"#,
            "layout-speaker" => r#"<rect x="3" y="3" width="12" height="18" rx="2"/><rect x="17" y="3" width="4" height="5" rx="1"/><rect x="17" y="10" width="4" height="5" rx="1"/><rect x="17" y="17" width="4" height="4" rx="1"/>"#,
            "pin" => r#"<path d="M12 17v5"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/>"#,
            _ => r#"<circle cx="12" cy="12" r="6"/>"#,
        };
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{inner}</svg>"##
        );
        if let Ok(loader) = gtk::gdk_pixbuf::PixbufLoader::with_type("svg") {
            let _ = loader.write(svg.as_bytes());
            let _ = loader.close();
            if let Some(pb) = loader.pixbuf() {
                return gtk::Image::from_pixbuf(Some(&pb));
            }
        }
        gtk::Image::new()
    }

    fn set_btn_icon(btn: &gtk::Button, kind: &str, size: i32) {
        let img = svg_icon(kind, size);
        img.show();
        btn.set_image(Some(&img));
        btn.set_always_show_image(true);
    }

    fn frame_to_pixbuf(f: &zalo_app::call_video::LiveFrame) -> Option<gtk::gdk_pixbuf::Pixbuf> {
        if let Some(rgb) = &f.rgb {
            if f.width > 0 && f.height > 0 && rgb.len() >= (f.width as usize) * (f.height as usize) * 3 {
                let bytes = gtk::glib::Bytes::from_owned((**rgb).clone());
                return Some(gtk::gdk_pixbuf::Pixbuf::from_bytes(
                    &bytes,
                    gtk::gdk_pixbuf::Colorspace::Rgb,
                    false,
                    8,
                    f.width as i32,
                    f.height as i32,
                    (f.width * 3) as i32,
                ));
            }
        }
        if !f.jpeg.is_empty() {
            if let Ok(loader) = gtk::gdk_pixbuf::PixbufLoader::with_type("jpeg") {
                if loader.write(&f.jpeg).is_ok() && loader.close().is_ok() {
                    return loader.pixbuf();
                }
            }
        }
        None
    }

    /// Vẽ Pixbuf vào hình chữ nhật `(rx, ry, rw, rh)` giữ **đúng tỉ lệ gốc (contain)** hoặc `cover` (PiP).
    fn paint_pixbuf(
        cr: &gtk::cairo::Context,
        pb: &gtk::gdk_pixbuf::Pixbuf,
        rx: f64,
        ry: f64,
        rw: f64,
        rh: f64,
        cover: bool,
        mirrored: bool,
        alpha: f64,
    ) {
        let iw = pb.width() as f64;
        let ih = pb.height() as f64;
        if iw <= 0.0 || ih <= 0.0 || rw <= 1.0 || rh <= 1.0 {
            return;
        }
        let scale = if cover {
            (rw / iw).max(rh / ih)
        } else {
            (rw / iw).min(rh / ih)
        };
        let dw = iw * scale;
        let dh = ih * scale;
        let dx = rx + (rw - dw) / 2.0;
        let dy = ry + (rh - dh) / 2.0;

        let _ = cr.save();
        cr.rectangle(rx, ry, rw, rh);
        cr.clip();
        if mirrored {
            cr.translate(dx + dw, dy);
            cr.scale(-scale, scale);
        } else {
            cr.translate(dx, dy);
            cr.scale(scale, scale);
        }
        gtk::prelude::GdkContextExt::set_source_pixbuf(cr, pb, 0.0, 0.0);
        if alpha < 0.999 {
            let _ = cr.paint_with_alpha(alpha);
        } else {
            let _ = cr.paint();
        }
        let _ = cr.restore();
    }

    fn draw_rounded_rect(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
        let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
        let pi = std::f64::consts::PI;
        cr.new_sub_path();
        cr.arc(x + w - r, y + r, r, -pi / 2.0, 0.0);
        cr.arc(x + w - r, y + h - r, r, 0.0, pi / 2.0);
        cr.arc(x + r, y + h - r, r, pi / 2.0, pi);
        cr.arc(x + r, y + r, r, pi, 3.0 * pi / 2.0);
        cr.close_path();
    }

    fn draw_centered_text(
        cr: &gtk::cairo::Context,
        text: &str,
        cx: f64,
        cy: f64,
        size: f64,
        bold: bool,
        rgba: (f64, f64, f64, f64),
    ) {
        let _ = cr.save();
        cr.select_font_face(
            "Sans",
            gtk::cairo::FontSlant::Normal,
            if bold {
                gtk::cairo::FontWeight::Bold
            } else {
                gtk::cairo::FontWeight::Normal
            },
        );
        cr.set_font_size(size);
        if let Ok(ext) = cr.text_extents(text) {
            cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
            cr.move_to(cx - ext.width() / 2.0 - ext.x_bearing(), cy - ext.height() / 2.0 - ext.y_bearing());
            let _ = cr.show_text(text);
        }
        let _ = cr.restore();
    }

    fn draw_pill(
        cr: &gtk::cairo::Context,
        text: &str,
        x: f64,
        y: f64,
        center_x: bool,
        bg: (f64, f64, f64, f64),
        fg: (f64, f64, f64, f64),
    ) {
        let _ = cr.save();
        cr.select_font_face("Sans", gtk::cairo::FontSlant::Normal, gtk::cairo::FontWeight::Bold);
        cr.set_font_size(11.5);
        if let Ok(ext) = cr.text_extents(text) {
            let pw = ext.width() + 20.0;
            let ph = 24.0;
            let px = if center_x { x - pw / 2.0 } else { x };
            draw_rounded_rect(cr, px, y, pw, ph, 12.0);
            cr.set_source_rgba(bg.0, bg.1, bg.2, bg.3);
            let _ = cr.fill();
            cr.set_source_rgba(fg.0, fg.1, fg.2, fg.3);
            cr.move_to(px + 10.0, y + 16.0);
            let _ = cr.show_text(text);
        }
        let _ = cr.restore();
    }

    struct GroupInteraction {
        speaker_mode: bool,
        pinned_id: Option<String>,
        hit_boxes: Vec<(String, TileRect)>,
    }

    fn format_one_to_one_pill(state: &str, dur: &str, short_ended: bool) -> String {
        match state {
            "calling" => tr("Đang gọi…", "Calling…").to_string(),
            "connecting" => tr("Đang kết nối…", "Connecting…").to_string(),
            "connected" => {
                let live = tr("Đang gọi", "In call");
                if dur.is_empty() {
                    live.to_string()
                } else {
                    format!("{live} · {dur}")
                }
            }
            "ended" => {
                if short_ended {
                    tr("Đã kết thúc", "Ended").to_string()
                } else {
                    tr("Cuộc gọi đã kết thúc", "Call ended").to_string()
                }
            }
            other => other.to_string(),
        }
    }

    fn format_group_pill(dur: &str, vis: usize) -> String {
        if !dur.is_empty() {
            format!("{} · {dur}", tr("Đang gọi", "In call"))
        } else if vis > 0 {
            if i18n::current().is_en() {
                if vis == 1 {
                    "1 participant".to_string()
                } else {
                    format!("{vis} participants")
                }
            } else {
                format!("{vis} người")
            }
        } else {
            tr("Đang kết nối…", "Connecting…").to_string()
        }
    }

    struct CallGtkState {
        win: gtk::Window,
        stage: gtk::DrawingArea,
        name_lbl: gtk::Label,
        status_pill: gtk::Label,
        layout_btn: gtk::Button,
        pin_btn: gtk::Button,
        fs_btn: gtk::Button,
        dock: gtk::Box,
        mic_btn: gtk::Button,
        spk_col: gtk::Box,
        spk_btn: gtk::Button,
        cam_btn: gtk::Button,
        cam_col: gtk::Box,
        scr_col: gtk::Box,
        scr_btn: gtk::Button,
        dev_col: gtk::Box,
        dev_btn: gtk::Button,
        mem_col: gtk::Box,
        mem_btn: gtk::Button,
        end_btn: gtk::Button,
        ctrl_labels: Vec<gtk::Label>,
        compact: Rc<RefCell<bool>>,
        fullscreen: Rc<RefCell<bool>>,
        keep_above: Rc<RefCell<bool>>,
        saved_size: Rc<RefCell<(i32, i32)>>,
        last_auto_key: Rc<RefCell<String>>,
        user_resized: Rc<RefCell<bool>>,
        group_ui: Rc<RefCell<GroupInteraction>>,
        alive: Rc<AtomicBool>,
        programmatic_close: Rc<AtomicBool>,
    }

    thread_local! {
        static GTK_CALL_WIN: RefCell<Option<CallGtkState>> = const { RefCell::new(None) };
    }

    pub fn is_open() -> bool {
        GTK_CALL_WIN.with(|c| c.borrow().is_some())
    }

    pub fn push_video_frame(slot: &str, seq: u64, w: u32, h: u32) {
        if slot.starts_with("grp-") {
            static UI_LOG: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = UI_LOG.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if n < 5 {
                let has = zalo_app::call_video::get_live_frame(slot).is_some();
                eprintln!("[grp-ui] slot={slot} seq={seq} {w}x{h} has_frame={has}");
            }
        }
        if let Ok(mut m) = slot_seen_map().lock() {
            m.insert(slot.to_string(), Instant::now());
        }
        FRAME_DIRTY.store(true, Ordering::Relaxed);
    }

    pub fn push_mic_level(level: f32) {
        MIC_LEVEL_BITS.store(level.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        FRAME_DIRTY.store(true, Ordering::Relaxed);
    }

    pub fn focus_window() {
        GTK_CALL_WIN.with(|c| {
            if let Some(st) = c.borrow().as_ref() {
                *st.keep_above.borrow_mut() = true;
                st.pin_btn.style_context().add_class("active");
                st.pin_btn.set_tooltip_text(Some(tr(
                    "Đang ghim luôn trên cùng (bấm để bỏ ghim)",
                    "Pinned always on top (click to unpin)",
                )));
                st.win.deiconify();
                st.win.show();
                st.win.set_keep_above(true);
                let now_ts = gtk::gdk::ffi::GDK_CURRENT_TIME as u32;
                st.win.present_with_time(now_ts);
                st.win.present();
            }
        });
    }

    pub fn close_window() {
        GTK_CALL_WIN.with(|c| {
            if let Some(st) = c.borrow_mut().take() {
                st.alive.store(false, Ordering::SeqCst);
                st.programmatic_close.store(true, Ordering::SeqCst);
                st.win.close();
            }
        });
    }

    fn clamp_combo(cb: &gtk::ComboBoxText) {
        cb.set_size_request(248, -1);
        cb.set_hexpand(true);
        for cell in cb.cells() {
            if let Ok(text_cell) = cell.downcast::<gtk::CellRendererText>() {
                text_cell.set_ellipsize(gtk::pango::EllipsizeMode::End);
                text_cell.set_max_width_chars(26);
            }
        }
    }

    fn show_devices_popover(anchor: &gtk::Button, is_group: bool) {
        // Mở popover NGAY với nhãn tải; list_audio_devices gọi subprocess
        // (pactl/pw-cli) mất ~trăm ms — nếu dựng đồng bộ trước popup thì bấm
        // nút bị lag, phải hover lại mới thấy.
        let pop = gtk::Popover::new(Some(anchor));
        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        root.style_context().add_class("zlx-ac-pop");
        root.set_size_request(264, -1);

        let title = gtk::Label::new(Some(if is_group {
            tr("Thiết bị cuộc gọi nhóm", "Group call devices")
        } else {
            tr("Thiết bị cuộc gọi", "Call devices")
        }));
        title.set_halign(gtk::Align::Start);
        title.style_context().add_class("zlx-ac-pop-title");
        root.pack_start(&title, false, false, 0);

        let loading = gtk::Label::new(Some(tr(
            "Đang tải danh sách thiết bị…",
            "Loading devices…",
        )));
        loading.set_halign(gtk::Align::Start);
        loading.style_context().add_class("zlx-ac-pop-lbl");
        root.pack_start(&loading, false, false, 0);

        pop.add(&root);
        root.show_all();
        pop.popup();

        // Đổ thiết bị nền → glib timeout_add_local cập nhật UI trên main thread
        // (widget GTK không Send, nên dùng biến thể local + channel).
        let (fill_tx, fill_rx) = std::sync::mpsc::channel::<(
            Vec<(String, String)>,
            Vec<(String, String)>,
            String,
            String,
            Vec<(String, String, bool)>,
            String,
        )>();
        let root_for_fill = root.clone();
        let loading_for_fill = loading.clone();
        std::thread::spawn(move || {
            let (inputs, outputs) = crate::api::list_audio_devices();
            let (saved_in, saved_out) = crate::api::saved_audio_device_prefs();
            let all_cams = crate::api::list_video_devices();
            let saved_cam = crate::api::saved_video_device_pref();
            let color_cams: Vec<(String, String, bool)> =
                all_cams.iter().filter(|(_, _, ir)| !*ir).cloned().collect();
            let cams = if color_cams.is_empty() { all_cams } else { color_cams };
            let _ = fill_tx.send((inputs, outputs, saved_in, saved_out, cams, saved_cam));
        });
        gtk::glib::timeout_add_local(std::time::Duration::from_millis(30), move || {
            let (inputs, outputs, saved_in, saved_out, cams, saved_cam) = match fill_rx.try_recv() {
                Ok(v) => v,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    return gtk::glib::ControlFlow::Continue;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    return gtk::glib::ControlFlow::Break;
                }
            };
            loading_for_fill.set_text("");
            loading_for_fill.set_visible(false);

                // Micro
                let lbl_in = gtk::Label::new(Some(tr("Micro (Đầu vào)", "Microphone (Input)")));
                lbl_in.set_halign(gtk::Align::Start);
                lbl_in.style_context().add_class("zlx-ac-pop-lbl");
                let cb_in = gtk::ComboBoxText::new();
                clamp_combo(&cb_in);
                cb_in.append(Some("default"), tr("Mặc định hệ thống", "System default"));
                for (id, lbl) in &inputs {
                    cb_in.append(Some(id), lbl);
                }
                if !saved_in.is_empty() && inputs.iter().any(|(id, _)| id == &saved_in) {
                    cb_in.set_active_id(Some(&saved_in));
                } else {
                    cb_in.set_active_id(Some("default"));
                }
                cb_in.connect_changed(move |c| {
                    if let Some(id) = c.active_id() {
                        dispatch_action(json!({
                            "action": if is_group { "group-set-audio-device" } else { "call-set-audio-device" },
                            "input": id.as_str(),
                        }));
                    }
                });
                root_for_fill.pack_start(&lbl_in, false, false, 0);
                root_for_fill.pack_start(&cb_in, false, false, 0);

                // Loa
                let lbl_out = gtk::Label::new(Some(tr("Loa (Đầu ra)", "Speaker (Output)")));
                lbl_out.set_halign(gtk::Align::Start);
                lbl_out.style_context().add_class("zlx-ac-pop-lbl");
                let cb_out = gtk::ComboBoxText::new();
                clamp_combo(&cb_out);
                cb_out.append(Some("default"), tr("Mặc định hệ thống", "System default"));
                for (id, lbl) in &outputs {
                    cb_out.append(Some(id), lbl);
                }
                if !saved_out.is_empty() && outputs.iter().any(|(id, _)| id == &saved_out) {
                    cb_out.set_active_id(Some(&saved_out));
                } else {
                    cb_out.set_active_id(Some("default"));
                }
                cb_out.connect_changed(move |c| {
                    if let Some(id) = c.active_id() {
                        dispatch_action(json!({
                            "action": if is_group { "group-set-audio-device" } else { "call-set-audio-device" },
                            "output": id.as_str(),
                        }));
                    }
                });
                root_for_fill.pack_start(&lbl_out, false, false, 0);
                root_for_fill.pack_start(&cb_out, false, false, 0);

                // Camera
                if !cams.is_empty() {
                    let lbl_cam = gtk::Label::new(Some(tr(
                        "Camera (chỉ áp dụng cho Zalux-r)",
                        "Camera (Zalux-r only)",
                    )));
                    lbl_cam.set_halign(gtk::Align::Start);
                    lbl_cam.style_context().add_class("zlx-ac-pop-lbl");
                    let cb_cam = gtk::ComboBoxText::new();
                    clamp_combo(&cb_cam);
                    cb_cam.append(Some(""), tr("Mặc định (camera màu)", "Default (color camera)"));
                    for (path, lbl, _) in &cams {
                        cb_cam.append(Some(path), lbl);
                    }
                    if !saved_cam.is_empty() && cams.iter().any(|(p, _, _)| p == &saved_cam) {
                        cb_cam.set_active_id(Some(&saved_cam));
                    } else {
                        cb_cam.set_active_id(Some(""));
                    }
                    cb_cam.connect_changed(move |c| {
                        let path = c.active_id().map(|s| s.to_string()).unwrap_or_default();
                        dispatch_action(json!({
                            "action": if is_group { "group-set-video-device" } else { "call-set-video-device" },
                            "path": path,
                        }));
                    });
                    root_for_fill.pack_start(&lbl_cam, false, false, 0);
                    root_for_fill.pack_start(&cb_cam, false, false, 0);
                }
                root_for_fill.show_all();
                gtk::glib::ControlFlow::Break
            });
    }

    fn show_members_popover(anchor: &gtk::Button) {
        let snap = shared_snap().lock().ok().map(|g| g.clone()).unwrap_or_default();
        let ActiveCallSnapshot::Group(g) = snap else {
            return;
        };
        let pop = gtk::Popover::new(Some(anchor));
        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        root.style_context().add_class("zlx-ac-pop");
        root.set_size_request(280, -1);

        let title = gtk::Label::new(Some(&format!(
            "{} ({})",
            tr("Thành viên", "Members"),
            g.members.len()
        )));
        title.set_halign(gtk::Align::Start);
        title.style_context().add_class("zlx-ac-pop-title");
        root.pack_start(&title, false, false, 0);

        let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroll.set_min_content_height(140);
        scroll.set_max_content_height(260);
        let list = gtk::Box::new(gtk::Orientation::Vertical, 6);
        for m in &g.members {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let st_txt = match m.call_state {
                1 => tr("Đang đổ chuông…", "Ringing…"),
                0 => tr("Đã rời", "Left"),
                4 => tr("Không trả lời", "No answer"),
                _ => tr("Trong cuộc gọi", "In call"),
            };
            let me_tag = if m.me { tr(" (Bạn)", " (You)") } else { "" };
            let lbl = gtk::Label::new(Some(&format!("{}{me_tag} · {st_txt}", m.name)));
            lbl.set_halign(gtk::Align::Start);
            lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
            row.pack_start(&lbl, true, true, 0);
            let mic_tag = gtk::Label::new(Some(if m.muted {
                tr("Tắt mic", "Muted")
            } else {
                tr("Mic", "Mic")
            }));
            row.pack_end(&mic_tag, false, false, 0);
            list.pack_start(&row, false, false, 0);
        }
        scroll.add(&list);
        root.pack_start(&scroll, true, true, 0);

        let invite = gtk::Button::with_label(tr("Mời thêm thành viên", "Invite more members"));
        let anchor_btn = anchor.clone();
        invite.connect_clicked(move |b| {
            show_invite_popover(&anchor_btn);
            b.set_sensitive(true);
        });
        root.pack_start(&invite, false, false, 0);

        pop.add(&root);
        pop.show_all();
    }

    /// Popover mời ngay trong cửa sổ gọi: checkbox bạn bè + nút "Mời vào cuộc
    /// gọi" — KHÔNG đẩy focus sang cửa sổ chính (cuộc gọi không bị ẩn).
    fn show_invite_popover(anchor: &gtk::Button) {
        let pop = gtk::Popover::new(Some(anchor));
        let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
        root.style_context().add_class("zlx-ac-pop");
        root.set_size_request(300, -1);

        let title = gtk::Label::new(Some(tr("Mời vào cuộc gọi", "Invite to call")));
        title.set_halign(gtk::Align::Start);
        title.style_context().add_class("zlx-ac-pop-title");
        root.pack_start(&title, false, false, 0);

        let friends = invite_friends().lock().unwrap().clone();
        if friends.is_empty() {
            let l = gtk::Label::new(Some(tr(
                "Chưa có bạn bè để mời",
                "No friends available to invite",
            )));
            l.set_halign(gtk::Align::Start);
            root.pack_start(&l, false, false, 0);
        }
        let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroll.set_min_content_height(120);
        scroll.set_max_content_height(240);
        let list = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let mut picked: std::collections::HashSet<String> = Default::default();
        let picked = std::rc::Rc::new(std::cell::RefCell::new(picked));
        for (uid, name, avatar) in friends.iter() {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            // Avatar hình tròn: dùng initial label (không tải ảnh để nhẹ).
            let av = gtk::Label::new(Some(&initials_of(name)));
            av.set_size_request(30, 30);
            av.style_context().add_class("zlx-ac-avatar");
            row.pack_start(&av, false, false, 0);
            let lbl = gtk::Label::new(Some(name));
            lbl.set_halign(gtk::Align::Start);
            lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
            row.pack_start(&lbl, true, true, 0);
            let check = gtk::CheckButton::new();
            {
                let picked = picked.clone();
                let uid = uid.clone();
                check.connect_toggled(move |c| {
                    let mut set = picked.borrow_mut();
                    if c.is_active() {
                        set.insert(uid.clone());
                    } else {
                        set.remove(&uid);
                    }
                });
            }
            row.pack_end(&check, false, false, 0);
            list.pack_start(&row, false, false, 0);
        }
        scroll.add(&list);
        root.pack_start(&scroll, true, true, 0);

        let send = gtk::Button::with_label(tr("Mời vào cuộc gọi", "Invite to call"));
        {
            let picked = picked.clone();
            let pop = pop.clone();
            send.connect_clicked(move |_| {
                let ids: Vec<String> = picked.borrow().iter().cloned().collect();
                if ids.is_empty() {
                    return;
                }
                dispatch_action(json!({ "action": "group-invite-members", "user_ids": ids }));
                pop.popdown();
            });
        }
        root.pack_start(&send, false, false, 0);

        pop.add(&root);
        pop.show_all();
    }

    fn make_ctrl_col(icon: &str, label: &str, extra_cls: Option<&str>) -> (gtk::Box, gtk::Button, gtk::Label) {
        let col = gtk::Box::new(gtk::Orientation::Vertical, 4);
        col.set_halign(gtk::Align::Center);
        let btn = gtk::Button::new();
        btn.style_context().add_class("zlx-ac-circle");
        if let Some(c) = extra_cls {
            btn.style_context().add_class(c);
        }
        set_btn_icon(&btn, icon, 20);
        let lbl = gtk::Label::new(Some(label));
        lbl.style_context().add_class("zlx-ac-lbl");
        col.pack_start(&btn, false, false, 0);
        col.pack_start(&lbl, false, false, 0);
        (col, btn, lbl)
    }

    fn work_area() -> (f64, f64) {
        if let Some(disp) = gtk::gdk::Display::default() {
            if let Some(mon) = disp.primary_monitor().or_else(|| disp.monitor(0)) {
                let wa = mon.workarea();
                let w = (wa.width() as f64 * 0.92).max(640.0);
                let h = (wa.height() as f64 * 0.90).max(480.0);
                return (w, h);
            }
        }
        (1280.0, 760.0)
    }

    fn build_window(snap: &ActiveCallSnapshot) -> CallGtkState {
        install_css();
        let win = gtk::Window::new(gtk::WindowType::Toplevel);
        win.set_title(&snap.window_title());
        win.set_resizable(true);
        win.set_decorated(true);
        win.set_position(gtk::WindowPosition::Center);
        win.set_size_request(320, 210);
        win.set_keep_above(true);
        win.set_urgency_hint(true);
        win.style_context().add_class("zlx-active-call");

        let (max_w, max_h) = work_area();
        let (init_w, init_h) = match snap {
            ActiveCallSnapshot::OneToOne(c) => {
                if c.video && c.video_w > 0 && c.video_h > 0 {
                    fit_size_for_video(c.video_w, c.video_h, max_w, max_h)
                } else if c.video {
                    (820.0, 560.0)
                } else {
                    (440.0, 540.0)
                }
            }
            ActiveCallSnapshot::Group(g) => {
                let vis = g
                    .members
                    .iter()
                    .filter(|m| m.me || !matches!(m.call_state, 0 | 4))
                    .count()
                    .max(1);
                window_size_for_count(vis, max_w, max_h)
            }
            ActiveCallSnapshot::None => (440.0, 540.0),
        };
        win.set_default_size(init_w as i32, init_h as i32);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);

        // --- Topbar ---
        let topbar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        topbar.style_context().add_class("zlx-ac-topbar");
        let name_lbl = gtk::Label::new(Some("Zalux Call"));
        name_lbl.style_context().add_class("zlx-ac-name");
        name_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
        name_lbl.set_max_width_chars(24);
        let status_pill = gtk::Label::new(Some(tr("Đang kết nối…", "Connecting…")));
        status_pill.style_context().add_class("zlx-ac-pill");

        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);

        let layout_btn = gtk::Button::new();
        layout_btn.style_context().add_class("zlx-top-btn");
        layout_btn.set_tooltip_text(Some(tr(
            "Chuyển chế độ Lưới / Người nói",
            "Switch Gallery / Speaker view",
        )));
        set_btn_icon(&layout_btn, "layout-speaker", 14);

        let keep_above = Rc::new(RefCell::new(true));
        let pin_btn = gtk::Button::new();
        pin_btn.style_context().add_class("zlx-top-btn");
        pin_btn.style_context().add_class("active");
        pin_btn.set_tooltip_text(Some(tr(
            "Đang ghim luôn trên cùng (bấm để bỏ ghim)",
            "Pinned always on top (click to unpin)",
        )));
        set_btn_icon(&pin_btn, "pin", 14);

        let chat_btn = gtk::Button::new();
        chat_btn.style_context().add_class("zlx-top-btn");
        chat_btn.set_tooltip_text(Some(tr(
            "Về màn hình chính (chat)",
            "Back to main chat window",
        )));
        set_btn_icon(&chat_btn, "message", 14);
        chat_btn.connect_clicked(|_| {
            dispatch_action(json!({ "action": "focus-main-window" }));
        });

        let fs_btn = gtk::Button::new();
        fs_btn.style_context().add_class("zlx-top-btn");
        fs_btn.set_tooltip_text(Some(tr("Toàn màn hình", "Fullscreen")));
        set_btn_icon(&fs_btn, "fullscreen-enter", 14);

        topbar.pack_start(&name_lbl, false, false, 0);
        topbar.pack_start(&status_pill, false, false, 4);
        topbar.pack_start(&spacer, true, true, 0);
        topbar.pack_start(&layout_btn, false, false, 0);
        topbar.pack_start(&pin_btn, false, false, 0);
        topbar.pack_start(&chat_btn, false, false, 0);
        topbar.pack_start(&fs_btn, false, false, 0);

        // --- Stage DrawingArea (Cairo 0ms video + group grid) ---
        let stage = gtk::DrawingArea::new();
        stage.set_hexpand(true);
        stage.set_vexpand(true);
        stage.add_events(gtk::gdk::EventMask::BUTTON_PRESS_MASK);

        let group_ui = Rc::new(RefCell::new(GroupInteraction {
            speaker_mode: false,
            pinned_id: None,
            hit_boxes: Vec::new(),
        }));
        let compact = Rc::new(RefCell::new(false));
        let fullscreen = Rc::new(RefCell::new(false));
        let saved_size = Rc::new(RefCell::new((init_w as i32, init_h as i32)));
        let last_auto_key = Rc::new(RefCell::new(String::new()));
        let user_resized = Rc::new(RefCell::new(false));

        // Click vào ô nhóm để ghim / chuyển Speaker View
        {
            let group_ui_click = group_ui.clone();
            let stage_click = stage.clone();
            stage.connect_button_press_event(move |_, ev| {
                let (px, py) = ev.position();
                let mut g = group_ui_click.borrow_mut();
                if let Some((id, _)) = g
                    .hit_boxes
                    .iter()
                    .find(|(_, r)| px >= r.x && px <= r.x + r.w && py >= r.y && py <= r.y + r.h)
                    .cloned()
                {
                    if g.speaker_mode && g.pinned_id.as_deref() == Some(id.as_str()) {
                        g.pinned_id = None;
                        g.speaker_mode = false;
                    } else {
                        g.pinned_id = Some(id);
                        g.speaker_mode = true;
                    }
                    stage_click.queue_draw();
                }
                gtk::glib::Propagation::Proceed
            });
        }

        // Cairo Draw callback — exact DPR-crisp `contain` video & Zoom Group Layout
        {
            let compact_draw = compact.clone();
            let group_draw = group_ui.clone();
            stage.connect_draw(move |area, cr| {
                let alloc = area.allocation();
                let cw = alloc.width() as f64;
                let ch = alloc.height() as f64;
                let is_compact = *compact_draw.borrow();

                // Nền tối atmospheric
                cr.set_source_rgb(0.031, 0.055, 0.102);
                let _ = cr.paint();

                let cur = shared_snap().lock().ok().map(|g| g.clone()).unwrap_or_default();
                let now = crate::ui::common::now_ms();

                match cur {
                    ActiveCallSnapshot::OneToOne(call) => {
                        let remote_pb = zalo_app::call_video::get_live_frame("1v1-peer")
                            .and_then(|f| frame_to_pixbuf(&f));
                        if let Some(pb) = remote_pb {
                            // Nền mờ tối hai bên (cover alpha 0.24) + video chính exact CONTAIN (0 cắt, 0 stretch!)
                            paint_pixbuf(cr, &pb, 0.0, 0.0, cw, ch, true, false, 0.22);
                            cr.set_source_rgba(0.03, 0.05, 0.10, 0.52);
                            cr.rectangle(0.0, 0.0, cw, ch);
                            let _ = cr.fill();
                            paint_pixbuf(cr, &pb, 0.0, 0.0, cw, ch, false, false, 1.0);
                        } else {
                            // Giao diện thoại / chưa có video
                            let r = if is_compact { 28.0 } else { 48.0 };
                            let cy = if is_compact { ch / 2.0 } else { ch / 2.0 - 24.0 };
                            // Vòng halo
                            cr.arc(cw / 2.0, cy, r + 9.0, 0.0, 2.0 * std::f64::consts::PI);
                            if call.state == "connected" {
                                cr.set_source_rgba(0.13, 0.77, 0.37, 0.20);
                            } else {
                                cr.set_source_rgba(0.18, 0.50, 0.98, 0.22);
                            }
                            let _ = cr.fill();

                            cr.arc(cw / 2.0, cy, r, 0.0, 2.0 * std::f64::consts::PI);
                            cr.set_source_rgb(0.11, 0.38, 0.84);
                            let _ = cr.fill();

                            draw_centered_text(
                                cr,
                                &initials_of(&call.name),
                                cw / 2.0,
                                cy,
                                if is_compact { 20.0 } else { 32.0 },
                                true,
                                (1.0, 1.0, 1.0, 1.0),
                            );
                            if !is_compact {
                                draw_centered_text(
                                    cr,
                                    &call.name,
                                    cw / 2.0,
                                    cy + r + 28.0,
                                    18.0,
                                    true,
                                    (0.96, 0.98, 1.0, 1.0),
                                );
                                let dur = fmt_elapsed(call.started_ms, now);
                                let sub = format_one_to_one_pill(&call.state, &dur, false);
                                draw_centered_text(
                                    cr,
                                    &sub,
                                    cw / 2.0,
                                    cy + r + 52.0,
                                    13.0,
                                    false,
                                    (0.62, 0.73, 0.88, 1.0),
                                );
                            }
                        }

                        // Trạng thái micro / camera đối phương
                        if call.state == "connected" && !is_compact {
                            let mut py = 12.0;
                            if call.peer_muted {
                                draw_pill(
                                    cr,
                                    tr("Đối phương đang tắt micro", "Peer microphone is muted"),
                                    cw / 2.0,
                                    py,
                                    true,
                                    (0.06, 0.09, 0.16, 0.84),
                                    (0.99, 0.88, 0.54, 1.0),
                                );
                                py += 30.0;
                            }
                            if call.video && !call.peer_cam_on {
                                draw_pill(
                                    cr,
                                    tr("Đối phương đang tắt camera", "Peer camera is off"),
                                    cw / 2.0,
                                    py,
                                    true,
                                    (0.06, 0.09, 0.16, 0.84),
                                    (0.86, 0.92, 1.0, 1.0),
                                );
                            }
                        }

                        // Self-Preview PiP lật gương (góc dưới phải)
                        if call.cam_on && !is_compact && call.state != "ended" {
                            if let Some(lpb) = zalo_app::call_video::get_live_frame("1v1-local")
                                .and_then(|f| frame_to_pixbuf(&f))
                            {
                                let (pw, ph) = if call.is_portrait {
                                    (98.0, 132.0)
                                } else {
                                    (166.0, 106.0)
                                };
                                let px = (cw - pw - 14.0).max(8.0);
                                let py = (ch - ph - 14.0).max(8.0);
                                let _ = cr.save();
                                draw_rounded_rect(cr, px, py, pw, ph, 12.0);
                                cr.clip();
                                paint_pixbuf(cr, &lpb, px, py, pw, ph, true, true, 1.0);
                                let _ = cr.restore();

                                draw_rounded_rect(cr, px, py, pw, ph, 12.0);
                                cr.set_source_rgba(1.0, 1.0, 1.0, 0.28);
                                cr.set_line_width(1.5);
                                let _ = cr.stroke();
                                draw_pill(
                                    cr,
                                    tr("Bạn", "You"),
                                    px + 6.0,
                                    py + ph - 28.0,
                                    false,
                                    (0.04, 0.06, 0.12, 0.76),
                                    (0.95, 0.97, 1.0, 1.0),
                                );
                            }
                        }

                        if !call.error.is_empty() {
                            draw_pill(
                                cr,
                                &call.error,
                                cw / 2.0,
                                (ch - 38.0).max(12.0),
                                true,
                                (0.85, 0.15, 0.18, 0.92),
                                (1.0, 1.0, 1.0, 1.0),
                            );
                        }
                    }
                    ActiveCallSnapshot::Group(g) => {
                        let visible: Vec<&GroupMemberUi> = g
                            .members
                            .iter()
                            .filter(|m| m.me || !matches!(m.call_state, 0 | 4))
                            .collect();
                        let mut gui = group_draw.borrow_mut();
                        gui.hit_boxes.clear();

                        if visible.is_empty() {
                            draw_centered_text(
                                cr,
                                &g.name,
                                cw / 2.0,
                                ch / 2.0 - 12.0,
                                18.0,
                                true,
                                (0.95, 0.97, 1.0, 1.0),
                            );
                            draw_centered_text(
                                cr,
                                tr("Đang kết nối cuộc gọi nhóm…", "Connecting group call…"),
                                cw / 2.0,
                                ch / 2.0 + 16.0,
                                13.0,
                                false,
                                (0.62, 0.74, 0.89, 1.0),
                            );
                        } else {
                            let pad = if is_compact { 4.0 } else { 10.0 };
                            let gw = (cw - pad * 2.0).max(40.0);
                            let gh = (ch - pad * 2.0).max(40.0);
                            let gap = 8.0;

                            // Chuẩn bị pixbuf + aspect thật từng thành viên (giữ frame tới 4s khi
                            // `group_broadcast` chưa đồng bộ kịp `videoState`, khớp ZWC/Zalux).
                            let seen_snapshot = slot_seen_map().lock().ok().map(|m| m.clone()).unwrap_or_default();
                            let mut frames: Vec<(Option<gtk::gdk_pixbuf::Pixbuf>, f64, bool)> =
                                Vec::with_capacity(visible.len());
                            for m in &visible {
                                let slot = if m.me {
                                    "grp-local".to_string()
                                } else {
                                    format!("grp-{}", m.id.parse::<u32>().unwrap_or(0))
                                };
                                let stale = !m.me
                                    && !m.video
                                    && seen_snapshot
                                        .get(&slot)
                                        .map(|t| t.elapsed().as_millis() > 4000)
                                        .unwrap_or(true);
                                let allow = if m.me { g.cam_on } else { !stale };
                                let pb = if allow {
                                    zalo_app::call_video::get_live_frame(&slot)
                                        .and_then(|f| frame_to_pixbuf(&f))
                                } else {
                                    None
                                };
                                let aspect = pb
                                    .as_ref()
                                    .map(|p| p.width() as f64 / p.height().max(1) as f64)
                                    .unwrap_or(16.0 / 9.0);
                                let mirrored = m.me && !g.sharing_screen;
                                frames.push((pb, aspect, mirrored));
                            }

                            let mut placed: Vec<(usize, TileRect)> = Vec::new();
                            if gui.speaker_mode && visible.len() > 1 {
                                let main_idx = gui
                                    .pinned_id
                                    .as_deref()
                                    .and_then(|pid| visible.iter().position(|m| m.id == pid))
                                    .or_else(|| {
                                        visible.iter().position(|m| {
                                            m.id.parse::<u32>()
                                                .map(|s| g.speaking.contains(&s))
                                                .unwrap_or(false)
                                        })
                                    })
                                    .or_else(|| frames.iter().position(|(pb, _, _)| pb.is_some()))
                                    .unwrap_or(0);
                                let others: Vec<usize> =
                                    (0..visible.len()).filter(|&i| i != main_idx).collect();
                                let (main_r, strip_r) =
                                    speaker_layout(others.len(), gw, gh, gap, 16.0 / 10.0);
                                placed.push((
                                    main_idx,
                                    TileRect {
                                        x: main_r.x + pad,
                                        y: main_r.y + pad,
                                        w: main_r.w,
                                        h: main_r.h,
                                    },
                                ));
                                for (k, &idx) in others.iter().enumerate() {
                                    if let Some(sr) = strip_r.get(k) {
                                        placed.push((
                                            idx,
                                            TileRect {
                                                x: sr.x + pad,
                                                y: sr.y + pad,
                                                w: sr.w,
                                                h: sr.h,
                                            },
                                        ));
                                    }
                                }
                            } else if visible.len() <= 2 {
                                let aspects: Vec<f64> = frames.iter().map(|(_, a, _)| *a).collect();
                                let rects = fit_aspects_layout(&aspects, gw, gh, gap);
                                for (i, r) in rects.into_iter().enumerate() {
                                    placed.push((
                                        i,
                                        TileRect {
                                            x: r.x + pad,
                                            y: r.y + pad,
                                            w: r.w,
                                            h: r.h,
                                        },
                                    ));
                                }
                            } else {
                                let rects = gallery_layout(visible.len(), gw, gh, gap, 16.0 / 9.0);
                                for (i, r) in rects.into_iter().enumerate() {
                                    placed.push((
                                        i,
                                        TileRect {
                                            x: r.x + pad,
                                            y: r.y + pad,
                                            w: r.w,
                                            h: r.h,
                                        },
                                    ));
                                }
                            }

                            for (idx, r) in placed {
                                let m = visible[idx];
                                gui.hit_boxes.push((m.id.clone(), r));
                                let ssrc = m.id.parse::<u32>().unwrap_or(0);
                                let speaking = g.speaking.contains(&ssrc);

                                let _ = cr.save();
                                draw_rounded_rect(cr, r.x, r.y, r.w, r.h, 12.0);
                                cr.set_source_rgb(0.075, 0.118, 0.196);
                                let _ = cr.fill_preserve();
                                cr.clip();

                                if let Some(pb) = &frames[idx].0 {
                                    paint_pixbuf(cr, pb, r.x, r.y, r.w, r.h, false, frames[idx].2, 1.0);
                                } else {
                                    let ar = (r.w.min(r.h) * 0.22).clamp(18.0, 44.0);
                                    cr.arc(r.x + r.w / 2.0, r.y + r.h / 2.0, ar, 0.0, 2.0 * std::f64::consts::PI);
                                    cr.set_source_rgb(0.14, 0.42, 0.85);
                                    let _ = cr.fill();
                                    draw_centered_text(
                                        cr,
                                        &initials_of(&m.name),
                                        r.x + r.w / 2.0,
                                        r.y + r.h / 2.0,
                                        ar * 0.75,
                                        true,
                                        (1.0, 1.0, 1.0, 1.0),
                                    );
                                }
                                let _ = cr.restore();

                                // Viền tile (xanh lá khi đang nói)
                                draw_rounded_rect(cr, r.x, r.y, r.w, r.h, 12.0);
                                if speaking {
                                    cr.set_source_rgb(0.13, 0.77, 0.37);
                                    cr.set_line_width(2.5);
                                } else {
                                    cr.set_source_rgba(1.0, 1.0, 1.0, 0.12);
                                    cr.set_line_width(1.2);
                                }
                                let _ = cr.stroke();

                                if m.call_state == 1 {
                                    draw_pill(
                                        cr,
                                        tr("Đang đổ chuông…", "Ringing…"),
                                        r.x + 8.0,
                                        r.y + 8.0,
                                        false,
                                        (0.05, 0.08, 0.15, 0.80),
                                        (0.49, 0.77, 1.0, 1.0),
                                    );
                                }
                                let mut tag = m.name.clone();
                                if m.me {
                                    tag.push_str(tr(" (Bạn)", " (You)"));
                                }
                                if m.muted {
                                    tag.push_str(tr(" · Tắt mic", " · Muted"));
                                }
                                draw_pill(
                                    cr,
                                    &tag,
                                    r.x + 8.0,
                                    r.y + r.h - 32.0,
                                    false,
                                    (0.04, 0.07, 0.13, 0.78),
                                    (0.95, 0.97, 1.0, 1.0),
                                );
                            }
                        }
                    }
                    ActiveCallSnapshot::None => {}
                }
                gtk::glib::Propagation::Proceed
            });
        }

        // --- Dock Controls ---
        let dock = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        dock.set_halign(gtk::Align::Fill);
        dock.style_context().add_class("zlx-ac-dock");
        let dock_inner = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        dock_inner.set_halign(gtk::Align::Center);
        dock_inner.set_hexpand(true);

        let (mic_col, mic_btn, mic_lbl) = make_ctrl_col("mic", tr("Micro", "Mic"), None);
        let (spk_col, spk_btn, spk_lbl) = make_ctrl_col("speaker", tr("Loa", "Speaker"), None);
        let (cam_col, cam_btn, cam_lbl) = make_ctrl_col("video", tr("Camera", "Camera"), None);
        let (scr_col, scr_btn, scr_lbl) =
            make_ctrl_col("screen-share", tr("Màn hình", "Screen"), None);
        let (dev_col, dev_btn, dev_lbl) = make_ctrl_col("sliders", tr("Thiết bị", "Devices"), None);
        let (mem_col, mem_btn, mem_lbl) = make_ctrl_col("users", tr("Thành viên", "Members"), None);
        let (end_col, end_btn, end_lbl) =
            make_ctrl_col("phone-off", tr("Kết thúc", "End"), Some("end"));

        dock_inner.pack_start(&mic_col, false, false, 0);
        dock_inner.pack_start(&spk_col, false, false, 0);
        dock_inner.pack_start(&cam_col, false, false, 0);
        dock_inner.pack_start(&scr_col, false, false, 0);
        dock_inner.pack_start(&dev_col, false, false, 0);
        dock_inner.pack_start(&mem_col, false, false, 0);
        dock_inner.pack_start(&end_col, false, false, 0);
        dock.pack_start(&dock_inner, true, true, 0);

        let ctrl_labels = vec![mic_lbl, spk_lbl, cam_lbl, scr_lbl, dev_lbl, mem_lbl, end_lbl];

        // Actions
        mic_btn.connect_clicked(|_| {
            let is_grp = matches!(
                shared_snap().lock().ok().as_deref(),
                Some(ActiveCallSnapshot::Group(_))
            );
            dispatch_action(json!({ "action": if is_grp { "group-toggle-mute" } else { "call-toggle-mute" } }));
        });
        spk_btn.connect_clicked(|_| {
            let is_grp = matches!(
                shared_snap().lock().ok().as_deref(),
                Some(ActiveCallSnapshot::Group(_))
            );
            dispatch_action(json!({ "action": if is_grp { "group-toggle-speaker" } else { "call-toggle-speaker" } }));
        });
        cam_btn.connect_clicked(|_| {
            let is_grp = matches!(
                shared_snap().lock().ok().as_deref(),
                Some(ActiveCallSnapshot::Group(_))
            );
            dispatch_action(json!({ "action": if is_grp { "group-toggle-camera" } else { "call-toggle-camera" } }));
        });
        scr_btn.connect_clicked(|_| {
            if matches!(
                shared_snap().lock().ok().as_deref(),
                Some(ActiveCallSnapshot::Group(_))
            ) {
                dispatch_action(json!({ "action": "group-toggle-screen-share" }));
            }
        });
        dev_btn.connect_clicked(|b| {
            let is_grp = matches!(
                shared_snap().lock().ok().as_deref(),
                Some(ActiveCallSnapshot::Group(_))
            );
            show_devices_popover(b, is_grp);
        });
        mem_btn.connect_clicked(|b| {
            show_members_popover(b);
        });
        end_btn.connect_clicked(|_| {
            let is_grp = matches!(
                shared_snap().lock().ok().as_deref(),
                Some(ActiveCallSnapshot::Group(_))
            );
            dispatch_action(json!({ "action": if is_grp { "group-call-hangup" } else { "call-hangup" } }));
        });

        // Speaker/Gallery toggle
        {
            let gui_ref = group_ui.clone();
            let stage_ref = stage.clone();
            layout_btn.connect_clicked(move |b| {
                let mut g = gui_ref.borrow_mut();
                g.speaker_mode = !g.speaker_mode;
                set_btn_icon(b, if g.speaker_mode { "layout-grid" } else { "layout-speaker" }, 14);
                stage_ref.queue_draw();
            });
        }

        // Pin / Always-on-top toggle (mặc định luôn bật để cửa sổ cuộc gọi nổi trên mọi cửa sổ)
        {
            let win_p = win.clone();
            let ka_p = keep_above.clone();
            pin_btn.connect_clicked(move |b| {
                let next = !*ka_p.borrow();
                *ka_p.borrow_mut() = next;
                win_p.set_keep_above(next);
                if next {
                    b.style_context().add_class("active");
                    b.set_tooltip_text(Some(tr(
                        "Đang ghim luôn trên cùng (bấm để bỏ ghim)",
                        "Pinned always on top (click to unpin)",
                    )));
                } else {
                    b.style_context().remove_class("active");
                    b.set_tooltip_text(Some(tr(
                        "Ghim cửa sổ cuộc gọi luôn trên cùng",
                        "Pin call window always on top",
                    )));
                }
            });
        }

        // Fullscreen toggle
        {
            let win_f = win.clone();
            let fs_f = fullscreen.clone();
            fs_btn.connect_clicked(move |b| {
                let next = !*fs_f.borrow();
                *fs_f.borrow_mut() = next;
                if next {
                    win_f.fullscreen();
                    set_btn_icon(b, "fullscreen-exit", 14);
                    b.set_tooltip_text(Some(tr("Thoát toàn màn hình", "Exit fullscreen")));
                    b.style_context().add_class("active");
                } else {
                    win_f.unfullscreen();
                    set_btn_icon(b, "fullscreen-enter", 14);
                    b.set_tooltip_text(Some(tr("Toàn màn hình", "Fullscreen")));
                    b.style_context().remove_class("active");
                }
            });
        }

        root.pack_start(&topbar, false, false, 0);
        root.pack_start(&stage, true, true, 0);
        root.pack_end(&dock, false, false, 0);
        win.add(&root);

        let alive = Rc::new(AtomicBool::new(true));
        let programmatic_close = Rc::new(AtomicBool::new(false));

        // Khi người dùng bấm nút X của cửa sổ Call → gác máy gọn, không tắt ứng dụng chính
        {
            let alive_d = alive.clone();
            let prog_d = programmatic_close.clone();
            win.connect_delete_event(move |_, _| {
                alive_d.store(false, Ordering::SeqCst);
                GTK_CALL_WIN.with(|c| {
                    *c.borrow_mut() = None;
                });
                if !prog_d.swap(false, Ordering::SeqCst) {
                    let cur = shared_snap().lock().ok().map(|g| g.clone()).unwrap_or_default();
                    if cur.is_active() && !cur.is_ended() {
                        let act = match cur {
                            ActiveCallSnapshot::Group(_) => "group-call-hangup",
                            ActiveCallSnapshot::OneToOne(_) => "call-hangup",
                            ActiveCallSnapshot::None => "",
                        };
                        if !act.is_empty() {
                            dispatch_action(json!({ "action": act }));
                        }
                    }
                }
                gtk::glib::Propagation::Proceed
            });
        }

        // Vòng repaint nhẹ ~60Hz (chỉ vẽ lại khi `FRAME_DIRTY = true` → giảm độ trễ hiển thị
        // khung hình video tới 17ms mà không tốn CPU khi rảnh) + cập nhật đồng hồ mỗi ~1s.
        {
            let alive_t = alive.clone();
            let stage_t = stage.clone();
            let pill_t = status_pill.clone();
            let mut tick_count: u32 = 0;
            gtk::glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
                if !alive_t.load(Ordering::Relaxed) {
                    return gtk::glib::ControlFlow::Break;
                }
                tick_count = tick_count.wrapping_add(1);
                let dirty = FRAME_DIRTY.swap(false, Ordering::Relaxed);
                if dirty {
                    stage_t.queue_draw();
                }
                if tick_count % 62 == 0 {
                    // Cập nhật đồng hồ thời lượng mỗi 1s
                    let cur = shared_snap().lock().ok().map(|g| g.clone()).unwrap_or_default();
                    let now = crate::ui::common::now_ms();
                    match cur {
                        ActiveCallSnapshot::OneToOne(c) => {
                            let dur = fmt_elapsed(c.started_ms, now);
                            let st = format_one_to_one_pill(&c.state, &dur, true);
                            pill_t.set_text(&st);
                            if !c.has_remote_video {
                                stage_t.queue_draw();
                            }
                        }
                        ActiveCallSnapshot::Group(g) => {
                            let dur = fmt_elapsed(g.started_ms, now);
                            let vis = g.members.iter().filter(|m| m.me || !matches!(m.call_state, 0 | 4)).count();
                            let st = format_group_pill(&dur, vis);
                            pill_t.set_text(&st);
                            stage_t.queue_draw();
                        }
                        ActiveCallSnapshot::None => {}
                    }
                }
                gtk::glib::ControlFlow::Continue
            });
        }

        win.show_all();
        win.deiconify();
        let now_ts = gtk::gdk::ffi::GDK_CURRENT_TIME as u32;
        win.present_with_time(now_ts);
        win.present();
        {
            let win_u = win.clone();
            gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(600), move || {
                win_u.set_urgency_hint(false);
            });
        }

        CallGtkState {
            win,
            stage,
            name_lbl,
            status_pill,
            layout_btn,
            pin_btn,
            fs_btn,
            dock,
            mic_btn,
            spk_col,
            spk_btn,
            cam_btn,
            cam_col,
            scr_col,
            scr_btn,
            dev_col,
            dev_btn,
            mem_col,
            mem_btn,
            end_btn,
            ctrl_labels,
            compact,
            fullscreen,
            keep_above,
            saved_size,
            last_auto_key,
            user_resized,
            group_ui,
            alive,
            programmatic_close,
        }
    }

    fn apply_snap_to_widgets(st: &CallGtkState, snap: &ActiveCallSnapshot) {
        st.win.set_title(&snap.window_title());
        let is_compact = *st.compact.borrow();
        let now = crate::ui::common::now_ms();
        let (max_w, max_h) = work_area();

        // Cập nhật nhãn nút dock theo ngôn ngữ hiện hành.
        let dock_texts = super::dock_label_texts(i18n::current());
        for (lbl, txt) in st.ctrl_labels.iter().zip(dock_texts.iter()) {
            lbl.set_text(txt);
        }

        let toggle_cls = |w: &gtk::Button, cls: &str, on: bool| {
            let ctx = w.style_context();
            if on {
                ctx.add_class(cls);
            } else {
                ctx.remove_class(cls);
            }
        };

        match snap {
            ActiveCallSnapshot::OneToOne(c) => {
                st.name_lbl.set_text(&c.name);
                let dur = fmt_elapsed(c.started_ms, now);
                let pill_txt = format_one_to_one_pill(&c.state, &dur, true);
                st.status_pill.set_text(&pill_txt);
                if c.state == "connected" {
                    st.status_pill.style_context().add_class("live");
                } else {
                    st.status_pill.style_context().remove_class("live");
                }

                st.layout_btn.hide();
                st.mem_col.hide();
                if !is_compact {
                    st.spk_col.show();
                    st.dev_col.show();
                }

                let isz = if is_compact { 16 } else { 20 };
                set_btn_icon(&st.mic_btn, if c.muted { "mic-off" } else { "mic" }, isz);
                toggle_cls(&st.mic_btn, "off", c.muted);
                set_btn_icon(&st.spk_btn, if c.speaker_off { "mute" } else { "speaker" }, 20);
                toggle_cls(&st.spk_btn, "off", c.speaker_off);
                set_btn_icon(&st.cam_btn, if c.cam_on { "video" } else { "video-off" }, isz);
                toggle_cls(&st.cam_btn, "active", c.cam_on);
                toggle_cls(&st.cam_btn, "off", !c.cam_on);
                // Cuộc gọi THOẠI: ẩn nút camera — nâng cấp thoại→video giữa chừng
                // chưa hoạt động đáng tin với điện thoại (bấm không có tác dụng
                // đối phương báo "phiên bản không hỗ trợ"); chỉ hiện ở call video.
                if c.video || c.cam_on {
                    st.cam_col.show();
                } else {
                    st.cam_col.hide();
                }
                st.scr_col.hide();

                // Tự co giãn cửa sổ theo hướng video (dọc mobile ↔ ngang PC) nếu chưa compact/fullscreen/maximized
                if c.has_remote_video
                    && c.video_w > 0
                    && c.video_h > 0
                    && !is_compact
                    && !*st.fullscreen.borrow()
                    && !st.win.is_maximized()
                    && !*st.user_resized.borrow()
                {
                    let key = format!("1v1-{}", if c.is_portrait { "tall" } else { "wide" });
                    if *st.last_auto_key.borrow() != key {
                        *st.last_auto_key.borrow_mut() = key;
                        let (w, h) = fit_size_for_video(c.video_w, c.video_h, max_w, max_h);
                        *st.saved_size.borrow_mut() = (w as i32, h as i32);
                        st.win.resize(w as i32, h as i32);
                    }
                }
            }
            ActiveCallSnapshot::Group(g) => {
                st.name_lbl.set_text(&g.name);
                let dur = fmt_elapsed(g.started_ms, now);
                let vis = g.members.iter().filter(|m| m.me || !matches!(m.call_state, 0 | 4)).count();
                let pill_txt = format_group_pill(&dur, vis);
                st.status_pill.set_text(&pill_txt);
                if g.has_media {
                    st.status_pill.style_context().add_class("live");
                } else {
                    st.status_pill.style_context().remove_class("live");
                }

                if vis > 1 && !is_compact {
                    st.layout_btn.show();
                } else {
                    st.layout_btn.hide();
                }
                if !is_compact {
                    st.spk_col.show();
                    st.scr_col.show();
                    st.dev_col.show();
                    st.mem_col.show();
                } else {
                    st.scr_col.hide();
                }

                let isz = if is_compact { 16 } else { 20 };
                set_btn_icon(&st.mic_btn, if g.muted { "mic-off" } else { "mic" }, isz);
                toggle_cls(&st.mic_btn, "off", g.muted);
                set_btn_icon(&st.spk_btn, if g.speaker_off { "mute" } else { "speaker" }, 20);
                toggle_cls(&st.spk_btn, "off", g.speaker_off);
                set_btn_icon(&st.cam_btn, if g.cam_on { "video" } else { "video-off" }, isz);
                toggle_cls(&st.cam_btn, "active", g.cam_on);
                toggle_cls(&st.cam_btn, "off", !g.cam_on);
                set_btn_icon(&st.scr_btn, "screen-share", 20);
                toggle_cls(&st.scr_btn, "active", g.sharing_screen);

                if !is_compact && !*st.fullscreen.borrow() && !st.win.is_maximized() {
                    let key = format!("grp-{}", vis.max(1));
                    if *st.last_auto_key.borrow() != key {
                        *st.last_auto_key.borrow_mut() = key;
                        let (w, h) = window_size_for_count(vis.max(1), max_w, max_h);
                        *st.saved_size.borrow_mut() = (w as i32, h as i32);
                        st.win.resize(w as i32, h as i32);
                    }
                }
            }
            ActiveCallSnapshot::None => {}
        }

        let _ = (&st.fs_btn, &st.dock, &st.dev_btn, &st.mem_btn, &st.end_btn, &st.ctrl_labels);
        st.stage.queue_draw();
    }

    pub fn sync_active_call(snap: ActiveCallSnapshot) {
        let active = snap.is_active();
        if let Ok(mut g) = shared_snap().lock() {
            *g = snap.clone();
        }
        if !active {
            close_window();
            return;
        }
        GTK_CALL_WIN.with(|cell| {
            let mut slot = cell.borrow_mut();
            if let Some(st) = slot.as_ref() {
                apply_snap_to_widgets(st, &snap);
            } else {
                let st = build_window(&snap);
                apply_snap_to_widgets(&st, &snap);
                *slot = Some(st);
            }
        });
    }
}

#[cfg(target_os = "linux")]
pub fn sync_active_call(_desktop: &dioxus::desktop::DesktopContext, snap: ActiveCallSnapshot) {
    linux_native::sync_active_call(snap);
}

#[cfg(target_os = "linux")]
pub fn push_video_frame(slot: &str, seq: u64, width: u32, height: u32) {
    linux_native::push_video_frame(slot, seq, width, height);
}

#[cfg(target_os = "linux")]
pub fn push_mic_level(level: f32) {
    linux_native::push_mic_level(level);
}

#[cfg(target_os = "linux")]
pub fn is_open() -> bool {
    linux_native::is_open()
}

#[cfg(target_os = "linux")]
pub fn focus_window() {
    linux_native::focus_window();
}

#[cfg(target_os = "linux")]
#[allow(dead_code)]
pub fn close_window(_desktop: &dioxus::desktop::DesktopContext) {
    linux_native::close_window();
}

// ===========================================================================
// WINDOWS / MACOS: Fallback stub / Dioxus multi-window
// ===========================================================================

#[cfg(not(target_os = "linux"))]
pub fn sync_active_call(_desktop: &dioxus::desktop::DesktopContext, _snap: ActiveCallSnapshot) {}

#[cfg(not(target_os = "linux"))]
pub fn push_video_frame(_slot: &str, _seq: u64, _width: u32, _height: u32) {}

#[cfg(not(target_os = "linux"))]
pub fn push_mic_level(_level: f32) {}

#[cfg(not(target_os = "linux"))]
pub fn is_open() -> bool {
    false
}

#[cfg(not(target_os = "linux"))]
pub fn focus_window() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_size_for_video_portrait_and_landscape() {
        let (pw, ph) = fit_size_for_video(240, 426, 1280.0, 780.0);
        assert!(pw >= 420.0 && pw <= 500.0, "portrait width expected ~420..500, got {pw}");
        assert!(ph >= 700.0 && ph <= 780.0, "portrait height expected ~760, got {ph}");

        let (lw, lh) = fit_size_for_video(1280, 720, 1280.0, 780.0);
        assert_eq!((lw, lh), (860.0, 560.0));
    }

    #[test]
    fn window_size_for_count_scales_cleanly() {
        assert_eq!(window_size_for_count(2, 1400.0, 900.0), (960.0, 560.0));
        assert_eq!(window_size_for_count(4, 1400.0, 900.0), (940.0, 600.0));
        assert_eq!(window_size_for_count(6, 1400.0, 900.0), (980.0, 640.0));
        assert_eq!(window_size_for_count(9, 1400.0, 900.0), (1100.0, 700.0));
        assert_eq!(window_size_for_count(12, 1400.0, 900.0), (1200.0, 760.0));
    }

    #[test]
    fn fit_aspects_preserves_portrait_and_landscape_side_by_side() {
        let rects = fit_aspects_layout(&[9.0 / 16.0, 16.0 / 9.0], 960.0, 540.0, 8.0);
        assert_eq!(rects.len(), 2);
        // Ô 1 dọc (width < height), Ô 2 ngang (width > height), không chồng lên nhau
        assert!(rects[0].w < rects[0].h);
        assert!(rects[1].w > rects[1].h);
        assert!(rects[0].x + rects[0].w + 8.0 <= rects[1].x + 0.5);
    }

    #[test]
    fn gallery_and_speaker_layouts_cover_multi_participant_calls() {
        let g = gallery_layout(5, 960.0, 600.0, 8.0, 16.0 / 9.0);
        assert_eq!(g.len(), 5);
        for r in &g {
            assert!(r.w > 100.0 && r.h > 50.0);
        }
        let (main, strip) = speaker_layout(4, 960.0, 600.0, 8.0, 16.0 / 10.0);
        assert!(main.w > 600.0);
        assert!(!strip.is_empty());
        assert!(strip[0].x >= main.w);
    }

    #[test]
    fn dock_label_texts_matches_all_seven_controls_in_order() {
        let en = dock_label_texts(crate::i18n::Lang::En);
        assert_eq!(en.len(), 7);
        assert_eq!(
            en,
            ["Mic", "Speaker", "Camera", "Screen", "Devices", "Members", "End"]
        );

        let vi = dock_label_texts(crate::i18n::Lang::Vi);
        assert_eq!(vi.len(), 7);
        assert_eq!(
            vi,
            ["Micro", "Loa", "Camera", "Màn hình", "Thiết bị", "Thành viên", "Kết thúc"]
        );
    }
}
