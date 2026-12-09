//! Tích hợp desktop shell (Linux / đa nền tảng): tray (pure DBus SNI),
//! notification (DBus), dock badge (Unity LauncherEntry), âm thanh, và
//! persist hình học cửa sổ cho frontend GPUI — không phụ thuộc GTK hay Dioxus.

pub mod appicon;
pub mod dock_badge;
pub mod notification;
pub mod sound;
pub mod tray;
pub mod window_state;
pub mod zalo_emoji_font;

/// Kênh sự kiện dùng chung của UI (`api::take_events`).
/// Hệ thống gửi `("system-event", payload)` vào kênh này.
pub type EventTx = zalo_app::EventTx;

/// Cờ "đang thoát thật" — phân biệt đóng cửa sổ sang tray vs thoát hẳn app.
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

pub const STARTUP_GRACE_MS: i64 = 1_500;

static BOOT_MS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

pub(crate) fn unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn note_boot() {
    BOOT_MS.store(unix_ms(), std::sync::atomic::Ordering::SeqCst);
}

pub fn in_startup_grace(boot_ms: i64, now_ms: i64) -> bool {
    if boot_ms <= 0 || now_ms < boot_ms {
        return false;
    }
    now_ms - boot_ms < STARTUP_GRACE_MS
}

pub fn startup_grace_active() -> bool {
    in_startup_grace(BOOT_MS.load(std::sync::atomic::Ordering::SeqCst), unix_ms())
}

/// Bộ quản lý desktop shell (pure DBus / Rust — không phụ thuộc GTK/WebView).
pub struct SystemManager;

impl SystemManager {
    /// Khởi tạo notification, sounds, desktop entry (appicon) và DBus SNI tray.
    pub fn install(event_tx: EventTx) {
        notification::set_event_tx(event_tx.clone());
        sound::prepare(&sound::sounds_dir());
        appicon::ensure_installed();
        tray::install(event_tx);
    }

    /// Tổng unread: cập nhật tray icon badge + DBus Unity LauncherEntry dock badge.
    pub fn set_unread(total: i64) {
        tray::set_unread(total);
        dock_badge::ensure_publisher();
    }

    pub fn tray_available() -> bool {
        tray::tray_available()
    }

    pub fn update_shell_settings(patch: serde_json::Value) -> window_state::ShellSettings {
        window_state::update_settings(&patch)
    }

    pub fn set_window_focused(focused: bool) {
        tray::set_window_focused(focused);
    }

    /// Lưu hình học cửa sổ GPUI (logical size & maximized state) — tự bỏ qua nếu là cửa sổ login.
    pub fn save_window_geometry(width: f64, height: f64, maximized: bool) {
        if width < 700.0 || height < 480.0 {
            return;
        }
        let state = window_state::WindowState {
            width: width.round().max(500.0) as u32,
            height: height.round().max(560.0) as u32,
            x: 0,
            y: 0,
            scale: 1.0,
            maximized,
        };
        window_state::save_window_state(&window_state::shell_data_dir(), &state);
    }
}

/// Kế hoạch hình học & nền cửa sổ lúc khởi động (đọc < 1ms trước khi mở cửa sổ GPUI).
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
            let cookies = v
                .get("cookies")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .trim();
            let enc = v
                .get("encrypted_secrets")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .trim();
            !uid.is_empty() && (!cookies.is_empty() || !enc.is_empty())
        })
        .unwrap_or(false);

    let settings = window_state::load_shell_settings(&dir);
    let bg_rgba = if settings.theme == "light" {
        (245, 246, 248, 255)
    } else {
        (7, 10, 16, 255)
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
        (w.clamp(500.0, 2560.0), h.clamp(560.0, 1600.0))
    } else {
        (1180.0, 780.0)
    };
    StartupWindowPlan {
        has_saved_session: true,
        inner_w,
        inner_h,
        min_w: 500.0,
        min_h: 560.0,
        maximized: saved.is_chat_layout() && saved.maximized,
        bg_rgba,
    }
}

/// Kích thước cửa sổ chat mong muốn sau khi đăng nhập (từ trạng thái đã lưu hoặc mặc định 1180×780).
pub fn saved_chat_window_size() -> (f64, f64, bool) {
    let dir = window_state::shell_data_dir();
    let saved = window_state::load_window_state(&dir);
    if saved.is_chat_layout() {
        let (w, h) = saved.logical_size();
        (w.clamp(500.0, 2560.0), h.clamp(560.0, 1600.0), saved.maximized)
    } else {
        (1180.0, 780.0, false)
    }
}

#[derive(Clone, Debug, Default)]
pub struct IncomingMessage {
    pub thread_id: String,
    pub thread_name: String,
    pub sender: String,
    pub text: String,
    pub is_group: bool,
    pub mine: bool,
    pub muted: bool,
}

pub fn notify_incoming(msg: IncomingMessage) {
    notification::notify_incoming(msg);
}

#[allow(dead_code)]
pub fn window_focused() -> bool {
    tray::window_focused()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_grace_only_when_boot_noted() {
        assert!(!in_startup_grace(0, 100));
        assert!(!in_startup_grace(0, i64::MAX / 2));
        assert!(in_startup_grace(1_000, 1_000 + STARTUP_GRACE_MS - 1));
        assert!(!in_startup_grace(1_000, 1_000 + STARTUP_GRACE_MS));
    }

    #[test]
    fn startup_grace_survives_clock_noise() {
        assert!(!in_startup_grace(2_000, 1_000));
    }
}
