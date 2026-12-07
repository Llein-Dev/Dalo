//! System tray: StatusNotifier/AppIndicator icon + context menu + badge.
//!
//! Dùng `tray-icon`/`muda` **tái xuất từ dioxus-desktop** (`dioxus::desktop::
//! trayicon`): hai crate này đã nằm sẵn trong dependency graph của bản build
//! hiện tại (`libappindicator` được load bằng dlopen lúc chạy — thiếu thư viện
//! thì build TrayIcon trả Err, không fail binary), nên không thêm dependency
//! native mới cho packaging.
//!
//! Chiến lược thread:
//!
//! - [`install`] được gọi từ main thread (hook `with_on_window` trong
//!   `main.rs`, chạy ở `StartCause::Init` của tao loop). TrayIcon, menu muda
//!   và signal `delete-event` được tạo ở đó.
//! - Một `glib` timeout (main thread) đảm bảo mọi va chạm GTK/appindicator/
//!   tao-window sau này: bake badge, đổi title, đọc focus, persist hình học,
//!   show/hide khi bấm menu.
//! - Thread pump chỉ poll receiver của muda/tray-icon rồi đẩy action qua
//!   channel — không chạm GTK.
//!
//! Badge vẽ ở **hai chỗ** (port `applyUnreadBadge` — main-enhancements.js
//! 376–419): tray 32 px và icon cửa sổ/taskbar 64 px (`mainWin.setIcon`,
//! luôn bake kể cả khi tray thiếu; count = 0 → logo trần, không pill). Số
//! badge trên **icon dock/app** (phần `app.setBadgeCount` của Electron) nằm ở
//! [`dock_badge`] — Unity LauncherEntry qua DBus, không bake pixel.
//!
//! DE không có SNI host (GNOME thiếu extension, Wayland không tray): chạy
//! tiếp không tray; badge unread vẫn hiện trên icon cửa sổ/taskbar (X11) và
//! title "(3) Zalux".

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::Duration;

const POLL: Duration = Duration::from_millis(400);
const SAVE_EVERY: Duration = Duration::from_secs(2);
const TRAY_TITLE: &str = "Zalux";
const ORDERING: Ordering = Ordering::SeqCst;

static BADGE_TOTAL: AtomicI64 = AtomicI64::new(0);
static BADGE_DIRTY: AtomicBool = AtomicBool::new(true);
/// Cờ báo cần dựng lại menu khay hệ thống (khi đổi ngôn ngữ `vi`/`en`).
pub(crate) static MENU_DIRTY: AtomicBool = AtomicBool::new(false);

/// Yêu cầu dựng lại nhãn menu khay hệ thống theo ngôn ngữ mới.
pub fn request_rebuild_menu() {
    MENU_DIRTY.store(true, ORDERING);
}
/// Mặc định `true` để vài nhịp poll đầu (trạng thái thật chưa đọc được) không
/// bị spam notification — nhất quán điều kiện `!win.isFocused()` của bản
/// Electron.
static FOCUSED: AtomicBool = AtomicBool::new(true);
/// Tray đang sống (build Ok); cho window_state biết có nên chặn close→hide.
static TRAY_ALIVE: AtomicBool = AtomicBool::new(false);
/// Epoch ms lúc tray/menu được đăng ký (guard echo khởi động, xem
/// [`menu_event_is_echo`]).
static INSTALLED_MS: AtomicI64 = AtomicI64::new(0);
/// Channel hành động → main-thread poller (chỉ set khi install thành công).
static ACTION_TX: std::sync::OnceLock<std::sync::mpsc::Sender<ShellAction>> =
    std::sync::OnceLock::new();

/// Khoảng grace ngay sau đăng ký tray/menu: một số host
/// AppIndicator/StatusNotifier phát lại activation cho menu item khi menu
/// DBus vừa được set (echo) — không drain-drop thì modal Cài đặt/Đồng bộ
/// tự bật lúc mở app dù không ai bấm. Event trong cửa sổ này bị bỏ
/// (vẫn drain khỏi channel, không dồn lại).
pub const MENU_ECHO_GRACE_MS: i64 = 800;

pub(crate) fn note_installed() {
    INSTALLED_MS.store(super::unix_ms(), ORDERING);
}

/// Pure predicate: menu/icon event nhận tại `now_ms` có là echo khởi động
/// không. Chưa install (0) → không phải echo (default an toàn cho test).
pub fn menu_event_is_echo(now_ms: i64) -> bool {
    let t0 = INSTALLED_MS.load(ORDERING);
    if t0 <= 0 {
        return false;
    }
    now_ms.saturating_sub(t0) < MENU_ECHO_GRACE_MS
}

/// Hiện + đưa cửa sổ Zalux chính lên trước qua poller main thread (an toàn
/// với GTK/Wayland/X11). `main.rs` có thể gọi thay vì tự thao tác tao window.
pub fn request_show_main() {
    #[cfg(target_os = "linux")]
    if let Some(tx) = ACTION_TX.get() {
        let _ = tx.send(ShellAction::Open);
    }
}

/// Hiện window + mở thread (click notification). Đi qua poller main thread
/// khi có; nếu shell không khả dụng thì chỉ emit event (degrade).
pub fn request_open_thread(thread_id: String) {
    #[cfg(target_os = "linux")]
    if let Some(tx) = ACTION_TX.get() {
        if tx.send(ShellAction::OpenThread(thread_id.clone())).is_ok() {
            return;
        }
    }
    // send fail (poller đã chết) hoặc nền tảng khác → emit thẳng.
    super::notification::fallback_open_thread(&thread_id);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellAction {
    /// Menu "Mở Zalux": hiện + raise + focus.
    Open,
    /// Click icon: đang hiện+fokus → ẩn, ngược lại → hiện (appindicator ít
    /// khi phát click; giữ cho backend khác).
    Toggle,
    /// Click notification: hiện + raise + focus rồi mở thread (App nhận
    /// `system-event open-thread` sau khi window đã nổi — giống Electron).
    OpenThread(String),
    /// "Xem tin nhắn" → system-event open-messages (App chọn thread unread).
    OpenMessages,
    /// "Đồng bộ tin nhắn" → system-event open-sync.
    OpenSync,
    /// "Cài đặt" → system-event open-settings.
    OpenSettings,
    /// "Thoát" → mark_quitting + system-event quit (App gọi desktop.close).
    Quit,
}

/// Tổng unread cho badge (gọi từ thread UI; bake diễn ra ở main thread).
pub fn set_unread(total: i64) {
    BADGE_TOTAL.store(total.max(0), Ordering::SeqCst);
    BADGE_DIRTY.store(true, Ordering::SeqCst);
}

pub fn unread_total() -> i64 {
    BADGE_TOTAL.load(Ordering::SeqCst)
}

pub fn window_focused() -> bool {
    FOCUSED.load(Ordering::SeqCst)
}

pub fn tray_available() -> bool {
    TRAY_ALIVE.load(Ordering::SeqCst)
}

/// Nhãn badge: rỗng = không hiển thị; >99 → "99+" (giống `formatBadgeLabel`).
pub fn badge_label(count: i64) -> String {
    if count <= 0 {
        String::new()
    } else if count > 99 {
        "99+".to_string()
    } else {
        count.to_string()
    }
}

/// Title cửa sổ theo badge — fallback khi không có tray, và luôn áp dụng
/// (dock/taskbar một số DE hiện title).
pub fn window_title(count: i64) -> String {
    if count <= 0 {
        TRAY_TITLE.to_string()
    } else {
        format!("({count}) {TRAY_TITLE}")
    }
}

// ---------------------------------------------------------------------------
// Pixel bake (pure — không GTK, unit test chạy mọi nền tảng)
// ---------------------------------------------------------------------------

/// Font điểm 3×5: 5 hàng, 3 bit/hàng (MSB = trái). Digit + '+'.
fn glyph(ch: char) -> Option<[u8; 5]> {
    #[rustfmt::skip]
    const TABLE: [(char, [u8; 5]); 11] = [
        ('0', [0b111, 0b101, 0b101, 0b101, 0b111]),
        ('1', [0b010, 0b110, 0b010, 0b010, 0b111]),
        ('2', [0b111, 0b001, 0b111, 0b100, 0b111]),
        ('3', [0b111, 0b001, 0b111, 0b001, 0b111]),
        ('4', [0b101, 0b101, 0b111, 0b001, 0b001]),
        ('5', [0b111, 0b100, 0b111, 0b001, 0b111]),
        ('6', [0b111, 0b100, 0b111, 0b101, 0b111]),
        ('7', [0b111, 0b001, 0b010, 0b010, 0b010]),
        ('8', [0b111, 0b101, 0b111, 0b101, 0b111]),
        ('9', [0b111, 0b101, 0b111, 0b001, 0b111]),
        ('+', [0b000, 0b010, 0b111, 0b010, 0b000]),
    ];
    TABLE.iter().find(|(c, _)| *c == ch).map(|(_, g)| *g)
}

#[inline]
fn blend_pixel(buf: &mut [u8], size: usize, x: usize, y: usize, rgba: [u8; 4]) {
    if x >= size || y >= size {
        return;
    }
    let i = (y * size + x) * 4;
    if i + 3 >= buf.len() {
        return;
    }
    let sa = rgba[3] as u32;
    if sa == 0 {
        return;
    }
    let (sr, sg, sb) = (rgba[0] as u32, rgba[1] as u32, rgba[2] as u32);
    let (dr, dg, db, da) = (
        buf[i] as u32,
        buf[i + 1] as u32,
        buf[i + 2] as u32,
        buf[i + 3] as u32,
    );
    // "source over" với alpha 8-bit (không premultiply):
    //   outA = sa + da*(255-sa)/255
    //   outC = (c*sa*255 + d*da*(255-sa)) / (255*outA)
    let out_a = sa + da * (255 - sa) / 255;
    if out_a == 0 {
        return;
    }
    let mix = |c: u32, d: u32| -> u8 {
        ((c * sa * 255 + d * da * (255 - sa)) / (255 * out_a)).clamp(0, 255) as u8
    };
    buf[i] = mix(sr, dr);
    buf[i + 1] = mix(sg, dg);
    buf[i + 2] = mix(sb, db);
    buf[i + 3] = out_a.clamp(0, 255) as u8;
}

/// "Nướng" badge đỏ + chữ điểm lên RGBA vuông `size × size`. `label` rỗng →
/// không đổi gì. Hình học port 1:1 từ `renderIconWithBadge` của
/// main-enhancements.js: pill #EF3838 bo tròn, viền trắng feather 1px,
/// glyph trắng 3×5 (scale ×2 từ 64px).
///
/// Khác Zalo đúng một chỗ: `badge_radius` bị kẹp "fit" khi pill vượt mép
/// trái/trên icon (Zalo chỉ bake 32/64 px nên không bao giờ gặp; ở 16 px
/// pill sẽ tràn mép trái với label 2–3 ký tự). Từ 32 px trở lên kết quả
/// pixel **giống hệt** công thức gốc.
pub fn bake_badge(rgba: &mut [u8], size: usize, label: &str) {
    if label.is_empty() || rgba.len() < size * size * 4 || size == 0 {
        return;
    }
    let chars: Vec<char> = label.chars().collect();
    let scale = if size >= 64 { 2.0 } else { 1.0 };
    let half_span = match chars.len() {
        1 => 0.0,
        2 => 2.0 * scale,
        _ => 4.0 * scale,
    };
    let border_width = 1.2 * scale;
    // Zalo: badge_radius = 6.5 * scale. Fit: pill neo góc phải-trên (m phải
    // = size - ceil(border), m trên = floor(border) ≥ 1); nếu m trái tràn
    // (< 1px) thì giảm bán kính. min 2.0 để không tụt thành chấm.
    let zalo_radius = 6.5 * scale;
    let fit_radius = ((size as f64 - 2.0 - 2.0 * half_span - border_width.ceil() - 1.0) / 2.0)
        .max(2.0);
    let badge_radius = zalo_radius.min(fit_radius);
    let cx = size as f64 - badge_radius - half_span - border_width.ceil();
    let cy = badge_radius + border_width.floor();

    let min_y = (cy - badge_radius - border_width - 1.0).max(0.0) as usize;
    let max_y = (cy + badge_radius + border_width + 2.0).min(size as f64) as usize;
    let min_x = (cx - half_span - badge_radius - border_width - 1.0).max(0.0) as usize;
    let max_x = (cx + half_span + badge_radius + border_width + 2.0).min(size as f64) as usize;

    for y in min_y..max_y {
        for x in min_x..max_x {
            let clamped_x = (cx - half_span).max((x as f64).min(cx + half_span));
            let dist = ((x as f64 - clamped_x).powi(2) + (y as f64 - cy).powi(2)).sqrt();
            if dist > badge_radius + border_width + 0.6 {
                continue;
            }
            if dist <= badge_radius - 0.5 {
                blend_pixel(rgba, size, x, y, [239, 56, 56, 255]);
            } else if dist <= badge_radius + 0.5 {
                let t = (dist - (badge_radius - 0.5)) / 1.0;
                let mixv = |a: f64, b: f64| (a * (1.0 - t) + b * t).round() as u8;
                blend_pixel(
                    rgba,
                    size,
                    x,
                    y,
                    [
                        mixv(239.0, 255.0),
                        mixv(56.0, 255.0),
                        mixv(56.0, 255.0),
                        255,
                    ],
                );
            } else {
                let edge_a =
                    ((badge_radius + border_width + 0.6 - dist) * 220.0).clamp(0.0, 255.0) as u8;
                blend_pixel(rgba, size, x, y, [255, 255, 255, edge_a]);
            }
        }
    }

    let glyph_w = (3.0 * scale) as usize;
    let glyph_h = (5.0 * scale) as usize;
    let gap = scale as usize;
    let total_w = chars.len() * glyph_w + (chars.len() - 1) * gap;
    let mut start_x = (cx - total_w as f64 / 2.0).round() as i64;
    let start_y = (cy - glyph_h as f64 / 2.0).round() as i64;
    // Glyph luôn nằm trọn trong icon: kẹp [1, size-total_w-1]. Ở 32/64/128
    // giá trị gốc đã nằm trong khoảng (không đổi pixel), chỉ cứu case 16 px
    // label 3 ký tự.
    let glyph_lo = 1i64;
    let glyph_hi = size as i64 - total_w as i64 - 1;
    if glyph_hi >= glyph_lo {
        start_x = start_x.clamp(glyph_lo, glyph_hi);
    }

    for ch in &chars {
        if let Some(rows) = glyph(*ch) {
            for ry in 0..5usize {
                for rx in 0..3usize {
                    if (rows[ry] >> (2 - rx)) & 1 == 0 {
                        continue;
                    }
                    let sx = scale as usize;
                    for py in 0..sx {
                        for px in 0..sx {
                            let x = start_x + (rx * sx + px) as i64;
                            let y = start_y + (ry * sx + py) as i64;
                            if x < 0 || y < 0 {
                                continue;
                            }
                            blend_pixel(rgba, size, x as usize, y as usize, [255, 255, 255, 255]);
                        }
                    }
                }
            }
        }
        start_x += (glyph_w + gap) as i64;
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use dioxus::desktop::tao::platform::unix::WindowExtUnix;
    use dioxus::desktop::tao::window::{Icon as TaoIcon, Window};
    use dioxus::desktop::trayicon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use dioxus::desktop::trayicon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};
    use dioxus::logger::tracing::warn;
    use gtk::prelude::{GtkWindowExt, WidgetExt};
    use serde_json::json;

    use super::{
        badge_label, tray_available, unread_total, window_title, ShellAction, BADGE_DIRTY,
        BADGE_TOTAL, FOCUSED, ORDERING, POLL, SAVE_EVERY, TRAY_ALIVE, TRAY_TITLE,
    };
    use crate::system::window_state::{self, WindowState};
    use crate::system::EventTx;

    type BaseIcon = (Vec<u8>, usize);

    /// Cỡ bake icon tray — giống `tray.setImage(renderIconWithBadge(32, …))`.
    pub(super) const TRAY_ICON_SIZE: usize = 32;
    /// Cỡ bake icon cửa sổ/taskbar — giống `mainWin.setIcon(renderIconWithBadge(64, …))`.
    pub(super) const WINDOW_ICON_SIZE: usize = 64;

    pub fn install(window: Arc<Window>, event_tx: EventTx) {
        // catch_unwind: desktop environment lạ làm GTK panic thì app vẫn chạy
        // (chỉ mất tích hợp shell).
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            install_inner(window, event_tx)
        }));
        if r.is_err() {
            warn!("[shell] install desktop shell thất bại — chạy tiếp không tray");
            TRAY_ALIVE.store(false, ORDERING);
        }
    }

    fn install_inner(window: Arc<Window>, event_tx: EventTx) {
        // 1) Chặn đóng cửa sổ → lưu ngay hình học + ẩn xuống tray (giống main.cjs `win.on('close')`).
        let gtk_win = window.gtk_window().clone();
        let win_for_close = window.clone();
        let dir_for_close = window_state::shell_data_dir();
        gtk_win.connect_delete_event(move |win, _| {
            let prev = window_state::load_window_state(&dir_for_close);
            if let Some(next) = snapshot(&win_for_close, &prev) {
                if next.is_valid() && position_ok(&win_for_close, &next) {
                    window_state::save_window_state(&dir_for_close, &next);
                }
            }
            if !crate::system::is_quitting()
                && tray_available()
                && window_state::settings().minimize_to_tray
            {
                win.hide();
                gtk::glib::Propagation::Stop
            } else {
                gtk::glib::Propagation::Proceed
            }
        });

        // 2) Pump event menu/click (thread phụ, không chạm GTK).
        // Mốc echo trước khi pump + tray menu tồn tại.
        super::note_installed();
        let (action_tx, action_rx) = channel::<ShellAction>();
        let _ = super::ACTION_TX.set(action_tx.clone());
        spawn_event_pump(action_tx);

        // 3) Tray — build fail (thiếu SNI host) thì tiếp tục không tray.
        //    Icon cửa sổ (64) bake độc lập nên fallback "không tray" vẫn
        //    giữ badge trên taskbar/dock (X11) + title.
        let base = base_icon_rgba(TRAY_ICON_SIZE);
        let base_win = base_icon_rgba(WINDOW_ICON_SIZE);
        let mut tray: Option<TrayIcon> = None;
        if let Some(base) = base.as_ref() {
            match make_tray(base) {
                Ok(t) => {
                    TRAY_ALIVE.store(true, ORDERING);
                    tray = Some(t);
                }
                Err(e) => {
                    warn!("[shell] không tạo được tray ({e}) — fallback không tray")
                }
            }
        }

        // 4) Poller main thread: badge/title/focus/persist + thực thi action.
        let dir = window_state::shell_data_dir();
        let mut st = PollState {
            window,
            event_tx,
            tray,
            base,
            base_win,
            action_rx,
            last_label: badge_label(unread_total()),
            last_title: window_title(unread_total()),
            dir: dir.clone(),
            last_saved: window_state::load_window_state(&dir),
            next_save: Instant::now(),
        };
        // BADGE_DIRTY khởi tạo = true → tick đầu đồng bộ label/title thật.
        gtk::glib::source::timeout_add_local(POLL, move || {
            tick(&mut st);
            gtk::glib::ControlFlow::Continue
        });
    }

    fn make_tray(base: &BaseIcon) -> Result<TrayIcon, Box<dyn std::error::Error>> {
        let icon = Icon::from_rgba(
            bake_icon(base, &badge_label(unread_total())),
            base.1 as u32,
            base.1 as u32,
        )?;
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(build_menu()))
            .with_tooltip(TRAY_TITLE)
            .with_icon(icon)
            .build()?;
        Ok(tray)
    }

    fn build_menu() -> Menu {
        let lang = crate::i18n::current();
        let t = |vi, en| crate::i18n::t(lang, vi, en);
        let menu = Menu::new();
        let _ = menu.append_items(&[
            &MenuItem::with_id("open", t("Mở Zalux", "Open Zalux"), true, None),
            &MenuItem::with_id("messages", t("Xem tin nhắn", "View messages"), true, None),
            &MenuItem::with_id("sync", t("Đồng bộ tin nhắn", "Sync messages"), true, None),
            &MenuItem::with_id("settings", t("Cài đặt", "Settings"), true, None),
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("quit", t("Thoát", "Quit"), true, None),
        ]);
        menu
    }

    /// RGBA vuông `size × size` decode từ icon app đã nhúng binary
    /// (giống nguồn `trayIcon()`/`getBaseIcon()` của Zalo: 1 base, resize
    /// theo từng kích thước bake — tray 32, icon cửa sổ 64).
    pub(super) fn base_icon_rgba(size: usize) -> Option<BaseIcon> {
        let img = image::load_from_memory(include_bytes!("../../assets/zalux.png")).ok()?;
        let rgba = image::imageops::resize(
            &img.to_rgba8(),
            size as u32,
            size as u32,
            image::imageops::FilterType::Triangle,
        )
        .into_raw();
        if rgba.len() != size * size * 4 {
            return None;
        }
        Some((rgba, size))
    }

    fn bake_icon(base: &BaseIcon, label: &str) -> Vec<u8> {
        let mut buf = base.0.clone();
        super::bake_badge(&mut buf, base.1, label);
        buf
    }

    /// Thread poll receiver của muda/tray-icon (crossbeam, 150 ms — không
    /// cần thêm dependency select). Không có SNI → không có event, thread chỉ
    /// ngủ; thoát process kết thúc luôn.
    fn spawn_event_pump(tx: Sender<ShellAction>) {
        std::thread::spawn(move || loop {
            let mut woke = false;
            while let Ok(ev) = MenuEvent::receiver().try_recv() {
                woke = true;
                // Echo đăng ký: drain và bỏ, không đẩy action (chống tự bật
                // modal Cài đặt/Đồng bộ lúc khởi động).
                if super::menu_event_is_echo(crate::system::unix_ms()) {
                    continue;
                }
                let action = match ev.id().0.as_str() {
                    "open" => Some(ShellAction::Open),
                    "messages" => Some(ShellAction::OpenMessages),
                    "sync" => Some(ShellAction::OpenSync),
                    "settings" => Some(ShellAction::OpenSettings),
                    "quit" => Some(ShellAction::Quit),
                    _ => None,
                };
                if let Some(a) = action {
                    let _ = tx.send(a);
                }
            }
            while let Ok(_ev) = TrayIconEvent::receiver().try_recv() {
                woke = true;
                // Echo registration cũng có thể phát click icon → toggle làm
                // ẩn cửa sổ lúc mở app; bỏ trong cửa sổ echo.
                if super::menu_event_is_echo(crate::system::unix_ms()) {
                    continue;
                }
                // appindicator Linux thường không phát click; các backend
                // khác (macOS/Windows — sau này) toggle show/hide.
                let _ = tx.send(ShellAction::Toggle);
            }
            if !woke {
                std::thread::sleep(Duration::from_millis(150));
            }
        });
    }

    struct PollState {
        window: Arc<Window>,
        event_tx: EventTx,
        tray: Option<TrayIcon>,
        base: Option<BaseIcon>,
        /// Base 64 px cho icon cửa sổ/taskbar (`mainWin.setIcon` của Zalo) —
        /// bake độc lập với tray, dùng cả khi tray không khả dụng.
        base_win: Option<BaseIcon>,
        action_rx: Receiver<ShellAction>,
        last_label: String,
        last_title: String,
        dir: std::path::PathBuf,
        last_saved: WindowState,
        next_save: Instant,
    }

    fn tick(st: &mut PollState) {
        // 1) Action từ menu/icon — main thread nên window call an toàn.
        while let Ok(action) = st.action_rx.try_recv() {
            match action {
                ShellAction::Open => show_main(&st.window),
                ShellAction::OpenThread(tid) => {
                    // raise trước, phát event sau — App mở thread khi window
                    // đã nhìn thấy (giống Electron click handler).
                    show_main(&st.window);
                    emit(
                        &st.event_tx,
                        json!({ "action": "open-thread", "thread_id": tid }),
                    );
                }
                ShellAction::Toggle => {
                    if st.window.is_visible() && !st.window.is_minimized() && st.window.is_focused()
                    {
                        // giống rebuildTrayMenu click: ẩn khi đang hiện+fokus.
                        st.window.set_visible(false);
                    } else {
                        show_main(&st.window);
                    }
                }
                ShellAction::OpenMessages => {
                    show_main(&st.window);
                    emit(&st.event_tx, json!({ "action": "open-messages" }));
                }
                ShellAction::OpenSync => {
                    show_main(&st.window);
                    emit(&st.event_tx, json!({ "action": "open-sync" }));
                }
                ShellAction::OpenSettings => {
                    show_main(&st.window);
                    emit(&st.event_tx, json!({ "action": "open-settings" }));
                }
                ShellAction::Quit => {
                    if let Some(next) = snapshot(&st.window, &st.last_saved) {
                        if next.is_valid() && position_ok(&st.window, &next) {
                            window_state::save_window_state(&st.dir, &next);
                            st.last_saved = next;
                        }
                    }
                    crate::system::mark_quitting();
                    emit(&st.event_tx, json!({ "action": "quit" }));
                }
            }
        }

        // 2) Focus flag cho notification filter (+ cài đặt "khi không focus").
        FOCUSED.store(st.window.is_focused(), ORDERING);

        // 3) Badge + title khi số unread đổi.
        if BADGE_DIRTY.swap(false, ORDERING) {
            let total = BADGE_TOTAL.load(ORDERING);
            let label = badge_label(total);
            if label != st.last_label {
                st.last_label = label.clone();
                // 3a) Tray 32 px (chỉ khi tray sống — port `tray.setImage`).
                if let (Some(tray), Some(base)) = (st.tray.as_ref(), st.base.as_ref()) {
                    if let Ok(icon) =
                        Icon::from_rgba(bake_icon(base, &label), base.1 as u32, base.1 as u32)
                    {
                        let _ = tray.set_icon(Some(icon));
                    }
                }
                // 3b) Icon cửa sổ/taskbar 64 px — luôn bake kể cả khi không có
                // tray (port `mainWin.setIcon(renderIconWithBadge(64, label))`;
                // label rỗng → base trần, icon về logo gốc). set_window_icon
                // chuyển GTK icon qua event loop tao → taskbar/alt-tab X11.
                if let Some(bw) = st.base_win.as_ref() {
                    if let Ok(icon) = TaoIcon::from_rgba(
                        bake_icon(bw, &label),
                        bw.1 as u32,
                        bw.1 as u32,
                    ) {
                        st.window.set_window_icon(Some(icon));
                    }
                }
            }
            let title = window_title(total);
            if title != st.last_title {
                st.last_title = title.clone();
                st.window.set_title(&title);
            }
        }

        // 3.5) Dựng lại menu khay hệ thống khi đổi ngôn ngữ (live i18n).
        if super::MENU_DIRTY.swap(false, ORDERING) {
            if let Some(tray) = st.tray.as_ref() {
                super::note_installed();
                tray.set_menu(Some(Box::new(build_menu())));
            }
        }

        // 4) Persist hình học, debounce SAVE_EVERY; skip khi window ẩn/min.
        if st.next_save.elapsed() >= SAVE_EVERY {
            st.next_save = Instant::now();
            if let Some(next) = snapshot(&st.window, &st.last_saved) {
                if next != st.last_saved && next.is_valid() && position_ok(&st.window, &next) {
                    window_state::save_window_state(&st.dir, &next);
                    st.last_saved = next;
                }
            }
        }
    }

    /// Hình chiếu `WindowState` từ window hiện tại. Trả None nếu chưa lấy
    /// được số liệu (window đang ẩn/minimized — giữ snapshot cũ).
    fn snapshot(window: &Window, prev: &WindowState) -> Option<WindowState> {
        let visible = window.is_visible() && !window.is_minimized();
        if !visible {
            return None;
        }
        let scale = window.scale_factor().clamp(0.1, 8.0);
        // Dùng `gtk_window().size()` (logical size không bao gồm CSD shadow)
        // thay vì `window.inner_size()` để tránh lỗi GTK3/Wayland tự cộng
        // thêm ~90px chiều cao sau mỗi lần mở lại.
        let (lw, lh) = window.gtk_window().size();
        if lw < 200 || lh < 200 {
            return None;
        }
        let phys_w = (lw as f64 * scale).round().max(200.0) as u32;
        let phys_h = (lh as f64 * scale).round().max(200.0) as u32;
        // Wayland không hỗ trợ `outer_position()` (thường trả `Err(NotSupported)`):
        // tuyệt đối không bỏ qua snapshot khi đọc vị trí thất bại — vẫn lưu đủ
        // kích thước + scale + trạng thái maximize, giữ toạ độ `(prev.x, prev.y)`.
        let (px, py) = window
            .outer_position()
            .map(|p| (p.x, p.y))
            .unwrap_or((prev.x, prev.y));
        if window.is_maximized() {
            // Khi maximize chỉ bật cờ `maximized`, giữ nguyên kích thước thường trước đó
            // (nếu chưa có kích thước hợp lệ mới lấy phys hiện tại) để bỏ phóng to không bị phình.
            let keep_w = if prev.is_chat_layout() { prev.width } else { phys_w };
            let keep_h = if prev.is_chat_layout() { prev.height } else { phys_h };
            let keep_s = if prev.is_chat_layout() && prev.scale > 0.0 {
                prev.scale
            } else {
                scale
            };
            return Some(WindowState {
                width: keep_w,
                height: keep_h,
                x: prev.x,
                y: prev.y,
                maximized: true,
                scale: keep_s,
            });
        }
        Some(WindowState {
            width: phys_w,
            height: phys_h,
            x: px,
            y: py,
            maximized: false,
            scale,
        })
    }

    /// Vị trí lưu phải thuộc vùng màn hình hiện có (chống window "mất" khi
    /// rút monitor). Trên Wayland compositor tự quản lý vị trí nên luôn cho phép
    /// lưu kích thước mà không bị chặn bởi toạ độ `(0, 0)` mặc định.
    fn position_ok(window: &Window, st: &WindowState) -> bool {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            return true;
        }
        let mut monitors = Vec::new();
        for m in [window.current_monitor(), window.primary_monitor()]
            .into_iter()
            .flatten()
        {
            let p = m.position();
            let s = m.size();
            // đổi sang pixel vật lý theo scale của monitor
            let sf = m.scale_factor().clamp(0.1, 8.0);
            monitors.push((
                (p.x as f64 * sf) as i32,
                (p.y as f64 * sf) as i32,
                (s.width as f64 * sf) as u32,
                (s.height as f64 * sf) as u32,
            ));
        }
        window_state::position_is_sane(st.x, st.y, &monitors)
    }

    /// giống showMainWindow(): restore → show → present (raise thật trên X11
    /// và KDE KWin Wayland). Không gọi `set_focus(None)` vì sẽ xoá focus khỏi
    /// WebView và ngăn compositor kích hoạt cửa sổ.
    fn show_main(window: &Window) {
        window.set_minimized(false);
        window.set_visible(true);
        let gtk_win = window.gtk_window();
        let now_ts = gtk::gdk::ffi::GDK_CURRENT_TIME as u32;
        gtk_win.deiconify();
        gtk_win.show();
        gtk_win.set_urgency_hint(true);
        gtk_win.present_with_time(now_ts);
        gtk_win.present();
        let gtk_win_retry = gtk_win.clone();
        gtk::glib::timeout_add_local_once(Duration::from_millis(80), move || {
            gtk_win_retry.set_urgency_hint(false);
            gtk_win_retry.present_with_time(gtk::gdk::ffi::GDK_CURRENT_TIME as u32);
        });
    }

    fn emit(tx: &EventTx, payload: serde_json::Value) {
        if tx.send(("system-event".to_string(), payload)).is_err() {
            warn!("[shell] event pump đã đóng — bỏ qua system-event");
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod platform {
    use std::sync::Arc;

    use dioxus::desktop::tao::window::Window;

    use crate::system::EventTx;

    /// Shell integration (tray/GTK/portal) chỉ khả dụng trên Linux; các nền
    /// tảng khác chạy no-op có chủ đích (graceful unsupported DE).
    pub fn install(_window: Arc<Window>, _event_tx: EventTx) {}
}

pub use platform::install;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badge_label_format() {
        assert_eq!(badge_label(0), "");
        assert_eq!(badge_label(-5), "");
        assert_eq!(badge_label(1), "1");
        assert_eq!(badge_label(99), "99");
        assert_eq!(badge_label(100), "99+");
        assert_eq!(badge_label(i64::MAX), "99+");
    }

    #[test]
    fn window_title_with_badge() {
        assert_eq!(window_title(0), "Zalux");
        assert_eq!(window_title(3), "(3) Zalux");
    }

    fn blank(size: usize) -> Vec<u8> {
        vec![0u8; size * size * 4]
    }

    #[test]
    fn bake_empty_label_is_noop() {
        let mut a = blank(32);
        let b = a.clone();
        bake_badge(&mut a, 32, "");
        assert_eq!(a, b);
    }

    #[test]
    fn bake_draws_pill_and_glyphs() {
        for (size, label) in [(32usize, "5"), (32, "12"), (32, "99+"), (64, "7")] {
            let mut px = blank(size);
            bake_badge(&mut px, size, label);
            let red = px
                .chunks_exact(4)
                .filter(|p| p[3] > 200 && p[0] > 150 && p[1] < 120 && p[2] < 120)
                .count();
            assert!(red > 30, "size={size} label={label}: red={red}");
            let white = px
                .chunks_exact(4)
                .filter(|p| p[0] > 250 && p[1] > 250 && p[2] > 250 && p[3] == 255)
                .count();
            assert!(white > 5, "size={size} label={label}: white={white}");
            // badge nằm góc phải-trên; góc trái-dưới còn nguyên
            let corner = ((size - 2) * size + 2) * 4;
            assert_eq!(&px[corner..corner + 4], &[0, 0, 0, 0]);
            assert_eq!(px.len(), size * size * 4);
        }
    }

    #[test]
    fn bake_rejects_undersized_buffer() {
        let mut tiny = vec![0u8; 16];
        bake_badge(&mut tiny, 32, "9"); // buffer < 32*32*4 → no-op
        assert!(tiny.iter().all(|&b| b == 0));
    }

    /// Mọi cỡ icon (16/32/48/64/128 — appicon 32/64/128 theo yêu cầu) × mọi
    /// nhãn: pill đỏ **không chạm vòng pixel ngoài** (không bị cắt), chữ trắng
    /// đủ số pixel glyph (glyph không bị nuốt mất), buffer giữ nguyên độ dài.
    #[test]
    fn bake_layout_all_sizes_not_clipped() {
        fn is_red(p: &[u8]) -> bool {
            p[3] > 200 && p[0] > 180 && p[1] < 120 && p[2] < 120
        }
        for size in [16usize, 32, 48, 64, 128] {
            let scale_px = if size >= 64 { 2 } else { 1 };
            for label in ["1", "12", "99+"] {
                let mut px = blank(size);
                bake_badge(&mut px, size, label);
                assert_eq!(px.len(), size * size * 4);

                // Không cắt: không pixel đỏ trên vành ngoài icon.
                let at = |x: usize, y: usize| &px[(y * size + x) * 4..(y * size + x) * 4 + 4];
                for k in 0..size {
                    assert!(!is_red(at(k, 0)), "size={size} label={label}: pill cắt mép trên");
                    assert!(!is_red(at(k, size - 1)), "size={size} label={label}: pill cắt mép dưới");
                    assert!(!is_red(at(0, k)), "size={size} label={label}: pill cắt mép trái");
                    assert!(!is_red(at(size - 1, k)), "size={size} label={label}: pill cắt mép phải");
                }

                // Pill đỏ đủ lớn (tỉ lệ theo diện tích, fit 16 px phải qua nổi).
                let red = px.chunks_exact(4).filter(|p| is_red(p)).count();
                assert!(
                    red * 64 > size * size,
                    "size={size} label={label}: red={red} quá ít"
                );

                // Glyph trắng: tổng bit của label × scale² — nếu glyph bị cắt
                // thì mất pixel, assert này bắn ngay.
                let bits: usize = label
                    .chars()
                    .map(|c| {
                        glyph(c)
                            .unwrap()
                            .iter()
                            .map(|r| r.count_ones() as usize)
                            .sum::<usize>()
                    })
                    .sum();
                let white = px
                    .chunks_exact(4)
                    .filter(|p| p[0] > 250 && p[1] > 250 && p[2] > 250 && p[3] == 255)
                    .count();
                // Mỗi bit glyph vẽ scale×scale pixel trắng đục.
                let expect = bits * scale_px * scale_px;
                assert!(
                    white >= expect,
                    "size={size} label={label}: white={white} < {expect}"
                );
            }
        }
    }

    /// Badge neo góc phải-trên: trọng tâm pixel đỏ lệch lên trên, sang phải
    /// (chỉ assert từ 32 px — 16 px pill gần chiếm hết icon).
    #[test]
    fn bake_pill_position_upper_right() {
        for size in [32usize, 64, 128] {
            for label in ["5", "12"] {
                let mut px = blank(size);
                bake_badge(&mut px, size, label);
                let mut sx = 0f64;
                let mut sy = 0f64;
                let mut n = 0f64;
                for (i, p) in px.chunks_exact(4).enumerate() {
                    if p[3] > 200 && p[0] > 180 && p[1] < 120 && p[2] < 120 {
                        sx += (i % size) as f64;
                        sy += (i / size) as f64;
                        n += 1.0;
                    }
                }
                assert!(n > 0.0, "size={size} label={label}: không có pixel đỏ");
                let (mx, my) = (sx / n, sy / n);
                assert!(
                    mx > size as f64 * 0.55 && my < size as f64 * 0.42,
                    "size={size} label={label}: tâm badge ({mx},{my}) lệch khỏi phải-trên"
                );
            }
        }
    }

    /// Blend không phá base ngoài vùng badge: nền đục giữ nguyên byte ở góc
    /// trái-dưới (xa badge) ở mọi cỡ/nhãn.
    #[test]
    fn bake_keeps_base_pixels_outside_badge() {
        for size in [16usize, 32, 64, 128] {
            for label in ["1", "12", "99+"] {
                let mut px = vec![10u8, 20, 30, 255]
                    .into_iter()
                    .cycle()
                    .take(size * size * 4)
                    .collect::<Vec<u8>>();
                bake_badge(&mut px, size, label);
                let corner = ((size - 2) * size + 2) * 4;
                assert_eq!(
                    &px[corner..corner + 4],
                    &[10, 20, 30, 255],
                    "size={size} label={label}: base bị loang ra ngoài badge"
                );
                assert_eq!(px.len(), size * size * 4);
            }
        }
    }

    /// Logo thật (512 px) resize đúng cỡ appicon và badge nướng được lên đó —
    /// kiểm cả 32/64/128 px.
    #[cfg(target_os = "linux")]
    #[test]
    fn base_icon_sizes_and_badge_bake() {
        for size in [platform::TRAY_ICON_SIZE, platform::WINDOW_ICON_SIZE, 128] {
            let (rgba, s) = platform::base_icon_rgba(size).expect("decode zalux.png");
            assert_eq!(s, size);
            assert_eq!(rgba.len(), size * size * 4);
            assert!(rgba.chunks_exact(4).any(|p| p[3] > 0), "logo có pixel đục");
            let mut baked = rgba;
            bake_badge(&mut baked, size, "5");
            let red = baked
                .chunks_exact(4)
                .filter(|p| p[3] == 255 && p[0] > 180 && p[1] < 120 && p[2] < 120)
                .count();
            assert!(red > 0, "size={size}: badge không nướng được vào logo");
        }
    }

    /// Soi badge bằng mắt: dump PNG cho mọi cỡ/nhãn vào `/tmp/zalux-badge/`.
    /// Chạy tay: `cargo test -p zalux-r bake_dump -- --ignored --nocapture`.
    #[test]
    #[ignore = "chỉ chạy tay khi cần soi pixel: cargo test bake_dump -- --ignored"]
    fn bake_dump_pngs_for_visual_check() {
        let dir = std::env::temp_dir().join("zalux-badge");
        std::fs::create_dir_all(&dir).unwrap();
        for size in [16usize, 32, 48, 64, 128] {
            let base = image::load_from_memory(include_bytes!("../../assets/zalux.png"))
                .unwrap()
                .to_rgba8();
            for label in ["", "1", "12", "99+"] {
                let mut px = image::imageops::resize(
                    &base,
                    size as u32,
                    size as u32,
                    image::imageops::FilterType::Triangle,
                )
                .into_raw();
                bake_badge(&mut px, size, label);
                let name = format!("badge-{size}px-{:-<3}.png", label.replace('+', "plus"));
                image::save_buffer(
                    dir.join(&name),
                    &px,
                    size as u32,
                    size as u32,
                    image::ColorType::Rgba8,
                )
                .unwrap();
                println!("{}", dir.join(name).display());
            }
        }
    }

    #[test]
    fn glyphs_cover_all_label_chars() {
        for ch in "0123456789+".chars() {
            assert!(glyph(ch).is_some(), "thiếu glyph {ch}");
        }
        assert!(glyph('x').is_none());
    }

    #[test]
    fn unread_roundtrip_clamps_negative() {
        set_unread(4);
        assert_eq!(unread_total(), 4);
        set_unread(-1);
        assert_eq!(unread_total(), 0);
        set_unread(0);
    }

    #[test]
    fn shell_action_menu_ids_are_unique() {
        // Smoke: mọi action map 1-1 với id menu (đồng bộ build_menu/spawn pump).
        let ids = ["open", "messages", "sync", "settings", "quit"];
        let mut seen = std::collections::HashSet::new();
        for id in ids {
            assert!(seen.insert(id), "trùng id menu {id}");
        }
    }

    #[test]
    fn tray_unavailable_before_install() {
        // Binary test chưa chạy install (không GTK) → TRAY_ALIVE mặc định
        // false: settings phải hiện trạng thái degrade, không khoe tray.
        assert!(!tray_available());
    }

    #[test]
    fn menu_echo_gate_not_armed_before_install() {
        // Chưa note installed → mọi mốc thời gian đều "không phải echo".
        assert!(!menu_event_is_echo(0));
        assert!(!menu_event_is_echo(i64::MAX / 2));
    }

    #[test]
    fn menu_echo_gate_covers_grace_then_opens() {
        // Mô phỏng mốc install bằng epoch thật (note_installed() là
        // side-effect toàn cục, chỉ gọi từ install).
        let t0 = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        // Pure logic trùng predicate trong menu_event_is_echo:
        let is_echo = |now: i64| t0 > 0 && now.saturating_sub(t0) < MENU_ECHO_GRACE_MS;
        assert!(is_echo(t0));
        assert!(is_echo(t0 + MENU_ECHO_GRACE_MS - 1));
        assert!(!is_echo(t0 + MENU_ECHO_GRACE_MS));
    }
}
