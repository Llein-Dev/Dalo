//! Tích hợp desktop shell (Linux): tray, notification, cửa sổ, âm thanh.
//!
//! Tương đương hành vi `apps/desktop/src/main.cjs` +
//! `plugins/zalux/main-enhancements.js` của bản Zalux Electron, nhưng thuần
//! Dioxus/tao/GTK:
//!
//! - [`tray`]: StatusNotifier/AppIndicator tray (qua `tray-icon` đã có sẵn
//!   trong graph của dioxus-desktop, `libappindicator` nạp dynamic lúc chạy).
//!   Badge unread "nướng" thẳng vào pixel icon. Không có appindicator host
//!   (GNOME thuần không extension, Wayland thiếu SNI) → degrade: không tray,
//!   badge chuyển vào title cửa sổ.
//! - [`dock_badge`]: badge số trên **icon dock/taskbar/app** qua DBus
//!   `com.canonical.Unity.LauncherEntry` (= `app.setBadgeCount` của Electron,
//!   cách Zalo Linux làm): GNOME Dash-to-Dock/Ubuntu Dock/Dash-to-Panel, KDE
//!   Plasma, Plank, Latte, COSMIC đều đọc — X11 lẫn Wayland. Fallback khi
//!   không có dock nghe: tray bake + icon cửa sổ + title (bên dưới).
//! - [`appicon`]: identity app (desktop entry + icon hicolor, scope user,
//!   idempotent) để dock gắn đúng badge lên icon app — không có .desktop thì
//!   GNOME coi window là app "window:<n>" và không match được badge.
//! - [`notification`]: thông báo desktop qua DBus
//!   (`org.freedesktop.Notifications`, notify-rust/zbus thuần Rust, không cần
//!   libnotify). Chỉ bắn khi tin nhắn đến lúc cửa sổ **không focus**; bấm
//!   notification phát `system-event {action:"open-thread", thread_id}` vào
//!   event pump của UI (giống kênh `zalo:event:notification-click` bên
//!   Electron). Có dedupe + rate-limit.
//! - [`window_state`]: lưu/khôi phục size/position/maximized + settings
//!   shell (notifications/minimize-to-tray/sound) trong app data dir. Không
//!   chứa secret.
//! - [`sound`]: thư mục sounds + `za-setup.json` đúng convention mà
//!   `crates/zcall-engine` đã đọc (`devices.rs::query_sounds_payload`), sinh
//!   placeholder WAV bằng code (không kèm tài sản độc quyền Zalo), phát qua
//!   CLI player có sẵn trên hệ thống (GStreamer → Pulse/PipeWire → ffplay…).
//!
//! `SystemManager::install` được gọi từ `with_on_window` trong `main.rs` —
//! tức **main thread**, thời điểm GTK/glib context đã sẵn sàng; mọi thao tác
//! GTK/appindicator sau đó được dồn về một glib timeout (main thread) để giữ
//! thread-safety.

pub mod appicon;
pub mod dock_badge;
pub mod notification;
pub mod sound;
pub mod tray;
pub mod window_state;

use std::sync::Arc;

// Dùng tao tái xuất từ dioxus để không thêm dependency trực tiếp.
use dioxus::desktop::tao::window::Window;

/// Kênh sự kiện dùng chung của UI: cùng kiểu với pump trong `App`
/// (`api::take_events`). Hệ điều gửi `("system-event", payload)` xuống đây.
pub type EventTx = zalo_app::EventTx;

/// Cờ "đang thoát thật" — `delete-event` chỉ chặn đóng cửa sổ khi chưa quit.
static QUITTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn mark_quitting() {
    QUITTING.store(true, std::sync::atomic::Ordering::SeqCst);
}

pub fn is_quitting() -> bool {
    QUITTING.load(std::sync::atomic::Ordering::SeqCst)
}

// ---------------------------------------------------------------------------
// Gate "mở modal" lúc khởi động
// ---------------------------------------------------------------------------

/// Thời lượng grace sau boot: mọi `system-event` mở modal (open-settings /
/// open-sync) trong khoảng này bị bỏ qua. Lý do: một số host
/// AppIndicator/StatusNotifier phát lại activation của menu item ngay khi
/// icon/menu được đăng ký — không gate thì modal Cài đặt tự bật lúc mở app
/// dù không ai bấm (đã gặp thực tế).
pub const STARTUP_GRACE_MS: i64 = 1_500;

static BOOT_MS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

pub(crate) fn unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Đánh dấu thời điểm boot — gọi một lần ở đầu `main()`. Không gọi (test)
/// → BOOT_MS=0 → grace coi như đã qua, hành vi an toàn.
pub fn note_boot() {
    BOOT_MS.store(unix_ms(), std::sync::atomic::Ordering::SeqCst);
}

/// Pure predicate: `(now_ms - boot_ms)` có còn trong grace không.
/// boot_ms = 0 (chưa note) → luôn `false`.
pub fn in_startup_grace(boot_ms: i64, now_ms: i64) -> bool {
    if boot_ms <= 0 || now_ms < boot_ms {
        return false;
    }
    now_ms - boot_ms < STARTUP_GRACE_MS
}

/// Đang trong grace sau boot (dùng bởi `handle_system_event`).
pub fn startup_grace_active() -> bool {
    in_startup_grace(BOOT_MS.load(std::sync::atomic::Ordering::SeqCst), unix_ms())
}

/// Bộ quản lý desktop shell. Trạng thái nằm trong module (static + glib
/// timer main-thread) nên struct chỉ là facade khởi tạo.
pub struct SystemManager;

impl SystemManager {
    /// Gọi **một lần từ main thread** (hook `with_on_window` của
    /// dioxus-desktop, chạy ngay sau khi cửa sổ được tạo) với sender của
    /// event pump. Không panic khi desktop environment không hỗ trợ: tray/
    /// notification tự degrade về no-op.
    pub fn install(window: Arc<Window>, event_tx: EventTx) {
        // Đặt dir & sink cho các module con trước; mọi path khác đọc từ đây.
        notification::set_event_tx(event_tx.clone());
        sound::prepare(&sound::sounds_dir());
        // Identity app (desktop entry + hicolor icon) trước tray: dock cần
        // .desktop match để badge LauncherEntry gắn đúng icon app.
        appicon::ensure_installed();
        tray::install(window, event_tx);
    }

    /// Tổng unread (sidebar gọi mỗi khi danh sách hội thoại đổi). Cùng static
    /// cho cả ba mặt: bake tray 32px, bake icon cửa sổ 64px, dock badge.
    pub fn set_unread(total: i64) {
        tray::set_unread(total);
        dock_badge::ensure_publisher();
    }

    /// Tray/AppIndicator có hoạt động trên desktop environment hiện tại không.
    pub fn tray_available() -> bool {
        tray::tray_available()
    }

    /// Patch và persist setting shell (`notifications`, `minimize_to_tray`…).
    pub fn update_shell_settings(patch: serde_json::Value) -> window_state::ShellSettings {
        window_state::update_settings(&patch)
    }
}

/// Kế hoạch hình học & nền cửa sổ lúc khởi động (đọc < 1ms trước khi tạo `WindowBuilder`):
/// nếu đã có `session.json` hợp lệ thì mở thẳng đúng kích thước chat (không giật từ `400×640` lên `1180×780`)
/// và dùng màu nền khớp theme sáng/tối (không nháy đen).
#[derive(Clone, Debug)]
pub struct StartupWindowPlan {
    pub has_saved_session: bool,
    pub inner_w: f64,
    pub inner_h: f64,
    pub min_w: f64,
    pub min_h: f64,
    pub maximized: bool,
    pub bg_rgba: (u8, u8, u8, u8),
}

pub fn startup_window_plan() -> StartupWindowPlan {
    let dir = window_state::shell_data_dir();
    let has_saved_session = std::fs::read_to_string(dir.join("session.json"))
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .map(|v| {
            let uid = v.get("uid").and_then(|x| x.as_str()).unwrap_or("").trim();
            let cookies = v.get("cookies").and_then(|x| x.as_str()).unwrap_or("").trim();
            !uid.is_empty() && !cookies.is_empty()
        })
        .unwrap_or(false);

    let settings = window_state::load_shell_settings(&dir);
    let bg_rgba = if settings.theme == "light" {
        (245, 246, 248, 255)
    } else {
        (15, 15, 18, 255)
    };

    if !has_saved_session {
        return StartupWindowPlan {
            has_saved_session: false,
            inner_w: 400.0,
            inner_h: 640.0,
            min_w: 340.0,
            min_h: 500.0,
            maximized: false,
            bg_rgba,
        };
    }

    let saved = window_state::load_window_state(&dir);
    let (inner_w, inner_h) = if saved.is_chat_layout() {
        let (w, h) = saved.logical_size();
        (w.clamp(820.0, 2560.0), h.clamp(560.0, 1600.0))
    } else {
        (1180.0, 780.0)
    };
    StartupWindowPlan {
        has_saved_session: true,
        inner_w,
        inner_h,
        min_w: 820.0,
        min_h: 560.0,
        maximized: saved.is_chat_layout() && saved.maximized,
        bg_rgba,
    }
}

/// Restore kích thước chat đã lưu (một lần/process). Trả `true` nếu có áp
/// dụng — App effect dùng để quyết định giữ default 1180×780 hay không.
/// Cửa sổ login không bao giờ đi qua hàm này (flow resize giữ nguyên).
pub fn restore_saved_chat_size(desktop: &dioxus::desktop::DesktopContext) -> bool {
    use dioxus::desktop::tao::dpi::{LogicalPosition, LogicalSize};

    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if DONE.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return false;
    }
    let dir = window_state::shell_data_dir();
    let saved = window_state::load_window_state(&dir);
    if !saved.is_chat_layout() {
        return false;
    }
    let (max_w, max_h) = monitor_workarea_logical(desktop);
    let (w, h) = saved.clamped_logical_size(max_w, max_h);
    desktop.set_inner_size(LogicalSize::new(w, h));
    if saved.maximized {
        desktop.set_maximized(true);
    }
    // Vị trí chỉ restore trên X11/Windows/macOS (Wayland compositor tự đặt cửa sổ).
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        let monitors = monitor_rects(&**desktop);
        let (px, py) = saved.logical_position();
        let scale = desktop.scale_factor().clamp(0.1, 8.0);
        if window_state::position_is_sane(
            (px * scale).round() as i32,
            (py * scale).round() as i32,
            &monitors,
        ) {
            desktop.set_outer_position(LogicalPosition::new(px, py));
        }
    }
    true
}

/// Kẹp cửa sổ đang mở vào workarea của màn hình hiện tại khi chuyển màn hình
/// (vd: từ màn 2K 2560×1440 kéo sang màn laptop 1440×860 để không bị tràn mép).
pub fn clamp_window_to_current_monitor(desktop: &dioxus::desktop::DesktopContext) {
    use dioxus::desktop::tao::dpi::LogicalSize;
    if desktop.is_maximized() {
        return;
    }
    let (max_w, max_h) = monitor_workarea_logical(desktop);
    #[cfg(target_os = "linux")]
    let (cur_w, cur_h) = {
        use dioxus::desktop::tao::platform::unix::WindowExtUnix;
        use gtk::prelude::GtkWindowExt;
        let (w, h) = desktop.window.gtk_window().size();
        (w as f64, h as f64)
    };
    #[cfg(not(target_os = "linux"))]
    let (cur_w, cur_h) = {
        let s = desktop.inner_size();
        let sf = desktop.scale_factor().clamp(0.5, 8.0);
        (s.width as f64 / sf, s.height as f64 / sf)
    };
    if cur_w > max_w + 4.0 || cur_h > max_h + 4.0 {
        let nw = cur_w.min(max_w).max(820.0);
        let nh = cur_h.min(max_h).max(560.0);
        desktop.set_inner_size(LogicalSize::new(nw, nh));
    }
}

/// Kích thước workarea logical khả dụng của màn hình hiện tại (loại trừ thanh
/// taskbar/panel) để kẹp cửa sổ không bao giờ phình vượt màn hình.
fn monitor_workarea_logical(desktop: &dioxus::desktop::DesktopContext) -> (f64, f64) {
    #[cfg(target_os = "linux")]
    {
        use dioxus::desktop::tao::platform::unix::WindowExtUnix;
        use gtk::prelude::*;
        if let Some(display) = gtk::gdk::Display::default() {
            let gtk_win = desktop.window.gtk_window();
            let monitor = gtk_win
                .window()
                .and_then(|w| display.monitor_at_window(&w))
                .or_else(|| display.primary_monitor())
                .or_else(|| display.monitor(0));
            if let Some(m) = monitor {
                let wa = m.workarea();
                if wa.width() >= 800 && wa.height() >= 560 {
                    return (
                        (wa.width() as f64 - 16.0).max(820.0),
                        (wa.height() as f64 - 36.0).max(560.0),
                    );
                }
            }
        }
    }
    if let Some(m) = desktop.current_monitor().or_else(|| desktop.primary_monitor()) {
        let sf = m.scale_factor().clamp(0.5, 8.0);
        let s = m.size();
        let lw = s.width as f64 / sf;
        let lh = s.height as f64 / sf;
        if lw >= 800.0 && lh >= 560.0 {
            return ((lw - 16.0).max(820.0), (lh - 48.0).max(560.0));
        }
    }
    (1360.0, 820.0)
}

fn monitor_rects(window: &Window) -> Vec<window_state::Rect> {
    let mut out = Vec::new();
    for m in [window.current_monitor(), window.primary_monitor()]
        .into_iter()
        .flatten()
    {
        let p = m.position();
        let s = m.size();
        let scale = m.scale_factor().clamp(0.1, 8.0);
        out.push((
            (p.x as f64 * scale) as i32,
            (p.y as f64 * scale) as i32,
            (s.width as f64 * scale) as u32,
            (s.height as f64 * scale) as u32,
        ));
    }
    out
}

/// Bản tin nhắn đến cần cân nhắc thông báo. `App` dựng struct này từ
/// `chat-event` (nó có sẵn tra thread name/muted).
#[derive(Clone, Debug, Default)]
pub struct IncomingMessage {
    pub thread_id: String,
    pub thread_name: String,
    pub sender: String,
    /// Preview đã render (kèm "[Sticker]"… từ `api::preview_text`).
    pub text: String,
    pub is_group: bool,
    pub mine: bool,
    pub muted: bool,
}

/// Lọc + bắn desktop notification cho tin nhắn đến (non-blocking, filter
/// state có mutex nội bộ).
pub fn notify_incoming(msg: IncomingMessage) {
    notification::notify_incoming(msg);
}

/// Window hiện đang focus không (best-effort, cập nhật bởi tray poller;
/// mặc định `true` để tránh spam notification những giây đầu sau mở app).
// API cho UI/settings ở slice sau — chưa có call-site trong binary.
#[allow(dead_code)]
pub fn window_focused() -> bool {
    tray::window_focused()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_grace_only_when_boot_noted() {
        // Chưa note boot (0) → không bao giờ trong grace.
        assert!(!in_startup_grace(0, 100));
        assert!(!in_startup_grace(0, i64::MAX / 2));
        // Đúng trong grace.
        assert!(in_startup_grace(1_000, 1_000 + STARTUP_GRACE_MS - 1));
        // Vừa qua grace.
        assert!(!in_startup_grace(1_000, 1_000 + STARTUP_GRACE_MS));
    }

    #[test]
    fn startup_grace_survives_clock_noise() {
        // now trước boot (đồng hồ nhảy ngược) → không grace.
        assert!(!in_startup_grace(2_000, 1_000));
    }
}
