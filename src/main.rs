#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

mod api;
mod emoji_shortcode;
mod i18n;
mod reaction;
mod selftest;
mod system;
mod ui;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use serde_json::{json, Value};

const CSS: &str = include_str!("../assets/app.css");
const RICH_CSS: &str = include_str!("../assets/rich.css");

fn main() {
    // Chế độ kiểm tra API liên tục không cần mở GUI (`--api-check` / `--api-watch [giây]`
    // hoặc `ZALUX_API_CHECK=1` / `ZALUX_API_WATCH=60`).
    if let Some(watch_secs) = selftest::cli_api_check_mode() {
        let code = selftest::run_headless_api_check(watch_secs);
        std::process::exit(code);
    }

    // Khống chế glibc C arenas cho các thư viện C (`libsqlite3`, `gtk3`, `Mesa`, `gdk_pixbuf`)
    // vốn không đi qua `#[global_allocator]` của Rust. Phải gọi sớm trước khi spawn thread.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        extern "C" {
            fn mallopt(param: std::ffi::c_int, value: std::ffi::c_int) -> std::ffi::c_int;
        }
        // M_ARENA_MAX = -8: giới hạn tối đa 2 arena glibc thay vì 14+ arena 64MB trên Tokio pool.
        let _ = mallopt(-8, 2);
        // M_MMAP_THRESHOLD = -3: khối >= 128 KiB dùng mmap để giải phóng thẳng về OS.
        let _ = mallopt(-3, 131_072);
    }

    // Để KDE/GNOME/Wayland tự áp dụng theme & bo góc cửa sổ chuẩn hệ thống
    // (không ép `GTK_CSD=0` làm vỡ `window-decorations-gtk-module` trên KDE Plasma Wayland).
    // Chuẩn đa nền tảng: ưu tiên native display + DMA-BUF GPU compositing cho mọi
    // driver (Mesa/AMD/Intel/NVIDIA mới). Chỉ hạ cấp khi người dùng chủ động đặt biến.
    if std::env::var("ZALUX_X11")
        .map(|v| matches!(v.trim(), "1" | "true"))
        .unwrap_or(false)
        && std::env::var_os("GDK_BACKEND").is_none()
        && std::env::var_os("DISPLAY").is_some()
    {
        std::env::set_var("GDK_BACKEND", "x11");
    }
    if std::env::var("ZALUX_DISABLE_DMABUF")
        .map(|v| matches!(v.trim(), "1" | "true"))
        .unwrap_or(false)
        && std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none()
    {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
    // Bộ gõ tiếng Việt Linux (`fcitx5` + `ngosen`/`unikey`/`bamboo`): trên Wayland,
    // GTK3 mặc định dùng `text-input-v3` vốn hay trễ surrounding-text khi xoá/bỏ dấu nhanh.
    // Nếu máy đã cài `im-fcitx5.so` và đang dùng fcitx, tự bật `GTK_IM_MODULE=fcitx`
    // (đặt `ZALUX_NATIVE_IM=1` hoặc tự đặt `GTK_IM_MODULE` để ghi đè).
    #[cfg(target_os = "linux")]
    if std::env::var_os("GTK_IM_MODULE").is_none()
        && !std::env::var("ZALUX_NATIVE_IM")
            .map(|v| matches!(v.trim(), "1" | "true"))
            .unwrap_or(false)
    {
        let uses_fcitx = std::env::var("XMODIFIERS")
            .map(|v| v.to_ascii_lowercase().contains("fcitx"))
            .unwrap_or(false);
        let has_fcitx5_im = [
            "/usr/lib64/gtk-3.0/3.0.0/immodules/im-fcitx5.so",
            "/usr/lib/x86_64-linux-gnu/gtk-3.0/3.0.0/immodules/im-fcitx5.so",
            "/usr/lib/gtk-3.0/3.0.0/immodules/im-fcitx5.so",
        ]
        .iter()
        .any(|p| std::path::Path::new(p).exists());
        if uses_fcitx && has_fcitx5_im {
            std::env::set_var("GTK_IM_MODULE", "fcitx");
        }
    }

    // Thanh tiêu đề mặc định hệ thống (SSD trên KDE/KWin/X11 → thanh mỏng & bo góc trên/dưới
    // đúng theme Darkly/Breeze; giữ CSD tự nhiên trên GNOME Wayland). Đặt `ZALUX_SSD=0` để ép CSD.
    if std::env::var("ZALUX_SSD")
        .map(|v| matches!(v.trim(), "0" | "false"))
        .unwrap_or(false)
    {
        // giữ nguyên CSD
    } else if std::env::var_os("GTK_CSD").is_none() {
        let on_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
        let desk = format!(
            "{} {}",
            std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default(),
            std::env::var("XDG_SESSION_DESKTOP").unwrap_or_default()
        )
        .to_ascii_lowercase();
        let desktop_prefers_ssd = !on_wayland
            || ["kde", "plasma", "lxqt", "xfce", "mate", "cinnamon", "sway", "hyprland"]
                .iter()
                .any(|k| desk.contains(k));
        if desktop_prefers_ssd {
            std::env::set_var("GTK_CSD", "0");
        }
    }
    // Mốc boot: system-event mở modal trong grace đầu tiên bị bỏ qua
    // (echo đăng ký menu AppIndicator không được tự bật modal Cài đặt).
    system::note_boot();
    // Tắt cảnh báo lặp nhiều dòng từ `dioxus_signals` (450+ lần/phiên khi spawn_forever đọc signal)
    // gây tốn I/O stderr & giật UI trong bản debug.
    if std::env::var_os("RUST_LOG").is_none() {
        std::env::set_var("RUST_LOG", "info,dioxus_signals=error");
    }
    dioxus::logger::init(dioxus::logger::tracing::Level::INFO).ok();

    // Thiết lập trần bộ nhớ WebKitGTK TRƯỚC khi `LaunchBuilder` tạo `WebContext` / sinh
    // `WebKitWebProcess` (gọi sau khi WebView đã mở sẽ không áp vào tiến trình web chính).
    #[cfg(target_os = "linux")]
    if gtk::init().is_ok() {
        let mut mp = webkit2gtk::MemoryPressureSettings::new();
        mp.set_memory_limit(180);
        // Bắt buộc đặt strict >= conservative trước vì mặc định strict của WebKitGTK thấp hơn 0.65.
        mp.set_strict_threshold(0.85);
        mp.set_conservative_threshold(0.65);
        mp.set_kill_threshold(0.0);
        mp.set_poll_interval(15.0);
        webkit2gtk::WebsiteDataManager::set_memory_pressure_settings(&mut mp);
    }

    let icon = dioxus::desktop::icon_from_memory(include_bytes!("../assets/zalux.png")).ok();

    api::enable_zasset_protocol();

    let boot_win = system::startup_window_plan();
    let cfg = dioxus::desktop::Config::new()
        .with_disable_context_menu(true)
        .with_disable_dma_buf_on_wayland(false)
        .with_background_color(boot_win.bg_rgba)
        .with_custom_protocol("zasset", |_webview_id, request| {
            handle_zasset_request(&request)
        })
        .with_window({
            let mut wb = dioxus::desktop::WindowBuilder::new()
                .with_title("Zalux")
                .with_window_icon(icon)
                .with_inner_size(dioxus::desktop::LogicalSize::new(
                    boot_win.inner_w,
                    boot_win.inner_h,
                ))
                .with_min_inner_size(dioxus::desktop::LogicalSize::new(
                    boot_win.min_w,
                    boot_win.min_h,
                ))
                .with_always_on_top(false);
            if boot_win.maximized && !selftest::is_headless_self_test() {
                wb = wb.with_maximized(true);
            }
            if selftest::is_headless_self_test() {
                wb.with_visible(false)
            } else {
                wb
            }
        })
        .with_menu(None::<dioxus::desktop::muda::Menu>)
        // Giữ nguyên thanh tiêu đề hệ thống (kéo thả, thu nhỏ, phóng to, đóng) trên mọi nền tảng
        // (Wayland/X11/Windows/macOS) và cài desktop shell (tray, badge, âm thanh).
        .with_on_window(|window, _| {
            #[cfg(target_os = "linux")]
            apply_native_system_window_frame(&window);
            system::SystemManager::install(window.clone(), api::events_tx());
        });

    dioxus::LaunchBuilder::desktop().with_cfg(cfg).launch(App);
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DisplayInfo {
    pub hz: u32,
    pub model: String,
    pub scale: i32,
    pub full_hz_unlocked: bool,
}

impl Default for DisplayInfo {
    fn default() -> Self {
        Self {
            hz: 60,
            model: String::new(),
            scale: 1,
            full_hz_unlocked: false,
        }
    }
}

static DISPLAY_INFO: OnceLock<Mutex<DisplayInfo>> = OnceLock::new();

pub(crate) fn display_info() -> DisplayInfo {
    DISPLAY_INFO
        .get_or_init(|| Mutex::new(DisplayInfo::default()))
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn apply_native_system_window_frame(window: &dioxus::desktop::tao::window::Window) {
    use std::ffi::{c_char, c_void};
    use dioxus::desktop::tao::platform::unix::WindowExtUnix;
    use gtk::prelude::*;
    use webkit2gtk::glib::object::ObjectType;

    if std::env::var("ZALUX_SSD")
        .map(|v| matches!(v.trim(), "0" | "false"))
        .unwrap_or(false)
    {
        return;
    }

    extern "C" {
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }
    type PrefersSsdFn = unsafe extern "C" fn(*mut c_void) -> i32;
    type AnnounceSsdFn = unsafe extern "C" fn(*mut c_void);

    let gtk_win = window.gtk_window();
    let display = gtk_win.display();
    if display.type_().name() != "GdkWaylandDisplay" {
        return;
    }

    let sym = |name: &[u8]| -> *mut c_void {
        unsafe { dlsym(std::ptr::null_mut(), name.as_ptr() as *const c_char) }
    };
    let p_prefers = sym(b"gdk_wayland_display_prefers_ssd\0");
    let p_announce = sym(b"gdk_wayland_window_announce_ssd\0");
    if p_prefers.is_null() {
        return;
    }
    let prefers_ssd = unsafe {
        let f: PrefersSsdFn = std::mem::transmute(p_prefers);
        f(display.as_ptr() as *mut c_void) != 0
    };
    if !prefers_ssd {
        return;
    }

    // `tao` trên Wayland luôn ép gắn `WlHeader` (`EventBox` + `GtkHeaderBar` CSD cứng) và `show_all()`.
    // Tại thời điểm `with_on_window`, WebKitGTK CHƯA được tạo nên ta có thể `unrealize()` sạch sẽ,
    // gỡ titlebar CSD cứng qua `set_titlebar(NONE)` và gọi `gdk_wayland_window_announce_ssd`
    // để KWin (Darkly/Breeze...) vẽ khung SSD mỏng + bo góc trên và dưới đúng theme hệ thống.
    let was_visible = gtk_win.is_visible();
    if gtk_win.is_realized() {
        gtk_win.hide();
        gtk_win.unrealize();
    }
    gtk_win.set_titlebar(gtk::Widget::NONE);
    gtk_win.set_decorated(true);

    if !p_announce.is_null() {
        let announce: AnnounceSsdFn = unsafe { std::mem::transmute(p_announce) };
        gtk_win.connect_realize(move |w| {
            if let Some(gdk_win) = w.window() {
                unsafe { announce(gdk_win.as_ptr() as *mut c_void) };
            }
        });
    }

    if was_visible && !selftest::is_headless_self_test() {
        gtk_win.show_all();
    }
    dioxus::logger::tracing::info!(
        "[window] Wayland SSD kích hoạt: đã gỡ WlHeader CSD của tao, dùng khung hệ thống (KWin)"
    );
}

#[cfg(target_os = "linux")]
unsafe fn set_webkit_prefer_60fps(settings: &webkit2gtk::Settings, prefer_60fps: bool) -> bool {
    use std::ffi::{c_char, c_void, CStr};
    use webkit2gtk::glib::object::ObjectType;

    extern "C" {
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }

    type GetAllFeaturesFn = unsafe extern "C" fn() -> *mut c_void;
    type ListLenFn = unsafe extern "C" fn(*mut c_void) -> usize;
    type ListGetFn = unsafe extern "C" fn(*mut c_void, usize) -> *mut c_void;
    type ListUnrefFn = unsafe extern "C" fn(*mut c_void);
    type FeatureIdFn = unsafe extern "C" fn(*mut c_void) -> *const c_char;
    type SetFeatureEnabledFn = unsafe extern "C" fn(*mut c_void, *mut c_void, i32);

    let sym = |name: &[u8]| -> *mut c_void {
        dlsym(std::ptr::null_mut(), name.as_ptr() as *const c_char)
    };
    let p_get_all = sym(b"webkit_settings_get_all_features\0");
    let p_len = sym(b"webkit_feature_list_get_length\0");
    let p_get = sym(b"webkit_feature_list_get\0");
    let p_unref = sym(b"webkit_feature_list_unref\0");
    let p_id = sym(b"webkit_feature_get_identifier\0");
    let p_set = sym(b"webkit_settings_set_feature_enabled\0");
    if p_get_all.is_null()
        || p_len.is_null()
        || p_get.is_null()
        || p_unref.is_null()
        || p_id.is_null()
        || p_set.is_null()
    {
        return false;
    }

    let get_all: GetAllFeaturesFn = std::mem::transmute(p_get_all);
    let list_len: ListLenFn = std::mem::transmute(p_len);
    let list_get: ListGetFn = std::mem::transmute(p_get);
    let list_unref: ListUnrefFn = std::mem::transmute(p_unref);
    let feat_id: FeatureIdFn = std::mem::transmute(p_id);
    let set_enabled: SetFeatureEnabledFn = std::mem::transmute(p_set);

    let list = get_all();
    if list.is_null() {
        return false;
    }
    let mut found = false;
    let n = list_len(list);
    let raw_settings = settings.as_ptr() as *mut c_void;
    for i in 0..n {
        let feat = list_get(list, i);
        if feat.is_null() {
            continue;
        }
        let id_ptr = feat_id(feat);
        if id_ptr.is_null() {
            continue;
        }
        let bytes = CStr::from_ptr(id_ptr).to_bytes();
        if bytes == b"PreferPageRenderingUpdatesNear60FPS" {
            set_enabled(raw_settings, feat, if prefer_60fps { 1 } else { 0 });
            found = true;
        }
    }
    list_unref(list);
    found
}

#[cfg(target_os = "linux")]
fn detect_linux_display(desktop: &dioxus::desktop::DesktopContext) -> (u32, String, i32) {
    use dioxus::desktop::tao::platform::unix::WindowExtUnix;
    use gtk::prelude::*;

    let mut hz = 60u32;
    let mut model = String::new();
    let mut scale = 1i32;

    if let Some(display) = gtk::gdk::Display::default() {
        let gtk_win = desktop.window.gtk_window();
        let monitor = gtk_win
            .window()
            .and_then(|w| display.monitor_at_window(&w))
            .or_else(|| display.primary_monitor())
            .or_else(|| display.monitor(0));
        if let Some(m) = monitor {
            let mhz = m.refresh_rate();
            if mhz > 0 {
                hz = ((mhz as f64) / 1000.0).round().clamp(30.0, 480.0) as u32;
            }
            scale = m.scale_factor().max(1);
            let mfr = m.manufacturer().map(|s| s.to_string()).unwrap_or_default();
            let mdl = m.model().map(|s| s.to_string()).unwrap_or_default();
            model = match (mfr.trim(), mdl.trim()) {
                ("", "") => String::new(),
                ("", b) => b.to_string(),
                (a, "") => a.to_string(),
                (a, b) => format!("{a} {b}"),
            };
        }
    }
    (hz, model, scale)
}

#[cfg(target_os = "linux")]
pub(crate) fn configure_linux_webview_gpu(desktop: &dioxus::desktop::DesktopContext) {
    use dioxus::desktop::tao::platform::unix::WindowExtUnix;
    use dioxus::desktop::wry::WebViewExtUnix;
    use gtk::prelude::WidgetExt;
    use webkit2gtk::{
        HardwareAccelerationPolicy, InputMethodContextExt, SettingsExt, WebViewExt,
    };
    let (hz, model, scale) = detect_linux_display(desktop);
    // Tự động mở khoá theo tần số quét thật của màn hình (chỉ giới hạn 60Hz khi có biến env debug).
    let cap_60fps = std::env::var("ZALUX_CAP_60FPS")
        .ok()
        .map(|v| matches!(v.trim(), "1" | "true"))
        .unwrap_or(false);
    let view = desktop.webview.webview();
    if let Some(ctx) = WebViewExt::context(&view) {
        webkit2gtk::WebContextExt::set_cache_model(&ctx, webkit2gtk::CacheModel::DocumentViewer);
    }
    let mut full_hz_unlocked = false;
    if let Some(settings) = WebViewExt::settings(&view) {
        let disable_dmabuf = std::env::var("ZALUX_DISABLE_DMABUF")
            .map(|v| matches!(v.trim(), "1" | "true"))
            .unwrap_or(false);
        let smooth_scroll = std::env::var("ZALUX_SMOOTH_SCROLL")
            .map(|v| matches!(v.trim(), "1" | "true"))
            .unwrap_or(false);
        // WebKitGTK >= 2.54 deprecate `OnDemand` (đã ánh xạ về `Always`), nên dùng
        // trực tiếp `Always` để tránh warning thừa trên stderr.
        let hw_policy = if disable_dmabuf {
            HardwareAccelerationPolicy::Never
        } else {
            HardwareAccelerationPolicy::Always
        };
        settings.set_hardware_acceleration_policy(hw_policy);
        settings.set_enable_webgl(true);
        settings.set_enable_smooth_scrolling(smooth_scroll);
        if selftest::is_cli_self_test() {
            settings.set_enable_write_console_messages_to_stdout(true);
        }
        // Mở khoá tần số quét thật của màn hình (120Hz/144Hz/165Hz/240Hz):
        // WebKitGTK >= 2.42 mặc định bật PreferPageRenderingUpdatesNear60FPS=true.
        let unlocked = unsafe { set_webkit_prefer_60fps(&settings, cap_60fps) };
        full_hz_unlocked = unlocked && !cap_60fps;
        dioxus::logger::tracing::info!(
            "[gpu] WebKitGTK: hw_accel={}, webgl=true, smooth_scroll={smooth_scroll}, display={hz}Hz ({model} @{scale}x), full_hz_unlocked={full_hz_unlocked}",
            if hw_policy == HardwareAccelerationPolicy::Always { "Always" } else { "Never" }
        );
    }
    if let Ok(mut g) = DISPLAY_INFO
        .get_or_init(|| Mutex::new(DisplayInfo::default()))
        .lock()
    {
        *g = DisplayInfo {
            hz,
            model,
            scale,
            full_hz_unlocked,
        };
    }
    // Khi kéo cửa sổ giữa các màn hình khác DPI (vd: laptop eDP-1 @1.33x ↔ màn ngoài 2K @1x),
    // cập nhật lại thông tin màn hình, kẹp lại nếu vượt workarea màn mới và yêu cầu vẽ lại sạch.
    let gtk_win = desktop.window.gtk_window();
    let view_for_scale = view.clone();
    let desktop_for_scale = desktop.clone();
    gtk_win.connect_scale_factor_notify(move |w| {
        let new_scale = w.scale_factor().max(1);
        if let Ok(mut g) = DISPLAY_INFO
            .get_or_init(|| Mutex::new(DisplayInfo::default()))
            .lock()
        {
            g.scale = new_scale;
        }
        system::clamp_window_to_current_monitor(&desktop_for_scale);
        view_for_scale.queue_draw();
        dioxus::logger::tracing::info!("[gpu] Đổi màn hình: scale-factor -> @{new_scale}x");
    });
    if let Some(im) = view.input_method_context() {
        im.set_enable_preedit(true);
    }
    // (Đã bỏ CSS ép mỏng titlebar: thanh tiêu đề theo mặc định hệ thống —
    // SSD để KWin/theme tự vẽ đúng theme của máy.)
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PendingAttachment {
    pub path: String,
    pub name: String,
    pub preview_url: String,
    pub is_image: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SyncProgress {
    pub running: bool,
    pub done: bool,
    pub phase: String,
    pub status: String,
    pub status_code: i64,
    pub conversations: u64,
    pub round_done: u64,
    pub round_total: u64,
    pub messages: u64,
    pub percent: u8,
    pub error: Option<String>,
}

impl SyncProgress {
    fn from_value(v: &Value) -> Self {
        Self {
            running: v.get("running").and_then(|x| x.as_bool()).unwrap_or(false),
            done: v.get("done").and_then(|x| x.as_bool()).unwrap_or(false),
            phase: v.get("phase").and_then(|x| x.as_str()).unwrap_or("").to_string(),
            status: v.get("status").and_then(|x| x.as_str()).unwrap_or("").to_string(),
            status_code: v.get("status_code").and_then(|x| x.as_i64()).unwrap_or(0),
            conversations: v.get("conversations").and_then(|x| x.as_u64()).unwrap_or(0),
            round_done: v.get("round_done").and_then(|x| x.as_u64()).unwrap_or(0),
            round_total: v.get("round_total").and_then(|x| x.as_u64()).unwrap_or(0),
            messages: v.get("messages").and_then(|x| x.as_u64()).unwrap_or(0),
            percent: v.get("percent").and_then(|x| x.as_u64()).unwrap_or(0).min(100) as u8,
            error: v.get("error").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).map(str::to_string),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SideCtxTarget {
    Poll {
        poll: api::PollInfo,
        ts: i64,
    },
    Reminder {
        id: String,
        title: String,
        ts: i64,
        creator: String,
    },
    Pinned {
        id: String,
        msg_id: String,
        cli_id: String,
        ts: i64,
        sender: String,
        title: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SideCtxMenu {
    pub target: SideCtxTarget,
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Ui {
    logged_in: Signal<bool>,
    account: Signal<String>,
    my_uid: Signal<String>,
    qr_image: Signal<Option<String>>,
    qr_msg: Signal<String>,
    qr_err: Signal<bool>,
    qr_busy: Signal<bool>,
    qr_name: Signal<String>,
    qr_avatar: Signal<String>,

    threads: Signal<Vec<api::Thread>>,
    active: Signal<Option<String>>,
    messages: Signal<Vec<api::Message>>,
    loading_threads: Signal<bool>,
    loading_chat: Signal<bool>,
    chat_seq: Signal<u64>,
    has_older: Signal<bool>,
    load_older_busy: Signal<bool>,

    search: Signal<String>,
    search_open: Signal<bool>,
    search_scope: Signal<usize>,
    /// Bộ lọc nhanh trong chế độ Tìm kiếm (`"mentions"` = Nhắc bạn, `"reactions"` = Biểu cảm).
    search_msg_filter: Signal<Option<&'static str>>,
    /// Danh sách ID hội thoại vừa mở/tìm gần đây cho mục "Tìm gần đây".
    recent_searches: Signal<Vec<String>>,
    only_unread: Signal<bool>,
    /// Đang mở danh sách "Tin nhắn từ người lạ" (bấm vào dòng Người lạ trên sidebar).
    stranger_filter: Signal<bool>,
    label_filter: Signal<Option<i64>>,
    conv_labels: Signal<Vec<api::ConvLabel>>,
    thread_menu: Signal<Option<(String, f64, f64)>>,
    thread_mute_sub: Signal<bool>,
    side_ctx: Signal<Option<SideCtxMenu>>,
    add_to_group_for: Signal<Option<String>>,
    confirm_thread_act: Signal<Option<(String, String, String)>>,
    /// Modal Ẩn hội thoại (tuỳ chọn đặt mật mã 4 chữ số): `(thread_id, tên)`.
    hide_conv_for: Signal<Option<(String, String)>>,
    /// Hội thoại ẩn đã nhập đúng mã trong phiên này — search hiện tên + tin
    /// nhắn của các hội thoại này cho tới khi đóng app.
    unlocked_hidden: Signal<std::collections::HashSet<String>>,    draft: Signal<String>,
    /// Hàng chờ ảnh/tệp dán từ clipboard hoặc chọn nhiều trước khi gửi kèm nội dung chat (kiểu Zalo PC).
    pending_attachments: Signal<Vec<PendingAttachment>>,
    /// Bật/tắt thanh định dạng văn bản giàu kiểu Zalo PC (`Aa`: đậm, nghiêng, màu, đánh số, symbol).
    composer_fmt_open: Signal<bool>,
    composer_fmt: Signal<ui::composer::ComposerFmt>,
    /// Mảng `styles[]` UTF-16 được đồng bộ trực tiếp từ trình soạn WYSIWYG `#rich-draft`.
    rich_styles_json: Signal<Option<Value>>,
    typing_until: Signal<u64>,

    show_info: Signal<bool>,
    /// Popup thông tin nhóm khi bấm avatar nhóm (card nhẹ, không đẩy layout panel).
    group_popup_open: Signal<bool>,
    /// Đang ở màn con "Quản lý nhóm" bên trong popup Thông tin nhóm.
    group_popup_settings: Signal<bool>,
    /// Đang ở màn con "Danh sách thành viên" bên trong popup Thông tin nhóm.
    group_popup_members: Signal<bool>,
    /// Modal mời thêm thành viên vào phòng gọi nhóm.
    group_call_invite_open: Signal<bool>,
    /// Modal chọn thành viên để bắt đầu cuộc gọi nhóm (thoại/video).
    group_call_pick_open: Signal<bool>,
    /// Modal chi tiết bình chọn mở ở chế độ đổi lựa chọn (từ preview "Đổi lựa chọn").
    poll_detail_edit: Signal<bool>,
    info_tab: Signal<usize>,
    media: Signal<api::Media>,
    group_info: Signal<api::GroupInfo>,
    group_name_draft: Signal<String>,
    pinned: Signal<Vec<api::PinnedItem>>,
    pinned_hidden: Signal<bool>,
    reminders: Signal<Vec<api::Reminder>>,
    reminder_title: Signal<String>,
    reminder_delay_mins: Signal<i64>,
    todos: Signal<Vec<api::TodoItem>>,
    todo_draft: Signal<String>,
    todo_loading: Signal<bool>,
    heart_bursts: Signal<Vec<(u64, String, String)>>,
    burst_seq: Signal<u64>,
    react_more_open: Signal<bool>,
    alias: Signal<String>,

    toast: Signal<String>,
    toast_error: Signal<bool>,
    toast_seq: Signal<u64>,

    sticker_open: Signal<bool>,
    pick_tab: Signal<usize>,
    sticker_kw: Signal<String>,
    /// Kết quả tìm kiếm (đã dedupe theo (id, bộ)).
    sticker_hits: Signal<Vec<api::StickerHit>>,
    /// Các bộ **đã tải** = đã lưu cục bộ ∪ sở hữu trên server.
    sticker_packs: Signal<Vec<api::StickerPack>>,
    /// Toàn bộ kho sticker (riêng để view KHO không trộn vào danh sách đã tải).
    sticker_store_packs: Signal<Vec<api::StickerPack>>,
    saved_packs: Signal<Vec<api::StickerPack>>,
    /// catId các bộ server quản lý (`personalized/list`).
    owned_packs: Signal<Vec<i64>>,
    /// Cache sticker theo bộ: mỗi bộ tải 1 lần, mọi view đọc chung.
    sticker_pack_hits: Signal<std::collections::HashMap<i64, Vec<api::StickerHit>>>,
    /// Đang tải sticker của bộ nào (stub "Đang tải…" từng section).
    sticker_pack_loading: Signal<Vec<i64>>,
    /// Modal xem trước & tải bộ sticker khi người dùng click vào sticker trong khung chat.
    sticker_preview_pack: Signal<Option<i64>>,
    sticker_preview_detail: Signal<Option<api::StickerPack>>,
    sticker_cat: Signal<i64>,
    sticker_loading: Signal<bool>,
    /// Sticker gần đây (persist cùng packs file).
    sticker_recent: Signal<Vec<api::RecentSticker>>,
    /// Phiên tìm kiếm đang hiệu lực (guard kết quả cũ khi gõ nhanh).
    sticker_search_gen: Signal<u64>,
    /// Đang chạy một request tìm sticker.
    sticker_searching: Signal<bool>,
    /// Lỗi tìm kiếm gần nhất (hiện "Tìm lỗi: …" thay vì "Không có sticker").
    sticker_search_err: Signal<String>,
    /// Kho GIF Zalo (tab GIF trong Picker).
    gif_items: Signal<Vec<api::GifItem>>,
    gif_loading: Signal<bool>,
    gif_err: Signal<String>,
    gif_search_gen: Signal<u64>,
    // --- trạng thái view của picker (Zalo PickPanel: big/store/pack) ---
    pick_big: Signal<bool>,
    pick_store_view: Signal<bool>,
    pick_store_tab: Signal<usize>,
    pick_pack_view: Signal<Option<i64>>,
    pick_pack_from_store: Signal<bool>,

    react_for: Signal<Option<usize>>,
    forward_for: Signal<Option<usize>>,
    forward_search: Signal<String>,
    reply_to: Signal<Option<api::Message>>,
    logout_confirm: Signal<bool>,
    logout_wipe: Signal<bool>,
    settings_open: Signal<bool>,
    sync_open: Signal<bool>,
    sync_msg: Signal<String>,
    sync_progress: Signal<SyncProgress>,
    chat_menu: Signal<bool>,
    pinned_index: Signal<usize>,
    call_state: Signal<Option<CallUi>>,
    group_call: Signal<Option<GroupUi>>,
    emoji_entries: Signal<Vec<api::EmojiEntry>>,
    emoji_css: Signal<String>,
    lightbox: Signal<Option<LightboxState>>,
    /// Góc xoay từng ảnh/video do user chỉnh trong lightbox (media-rot.ts):
    /// key URL gốc, giá trị 0..359. Áp dụng cả preview trong khung chat.
    media_rot: Signal<std::collections::HashMap<String, u32>>,
    scroll_seq: Signal<u64>,
    // --- layout parity (slice feat-layout-parity) ---
    /// Menu chuột phải tin: (index tin, x, y thô theo cursor).
    msg_menu: Signal<Option<(usize, f64, f64)>>,
    /// Submenu "Tuỳ chọn khác" đang mở.
    menu_more: Signal<bool>,
    /// Kích thước viewport (px) cho clamp/flip popover (probe trong Shell).
    viewport: Signal<(f64, f64)>,
    /// Danh sách đang bám đáy (quyết định auto-scroll + nút xuống cuối).
    at_bottom: Signal<bool>,
    /// Số tin mới đến trong hội thoại hiện tại khi đang cuộn đọc phía trên.
    unread_below: Signal<usize>,
    /// Thanh tìm kiếm tin nhắn trong hội thoại hiện tại (Ctrl+F).
    chat_search_open: Signal<bool>,
    chat_search_q: Signal<String>,
    chat_search_hits: Signal<Vec<api::SearchHit>>,
    chat_search_idx: Signal<usize>,
    /// Tiến trình upload theo id backend `upload-progress {id,done,total}`.
    uploads: Signal<std::collections::HashMap<String, (i64, i64)>>,
    /// Neo thanh cảm xúc nhanh (x, y thô).
    react_at: Signal<(f64, f64)>,
    /// Mã cảm xúc mặc định để click spam nhanh trên nút góc bong bóng (mặc định `/-heart`).
    quick_react_code: Signal<String>,
    /// Các lượt thả cảm xúc optimistic của chính mình đang chờ WS echo (msg_id, norm_icon, ts_ms)
    /// để không đếm kép khi WS echo trả về.
    pending_own_reacts: Signal<Vec<(String, String, i64)>>,
    /// Index tin mở modal chi tiết cảm xúc.
    react_detail: Signal<Option<usize>>,
    /// Trạng thái modal Thông tin tin nhắn (ai đã xem, ai đã nhận từ server).
    msg_detail: Signal<Option<MsgDetailState>>,
    /// ts tin vừa nhảy tới (viền flash 1.7s).
    flash_ts: Signal<i64>,
    /// Cài đặt desktop shell: notifications, tray, sounds.
    shell_settings: Signal<crate::system::window_state::ShellSettings>,
    // --- profile panel (slice feat-profile-info) ---
    /// Profile của mình từ `me-v2` (tên + avatar rail). Rỗng → fallback chữ cái.
    me: Signal<api::MeProfile>,
    /// Card người đang mở: thành viên nhóm / chính mình từ `me`.
    person_card: Signal<Option<api::GroupMember>>,
    // --- shell parity (slice feat-ui-shell-parity) ---
    /// Tab rail đang chọn: 0 Tin nhắn, 1 Bạn bè, 2 Thông báo, 3 Cloud,
    /// 4 Thùng rác (hội thoại ẩn), 5 Tiện ích.
    rail_tab: Signal<usize>,
    /// Tab danh sách hội thoại: 0 Ưu tiên, 1 Khác (đã tắt thông báo/ẩn).
    side_tab: Signal<usize>,
    /// Toolbar "Phân loại" (lọc Tất cả/Chưa đọc) đang mở.
    side_filter_open: Signal<bool>,
    // --- Danh bạ / Lời mời kết bạn / Quản trị nhóm ---
    contacts_tab: Signal<usize>,
    friends: Signal<Vec<api::FriendItem>>,
    friends_loading: Signal<bool>,
    incoming_reqs: Signal<Vec<api::FriendRequest>>,
    sent_reqs: Signal<Vec<api::FriendRequest>>,
    reqs_loading: Signal<bool>,
    create_group_open: Signal<bool>,
    invite_group_open: Signal<bool>,
    poll_modal_open: Signal<bool>,
    /// Prefill tạo bình chọn mới (copy từ bình chọn có sẵn — tính năng riêng Zalux).
    poll_prefill: Signal<Option<api::PollInfo>>,
    /// Nội dung chi tiết (options + người bình chọn) khi copy bình chọn cũ.
    poll_copy_detail: Signal<String>,
    reminder_detail: Signal<Option<ReminderDetailState>>,
    poll_detail_modal: Signal<Option<api::PollModalState>>,
    /// Tăng sau mỗi thao tác poll (vote/thêm/khoá) để preview + modal refetch ngay.
    poll_rev: Signal<u64>,
    /// Cache poll detail dùng chung modal <-> preview: vote ở đâu hiện ngay ở đó,
    /// không chờ fetch 400ms.
    poll_cache: Signal<std::collections::HashMap<i64, api::PollInfo>>,
    hidden_msgs_cache: Signal<Vec<api::HiddenMsgItem>>,
    /// Trung tâm Thông báo hợp nhất (nhắc hẹn, lời mời kết bạn, cuộc gọi nhỡ, hoạt động nhóm).
    notifications: Signal<Vec<api::NotificationItem>>,
    notifs_loading: Signal<bool>,
    notifs_seen_ts: Signal<i64>,
    /// Cache reactive `url -> local_path` cho các tệp đã tải về máy (dùng chung 1-1, Nhóm, Info, Tin ẩn).
    saved_files: Signal<std::collections::HashMap<String, String>>,
    /// Tập URL tệp đang tải xuống để chống bấm đúp và hiện trạng thái đang tải.
    downloading_files: Signal<std::collections::HashSet<String>>,
    /// Chế độ chọn nhiều tin nhắn trong khung chat.
    select_mode: Signal<bool>,
    /// Danh sách chỉ số tin nhắn đang được chọn (theo `ui.messages`).
    selected_msgs: Signal<Vec<usize>>,
    /// Danh sách chỉ số tin nhắn đang mở trong hộp thoại Chia sẻ hàng loạt.
    forward_batch: Signal<Option<Vec<usize>>>,
    /// Modal xem nhanh tin nhắn không thể cuộn tới trực tiếp (tin ghim cũ, quote quá xa, thông báo).
    msg_preview_modal: Signal<Option<MsgPreviewModalState>>,
}

/// Dữ liệu hiển thị modal xem nhanh nội dung tin nhắn khi không nhảy trực tiếp vào luồng chat được.
#[derive(Clone, Debug, PartialEq, Default)]
pub(crate) struct MsgPreviewModalState {
    pub title: String,
    pub sender: String,
    pub body: String,
    pub url: String,
    pub ts: i64,
    pub hint: String,
    /// Nếu là tin trong Thùng rác/Đã ẩn → hiện nút "Khôi phục & xem trong chat".
    pub restore_item: Option<api::HiddenMsgItem>,
}

impl Ui {
    /// Ngôn ngữ hiện hành (`Lang::Vi` | `Lang::En`), đọc reactive từ `shell_settings`.
    pub(crate) fn lang(&self) -> crate::i18n::Lang {
        crate::i18n::Lang::from_code(&self.shell_settings.read().lang)
    }
}

/// Dữ liệu hiển thị modal "Chi tiết nhắc hẹn" (bấm từ thẻ nhắc hẹn trong chat hoặc sidebar).
#[derive(Clone, Debug, PartialEq, Default)]
pub(crate) struct ReminderDetailState {
    pub id: String,
    pub title: String,
    pub creator: String,
    pub created_ts: i64,
    pub due_text: String,
    pub due_ts: i64,
    pub repeat_label: String,
}

#[derive(Clone, PartialEq, Default)]
pub(crate) struct CallUi {
    pub call_id: u64,
    pub peer_uid: String,
    pub name: String,
    pub avatar: String,
    pub state: String,
    pub video: bool,
    pub cam_on: bool,
    pub peer_cam_on: bool,
    /// Đối phương đang tắt micro (từ sự kiện WS `mute_audio`).
    pub peer_muted: bool,
    pub muted: bool,
    pub speaker_off: bool,
    pub minimized: bool,
    pub maximized: bool,
    pub error: String,
    pub started_ms: i64,
    /// Đã nhận ít nhất 1 frame video thật từ đối phương (dữ liệu JPEG nhị phân lưu trong RAM `zasset`).
    pub has_remote_video: bool,
    pub video_w: u32,
    pub video_h: u32,
    pub is_portrait: bool,
    pub portrait_streak: u8,
    /// Camera bản thân đang có khung tự xem trong RAM `zasset`.
    pub has_local_video: bool,
}

#[derive(Clone, PartialEq, Default)]
pub(crate) struct GroupMemberUi {
    pub id: String,
    pub name: String,
    pub avatar: String,
    pub muted: bool,
    pub video: bool,
    pub call_state: i64,
    pub me: bool,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub(crate) struct MsgDetailState {
    pub idx: usize,
    pub loading: bool,
    pub entries: Vec<api::MsgStatusEntry>,
    pub error: Option<String>,
}

/// Nhận diện nhanh URL video Zalo/CDN (kể cả khi `type` trong DB cũ bị thiếu hoặc nhầm).
pub(crate) fn is_video_media_url(url: &str) -> bool {
    let low = url.trim().to_ascii_lowercase();
    if low.is_empty() {
        return false;
    }
    let path = low.split('?').next().unwrap_or(&low);
    low.contains("video-stal")
        || low.contains(".dlmd.me/")
        || low.contains("zalo-video")
        || path.ends_with(".mp4")
        || path.ends_with(".mov")
        || path.ends_with(".webm")
        || path.ends_with(".mkv")
        || path.ends_with(".m4v")
}

/// Một mục trong lightbox: URL gốc + ảnh poster (cho video/preview nhanh) + cờ video.
#[derive(Clone, PartialEq, Debug, Default)]
pub(crate) struct LightboxItem {
    pub url: String,
    pub thumb: String,
    pub video: bool,
}

impl LightboxItem {
    pub fn photo(url: String) -> Self {
        let video = is_video_media_url(&url);
        Self {
            thumb: if video { String::new() } else { url.clone() },
            url,
            video,
        }
    }

    pub fn media(url: String, thumb: String, video: bool) -> Self {
        let is_vid = video || is_video_media_url(&url);
        let safe_thumb = if !thumb.is_empty() && !is_video_media_url(&thumb) {
            thumb
        } else if !is_vid {
            url.clone()
        } else {
            String::new()
        };
        Self {
            url,
            thumb: safe_thumb,
            video: is_vid,
        }
    }
}

/// Trạng thái lightbox toàn app: danh sách media đang xem + index hiện tại
/// (filmstrip prev/next của `Lightbox.svelte`).
#[derive(Clone, PartialEq, Debug, Default)]
pub(crate) struct LightboxState {
    pub items: Vec<LightboxItem>,
    pub index: usize,
}

impl LightboxState {
    #[cfg(test)]
    pub fn single(item: LightboxItem) -> Self {
        Self { items: vec![item], index: 0 }
    }

    pub fn current(&self) -> Option<&LightboxItem> {
        self.items.get(self.index)
    }

    /// Kẹp index vào [0..len-1] (danh sách rỗng → 0, caller tự đóng).
    pub fn clamp_index(&self, i: usize) -> usize {
        i.min(self.items.len().saturating_sub(1))
    }
}

fn lightbox_item_from_photo(p: &api::MediaPhoto) -> Option<LightboxItem> {
    let is_vid = crate::ui::profile::photo_is_video(&p.kind)
        || is_video_media_url(&p.url)
        || is_video_media_url(&p.href);
    let u = if is_vid {
        if !p.href.is_empty() && is_video_media_url(&p.href) {
            &p.href
        } else if !p.url.is_empty() {
            &p.url
        } else {
            &p.thumb
        }
    } else if !p.url.is_empty() {
        &p.url
    } else {
        &p.thumb
    };
    if u.is_empty() {
        None
    } else {
        Some(LightboxItem::media(u.clone(), p.thumb.clone(), is_vid))
    }
}

fn build_lightbox_gallery(
    photos_desc: &[api::MediaPhoto],
    messages_asc: &[api::Message],
    fallback_item: &LightboxItem,
) -> (Vec<LightboxItem>, usize) {
    let mut items: Vec<LightboxItem> = Vec::new();
    let mut seen = std::collections::HashSet::<String>::new();
    // 1) Toàn bộ ảnh/video từ kho SQLite của hội thoại (đảo ngược về cũ → mới để khớp dòng chat).
    for p in photos_desc.iter().rev() {
        if let Some(it) = lightbox_item_from_photo(p) {
            if seen.insert(it.url.clone()) {
                items.push(it);
            }
        }
    }
    // 2) Bổ sung các ảnh/video mới nhất đang có trên màn hình chat (phòng tin vừa gửi chưa vào cache).
    for m in messages_asc.iter() {
        let Some(att) = m.attachment.as_ref() else {
            continue;
        };
        if !matches!(att.kind.as_str(), "image" | "gif" | "video") {
            continue;
        }
        let src = crate::ui::media::media_src(&att.kind, &att.thumb, &att.url, &att.href);
        if src.full.is_empty() || !seen.insert(src.full.clone()) {
            continue;
        }
        items.push(LightboxItem::media(src.full, src.preview, src.video));
    }
    let index = if let Some(pos) = items.iter().position(|it| it.url == fallback_item.url) {
        pos
    } else {
        items.push(fallback_item.clone());
        items.len().saturating_sub(1)
    };
    (items, index)
}

/// Mở Lightbox kèm toàn bộ danh sách ảnh/video/GIF của hội thoại hiện tại
/// (filmstrip + nút prev/next) tại đúng vị trí ảnh vừa bấm.
/// Tự động lazy-hydrate toàn bộ kho media lịch sử từ SQLite ở nền (< 2ms) ngay lần bấm đầu tiên!
pub(crate) fn open_media_lightbox(mut ui: Ui, clicked: LightboxItem) {
    let active_tid = ui.active.peek().clone().unwrap_or_default();
    let cached_media = if !ui.media.peek().photos.is_empty() {
        ui.media.peek().photos.clone()
    } else if !active_tid.is_empty() {
        api::media_cached(&active_tid)
            .map(|m| m.photos)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let msgs_now = ui.messages.peek().clone();
    let (items, index) = build_lightbox_gallery(&cached_media, &msgs_now, &clicked);
    ui.lightbox.set(Some(LightboxState { items, index }));

    // Nếu chưa có kho media đầy đủ của hội thoại (lần bấm đầu trước khi mở InfoPanel),
    // nạp toàn bộ ảnh/video lịch sử từ SQLite trên blocking pool và trộn mượt vào Lightbox
    // đang mở mà KHÔNG làm restart ảnh/video hiện tại.
    if !active_tid.is_empty() && cached_media.is_empty() {
        let tid = active_tid.clone();
        spawn_forever(async move {
            let full_media = api::media(&tid).await;
            if full_media.photos.is_empty() {
                return;
            }
            if ui.active.peek().as_deref() == Some(tid.as_str()) {
                if ui.media.peek().photos.is_empty() {
                    ui.media.set(full_media.clone());
                }
                let cur_lb = ui.lightbox.peek().clone();
                if let Some(lb) = cur_lb {
                    if let Some(cur_item) = lb.items.get(lb.index).cloned() {
                        let msgs_cur = ui.messages.peek().clone();
                        let (merged, new_idx) =
                            build_lightbox_gallery(&full_media.photos, &msgs_cur, &cur_item);
                        if merged.len() > lb.items.len() {
                            ui.lightbox.set(Some(LightboxState {
                                items: merged,
                                index: new_idx,
                            }));
                        }
                    }
                }
            }
        });
    }
}

#[derive(Clone, PartialEq, Default)]
pub(crate) struct GroupUi {
    pub call_id: String,
    pub conv_id: String,
    pub host_id: String,
    pub name: String,
    pub avatar: String,
    pub state: String,
    pub video: bool,
    pub muted: bool,
    pub speaker_off: bool,
    pub cam_on: bool,
    pub sharing_screen: bool,
    pub started_ms: i64,
    pub error: String,
    pub members: Vec<GroupMemberUi>,
    pub speaking: Vec<u32>,
    pub has_media: bool,
    pub count: i64,
    pub minimized: bool,
    pub maximized: bool,
}

impl GroupUi {
    pub fn incoming(&self) -> bool {
        self.state == "incoming"
    }
}

const ZASSET_RAM_MAX_BYTES: usize = 6 * 1024 * 1024;
const ZASSET_RAM_MAX_ITEM_BYTES: usize = 64 * 1024;
/// Ngưỡng cửa sổ trượt DOM tin nhắn khi người dùng đang ở đáy (giữ 120 tin gần nhất).
pub const DOM_MSG_WINDOW_MAX: usize = 140;
pub const DOM_MSG_WINDOW_KEEP: usize = 120;

/// Trả các trang C-heap đã `free()` (libsqlite3/GTK/Mesa) về kernel, giới hạn tần suất
/// tối đa 1 lần mỗi `min_interval_secs` giây để không làm gián đoạn luồng UI.
pub fn trim_c_heap_throttled(min_interval_secs: u64) {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::{SystemTime, UNIX_EPOCH};
        static LAST_TRIM: AtomicU64 = AtomicU64::new(0);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let prev = LAST_TRIM.load(Ordering::Relaxed);
        if min_interval_secs > 0 && now.saturating_sub(prev) < min_interval_secs {
            return;
        }
        if LAST_TRIM
            .compare_exchange(prev, now, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
        {
            unsafe {
                extern "C" {
                    fn malloc_trim(pad: usize) -> std::ffi::c_int;
                }
                let _ = malloc_trim(0);
            }
        }
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        let _ = min_interval_secs;
    }
}

fn trim_messages_vec_to_window(list: &mut Vec<api::Message>) -> bool {
    if list.len() > DOM_MSG_WINDOW_MAX {
        let drop_n = list.len().saturating_sub(DOM_MSG_WINDOW_KEEP);
        list.drain(0..drop_n);
        true
    } else {
        false
    }
}

/// Cắt bớt tin cũ phía trên khỏi DOM `#msgs` CHỈ khi người dùng quay về đáy chat,
/// tránh giật thanh cuộn lúc đọc lịch sử nhưng giữ số nút DOM gọn nhẹ dài hạn.
pub fn trim_messages_window_at_bottom(mut ui: Ui) {
    if ui.messages.peek().len() <= DOM_MSG_WINDOW_MAX {
        return;
    }
    let mut list = ui.messages.peek().clone();
    if trim_messages_vec_to_window(&mut list) {
        ui.messages.set(list);
        ui.has_older.set(true);
    }
}

struct ZassetRamCache {
    map: HashMap<String, Vec<u8>>,
    order: VecDeque<String>,
    bytes: usize,
}

impl ZassetRamCache {
    fn new() -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
        }
    }

    fn get(&self, key: &str) -> Option<&Vec<u8>> {
        self.map.get(key)
    }

    fn insert(&mut self, key: String, data: Vec<u8>) {
        let len = data.len();
        if len == 0 || len > ZASSET_RAM_MAX_ITEM_BYTES {
            return;
        }
        if let Some(old) = self.map.remove(&key) {
            self.bytes = self.bytes.saturating_sub(old.len());
            self.order.retain(|k| k != &key);
        }
        while self.bytes.saturating_add(len) > ZASSET_RAM_MAX_BYTES {
            let Some(evict_key) = self.order.pop_front() else {
                self.map.clear();
                self.bytes = 0;
                break;
            };
            if let Some(old) = self.map.remove(&evict_key) {
                self.bytes = self.bytes.saturating_sub(old.len());
            }
        }
        self.bytes = self.bytes.saturating_add(len);
        self.order.push_back(key.clone());
        self.map.insert(key, data);
    }

    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
        self.bytes = 0;
    }
}

fn zasset_ram_cache() -> &'static Mutex<ZassetRamCache> {
    static RAM: OnceLock<Mutex<ZassetRamCache>> = OnceLock::new();
    RAM.get_or_init(|| Mutex::new(ZassetRamCache::new()))
}

fn clear_zasset_ram_cache() {
    if let Ok(mut cache) = zasset_ram_cache().lock() {
        cache.clear();
    }
}

fn clear_all_app_caches() {
    clear_zasset_ram_cache();
    crate::ui::rich::clear_link_cache();
    delete_zalo_webview_cookies_file();
    api::clear_all_caches();
    trim_c_heap_throttled(0);
}

pub(crate) fn handle_zasset_request(
    request: &dioxus::desktop::wry::http::Request<Vec<u8>>,
) -> dioxus::desktop::wry::http::Response<std::borrow::Cow<'static, [u8]>> {
    use dioxus::desktop::wry::http::{status::StatusCode, Response};
    use std::borrow::Cow;

    let raw_path = request.uri().path();
    let path = raw_path.strip_prefix("/zasset").unwrap_or(raw_path);

    if path == "/app.css" {
        return Response::builder()
            .status(StatusCode::OK)
            .header("Content-Type", "text/css; charset=utf-8")
            .header("Cache-Control", "no-cache")
            .header("Access-Control-Allow-Origin", "*")
            .body(Cow::Borrowed(CSS.as_bytes()))
            .unwrap();
    }

    if path == "/rich.css" {
        return Response::builder()
            .status(StatusCode::OK)
            .header("Content-Type", "text/css; charset=utf-8")
            .header("Cache-Control", "no-cache")
            .header("Access-Control-Allow-Origin", "*")
            .body(Cow::Borrowed(RICH_CSS.as_bytes()))
            .unwrap();
    }

    if let Some(slot) = path.strip_prefix("/call-frame/") {
        let safe = !slot.is_empty()
            && slot
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if safe {
            if let Some(frame) = zalo_app::call_video::get_live_frame(slot) {
                return Response::builder()
                    .status(StatusCode::OK)
                    .header("Content-Type", "image/jpeg")
                    .header("Cache-Control", "no-store")
                    .header("Access-Control-Allow-Origin", "*")
                    .body(Cow::Owned((*frame.jpeg).clone()))
                    .unwrap();
            }
        }
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .header("Cache-Control", "no-store")
            .body(Cow::Borrowed(&[][..]))
            .unwrap();
    }

    if path == "/emoji" {
        if let Some((mime, bytes)) = api::emoji_sprite_bytes() {
            return Response::builder()
                .status(StatusCode::OK)
                .header("Content-Type", mime)
                .header("Cache-Control", "no-cache")
                .header("Access-Control-Allow-Origin", "*")
                .body(Cow::Owned(bytes))
                .unwrap();
        }
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Cow::Borrowed(&[][..]))
            .unwrap();
    }

    if let Some(spec) = path
        .strip_prefix("/ecell/")
        .and_then(|s| s.strip_suffix(".png"))
    {
        if let Some((c_str, r_str)) = spec.split_once('_') {
            if let (Ok(col), Ok(row)) = (c_str.parse::<u32>(), r_str.parse::<u32>()) {
                if let Some(bytes) = api::emoji_cell_png(col, row) {
                    return Response::builder()
                        .status(StatusCode::OK)
                        .header("Content-Type", "image/png")
                        .header("Cache-Control", "public, max-age=300")
                        .header("Access-Control-Allow-Origin", "*")
                        .body(Cow::Owned(bytes))
                        .unwrap();
                }
            }
        }
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Cow::Borrowed(&[][..]))
            .unwrap();
    }

    if let Some(name) = path.strip_prefix("/thumb/") {
        let safe = !name.is_empty()
            && !name.contains('/')
            && !name.contains('\\')
            && !name.contains("..")
            && (name.ends_with(".png") || name.ends_with(".jpg") || name.ends_with(".webp"));
        if safe {
            let mime = if name.ends_with(".jpg") {
                "image/jpeg"
            } else if name.ends_with(".webp") {
                "image/webp"
            } else {
                "image/png"
            };
            if let Ok(cache) = zasset_ram_cache().lock() {
                if let Some(bytes) = cache.get(name) {
                    return Response::builder()
                        .status(StatusCode::OK)
                        .header("Content-Type", mime)
                        .header("Cache-Control", "no-store")
                        .header("Access-Control-Allow-Origin", "*")
                        .body(Cow::Owned(bytes.clone()))
                        .unwrap();
                }
            }
            if let Some(dir) = api::thumbs_dir() {
                if let Ok(bytes) = std::fs::read(dir.join(name)) {
                    if !bytes.is_empty() {
                        if bytes.len() <= ZASSET_RAM_MAX_ITEM_BYTES {
                            if let Ok(mut cache) = zasset_ram_cache().lock() {
                                cache.insert(name.to_string(), bytes.clone());
                            }
                        }
                        return Response::builder()
                            .status(StatusCode::OK)
                            .header("Content-Type", mime)
                            .header("Cache-Control", "no-store")
                            .header("Access-Control-Allow-Origin", "*")
                            .body(Cow::Owned(bytes))
                            .unwrap();
                    }
                }
            }
        }
    }

    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .body(Cow::Borrowed(&[][..]))
        .unwrap()
}

#[component]
fn App() -> Element {
    let ui = Ui {
        logged_in: use_signal(|| false),
        account: use_signal(String::new),
        my_uid: use_signal(String::new),
        qr_image: use_signal(|| None),
        qr_msg: use_signal(|| crate::i18n::tr("Đang khởi động…", "Starting…").to_string()),
        qr_err: use_signal(|| false),
        qr_busy: use_signal(|| false),
        qr_name: use_signal(String::new),
        qr_avatar: use_signal(String::new),

        threads: use_signal(Vec::new),
        active: use_signal(|| None),
        messages: use_signal(Vec::new),
        loading_threads: use_signal(|| false),
        loading_chat: use_signal(|| false),
        chat_seq: use_signal(|| 0u64),
        has_older: use_signal(|| false),
        load_older_busy: use_signal(|| false),

        search: use_signal(String::new),
        search_open: use_signal(|| false),
        search_scope: use_signal(|| 0usize),
        search_msg_filter: use_signal(|| None),
        recent_searches: use_signal(Vec::new),
        only_unread: use_signal(|| false),
        stranger_filter: use_signal(|| false),
        label_filter: use_signal(|| None),
        conv_labels: use_signal(Vec::new),
        thread_menu: use_signal(|| None),
        thread_mute_sub: use_signal(|| false),
        side_ctx: use_signal(|| None),
        add_to_group_for: use_signal(|| None),
        confirm_thread_act: use_signal(|| None),
        hide_conv_for: use_signal(|| None),
        unlocked_hidden: use_signal(std::collections::HashSet::new),
        draft: use_signal(String::new),
        pending_attachments: use_signal(Vec::new),
        composer_fmt_open: use_signal(|| false),
        composer_fmt: use_signal(ui::composer::ComposerFmt::default),
        rich_styles_json: use_signal(|| None),
        typing_until: use_signal(|| 0u64),

        show_info: use_signal(|| false),
        group_popup_open: use_signal(|| false),
        group_popup_settings: use_signal(|| false),
        group_popup_members: use_signal(|| false),
        group_call_invite_open: use_signal(|| false),
        group_call_pick_open: use_signal(|| false),
        poll_detail_edit: use_signal(|| false),
        info_tab: use_signal(|| 0usize),
        media: use_signal(api::Media::default),
        group_info: use_signal(api::GroupInfo::default),
        group_name_draft: use_signal(String::new),
        pinned: use_signal(Vec::new),
        pinned_hidden: use_signal(|| false),
        reminders: use_signal(Vec::new),
        reminder_title: use_signal(String::new),
        reminder_delay_mins: use_signal(|| 15i64),
        todos: use_signal(Vec::new),
        todo_draft: use_signal(String::new),
        todo_loading: use_signal(|| false),
        heart_bursts: use_signal(Vec::new),
        burst_seq: use_signal(|| 0u64),
        react_more_open: use_signal(|| false),
        alias: use_signal(String::new),

        toast: use_signal(String::new),
        toast_error: use_signal(|| false),
        toast_seq: use_signal(|| 0u64),

        sticker_open: use_signal(|| false),
        pick_tab: use_signal(|| 0usize),
        sticker_kw: use_signal(String::new),
        sticker_hits: use_signal(Vec::new),
        sticker_packs: use_signal(Vec::new),
        sticker_store_packs: use_signal(Vec::new),
        saved_packs: use_signal(Vec::new),
        owned_packs: use_signal(Vec::new),
        sticker_pack_hits: use_signal(|| std::collections::HashMap::<i64, Vec<api::StickerHit>>::new()),
        sticker_pack_loading: use_signal(Vec::new),
        sticker_preview_pack: use_signal(|| None),
        sticker_preview_detail: use_signal(|| None),
        sticker_cat: use_signal(|| 0i64),
        sticker_loading: use_signal(|| false),
        sticker_recent: use_signal(Vec::new),
        sticker_search_gen: use_signal(|| 0u64),
        sticker_searching: use_signal(|| false),
        sticker_search_err: use_signal(String::new),
        gif_items: use_signal(Vec::new),
        gif_loading: use_signal(|| false),
        gif_err: use_signal(String::new),
        gif_search_gen: use_signal(|| 0u64),
        pick_big: use_signal(|| false),
        pick_store_view: use_signal(|| false),
        pick_store_tab: use_signal(|| 0usize),
        pick_pack_view: use_signal(|| None),
        pick_pack_from_store: use_signal(|| false),

        react_for: use_signal(|| None),
        forward_for: use_signal(|| None),
        forward_search: use_signal(String::new),
        reply_to: use_signal(|| None),
        logout_confirm: use_signal(|| false),
        logout_wipe: use_signal(|| false),
        settings_open: use_signal(|| false),
        sync_open: use_signal(|| false),
        sync_msg: use_signal(String::new),
        sync_progress: use_signal(SyncProgress::default),
        chat_menu: use_signal(|| false),
        pinned_index: use_signal(|| 0usize),
        call_state: use_signal(|| None),
        group_call: use_signal(|| None),
        emoji_entries: use_signal(Vec::new),
        emoji_css: use_signal(String::new),
        lightbox: use_signal(|| None),
        media_rot: use_signal(std::collections::HashMap::new),
        scroll_seq: use_signal(|| 0u64),
        msg_menu: use_signal(|| None),
        menu_more: use_signal(|| false),
        viewport: use_signal(|| (0.0, 0.0)),
        at_bottom: use_signal(|| true),
        unread_below: use_signal(|| 0usize),
        chat_search_open: use_signal(|| false),
        chat_search_q: use_signal(String::new),
        chat_search_hits: use_signal(Vec::new),
        chat_search_idx: use_signal(|| 0usize),
        uploads: use_signal(std::collections::HashMap::new),
        react_at: use_signal(|| (0.0, 0.0)),
        quick_react_code: use_signal(|| {
            let saved = crate::system::window_state::settings().quick_react_default;
            if saved.trim().is_empty() {
                reaction::HEART.to_string()
            } else {
                saved
            }
        }),
        pending_own_reacts: use_signal(Vec::new),
        react_detail: use_signal(|| None),
        msg_detail: use_signal(|| None),
        flash_ts: use_signal(|| 0i64),
        shell_settings: use_signal(|| {
            crate::system::window_state::settings()
        }),
        rail_tab: use_signal(|| 0usize),
        side_tab: use_signal(|| 0usize),
        side_filter_open: use_signal(|| false),
        me: use_signal(api::MeProfile::default),
        person_card: use_signal(|| None),
        contacts_tab: use_signal(|| 0usize),
        friends: use_signal(Vec::new),
        friends_loading: use_signal(|| false),
        incoming_reqs: use_signal(Vec::new),
        sent_reqs: use_signal(Vec::new),
        reqs_loading: use_signal(|| false),
        create_group_open: use_signal(|| false),
        invite_group_open: use_signal(|| false),
        poll_modal_open: use_signal(|| false),
        poll_prefill: use_signal(|| None),
        poll_copy_detail: use_signal(String::new),
        reminder_detail: use_signal(|| None),
        poll_detail_modal: use_signal(|| None),
        poll_rev: use_signal(|| 0u64),
        poll_cache: use_signal(Default::default),
        hidden_msgs_cache: use_signal(Vec::new),
        notifications: use_signal(Vec::new),
        notifs_loading: use_signal(|| false),
        notifs_seen_ts: use_signal(|| 0i64),
        saved_files: use_signal(Default::default),
        downloading_files: use_signal(Default::default),
        select_mode: use_signal(|| false),
        selected_msgs: use_signal(Vec::new),
        forward_batch: use_signal(|| None),
        msg_preview_modal: use_signal(|| None),
    };

    let desktop = use_hook(|| {
        let dt = dioxus::desktop::window();
        #[cfg(target_os = "linux")]
        configure_linux_webview_gpu(&dt);
        dt
    });

    // DEV: mở WebKit Inspector (Ctrl+Shift+I) — soi DOM/CSS trực tiếp, không cần
    // WEBKIT_INSPECTOR_SERVER. Chỉ có trong debug build.
    #[cfg(debug_assertions)]
    {
        let dt = desktop.clone();
        use_effect(move || {
            if std::env::var_os("ZALUX_DEVTOOLS").is_none() {
                return;
            }
            let dt = dt.clone();
            spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
                dt.devtool();
            });
        });
    }

    // DEV: hot reload CSS — sửa assets/*.css là app nhận ngay, không cần build.
    // Tắt bằng `ZALUX_CSS_HOT=0`. Chỉ áp dụng trong debug build.
    #[cfg(debug_assertions)]
    use_effect(move || {
        if std::env::var("ZALUX_CSS_HOT")
            .map(|v| v == "0")
            .unwrap_or(false)
        {
            return;
        }
        spawn(async move {
            let mut files: Vec<(&'static str, &'static str, Option<std::time::SystemTime>)> = vec![
                ("assets/app.css", "zalux-hot-app", None),
                ("assets/rich.css", "zalux-hot-rich", None),
            ];
            for f in files.iter_mut() {
                f.2 = std::fs::metadata(f.0).and_then(|m| m.modified()).ok();
            }
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                for f in files.iter_mut() {
                    let Ok(md) = std::fs::metadata(f.0) else {
                        continue;
                    };
                    let Ok(t) = md.modified() else {
                        continue;
                    };
                    if Some(t) == f.2 {
                        continue;
                    }
                    f.2 = Some(t);
                    let Ok(css) = std::fs::read_to_string(f.0) else {
                        continue;
                    };
                    let Ok(css_js) = serde_json::to_string(&css) else {
                        continue;
                    };
                    let js = format!(
                        "(()=>{{let s=document.getElementById('{}');if(!s){{s=document.createElement('style');s.id='{}';document.head.appendChild(s);}}s.textContent={};}})()",
                        f.1, f.1, css_js
                    );
                    let _ = dioxus::document::eval(&js).await;
                }
            }
        });
    });

    // DEV: chạy một đoạn JS sau khi app mount (dùng để tự test UI không cần chuột).
    #[cfg(debug_assertions)]
    use_effect(move || {
        let Ok(js) = std::env::var("ZALUX_EVAL") else {
            return;
        };
        spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(8)).await;
            let _ = dioxus::document::eval(&js).await;
        });
    });

    // Bản clone cho event pump + self-test + cửa sổ cuộc gọi đến tách riêng.
    let desktop_pump = desktop.clone();
    let desktop_selftest = desktop.clone();
    let desktop_call_pop = desktop.clone();
    let desktop_call_win = desktop.clone();
    let mut last_call_notif_id = use_signal(String::new);

    // Đồng bộ cuộc gọi đang hoạt động (1:1 & nhóm) sang cửa sổ OS độc lập 120Hz (giống Zalux).
    let mut call_win_was_active = use_signal(|| false);
    use_effect(move || {
        let _lang = ui.lang();
        let c1 = ui.call_state.read().clone();
        let cg = ui.group_call.read().clone();
        let snap = if let Some(c) = c1.filter(|c| c.state != "incoming" && c.state != "incoming-ended") {
            crate::ui::active_call_window::ActiveCallSnapshot::OneToOne(c)
        } else if let Some(g) = cg.filter(|g| g.state != "incoming" && g.state != "incoming-ended") {
            crate::ui::active_call_window::ActiveCallSnapshot::Group(g)
        } else {
            crate::ui::active_call_window::ActiveCallSnapshot::None
        };
        let is_now_active = snap.is_active();
        let was_active = *call_win_was_active.peek();
        crate::ui::active_call_window::sync_active_call(&desktop_call_win, snap);
        if is_now_active && !was_active {
            // Cửa sổ cuộc gọi luôn nổi trên cửa sổ Zalux chính & các cửa sổ desktop khác.
            crate::ui::active_call_window::focus_window();
            #[cfg(target_os = "linux")]
            gtk::glib::timeout_add_local_once(Duration::from_millis(60), || {
                if crate::ui::active_call_window::is_open() {
                    crate::ui::active_call_window::focus_window();
                }
            });
        }
        if was_active != is_now_active {
            call_win_was_active.set(is_now_active);
        }
    });

    // Tự động mở cửa sổ nổi tách riêng + thông báo Critical khi có cuộc gọi đến lúc
    // cửa sổ chính đang ở phía sau / ẩn khay (KHÔNG kéo cả khung chat chính lên).
    use_effect(move || {
        let _lang = ui.lang();
        let c1 = ui.call_state.read().clone();
        let cg = ui.group_call.read().clone();
        let cfg = ui.shell_settings.read().clone();

        let incoming_pop = if let Some(c) = c1.as_ref().filter(|c| c.state == "incoming") {
            Some(crate::ui::call_window::IncomingPopupState {
                call_id: c.call_id.to_string(),
                peer_uid: c.peer_uid.clone(),
                name: c.name.clone(),
                avatar: c.avatar.clone(),
                video: c.video,
                is_group: false,
                quick_replies: if cfg.quick_reply_enabled {
                    cfg.quick_replies.clone()
                } else {
                    Vec::new()
                },
            })
        } else if let Some(g) = cg.as_ref().filter(|g| g.state == "incoming") {
            Some(crate::ui::call_window::IncomingPopupState {
                call_id: g.call_id.clone(),
                peer_uid: g.conv_id.clone(),
                name: g.name.clone(),
                avatar: g.avatar.clone(),
                video: g.video,
                is_group: true,
                quick_replies: Vec::new(),
            })
        } else {
            None
        };

        if let Some(pop) = incoming_pop {
            // Luôn mở popup cuộc gọi đến GTK3 native (giống Zalux) kể cả khi cửa sổ chính đang focus.
            crate::ui::call_window::show_incoming(&desktop_call_pop, pop.clone());
            if *last_call_notif_id.peek() != pop.call_id {
                last_call_notif_id.set(pop.call_id.clone());
                system::notification::notify_incoming_call(
                    pop.call_id,
                    pop.name,
                    pop.video,
                    pop.is_group,
                );
            }
        } else {
            if crate::ui::call_window::is_open() {
                crate::ui::call_window::close_incoming(&desktop_call_pop);
                if crate::ui::active_call_window::is_open() {
                    crate::ui::active_call_window::focus_window();
                }
            }
            if !last_call_notif_id.peek().is_empty() {
                last_call_notif_id.set(String::new());
                system::notification::close_incoming_call_notification();
            }
        }
    });

    // Chế độ tự kiểm thử trực tiếp (`ZALUX_SELF_TEST=1` / `--self-test`):
    // dùng `use_hook` + `spawn` thay vì `use_future` để các thao tác đổi tab/signal
    // bên trong kịch bản kiểm thử KHÔNG làm Dioxus huỷ và khởi động lại task giữa chừng.
    use_hook(move || {
        if selftest::is_cli_self_test() {
            let dt = desktop_selftest.clone();
            spawn(async move {
                selftest::run_cli_self_test(ui, dt).await;
            });
        }
    });

    // DEBUG (debug build only): ZALUX_PERF_BENCH=1 → tự mở các hội thoại lớn nhất,
    // cuộn lên nhiều trang liên tục, đo thực tế thời gian chuyển hội thoại, `load_older`,
    // số DOM node và khung hình `requestAnimationFrame` rồi thoát sạch.
    #[cfg(debug_assertions)]
    {
        let bench_ui = ui;
        use_hook(move || {
            if std::env::var_os("ZALUX_PERF_BENCH").is_none() {
                return;
            }
            spawn(async move {
                let t_boot = std::time::Instant::now();
                for _ in 0..80 {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    if !bench_ui.threads.peek().is_empty() {
                        break;
                    }
                }
                let t_threads = t_boot.elapsed().as_millis();
                let threads_list = bench_ui.threads.peek().clone();
                println!(
                    "[PERF_BENCH] threads_loaded={} elapsed_ms={t_threads}",
                    threads_list.len()
                );
                let mut targets: Vec<(String, String)> = Vec::new();
                for key in [
                    "223610310184261264",
                    "511554024108118419",
                    "888976206459016668",
                ] {
                    if let Some(t) = threads_list.iter().find(|t| t.id == key) {
                        targets.push((t.id.clone(), t.name.clone()));
                    }
                }
                for kw in ["Mẹ Tú", "Liễu Đoàn", "Phú Đông", "TAL-"] {
                    if targets.len() >= 3 {
                        break;
                    }
                    if let Some(t) = threads_list
                        .iter()
                        .find(|t| t.name.contains(kw) && !targets.iter().any(|(id, _)| id == &t.id))
                    {
                        targets.push((t.id.clone(), t.name.clone()));
                    }
                }
                for t in threads_list.iter() {
                    if targets.len() >= 3 {
                        break;
                    }
                    if !targets.iter().any(|(id, _)| id == &t.id) {
                        targets.push((t.id.clone(), t.name.clone()));
                    }
                }
                // Cho khung render khởi động ổn định 400ms rồi mới đo từng lần chuyển hội thoại.
                tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                for (tid, name) in targets {
                    let t0 = std::time::Instant::now();
                    select_thread(bench_ui, tid.clone());
                    let switch_sync_ms = t0.elapsed().as_millis();
                    let _ = tokio::time::timeout(
                        std::time::Duration::from_secs(4),
                        dioxus::document::eval(
                            "return (async () => { await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))); return true; })()",
                        )
                        .join::<serde_json::Value>(),
                    )
                    .await;
                    let switch_paint_ms = t0.elapsed().as_millis();
                    let dom_nodes = tokio::time::timeout(
                        std::time::Duration::from_secs(3),
                        dioxus::document::eval(
                            "return document.querySelectorAll('#msgs *').length;",
                        )
                        .join::<serde_json::Value>(),
                    )
                    .await
                    .ok()
                    .and_then(|r| r.ok())
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                    let msg_cnt = bench_ui.messages.peek().len();
                    println!(
                        "[PERF_BENCH] open name={name:?} msgs={msg_cnt} switch_sync_ms={switch_sync_ms} switch_paint_ms={switch_paint_ms} dom_nodes={dom_nodes}"
                    );
                    let _ = tokio::time::timeout(
                        std::time::Duration::from_secs(3),
                        dioxus::document::eval(
                            "return (() => { window.__pb={frames:[],last:performance.now(),run:true}; const tick=(now)=>{if(!window.__pb.run)return;window.__pb.frames.push(now-window.__pb.last);window.__pb.last=now;requestAnimationFrame(tick);}; requestAnimationFrame(tick); return true; })()",
                        )
                        .join::<serde_json::Value>(),
                    )
                    .await;
                    for page in 1..=5 {
                        let prev_cnt = bench_ui.messages.peek().len();
                        let tl = std::time::Instant::now();
                        load_older(bench_ui);
                        for _ in 0..80 {
                            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                            if !*bench_ui.load_older_busy.peek() {
                                break;
                            }
                        }
                        let load_ms = tl.elapsed().as_millis();
                        let _ = tokio::time::timeout(
                            std::time::Duration::from_secs(3),
                            dioxus::document::eval(
                                "return (() => { const el=document.getElementById('msgs'); if(el){ el.scrollTop -= 900; } return true; })()",
                            )
                            .join::<serde_json::Value>(),
                        )
                        .await;
                        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                        let new_cnt = bench_ui.messages.peek().len();
                        println!(
                            "[PERF_BENCH]   scroll_page={page} msgs={prev_cnt}->{new_cnt} load_older_ms={load_ms}"
                        );
                        if new_cnt == prev_cnt {
                            break;
                        }
                    }
                    let stats = tokio::time::timeout(
                        std::time::Duration::from_secs(3),
                        dioxus::document::eval(
                            "return (() => { window.__pb.run=false; const f=window.__pb.frames.slice(1).sort((a,b)=>a-b); const n=f.length||1; const avg=f.reduce((a,b)=>a+b,0)/n; const p95=f[Math.min(f.length-1,Math.floor(n*0.95))]||0; const max=f[f.length-1]||0; const jank=f.filter(x=>x>33.4).length; const dom=document.querySelectorAll('#msgs *').length; return {frames:f.length,avg:+avg.toFixed(1),p95:+p95.toFixed(1),max:+max.toFixed(1),jank,dom}; })()",
                        )
                        .join::<serde_json::Value>(),
                    )
                    .await
                    .ok()
                    .and_then(|r| r.ok())
                    .unwrap_or_default();
                    println!("[PERF_BENCH]   raf_stats name={name:?} {stats}");
                }
                println!("[PERF_BENCH] DONE");
                std::process::exit(0);
            });
        });
    }

    // DEBUG (debug build only): ZALUX_LAYOUT_AUDIT=1 → puppet tự mở ô search,
    // gõ truy vấn, đo toạ độ từng hàng + phát hiện chồng lấn, in JSON ra log
    // stdout (để agent đọc text thay vì screenshot). KHÔNG tác động server.
    // ZALUX_LAYOUT_AUDIT=2 → thêm puppet ẩn/bỏ-ẩn hội thoại THẬT (add-remove
    // server, bỏ ẩn lại ngay sau đó) để bắt response thật trong log.
    #[cfg(debug_assertions)]
    {
        let audit_ui = ui;
        use_hook(move || {
            let mode = std::env::var("ZALUX_LAYOUT_AUDIT").unwrap_or_default();
            if mode.is_empty() {
                return;
            }
            spawn(async move {
                // Chờ danh sách hội thoại nạp xong.
                for _ in 0..40 {
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    if !audit_ui.threads.read().is_empty() {
                        break;
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
                if mode == "3" {
                    // ---- Probe host hiddenconvers (no-op, vô hại) ----
                    let report = crate::api::probe_hidden_hosts().await;
                    println!("{report}");
                    println!("[puppet] probe done");
                }
                if mode == "4" {
                    // ---- Gọi thẳng api::conv (bỏ qua click path UI) ----
                    let tid = audit_ui
                        .threads
                        .read()
                        .iter()
                        .next()
                        .map(|t| t.id.clone())
                        .unwrap_or_default();
                    println!("[probe-conv] tid={tid} — bắt đầu");
                    let t0 = std::time::Instant::now();
                    match crate::api::conv(&tid, "pin", false).await {
                        Ok(()) => println!(
                            "[probe-conv] pin:false OK ({}ms)",
                            t0.elapsed().as_millis()
                        ),
                        Err(e) => println!(
                            "[probe-conv] pin:false ERR ({}ms): {e}",
                            t0.elapsed().as_millis()
                        ),
                    }
                    let t0 = std::time::Instant::now();
                    match crate::api::conv(&tid, "hide", true).await {
                        Ok(()) => println!(
                            "[probe-conv] hide:true OK ({}ms)",
                            t0.elapsed().as_millis()
                        ),
                        Err(e) => println!(
                            "[probe-conv] hide:true ERR ({}ms): {e}",
                            t0.elapsed().as_millis()
                        ),
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                    let t0 = std::time::Instant::now();
                    match crate::api::conv(&tid, "hide", false).await {
                        Ok(()) => println!(
                            "[probe-conv] hide:false OK ({}ms)",
                            t0.elapsed().as_millis()
                        ),
                        Err(e) => println!(
                            "[probe-conv] hide:false ERR ({}ms): {e}",
                            t0.elapsed().as_millis()
                        ),
                    }
                    println!("[probe-conv] done");
                }
                if mode == "5" {
                    // ---- Kiểm chứng riêng tư search: ẩn kèm PIN rồi audit ----
                    let click = |sel: &str| {
                        dioxus::document::eval(&format!(
                            "return await (async()=>{{const el={sel};if(!el)return 'not-found';el.dispatchEvent(new MouseEvent('click',{{bubbles:true}}));return 'ok';}})()"
                        ))
                    };
                    let r = click("document.querySelector('.thread-list:not(.search-results) .thread')")
                        .await
                        .unwrap_or_default();
                    println!("[puppet5] open first thread -> {r}");
                    tokio::time::sleep(std::time::Duration::from_millis(3000)).await;
                    // Đọc TÊN thread mục tiêu (hàng đầu có thể đổi thứ tự giữa các lần
                    // chạy) — audit sẽ dùng đúng tên này.
                    let target_name = dioxus::document::eval(
                        "return await (async()=>{const el=document.querySelector('.chat-title');return el?el.textContent.trim():'';})()",
                    )
                    .join::<String>()
                    .await
                    .unwrap_or_default();
                    println!("[puppet5] mục tiêu ẩn: \"{target_name}\"");
                    // Đo neo đáy chuẩn chat.zalo.me: gap đáy phải = 0 ngay sau mở.
                    let settle = dioxus::document::eval(
                        "return await (async()=>{const el=document.getElementById('msgs');if(!el)return 'no-msgs';const isColRev=getComputedStyle(el).flexDirection==='column-reverse';const gap=isColRev?Math.abs(el.scrollTop):(el.scrollHeight-el.scrollTop-el.clientHeight);return {gap:Math.round(gap), scrollH:el.scrollHeight, clientH:el.clientHeight, bottomCls:el.className};})()",
                    )
                    .join::<serde_json::Value>()
                    .await
                    .unwrap_or(serde_json::Value::Null);
                    println!("[puppet5] settle đo đáy: {settle}");
                    tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
                    let r = click("document.querySelector('button[title=\"Menu hội thoại\"]')")
                        .await
                        .unwrap_or_default();
                    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                    let r = click(
                        "[...document.querySelectorAll('.chat-menu .menu-row')].find(x=>/^(Ẩn|Bỏ ẩn) hội thoại/.test(x.textContent.trim()))",
                    )
                    .await
                    .unwrap_or_default();
                    println!("[puppet5] click Ẩn hội thoại -> {r}");
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    // Gõ PIN vào PinPad (input trong suốt) rồi bấm "Ẩn với mã".
                    // PIN lấy từ env ZALUX_TEST_PIN — không hardcode secret trong source.
                    let test_pin =
                        std::env::var("ZALUX_TEST_PIN").unwrap_or_else(|_| "0000".to_string());
                    let r = dioxus::document::eval(&format!(
                        "return await (async()=>{{const el=document.getElementById('pinpad-input');if(!el)return 'no-pinpad';el.__zlxAllowSet=true;el.value={test_pin:?};el.dispatchEvent(new Event('input',{{bubbles:true}}));return 'ok';}})()"
                    ))
                    .join::<String>()
                    .await
                    .unwrap_or_default();
                    println!("[puppet5] gõ PIN -> {r}");
                    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
                    let r = click("document.querySelector('.modal .btn.primary')")
                        .await
                        .unwrap_or_default();
                    println!("[puppet5] click Ẩn với mã -> {r}");
                    tokio::time::sleep(std::time::Duration::from_millis(5000)).await;
                    let set_q = |q: &str| {
                        dioxus::document::eval(&format!(
                            "return await (async()=>{{const el=document.getElementById('thread-search');if(!el)return 'no-input';el.__zlxAllowSet=true;el.focus();el.value={q:?};el.dispatchEvent(new Event('input',{{bubbles:true}}));return 'ok';}})()"
                        ))
                    };
                    let audit_rows = |target: &str| {
                        let name_js = serde_json::to_string(target).unwrap_or_default();
                        dioxus::document::eval(&format!(
                            r#"return await (async()=>{{
                                const root=document.querySelector('.thread-list.search-results');
                                if(!root) return {{error:'no-root'}};
                                const rows=[...root.children].map(el=>({{
                                    cls:String(el.className).slice(0,44), h:Math.round(el.getBoundingClientRect().height),
                                    txt:(el.textContent||'').trim().slice(0,30)}}));
                                const target={name_js};
                                const leak=rows.some(r=>target&&r.txt.includes(target));
                                let xoff='no-clear';
                                const clr=document.querySelector('.search-clear');
                                if(clr){{
                                    const cb=clr.getBoundingClientRect(); const sv=clr.querySelector('svg');
                                    if(sv){{const sb=sv.getBoundingClientRect(); xoff=Math.round((sb.left+sb.width/2)-(cb.left+cb.width/2));}}
                                }}
                                return {{rows:rows.slice(0,10), leakName:leak, clearXOffset:xoff}};
                            }})()"#
                        ))
                    };
                    // (a) TÊN → không được lộ gì (không còn hàng lock).
                    let _ = set_q(&target_name).join::<String>().await.unwrap_or_default();
                    tokio::time::sleep(std::time::Duration::from_millis(900)).await;
                    let audit = audit_rows(&target_name)
                        .join::<serde_json::Value>()
                        .await
                        .unwrap_or(serde_json::Value::Null);
                    println!("[puppet5] (a) q=tên: {audit}");
                    // (b) MÃ 4 SỐ → hội thoại ẩn hiện lên, click để mở (unlock tạm).
                    let _ = set_q(&test_pin).join::<String>().await.unwrap_or_default();
                    tokio::time::sleep(std::time::Duration::from_millis(900)).await;
                    let audit = audit_rows(&target_name)
                        .join::<serde_json::Value>()
                        .await
                        .unwrap_or(serde_json::Value::Null);
                    println!("[puppet5] (b) q=mã: {audit}");
                    let r = click(&format!(
                        "[...document.querySelectorAll('.thread-list.search-results .thread')].find(x=>x.textContent.includes({tn:?}))",
                        tn = target_name
                    ))
                    .await
                    .unwrap_or_default();
                    println!("[puppet5] (b) click hàng mã-mở-khoá -> {r}");
                    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                    let opened = dioxus::document::eval(
                        "return await (async()=>{const el=document.querySelector('.chat-title');return el?el.textContent.trim():'';})()",
                    )
                    .join::<String>()
                    .await
                    .unwrap_or_default();
                    println!("[puppet5] (b) đang mở chat: \"{opened}\"");
                    // (c) Click sang hội thoại khác → thu hồi unlock → tên lại vô hình.
                    let _ = set_q("").join::<String>().await.unwrap_or_default();
                    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                    // Đóng search về list thường rồi click hội thoại khác.
                    let r = click("document.querySelector('.search-close-btn')")
                        .await
                        .unwrap_or_default();
                    println!("[puppet5] (c) đóng search -> {r}");
                    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
                    let r = click("document.querySelector('.thread-list:not(.search-results) .thread')")
                        .await
                        .unwrap_or_default();
                    println!("[puppet5] (c) click hội thoại khác -> {r}");
                    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                    // Mở lại search bằng focus (click input) rồi gõ tên.
                    let _ = dioxus::document::eval(
                        "return await (async()=>{const el=document.getElementById('thread-search');if(el){el.dispatchEvent(new MouseEvent('click',{bubbles:true}));}return 'ok';})()",
                    )
                    .join::<String>()
                    .await
                    .unwrap_or_default();
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    let _ = set_q(&target_name).join::<String>().await.unwrap_or_default();
                    tokio::time::sleep(std::time::Duration::from_millis(900)).await;
                    let audit = audit_rows(&target_name)
                        .join::<serde_json::Value>()
                        .await
                        .unwrap_or(serde_json::Value::Null);
                    println!("[puppet5] (c) sau khi rời, q=tên: {audit}");
                    // Trả trạng thái: bỏ ẩn lại như user để.
                    let r = click("document.querySelector('button[title=\"Menu hội thoại\"]')")
                        .await
                        .unwrap_or_default();
                    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                    let r = click(
                        "[...document.querySelectorAll('.chat-menu .menu-row')].find(x=>/^(Ẩn|Bỏ ẩn) hội thoại/.test(x.textContent.trim()))",
                    )
                    .await
                    .unwrap_or_default();
                    println!("[puppet5] click bỏ ẩn -> {r}");
                    tokio::time::sleep(std::time::Duration::from_millis(4000)).await;
                    println!("[puppet5] done");
                }
                if mode == "2" {
                    // ---- Puppet ẩn/bỏ-ẩn thật ----
                    let click = |sel: &str| {
                        dioxus::document::eval(&format!(
                            "return await (async()=>{{const el={sel};if(!el)return 'not-found';el.dispatchEvent(new MouseEvent('click',{{bubbles:true}}));return 'ok';}})()"
                        ))
                    };
                    // Mở hội thoại đầu tiên để ChatMenu khả dụng.
                    let r = click("document.querySelector('.thread-list:not(.search-results) .thread')")
                        .await
                        .unwrap_or_default();
                    println!("[puppet] open first thread -> {r}");
                    // Để load_chat/sync-history (giữ session lock) chạy xong hẳn
                    // trước khi thử ẩn — lần trước request treo ngay cửa sổ này.
                    tokio::time::sleep(std::time::Duration::from_millis(7000)).await;
                    let r = click("document.querySelector('button[title=\"Menu hội thoại\"]')")
                        .await
                        .unwrap_or_default();
                    println!("[puppet] open chat menu -> {r}");
                    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                    let r = click(
                        "[...document.querySelectorAll('.chat-menu .menu-row')].find(x=> /^(Ẩn|Bỏ ẩn) hội thoại/.test(x.textContent.trim()))",
                    )
                    .await
                    .unwrap_or_default();
                    println!("[puppet] click Ẩn hội thoại -> {r}");
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    let r = click("document.querySelector('.modal .btn.danger')")
                        .await
                        .unwrap_or_default();
                    println!("[puppet] click Ẩn (không mã) -> {r}");
                    tokio::time::sleep(std::time::Duration::from_millis(6000)).await;
                    let state = dioxus::document::eval(
                        "return await (async()=>({hidden_hint: !!document.querySelector('.search-hidden-hint'), rows: document.querySelectorAll('.thread-list:not(.search-results) .thread').length, toast: (document.querySelector('.toast')||{}).textContent||''}))()",
                    )
                    .join::<serde_json::Value>()
                    .await
                    .unwrap_or(serde_json::Value::Null);
                    println!("[puppet] sau khi ẩn: {state}");
                    // Bỏ ẩn lại ngay.
                    let r = click("document.querySelector('button[title=\"Menu hội thoại\"]')")
                        .await
                        .unwrap_or_default();
                    println!("[puppet] reopen menu -> {r}");
                    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                    let r = click(
                        "[...document.querySelectorAll('.chat-menu .menu-row')].find(x=> /^(Ẩn|Bỏ ẩn) hội thoại/.test(x.textContent.trim()))",
                    )
                    .await
                    .unwrap_or_default();
                    println!("[puppet] click bỏ ẩn -> {r}");
                    tokio::time::sleep(std::time::Duration::from_millis(3500)).await;
                    let state = dioxus::document::eval(
                        "return await (async()=>({rows: document.querySelectorAll('.thread-list:not(.search-results) .thread').length, toast: (document.querySelector('.toast')||{}).textContent||''}))()",
                    )
                    .join::<serde_json::Value>()
                    .await
                    .unwrap_or(serde_json::Value::Null);
                    println!("[puppet] sau khi bỏ ẩn: {state}");
                    println!("[puppet] done");
                }
                for (label, q) in [("q1", "a"), ("q2", "an"), ("q3", "")] {
                    let setq = format!(
                        "return await (async()=>{{const el=document.getElementById('thread-search');if(!el)return 'no-input';el.focus();el.value={q:?};el.dispatchEvent(new Event('input',{{bubbles:true}}));return 'ok';}})()",
                    );
                    let step = dioxus::document::eval(&setq)
                        .join::<String>()
                        .await
                        .unwrap_or_default();
                    println!("[audit] {label} set q={q:?} -> {step}");
                    tokio::time::sleep(std::time::Duration::from_millis(900)).await;
                    let audit = dioxus::document::eval(
                        r#"return await (async()=>{
                            const root=document.querySelector('.thread-list.search-results');
                            if(!root) return {error:'no-root'};
                            const rows=[...root.children].map(el=>{
                                const r=el.getBoundingClientRect();
                                return {cls:String(el.className).slice(0,40), tag:el.tagName,
                                        x:Math.round(r.x), y:Math.round(r.y), w:Math.round(r.width), h:Math.round(r.height),
                                        txt:(el.textContent||'').trim().slice(0,26)};
                            });
                            const overlaps=[];
                            for(let i=1;i<rows.length;i++){
                                const a=rows[i-1], b=rows[i];
                                if(b.y < a.y + a.h - 2) overlaps.push({a:a.cls, b:b.cls, dy:Math.round(a.y+a.h-b.y)});
                            }
                            const rr=root.getBoundingClientRect();
                            // Chẩn đoán sâu: hàng search đầu tiên + hàng sidebar thường để đối chiếu.
                            const firstRow=root.querySelector('.thread');
                            const normRow=document.querySelector('.thread-list:not(.search-results) .thread');
                            const diag=(el)=>{
                                if(!el) return null;
                                const cs=getComputedStyle(el);
                                const r=el.getBoundingClientRect();
                                return {h:Math.round(r.height), display:cs.display, padding:cs.padding,
                                        html:el.outerHTML.slice(0,700),
                                        kids:[...el.children].map(k=>({cls:String(k.className).slice(0,30),h:Math.round(k.getBoundingClientRect().height)}))};
                            };
                            return {count:rows.length, rootH:Math.round(rr.height), scrollH:root.scrollHeight,
                                    rootCls:String(root.className), rows:rows.slice(0,40), overlaps,
                                    firstRowDiag:diag(firstRow), normalRowDiag:diag(normRow)};
                        })()"#,
                    )
                    .join::<serde_json::Value>()
                    .await
                    .unwrap_or(serde_json::Value::Null);
                    println!("[audit] {label} result={audit}");
                }
                println!("[audit] done");
            });
        });
    }

    // Góc xoay từng ảnh phiên trước (`zlx_media_rot_v2`, như media-rot.ts):
    // nạp một lần từ localStorage; mỗi lần xoay `media_rot_store` ghi lại.
    use_effect(move || {
        spawn(async move {
            let script = "(()=>{try{return JSON.parse(localStorage.getItem('zlx_media_rot_v2')||'{}')}catch(e){return {}}})()";
            if let Ok(map) = dioxus::document::eval(script)
                .join::<std::collections::HashMap<String, u32>>()
                .await
            {
                if !map.is_empty() {
                    let mut ui = ui;
                    ui.media_rot.set(map);
                }
            }
        });
    });

    // DEBUG UI (env `ZALUX_DEBUG_POLL=1`): sau render đầu, mở modal "Bình chọn"
    // với dữ liệu mẫu để chụp/kiểm tra giao diện trực tiếp. Dùng use_effect để
    // KHÔNG set signal trong lúc render (tránh vòng render).
    use_effect(move || {
        if std::env::var_os("ZALUX_DEBUG_POLL").is_none() {
            return;
        }
        let mut ui = ui;
        if ui.poll_detail_modal.peek().is_some() {
            return;
        }
        let mk = |id: i64, content: &str, votes: i64, voted: bool, voters: Vec<String>| {
            api::PollOption { id, content: content.to_string(), votes, voted, voters }
        };
        let poll = api::PollInfo {
            poll_id: 999_001,
            question: "Ăn gì hôm nay".to_string(),
            options: vec![
                mk(1, "Phở", 1, true, vec!["100589984".to_string()]),
                mk(2, "Cơm", 1, false, vec!["466795960".to_string()]),
            ],
            allow_multi: true,
            allow_add: true,
            is_anonymous: false,
            closed: false,
            total_votes: 2,
            expired_time: 0,
        };
        ui.poll_detail_modal.set(Some(api::PollModalState {
            poll,
            msg: api::Message::default(),
            creator: "Dô La".to_string(),
        }));
    });

    // GIF dạng video tự dừng khi ra khỏi viewport: chỉ quan sát các node `<video>` mới thêm
    // (KHÔNG chạy `querySelectorAll` trên toàn `document.body` khi hover/cuộn).
    use_effect(move || {
        let _ = document::eval(
            "(()=>{if(window.__zlxGifIO)return;window.__zlxGifIO=true;\
            const io=new IntersectionObserver((es)=>{for(const e of es){const v=e.target;\
            if(e.isIntersecting)v.play().catch(()=>{});else v.pause();}},{rootMargin:'120px'});\
            const watch=(root)=>{if(!root||root.nodeType!==1)return;\
            if(root.matches&&root.matches('video.msg-video.animated')){io.observe(root);return;}\
            if(root.querySelectorAll)root.querySelectorAll('video.msg-video.animated').forEach((v)=>io.observe(v));};\
            watch(document.body);\
            new MutationObserver((muts)=>{for(const m of muts){for(const n of m.addedNodes){watch(n);}}}).observe(document.body,{childList:true,subtree:true});})()",
        );
        // Bảo vệ bộ gõ tiếng Việt (fcitx5/ngosen/unikey/bamboo, ibus) trên MỌI ô input/textarea:
        // chặn lệnh ghi đè `.value` trễ từ Dioxus VDOM khi người dùng đang gõ nhanh hoặc đang composition,
        // chỉ cho phép ghi đè khi xoá rỗng (`""`), ô không focus, hoặc gọi tường minh qua `__zlxAllowSet`.
        let _ = document::eval(
            "(()=>{if(window.__zlxImeGuard)return;window.__zlxImeGuard=true;\
            const mark=(e)=>{const t=e.target;if(t&&(t.tagName==='INPUT'||t.tagName==='TEXTAREA')){t.__zlxLastInputAt=performance.now();}};\
            document.addEventListener('compositionstart',(e)=>{if(e.target){e.target.__zlxComposing=true;e.target.__zlxLastInputAt=performance.now();}},true);\
            document.addEventListener('compositionupdate',mark,true);\
            document.addEventListener('compositionend',(e)=>{if(e.target){e.target.__zlxComposing=false;e.target.__zlxLastInputAt=performance.now();}},true);\
            document.addEventListener('input',mark,true);\
            for(const Ctor of [HTMLInputElement,HTMLTextAreaElement]){\
              const desc=Object.getOwnPropertyDescriptor(Ctor.prototype,'value');\
              if(!desc||!desc.set||!desc.get)continue;\
              Object.defineProperty(Ctor.prototype,'value',{\
                configurable:true,enumerable:desc.enumerable,\
                get(){return desc.get.call(this);},\
                set(v){\
                  const next=String(v??'');\
                  const tp=this.tagName==='INPUT'?(this.type||'text').toLowerCase():'textarea';\
                  const isText=tp==='textarea'||tp==='text'||tp==='search'||tp==='email'||tp==='url'||tp==='tel'||tp==='password';\
                  if(isText&&!this.__zlxAllowSet&&next!==''&&this===document.activeElement){\
                    const dt=performance.now()-(this.__zlxLastInputAt||0);\
                    if(this.__zlxComposing||dt<220){return;}\
                  }\
                  desc.set.call(this,v);\
                }\
              });\
            }})()",
        );
        // Kéo thả mượt 120Hz bằng GPU compositor cho popup cuộc gọi 1-1 / nhóm / CallPill (không re-render Rust).
        let _ = document::eval(
            "(()=>{if(window.__zlxCallDrag)return;window.__zlxCallDrag=true;\
            let drag=null;\
            document.addEventListener('pointerdown',(e)=>{\
              if(e.button!==0)return;\
              const h=e.target&&e.target.closest&&e.target.closest('[data-drag-handle]');\
              if(!h)return;\
              if(e.target.closest('button,input,select,textarea,a,[data-no-drag]'))return;\
              const box=h.closest('[data-drag-box]');\
              if(!box||box.classList.contains('maximized'))return;\
              const ox=parseFloat(box.style.getPropertyValue('--drag-x'))||0;\
              const oy=parseFloat(box.style.getPropertyValue('--drag-y'))||0;\
              const r=box.getBoundingClientRect();\
              drag={box,sx:e.clientX,sy:e.clientY,ox,oy,baseL:r.left-ox,baseT:r.top-oy,w:r.width,h:r.height,pid:e.pointerId};\
              box.classList.add('is-dragging');\
              try{h.setPointerCapture(e.pointerId);}catch(_){}\
              e.preventDefault();\
            });\
            document.addEventListener('pointermove',(e)=>{\
              if(!drag||e.pointerId!==drag.pid)return;\
              const vw=window.innerWidth,vh=window.innerHeight;\
              let nx=drag.ox+(e.clientX-drag.sx);\
              let ny=drag.oy+(e.clientY-drag.sy);\
              const minX=8-drag.baseL,maxX=vw-drag.w-8-drag.baseL;\
              const minY=8-drag.baseT,maxY=vh-drag.h-8-drag.baseT;\
              if(maxX>=minX)nx=Math.max(minX,Math.min(maxX,nx));\
              if(maxY>=minY)ny=Math.max(minY,Math.min(maxY,ny));\
              drag.box.style.setProperty('--drag-x',Math.round(nx)+'px');\
              drag.box.style.setProperty('--drag-y',Math.round(ny)+'px');\
            });\
            const end=(e)=>{if(!drag||(e&&e.pointerId!==drag.pid))return;drag.box.classList.remove('is-dragging');drag=null;};\
            document.addEventListener('pointerup',end);\
            document.addEventListener('pointercancel',end);\
            let ep=null;\
            document.addEventListener('pointerdown',(e)=>{\
              if(e.button!==0)return;\
              const pill=e.target&&e.target.closest&&e.target.closest('[data-edge-pill]');\
              if(!pill)return;\
              if(e.target.closest('[data-no-drag]'))return;\
              const oy=parseFloat(pill.style.getPropertyValue('--pill-y'))||0;\
              const r=pill.getBoundingClientRect();\
              ep={pill,sy:e.clientY,oy,baseT:r.top-oy,h:r.height,pid:e.pointerId,moved:false};\
              try{pill.setPointerCapture(e.pointerId);}catch(_){}\
            });\
            document.addEventListener('pointermove',(e)=>{\
              if(!ep||e.pointerId!==ep.pid)return;\
              const dy=e.clientY-ep.sy;\
              if(!ep.moved&&Math.abs(dy)>5){ep.moved=true;ep.pill.classList.add('is-dragging');}\
              if(!ep.moved)return;\
              const minY=58-ep.baseT,maxY=window.innerHeight-ep.h-96-ep.baseT;\
              let ny=ep.oy+dy;\
              if(maxY>=minY)ny=Math.max(minY,Math.min(maxY,ny));\
              ep.pill.style.setProperty('--pill-y',Math.round(ny)+'px');\
            });\
            const endEp=(e)=>{\
              if(!ep||(e&&e.pointerId!==ep.pid))return;\
              const wasMoved=ep.moved;\
              ep.pill.classList.remove('is-dragging');\
              ep=null;\
              if(wasMoved){\
                const suppress=(ce)=>{ce.preventDefault();ce.stopPropagation();};\
                window.addEventListener('click',suppress,{capture:true,once:true});\
                setTimeout(()=>window.removeEventListener('click',suppress,{capture:true}),120);\
              }\
            };\
            document.addEventListener('pointerup',endEp);\
            document.addEventListener('pointercancel',endEp);})()",
        );
    });

    // Theo dõi trạng thái kiểm tra phiên ban đầu để tránh thu nhỏ về 400×640
    // rồi giật phóng lại 1180×780 khi mở app đã có phiên đăng nhập.
    let mut session_checked = use_signal(|| false);
    let boot_has_session = use_hook(|| system::startup_window_plan().has_saved_session);

    // Cửa sổ dọc gọn khi đăng nhập QR; mở rộng 3 pane sau khi có phiên.
    use_effect(move || {
        use dioxus::desktop::tao::dpi::Size;
        let logged = *ui.logged_in.read();
        let checked = *session_checked.read();
        let desktop = desktop.clone();
        if logged {
            desktop.set_min_inner_size(Some(Size::Logical(dioxus::desktop::LogicalSize::new(
                820.0, 560.0,
            ))));
            if desktop.inner_size().width < 1000 {
                // Ưu tiên khôi phục geometry người dùng đã lưu (chỉ layout
                // chat); fallback đúng hành vi cũ 1180×780.
                if !system::restore_saved_chat_size(&desktop) {
                    desktop.set_inner_size(dioxus::desktop::LogicalSize::new(1180.0, 780.0));
                }
            }
        } else if checked || !boot_has_session {
            desktop.set_min_inner_size(Some(Size::Logical(dioxus::desktop::LogicalSize::new(
                340.0, 500.0,
            ))));
            let cur = desktop.inner_size();
            let scale = desktop.scale_factor().max(1.0);
            let lw = cur.width as f64 / scale;
            let lh = cur.height as f64 / scale;
            if (lw - 400.0).abs() > 24.0 || (lh - 640.0).abs() > 24.0 {
                desktop.set_maximized(false);
                desktop.set_inner_size(dioxus::desktop::LogicalSize::new(400.0, 640.0));
            }
        }
    });

    // Tổng unread → badge tray / title (shell integration).
    // Không tính hội thoại đã ẩn hoặc đã tắt thông báo (chuẩn Zalo PC).
    use_effect(move || {
        let total: i64 = ui
            .threads
            .read()
            .iter()
            .filter(|t| !t.hidden && !t.muted)
            .map(|t| t.unread.max(0))
            .sum();
        system::SystemManager::set_unread(total);
    });

    // Khởi động: khôi phục phiên, rồi chạy event pump realtime.
    use_future(move || {
        // Clone Rc ra ngoài async block: closure FnMut được gọi lại khi
        // hot-reload; `desktop_pump` chỉ được borrow, `desktop_quit` chuyển
        // quyền sở hữu vào future mỗi lần chạy.
        let desktop_quit = desktop_pump.clone();
        async move {
        let mut ui = ui;
        let st = api::restore().await;
        if st
            .get("logged_in")
            .and_then(|x| x.as_bool())
            .unwrap_or(false)
        {
            let uid = st
                .get("uid")
                .and_then(|x| x.as_str())
                .unwrap_or("?")
                .to_string();
            ui.account.set(format!("uid {uid}"));
            ui.my_uid.set(uid);
            ui.logged_in.set(true);
            session_checked.set(true);
            // Tầng 1 tức thì (< 10ms): dựng sidebar & mở hội thoại đầu từ SQLite cục bộ,
            // sau đó chạy `load_threads` mạng ở nền để event pump realtime khởi chạy NGAY lập tức!
            hydrate_threads_local_instant(ui).await;
            load_emoji(ui);
            load_me(ui);
            spawn(load_threads(ui));
        } else {
            session_checked.set(true);
            start_qr(ui);
        }

        let Some(mut rx) = api::take_events() else {
            return;
        };
        while let Some((ev, payload)) = rx.recv().await {
            // Quit từ tray: đóng qua DesktopService (đường exit chuẩn của
            // dioxus), mark_quitting để delete-event không chặn lại.
            if ev == "system-event"
                && payload.get("action").and_then(|x| x.as_str()) == Some("quit")
            {
                system::mark_quitting();
                desktop_quit.close();
                continue;
            }
            handle_event(ui, &ev, payload);
        }
        }
    });

    // Làm mới danh sách hội thoại định kỳ (presence + tin lỡ).
    use_future(move || async move {
        loop {
            tokio::time::sleep(Duration::from_secs(45)).await;
            if *ui.logged_in.read() {
                load_threads(ui).await;
            }
        }
    });

    // Chọn hội thoại → nạp lịch sử. Reset các state bám màn hình trước.
    use_effect(move || {
        let active = ui.active.read().clone();
        let logged = *ui.logged_in.read();
        if logged {
            if let Some(tid) = active {
                let mut ui = ui;
                ui.at_bottom.set(true);
                ui.msg_menu.set(None);
                ui.menu_more.set(false);
                ui.react_for.set(None);
                ui.react_detail.set(None);
                ui.msg_detail.set(None);
                ui.flash_ts.set(0);
                // group_info của hội thoại TRƯỚC không được dính sang hội thoại
                // mới — nếu không avatar thành viên nhóm A khớp nhầm tên người
                // ở nhóm B (bug avatar nhóm sai người).
                ui.group_info.set(api::GroupInfo::default());
                spawn(load_chat(ui, tid));
            }
        }
    });

    // Mở panel thông tin → nạp media/pinned/reminders.
    use_effect(move || {
        let show = *ui.show_info.read();
        let _active = ui.active.read().clone();
        if show {
            load_info_now(ui);
        }
    });

    let (theme_attr, font_attr) = {
        let cfg = ui.shell_settings.read();
        (cfg.theme.clone(), cfg.font_size.clone())
    };

    rsx! {
        if api::zasset_enabled() {
            link { rel: "stylesheet", href: "zasset://localhost/app.css" }
            link { rel: "stylesheet", href: "zasset://localhost/rich.css" }
        } else {
            style { "{CSS}" }
            style { "{RICH_CSS}" }
        }
        style { "{ui.emoji_css}" }
        div {
            class: "app-root",
            "data-theme": "{theme_attr}",
            "data-font": "{font_attr}",
            onkeydown: move |e| {
                if e.key() == Key::Escape {
                    let mut ui = ui;
                    let has_overlay = ui.side_ctx.peek().is_some()
                        || ui.thread_menu.peek().is_some()
                        || *ui.thread_mute_sub.peek()
                        || ui.msg_menu.peek().is_some()
                        || *ui.menu_more.peek()
                        || ui.react_for.peek().is_some()
                        || *ui.react_more_open.peek()
                        || *ui.chat_menu.peek()
                        || *ui.sticker_open.peek()
                        || *ui.composer_fmt_open.peek()
                        || *ui.group_popup_open.peek()
                        || *ui.group_call_invite_open.peek()
                        || *ui.group_call_pick_open.peek()
                        || ui.forward_for.peek().is_some()
                        || ui.forward_batch.peek().is_some()
                        || ui.msg_preview_modal.peek().is_some()
                        || ui.reminder_detail.peek().is_some()
                        || ui.sticker_preview_pack.peek().is_some()
                        || ui.poll_detail_modal.peek().is_some()
                        || *ui.poll_modal_open.peek()
                        || ui.lightbox.peek().is_some()
                        || *ui.settings_open.peek()
                        || *ui.sync_open.peek()
                        || *ui.logout_confirm.peek()
                        || ui.person_card.peek().is_some()
                        || ui.react_detail.peek().is_some()
                        || ui.msg_detail.peek().is_some()
                        || *ui.chat_search_open.peek()
                        || *ui.create_group_open.peek()
                        || *ui.invite_group_open.peek()
                        || ui.add_to_group_for.peek().is_some()
                        || ui.confirm_thread_act.peek().is_some()
                        || ui.hide_conv_for.peek().is_some()
                        || *ui.search_open.peek()
                        || *ui.select_mode.peek()
                        || *ui.side_filter_open.peek();

                    if has_overlay {
                        if *ui.sticker_open.peek() { ui.sticker_open.set(false); }
                        if *ui.composer_fmt_open.peek() { ui.composer_fmt_open.set(false); }
                        if ui.react_for.peek().is_some() { ui.react_for.set(None); }
                        if *ui.react_more_open.peek() { ui.react_more_open.set(false); }
                        if *ui.chat_menu.peek() { ui.chat_menu.set(false); }
                        if ui.forward_for.peek().is_some() { ui.forward_for.set(None); }
                        if ui.forward_batch.peek().is_some() { ui.forward_batch.set(None); }
                        if *ui.settings_open.peek() { ui.settings_open.set(false); }
                        if *ui.sync_open.peek() { ui.sync_open.set(false); }
                        if *ui.logout_confirm.peek() { ui.logout_confirm.set(false); }
                        if ui.lightbox.peek().is_some() { ui.lightbox.set(None); }
                        if ui.person_card.peek().is_some() { ui.person_card.set(None); }
                        if ui.msg_menu.peek().is_some() { ui.msg_menu.set(None); }
                        if *ui.menu_more.peek() { ui.menu_more.set(false); }
                        if ui.react_detail.peek().is_some() { ui.react_detail.set(None); }
                        if ui.msg_detail.peek().is_some() { ui.msg_detail.set(None); }
                        if *ui.chat_search_open.peek() { ui.chat_search_open.set(false); }
                        if *ui.create_group_open.peek() { ui.create_group_open.set(false); }
                        if *ui.invite_group_open.peek() { ui.invite_group_open.set(false); }
                        if *ui.poll_modal_open.peek() { ui.poll_modal_open.set(false); }
                        if ui.poll_detail_modal.peek().is_some() {
                            ui.poll_detail_modal.set(None);
                            if *ui.poll_detail_edit.peek() { ui.poll_detail_edit.set(false); }
                        }
                        if *ui.group_popup_open.peek() {
                            ui.group_popup_open.set(false);
                            if *ui.group_popup_settings.peek() { ui.group_popup_settings.set(false); }
                            if *ui.group_popup_members.peek() { ui.group_popup_members.set(false); }
                        }
                        if *ui.group_call_invite_open.peek() { ui.group_call_invite_open.set(false); }
                        if *ui.group_call_pick_open.peek() { ui.group_call_pick_open.set(false); }
                        if ui.msg_preview_modal.peek().is_some() { ui.msg_preview_modal.set(None); }
                        if ui.reminder_detail.peek().is_some() { ui.reminder_detail.set(None); }
                        if ui.sticker_preview_pack.peek().is_some() {
                            ui.sticker_preview_pack.set(None);
                            if ui.sticker_preview_detail.peek().is_some() {
                                ui.sticker_preview_detail.set(None);
                            }
                        }
                        if ui.thread_menu.peek().is_some() { ui.thread_menu.set(None); }
                        if *ui.thread_mute_sub.peek() { ui.thread_mute_sub.set(false); }
                        if ui.side_ctx.peek().is_some() { ui.side_ctx.set(None); }
                        if ui.add_to_group_for.peek().is_some() { ui.add_to_group_for.set(None); }
                        if ui.confirm_thread_act.peek().is_some() { ui.confirm_thread_act.set(None); }
                        if ui.hide_conv_for.peek().is_some() { ui.hide_conv_for.set(None); }
                        if *ui.side_filter_open.peek() { ui.side_filter_open.set(false); }
                        if *ui.select_mode.peek() {
                            ui.select_mode.set(false);
                            if !ui.selected_msgs.peek().is_empty() {
                                ui.selected_msgs.set(Vec::new());
                            }
                        }
                        if *ui.search_open.peek() {
                            ui.search_open.set(false);
                            ui.search.set(String::new());
                            ui.search_msg_filter.set(None);
                        }
                    } else if *ui.show_info.peek() {
                        ui.show_info.set(false);
                    }
                    system::sound::stop_preview();
                } else if (e.modifiers().ctrl() || e.modifiers().meta()) && e.modifiers().shift() {
                    if matches!(e.key(), Key::Character(ref c) if c.eq_ignore_ascii_case("i")) {
                        e.prevent_default();
                        dioxus::desktop::window().devtool();
                    } else if matches!(e.key(), Key::Character(ref c) if c.eq_ignore_ascii_case("p")) {
                        e.prevent_default();
                        let mut ui = ui;
                        let cur = *ui.settings_open.read();
                        if cur {
                            system::sound::stop_preview();
                        }
                        ui.settings_open.set(!cur);
                    }
                } else if (e.modifiers().ctrl() || e.modifiers().meta()) && !e.modifiers().shift() {
                    match e.key() {
                        Key::Character(ref c) if c.eq_ignore_ascii_case("k") => {
                            e.prevent_default();
                            let mut ui = ui;
                            ui.rail_tab.set(0);
                            ui.search_open.set(true);
                            let _ = document::eval("document.getElementById('thread-search')?.focus();");
                        }
                        Key::Character(ref c) if c.eq_ignore_ascii_case("f") => {
                            e.prevent_default();
                            let mut ui = ui;
                            if ui.active.read().is_some() {
                                ui.chat_search_open.set(true);
                                spawn(async move {
                                    tokio::time::sleep(Duration::from_millis(20)).await;
                                    let _ = document::eval(
                                        "document.getElementById('chat-search-input')?.focus();",
                                    );
                                });
                            } else {
                                let _ = document::eval(
                                    "document.getElementById('thread-search')?.focus();",
                                );
                            }
                        }
                        _ => {}
                    }
                }
            },
            div { class: "app-body",
                if *ui.logged_in.read() {
                    ui::Shell { ui }
                } else if !*session_checked.read() && boot_has_session {
                    div { class: "boot-splash",
                        ui::common::Logo { size: 54, class: "boot-logo".to_string() }
                    }
                } else {
                    ui::login::Login { ui }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Sự kiện realtime
// ---------------------------------------------------------------------------

fn handle_event(mut ui: Ui, ev: &str, payload: Value) {
    match ev {
        "qr-status" => {
            let state = payload.get("state").and_then(|x| x.as_str()).unwrap_or("");
            if let Some(img) = payload.get("qr_image").and_then(|x| x.as_str()) {
                if !img.is_empty() {
                    ui.qr_image.set(Some(img.to_string()));
                }
            }
            if let Some(name) = payload.get("name").and_then(|x| x.as_str()) {
                if !name.is_empty() {
                    ui.qr_name.set(name.to_string());
                }
            }
            if let Some(av) = payload.get("avatar").and_then(|x| x.as_str()) {
                if !av.is_empty() {
                    ui.qr_avatar.set(av.to_string());
                }
            }
            match state {
                "waiting" => {
                    if ui.qr_msg.read().is_empty() {
                        ui.qr_msg.set(
                            crate::i18n::t(
                                ui.lang(),
                                "Quét mã bằng Zalo trên điện thoại",
                                "Scan the QR code with Zalo on your phone",
                            )
                            .into(),
                        );
                    }
                }
                "scanned" => {
                    ui.qr_msg.set(
                        crate::i18n::t(
                            ui.lang(),
                            "Đã quét, xác nhận trên điện thoại",
                            "Scanned — confirm on your phone",
                        )
                        .into(),
                    );
                }
                "confirmed" => {
                    ui.qr_msg.set(
                        crate::i18n::t(
                            ui.lang(),
                            "Đã xác nhận, đang đăng nhập…",
                            "Confirmed, logging in…",
                        )
                        .into(),
                    );
                }
                "expired" => {
                    ui.qr_image.set(None);
                    ui.qr_msg.set(
                        crate::i18n::t(
                            ui.lang(),
                            "Mã QR đã hết hạn, đang lấy mã mới…",
                            "QR code expired, fetching a new one…",
                        )
                        .into(),
                    );
                    spawn(async move {
                        tokio::time::sleep(Duration::from_millis(800)).await;
                        if !*ui.logged_in.read() {
                            start_qr(ui);
                        }
                    });
                }
                "cancelled" => {
                    ui.qr_image.set(None);
                    ui.qr_msg.set(
                        crate::i18n::t(ui.lang(), "Đã huỷ đăng nhập", "Login cancelled").into(),
                    );
                }
                "error" => {
                    ui.qr_image.set(None);
                    ui.qr_err.set(true);
                    let fallback = crate::i18n::t(
                        ui.lang(),
                        "Đăng nhập lỗi, thử lại",
                        "Login failed, please try again",
                    );
                    let msg = payload
                        .get("message")
                        .and_then(|x| x.as_str())
                        .unwrap_or(fallback);
                    ui.qr_msg.set(msg.to_string());
                }
                _ => {}
            }
        }
        "qr-done" => {
            let uid = payload
                .get("uid")
                .and_then(|x| x.as_str())
                .unwrap_or("?")
                .to_string();
            let auto_sync = payload
                .get("auto_sync")
                .and_then(|x| x.as_bool())
                .unwrap_or(false);
            // Xoá sạch cache UI/RAM của tài khoản cũ trước khi nạp tài khoản mới.
            clear_all_app_caches();
            ui.threads.set(Vec::new());
            ui.active.set(None);
            ui.messages.set(Vec::new());
            ui.pinned.set(Vec::new());
            ui.media.set(api::Media::default());
            ui.group_info.set(api::GroupInfo::default());
            ui.reminders.set(Vec::new());
            ui.todos.set(Vec::new());
            ui.saved_packs.set(api::saved_packs());
            ui.sticker_recent.set(api::recent_stickers());
            ui.owned_packs.set(Vec::new());
            ui.sticker_packs.set(Vec::new());
            ui.conv_labels.set(Vec::new());
            ui.stranger_filter.set(false);
            ui.group_popup_open.set(false);
            ui.group_popup_settings.set(false);
            ui.group_popup_members.set(false);
            ui.recent_searches.set(Vec::new());
            ui.unlocked_hidden.set(Default::default());
            ui.account.set(format!("uid {uid}"));
            ui.my_uid.set(uid);
            ui.logged_in.set(true);
            load_emoji(ui);
            ui.qr_image.set(None);
            ui.qr_msg.set(String::new());
            // Seed rail từ dữ liệu vừa quét (tên/avatar thật của phiên), me-v2
            // sẽ thay chính xác ngay sau đó.
            ui.me.set(api::MeProfile {
                name: ui.qr_name.read().clone(),
                avatar: ui.qr_avatar.read().clone(),
                ..Default::default()
            });
            ui.qr_name.set(String::new());
            ui.qr_avatar.set(String::new());
            if auto_sync {
                let lang = ui.lang();
                ui.sync_open.set(true);
                ui.sync_msg.set(
                    crate::i18n::t(
                        lang,
                        "Đang kết nối để đồng bộ tin nhắn từ điện thoại…",
                        "Connecting to sync messages from your phone…",
                    )
                    .into(),
                );
                ui.sync_progress.set(SyncProgress {
                    running: true,
                    phase: "conversation".into(),
                    status: crate::i18n::t(
                        lang,
                        "Đang chuẩn bị đồng bộ từ điện thoại…",
                        "Preparing to sync from your phone…",
                    )
                    .into(),
                    percent: 5,
                    ..Default::default()
                });
            }
            toast(
                ui,
                crate::i18n::t(ui.lang(), "Đã đăng nhập", "Logged in"),
                false,
            );
            load_me(ui);
            spawn(async move { load_threads(ui).await });
        }
        "chat-event" => handle_chat_event(ui, payload),
        "upload-progress" => {
            let id = payload.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let done = payload.get("done").and_then(|x| x.as_i64()).unwrap_or(0);
            let total = payload.get("total").and_then(|x| x.as_i64()).unwrap_or(0);
            if id.is_empty() {
                return;
            }
            {
                let mut map = ui.uploads.write();
                map.insert(id.clone(), (done, total));
            }
            if total > 0 && done >= total {
                // Xoá chip sau 1.2s để người dùng kịp thấy hoàn tất.
                spawn(async move {
                    tokio::time::sleep(Duration::from_millis(1200)).await;
                    let mut map = ui.uploads.write();
                    map.remove(&id);
                });
            }
        }
        "call-state" => {
            let state = payload.get("state").and_then(|x| x.as_str()).unwrap_or("");
            if state.is_empty() {
                return;
            }
            if state == "incoming" {
                system::sound::start_ringtone_loop();
            } else {
                system::sound::stop_ringtone_loop();
            }
            let incoming_cid = payload
                .get("call_id")
                .and_then(|v| {
                    v.as_u64()
                        .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
                })
                .unwrap_or(0);
            let prev = ui.call_state.read().clone();
            let is_fresh = matches!(state, "incoming" | "calling")
                && prev
                    .as_ref()
                    .map(|p| p.call_id == 0 || (incoming_cid != 0 && p.call_id != incoming_cid) || matches!(p.state.as_str(), "ended" | "incoming-ended"))
                    .unwrap_or(true);
            let mut c = if is_fresh {
                // Nếu vừa khởi tạo cuộc gọi đi (`start_call_with_peer` với `call_id == 0`),
                // giữ lại tên/avatar/peer_uid đã có trước đó để không bị chớp trắng.
                let mut fresh = CallUi {
                    peer_cam_on: true,
                    ..Default::default()
                };
                if state == "calling" {
                    if let Some(p) = prev.as_ref().filter(|x| x.call_id == 0 && x.state == "calling") {
                        fresh.peer_uid = p.peer_uid.clone();
                        fresh.name = p.name.clone();
                        fresh.avatar = p.avatar.clone();
                        fresh.video = p.video;
                        fresh.cam_on = p.cam_on;
                    }
                }
                fresh
            } else {
                prev.unwrap_or_else(|| CallUi {
                    peer_cam_on: true,
                    ..Default::default()
                })
            };
            c.state = state.to_string();
            if incoming_cid != 0 {
                c.call_id = incoming_cid;
            }
            if let Some(v) = payload.get("video").and_then(|x| x.as_bool()) {
                c.video = v;
                if state == "incoming" || state == "calling" {
                    c.cam_on = v;
                }
            }
            if let Some(v) = payload.get("cam_on").and_then(|x| x.as_bool()) {
                c.cam_on = v;
            }
            if let Some(v) = payload.get("speaker_off").and_then(|x| x.as_bool()) {
                c.speaker_off = v;
            }
            if let Some(v) = payload.get("muted").and_then(|x| x.as_bool()) {
                c.muted = v;
            }
            if let Some(e) = payload.get("error").and_then(|x| x.as_str()) {
                c.error = e.to_string();
            } else if is_fresh {
                c.error.clear();
            }
            if let Some(n) = payload.get("name").and_then(|x| x.as_str()) {
                if !n.trim().is_empty() {
                    c.name = n.trim().to_string();
                }
            }
            if let Some(a) = payload.get("avatar").and_then(|x| x.as_str()) {
                if !a.trim().is_empty() {
                    c.avatar = a.trim().to_string();
                }
            }
            let peer = payload
                .get("peer_uid")
                .and_then(|x| x.as_str())
                .unwrap_or("");
            if !peer.is_empty() {
                c.peer_uid = peer.to_string();
                let t = ui.threads.read().iter().find(|t| t.id == peer).cloned();
                if let Some(t) = t {
                    if c.name.is_empty() {
                        c.name = t.name;
                    }
                    if c.avatar.is_empty() {
                        c.avatar = t.avatar;
                    }
                }
            }
            if c.name.is_empty() && !c.peer_uid.is_empty() {
                c.name = crate::i18n::t(ui.lang(), "Cuộc gọi Zalo", "Zalo Call").to_string();
            }
            if state == "connected" && c.started_ms == 0 {
                c.started_ms = crate::ui::common::now_ms();
            }
            let terminal = state == "ended" || state == "incoming-ended";
            let sync_peer_after_call = c.peer_uid.clone();
            if terminal {
                c.minimized = false;
                c.maximized = false;
                c.has_remote_video = false;
                c.has_local_video = false;
                crate::ui::active_call_window::push_video_frame("1v1-peer", 0, 0, 0);
                crate::ui::active_call_window::push_video_frame("1v1-local", 0, 0, 0);
            }
            ui.call_state.set(Some(c));
            if terminal {
                // Sau khi tắt máy ~1.2s, chủ động đồng bộ lại lịch sử tin nhắn của đối phương
                // để bong bóng lịch sử cuộc gọi (`recommened.calltime`) từ server hiện ngay.
                if !sync_peer_after_call.is_empty() {
                    let peer_ref = sync_peer_after_call.clone();
                    spawn(async move {
                        tokio::time::sleep(Duration::from_millis(1200)).await;
                        api::invalidate_thread_msg_cache(&peer_ref);
                        if ui.active.read().as_deref() == Some(peer_ref.as_str()) {
                            load_chat(ui, peer_ref.clone()).await;
                        } else {
                            let _ = api::history(&peer_ref).await;
                        }
                        load_threads(ui).await;
                    });
                }
                spawn(async move {
                    tokio::time::sleep(Duration::from_millis(2200)).await;
                    let ended = ui
                        .call_state
                        .read()
                        .as_ref()
                        .map(|s| s.state == "ended" || s.state == "incoming-ended")
                        .unwrap_or(false);
                    if ended {
                        ui.call_state.set(None);
                    }
                });
            }
        }
        "call-video" => {
            let seq = payload.get("seq").and_then(|x| x.as_u64()).unwrap_or(0);
            let w = payload.get("width").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            let h = payload.get("height").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            let cid = payload.get("call_id").and_then(|x| x.as_u64());
            let mut updated_call = None;
            {
                let cur = ui.call_state.read();
                if let Some(c) = cur.as_ref() {
                    if cid.is_some() && cid != Some(c.call_id) {
                        return;
                    }
                    if c.state != "connected" && c.state != "connecting" {
                        return;
                    }
                    // Đẩy frame Zero-VDOM thẳng tới <canvas> của cửa sổ Call độc lập!
                    crate::ui::active_call_window::push_video_frame("1v1-peer", seq, w, h);

                    let has_vid = seq > 0;
                    let want_portrait = if w > 0 && h > 0 {
                        (w as f64 / h as f64) < 1.15
                    } else {
                        c.is_portrait
                    };
                    let orient_changed = w > 0 && h > 0 && want_portrait != c.is_portrait;
                    if c.has_remote_video != has_vid
                        || (has_vid && !c.peer_cam_on)
                        || (c.video_w == 0 && w > 0)
                        || orient_changed
                    {
                        let mut next = c.clone();
                        next.has_remote_video = has_vid;
                        if has_vid {
                            next.peer_cam_on = true;
                        }
                        if w > 0 && h > 0 {
                            next.video_w = w;
                            next.video_h = h;
                            if want_portrait != next.is_portrait {
                                next.portrait_streak = next.portrait_streak.saturating_add(1);
                                if next.portrait_streak >= 3
                                    || next.started_ms == 0
                                    || !c.has_remote_video
                                {
                                    next.is_portrait = want_portrait;
                                    next.portrait_streak = 0;
                                }
                            } else {
                                next.portrait_streak = 0;
                            }
                        }
                        updated_call = Some(next);
                    }
                }
            }
            if let Some(next) = updated_call {
                ui.call_state.set(Some(next));
            }
        }
        "call-local-video" => {
            let seq = payload.get("seq").and_then(|x| x.as_u64()).unwrap_or(0);
            let w = payload.get("width").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            let h = payload.get("height").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            let cid = payload.get("call_id").and_then(|x| x.as_u64());
            let mut next_call = None;
            {
                let cur = ui.call_state.read();
                if let Some(c) = cur.as_ref() {
                    if cid.is_some() && cid != Some(c.call_id) {
                        return;
                    }
                    crate::ui::active_call_window::push_video_frame("1v1-local", seq, w, h);
                    let has_local = seq > 0;
                    if c.has_local_video != has_local {
                        let mut next = c.clone();
                        next.has_local_video = has_local;
                        next_call = Some(next);
                    }
                }
            }
            if let Some(next) = next_call {
                ui.call_state.set(Some(next));
            }
        }
        "call-peer-cam" => {
            let on = payload
                .get("on")
                .or_else(|| payload.get("cam_on"))
                .and_then(|x| x.as_bool())
                .unwrap_or(true);
            let cur = ui.call_state.read().clone();
            if let Some(mut c) = cur {
                c.peer_cam_on = on;
                if on {
                    c.video = true;
                } else {
                    c.has_remote_video = false;
                    zalo_app::call_video::clear_live_frame("1v1-peer");
                    crate::ui::active_call_window::push_video_frame("1v1-peer", 0, 0, 0);
                }
                ui.call_state.set(Some(c));
            }
        }
        "call-peer-mute" => {
            let muted = payload
                .get("muted")
                .and_then(|x| x.as_bool())
                .unwrap_or(false);
            let cur = ui.call_state.read().clone();
            if let Some(mut c) = cur {
                c.peer_muted = muted;
                ui.call_state.set(Some(c));
            }
        }
        "group-call-state" => {
            let state = payload
                .get("state")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            if state.is_empty() {
                return;
            }
            if state == "incoming" {
                system::sound::start_ringtone_loop();
            } else {
                system::sound::stop_ringtone_loop();
            }
            let mut g = GroupUi {
                call_id: json_id(payload.get("call_id")),
                conv_id: json_id(payload.get("conv_id")),
                host_id: json_id(payload.get("host_id")),
                state,
                name: payload
                    .get("name")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string(),
                avatar: payload
                    .get("avatar")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string(),
                video: payload
                    .get("video")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false),
                muted: payload
                    .get("muted")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false),
                speaker_off: payload
                    .get("speaker_off")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false),
                cam_on: payload
                    .get("cam_on")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false),
                sharing_screen: payload
                    .get("sharing_screen")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false),
                started_ms: payload
                    .get("started_ms")
                    .and_then(|x| x.as_i64())
                    .unwrap_or(0),
                error: payload
                    .get("error")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string(),
                has_media: payload
                    .get("has_media")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false),
                count: payload.get("count").and_then(|x| x.as_i64()).unwrap_or(0),
                ..Default::default()
            };
            if let Some(arr) = payload.get("members").and_then(|x| x.as_array()) {
                for m in arr {
                    g.members.push(GroupMemberUi {
                        id: json_id(m.get("id")),
                        name: m
                            .get("name")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string(),
                        avatar: m
                            .get("avatar")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string(),
                        muted: m.get("muted").and_then(|x| x.as_bool()).unwrap_or(false),
                        video: m.get("video").and_then(|x| x.as_bool()).unwrap_or(false),
                        call_state: m.get("callState").and_then(|x| x.as_i64()).unwrap_or(0),
                        me: m.get("self").and_then(|x| x.as_bool()).unwrap_or(false),
                    });
                }
            }
            let prev = ui.group_call.read().clone();
            if let Some(p) = prev {
                if p.call_id == g.call_id {
                    g.speaking = p.speaking;
                    g.minimized = p.minimized;
                    g.maximized = p.maximized;
                }
            }
            let live: std::collections::HashSet<u32> = g
                .members
                .iter()
                .filter_map(|m| m.id.parse::<u32>().ok())
                .collect();
            g.speaking.retain(|ssrc| live.contains(ssrc));
            ui.group_call.set(Some(g));
        }
        "group-call-video" => {
            let Some(ssrc) = payload.get("ssrc").and_then(|x| x.as_u64()) else {
                return;
            };
            let seq = payload.get("seq").and_then(|x| x.as_u64()).unwrap_or(0);
            let w = payload.get("width").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            let h = payload.get("height").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            let cid = json_id(payload.get("call_id"));
            if let Some(g) = ui.group_call.read().as_ref() {
                if !cid.is_empty() && cid != g.call_id {
                    return;
                }
                let slot = format!("grp-{ssrc}");
                crate::ui::active_call_window::push_video_frame(&slot, seq, w, h);
            }
        }
        "group-call-local-video" => {
            let seq = payload.get("seq").and_then(|x| x.as_u64()).unwrap_or(0);
            let w = payload.get("width").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            let h = payload.get("height").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            let cid = json_id(payload.get("call_id"));
            if let Some(g) = ui.group_call.read().as_ref() {
                if !cid.is_empty() && !g.call_id.is_empty() && cid != g.call_id {
                    return;
                }
                crate::ui::active_call_window::push_video_frame("grp-local", seq, w, h);
            }
        }
        "group-call-level" => {
            let level = payload.get("level").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
            crate::ui::active_call_window::push_mic_level(level);
        }
        "group-call-speaking" => {
            let Some(ssrc) = payload.get("ssrc").and_then(|x| x.as_u64()) else {
                return;
            };
            let on = payload.get("on").and_then(|x| x.as_bool()).unwrap_or(false);
            let cur = ui.group_call.read().clone();
            if let Some(mut g) = cur {
                g.speaking.retain(|s| *s != ssrc as u32);
                if on {
                    g.speaking.push(ssrc as u32);
                }
                ui.group_call.set(Some(g));
            }
        }
        "group-call-ended" => {
            system::sound::stop_ringtone_loop();
            let id = json_id(payload.get("call_id"));
            let mut sync_group_id = json_id(
                payload
                    .get("conv_id")
                    .or_else(|| payload.get("group_id")),
            );
            let cur = ui.group_call.read().clone();
            if let Some(g) = cur {
                if sync_group_id.is_empty() {
                    sync_group_id = g.conv_id.clone();
                }
                if id.is_empty() || g.call_id == id {
                    ui.group_call.set(None);
                }
            }
            // Sau khi kết thúc cuộc gọi nhóm ~1.5s, chủ động đồng bộ lại lịch sử tin nhắn nhóm
            // (WS queue 511 + /api/group/history) để thẻ cuộc gọi nhóm & dòng "Cuộc gọi nhóm đã kết thúc" hiện ngay.
            if !sync_group_id.is_empty() {
                let gid_ref = sync_group_id.clone();
                spawn_forever(async move {
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                    api::invalidate_thread_msg_cache(&gid_ref);
                    if ui.active.read().as_deref() == Some(gid_ref.as_str()) {
                        load_chat(ui, gid_ref.clone()).await;
                    } else {
                        let _ = api::history(&gid_ref).await;
                    }
                    load_threads(ui).await;
                });
            }
        }
        "data-wiped" => {
            reset_session(ui);
        }
        "sync-progress" => {
            let prog = SyncProgress::from_value(&payload);
            let chunk_done = payload.get("chunk_done").and_then(|x| x.as_u64());
            ui.sync_msg.set(sync_summary(&payload));
            ui.sync_progress.set(prog.clone());
            // Không spam `load_threads` liên tục trong lúc đồng bộ:
            // chỉ nạp lại sidebar 1 lần ngay khi xong Chunk 0 (25 hội thoại mới nhất),
            // 1 lần cuối khi hoàn tất, hoặc tối đa 12 giây/lần khi chạy nền dài.
            static LAST_SYNC_RELOAD: std::sync::OnceLock<std::sync::Mutex<(Option<u64>, std::time::Instant)>> =
                std::sync::OnceLock::new();
            let is_final = prog.done && !prog.running;
            let should_refresh = if is_final {
                true
            } else if prog.running {
                LAST_SYNC_RELOAD
                    .get_or_init(|| {
                        std::sync::Mutex::new((None, std::time::Instant::now() - Duration::from_secs(20)))
                    })
                    .lock()
                    .map(|mut state| {
                        let first_chunk_ready = chunk_done == Some(0) && state.0 != Some(0);
                        let periodic = state.1.elapsed() >= Duration::from_secs(12) && prog.messages > 0;
                        if first_chunk_ready || periodic {
                            state.0 = chunk_done;
                            state.1 = std::time::Instant::now();
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false)
            } else {
                false
            };
            if should_refresh {
                let active = ui.active.read().clone();
                spawn(async move {
                    load_threads(ui).await;
                    if is_final {
                        if let Some(tid) = active {
                            reload_chat(ui, tid).await;
                        }
                    }
                });
            }
        }
        "session-expired" => {
            reset_session(ui);
            toast(
                ui,
                crate::i18n::t(
                    ui.lang(),
                    "Phiên đã hết hạn, quét QR lại",
                    "Session expired, please scan QR again",
                ),
                true,
            );
            spawn(async move {
                tokio::time::sleep(Duration::from_millis(600)).await;
                start_qr(ui);
            });
        }
        "friends-changed" => {
            refresh_friends_silent(ui);
            spawn(async move {
                load_threads(ui).await;
            });
        }
        "system-event" => handle_system_event(ui, payload),
        _ => {}
    }
}

/// Sự kiện từ lớp hệ điều hành (tray menu, click notification) do
/// `src/system` bơm vào cùng event pump.
/// Đưa cửa sổ chính Zalux lên trước (dùng khi bấm notification / menu khay hệ thống).
pub(crate) fn focus_main_window() {
    let w = dioxus::desktop::window();
    w.set_minimized(false);
    w.set_visible(true);
    #[cfg(target_os = "linux")]
    {
        use dioxus::desktop::tao::platform::unix::WindowExtUnix;
        use gtk::prelude::{GtkWindowExt, WidgetExt};
        let gtk_win = w.window.gtk_window().clone();
        gtk_win.deiconify();
        gtk_win.show();
        gtk_win.set_urgency_hint(true);
        gtk_win.present_with_time(0);
        gtk_win.present();
        let gtk_clear = gtk_win.clone();
        gtk::glib::timeout_add_local_once(Duration::from_millis(80), move || {
            gtk_clear.set_urgency_hint(false);
        });
    }
    #[cfg(not(target_os = "linux"))]
    {
        w.set_focus();
    }
}

fn close_overlay_modals(mut ui: Ui) {
    ui.settings_open.set(false);
    ui.sync_open.set(false);
    ui.logout_confirm.set(false);
    ui.lightbox.set(None);
    ui.person_card.set(None);
    ui.msg_detail.set(None);
    ui.reminder_detail.set(None);
    ui.poll_detail_modal.set(None);
    ui.sticker_preview_pack.set(None);
    ui.sticker_preview_detail.set(None);
    ui.forward_for.set(None);
    ui.create_group_open.set(false);
    ui.invite_group_open.set(false);
    ui.poll_modal_open.set(false);
    ui.add_to_group_for.set(None);
    ui.confirm_thread_act.set(None);
    ui.hide_conv_for.set(None);
    ui.react_detail.set(None);
    ui.chat_menu.set(false);
    ui.msg_menu.set(None);
    ui.thread_menu.set(None);
    ui.side_ctx.set(None);
    ui.sticker_open.set(false);
}

fn handle_system_event(mut ui: Ui, payload: Value) {
    let action = payload
        .get("action")
        .and_then(|x| x.as_str())
        .unwrap_or("");
    // Grace khởi động: bỏ qua hành động mở modal (open-settings/open-sync)
    // trong ~1.5s đầu — echo đăng ký menu khay không được tự bật modal.
    if system::startup_grace_active() && matches!(action, "open-settings" | "open-sync") {
        return;
    }
    match action {
        "open-thread" => {
            let tid = payload
                .get("thread_id")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            if tid.is_empty() {
                return;
            }
            close_overlay_modals(ui);
            ui.rail_tab.set(0);
            select_thread(ui, tid);
            focus_main_window();
        }
        "open-messages" => {
            close_overlay_modals(ui);
            ui.rail_tab.set(0);
            let pick = ui
                .threads
                .read()
                .iter()
                .find(|t| t.unread > 0)
                .map(|t| t.id.clone())
                .or_else(|| ui.threads.read().first().map(|t| t.id.clone()));
            if let Some(tid) = pick {
                select_thread(ui, tid);
            }
            focus_main_window();
        }
        "open-settings" => ui.settings_open.set(true),
        "open-sync" => {
            ui.sync_open.set(true);
            sync_check(ui);
        }
        "focus-main-window" => focus_main_window(),
        "call-accept" => {
            call_accept(ui);
        }
        "call-accept-no-cam" => {
            call_accept_opts(ui, true);
        }
        "call-decline" => call_decline(ui),
        "call-decline-reply" => {
            let msg = payload
                .get("message")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            call_decline_with_reply(ui, msg);
        }
        "call-toggle-mute" => call_toggle_mute(ui),
        "call-toggle-speaker" => call_toggle_speaker(ui),
        "call-toggle-camera" => call_toggle_camera(ui),
        "call-hangup" => call_hangup(ui),
        "call-set-audio-device" => {
            let inp = payload.get("input").and_then(|x| x.as_str()).map(|s| s.to_string());
            let out = payload.get("output").and_then(|x| x.as_str()).map(|s| s.to_string());
            call_set_audio_device(ui, inp, out);
        }
        "call-set-video-device" => {
            let path = payload.get("path").and_then(|x| x.as_str()).unwrap_or("").to_string();
            api::set_video_device(&path);
        }
        "group-call-accept" => {
            group_accept(ui);
        }
        "group-call-decline" => group_decline(ui),
        "group-toggle-mute" => group_toggle_mute(ui),
        "group-toggle-speaker" => group_toggle_speaker(ui),
        "group-toggle-camera" => group_toggle_camera(ui),
        "group-toggle-screen-share" => group_toggle_screen_share(ui),
        "group-call-hangup" => group_hangup(ui),
        "group-set-audio-device" => {
            let inp = payload.get("input").and_then(|x| x.as_str()).map(|s| s.to_string());
            let out = payload.get("output").and_then(|x| x.as_str()).map(|s| s.to_string());
            group_set_audio_device(ui, inp, out);
        }
        "group-set-video-device" => {
            let path = payload.get("path").and_then(|x| x.as_str()).unwrap_or("").to_string();
            spawn_forever(async move {
                let _ = api::group_set_video_device(path).await;
            });
        }
        "group-call-start" => {
            let video = payload.get("video").and_then(|x| x.as_bool()).unwrap_or(true);
            let ids: Vec<String> = payload
                .get("user_ids")
                .and_then(|x| x.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            start_group_call(ui, video, Some(ids));
        }
        "group-invite-members-open" => {
            load_info_now(ui);
            ui.group_call_invite_open.set(true);
        }
        "group-invite-members" => {
            let ids: Vec<String> = payload
                .get("user_ids")
                .and_then(|x| x.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            group_invite_call_members(ui, ids);
        }
        _ => {}
    }
}

fn handle_chat_event(mut ui: Ui, payload: Value) {
    let kind = payload.get("type").and_then(|x| x.as_str()).unwrap_or("");
    let tid = payload
        .get("thread_id")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    if tid.is_empty() {
        return;
    }
    if !matches!(kind, "typing" | "typing_stop" | "presence") {
        api::invalidate_thread_msg_cache(&tid);
    }
    let active = ui.active.read().as_deref() == Some(tid.as_str());

    match kind {
        "message" => {
            let mut m = api::message_from_event(&payload);
            let my_uid = ui.my_uid.read().clone();
            let from_me = payload.get("from").and_then(|v| v.as_str()) == Some("me")
                || (!my_uid.is_empty() && !m.sender_uid.is_empty() && m.sender_uid == my_uid);
            if from_me {
                m.mine = true;
            }
            if active && !m.mine && *ui.typing_until.read() > 0 {
                ui.typing_until.set(0);
            }
            update_thread_from_message(ui, &tid, &m, active);
            // Desktop notification: bỏ qua tin của chính mình (kể cả gửi từ thiết bị khác)
            // và hội thoại tắt thông báo; lớp lọc focus/dedupe/cooldown tiếp tục bảo vệ ở src/system.
            if !m.mine {
                let found_thread = ui
                    .threads
                    .read()
                    .iter()
                    .find(|t| t.id == tid)
                    .map(|t| (t.name.clone(), t.muted, t.group));
                let (mut tname, muted, t_group) = match found_thread {
                    Some(v) => v,
                    None => (
                        String::new(),
                        api::is_thread_muted_in_db(&tid),
                        false,
                    ),
                };
                if tname.trim().is_empty() {
                    tname = api::thread_name_from_db(&tid).unwrap_or_default();
                }
                let is_group = t_group
                    || payload
                        .get("is_group")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                if !muted {
                    system::notify_incoming(system::IncomingMessage {
                        thread_id: tid.clone(),
                        thread_name: tname,
                        sender: m.sender.clone(),
                        text: api::preview_text(&m),
                        is_group,
                        mine: m.mine,
                        muted,
                    });
                }
            }
            if active {
                let mut list = ui.messages.read().clone();
                let is_call_msg = m.kind == "chat.recommended"
                    || m.attachment.as_ref().is_some_and(|a| a.kind == "call");
                let dup_idx = list.iter().position(|x| {
                    (!m.id.is_empty() && !x.id.is_empty() && x.id == m.id)
                        || (!m.cli_id.is_empty() && !x.cli_id.is_empty() && x.cli_id == m.cli_id)
                        || (x.ts == m.ts
                            && x.kind == m.kind
                            && x.text == m.text
                            && (x.sender == m.sender || x.mine == m.mine)
                            && !(m.text.is_empty()
                                && !m.id.is_empty()
                                && !x.id.is_empty()
                                && m.id != x.id
                                && (m.raw != x.raw
                                    || m.attachment != x.attachment
                                    || m.sticker != x.sticker)))
                        || (!is_call_msg
                            && (m.id.is_empty()
                                || m.pending
                                || m.id.starts_with("pending-")
                                || x.id.is_empty()
                                || x.pending
                                || x.id.starts_with("pending-"))
                            && x.mine
                            && m.mine
                            && x.kind == m.kind
                            && x.text == m.text
                            && (x.ts - m.ts).abs() < 15_000)
                });
                if let Some(idx) = dup_idx {
                    merge_duplicate_message(&mut list[idx], m);
                    dedupe_messages(&mut list);
                    list.sort_by_key(|x| x.ts);
                    if *ui.messages.read() != list {
                        ui.messages.set(list);
                    }
                } else {
                    // Tin đến khi đang rời đáy: không nhảy cuộn (giữ vị trí đọc);
                    // tin của mình luôn neo đáy.
                    let stick = *ui.at_bottom.read() || m.mine;
                    let is_mine = m.mine;
                    list.push(m);
                    dedupe_messages(&mut list);
                    list.sort_by_key(|x| x.ts);
                    let trimmed = if stick {
                        trim_messages_vec_to_window(&mut list)
                    } else {
                        false
                    };
                    ui.messages.set(list);
                    if trimmed {
                        ui.has_older.set(true);
                    }
                    if stick {
                        let next = *ui.scroll_seq.read() + 1;
                        ui.scroll_seq.set(next);
                        if *ui.unread_below.read() > 0 {
                            ui.unread_below.set(0);
                        }
                    } else if !is_mine {
                        let cur = *ui.unread_below.read();
                        ui.unread_below.set(cur.saturating_add(1));
                    }
                }
                let tid2 = tid.clone();
                spawn(async move {
                    let _ = api::mark_seen(&tid2).await;
                    // Đang focus thread: tin đến là tin đã xem — persist luôn
                    // (kể cả mark_seen lỗi) để số đếm registry không phục hồi.
                    api::clear_unread_local(&tid2).await;
                });
            } else if m.mine {
                // Tin của chính mình gửi từ thiết bị khác → giữ unread = 0 cả ở SQLite.
                let tid2 = tid.clone();
                spawn(async move {
                    api::clear_unread_local(&tid2).await;
                });
            } else {
                // Nhận tin nền từ hội thoại khác → gửi ACK deliveredv2 (tôn trọng cài đặt Riêng tư).
                let tid2 = tid.clone();
                spawn(async move {
                    api::mark_delivered_bg(&tid2).await;
                });
            }
        }
        // Vết tick đã nhận/đã xem: backend phát `chat-event {type,thread_id,ts,msg_id,...}`
        // đồng thời lưu bền watermark vào SQLite `conv_msg_status`.
        "delivered" | "seen" => {
            if !active {
                return;
            }
            let ts = payload.get("ts").and_then(|x| x.as_i64()).unwrap_or(0);
            let msg_id_wm = payload.get("msg_id").and_then(|x| x.as_i64()).unwrap_or(0);
            if ts <= 0 && msg_id_wm <= 0 {
                return;
            }
            let is_seen = kind == "seen";
            let mut list = ui.messages.read().clone();
            let mut changed = false;
            for m in list.iter_mut() {
                if !m.mine {
                    continue;
                }
                let by_id = msg_id_wm > 0
                    && m.id.trim().parse::<i64>().is_ok_and(|id| id > 0 && id <= msg_id_wm);
                let by_ts = ts > 0 && m.ts <= ts;
                if (by_id || by_ts) && (!m.delivered || (is_seen && !m.seen)) {
                    m.delivered = true;
                    if is_seen {
                        m.seen = true;
                    }
                    changed = true;
                }
            }
            if changed {
                ui.messages.set(list);
            }
            // Nếu đang mở modal Thông tin tin nhắn cho hội thoại này → cập nhật danh sách realtime.
            let cur_det = ui.msg_detail.read().clone();
            if let Some(mut det) = cur_det {
                det.entries = api::get_msg_status_cached(&tid);
                ui.msg_detail.set(Some(det));
            }
        }
        "reaction" => {
            let Some(ev) = reaction::ReactionEvent::from_value(&payload) else {
                return;
            };
            let me_uid = ui.my_uid.read().clone();
            if !active {
                // Hội thoại nền có người khác thả cảm xúc mới → đẩy hội thoại lên đầu sidebar
                // và hiển thị dòng thứ 3 `<Icon> <Tên người thả>` (như Zalo PC), tự ẩn khi mở xem!
                if !ev.removed && !ev.icon.is_empty() && (me_uid.is_empty() || ev.uid != me_uid) {
                    let who_raw = payload
                        .get("sender_name")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let mut tlist = ui.threads.read().clone();
                    if let Some(t) = tlist.iter_mut().find(|x| x.id == tid) {
                        let who = if !who_raw.is_empty() {
                            who_raw
                        } else if !t.name.is_empty() {
                            t.name.clone()
                        } else {
                            crate::i18n::t(ui.lang(), "Ai đó", "Someone").to_string()
                        };
                        t.last_reaction = Some((ev.icon.to_string(), who));
                        t.last_ts = t.last_ts.max(ui::common::now_ms());
                        sort_threads(&mut tlist);
                        ui.threads.set(tlist);
                    }
                }
                return;
            }
            let cli = payload
                .get("cli_msg_id")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            // Kiểm tra xem đây có phải WS echo của lượt thả lạc quan mình vừa bấm hay không:
            // nếu khớp thì nuốt 1 mục pending (không tăng RAM lần 2, không bắn burst lần 2).
            let is_own_echo = if !me_uid.is_empty() && ev.uid == me_uid {
                let now = ui::common::now_ms();
                let norm_ev = reaction::norm_icon(ev.icon);
                let mut pend = ui.pending_own_reacts.write();
                pend.retain(|(_, _, ts)| now - *ts < 10_000);
                let found = pend.iter().position(|(id, ic, _)| {
                    (id == ev.msg_id || (!cli.is_empty() && id == &cli))
                        && (if ev.removed { ic.is_empty() } else { ic == norm_ev })
                });
                if let Some(pos) = found {
                    pend.remove(pos);
                    true
                } else {
                    false
                }
            } else {
                false
            };
            if is_own_echo {
                return;
            }
            if !ev.removed && !ev.icon.is_empty() {
                trigger_reaction_burst(ui, ev.msg_id.to_string(), cli.clone(), ev.icon.to_string());
            }
            let mut list = ui.messages.read().clone();
            let hit = reaction::apply_reaction_active(ui.active.read().as_deref(), &mut list, &ev);
            if hit {
                if list != *ui.messages.read() {
                    ui.messages.set(list);
                }
            } else {
                let tid2 = tid.clone();
                spawn(async move { reload_chat(ui, tid2).await });
            }
        }
        "delete" => {
            let ids: Vec<String> = payload
                .get("ids")
                .and_then(|x| x.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();
            if ids.is_empty() {
                return;
            }
            if active {
                let gone: HashSet<String> = ids.into_iter().collect();
                let mut list = ui.messages.read().clone();
                let before = list.len();
                list.retain(|m| !(gone.contains(&m.id) || gone.contains(&m.cli_id)));
                if list.len() != before {
                    ui.messages.set(list);
                }
            }
            // Đồng bộ lại preview sidebar (kể cả hội thoại nền hay Cloud vừa xoá tin cuối từ điện thoại).
            spawn(async move {
                load_threads(ui).await;
            });
        }
        "cloud_sync" => {
            let tid2 = tid.clone();
            spawn(async move {
                api::invalidate_thread_msg_cache(&tid2);
                if ui.active.read().as_deref() == Some(tid2.as_str()) {
                    load_chat(ui, tid2).await;
                }
                load_threads(ui).await;
            });
        }
        "recall" => {
            let ids: Vec<String> = payload
                .get("ids")
                .and_then(|x| x.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();
            if ids.is_empty() {
                return;
            }
            let gone: HashSet<String> = ids.into_iter().collect();
            if active {
                let mut list = ui.messages.read().clone();
                let mut changed = false;
                for m in list.iter_mut() {
                    if gone.contains(&m.id) || gone.contains(&m.cli_id) {
                        if m.kind != "chat.undo" {
                            let orig_text = if !m.text.trim().is_empty() {
                                m.text.clone()
                            } else if let Some(att) = &m.attachment {
                                format!("[{}] {}", att.kind, att.title)
                            } else if m.sticker.is_some() {
                                "[Sticker]".to_string()
                            } else {
                                String::new()
                            };
                            let backup = serde_json::json!({
                                "recalled": true,
                                "orig_type": m.kind,
                                "orig_text": orig_text,
                                "orig_content": m.raw,
                            })
                            .to_string();
                            m.raw = backup;
                        }
                        m.kind = "chat.undo".to_string();
                        m.text = crate::i18n::t(
                            ui.lang(),
                            "Tin nhắn đã được thu hồi",
                            "Message recalled",
                        )
                        .to_string();
                        m.attachment = None;
                        m.sticker = None;
                        m.rich = None;
                        m.rtf = None;
                        m.reactions.clear();
                        changed = true;
                    }
                }
                if changed {
                    if let Some(last) = list.last() {
                        sync_thread_preview(ui, &tid, &api::preview_text(last), last.ts);
                    }
                    ui.messages.set(list);
                } else {
                    let tid2 = tid.clone();
                    spawn(async move { reload_chat(ui, tid2).await });
                }
            } else {
                let mut tlist = ui.threads.read().clone();
                if let Some(t) = tlist.iter_mut().find(|x| x.id == tid) {
                    if t.last == "[Tin nhắn]" || !t.last.is_empty() {
                        t.last = crate::i18n::t(
                            ui.lang(),
                            "Tin nhắn đã được thu hồi",
                            "Message recalled",
                        )
                        .to_string();
                        ui.threads.set(tlist);
                    }
                }
            }
        }
        "pin" => {
            let tid2 = tid.clone();
            spawn(async move {
                let pins = api::pinned(&tid2).await;
                if ui.active.read().as_deref() == Some(tid2.as_str()) {
                    ui.pinned.set(pins);
                    ui.pinned_hidden.set(false);
                }
            });
        }
        "typing" => {
            if active {
                let until = crate::ui::common::now_ms() as u64 + 9000;
                ui.typing_until.set(until);
                spawn(async move {
                    tokio::time::sleep(Duration::from_millis(9200)).await;
                    if *ui.typing_until.read() <= crate::ui::common::now_ms() as u64 {
                        ui.typing_until.set(0);
                    }
                });
            }
        }
        "typing_stop" => {
            if active && *ui.typing_until.read() > 0 {
                ui.typing_until.set(0);
            }
        }
        "presence" => {
            let last_online = payload
                .get("last_online")
                .and_then(|x| x.as_i64())
                .unwrap_or(0);
            let p = if last_online > 0 {
                api::format_last_online(last_online).unwrap_or_else(|| "online".to_string())
            } else {
                "online".to_string()
            };
            let mut list = ui.threads.read().clone();
            if let Some(t) = list.iter_mut().find(|t| t.id == tid && !t.group && !t.oa) {
                if t.presence != p {
                    t.presence = p;
                    ui.threads.set(list);
                }
            }
        }
        _ => {}
    }
}

fn update_thread_from_message(mut ui: Ui, tid: &str, m: &api::Message, active: bool) {
    let mut list = ui.threads.read().clone();
    let mut found = false;
    for t in list.iter_mut() {
        if t.id == tid {
            found = true;
            if m.ts >= t.last_ts {
                t.last_ts = m.ts;
                t.last = api::preview_text(m);
            }
            if !m.mine && !t.group && !t.oa && !t.cloud {
                t.presence = "online".to_string();
            }
            // Tin do chính mình gửi (kể cả từ thiết bị khác) hoặc đang mở hội thoại
            // luôn đặt unread = 0 và không bao giờ cộng dồn số chưa đọc.
            if active || m.mine {
                t.unread = 0;
            } else {
                t.unread += 1;
            }
        }
    }
    if found {
        sort_threads(&mut list);
        ui.threads.set(list);
    } else {
        spawn(async move { load_threads(ui).await });
    }
}

fn sort_threads(list: &mut [api::Thread]) {
    api::sort_threads(list);
}

fn reset_session(mut ui: Ui) {
    clear_all_app_caches();
    ui.logged_in.set(false);
    ui.account.set(String::new());
    ui.my_uid.set(String::new());
    ui.threads.set(Vec::new());
    ui.active.set(None);
    ui.messages.set(Vec::new());
    ui.pinned.set(Vec::new());
    ui.media.set(api::Media::default());
    ui.group_info.set(api::GroupInfo::default());
    ui.reminders.set(Vec::new());
    ui.todos.set(Vec::new());
    ui.show_info.set(false);
    ui.person_card.set(None);
    ui.me.set(api::MeProfile::default());
    ui.qr_image.set(None);
    ui.qr_msg.set(String::new());
    ui.qr_err.set(false);
    ui.qr_name.set(String::new());
    ui.qr_avatar.set(String::new());
    ui::composer::set_draft_programmatic(ui, String::new(), false);
    ui.reply_to.set(None);
    ui.settings_open.set(false);
    ui.sync_open.set(false);
    ui.sync_msg.set(String::new());
    ui.sync_progress.set(SyncProgress::default());
    ui.chat_menu.set(false);
    ui.call_state.set(None);
    ui.group_call.set(None);
    ui.msg_menu.set(None);
    ui.menu_more.set(false);
    ui.at_bottom.set(true);
    ui.uploads.set(Default::default());
    ui.react_detail.set(None);
    ui.flash_ts.set(0);
    ui.search.set(String::new());
    ui.search_open.set(false);
    ui.only_unread.set(false);
    ui.stranger_filter.set(false);
    ui.group_popup_open.set(false);
    ui.group_popup_settings.set(false);
    ui.group_popup_members.set(false);
    ui.label_filter.set(None);
    ui.conv_labels.set(Vec::new());
    ui.recent_searches.set(Vec::new());
    ui.unlocked_hidden.set(Default::default());
    ui.saved_packs.set(Vec::new());
    ui.owned_packs.set(Vec::new());
    ui.sticker_packs.set(Vec::new());
    ui.sticker_recent.set(Vec::new());
}

// ---------------------------------------------------------------------------
// Nạp dữ liệu
// ---------------------------------------------------------------------------

pub(crate) fn load_emoji(mut ui: Ui) {
    if !ui.emoji_entries.read().is_empty() || api::emoji_loaded() {
        return;
    }
    // spawn_forever: emoji sống suốt app, không chết theo scope component
    // (task chết giữa chừng sẽ kẹt fallback unicode cho reaction/inline).
    spawn(async move {
        let pack = api::emoji_pack().await;
        if !pack.sprite.is_empty() {
            ui.emoji_css.set(api::emoji_css(&pack.sprite, &pack.bg_size));
        }
        ui.emoji_entries.set(pack.entries.clone());
        crate::ui::reaction::prime_reaction_positions(&pack.entries);
    });
}

/// Tầng 1 tức thì (< 10ms): dựng danh sách hội thoại + mở hội thoại đầu từ SQLite cục bộ
/// trên blocking pool để vừa mở app là có dữ liệu ngay (0 giây chờ mạng/trống màn hình).
async fn hydrate_threads_local_instant(mut ui: Ui) {
    if !ui.threads.peek().is_empty() {
        return;
    }
    let local = api::threads_local_instant_async().await;
    if !local.is_empty() && ui.threads.peek().is_empty() {
        let first_id = if ui.active.peek().is_none() {
            local.iter().find(|t| !t.hidden).map(|t| t.id.clone())
        } else {
            None
        };
        let prewarm_ids: Vec<String> = local.iter().take(6).map(|t| t.id.clone()).collect();
        ui.conv_labels.set(api::cached_labels().labels);
        ui.threads.set(local);
        api::prewarm_top_threads(prewarm_ids);
        if let Some(fid) = first_id {
            select_thread(ui, fid);
        }
    }
}

pub(crate) async fn load_threads(mut ui: Ui) {
    if *ui.loading_threads.read() {
        return;
    }
    hydrate_threads_local_instant(ui).await;
    ui.loading_threads.set(true);
    match api::threads().await {
        Ok(mut list) => {
            // Bảo toàn `presence` và `last_reaction` (sidebar) qua vòng refresh 45s.
            let prev_presence: HashMap<String, String> = ui
                .threads
                .read()
                .iter()
                .filter(|t| !t.presence.is_empty())
                .map(|t| (t.id.clone(), t.presence.clone()))
                .collect();
            let prev_reactions: HashMap<String, (String, String)> = ui
                .threads
                .read()
                .iter()
                .filter_map(|t| t.last_reaction.clone().map(|r| (t.id.clone(), r)))
                .collect();
            for t in &mut list {
                if t.presence.is_empty() {
                    if let Some(p) = prev_presence.get(&t.id) {
                        t.presence = p.clone();
                    }
                }
                if let Some(r) = prev_reactions.get(&t.id) {
                    t.last_reaction = Some(r.clone());
                }
            }
            let active = ui.active.read().clone();
            let active_exists = active
                .as_ref()
                .map(|a| list.iter().any(|t| &t.id == a))
                .unwrap_or(false);
            let active_1v1 = active.as_ref().and_then(|aid| {
                list.iter()
                    .find(|t| &t.id == aid && !t.group && !t.oa && !t.cloud)
                    .map(|t| t.id.clone())
            });
            let first_to_open = if active.is_none() {
                list.first().map(|f| f.id.clone())
            } else {
                None
            };
            ui.conv_labels.set(api::cached_labels().labels);
            let prewarm_ids: Vec<String> = list.iter().take(6).map(|t| t.id.clone()).collect();
            ui.threads.set(list);
            api::prewarm_top_threads(prewarm_ids);
            if let Some(first_id) = first_to_open {
                select_thread(ui, first_id);
            } else if active.is_some() && !active_exists {
                ui.active.set(None);
            } else if let Some(uid_refresh) = active_1v1 {
                spawn(async move {
                    if let Some(p) = api::friend_last_online(&uid_refresh).await {
                        let mut ts = ui.threads.read().clone();
                        if let Some(t) = ts.iter_mut().find(|t| t.id == uid_refresh) {
                            if t.presence != p {
                                t.presence = p;
                                ui.threads.set(ts);
                            }
                        }
                    }
                });
            }
            load_notifications_now(ui);
        }
        Err(e) => toast(ui, e, true),
    }
    ui.loading_threads.set(false);
}

/// Số tin gần nhất nạp tức thì khi mở hội thoại (khớp `api::INITIAL_CHAT_LIMIT` = 35
/// để render DOM ban đầu nhẹ gấp đôi và không khựng ở nhóm lớn).
const INITIAL_CHAT_LIMIT: usize = 35;

fn msg_richness(m: &api::Message) -> usize {
    let mut score = 0usize;
    if !m.id.is_empty() && !m.id.starts_with("pending-") {
        score += 100;
    }
    if !m.cli_id.is_empty() {
        score += 40;
    }
    if !m.reactions.is_empty() {
        score += 30 + m.reactions.len();
    }
    if !m.raw.is_empty() {
        score += 25;
    }
    if m.attachment.is_some() || m.sticker.is_some() || m.rich.is_some() || m.rtf.is_some() {
        score += 20;
    }
    if !m.mentions.is_empty() {
        score += 15;
    }
    if !m.sender.is_empty() {
        score += 10;
    }
    if m.seen {
        score += 5;
    }
    if m.delivered {
        score += 3;
    }
    if !m.pending {
        score += 2;
    }
    if !m.text.is_empty() {
        score += 1;
    }
    score
}

fn merge_duplicate_message(existing: &mut api::Message, incoming: api::Message) {
    let (mut winner, other) = if msg_richness(&incoming) > msg_richness(existing) {
        let old = std::mem::take(existing);
        (incoming, old)
    } else {
        let cur = std::mem::take(existing);
        (cur, incoming)
    };
    if (winner.id.is_empty() || winner.id.starts_with("pending-"))
        && !other.id.is_empty()
        && !other.id.starts_with("pending-")
    {
        winner.id = other.id;
    }
    if winner.cli_id.is_empty() && !other.cli_id.is_empty() {
        winner.cli_id = other.cli_id;
    }
    if winner.mentions.is_empty() && !other.mentions.is_empty() {
        winner.mentions = other.mentions;
    }
    if winner.reactions.is_empty() && !other.reactions.is_empty() {
        winner.reactions = other.reactions;
        winner.reaction_users = other.reaction_users;
    } else if winner.reaction_users.is_empty() && !other.reaction_users.is_empty() {
        winner.reaction_users = other.reaction_users;
    }
    if winner.raw.is_empty() && !other.raw.is_empty() {
        winner.raw = other.raw;
    }
    if winner.attachment.is_none() && other.attachment.is_some() {
        winner.attachment = other.attachment;
    }
    if winner.sticker.is_none() && other.sticker.is_some() {
        winner.sticker = other.sticker;
    }
    if winner.rich.is_none() && other.rich.is_some() {
        winner.rich = other.rich;
    }
    if winner.rtf.is_none() && other.rtf.is_some() {
        winner.rtf = other.rtf;
    }
    if winner.sender.is_empty() && !other.sender.is_empty() {
        winner.sender = other.sender;
    }
    if winner.sender_uid.is_empty() && !other.sender_uid.is_empty() {
        winner.sender_uid = other.sender_uid;
    }
    winner.delivered = winner.delivered || other.delivered;
    winner.seen = winner.seen || other.seen;
    winner.starred = winner.starred || other.starred;
    winner.pending = winner.pending && other.pending;
    winner.failed = winner.failed && other.failed;
    *existing = winner;
}

/// Khử trùng tin nhắn theo `id` khác rỗng, `cli_id` khác rỗng, và bộ khớp chính xác
/// `(ts, mine, kind, text)`, luôn giữ bản giàu dữ liệu hơn (`id` / `reactions` / `raw`).
fn dedupe_messages(list: &mut Vec<api::Message>) {
    if list.len() <= 1 {
        return;
    }
    let mut out: Vec<api::Message> = Vec::with_capacity(list.len());
    let mut by_id: HashMap<String, usize> = HashMap::new();
    let mut by_cli: HashMap<String, usize> = HashMap::new();
    let mut by_exact: HashMap<(i64, bool, String, String), usize> = HashMap::new();

    for m in list.drain(..) {
        let exact_key = (m.ts, m.mine, m.kind.clone(), m.text.clone());
        let hit = (!m.id.is_empty())
            .then(|| by_id.get(&m.id).copied())
            .flatten()
            .or_else(|| {
                (!m.cli_id.is_empty())
                    .then(|| by_cli.get(&m.cli_id).copied())
                    .flatten()
            })
            .or_else(|| {
                by_exact.get(&exact_key).copied().filter(|&idx| {
                    let ex = &out[idx];
                    // Giữ riêng 2 ảnh/media khác nhau trong album nếu text rỗng cùng ms nhưng khác id & nội dung.
                    if m.text.is_empty()
                        && !m.id.is_empty()
                        && !ex.id.is_empty()
                        && m.id != ex.id
                        && (m.raw != ex.raw
                            || m.attachment != ex.attachment
                            || m.sticker != ex.sticker)
                    {
                        return false;
                    }
                    true
                })
            });

        if let Some(idx) = hit {
            merge_duplicate_message(&mut out[idx], m);
            if !out[idx].id.is_empty() {
                by_id.insert(out[idx].id.clone(), idx);
            }
            if !out[idx].cli_id.is_empty() {
                by_cli.insert(out[idx].cli_id.clone(), idx);
            }
            by_exact.insert(
                (
                    out[idx].ts,
                    out[idx].mine,
                    out[idx].kind.clone(),
                    out[idx].text.clone(),
                ),
                idx,
            );
        } else {
            let idx = out.len();
            if !m.id.is_empty() {
                by_id.insert(m.id.clone(), idx);
            }
            if !m.cli_id.is_empty() {
                by_cli.insert(m.cli_id.clone(), idx);
            }
            by_exact.insert(exact_key, idx);
            out.push(m);
        }
    }
    *list = out;
}

/// Chuyển hội thoại tức thì (< 2ms): đổ ngay cache RAM / SQLite vào `ui.messages`
/// TRƯỚC khi bật `ui.active` để khung chat vẽ ngay dữ liệu thật (0 vòng quay, 0 nháy trắng).
pub(crate) fn select_thread(ui: Ui, tid: String) {
    select_thread_inner(ui, tid, true);
}

/// Mở hội thoại để nhảy thẳng tới 1 tin nhắn gốc (từ Thông báo / Tin nhắn ẩn / Tìm kiếm):
/// KHÔNG tự tăng `scroll_seq` kéo về đáy, tránh đua cuộn với `scroll_and_flash`.
pub(crate) fn select_thread_for_jump(ui: Ui, tid: String) {
    select_thread_inner(ui, tid, false);
}

fn select_thread_inner(mut ui: Ui, tid: String, scroll_bottom: bool) {
    if tid.is_empty() {
        return;
    }
    if ui.active.read().as_deref() == Some(tid.as_str()) {
        // Đang mở sẵn hội thoại này: click lại sẽ lập tức tick đã xem & ẩn dòng reaction sidebar.
        if scroll_bottom {
            mark_active_read_now(ui);
        }
        return;
    }
    // Chuẩn Zalo: mở khoá hội thoại ẩn chỉ để XEM — rời sang hội thoại khác là
    // thu hồi, muốn vào lại phải nhập đúng mã (gõ mã vào ô search).
    if !ui.unlocked_hidden.peek().is_empty() {
        ui.unlocked_hidden.write().retain(|u| u == &tid);
    }
    clear_unread(ui, &tid);
    if *ui.sticker_open.peek() {
        ui.sticker_open.set(false);
    }
    if *ui.chat_menu.peek() {
        ui.chat_menu.set(false);
    }
    if ui.msg_menu.peek().is_some() {
        ui.msg_menu.set(None);
    }
    if *ui.menu_more.peek() {
        ui.menu_more.set(false);
    }
    if ui.react_for.peek().is_some() {
        ui.react_for.set(None);
    }
    if ui.reply_to.peek().is_some() {
        ui.reply_to.set(None);
    }
    if *ui.pinned_index.peek() != 0 {
        ui.pinned_index.set(0);
    }
    if !ui.pinned.peek().is_empty() {
        ui.pinned.set(Vec::new());
    }
    ui.media.set(api::media_cached(&tid).unwrap_or_default());
    if ui.group_info.peek().total != 0 || !ui.group_info.peek().members.is_empty() {
        ui.group_info.set(api::GroupInfo::default());
    }
    if !ui.group_name_draft.peek().is_empty() {
        ui.group_name_draft.set(String::new());
    }
    if !ui.reminders.peek().is_empty() {
        ui.reminders.set(Vec::new());
    }
    if *ui.pinned_hidden.peek() {
        ui.pinned_hidden.set(false);
    }
    if *ui.typing_until.peek() != 0 {
        ui.typing_until.set(0);
    }
    if *ui.unread_below.peek() != 0 {
        ui.unread_below.set(0);
    }
    if *ui.chat_search_open.peek() {
        ui.chat_search_open.set(false);
    }
    if !ui.chat_search_q.peek().is_empty() {
        ui.chat_search_q.set(String::new());
    }
    if !ui.chat_search_hits.peek().is_empty() {
        ui.chat_search_hits.set(Vec::new());
    }
    if *ui.chat_search_idx.peek() != 0 {
        ui.chat_search_idx.set(0);
    }
    if *ui.poll_modal_open.peek() {
        ui.poll_modal_open.set(false);
    }
    if *ui.select_mode.peek() {
        ui.select_mode.set(false);
    }
    if !ui.selected_msgs.peek().is_empty() {
        ui.selected_msgs.set(Vec::new());
    }
    if ui.forward_batch.peek().is_some() {
        ui.forward_batch.set(None);
    }
    if ui.side_ctx.peek().is_some() {
        ui.side_ctx.set(None);
    }
    if ui.thread_menu.peek().is_some() {
        ui.thread_menu.set(None);
    }
    if *ui.thread_mute_sub.peek() {
        ui.thread_mute_sub.set(false);
    }
    if *ui.react_more_open.peek() {
        ui.react_more_open.set(false);
    }
    if ui.forward_for.peek().is_some() {
        ui.forward_for.set(None);
    }
    trim_c_heap_throttled(20);
    match api::history_instant(&tid) {
        Ok(mut local) => {
            dedupe_messages(&mut local);
            if let Some(oldest_ts) = local.first().map(|m| m.ts).filter(|&t| t > 0) {
                api::prewarm_older(tid.clone(), oldest_ts);
            }
            ui.has_older.set(local.len() >= INITIAL_CHAT_LIMIT);
            ui.loading_chat.set(local.is_empty());
            ui.messages.set(local);
        }
        Err(_) => {
            ui.messages.set(Vec::new());
            ui.loading_chat.set(true);
        }
    }
    // Mở hội thoại thường neo đáy; nếu đang nhảy tới tin gốc (`scroll_bottom == false`),
    // tắt `at_bottom` và không tăng `scroll_seq` để `scroll_and_flash` giữ đúng vị trí tin gốc!
    ui.at_bottom.set(scroll_bottom);
    if scroll_bottom {
        let next_seq = ui.scroll_seq.read().saturating_add(1);
        ui.scroll_seq.set(next_seq);
    }
    let is_plain_friend = ui
        .threads
        .read()
        .iter()
        .find(|t| t.id == tid)
        .map(|t| !t.group && !t.oa && !t.cloud)
        .unwrap_or(false);
    ui.active.set(Some(tid.clone()));
    if is_plain_friend {
        spawn_forever(async move {
            if let Some(status) = api::friend_last_online(&tid).await {
                let mut list = ui.threads.read().clone();
                if let Some(t) = list.iter_mut().find(|t| t.id == tid) {
                    if t.presence != status {
                        t.presence = status;
                        ui.threads.set(list);
                    }
                }
            }
        });
    }
}

fn apply_loaded_messages(mut ui: Ui, tid: &str, mut list: Vec<api::Message>, force_scroll: bool) {
    dedupe_messages(&mut list);
    let is_group = ui
        .threads
        .peek()
        .iter()
        .find(|t| t.id == tid)
        .map(|t| t.group)
        .unwrap_or(false);
    if let Some(last) = list.iter().rev().find(|m| !m.hidden) {
        sync_thread_preview(ui, tid, &api::format_msg_preview(is_group, last), last.ts);
    }
    // Cache RAM luôn giữ lát mới nhất `INITIAL_CHAT_LIMIT` để lần mở lại tức thì 0ms.
    api::update_thread_msg_cache(tid, &list);

    // Nếu người dùng đã cuộn ngược tải nhiều trang tin cũ hơn `list` (vd. 80/125/170 tin),
    // KHÔNG được ghi đè cắt cụt về 35 tin khi đồng bộ nền (`sync_history_remote`/`group_info`)
    // vừa trả về — mà trộn (merge) lát mới vào cuối danh sách đang đọc!
    let existing = ui.messages.peek().clone();
    let preserve_older = !existing.is_empty()
        && !list.is_empty()
        && existing.len() > list.len()
        && existing
            .first()
            .zip(list.first())
            .is_some_and(|(e0, l0)| e0.ts > 0 && l0.ts > 0 && e0.ts < l0.ts);

    let mut final_list = if preserve_older {
        let mut merged = existing.clone();
        merged.extend(list.into_iter());
        dedupe_messages(&mut merged);
        merged.sort_by_key(|m| m.ts);
        merged
    } else {
        ui.has_older.set(list.len() >= INITIAL_CHAT_LIMIT);
        list
    };

    // Giữ cờ delivered/seen live khi reload trang (reaction/delete/reload).
    let prev: std::collections::HashMap<String, (bool, bool)> = existing
        .iter()
        .filter(|m| m.mine && m.delivered && !m.id.is_empty())
        .map(|m| (m.id.clone(), (m.delivered, m.seen)))
        .collect();
    for m in final_list.iter_mut() {
        if let Some((d, s)) = prev.get(&m.id) {
            m.delivered = *d;
            m.seen = *s || m.seen;
        }
    }
    let unchanged = existing == final_list;
    if !unchanged {
        ui.messages.set(final_list);
    }
    if !unchanged && !preserve_older && (force_scroll || *ui.at_bottom.peek()) {
        let next = *ui.scroll_seq.peek() + 1;
        ui.scroll_seq.set(next);
        ui.at_bottom.set(true);
    }
}

async fn load_chat(mut ui: Ui, tid: String) {
    let seq = *ui.chat_seq.read() + 1;
    ui.chat_seq.set(seq);
    ui.unread_below.set(0);
    ui.chat_search_open.set(false);
    ui.chat_search_q.set(String::new());
    ui.chat_search_hits.set(Vec::new());
    ui.chat_search_idx.set(0);

    // Pha 1 (< 2ms): luôn bảo đảm dữ liệu SQLite/RAM hiện ngay lập tức — KHÔNG chờ HTTP!
    // Nếu `select_thread` vừa nạp đúng lát tin cục bộ này vào `ui.messages`, bỏ qua
    // `apply_loaded_messages` lần 2 để tránh re-render dư & nhảy cuộn lần 2.
    let mut had_local = false;
    let was_empty = ui.messages.read().is_empty();
    match api::history_instant(&tid) {
        Ok(mut local) => {
            dedupe_messages(&mut local);
            had_local = !local.is_empty();
            let already_hydrated = had_local && *ui.messages.read() == local;
            if !already_hydrated {
                apply_loaded_messages(ui, &tid, local, was_empty);
            }
        }
        Err(e) => toast(ui, e, true),
    }

    let is_group = ui
        .threads
        .read()
        .iter()
        .find(|t| t.id == tid)
        .map(|t| t.group)
        .unwrap_or(false);

    // Chỉ giữ spinner mảnh nếu hội thoại nhóm chưa có tin nào cục bộ và đang chờ server.
    ui.loading_chat.set(!had_local && is_group);
    ui.typing_until.set(0);

    // Pha 2 (chạy nền độc lập, không bao giờ chặn tin nhắn):
    // 2a) Tin ghim (friendboard/board)
    {
        let mut ui = ui;
        let ptid = tid.clone();
        spawn_forever(async move {
            let pins = api::pinned(&ptid).await;
            if *ui.chat_seq.read() == seq && ui.active.read().as_deref() == Some(ptid.as_str()) {
                ui.pinned.set(pins);
            }
        });
    }

    // 2b) Đồng bộ nhóm (/api/group/history) + xin lại reaction cũ (WS 610/611)
    {
        let mut ui = ui;
        let stid = tid.clone();
        spawn_forever(async move {
            if let Ok(Some(mut fresh)) = api::sync_history_remote(&stid).await {
                if *ui.chat_seq.read() == seq
                    && ui.active.read().as_deref() == Some(stid.as_str())
                {
                    dedupe_messages(&mut fresh);
                    if *ui.messages.read() != fresh {
                        apply_loaded_messages(ui, &stid, fresh, !had_local);
                    }
                }
            }
            if *ui.chat_seq.read() == seq && ui.active.read().as_deref() == Some(stid.as_str()) {
                ui.loading_chat.set(false);
            }
        });
    }

    // 2c) Sĩ số + danh sách thành viên nhóm
    if is_group && ui.group_info.read().total <= 0 {
        let mut ui = ui;
        let gtid = tid.clone();
        spawn_forever(async move {
            let g = api::group_info(&gtid).await;
            if ui.active.read().as_deref() == Some(gtid.as_str()) {
                ui.group_info.set(g);
                if let Ok(mut fresh) = api::history_local_fresh_async(&gtid).await {
                    dedupe_messages(&mut fresh);
                    if !fresh.is_empty() && *ui.messages.read() != fresh {
                        apply_loaded_messages(ui, &gtid, fresh, false);
                    }
                }
            }
        });
    }

    // 2d) Đánh dấu đã đọc cục bộ ngay + báo server ở nền
    clear_unread(ui, &tid);
    {
        let mtid = tid.clone();
        spawn_forever(async move {
            let _ = api::mark_seen(&mtid).await;
        });
    }
}

/// Làm mới nhanh (< 2ms) danh sách tin nhắn từ SQLite sau khi gửi/sửa/xoá/thu hồi/nhận event:
/// luôn xoá RAM cache, đọc tươi trên blocking pool, cập nhật ngay vào khung chat & panel Thông tin
/// mà không spam gọi lại `group_info`/`pinned`/`mark_seen`.
async fn reload_chat(ui: Ui, tid: String) {
    api::invalidate_thread_msg_cache(&tid);
    if ui.active.peek().as_deref() != Some(tid.as_str()) {
        return;
    }
    if let Ok(fresh) = api::history_local_fresh_async(&tid).await {
        if ui.active.peek().as_deref() == Some(tid.as_str()) {
            apply_loaded_messages(ui, &tid, fresh, true);
            if *ui.show_info.peek() {
                load_info_now(ui);
            }
        }
    }
}

fn clear_unread(mut ui: Ui, tid: &str) {
    let needs_clear = ui
        .threads
        .peek()
        .iter()
        .any(|t| t.id == tid && (t.unread != 0 || t.last_reaction.is_some()));
    if !needs_clear {
        return;
    }
    let mut list = ui.threads.peek().clone();
    let mut changed = false;
    for t in list.iter_mut() {
        if t.id == tid {
            if t.unread != 0 {
                t.unread = 0;
                changed = true;
            }
            if t.last_reaction.is_some() {
                t.last_reaction = None;
                changed = true;
            }
        }
    }
    if changed {
        ui.threads.set(list);
    }
    // Persist cả registry (SQLite): số đếm 0 phải sống qua refresh 45s và
    // restart app, không chỉ ở signal UI.
    if changed && !tid.is_empty() {
        let tid2 = tid.to_string();
        spawn_forever(async move { api::clear_unread_local(&tid2).await });
    }
}

/// Đánh dấu đã đọc ngay cho hội thoại đang mở (khi người dùng click khung tin, cuộn xuống đáy,
/// hoặc click lại dòng hội thoại) — giảm counter tức thì cả Sidebar/Rail/Tray và báo server.
pub(crate) fn mark_active_read_now(mut ui: Ui) {
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    let need_clear = ui
        .threads
        .read()
        .iter()
        .find(|t| t.id == tid)
        .map(|t| t.unread > 0 || t.last_reaction.is_some())
        .unwrap_or(false)
        || *ui.unread_below.read() > 0;
    if !need_clear {
        return;
    }
    ui.unread_below.set(0);
    clear_unread(ui, &tid);
    spawn_forever(async move {
        let _ = api::mark_seen(&tid).await;
    });
}

fn is_weak_preview(s: &str) -> bool {
    matches!(
        s.trim(),
        "" | "[Tin nhắn]" | "Tin nhắn mới" | "[Cuộc gọi]"
    )
}

fn sync_thread_preview(mut ui: Ui, tid: &str, text: &str, ts: i64) {
    let mut list = ui.threads.read().clone();
    let mut changed = false;
    let mut need_sort = false;
    for t in list.iter_mut() {
        if t.id != tid {
            continue;
        }
        // Chỉ cập nhật preview sidebar khi tin THỰC SỰ mới hơn (`ts > t.last_ts`), hoặc cùng `ts`
        // nhưng preview hiện tại đang là placeholder yếu (`""` / `"[Tin nhắn]"`) và text mới có nghĩa hơn.
        // Tránh ghi đè qua lại mỗi lần click hội thoại làm dòng nội dung cuối nhảy loạn xạ.
        if ts > t.last_ts {
            t.last_ts = ts;
            if !is_weak_preview(text) || is_weak_preview(&t.last) {
                t.last = text.to_string();
            }
            changed = true;
            need_sort = true;
        } else if ts == t.last_ts && !is_weak_preview(text) && t.last != text {
            t.last = text.to_string();
            changed = true;
        }
    }
    if changed {
        if need_sort {
            sort_threads(&mut list);
        }
        ui.threads.set(list);
    }
}

pub(crate) fn load_info_now(mut ui: Ui) {
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    let is_group = ui
        .threads
        .read()
        .iter()
        .find(|t| t.id == tid)
        .map(|t| t.group)
        .unwrap_or(false);
    spawn_forever(async move {
        let (media, pins, reminders, group) = tokio::join!(
            api::media(&tid),
            api::pinned(&tid),
            api::reminders(&tid),
            async {
                if is_group {
                    api::group_info(&tid).await
                } else {
                    api::GroupInfo::default()
                }
            }
        );
        if ui.active.read().as_deref() == Some(tid.as_str()) {
            ui.media.set(media);
            ui.pinned.set(pins);
            ui.reminders.set(reminders);
            if is_group {
                ui.group_name_draft.set(group.name.clone());
            }
            ui.group_info.set(group);
        }
    });
}

pub(crate) fn load_older(mut ui: Ui) {
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    if *ui.load_older_busy.read() {
        return;
    }
    let oldest = ui.messages.read().first().map(|m| m.ts).unwrap_or(0);
    if oldest <= 0 {
        ui.has_older.set(false);
        return;
    }
    ui.load_older_busy.set(true);
    spawn_forever(async move {
        let older = api::history_before(&tid, oldest).await;
        if ui.active.read().as_deref() == Some(tid.as_str()) {
            match older {
                Ok(list) if list.is_empty() => {
                    ui.has_older.set(false);
                    toast(
                        ui,
                        crate::i18n::t(ui.lang(), "Đã hết tin cũ hơn", "No older messages"),
                        false,
                    );
                }
                Ok(list) => {
                    let mut merged = ui.messages.read().clone();
                    let seen_ids: HashSet<String> = merged
                        .iter()
                        .filter(|m| !m.id.is_empty())
                        .map(|m| m.id.clone())
                        .collect();
                    let seen_fallback: HashSet<(i64, String)> = merged
                        .iter()
                        .filter(|m| m.id.is_empty())
                        .map(|m| (m.ts, m.text.clone()))
                        .collect();
                    for m in list.iter() {
                        let dup = if !m.id.is_empty() {
                            seen_ids.contains(&m.id)
                        } else {
                            seen_fallback.contains(&(m.ts, m.text.clone()))
                        };
                        if !dup {
                            merged.push(m.clone());
                        }
                    }
                    dedupe_messages(&mut merged);
                    merged.sort_by_key(|m| m.ts);
                    ui.has_older.set(list.len() >= api::OLDER_PAGE_LIMIT);
                    // Với `.messages { flex-direction: column-reverse }`, gốc `scrollTop = 0`
                    // neo ở đáy nên chèn thêm tin cũ lên đầu tự giữ nguyên vị trí đọc (0 giật).
                    ui.messages.set(merged);
                }
                Err(e) => toast(ui, e, true),
            }
        }
        ui.load_older_busy.set(false);
    });
}

// ---------------------------------------------------------------------------
// Đăng nhập / đăng xuất
// ---------------------------------------------------------------------------

pub(crate) fn start_qr(mut ui: Ui) {
    if *ui.qr_busy.read() {
        return;
    }
    ui.qr_busy.set(true);
    ui.qr_err.set(false);
    ui.qr_image.set(None);
    ui.qr_msg.set(
        crate::i18n::t(ui.lang(), "Đang tạo mã QR…", "Generating QR code…").into(),
    );
    spawn_forever(async move {
        match api::qr_start().await {
            Ok(img) => {
                ui.qr_image.set(Some(img));
                ui.qr_msg.set(
                    crate::i18n::t(
                        ui.lang(),
                        "Quét mã bằng Zalo trên điện thoại",
                        "Scan the QR code with Zalo on your phone",
                    )
                    .into(),
                );
            }
            Err(e) => {
                ui.qr_err.set(true);
                ui.qr_msg.set(e);
            }
        }
        ui.qr_busy.set(false);
    });
}

pub(crate) fn cancel_qr(mut ui: Ui) {
    spawn_forever(async move {
        let _ = api::qr_cancel().await;
        ui.qr_image.set(None);
        ui.qr_msg.set(
            crate::i18n::t(ui.lang(), "Đã huỷ đăng nhập", "Login cancelled").into(),
        );
    });
}

pub(crate) fn logout_now(mut ui: Ui) {
    ui.logout_confirm.set(false);
    delete_zalo_webview_cookies_file();
    let wipe = *ui.logout_wipe.read();
    spawn_forever(async move {
        match api::logout(wipe).await {
            Ok(()) => {
                reset_session(ui);
                toast(
                    ui,
                    crate::i18n::t(ui.lang(), "Đã đăng xuất", "Logged out"),
                    false,
                );
                start_qr(ui);
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

// ---------------------------------------------------------------------------
// Gửi tin
// ---------------------------------------------------------------------------

pub(crate) fn typing_ping(ui: Ui) {
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    spawn_forever(async move {
        api::typing(&tid).await;
    });
}

pub(crate) fn send_text_now(mut ui: Ui) {
    let pending = ui.pending_attachments.read().clone();
    if *ui.composer_fmt_open.read() {
        spawn_forever(async move {
            let mut rich_text = ui.draft.read().clone();
            let mut rich_styles = ui.rich_styles_json.read().clone();
            if let Ok(val) = document::eval(
                "window.__zlxRich ? JSON.stringify(window.__zlxRich.serialize()) : ''",
            )
            .await
            {
                if let Some(s) = val.as_str().filter(|s| !s.is_empty()) {
                    if let Ok(parsed) = serde_json::from_str::<Value>(s) {
                        if let Some(t) = parsed.get("text").and_then(Value::as_str) {
                            rich_text = t.to_string();
                        }
                        if let Some(arr) = parsed.get("styles").and_then(Value::as_array) {
                            rich_styles = if arr.is_empty() {
                                None
                            } else {
                                Some(Value::Array(arr.clone()))
                            };
                        }
                    }
                }
            }
            if rich_text.trim().is_empty() && pending.is_empty() {
                return;
            }
            let _ = document::eval("window.__zlxRich && window.__zlxRich.clear();");
            if !pending.is_empty() {
                ui.pending_attachments.set(Vec::new());
                ui.draft.set(String::new());
                ui.rich_styles_json.set(None);
                send_pending_with_caption(ui, pending, rich_text.trim().to_string());
                return;
            }
            send_text_payload(ui, rich_text, rich_styles);
        });
        return;
    }
    // Đọc trực tiếp giá trị thật từ DOM `#draft` để không bao giờ rớt dấu tiếng Việt cuối khi nhấn Enter nhanh.
    spawn_forever(async move {
        let mut ui = ui;
        let dom_val = document::eval(
            "return (()=>{const t=document.getElementById('draft');if(!t)return null;if(t.__zlxComposing)return '__COMPOSING__';return t.value;})()",
        )
        .join::<Option<String>>()
        .await
        .ok()
        .flatten();
        if dom_val.as_deref() == Some("__COMPOSING__") {
            return;
        }
        let raw_text = dom_val
            .unwrap_or_else(|| ui.draft.peek().clone())
            .trim()
            .to_string();
        if !pending.is_empty() {
            ui.pending_attachments.set(Vec::new());
            ui::composer::set_draft_programmatic(ui, String::new(), false);
            send_pending_with_caption(ui, pending, raw_text);
            return;
        }
        if raw_text.is_empty() {
            return;
        }
        send_text_payload(ui, raw_text, None);
    });
}

fn is_image_path(path: &str) -> bool {
    let low = path.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp"]
        .iter()
        .any(|ext| low.ends_with(ext))
}

/// Đưa danh sách ảnh/tệp (từ Ctrl+V hoặc hộp thoại chọn ảnh) vào thanh preview phía trên ô soạn tin
/// để người dùng dán nhiều ảnh liên tiếp và gõ chữ gửi chung một lượt giống Zalo PC.
pub(crate) fn queue_pending_files(mut ui: Ui, paths: Vec<String>) {
    if paths.is_empty() {
        return;
    }
    spawn_forever(async move {
        let mut cur = ui.pending_attachments.read().clone();
        let base_ts = ui::common::now_ms();
        let mut added = 0usize;
        for (idx, path) in paths.into_iter().enumerate() {
            if cur.len() >= 10 {
                toast(
                    ui,
                    crate::i18n::t(
                        ui.lang(),
                        "Tối đa 10 ảnh/tệp trong một lượt gửi",
                        "Maximum 10 photos/files per send",
                    ),
                    false,
                );
                break;
            }
            if cur.iter().any(|x| x.path == path) {
                continue;
            }
            let p = std::path::Path::new(&path);
            let name = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("image.png")
                .to_string();
            let is_img = is_image_path(&path);
            let preview_url = if is_img {
                let p_clone = path.clone();
                let ext = p
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("png")
                    .to_ascii_lowercase();
                let fname = format!("paste-prev-{base_ts}-{idx}.{ext}");
                tokio::task::spawn_blocking(move || {
                    if let Some(dir) = api::thumbs_dir() {
                        let _ = std::fs::create_dir_all(&dir);
                        let dst = dir.join(&fname);
                        if std::fs::copy(&p_clone, &dst).is_ok() {
                            return format!("zasset://localhost/thumb/{fname}");
                        }
                    }
                    String::new()
                })
                .await
                .unwrap_or_default()
            } else {
                String::new()
            };
            cur.push(PendingAttachment {
                path,
                name,
                preview_url,
                is_image: is_img,
            });
            added += 1;
        }
        if added > 0 {
            ui.pending_attachments.set(cur);
            let _ = document::eval(
                "document.getElementById('rich-draft')?.focus() || document.getElementById('draft')?.focus();",
            );
        }
    });
}

fn send_pending_with_caption(ui: Ui, items: Vec<PendingAttachment>, caption: String) {
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    if items.is_empty() {
        return;
    }
    let last_img_idx = items.iter().rposition(|x| x.is_image);
    let groupable_total = items
        .iter()
        .filter(|x| x.is_image && zalo_app::media::is_groupable_image_path(&x.path))
        .count();
    let group_layout_id = if groupable_total > 1 {
        ui::common::now_ms().to_string()
    } else {
        String::new()
    };
    let total = items.len();
    toast(
        ui,
        if total == 1 {
            crate::i18n::t(ui.lang(), "Đang gửi ảnh…", "Sending photo…").to_string()
        } else if ui.lang().is_en() {
            format!("Sending {total} photos/files…")
        } else {
            format!("Đang gửi {total} ảnh/tệp…")
        },
        false,
    );
    spawn_forever(async move {
        let mut sent = 0usize;
        let mut caption_attached = false;
        let mut img_pos = 0usize;
        for (i, item) in items.iter().enumerate() {
            let cap = if !caption.is_empty() && last_img_idx == Some(i) {
                caption_attached = true;
                caption.as_str()
            } else {
                ""
            };
            let pg = if groupable_total > 1
                && item.is_image
                && zalo_app::media::is_groupable_image_path(&item.path)
            {
                let meta = api::PhotoGroupMeta {
                    group_layout_id: group_layout_id.clone(),
                    id_in_group: img_pos,
                    total_item_in_group: groupable_total,
                };
                img_pos += 1;
                Some(meta)
            } else {
                None
            };
            match api::send_file_with_options(&tid, &item.path, cap, pg.as_ref()).await {
                Ok(()) => sent += 1,
                Err(e) => toast(ui, e, true),
            }
        }
        if !caption.is_empty() && !caption_attached {
            send_text_payload(ui, caption, None);
        }
        if sent > 0 {
            reload_chat(ui, tid).await;
            load_threads(ui).await;
        }
    });
}

fn send_text_payload(mut ui: Ui, raw_text: String, explicit_styles: Option<Value>) {
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    let trimmed = raw_text.trim_matches(|c| c == '\u{200B}' || c == '\r').to_string();
    if trimmed.trim().is_empty() {
        return;
    }
    let (compiled_text, rich_styles) = if let Some(st) = explicit_styles.filter(|v| v.as_array().is_some_and(|a| !a.is_empty())) {
        // Đã serialize chính xác offset UTF-16 từ trình soạn thảo WYSIWYG `#rich-draft` —
        // giữ nguyên chuỗi gốc để không bao giờ bị lệch toạ độ `start`/`len` trên Zalo PC & Mobile.
        (trimmed, Some(st))
    } else {
        let active_fmt = ui.composer_fmt.read().clone();
        let fmt_enabled = *ui.composer_fmt_open.read() || active_fmt.has_any();
        if fmt_enabled {
            ui::composer::compile_rich_draft(trimmed.trim(), &active_fmt)
        } else {
            (trimmed.trim().to_string(), None)
        }
    };
    let text = if rich_styles.is_some() {
        compiled_text
    } else {
        emoji_shortcode::to_zalo_wire_emoticons(
            &emoji_shortcode::convert_all_shortcodes(&compiled_text),
        )
    };
    ui::composer::set_draft_programmatic(ui, String::new(), false);
    ui.rich_styles_json.set(None);
    ui.sticker_open.set(false);
    let stop_tid = tid.clone();
    spawn_forever(async move {
        api::typing_stop(&stop_tid).await;
    });
    let reply = ui.reply_to.read().clone();
    ui.reply_to.set(None);
    let my_uid = ui.me.read().uid.clone();
    let quote = reply.map(|m| {
        let from_uid = if m.mine {
            if !my_uid.is_empty() {
                my_uid.clone()
            } else {
                ui.my_uid.read().clone()
            }
        } else if !m.sender_uid.is_empty() {
            m.sender_uid.clone()
        } else {
            // Trong nhóm: tra uid thành viên theo tên hiển thị để KHÔNG gửi nhầm groupId làm qmsgOwner.
            ui.group_info
                .read()
                .members
                .iter()
                .find(|mem| !mem.name.is_empty() && mem.name == m.sender)
                .map(|mem| mem.uid.clone())
                .unwrap_or_else(|| tid.clone())
        };
        let attach = m.attachment.as_ref().map(|a| {
            json!({
                "title": a.title,
                "href": if !a.href.is_empty() { &a.href } else { &a.url },
                "thumb": a.thumb,
                "description": a.detail,
            })
            .to_string()
        });
        let mut q = json!({
            "fromUid": from_uid,
            "ownerId": from_uid,
            "owner": if m.mine { "Bạn" } else { m.sender.as_str() },
            "fromD": if m.mine { "Bạn" } else { m.sender.as_str() },
            "msgId": m.id,
            "globalMsgId": m.id,
            "cliMsgId": m.cli_id,
            "cliMsgType": m.kind,
            "msg": m.text,
            "ts": m.ts,
        });
        if let Some(att) = attach {
            q["attach"] = Value::String(att);
        }
        q
    });

    let ts = crate::ui::common::now_ms();
    let pending_id = format!("pending-{ts}");
    let text_props_str = rich_styles
        .as_ref()
        .map(|st| json!({ "styles": st, "ver": 0 }).to_string());
    let opt_raw = match (quote.as_ref(), text_props_str.as_ref()) {
        (Some(q), Some(tp)) => json!({ "action": "rtf", "title": text, "text": text, "params": tp, "quote": q }).to_string(),
        (None, Some(tp)) => json!({ "action": "rtf", "title": text, "text": text, "params": tp }).to_string(),
        (Some(q), None) => json!({ "text": text, "quote": q }).to_string(),
        (None, None) => String::new(),
    };
    let opt_rtf = if opt_raw.is_empty() {
        None
    } else {
        zalo_app::rtf::parse_rtf(&opt_raw)
    };
    let mut list = ui.messages.read().clone();
    list.push(api::Message {
        id: pending_id.clone(),
        cli_id: pending_id.clone(),
        text: text.clone(),
        ts,
        mine: true,
        kind: "webchat".into(),
        raw: opt_raw,
        rtf: opt_rtf,
        pending: true,
        ..Default::default()
    });
    list.sort_by_key(|m| m.ts);
    ui.messages.set(list);
    let next = *ui.scroll_seq.read() + 1;
    ui.scroll_seq.set(next);
    sync_thread_preview(ui, &tid, &text, ts);

    spawn_forever(async move {
        let sent = if let Some(styles) = rich_styles {
            match api::send_text_styled(&tid, &text, quote.clone(), Some(styles)).await {
                Ok(ids) => Ok(ids),
                Err(_) if quote.is_some() => api::send_text_styled(&tid, &text, None, None).await,
                Err(e) => Err(e),
            }
        } else {
            match quote {
                Some(q) => match api::send_text_quote(&tid, &text, q).await {
                    Ok(ids) => Ok(ids),
                    Err(_) => {
                        let r = api::send_text(&tid, &text).await;
                        if r.is_ok() {
                            toast(
                                ui,
                                crate::i18n::t(
                                    ui.lang(),
                                    "Không gửi được trích dẫn, đã gửi text",
                                    "Could not send quote, sent text only",
                                ),
                                true,
                            );
                        }
                        r
                    }
                },
                None => api::send_text(&tid, &text).await,
            }
        };
        match sent {
            Ok((cli, mid)) => {
                let mut list = ui.messages.read().clone();
                if let Some(m) = list.iter_mut().find(|m| m.id == pending_id) {
                    m.id = if mid.is_empty() { cli.clone() } else { mid };
                    m.cli_id = cli;
                    m.pending = false;
                    m.failed = false;
                }
                dedupe_messages(&mut list);
                ui.messages.set(list);
                api::invalidate_thread_msg_cache(&tid);
            }
            Err(e) => {
                let mut list = ui.messages.read().clone();
                if let Some(m) = list.iter_mut().find(|m| m.id == pending_id) {
                    m.pending = false;
                    m.failed = true;
                }
                ui.messages.set(list);
                toast(ui, e, true);
            }
        }
    });
}

/// Mở hộp thoại chọn tệp (GTK3 native trên Linux — hỗ trợ dán đường dẫn tệp vào thanh
/// đường dẫn / ô dán nhanh + nhấn Enter gửi luôn mà không phải click chọn lại như KDE portal).
#[cfg(target_os = "linux")]
async fn pick_files_native(
    title: String,
    filter: Option<(String, Vec<&'static str>)>,
    max_count: usize,
    lang: crate::i18n::Lang,
) -> Vec<String> {
    use gtk::prelude::*;
    let (tx, rx) = tokio::sync::oneshot::channel::<Vec<String>>();
    gtk::glib::idle_add_once(move || {
        let tx_cell = std::rc::Rc::new(std::cell::RefCell::new(Some(tx)));
        let dialog = gtk::FileChooserDialog::with_buttons(
            Some(title.as_str()),
            None::<&gtk::Window>,
            gtk::FileChooserAction::Open,
            &[
                (crate::i18n::t(lang, "Huỷ", "Cancel"), gtk::ResponseType::Cancel),
                (crate::i18n::t(lang, "Gửi / Chọn", "Open"), gtk::ResponseType::Accept),
            ],
        );
        dialog.set_select_multiple(true);
        dialog.set_local_only(true);
        dialog.set_default_response(gtk::ResponseType::Accept);

        if let Some((fname, exts)) = filter {
            let ff = gtk::FileFilter::new();
            ff.set_name(Some(&fname));
            for ext in exts {
                ff.add_pattern(&format!("*.{ext}"));
                ff.add_pattern(&format!("*.{}", ext.to_uppercase()));
            }
            dialog.add_filter(ff);
            let all = gtk::FileFilter::new();
            all.set_name(Some(crate::i18n::t(lang, "Tất cả tệp", "All files")));
            all.add_pattern("*");
            dialog.add_filter(all);
        }

        // Thanh dán nhanh đường dẫn tệp ngay trong hộp thoại: dán path + Enter là gửi luôn!
        let quick_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let quick_lbl = gtk::Label::new(Some(crate::i18n::t(
            lang,
            "Đường dẫn nhanh (Enter gửi luôn):",
            "Quick path (Enter to send):",
        )));
        let quick_entry = gtk::Entry::new();
        quick_entry.set_hexpand(true);
        quick_entry.set_placeholder_text(Some("/path/to/file.pdf"));
        quick_box.pack_start(&quick_lbl, false, false, 0);
        quick_box.pack_start(&quick_entry, true, true, 0);
        quick_box.show_all();
        dialog.set_extra_widget(&quick_box);

        let resolve_quick = |raw: &str| -> Vec<String> {
            let mut out = Vec::new();
            for line in raw.lines() {
                let mut s = line.trim().trim_matches('"').trim_matches('\'').to_string();
                if let Some(rest) = s.strip_prefix("file://") {
                    s = percent_decode_path(rest);
                } else if let Some(rest) = s.strip_prefix("~/") {
                    if let Ok(home) = std::env::var("HOME") {
                        s = format!("{home}/{rest}");
                    }
                }
                if !s.is_empty() && std::path::Path::new(&s).is_file() && !out.contains(&s) {
                    out.push(s);
                }
            }
            out
        };

        let dlg_enter = dialog.clone();
        let entry_enter = quick_entry.clone();
        quick_entry.connect_activate(move |_| {
            let text = entry_enter.text().to_string();
            let paths = resolve_quick(&text);
            if !paths.is_empty() {
                dlg_enter.response(gtk::ResponseType::Accept);
            }
        });

        let entry_resp = quick_entry.clone();
        let tx_resp = tx_cell.clone();
        dialog.connect_response(move |dlg, resp| {
            let mut paths = Vec::new();
            if resp == gtk::ResponseType::Accept {
                let quick_txt = entry_resp.text().to_string();
                paths = resolve_quick(&quick_txt);
                if paths.is_empty() {
                    paths = dlg
                        .filenames()
                        .into_iter()
                        .filter(|p| p.is_file())
                        .take(max_count)
                        .map(|p| p.display().to_string())
                        .collect();
                } else {
                    paths.truncate(max_count);
                }
            }
            dlg.close();
            if let Some(tx) = tx_resp.borrow_mut().take() {
                let _ = tx.send(paths);
            }
        });
        dialog.show();
    });
    rx.await.unwrap_or_default()
}

#[cfg(not(target_os = "linux"))]
async fn pick_files_native(
    title: String,
    filter: Option<(String, Vec<&'static str>)>,
    max_count: usize,
    _lang: crate::i18n::Lang,
) -> Vec<String> {
    let mut dlg = rfd::AsyncFileDialog::new().set_title(&title);
    if let Some((fname, exts)) = filter {
        dlg = dlg.add_filter(&fname, &exts);
    }
    dlg.pick_files()
        .await
        .map(|handles| {
            handles
                .into_iter()
                .take(max_count)
                .map(|h| h.path().display().to_string())
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn pick_file(ui: Ui) {
    spawn_forever(async move {
        let lang = ui.lang();
        let paths = pick_files_native(
            crate::i18n::t(lang, "Chọn tệp để gửi (tối đa 5)", "Choose files to send (up to 5)")
                .to_string(),
            None,
            5,
            lang,
        )
        .await;
        if !paths.is_empty() {
            send_files_now(ui, paths);
        }
    });
}

/// Tool chọn ảnh (lọc loại ảnh, hỗ trợ chọn nhiều) — đưa vào thanh preview để gửi kèm chữ.
pub(crate) fn pick_image(ui: Ui) {
    spawn_forever(async move {
        let lang = ui.lang();
        let paths = pick_files_native(
            crate::i18n::t(lang, "Chọn ảnh để gửi (tối đa 10)", "Choose photos to send (up to 10)")
                .to_string(),
            Some((
                crate::i18n::t(lang, "Ảnh", "Images").to_string(),
                vec!["png", "jpg", "jpeg", "gif", "webp", "bmp", "avif"],
            )),
            10,
            lang,
        )
        .await;
        if !paths.is_empty() {
            queue_pending_files(ui, paths);
        }
    });
}

/// Gửi nhanh biểu tượng Like 👍 khi ô soạn tin trống (như Zalo PC).
pub(crate) fn send_quick_like(ui: Ui) {
    send_text_payload(ui, "👍".to_string(), None);
}

/// Đọc ảnh hoặc danh sách tệp từ clipboard Linux (`wl-paste` Wayland / `xclip` X11)
/// và gửi ngay vào hội thoại đang mở. Khi `explicit == false` (từ Ctrl+V),
/// nếu clipboard chỉ chứa text thường thì lặng lẽ bỏ qua để textarea dán text.
pub(crate) fn paste_clipboard_media(ui: Ui, explicit: bool) {
    let Some(_tid) = ui.active.read().clone() else {
        return;
    };
    spawn_forever(async move {
        let res = tokio::task::spawn_blocking(read_linux_clipboard_media).await;
        match res {
            Ok(Some(paths)) if !paths.is_empty() => {
                queue_pending_files(ui, paths);
            }
            _ => {
                if explicit {
                    toast(
                        ui,
                        crate::i18n::t(
                            ui.lang(),
                            "Clipboard hiện không có ảnh hoặc tệp để dán",
                            "Clipboard has no image or file to paste",
                        ),
                        false,
                    );
                }
            }
        }
    });
}

fn read_linux_clipboard_media() -> Option<Vec<String>> {
    use std::process::Command;

    let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let list_types = || -> String {
        if is_wayland {
            if let Ok(o) = Command::new("wl-paste").arg("--list-types").output() {
                if o.status.success() {
                    return String::from_utf8_lossy(&o.stdout).to_string();
                }
            }
        }
        if let Ok(o) = Command::new("xclip")
            .args(["-selection", "clipboard", "-t", "TARGETS", "-o"])
            .output()
        {
            if o.status.success() {
                return String::from_utf8_lossy(&o.stdout).to_string();
            }
        }
        String::new()
    };

    let read_mime = |mime: &str| -> Option<Vec<u8>> {
        if is_wayland {
            if let Ok(o) = Command::new("wl-paste")
                .args(["--no-newline", "--type", mime])
                .output()
            {
                if o.status.success() && !o.stdout.is_empty() {
                    return Some(o.stdout);
                }
            }
        }
        if let Ok(o) = Command::new("xclip")
            .args(["-selection", "clipboard", "-t", mime, "-o"])
            .output()
        {
            if o.status.success() && !o.stdout.is_empty() {
                return Some(o.stdout);
            }
        }
        None
    };

    let types = list_types();
    if types.contains("text/uri-list") {
        if let Some(raw) = read_mime("text/uri-list") {
            let s = String::from_utf8_lossy(&raw);
            let mut paths = Vec::new();
            for line in s.lines() {
                let l = line.trim();
                if let Some(rest) = l.strip_prefix("file://") {
                    let decoded = percent_decode_path(rest);
                    if std::path::Path::new(&decoded).is_file() {
                        paths.push(decoded);
                        if paths.len() >= 5 {
                            break;
                        }
                    }
                }
            }
            if !paths.is_empty() {
                return Some(paths);
            }
        }
    }

    // Hỗ trợ copy nhanh đường dẫn tệp dạng text (`/home/.../a.pdf` hoặc `file:///...`) → Ctrl+V đính kèm luôn!
    if types.contains("text/plain") {
        if let Some(raw) = read_mime("text/plain") {
            let s = String::from_utf8_lossy(&raw);
            let lines: Vec<&str> = s.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
            if !lines.is_empty() && lines.len() <= 5 {
                let mut paths = Vec::new();
                let mut all_files = true;
                for l in lines {
                    let mut p = l.trim_matches('"').trim_matches('\'').to_string();
                    if let Some(rest) = p.strip_prefix("file://") {
                        p = percent_decode_path(rest);
                    }
                    if p.starts_with('/') && std::path::Path::new(&p).is_file() {
                        paths.push(p);
                    } else {
                        all_files = false;
                        break;
                    }
                }
                if all_files && !paths.is_empty() {
                    return Some(paths);
                }
            }
        }
    }

    for (mime, ext) in [
        ("image/png", "png"),
        ("image/jpeg", "jpg"),
        ("image/webp", "webp"),
    ] {
        if types.contains(mime) {
            if let Some(bytes) = read_mime(mime) {
                let ts = ui::common::now_ms();
                let path = std::env::temp_dir().join(format!("zalux-paste-{ts}.{ext}"));
                if std::fs::write(&path, &bytes).is_ok() {
                    return Some(vec![path.display().to_string()]);
                }
            }
        }
    }
    None
}

fn percent_decode_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let h = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|s| u8::from_str_radix(s, 16).ok());
            if let Some(b) = h {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) fn send_files_now(ui: Ui, paths: Vec<String>) {
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    if paths.is_empty() {
        return;
    }
    let total = paths.len();
    toast(
        ui,
        if total == 1 {
            crate::i18n::t(ui.lang(), "Đang gửi tệp…", "Sending file…").to_string()
        } else if ui.lang().is_en() {
            format!("Sending {total} files…")
        } else {
            format!("Đang gửi {total} tệp…")
        },
        false,
    );
    let groupable_total = paths
        .iter()
        .filter(|p| zalo_app::media::is_groupable_image_path(p))
        .count();
    let group_layout_id = if groupable_total > 1 {
        ui::common::now_ms().to_string()
    } else {
        String::new()
    };
    spawn_forever(async move {
        let mut sent = 0usize;
        let mut img_pos = 0usize;
        for path in paths {
            let pg = if groupable_total > 1 && zalo_app::media::is_groupable_image_path(&path) {
                let meta = api::PhotoGroupMeta {
                    group_layout_id: group_layout_id.clone(),
                    id_in_group: img_pos,
                    total_item_in_group: groupable_total,
                };
                img_pos += 1;
                Some(meta)
            } else {
                None
            };
            match api::send_file_with_options(&tid, &path, "", pg.as_ref()).await {
                Ok(()) => sent += 1,
                Err(e) => toast(ui, e, true),
            }
        }
        if sent > 0 {
            toast(
                ui,
                if sent == 1 {
                    crate::i18n::t(ui.lang(), "Đã gửi tệp", "File sent").to_string()
                } else if ui.lang().is_en() {
                    format!("Sent {sent}/{total} files")
                } else {
                    format!("Đã gửi {sent}/{total} tệp")
                },
                false,
            );
            reload_chat(ui, tid).await;
        }
    });
}

// ---------------------------------------------------------------------------
// Hành động trên tin nhắn
// ---------------------------------------------------------------------------

fn msg_at(ui: &Ui, idx: usize) -> Option<api::Message> {
    ui.messages.read().get(idx).cloned()
}

/// Bắn hiệu ứng tim / cảm xúc bay lên ngay trên bong bóng tin nhắn (khi click
/// hoặc khi nhận WebSocket push từ người khác như bản gốc Zalo).
pub(crate) fn trigger_reaction_burst(mut ui: Ui, msg_id: String, cli_id: String, icon: String) {
    let key = if !msg_id.is_empty() { msg_id } else { cli_id };
    if key.is_empty() || icon.is_empty() {
        return;
    }
    let seq = *ui.burst_seq.read() + 1;
    ui.burst_seq.set(seq);
    {
        let mut list = ui.heart_bursts.write();
        list.push((seq, key, icon));
        if list.len() > 16 {
            let drain = list.len() - 16;
            list.drain(0..drain);
        }
    }
    spawn_forever(async move {
        tokio::time::sleep(Duration::from_millis(950)).await;
        ui.heart_bursts.write().retain(|(s, _, _)| *s != seq);
    });
}

pub(crate) fn react_to(mut ui: Ui, idx: usize, code: &str) {
    let Some(m) = msg_at(&ui, idx) else { return };
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    if !reaction::can_send_reaction(&m) {
        toast(
            ui,
            crate::i18n::t(
                ui.lang(),
                "Tin nhắn thiếu mã để thả cảm xúc",
                "Message is missing an ID to react",
            ),
            true,
        );
        return;
    }
    let code = code.to_string();
    let uid = ui.my_uid.read().clone();
    // Cập nhật lạc quan tại chỗ + bắn tim ngay tức thì (không phải đợi WS echo).
    if !code.is_empty() {
        trigger_reaction_burst(ui, m.id.clone(), m.cli_id.clone(), code.clone());
    }
    let target_id = if !m.id.is_empty() { m.id.as_str() } else { m.cli_id.as_str() };
    // Đánh dấu lượt thả lạc quan để khi WS echo về không cộng dồn lần 2 trong RAM.
    {
        let now = ui::common::now_ms();
        let norm_code = if code.is_empty() {
            String::new()
        } else {
            reaction::norm_icon(&code).to_string()
        };
        let mut pend = ui.pending_own_reacts.write();
        pend.retain(|(_, _, ts)| now - *ts < 10_000);
        pend.push((target_id.to_string(), norm_code, now));
    }
    let ev = reaction::ReactionEvent {
        thread_id: tid.as_str(),
        msg_id: target_id,
        icon: code.as_str(),
        uid: uid.as_str(),
        removed: code.is_empty(),
    };
    {
        let mut list = ui.messages.read().clone();
        if reaction::apply_reaction_active(Some(&tid), &mut list, &ev) {
            ui.messages.set(list);
        }
    }
    let before = m.clone();
    spawn_forever(async move {
        match api::react(&tid, &m.id, &m.cli_id, &code).await {
            Ok(()) => {
                // Reconcile nhẹ nếu sau 5s dữ liệu chưa đồng nhất.
                tokio::time::sleep(Duration::from_secs(5)).await;
                let unchanged = ui
                    .messages
                    .read()
                    .iter()
                    .find(|x| x.id == before.id || x.cli_id == before.cli_id)
                    .map(|x| x.reactions == before.reactions)
                    .unwrap_or(false);
                if unchanged && ui.active.read().as_deref() == Some(tid.as_str()) {
                    reload_chat(ui, tid).await;
                }
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

/// Click trái vào nút cảm xúc nhanh góc tin nhắn: thả/spam ngay +1 cảm xúc đang đặt mặc định
/// (mặc định là tim `/-heart`, không gỡ khi bấm lặp — đúng chuẩn Zalo PC).
pub(crate) fn spam_quick_reaction(ui: Ui, idx: usize) {
    let code = ui.quick_react_code.read().clone();
    let code = if code.trim().is_empty() {
        reaction::HEART.to_string()
    } else {
        code
    };
    react_to(ui, idx, &code);
}

/// Chọn cảm xúc từ popup: vừa thả +1 cảm xúc đó, vừa đặt làm mặc định (và lưu bền) để click spam nhanh.
pub(crate) fn pick_reaction(mut ui: Ui, idx: usize, code: &str) {
    let trimmed = code.trim();
    if !trimmed.is_empty() {
        ui.quick_react_code.set(trimmed.to_string());
        let updated = crate::system::window_state::update_settings(&serde_json::json!({
            "quick_react_default": trimmed,
        }));
        ui.shell_settings.set(updated);
    }
    react_to(ui, idx, code);
}

/// Chỉ đổi emoji mặc định để click spam nhanh (không thả thêm reaction ngay lập tức).
pub(crate) fn set_quick_react_default_only(mut ui: Ui, code: &str) {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return;
    }
    ui.quick_react_code.set(trimmed.to_string());
    let updated = crate::system::window_state::update_settings(&serde_json::json!({
        "quick_react_default": trimmed,
    }));
    ui.shell_settings.set(updated);
}

/// Thêm hoặc xoá một cảm xúc khỏi thanh cá nhân (giữ 1..=8 icon, lưu bền vào `shell-settings.json`).
pub(crate) fn toggle_personal_quick_react(mut ui: Ui, code: &str) {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return;
    }
    let norm = reaction::norm_icon(trimmed);
    let mut bar = ui.shell_settings.read().quick_react_bar.clone();
    if bar.is_empty() {
        bar = crate::system::window_state::default_quick_react_bar();
    }
    if let Some(pos) = bar.iter().position(|x| reaction::norm_icon(x) == norm) {
        if bar.len() <= 1 {
            toast(
                ui,
                crate::i18n::t(
                    ui.lang(),
                    "Thanh cá nhân cần giữ lại ít nhất 1 cảm xúc",
                    "Keep at least 1 reaction on your bar",
                ),
                false,
            );
            return;
        }
        bar.remove(pos);
    } else {
        if bar.len() >= 8 {
            toast(
                ui,
                crate::i18n::t(
                    ui.lang(),
                    "Thanh cá nhân tối đa 8 cảm xúc — hãy xoá bớt trước khi thêm",
                    "Maximum 8 reactions on your bar — remove one first",
                ),
                false,
            );
            return;
        }
        bar.push(trimmed.to_string());
    }
    let updated = crate::system::window_state::update_settings(&serde_json::json!({
        "quick_react_bar": bar,
    }));
    ui.shell_settings.set(updated);
}

/// Đổi vị trí 1 cảm xúc trên thanh cá nhân bằng kéo thả (`from_idx` → `to_idx`).
pub(crate) fn reorder_personal_quick_react(mut ui: Ui, from_idx: usize, to_idx: usize) {
    if from_idx == to_idx {
        return;
    }
    let mut bar = ui.shell_settings.read().quick_react_bar.clone();
    if bar.is_empty() {
        bar = crate::system::window_state::default_quick_react_bar();
    }
    if from_idx >= bar.len() || to_idx >= bar.len() {
        return;
    }
    let item = bar.remove(from_idx);
    bar.insert(to_idx, item);
    let updated = crate::system::window_state::update_settings(&serde_json::json!({
        "quick_react_bar": bar,
    }));
    ui.shell_settings.set(updated);
}

/// Khôi phục thanh cảm xúc cá nhân về 6 cảm xúc mặc định của Zalo.
pub(crate) fn reset_personal_quick_react(mut ui: Ui) {
    let def = crate::system::window_state::default_quick_react_bar();
    let updated = crate::system::window_state::update_settings(&serde_json::json!({
        "quick_react_bar": def,
        "quick_react_default": reaction::HEART,
    }));
    ui.quick_react_code.set(reaction::HEART.to_string());
    ui.shell_settings.set(updated);
}

pub(crate) fn pin_msg(mut ui: Ui, idx: usize) {
    let Some(m) = msg_at(&ui, idx) else { return };
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    if m.id.is_empty() && m.cli_id.is_empty() {
        toast(
            ui,
            crate::i18n::t(ui.lang(), "Tin nhắn thiếu id để ghim", "Message is missing an ID to pin"),
            true,
        );
        return;
    }
    let text = if m.text.trim().is_empty() {
        api::preview_text(&m)
    } else {
        m.text.clone()
    };
    let my_uid = ui.me.read().uid.clone();
    let my_name = ui.me.read().name.clone();
    let sender_uid = if m.mine {
        my_uid
    } else if !m.sender_uid.is_empty() {
        m.sender_uid.clone()
    } else {
        tid.clone()
    };
    let sender_name = if m.mine {
        my_name
    } else {
        m.sender.clone()
    };
    let msg_type = m.kind.clone();
    spawn_forever(async move {
        match api::pin(
            &tid,
            &m.id,
            &m.cli_id,
            &sender_uid,
            &sender_name,
            &text,
            &msg_type,
        )
        .await
        {
            Ok(()) => {
                toast(
                    ui,
                    crate::i18n::t(ui.lang(), "Đã ghim tin nhắn", "Message pinned"),
                    false,
                );
                let pins = api::pinned(&tid).await;
                ui.pinned.set(pins);
                ui.pinned_hidden.set(false);
                reload_chat(ui, tid).await;
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

pub(crate) fn star_msg(mut ui: Ui, idx: usize) {
    let Some(m) = msg_at(&ui, idx) else { return };
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    let ts = m.ts;
    let text = m.text.clone();
    let starred = m.starred;
    // Đổi ngay để UI phản hồi tức thì.
    let mut list = ui.messages.read().clone();
    if let Some(x) = list.get_mut(idx) {
        x.starred = !starred;
    }
    ui.messages.set(list);
    spawn_forever(async move {
        match api::star(&tid, ts, &text) {
            Ok(()) => { /* đã đổi local */ }
            Err(e) => {
                let mut list = ui.messages.read().clone();
                if let Some(x) = list.get_mut(idx) {
                    x.starred = starred;
                }
                ui.messages.set(list);
                toast(ui, e, true);
            }
        }
    });
}

pub(crate) fn enter_select_mode(mut ui: Ui, idx: usize) {
    ui.msg_menu.set(None);
    ui.menu_more.set(false);
    ui.select_mode.set(true);
    let mut cur = ui.selected_msgs.read().clone();
    if !cur.contains(&idx) {
        cur.push(idx);
        cur.sort_unstable();
    }
    ui.selected_msgs.set(cur);
}

pub(crate) fn toggle_select_msg(mut ui: Ui, idx: usize) {
    let mut cur = ui.selected_msgs.read().clone();
    if let Some(pos) = cur.iter().position(|x| *x == idx) {
        cur.remove(pos);
    } else {
        cur.push(idx);
        cur.sort_unstable();
    }
    ui.selected_msgs.set(cur);
}

pub(crate) fn exit_select_mode(mut ui: Ui) {
    ui.select_mode.set(false);
    ui.selected_msgs.set(Vec::new());
}

pub(crate) fn copy_selected_msgs(ui: Ui) {
    let indices = ui.selected_msgs.read().clone();
    if indices.is_empty() {
        return;
    }
    let msgs = ui.messages.read().clone();
    let mut lines = Vec::new();
    for idx in indices {
        let Some(m) = msgs.get(idx) else { continue };
        let body = if m.text.trim().is_empty() {
            api::preview_text(m)
        } else {
            m.text.clone()
        };
        if !body.trim().is_empty() {
            let who = if m.mine {
                crate::i18n::t(ui.lang(), "Bạn", "You").to_string()
            } else if !m.sender.trim().is_empty() {
                m.sender.clone()
            } else {
                String::new()
            };
            if who.is_empty() {
                lines.push(body);
            } else {
                lines.push(format!("{who}: {body}"));
            }
        }
    }
    if lines.is_empty() {
        return;
    }
    let joined = lines.join("\n");
    copy_text(ui, joined);
    exit_select_mode(ui);
}

pub(crate) fn forward_selected_msgs(mut ui: Ui) {
    let mut indices = ui.selected_msgs.read().clone();
    if indices.is_empty() {
        return;
    }
    indices.sort_unstable();
    indices.dedup();
    ui.forward_for.set(None);
    ui.forward_batch.set(Some(indices));
}

pub(crate) fn forward_batch_now(
    mut ui: Ui,
    indices: Vec<usize>,
    targets: Vec<String>,
    note: String,
    mut sending: Option<Signal<bool>>,
) {
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    if indices.is_empty() || targets.is_empty() {
        return;
    }
    let all_msgs = ui.messages.read().clone();
    let mut items: Vec<(Value, String)> = Vec::new();
    for idx in indices {
        let Some(m) = all_msgs.get(idx) else { continue };
        let payload = if m.raw.trim_start().starts_with('{') {
            serde_json::from_str::<Value>(&m.raw).unwrap_or_else(|_| json!({ "text": m.text }))
        } else if m.text.trim().is_empty() {
            json!({ "text": api::preview_text(m) })
        } else {
            json!({ "text": m.text })
        };
        let msg_type = if !m.kind.is_empty() {
            m.kind.clone()
        } else if let Some(att) = &m.attachment {
            match att.kind.as_str() {
                "image" => "chat.photo".to_string(),
                "video" => "chat.video.msg".to_string(),
                "file" => "share.file".to_string(),
                "gif" => "chat.gif".to_string(),
                "voice" => "chat.voice".to_string(),
                "link" => "chat.recommended".to_string(),
                _ => "webchat".to_string(),
            }
        } else if m.sticker.is_some() {
            "chat.sticker".to_string()
        } else {
            "webchat".to_string()
        };
        items.push((payload, msg_type));
    }
    if items.is_empty() {
        return;
    }
    let companion_note = note.trim().to_string();
    let msg_count = items.len();
    let target_count = targets.len();
    spawn_forever(async move {
        let mut last_err: Option<String> = None;
        let mut ok_count = 0usize;
        for (payload, msg_type) in &items {
            match api::forward_many(&tid, &targets, payload, msg_type).await {
                Ok(()) => ok_count += 1,
                Err(e) => last_err = Some(e),
            }
        }
        if ok_count > 0 && !companion_note.is_empty() {
            for target_id in &targets {
                let _ = api::send_text(target_id, &companion_note).await;
            }
        }
        for target_id in &targets {
            api::invalidate_thread_msg_cache(target_id);
        }
        if ok_count > 0 {
            ui.forward_batch.set(None);
            ui.forward_search.set(String::new());
            exit_select_mode(ui);
            if let Some(active_id) = ui.active.read().clone() {
                if targets.iter().any(|t| t == &active_id) {
                    reload_chat(ui, active_id).await;
                }
            }
            load_threads(ui).await;
            let lang = ui.lang();
            let text = if lang.is_en() {
                format!("Shared {ok_count}/{msg_count} messages to {target_count} conversations")
            } else {
                format!("Đã chia sẻ {ok_count}/{msg_count} tin nhắn tới {target_count} hội thoại")
            };
            toast(ui, text, false);
        } else {
            if let Some(ref mut s) = sending {
                s.set(false);
            }
            toast(
                ui,
                last_err.unwrap_or_else(|| {
                    crate::i18n::t(ui.lang(), "Chia sẻ thất bại", "Share failed").to_string()
                }),
                true,
            );
        }
    });
}

pub(crate) fn recall_selected_msgs(ui: Ui) {
    let indices = ui.selected_msgs.read().clone();
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    let msgs = ui.messages.read().clone();
    let targets: Vec<(String, String)> = indices
        .into_iter()
        .filter_map(|i| msgs.get(i))
        .filter(|m| m.mine && (!m.id.is_empty() || !m.cli_id.is_empty()))
        .map(|m| (m.id.clone(), m.cli_id.clone()))
        .collect();
    if targets.is_empty() {
        toast(
            ui,
            crate::i18n::t(
                ui.lang(),
                "Chỉ có thể thu hồi tin nhắn của chính bạn",
                "Only your own messages can be recalled",
            ),
            true,
        );
        return;
    }
    exit_select_mode(ui);
    spawn_forever(async move {
        let mut ok = 0usize;
        for (mid, cid) in targets {
            if api::recall(&tid, &mid, &cid).await.is_ok() {
                ok += 1;
            }
        }
        if ok > 0 {
            reload_chat(ui, tid).await;
            load_threads(ui).await;
        }
    });
}

pub(crate) fn delete_selected_msgs(ui: Ui) {
    let indices = ui.selected_msgs.read().clone();
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    let msgs = ui.messages.read().clone();
    let targets: Vec<(String, String, String)> = indices
        .into_iter()
        .filter_map(|i| msgs.get(i))
        .filter(|m| !m.id.is_empty() || !m.cli_id.is_empty())
        .map(|m| {
            let owner = if m.mine {
                String::new()
            } else if !m.sender_uid.is_empty() {
                m.sender_uid.clone()
            } else {
                tid.clone()
            };
            (m.id.clone(), m.cli_id.clone(), owner)
        })
        .collect();
    if targets.is_empty() {
        return;
    }
    exit_select_mode(ui);
    spawn_forever(async move {
        let mut ok = 0usize;
        for (mid, cid, owner) in targets {
            if api::delete_for_me(&tid, &mid, &cid, &owner).await.is_ok() {
                ok += 1;
            }
        }
        if ok > 0 {
            reload_chat(ui, tid).await;
            load_threads(ui).await;
        }
    });
}

pub(crate) fn recall_msg(ui: Ui, idx: usize) {
    let Some(m) = msg_at(&ui, idx) else { return };
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    spawn_forever(async move {
        match api::recall(&tid, &m.id, &m.cli_id).await {
            Ok(()) => {
                reload_chat(ui, tid).await;
                load_threads(ui).await;
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

pub(crate) fn delete_msg(ui: Ui, idx: usize) {
    let Some(m) = msg_at(&ui, idx) else { return };
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    let owner_uid = if m.mine {
        String::new()
    } else if !m.sender_uid.is_empty() {
        m.sender_uid.clone()
    } else {
        tid.clone()
    };
    spawn_forever(async move {
        match api::delete_for_me(&tid, &m.id, &m.cli_id, &owner_uid).await {
            Ok(()) => {
                reload_chat(ui, tid).await;
                load_threads(ui).await;
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

pub(crate) fn resolve_cloud_id(ui: &Ui) -> Option<String> {
    // Chỉ nhận thread Cloud/"My Documents" thật (avatar zds_cic_my_documents)
    // hoặc id đã ghi nhớ khi phát hiện cloud (`send2me_id`). KHÔNG fallback về
    // uid của chính mình — gửi vào self-chat không đưa nội dung vào My Documents.
    ui.threads
        .read()
        .iter()
        .find(|t| t.cloud && !t.id.is_empty())
        .map(|t| t.id.clone())
        .or_else(api::send2me_id)
}

pub(crate) fn save_url_to_cloud_now(ui: Ui, url: String, name: String) {
    let url = url.trim().to_string();
    if url.is_empty() {
        toast(
            ui,
            crate::i18n::t(
                ui.lang(),
                "Không có URL media để lưu vào Cloud",
                "No media URL to save to Cloud",
            ),
            true,
        );
        return;
    }
    let Some(cloud_id) = resolve_cloud_id(&ui) else {
        toast(
            ui,
            crate::i18n::t(
                ui.lang(),
                "Chưa tìm thấy hội thoại Cloud / My Documents",
                "Cloud / My Documents chat not found",
            ),
            true,
        );
        return;
    };
    // Chống bấm đúp nhiều lần cùng 1 URL khi đang upload sang My Documents (tránh tạo tin trùng trên server).
    static IN_FLIGHT_CLOUD: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
        std::sync::OnceLock::new();
    let guard_set = IN_FLIGHT_CLOUD.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()));
    let inflight_key = format!("{cloud_id}:{url}");
    {
        if let Ok(mut set) = guard_set.lock() {
            if !set.insert(inflight_key.clone()) {
                return;
            }
        }
    }
    toast(
        ui,
        crate::i18n::t(
            ui.lang(),
            "Đang lưu vào My Documents…",
            "Saving to My Documents…",
        ),
        false,
    );
    spawn_forever(async move {
        let res = api::save_media_to_cloud(&cloud_id, &url, &name).await;
        if let Ok(mut set) = guard_set.lock() {
            set.remove(&inflight_key);
        }
        match res {
            Ok(()) => {
                api::invalidate_thread_msg_cache(&cloud_id);
                if ui.active.read().as_deref() == Some(cloud_id.as_str()) {
                    reload_chat(ui, cloud_id.clone()).await;
                }
                load_threads(ui).await;
                toast(
                    ui,
                    crate::i18n::t(
                        ui.lang(),
                        "Đã lưu vào My Documents (Cloud)",
                        "Saved to My Documents (Cloud)",
                    ),
                    false,
                );
            }
            Err(e) => toast(
                ui,
                format!(
                    "{}: {e}",
                    crate::i18n::t(ui.lang(), "Lưu vào Cloud lỗi", "Failed to save to Cloud")
                ),
                true,
            ),
        }
    });
}

pub(crate) fn forward_many_now(
    mut ui: Ui,
    idx: usize,
    targets: Vec<String>,
    note: String,
    mut sending: Option<Signal<bool>>,
) {
    let Some(m) = msg_at(&ui, idx) else { return };
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    if targets.is_empty() {
        return;
    }
    // Tin media: gửi lại đúng content JSON gốc; tin text: payload text.
    let payload = if m.raw.trim_start().starts_with('{') {
        serde_json::from_str::<Value>(&m.raw).unwrap_or_else(|_| json!({ "text": m.text }))
    } else if m.text.trim().is_empty() {
        json!({ "text": api::preview_text(&m) })
    } else {
        json!({ "text": m.text })
    };
    let msg_type = if !m.kind.is_empty() {
        m.kind.clone()
    } else if let Some(att) = &m.attachment {
        match att.kind.as_str() {
            "image" => "chat.photo".to_string(),
            "video" => "chat.video.msg".to_string(),
            "file" => "share.file".to_string(),
            "gif" => "chat.gif".to_string(),
            "voice" => "chat.voice".to_string(),
            "link" => "chat.recommended".to_string(),
            _ => "webchat".to_string(),
        }
    } else if m.sticker.is_some() {
        "chat.sticker".to_string()
    } else {
        "webchat".to_string()
    };
    let cloud_id = resolve_cloud_id(&ui);
    let is_cloud_only = targets.len() == 1
        && cloud_id
            .as_deref()
            .is_some_and(|cid| cid == targets[0].as_str());
    let fallback_media = m.attachment.as_ref().and_then(|a| {
        let u = if !a.href.is_empty() {
            a.href.clone()
        } else if !a.url.is_empty() {
            a.url.clone()
        } else {
            a.thumb.clone()
        };
        if u.trim().is_empty() {
            None
        } else {
            Some((u, crate::ui::media::file_name_hint(&a.kind, &a.title, &a.url)))
        }
    });
    let count = targets.len();
    let companion_note = note.trim().to_string();
    spawn_forever(async move {
        let finalize_targets = |targets_done: &[String]| {
            for target_id in targets_done {
                api::invalidate_thread_msg_cache(target_id);
            }
        };
        match api::forward_many(&tid, &targets, &payload, &msg_type).await {
            Ok(()) => {
                if !companion_note.is_empty() {
                    for target_id in &targets {
                        let _ = api::send_text(target_id, &companion_note).await;
                    }
                }
                finalize_targets(&targets);
                ui.forward_for.set(None);
                ui.forward_search.set(String::new());
                if let Some(active_id) = ui.active.read().clone() {
                    if targets.iter().any(|t| t == &active_id) {
                        reload_chat(ui, active_id).await;
                    }
                }
                load_threads(ui).await;
                let lang = ui.lang();
                let msg = if is_cloud_only {
                    crate::i18n::t(
                        lang,
                        "Đã lưu vào My Documents (Cloud)",
                        "Saved to My Documents (Cloud)",
                    )
                    .to_string()
                } else if count == 1 {
                    crate::i18n::t(lang, "Đã chuyển tiếp", "Forwarded").to_string()
                } else if lang.is_en() {
                    format!("Forwarded to {count} conversations")
                } else {
                    format!("Đã chuyển tiếp tới {count} hội thoại")
                };
                toast(ui, msg, false);
            }
            Err(e) => {
                // Nếu lưu media sang My Documents bị lỗi forward (link CDN cũ/thiếu params) → fallback tải tạm + gửi file!
                if is_cloud_only {
                    if let Some((media_url, media_name)) = fallback_media {
                        if api::save_media_to_cloud(&targets[0], &media_url, &media_name)
                            .await
                            .is_ok()
                        {
                            if !companion_note.is_empty() {
                                let _ = api::send_text(&targets[0], &companion_note).await;
                            }
                            finalize_targets(&targets);
                            ui.forward_for.set(None);
                            ui.forward_search.set(String::new());
                            if ui.active.read().as_deref() == Some(targets[0].as_str()) {
                                reload_chat(ui, targets[0].clone()).await;
                            }
                            load_threads(ui).await;
                            toast(
                                ui,
                                crate::i18n::t(
                                    ui.lang(),
                                    "Đã lưu media vào My Documents (Cloud)",
                                    "Saved media to My Documents (Cloud)",
                                ),
                                false,
                            );
                            return;
                        }
                    }
                }
                if let Some(ref mut s) = sending {
                    s.set(false);
                }
                toast(ui, e, true);
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn poll_create_now(
    mut ui: Ui,
    group_id: String,
    question: String,
    options: Vec<String>,
    allow_multi: bool,
    allow_add: bool,
    is_anonymous: bool,
) {
    let q = question.trim().to_string();
    let clean_opts: Vec<String> = options
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if q.is_empty() || clean_opts.len() < 2 {
        toast(
            ui,
            crate::i18n::t(
                ui.lang(),
                "Nhập câu hỏi và ít nhất 2 lựa chọn",
                "Enter a question and at least 2 options",
            ),
            true,
        );
        return;
    }
    spawn_forever(async move {
        match api::poll_create(
            &group_id,
            &q,
            &clean_opts,
            allow_multi,
            allow_add,
            false,
            is_anonymous,
            0,
        )
        .await
        {
            Ok(_) => {
                ui.poll_modal_open.set(false);
                ui.poll_copy_detail.set(String::new());
                toast(
                    ui,
                    crate::i18n::t(
                        ui.lang(),
                        "Đã tạo bình chọn mới trong nhóm",
                        "Created new group poll",
                    ),
                    false,
                );
                reload_chat(ui, group_id).await;
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

/// Copy bình chọn có sẵn → mở modal tạo bình chọn mới đã điền sẵn câu hỏi +
/// các phương án (tính năng riêng Zalux, Zalo gốc không có).
/// Copy bình chọn có sẵn → mở form tạo mới đã điền sẵn. Mở form NGAY bằng
/// dữ liệu nhẹ từ tin nhắn (phản hồi tức thì), rồi nâng cấp bằng chi tiết đầy
/// đủ từ server (kèm danh sách lựa chọn) — form chỉ nhận phần còn trống,
/// không đè chữ người dùng đã gõ.
pub(crate) fn poll_copy_new(mut ui: Ui, poll: api::PollInfo) {
    let pid = poll.poll_id;
    ui.poll_prefill.set(Some(poll));
    ui.poll_modal_open.set(true);
    if pid > 0 {
        spawn_forever(async move {
            if let Ok(fresh) = api::poll_detail(pid).await {
                if !fresh.options.is_empty() {
                    ui.poll_prefill.set(Some(fresh));
                }
            }
        });
    }
}

pub(crate) fn toggle_msg_hidden_now(mut ui: Ui, idx: usize, hidden: bool) {
    let Some(m) = msg_at(&ui, idx) else { return };
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    if let Err(e) = api::set_message_hidden(&tid, &m.id, &m.cli_id, m.ts, hidden) {
        toast(ui, e, true);
        return;
    }
    let mut list = ui.messages.read().clone();
    if let Some(x) = list.get_mut(idx) {
        x.hidden = hidden;
    }
    let tail_start = list.len().saturating_sub(api::THREAD_MSG_CACHE_MAX_LEN);
    api::update_thread_msg_cache(&tid, &list[tail_start..]);
    ui.messages.set(list);
    ui.hidden_msgs_cache.set(api::hidden_or_trashed_messages(100));
    toast(
        ui,
        if hidden {
            crate::i18n::t(
                ui.lang(),
                "Đã ẩn tin nhắn (bấm biểu tượng Mắt trên thanh chat hoặc vào Thùng rác để xem)",
                "Message hidden (click the Eye icon on the chat bar or open Trash to view)",
            )
        } else {
            crate::i18n::t(ui.lang(), "Đã hiển thị lại tin nhắn", "Message unhidden")
        },
        false,
    );
}

pub(crate) fn trash_msg_now(mut ui: Ui, idx: usize) {
    let Some(m) = msg_at(&ui, idx) else { return };
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    if let Err(e) = api::set_message_trashed(&tid, &m.id, &m.cli_id, m.ts, true) {
        toast(ui, e, true);
        return;
    }
    let mut list = ui.messages.read().clone();
    if idx < list.len() {
        list.remove(idx);
    }
    let tail_start = list.len().saturating_sub(api::THREAD_MSG_CACHE_MAX_LEN);
    api::update_thread_msg_cache(&tid, &list[tail_start..]);
    ui.messages.set(list);
    ui.hidden_msgs_cache.set(api::hidden_or_trashed_messages(100));
    toast(
        ui,
        crate::i18n::t(
            ui.lang(),
            "Đã chuyển tin nhắn vào Thùng rác",
            "Moved message to Trash",
        ),
        false,
    );
}

pub(crate) fn refresh_hidden_msgs_now(mut ui: Ui) {
    ui.hidden_msgs_cache.set(api::hidden_or_trashed_messages(100));
}

pub(crate) fn restore_hidden_msg_now(mut ui: Ui, item: api::HiddenMsgItem) {
    let res = if item.trashed {
        api::set_message_trashed(&item.thread_id, &item.msg_id, &item.cli_id, item.ts, false)
    } else {
        api::set_message_hidden(&item.thread_id, &item.msg_id, &item.cli_id, item.ts, false)
    };
    if let Err(e) = res {
        toast(ui, e, true);
        return;
    }
    ui.hidden_msgs_cache.set(api::hidden_or_trashed_messages(100));
    toast(
        ui,
        crate::i18n::t(ui.lang(), "Đã khôi phục tin nhắn", "Message restored"),
        false,
    );
    if ui.active.read().as_deref() == Some(item.thread_id.as_str()) {
        if let Ok(fresh) = api::history_local_fresh(&item.thread_id) {
            ui.messages.set(fresh);
        }
    }
}

/// Tìm kiếm tin nhắn trong hội thoại hiện tại (kết hợp SQLite + tin đã nạp trong RAM).
pub(crate) fn run_chat_search(mut ui: Ui, q: String) {
    ui.chat_search_q.set(q.clone());
    let trimmed = q.trim().to_string();
    if trimmed.is_empty() {
        ui.chat_search_hits.set(Vec::new());
        ui.chat_search_idx.set(0);
        return;
    }
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    let q_lower = trimmed.to_lowercase();
    let local_msgs = ui.messages.read().clone();
    spawn_forever(async move {
        let mut hits = api::search_messages(Some(&tid), &trimmed, 60).await;
        // Bổ sung tin mới trong RAM (trường hợp vừa nhận/gửi chưa sync kịp).
        for m in local_msgs.iter().rev() {
            if !m.text.to_lowercase().contains(&q_lower) {
                continue;
            }
            let dup = hits.iter().any(|h| {
                (!m.id.is_empty() && h.msg_id == m.id)
                    || (!m.cli_id.is_empty() && h.cli_id == m.cli_id)
                    || (h.ts == m.ts && h.text == m.text)
            });
            if !dup {
                hits.push(api::SearchHit {
                    thread_id: tid.clone(),
                    msg_id: m.id.clone(),
                    cli_id: m.cli_id.clone(),
                    sender: m.sender.clone(),
                    text: m.text.clone(),
                    ts: m.ts,
                    mine: m.mine,
                });
            }
        }
        hits.sort_by(|a, b| b.ts.cmp(&a.ts));
        if ui.chat_search_q.read().trim() != trimmed
            || ui.active.read().as_deref() != Some(tid.as_str())
        {
            return;
        }
        let first = hits.first().cloned();
        ui.chat_search_hits.set(hits);
        ui.chat_search_idx.set(0);
        if let Some(h) = first {
            jump_to(ui, h.msg_id, h.cli_id, h.ts);
        }
    });
}

/// Điều hướng kết quả tìm kiếm tin nhắn trong hội thoại (+1 cũ hơn, -1 mới hơn).
pub(crate) fn chat_search_step(mut ui: Ui, delta: isize) {
    let hits = ui.chat_search_hits.read().clone();
    if hits.is_empty() {
        return;
    }
    let cur = *ui.chat_search_idx.read() as isize;
    let len = hits.len() as isize;
    let next = ((cur + delta).rem_euclid(len)) as usize;
    ui.chat_search_idx.set(next);
    if let Some(h) = hits.get(next) {
        jump_to(ui, h.msg_id.clone(), h.cli_id.clone(), h.ts);
    }
}

fn scroll_and_flash(mut ui: Ui, list: &[api::Message], i: usize, ts: i64) {
    ui.at_bottom.set(false);
    let is_group = ui
        .threads
        .read()
        .iter()
        .find(|t| ui.active.read().as_deref() == Some(t.id.as_str()))
        .map(|t| t.group)
        .unwrap_or(false);
    let rows = crate::ui::rows::build_rows(list, is_group);
    let anchor = rows
        .iter()
        .find_map(|r| match r {
            crate::ui::rows::Row::Msg { idx, run, .. } if run.contains(&i) => Some(*idx),
            _ => None,
        })
        .unwrap_or(i);
    let flash = list.get(i).map(|m| m.ts).unwrap_or(ts);
    let target_ts = if flash > 0 { flash } else { ts };
    // Dùng double requestAnimationFrame + retry nhẹ 120ms để bảo đảm khi vừa chuyển tab
    // (Thông báo / Thùng rác / Tin nhắn ẩn → Chat) DOM `[data-ts]` đã mount xong mới cuộn!
    let js = format!(
        "(()=>{{const go=()=>{{const el=document.querySelector('[data-ts=\"{target_ts}\"]')||document.getElementById('msg-{anchor}');if(el)el.scrollIntoView({{block:'center',behavior:'smooth'}});}};requestAnimationFrame(()=>requestAnimationFrame(go));setTimeout(go,120);}})()"
    );
    let _ = document::eval(&js);
    if flash > 0 {
        if *ui.flash_ts.read() == flash {
            ui.flash_ts.set(0);
        }
        ui.flash_ts.set(flash);
        spawn_forever(async move {
            tokio::time::sleep(Duration::from_millis(2700)).await;
            if *ui.flash_ts.read() == flash {
                ui.flash_ts.set(0);
            }
        });
    }
}

fn find_msg_pos(list: &[api::Message], msg_id: &str, cli_id: &str, ts: i64) -> Option<usize> {
    list.iter().position(|m| {
        (!msg_id.is_empty() && (m.id == msg_id || m.cli_id == msg_id))
            || (!cli_id.is_empty() && (m.id == cli_id || m.cli_id == cli_id))
            || (ts > 0 && (m.ts - ts).abs() < 4000)
    })
}

pub(crate) fn jump_to(ui: Ui, msg_id: String, cli_id: String, ts: i64) {
    jump_to_with_preview(ui, msg_id, cli_id, ts, None);
}

/// Nhảy tới tin nhắn gốc (tự nạp tối đa 10 trang lịch sử cũ hơn nếu cần) + bật glow highlight;
/// nếu tin nằm quá xa / không còn trong kho cục bộ và có `fallback` → mở Modal xem nội dung tin
/// chuẩn Zalo thay vì chỉ báo lỗi.
pub(crate) fn jump_to_with_preview(
    mut ui: Ui,
    msg_id: String,
    cli_id: String,
    ts: i64,
    fallback: Option<MsgPreviewModalState>,
) {
    let list = ui.messages.read().clone();
    if let Some(i) = find_msg_pos(&list, &msg_id, &cli_id, ts) {
        scroll_and_flash(ui, &list, i, ts);
        return;
    }
    let Some(tid) = ui.active.read().clone() else {
        if let Some(fb) = fallback {
            ui.msg_preview_modal.set(Some(fb));
        }
        return;
    };
    if ts <= 0 && msg_id.is_empty() && cli_id.is_empty() {
        if let Some(fb) = fallback {
            ui.msg_preview_modal.set(Some(fb));
        } else {
            toast(
                ui,
                crate::i18n::t(
                    ui.lang(),
                    "Tin nhắn không có trong trang hiện tại",
                    "Message is not on the current page",
                ),
                true,
            );
        }
        return;
    }
    // Tự động nạp thêm các trang lịch sử cũ hơn (tối đa 10 trang) để nhảy tới tin
    // nằm sâu trong lịch sử (tìm kiếm SQLite, tin ghim cũ, quote, thông báo).
    spawn_forever(async move {
        let mut merged = ui.messages.read().clone();
        for _ in 0..10 {
            let Some(oldest) = merged.first().map(|m| m.ts) else {
                break;
            };
            if ts > 0 && oldest <= ts {
                break;
            }
            let Ok(older) = api::history_before(&tid, oldest).await else {
                break;
            };
            if older.is_empty() {
                ui.has_older.set(false);
                break;
            }
            let mut added = 0usize;
            for m in older {
                let dup = merged.iter().any(|x| {
                    (!m.id.is_empty() && x.id == m.id)
                        || (!m.cli_id.is_empty() && x.cli_id == m.cli_id)
                        || (x.ts == m.ts && x.text == m.text && x.sender == m.sender)
                });
                if !dup {
                    merged.push(m);
                    added += 1;
                }
            }
            if added == 0 {
                break;
            }
            merged.sort_by_key(|m| m.ts);
            if find_msg_pos(&merged, &msg_id, &cli_id, ts).is_some() {
                break;
            }
        }
        if ui.active.read().as_deref() != Some(tid.as_str()) {
            return;
        }
        if let Some(i) = find_msg_pos(&merged, &msg_id, &cli_id, ts) {
            ui.messages.set(merged.clone());
            tokio::time::sleep(Duration::from_millis(60)).await;
            scroll_and_flash(ui, &merged, i, ts);
        } else if let Some(fb) = fallback {
            ui.msg_preview_modal.set(Some(fb));
        } else {
            toast(
                ui,
                crate::i18n::t(
                    ui.lang(),
                    "Tin nhắn nằm quá xa hoặc đã bị xoá",
                    "Message is too far back or has been deleted",
                ),
                true,
            );
        }
    });
}

// ---------------------------------------------------------------------------
// Panel thông tin
// ---------------------------------------------------------------------------

/// Nạp profile của mình (`me-v2`): tên + avatar rail đúng người — không dùng
/// ảnh QR login cũ hay uid làm chữ cái. Lỗi → giữ rỗng, UI fallback chữ cái.
pub(crate) fn load_me(mut ui: Ui) {
    spawn_forever(async move {
        let me = api::own_profile().await;
        ui.me.set(me);
    });
}

// ---------------------------------------------------------------------------
// Danh bạ, Bạn bè, Lời mời kết bạn, Quản trị nhóm & Hồ sơ cá nhân
// ---------------------------------------------------------------------------

pub(crate) fn load_contacts_now(ui: Ui) {
    load_contacts_inner(ui, false);
}

pub(crate) fn load_contacts_force(ui: Ui) {
    load_contacts_inner(ui, true);
}

fn load_contacts_inner(mut ui: Ui, force: bool) {
    // Dùng `.peek()` để an toàn tuyệt đối khi gọi từ `use_effect` (tránh vòng lặp reactive).
    if *ui.friends_loading.peek() {
        return;
    }
    ui.friends_loading.set(true);
    spawn_forever(async move {
        match api::friends_list_refresh(force).await {
            Ok(list) => {
                crate::ui::active_call_window::set_invite_friends_linux(
                    list.iter()
                        .map(|f| (f.uid.clone(), f.name.clone(), f.avatar.clone()))
                        .collect(),
                );
                // Đồng bộ tên/avatar mới nhất từ Danh bạ sang danh sách hội thoại đang mở.
                if !list.is_empty() {
                    let mut threads = ui.threads.peek().clone();
                    let mut changed = false;
                    for t in &mut threads {
                        if !t.group && !t.oa && !t.cloud {
                            if let Some(f) = list.iter().find(|x| x.uid == t.id) {
                                if !f.avatar.is_empty() && t.avatar != f.avatar {
                                    t.avatar = f.avatar.clone();
                                    changed = true;
                                }
                                if f.online && t.presence != "online" {
                                    t.presence = "online".to_string();
                                    changed = true;
                                }
                            }
                        }
                    }
                    if changed {
                        ui.threads.set(threads);
                    }
                }
                ui.friends.set(list);
            }
            Err(e) => toast(ui, e, true),
        }
        ui.friends_loading.set(false);
    });
    load_friend_requests_now(ui);
}

pub(crate) fn load_friend_requests_now(mut ui: Ui) {
    if *ui.reqs_loading.peek() {
        return;
    }
    ui.reqs_loading.set(true);
    spawn_forever(async move {
        let (inc, sent) = tokio::join!(api::friend_requests_incoming(), api::friend_requests_sent());
        if let Ok(list) = inc {
            ui.incoming_reqs.set(list);
        }
        if let Ok(list) = sent {
            ui.sent_reqs.set(list);
        }
        ui.reqs_loading.set(false);
        load_notifications_now(ui);
    });
}

/// Nạp Trung tâm Thông báo hợp nhất từ lời mời kết bạn, nhắc hẹn, cuộc gọi nhỡ & hoạt động thật.
/// Luôn dùng `.peek()` để an toàn tuyệt đối khi gọi từ `use_effect` / sau bất kỳ mutation nào.
pub(crate) fn load_notifications_now(mut ui: Ui) {
    if *ui.notifs_loading.peek() {
        return;
    }
    ui.notifs_loading.set(true);
    let my_name = ui.me.peek().name.clone();
    let threads = ui.threads.peek().clone();
    let incoming_reqs = ui.incoming_reqs.peek().clone();
    spawn_forever(async move {
        let items = api::load_notifications(&my_name, &threads, &incoming_reqs).await;
        ui.notifications.set(items);
        ui.notifs_loading.set(false);
    });
}

/// Mở khung chat với 1 thread/uid (từ Danh bạ, Hồ sơ bạn bè, hoặc sau khi tạo nhóm).
pub(crate) fn open_direct_chat(mut ui: Ui, tid: String) {
    if tid.is_empty() {
        return;
    }
    ui.rail_tab.set(0);
    ui.person_card.set(None);
    select_thread(ui, tid);
}

pub(crate) fn refresh_friends_silent(mut ui: Ui) {
    spawn_forever(async move {
        if let Ok(list) = api::friends_list().await {
            ui.friends.set(list);
        }
        let (inc, sent) = tokio::join!(api::friend_requests_incoming(), api::friend_requests_sent());
        if let Ok(list) = inc {
            ui.incoming_reqs.set(list);
        }
        if let Ok(list) = sent {
            ui.sent_reqs.set(list);
        }
    });
}

pub(crate) fn accept_friend_now(mut ui: Ui, uid: String, name: String) {
    spawn_forever(async move {
        match api::accept_friend(&uid).await {
            Ok(()) => {
                let mut cur = ui.incoming_reqs.read().clone();
                let accepted_avatar = cur
                    .iter()
                    .find(|r| r.uid == uid)
                    .map(|r| r.avatar.clone())
                    .unwrap_or_default();
                cur.retain(|r| r.uid != uid);
                ui.incoming_reqs.set(cur);

                // Cập nhật lạc quan ngay vào danh sách bạn bè (0ms) trước khi đồng bộ lại từ server.
                let mut flist = ui.friends.read().clone();
                if !flist.iter().any(|f| f.uid == uid) {
                    flist.push(api::FriendItem {
                        uid: uid.clone(),
                        name: name.clone(),
                        avatar: accepted_avatar,
                        ..Default::default()
                    });
                    flist.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
                    ui.friends.set(flist);
                }

                toast(
                    ui,
                    if ui.lang().is_en() {
                        format!("Accepted friend request from {name}")
                    } else {
                        format!("Đã đồng ý kết bạn với {name}")
                    },
                    false,
                );
                load_contacts_now(ui);
                load_threads(ui).await;
                // Đồng bộ lại sau 700ms phòng trường hợp Zalo backend propagate chậm sau lệnh accept.
                tokio::time::sleep(Duration::from_millis(700)).await;
                refresh_friends_silent(ui);
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

pub(crate) fn reject_friend_now(mut ui: Ui, uid: String) {
    spawn_forever(async move {
        match api::reject_friend(&uid).await {
            Ok(()) => {
                let mut cur = ui.incoming_reqs.read().clone();
                cur.retain(|r| r.uid != uid);
                ui.incoming_reqs.set(cur);
                load_notifications_now(ui);
                toast(
                    ui,
                    crate::i18n::t(
                        ui.lang(),
                        "Đã từ chối lời mời kết bạn",
                        "Declined friend request",
                    ),
                    false,
                );
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

pub(crate) fn undo_friend_req_now(mut ui: Ui, uid: String) {
    spawn_forever(async move {
        match api::undo_friend_request(&uid).await {
            Ok(()) => {
                let mut cur = ui.sent_reqs.read().clone();
                cur.retain(|r| r.uid != uid);
                ui.sent_reqs.set(cur);
                toast(
                    ui,
                    crate::i18n::t(
                        ui.lang(),
                        "Đã thu hồi lời mời kết bạn",
                        "Withdrew friend request",
                    ),
                    false,
                );
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

pub(crate) fn send_friend_req_now(ui: Ui, uid: String, name: String, msg: String) {
    spawn_forever(async move {
        match api::send_friend_request(&uid, &msg).await {
            Ok(()) => {
                toast(
                    ui,
                    if ui.lang().is_en() {
                        format!("Sent friend request to {name}")
                    } else {
                        format!("Đã gửi lời mời kết bạn tới {name}")
                    },
                    false,
                );
                load_friend_requests_now(ui);
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

pub(crate) fn remove_friend_now(mut ui: Ui, uid: String, name: String) {
    spawn_forever(async move {
        match api::remove_friend(&uid).await {
            Ok(()) => {
                let mut cur = ui.friends.read().clone();
                cur.retain(|f| f.uid != uid);
                ui.friends.set(cur);
                toast(
                    ui,
                    if ui.lang().is_en() {
                        format!("Unfriended {name}")
                    } else {
                        format!("Đã huỷ kết bạn với {name}")
                    },
                    false,
                );
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

pub(crate) fn block_friend_now(ui: Ui, uid: String, block: bool) {
    spawn_forever(async move {
        match api::set_block_friend(&uid, block).await {
            Ok(()) => toast(
                ui,
                if block {
                    crate::i18n::t(ui.lang(), "Đã chặn người dùng", "User blocked")
                } else {
                    crate::i18n::t(ui.lang(), "Đã bỏ chặn người dùng", "User unblocked")
                },
                false,
            ),
            Err(e) => toast(ui, e, true),
        }
    });
}

pub(crate) fn block_feed_now(ui: Ui, uid: String, block: bool) {
    spawn_forever(async move {
        match api::set_block_feed(&uid, block).await {
            Ok(()) => toast(
                ui,
                if block {
                    crate::i18n::t(ui.lang(), "Đã chặn xem Nhật ký", "Blocked from viewing Moments")
                } else {
                    crate::i18n::t(ui.lang(), "Đã bỏ chặn xem Nhật ký", "Unblocked Moments")
                },
                false,
            ),
            Err(e) => toast(ui, e, true),
        }
    });
}

pub(crate) fn group_kick_member_now(ui: Ui, gid: String, member_uid: String, member_name: String) {
    spawn_forever(async move {
        match api::group_remove_members(&gid, &[member_uid]).await {
            Ok(()) => {
                toast(
                    ui,
                    if ui.lang().is_en() {
                        format!("Removed {member_name} from group")
                    } else {
                        format!("Đã mời {member_name} ra khỏi nhóm")
                    },
                    false,
                );
                load_info_now(ui);
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

pub(crate) fn group_leave_now(mut ui: Ui, gid: String, name: String) {
    spawn_forever(async move {
        match api::group_leave(&gid, false).await {
            Ok(()) => {
                if ui.active.read().as_deref() == Some(gid.as_str()) {
                    ui.active.set(None);
                    ui.show_info.set(false);
                }
                toast(
                    ui,
                    if ui.lang().is_en() {
                        format!("Left group {name}")
                    } else {
                        format!("Đã rời nhóm {name}")
                    },
                    false,
                );
                load_threads(ui).await;
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

pub(crate) fn group_disperse_now(mut ui: Ui, gid: String, name: String) {
    spawn_forever(async move {
        match api::group_disperse(&gid).await {
            Ok(()) => {
                ui.group_popup_open.set(false);
                ui.group_popup_settings.set(false);
                if ui.active.read().as_deref() == Some(gid.as_str()) {
                    ui.active.set(None);
                    ui.show_info.set(false);
                }
                toast(
                    ui,
                    if ui.lang().is_en() {
                        format!("Disbanded group {name}")
                    } else {
                        format!("Đã giải tán nhóm {name}")
                    },
                    false,
                );
                load_threads(ui).await;
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

/// Cập nhật 1 tuỳ chọn quyền/cài đặt trong Quản lý nhóm (lạc quan trên UI, rollback nếu lỗi).
pub(crate) fn update_group_settings_now(mut ui: Ui, gid: String, next: api::GroupSettings) {
    let prev = ui.group_info.read().settings.clone();
    ui.group_info.write().settings = next.clone();
    spawn_forever(async move {
        match api::update_group_settings(&gid, &next).await {
            Ok(()) => {
                toast(
                    ui,
                    crate::i18n::t(ui.lang(), "Đã cập nhật cài đặt nhóm", "Group settings updated"),
                    false,
                );
            }
            Err(e) => {
                if ui.group_info.read().id == gid {
                    ui.group_info.write().settings = prev;
                }
                toast(ui, e, true);
            }
        }
    });
}

/// Bật/tắt link tham gia nhóm trong Quản lý nhóm.
pub(crate) fn toggle_group_link_now(mut ui: Ui, gid: String, enabled: bool) {
    let prev = ui.group_info.read().settings.enable_link;
    ui.group_info.write().settings.enable_link = enabled;
    spawn_forever(async move {
        match api::set_group_link_enabled(&gid, enabled).await {
            Ok(()) => {
                toast(
                    ui,
                    if enabled {
                        crate::i18n::t(ui.lang(), "Đã bật link tham gia nhóm", "Group invite link enabled")
                    } else {
                        crate::i18n::t(ui.lang(), "Đã tắt link tham gia nhóm", "Group invite link disabled")
                    },
                    false,
                );
            }
            Err(e) => {
                if ui.group_info.read().id == gid {
                    ui.group_info.write().settings.enable_link = prev;
                }
                toast(ui, e, true);
            }
        }
    });
}

/// Mở hộp thoại chọn ảnh và đổi ảnh đại diện nhóm (`/api/group/upavatar`).
pub(crate) fn pick_and_upload_group_avatar(mut ui: Ui, gid: String) {
    let lang = ui.lang();
    spawn_forever(async move {
        let picked = rfd::AsyncFileDialog::new()
            .set_title(crate::i18n::t(lang, "Chọn ảnh đại diện nhóm", "Choose group avatar"))
            .add_filter(
                crate::i18n::t(lang, "Hình ảnh", "Images"),
                &["png", "jpg", "jpeg", "webp"],
            )
            .pick_file()
            .await;
        let Some(handle) = picked else {
            return;
        };
        let path = handle.path().to_string_lossy().to_string();
        toast(
            ui,
            crate::i18n::t(lang, "Đang cập nhật ảnh nhóm…", "Updating group avatar…"),
            false,
        );
        match api::upload_group_avatar(&gid, &path).await {
            Ok(new_url) => {
                if !new_url.is_empty() {
                    if ui.group_info.read().id == gid {
                        ui.group_info.write().avatar = new_url.clone();
                    }
                    if let Some(t) = ui.threads.write().iter_mut().find(|x| x.id == gid) {
                        t.avatar = new_url;
                    }
                }
                toast(
                    ui,
                    crate::i18n::t(lang, "Đã đổi ảnh đại diện nhóm", "Group avatar updated"),
                    false,
                );
                load_info_now(ui);
                load_threads(ui).await;
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

/// Mở popup Thông tin nhóm thẳng vào màn con "Quản lý nhóm".
pub(crate) fn open_group_settings_popup(mut ui: Ui, gid: String) {
    select_thread(ui, gid);
    load_info_now(ui);
    ui.group_popup_settings.set(true);
    ui.group_popup_members.set(false);
    ui.group_popup_open.set(true);
}

/// Bấm avatar một hội thoại (sidebar/chat header):
/// - Hội thoại 1-1 cá nhân → mở **Popup Trang cá nhân** (`PersonCard`: xem hồ sơ, đổi tên gợi nhớ, gọi/nhắn).
/// - Nhóm / OA / Cloud → mở panel thông tin hội thoại.
pub(crate) fn open_thread_profile(mut ui: Ui, tid: String) {
    let found = ui.threads.read().iter().find(|t| t.id == tid).cloned();
    if let Some(t) = found {
        if t.group {
            // Nhóm: popup card nhẹ (như card cá nhân) thay vì mở cả panel
            // bên phải — giảm thay đổi layout sidebar/chat.
            select_thread(ui, tid);
            load_info_now(ui);
            ui.group_popup_settings.set(false);
            ui.group_popup_members.set(false);
            ui.group_popup_open.set(true);
            return;
        }
        if !t.oa && !t.cloud {
            open_person_card(
                ui,
                api::GroupMember {
                    uid: t.id.clone(),
                    global: t.id.clone(),
                    name: t.name.clone(),
                    avatar: t.avatar.clone(),
                    ..Default::default()
                },
            );
            return;
        }
    }
    select_thread(ui, tid);
    ui.info_tab.set(0);
    ui.show_info.set(true);
    load_info_now(ui);
}

/// Bấm avatar một người (thành viên nhóm / chính mình) → card profile.
pub(crate) fn open_person_card(mut ui: Ui, member: api::GroupMember) {
    ui.person_card.set(Some(member));
}

pub(crate) fn toggle_info(mut ui: Ui) {
    let next = !*ui.show_info.read();
    ui.show_info.set(next);
    if next {
        load_info_now(ui);
    }
}

pub(crate) fn conv_now(ui: Ui, kind: &'static str, on: bool) {
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    conv_for_thread(ui, tid, kind, on);
}

/// Ẩn hội thoại kèm tuỳ chọn mật mã 4 chữ số (chuẩn Zalo gốc):
/// có mật mã → đặt PIN CẤP TÀI KHOẢN trên server (`hiddenconvers/update-pin`)
/// rồi ẩn server-side; hội thoại ẩn vẫn tìm được ở search và phải nhập mã để mở.
pub(crate) fn hide_conv_now(ui: Ui, tid: String, pin: Option<String>) {
    match pin.as_deref() {
        Some(p) if !p.trim().is_empty() => {
            let p = p.trim().to_string();
            spawn_forever(async move {
                // 1) Đặt PIN ẩn trò chuyện trên server (mọi thiết bị dùng chung mã này).
                if let Err(e) = api::set_hidden_chat_pin(&p).await {
                    toast(ui, e, true);
                    return;
                }
                // 2) Ghi cờ cục bộ (hiện ở search + prompt nhập mã khi mở).
                if let Err(e) = api::set_thread_pin(&tid, Some(&p)) {
                    toast(ui, e, true);
                    return;
                }
                // 3) Ẩn server-side.
                conv_for_thread(ui, tid, "hide", true);
            });
        }
        _ => {
            // Không đặt mã: chỉ ẩn server-side; cờ PIN cục bộ xoá sạch.
            let _ = api::set_thread_pin(&tid, None);
            conv_for_thread(ui, tid, "hide", true);
        }
    }
}

/// Bỏ ẩn hội thoại + xoá mật mã kèm theo (nếu có).
pub(crate) fn unhide_conv_now(ui: Ui, tid: String) {
    let _ = api::set_thread_pin(&tid, None);
    conv_for_thread(ui, tid, "hide", false);
}

/// Conv action trên một thread tuỳ ý (không nhất thiết là thread active),
/// ví dụ khôi phục từ view Thùng rác.
pub(crate) fn conv_for_thread(mut ui: Ui, tid: String, kind: &'static str, on: bool) {
    // Cập nhật lạc quan ngay trên danh sách sidebar để phản hồi tức thì.
    {
        let mut list = ui.threads.write();
        if kind == "pin" && on {
            for item in list.iter_mut() {
                if let Some(ord) = item.pin_order {
                    item.pin_order = Some(ord.saturating_add(1));
                }
            }
        }
        if let Some(t) = list.iter_mut().find(|x| x.id == tid) {
            match kind {
                "pin" => {
                    t.pinned = on;
                    t.pin_order = if on { Some(0) } else { None };
                }
                "mute" => t.muted = on,
                "hide" => t.hidden = on,
                "archive" => t.archived = on,
                "unread" => t.unread = if on { t.unread.max(1) } else { 0 },
                _ => {}
            }
        }
        sort_threads(&mut list);
    }
    // QUAN TRỌNG: intent gọi từ menu/modal phải `spawn_forever` — handler chạy
    // trong scope của menu/modal vốn ĐÓNG NGAY sau action; `spawn` thường gắn
    // task vào scope đó và task bị DROP TRƯỚC KHI CHẠY (ấu sound: pin/mute/ẩn
    // từ menu từng lặng lẽ không bao giờ tới server).
    spawn_forever(async move {
        match api::conv(&tid, kind, on).await {
            Ok(()) => {
                let lang = ui.lang();
                let msg = match (kind, on) {
                    ("pin", true) => crate::i18n::t(lang, "Đã ghim hội thoại", "Conversation pinned"),
                    ("pin", false) => crate::i18n::t(lang, "Đã bỏ ghim hội thoại", "Conversation unpinned"),
                    ("mute", true) => crate::i18n::t(lang, "Đã tắt thông báo", "Notifications muted"),
                    ("mute", false) => crate::i18n::t(lang, "Đã bật thông báo", "Notifications enabled"),
                    ("hide", true) => crate::i18n::t(lang, "Đã ẩn hội thoại", "Conversation hidden"),
                    ("hide", false) => crate::i18n::t(lang, "Đã khôi phục hội thoại", "Conversation unhidden"),
                    ("archive", true) => crate::i18n::t(lang, "Đã chuyển sang mục Khác", "Moved to Other"),
                    ("archive", false) => crate::i18n::t(lang, "Đã chuyển về mục Ưu tiên", "Moved to Focused"),
                    ("unread", true) => crate::i18n::t(lang, "Đã đánh dấu chưa đọc", "Marked as unread"),
                    ("unread", false) => crate::i18n::t(lang, "Đã đánh dấu đã đọc", "Marked as read"),
                    _ => crate::i18n::t(lang, "Đã cập nhật", "Updated"),
                };
                toast(ui, msg, false);
                load_threads(ui).await;
                load_info_now(ui);
            }
            Err(e) => {
                toast(ui, e, true);
                load_threads(ui).await;
            }
        }
    });
}

pub(crate) fn mute_thread_duration(
    mut ui: Ui,
    tid: String,
    mute: bool,
    duration_sec: i64,
    label: &'static str,
) {
    {
        let mut list = ui.threads.write();
        if let Some(t) = list.iter_mut().find(|x| x.id == tid) {
            t.muted = mute;
        }
    }
    spawn_forever(async move {
        match api::set_mute_duration(&tid, mute, duration_sec).await {
            Ok(()) => {
                toast(ui, label, false);
                load_threads(ui).await;
            }
            Err(e) => {
                toast(ui, e, true);
                load_threads(ui).await;
            }
        }
    });
}

pub(crate) fn toggle_thread_label_now(mut ui: Ui, tid: String, is_group: bool, label_id: i64) {
    spawn_forever(async move {
        match api::toggle_thread_label(&tid, is_group, label_id).await {
            Ok(state) => {
                ui.conv_labels.set(state.labels.clone());
                {
                    let mut list = ui.threads.write();
                    if let Some(t) = list.iter_mut().find(|x| x.id == tid) {
                        if let Some(pos) = t.label_ids.iter().position(|&x| x == label_id) {
                            t.label_ids.remove(pos);
                        } else {
                            t.label_ids.push(label_id);
                        }
                    }
                }
                toast(
                    ui,
                    crate::i18n::t(
                        ui.lang(),
                        "Đã cập nhật phân loại hội thoại",
                        "Updated conversation label",
                    ),
                    false,
                );
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

pub(crate) fn delete_thread_now(mut ui: Ui, tid: String) {
    spawn_forever(async move {
        match api::delete_conversation(&tid).await {
            Ok(()) => {
                if ui.active.read().as_deref() == Some(tid.as_str()) {
                    ui.active.set(None);
                    ui.messages.set(Vec::new());
                }
                toast(
                    ui,
                    crate::i18n::t(
                        ui.lang(),
                        "Đã xoá lịch sử hội thoại",
                        "Deleted conversation history",
                    ),
                    false,
                );
                load_threads(ui).await;
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

pub(crate) fn add_user_to_group_now(ui: Ui, uid: String, group_id: String, group_name: String) {
    spawn_forever(async move {
        match api::group_invite_members(&group_id, &[uid]).await {
            Ok(()) => toast(
                ui,
                if ui.lang().is_en() {
                    format!("Added to group {group_name}")
                } else {
                    format!("Đã thêm vào nhóm {group_name}")
                },
                false,
            ),
            Err(e) => toast(ui, e, true),
        }
    });
}

pub(crate) fn alias_now(ui: Ui) {
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    let alias = ui.alias.read().trim().to_string();
    spawn_forever(async move {
        match api::set_alias(&tid, &alias).await {
            Ok(()) => {
                toast(
                    ui,
                    crate::i18n::t(ui.lang(), "Đã lưu biệt danh", "Alias saved"),
                    false,
                );
                load_threads(ui).await;
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

pub(crate) fn rename_group_now(mut ui: Ui) {
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    let name = ui.group_name_draft.read().trim().to_string();
    if name.is_empty() {
        toast(
            ui,
            crate::i18n::t(
                ui.lang(),
                "Tên nhóm không được trống",
                "Group name cannot be empty",
            ),
            true,
        );
        return;
    }
    spawn_forever(async move {
        match api::rename_group(&tid, &name).await {
            Ok(_) => {
                toast(
                    ui,
                    crate::i18n::t(ui.lang(), "Đã đổi tên nhóm", "Group renamed"),
                    false,
                );
                let mut info = ui.group_info.read().clone();
                info.name = name.clone();
                ui.group_info.set(info);
                load_threads(ui).await;
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

pub(crate) fn reminder_now(mut ui: Ui) {
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    let title = ui.reminder_title.read().trim().to_string();
    if title.is_empty() {
        toast(
            ui,
            crate::i18n::t(ui.lang(), "Nhập nội dung nhắc hẹn", "Enter reminder content"),
            true,
        );
        return;
    }
    let delay_mins = (*ui.reminder_delay_mins.read()).max(1);
    let start_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
        + delay_mins * 60_000;
    spawn_forever(async move {
        match api::reminder_create_at(&tid, &title, start_ms).await {
            Ok(()) => {
                ui.reminder_title.set(String::new());
                toast(
                    ui,
                    crate::i18n::t(ui.lang(), "Đã tạo nhắc hẹn", "Reminder created"),
                    false,
                );
                let list = api::reminders(&tid).await;
                ui.reminders.set(list);
                load_notifications_now(ui);
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

pub(crate) fn unpin_msg_now(mut ui: Ui, topic_id: String) {
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    if topic_id.is_empty() {
        return;
    }
    spawn_forever(async move {
        match api::unpin(&tid, &topic_id).await {
            Ok(()) => {
                toast(
                    ui,
                    crate::i18n::t(ui.lang(), "Đã bỏ ghim tin nhắn", "Message unpinned"),
                    false,
                );
                let list = api::pinned(&tid).await;
                ui.pinned.set(list);
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

pub(crate) fn load_todos_now(mut ui: Ui) {
    if *ui.todo_loading.peek() {
        return;
    }
    ui.todo_loading.set(true);
    spawn_forever(async move {
        match api::todo_list().await {
            Ok(list) => ui.todos.set(list),
            Err(e) if e.contains("-69") => {
                // Một số tài khoản Zalo không mở board/personal legacy (-69: Stop retry).
                ui.todos.set(Vec::new());
            }
            Err(e) => toast(
                ui,
                format!("{}: {e}", crate::i18n::t(ui.lang(), "Tải giao việc", "Load tasks failed")),
                true,
            ),
        }
        ui.todo_loading.set(false);
    });
}

pub(crate) fn todo_create_now(mut ui: Ui, content: String, tid: Option<String>) {
    let content = content.trim().to_string();
    if content.is_empty() {
        toast(
            ui,
            crate::i18n::t(ui.lang(), "Nhập nội dung công việc", "Enter task content"),
            true,
        );
        return;
    }
    let me = ui.my_uid.read().clone();
    let assignees = if me.is_empty() { vec![] } else { vec![me] };
    spawn_forever(async move {
        match api::todo_create(&content, &assignees, 0, tid.as_deref()).await {
            Ok(()) => {
                ui.todo_draft.set(String::new());
                toast(
                    ui,
                    crate::i18n::t(ui.lang(), "Đã giao việc mới", "Task created"),
                    false,
                );
                load_todos_now(ui);
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

pub(crate) fn todo_toggle_now(mut ui: Ui, id: String, done: bool) {
    {
        let mut list = ui.todos.write();
        if let Some(t) = list.iter_mut().find(|x| x.id == id) {
            t.done = done;
        }
    }
    spawn_forever(async move {
        if let Err(e) = api::todo_set_done(&id, done).await {
            toast(ui, e, true);
            load_todos_now(ui);
        }
    });
}

pub(crate) fn todo_delete_now(mut ui: Ui, id: String) {
    {
        ui.todos.write().retain(|x| x.id != id);
    }
    spawn_forever(async move {
        match api::todo_delete(&id).await {
            Ok(()) => toast(
                ui,
                crate::i18n::t(ui.lang(), "Đã xoá công việc", "Task deleted"),
                false,
            ),
            Err(e) => {
                toast(ui, e, true);
                load_todos_now(ui);
            }
        }
    });
}

pub(crate) fn todo_from_msg(ui: Ui, idx: usize) {
    let Some(m) = msg_at(&ui, idx) else { return };
    let tid = ui.active.read().clone();
    let content = if m.text.trim().is_empty() {
        api::preview_text(&m)
    } else {
        m.text.chars().take(180).collect()
    };
    todo_create_now(ui, content, tid);
}

pub(crate) fn reminder_remove_now(mut ui: Ui, rid: String) {
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    spawn_forever(async move {
        match api::reminder_remove(&tid, &rid).await {
            Ok(()) => {
                toast(
                    ui,
                    crate::i18n::t(ui.lang(), "Đã xoá nhắc hẹn", "Reminder deleted"),
                    false,
                );
                let list = api::reminders(&tid).await;
                ui.reminders.set(list);
                load_notifications_now(ui);
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

// ---------------------------------------------------------------------------
// Sticker
// ---------------------------------------------------------------------------

pub(crate) fn open_picker(mut ui: Ui, tab: usize) {
    let same = *ui.sticker_open.read() && *ui.pick_tab.read() == tab;
    if same {
        ui.sticker_open.set(false);
        return;
    }
    ui.sticker_open.set(true);
    ui.pick_tab.set(tab);
    if tab == 0 {
        open_stickers(ui);
    } else if tab == 1 {
        load_emoji(ui);
    } else if tab == 2 {
        load_gifs(ui, ui.sticker_kw.read().clone());
    }
}

pub(crate) fn load_gifs(mut ui: Ui, query: String) {
    let g = *ui.gif_search_gen.read() + 1;
    ui.gif_search_gen.set(g);
    ui.gif_loading.set(true);
    ui.gif_err.set(String::new());
    spawn_forever(async move {
        let res = if query.trim().is_empty() {
            api::gif_trending().await
        } else {
            api::gif_search(&query).await
        };
        if *ui.gif_search_gen.read() != g {
            return;
        }
        match res {
            Ok(items) => ui.gif_items.set(items),
            Err(e) => {
                ui.gif_err.set(e);
                ui.gif_items.set(Vec::new());
            }
        }
        ui.gif_loading.set(false);
    });
}

pub(crate) fn send_gif_now(mut ui: Ui, gif: api::GifItem) {
    let Some(tid) = ui.active.read().clone() else {
        toast(
            ui,
            crate::i18n::t(
                ui.lang(),
                "Hãy chọn một hội thoại trước",
                "Please select a conversation first",
            ),
            true,
        );
        return;
    };
    ui.sticker_open.set(false);
    spawn_forever(async move {
        match api::send_gif(&tid, &gif).await {
            Ok(()) => reload_chat(ui, tid).await,
            Err(e) => toast(ui, e, true),
        }
    });
}

pub(crate) fn open_stickers(mut ui: Ui) {
    // Saved/recent đọc từ JSON cục bộ mỗi lần mở — rẻ và luôn mới.
    let saved = api::saved_packs();
    ui.saved_packs.set(saved.clone());
    ui.sticker_recent.set(api::recent_stickers());
    if *ui.sticker_loading.read()
        || (!ui.sticker_packs.read().is_empty() && !ui.sticker_store_packs.read().is_empty())
    {
        return;
    }
    ui.sticker_loading.set(true);
    spawn_forever(async move {
        let (owned, mut store) = tokio::join!(api::my_sticker_packs(), api::sticker_store());
        // Lấy tên/cover thật cho các bộ server-owned không nằm trong 399 bộ phổ biến.
        for &cid in &owned {
            if cid > 0 && !store.iter().any(|p| p.id == cid) {
                if let Some(detail) = api::sticker_pack_detail(cid).await {
                    store.push(detail);
                }
            }
        }
        ui.owned_packs.set(owned.clone());
        ui.sticker_store_packs.set(store.clone());
        // Đọc lại `saved_packs` mới nhất sau await (tránh ghi đè bộ người dùng vừa tải).
        let latest_saved = ui.saved_packs.read().clone();
        let packs = api::merge_packs(&latest_saved, &owned, &store);
        ui.sticker_packs.set(packs.clone());
        ui.sticker_loading.set(false);
        for p in packs.iter().take(MAIN_PACK_LIMIT) {
            let pid = p.id;
            spawn_forever(async move { load_pack_stickers(ui, pid).await; });
        }
        let cat = *ui.sticker_cat.read();
        if cat > 0 {
            load_pack_stickers(ui, cat).await;
        }
    });
}

/// Số section bộ tối đa hiển thị ở view chính (Zalo: 12).
pub(crate) const MAIN_PACK_LIMIT: usize = 12;

/// Bộ đã tải theo đúng trạng thái hiện hành (saved ∪ owned), có tên dự phòng.
pub(crate) fn downloaded_packs(ui: &Ui) -> Vec<api::StickerPack> {
    api::merge_packs(
        &ui.saved_packs.read(),
        &ui.owned_packs.read(),
        &ui.sticker_store_packs.read(),
    )
}

/// Khoá per-bộ cho `load_pack_stickers`: hai caller cùng nạp 1 bộ (open
/// prefetch + mở pack + tải sau save) phải gộp thành MỘT fetch — request thứ
/// hai chờ lock rồi đọc cache (giống pattern `image_data_uri`, Zalo ref dùng
/// `packInflight` promise map).
fn pack_inflight(cat: i64) -> std::sync::Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<i64, std::sync::Arc<tokio::sync::Mutex<()>>>>> =
        OnceLock::new();
    let map = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().expect("pack inflight map");
    guard
        .entry(cat)
        .or_insert_with(|| std::sync::Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

/// Tải sticker của 1 bộ vào cache dùng chung; bỏ qua nếu đã có/đang tải.
/// Trả danh sách sticker (nếu tải được) để caller hiện số lượng.
pub(crate) async fn load_pack_stickers(mut ui: Ui, cat: i64) -> Vec<api::StickerHit> {
    if cat <= 0 {
        return Vec::new();
    }
    if let Some(hits) = ui.sticker_pack_hits.read().get(&cat) {
        return hits.clone();
    }
    let lock = pack_inflight(cat);
    let _guard = lock.lock().await;
    // Caller đi sau: leader đã fetch xong trong lúc chờ → nhận kết quả,
    // không bắn request thứ hai cho cùng bộ.
    if let Some(hits) = ui.sticker_pack_hits.read().get(&cat) {
        return hits.clone();
    }
    let mut loading = ui.sticker_pack_loading.read().clone();
    if loading.contains(&cat) {
        return Vec::new();
    }
    loading.push(cat);
    ui.sticker_pack_loading.set(loading);

    let hits = match api::pack_stickers(cat).await {
        Ok(list) if !list.is_empty() => {
            ui.sticker_pack_hits.write().insert(cat, list.clone());
            list
        }
        _ => Vec::new(),
    };
    let mut loading = ui.sticker_pack_loading.read().clone();
    loading.retain(|c| *c != cat);
    ui.sticker_pack_loading.set(loading);
    hits
}

pub(crate) fn load_pack(mut ui: Ui, cat: i64) {
    ui.sticker_cat.set(cat);
    // spawn_forever: kết quả phải vào cache kể cả khi pack view đóng sớm,
    // nếu không cache rỗng khiến lần mở sau fetch lại từ đầu.
    spawn_forever(async move {
        load_pack_stickers(ui, cat).await;
    });
}

pub(crate) fn toggle_saved_pack(mut ui: Ui, cat: i64) {
    if cat <= 0 {
        toast(
            ui,
            crate::i18n::t(
                ui.lang(),
                "Chọn một bộ sticker trước",
                "Please choose a sticker pack first",
            ),
            true,
        );
        return;
    }
    // Không đổi `sticker_cat` (bộ đang xem) — lưu từ store phải giữ view.
    // Meta bộ: ưu tiên danh sách đã tải, rồi kho (để lưu kèm tên/icon/total).
    let store_packs = ui.sticker_store_packs.read().clone();
    let pack = downloaded_packs(&ui)
        .into_iter()
        .find(|p| p.id == cat)
        .or_else(|| store_packs.iter().find(|p| p.id == cat).cloned())
        .unwrap_or(api::StickerPack {
            id: cat,
            name: api::pack_display_name(cat, &[], &store_packs),
            ..Default::default()
        });
    let was_saved = ui.saved_packs.read().iter().any(|p| p.id == cat);
    let was_owned = ui.owned_packs.read().contains(&cat);
    if was_saved || was_owned {
        remove_sticker_pack(ui, cat);
        return;
    }
    match api::save_pack(&pack) {
        Ok(()) => {
            let saved = api::saved_packs();
            ui.saved_packs.set(saved.clone());
            let mut owned = ui.owned_packs.read().clone();
            if !owned.contains(&cat) {
                owned.push(cat);
                ui.owned_packs.set(owned.clone());
            }
            let merged = api::merge_packs(&saved, &owned, &ui.sticker_store_packs.read());
            ui.sticker_packs.set(merged);
            toast(
                ui,
                format!(
                    "{} {}",
                    crate::i18n::t(ui.lang(), "Đã lưu", "Saved"),
                    pack.name
                ),
                false,
            );
            spawn_forever(async move {
                let _ = api::sync_personalized_pack(cat, true).await;
            });
            spawn_forever(async move {
                let hits = load_pack_stickers(ui, cat).await;
                for h in hits {
                    let url = h.thumb_src(130);
                    let _ = api::image_data_uri(&url, 130).await;
                }
            });
        }
        Err(e) => toast(ui, e, true),
    }
}

/// Xoá một bộ sticker (kể cả bộ đồng bộ từ server Zalo) và gọi API `personalized/update`.
pub(crate) fn remove_sticker_pack(mut ui: Ui, cat: i64) {
    if cat <= 0 {
        return;
    }
    let pack_name = ui
        .sticker_packs
        .read()
        .iter()
        .find(|p| p.id == cat)
        .map(|p| p.name.clone())
        .unwrap_or_else(|| format!("Bộ {cat}"));
    let _ = api::unsave_pack(cat);
    let saved = api::saved_packs();
    ui.saved_packs.set(saved.clone());
    let mut owned = ui.owned_packs.read().clone();
    owned.retain(|&id| id != cat);
    ui.owned_packs.set(owned.clone());
    let mut current = ui.sticker_packs.read().clone();
    current.retain(|p| p.id != cat);
    ui.sticker_packs.set(current.clone());
    let ordered_ids: Vec<i64> = current.iter().map(|p| p.id).collect();
    toast(
        ui,
        format!(
            "{} {}",
            crate::i18n::t(ui.lang(), "Đã xoá bộ", "Removed pack"),
            pack_name
        ),
        false,
    );
    spawn_forever(async move {
        if let Err(e) = api::sync_personalized_order(ordered_ids).await {
            if let Err(e2) = api::sync_personalized_pack(cat, false).await {
                toast(ui, format!("{e} ({e2})"), true);
            }
        }
    });
}

/// Kéo-thả đổi vị trí bộ sticker `from_id` sang vị trí của `to_id`, lưu cục bộ & đồng bộ server Zalo.
pub(crate) fn reorder_sticker_packs(mut ui: Ui, from_id: i64, to_id: i64) {
    if from_id <= 0 || to_id <= 0 || from_id == to_id {
        return;
    }
    let mut current = ui.sticker_packs.read().clone();
    let Some(src_idx) = current.iter().position(|p| p.id == from_id) else {
        return;
    };
    let Some(dst_idx) = current.iter().position(|p| p.id == to_id) else {
        return;
    };
    let item = current.remove(src_idx);
    current.insert(dst_idx, item);
    ui.sticker_packs.set(current.clone());
    let ordered_ids: Vec<i64> = current.iter().map(|p| p.id).collect();
    ui.owned_packs.set(ordered_ids.clone());
    // Lưu toàn bộ thứ tự mới vào local packs để mở lại vẫn giữ đúng vị trí ngay lập tức.
    let _ = api::reorder_saved_packs(&current);
    ui.saved_packs.set(current);
    spawn_forever(async move {
        if let Err(e) = api::sync_personalized_order(ordered_ids).await {
            toast(ui, e, true);
        }
    });
}

pub(crate) fn note_sticker_recent(mut ui: Ui, id: i64, cat: i64, kind: i64) {
    if id <= 0 {
        return;
    }
    let recent = api::note_recent(id, cat, kind);
    ui.sticker_recent.set(recent);
}

// --- điều hướng view của picker (Zalo PickPanel) ---------------------------

/// Mở một bộ; mở từ store thì giữ storeView để nút back quay về đúng store.
pub(crate) fn picker_open_pack(mut ui: Ui, id: i64, from_store: bool) {
    if !from_store {
        ui.pick_store_view.set(false);
    }
    ui.pick_pack_from_store.set(from_store);
    ui.pick_pack_view.set(Some(id));
    load_pack(ui, id);
}

/// Nút back trong view 1 bộ: đóng pack, không đóng store; về view chính thì
/// xoá cả ô tìm kiếm như Zalo (backFromPack).
pub(crate) fn picker_back_from_pack(mut ui: Ui) {
    let from_store = *ui.pick_pack_from_store.read();
    ui.pick_pack_view.set(None);
    if !from_store {
        ui.sticker_kw.set(String::new());
        ui.sticker_hits.set(Vec::new());
        ui.sticker_searching.set(false);
        ui.sticker_search_err.set(String::new());
    }
}

/// Về view chính (nút back của store / nút Gần đây dưới footer).
pub(crate) fn picker_back_to_main(mut ui: Ui) {
    ui.pick_pack_view.set(None);
    ui.pick_store_view.set(false);
    ui.sticker_kw.set(String::new());
    ui.sticker_hits.set(Vec::new());
    ui.sticker_searching.set(false);
    ui.sticker_search_err.set(String::new());
}

/// Mở kho sticker từ footer bar.
pub(crate) fn picker_open_store(mut ui: Ui) {
    ui.pick_store_view.set(true);
    ui.pick_store_tab.set(0);
    ui.pick_pack_view.set(None);
    ui.sticker_kw.set(String::new());
    ui.sticker_hits.set(Vec::new());
    ui.sticker_searching.set(false);
    ui.sticker_search_err.set(String::new());
    open_stickers(ui);
}

/// Chạy tìm kiếm ngay: xoá kết quả cũ trước (Zalo xoá ngay khi gõ) và
/// bỏ kết quả của phiên cũ qua `gen` (0 = phiên ngay lập tức, ví dụ Enter).
pub(crate) fn run_sticker_search(mut ui: Ui, gen: u64) {
    let kw = ui.sticker_kw.read().trim().to_string();
    ui.sticker_searching.set(true);
    ui.sticker_search_err.set(String::new());
    if kw.is_empty() {
        ui.sticker_hits.set(Vec::new());
        ui.sticker_searching.set(false);
        return;
    }
    spawn_forever(async move {
        match api::search_stickers(&kw).await {
            Ok(hits) => {
                // Phiên cũ (đã gõ tiếp) → bỏ kết quả, không đè lưới hiện tại.
                if gen != 0 && *ui.sticker_search_gen.read() != gen {
                    return;
                }
                ui.sticker_hits.set(hits);
                ui.sticker_searching.set(false);
            }
            Err(e) => {
                if gen != 0 && *ui.sticker_search_gen.read() != gen {
                    return;
                }
                ui.sticker_hits.set(Vec::new());
                ui.sticker_search_err.set(e);
                ui.sticker_searching.set(false);
            }
        }
    });
}

pub(crate) fn open_sticker_pack_preview(mut ui: Ui, cat: i64) {
    if cat <= 0 {
        return;
    }
    ui.sticker_preview_pack.set(Some(cat));
    let known = downloaded_packs(&ui)
        .into_iter()
        .find(|p| p.id == cat)
        .or_else(|| ui.sticker_store_packs.read().iter().find(|p| p.id == cat).cloned());
    ui.sticker_preview_detail.set(known.clone());
    if ui.sticker_packs.read().is_empty() && ui.sticker_store_packs.read().is_empty() {
        open_stickers(ui);
    }
    load_pack(ui, cat);
    if known.is_none() {
        spawn_forever(async move {
            if let Some(detail) = api::sticker_pack_detail(cat).await {
                if *ui.sticker_preview_pack.read() == Some(cat) {
                    ui.sticker_preview_detail.set(Some(detail));
                }
            }
        });
    }
}

pub(crate) fn send_sticker_now(mut ui: Ui, sid: i64, cat: i64, kind: i64) {
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    // spawn_forever: bắn sticker là intent — đóng picker ngay sau click
    // không được huỷ request (nếu không sticker biến mất, không lỗi).
    spawn_forever(async move {
        match api::send_sticker(&tid, sid, cat, kind).await {
            Ok(()) => {
                ui.sticker_open.set(false);
                reload_chat(ui, tid).await;
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

// ---------------------------------------------------------------------------
// Cuộc gọi / đồng bộ / clipboard
// ---------------------------------------------------------------------------

pub(crate) fn start_group_call_from_pick(ui: Ui, _video: bool, ids: Vec<String>) {
    // Gọi nhóm chỉ hỗ trợ gọi video.
    start_group_call(ui, true, Some(ids));
}

fn start_group_call(mut ui: Ui, _video: bool, member_ids: Option<Vec<String>>) {
    let video = true;
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    let Some(thread) = ui.threads.read().iter().find(|t| t.id == tid).cloned() else {
        return;
    };
    zalo_app::call_video::clear_live_frames_prefix("grp-");
    let me_profile = ui.me.peek().clone();
    let my_uid = if !me_profile.uid.is_empty() {
        me_profile.uid
    } else {
        ui.my_uid.peek().clone()
    };
    let self_name = if !me_profile.name.trim().is_empty() {
        me_profile.name
    } else {
        crate::i18n::t(ui.lang(), "Tôi", "Me").to_string()
    };
    let mut initial_members = vec![GroupMemberUi {
        id: if my_uid.is_empty() {
            "self".to_string()
        } else {
            my_uid.clone()
        },
        name: self_name,
        avatar: me_profile.avatar,
        muted: false,
        video,
        call_state: 2,
        me: true,
    }];
    let gi = ui.group_info.peek().clone();
    if gi.id == tid {
        for m in &gi.members {
            if m.uid.trim().is_empty() || m.uid == my_uid {
                continue;
            }
            let picked = match member_ids.as_deref() {
                None => true,
                Some(ids) => {
                    ids.is_empty()
                        || ids
                            .iter()
                            .any(|i| i == &m.uid || (!m.global.is_empty() && i == &m.global))
                }
            };
            if picked {
                initial_members.push(GroupMemberUi {
                    id: m.uid.clone(),
                    name: m.name.clone(),
                    avatar: m.avatar.clone(),
                    muted: true,
                    video: false,
                    call_state: 1,
                    me: false,
                });
            }
        }
    }
    ui.chat_menu.set(false);
    ui.group_call.set(Some(GroupUi {
        call_id: String::new(),
        conv_id: tid.clone(),
        name: thread.name.clone(),
        avatar: thread.avatar.clone(),
        state: "calling".into(),
        video,
        cam_on: video,
        started_ms: crate::ui::common::now_ms(),
        count: initial_members.len() as i64,
        members: initial_members,
        ..Default::default()
    }));
    let name = thread.name.clone();
    let avatar = thread.avatar.clone();
    ui.group_call_pick_open.set(false);
    if crate::ui::active_call_window::is_open() {
        crate::ui::active_call_window::focus_window();
    }
    // QUAN TRỌNG: BẮT BUỘC dùng `spawn_forever` thay cho `spawn`!
    // `start_group_call_from_pick` chạy trong scope của `GroupCallPickModal`; ngay khi
    // `group_call_pick_open.set(false)` unmount modal, Dioxus huỷ toàn bộ `spawn(...)`
    // thuộc modal đó → trước đây `api::group_start` bị drop giữa chừng trước khi gửi `12433`/`12434`.
    spawn_forever(async move {
        if let Err(e) =
            api::group_start(&tid, &name, &avatar, video, member_ids.as_deref()).await
        {
            ui.group_call.set(None);
            toast(ui, e, true);
        }
    });
}

pub(crate) fn group_accept(mut ui: Ui) {
    system::sound::stop_ringtone_loop();
    let Some(mut g) = ui.group_call.read().clone() else {
        return;
    };
    g.state = "connecting".into();
    let id = g.call_id.clone();
    ui.group_call.set(Some(g));
    if crate::ui::active_call_window::is_open() {
        crate::ui::active_call_window::focus_window();
    }
    spawn_forever(async move {
        if let Err(e) = api::group_accept(&id).await {
            toast(ui, e, true);
        }
    });
}

pub(crate) fn group_decline(mut ui: Ui) {
    system::sound::stop_ringtone_loop();
    let Some(g) = ui.group_call.read().clone() else {
        return;
    };
    let id = g.call_id.clone();
    ui.group_call.set(None);
    spawn_forever(async move {
        let _ = api::group_decline(&id).await;
    });
}

pub(crate) fn group_hangup(mut ui: Ui) {
    system::sound::stop_ringtone_loop();
    ui.group_call.set(None);
    spawn_forever(async move {
        let _ = api::group_hangup().await;
    });
}

pub(crate) fn group_toggle_mute(mut ui: Ui) {
    let Some(mut g) = ui.group_call.read().clone() else {
        return;
    };
    g.muted = !g.muted;
    let muted = g.muted;
    ui.group_call.set(Some(g));
    spawn_forever(async move {
        let _ = api::group_mute(muted).await;
    });
}

pub(crate) fn group_toggle_camera(mut ui: Ui) {
    let Some(mut g) = ui.group_call.read().clone() else {
        return;
    };
    g.cam_on = !g.cam_on;
    if g.cam_on {
        g.video = true;
    }
    let on = g.cam_on;
    ui.group_call.set(Some(g));
    spawn_forever(async move {
        let _ = api::group_camera(on).await;
    });
}

pub(crate) fn group_toggle_speaker(mut ui: Ui) {
    let Some(mut g) = ui.group_call.read().clone() else {
        return;
    };
    g.speaker_off = !g.speaker_off;
    let off = g.speaker_off;
    ui.group_call.set(Some(g));
    spawn_forever(async move {
        let _ = api::group_speaker_off(off).await;
    });
}

pub(crate) fn group_set_audio_device(ui: Ui, input: Option<String>, output: Option<String>) {
    spawn_forever(async move {
        if let Err(e) = api::group_set_audio_device(input, output).await {
            toast(ui, e, true);
        } else {
            toast(
                ui,
                crate::i18n::t(
                    ui.lang(),
                    "Đã đổi thiết bị âm thanh nhóm",
                    "Changed group audio device",
                ),
                false,
            );
        }
    });
}

pub(crate) fn group_toggle_screen_share(ui: Ui) {
    let Some(g) = ui.group_call.read().clone() else {
        return;
    };
    let on = !g.sharing_screen;
    spawn_forever(async move {
        if let Err(e) = api::group_screen_share(on).await {
            toast(ui, e, true);
        }
    });
}

pub(crate) fn group_invite_call_members(ui: Ui, user_ids: Vec<String>) {
    if user_ids.is_empty() {
        return;
    }
    spawn_forever(async move {
        match api::group_invite_call(&user_ids).await {
            Ok(_) => toast(
                ui,
                if ui.lang().is_en() {
                    format!("Invited {} members to call", user_ids.len())
                } else {
                    format!("Đã mời {} thành viên vào cuộc gọi", user_ids.len())
                },
                false,
            ),
            Err(e) => toast(
                ui,
                format!(
                    "{}: {e}",
                    crate::i18n::t(
                        ui.lang(),
                        "Mời vào cuộc gọi thất bại",
                        "Failed to invite to call",
                    )
                ),
                true,
            ),
        }
    });
}

#[allow(dead_code)]
pub(crate) fn group_rejoin_call(
    ui: Ui,
    call_id: String,
    group_id: String,
    host_id: String,
    name: String,
    avatar: String,
    video: bool,
) {
    spawn_forever(async move {
        if let Err(e) = api::group_rejoin(&call_id, &group_id, &host_id, &name, &avatar, video).await {
            toast(ui, e, true);
        }
    });
}

pub(crate) fn start_call(mut ui: Ui, video: bool) {
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    let Some(thread) = ui.threads.read().iter().find(|t| t.id == tid).cloned() else {
        return;
    };
    if thread.group {
        // Nhóm: mở màn chọn thành viên trước (đối chiếu Zalo PC/Web: chọn
        // người theo danh sách nhóm rồi gọi). Tự nạp `group_info` nếu chưa có.
        ui.chat_menu.set(false);
        let need_info = {
            let gi = ui.group_info.peek();
            gi.members.is_empty() || gi.id != tid
        };
        if need_info {
            let tid_load = tid.clone();
            let mut ui_load = ui;
            spawn_forever(async move {
                let gi = api::group_info(&tid_load).await;
                if ui_load.active.peek().as_deref() == Some(tid_load.as_str()) {
                    ui_load.group_info.set(gi);
                }
            });
        }
        ui.group_call_pick_open.set(true);
        return;
    }
    if thread.oa {
        toast(
            ui,
            crate::i18n::t(
                ui.lang(),
                "Tài khoản Zalo không hỗ trợ gọi",
                "This Zalo account does not support calls",
            ),
            true,
        );
        return;
    }
    start_call_with_peer(ui, tid, thread.name, thread.avatar, video);
}

pub(crate) fn start_call_with_peer(
    mut ui: Ui,
    peer_uid: String,
    name: String,
    avatar: String,
    video: bool,
) {
    if peer_uid.is_empty() {
        return;
    }
    zalo_app::call_video::clear_live_frames_prefix("1v1-");
    ui.chat_menu.set(false);
    ui.person_card.set(None);
    ui.call_state.set(Some(CallUi {
        peer_uid: peer_uid.clone(),
        name,
        avatar,
        state: "calling".into(),
        video,
        cam_on: video,
        ..Default::default()
    }));
    if crate::ui::active_call_window::is_open() {
        crate::ui::active_call_window::focus_window();
    }
    spawn_forever(async move {
        match api::call_invite(&peer_uid, video).await {
            Ok(v) => {
                let id = v
                    .get("call_id")
                    .and_then(|x| x.as_u64())
                    .or_else(|| {
                        v.get("call_id")
                            .and_then(|x| x.as_str())
                            .and_then(|s| s.parse().ok())
                    })
                    .unwrap_or(0);
                let cur = ui.call_state.read().clone();
                if let Some(mut s) = cur {
                    s.call_id = id;
                    ui.call_state.set(Some(s));
                }
            }
            Err(e) => end_call_with_error(ui, e),
        }
    });
}

fn end_call_with_error(mut ui: Ui, error: String) {
    let cur = ui.call_state.read().clone();
    if let Some(mut s) = cur {
        s.state = "ended".into();
        s.error = error.clone();
        ui.call_state.set(Some(s));
    }
    toast(ui, error, true);
    spawn_forever(async move {
        tokio::time::sleep(Duration::from_millis(2400)).await;
        if ui
            .call_state
            .read()
            .as_ref()
            .map(|s| s.state == "ended")
            .unwrap_or(false)
        {
            ui.call_state.set(None);
        }
    });
}

pub(crate) fn call_accept(ui: Ui) {
    call_accept_opts(ui, false);
}

pub(crate) fn call_accept_opts(mut ui: Ui, cam_start_off: bool) {
    system::sound::stop_ringtone_loop();
    let Some(mut s) = ui.call_state.read().clone() else {
        return;
    };
    s.state = "connecting".into();
    if cam_start_off {
        s.cam_on = false;
    }
    ui.call_state.set(Some(s.clone()));
    if crate::ui::active_call_window::is_open() {
        crate::ui::active_call_window::focus_window();
    }
    spawn_forever(async move {
        if let Err(e) = api::call_accept_with_options(&s.call_id.to_string(), cam_start_off).await {
            end_call_with_error(ui, e);
        }
    });
}

pub(crate) fn call_decline(mut ui: Ui) {
    system::sound::stop_ringtone_loop();
    let Some(mut s) = ui.call_state.read().clone() else {
        return;
    };
    s.state = "incoming-ended".into();
    ui.call_state.set(Some(s.clone()));
    spawn_forever(async move {
        let _ = api::call_decline(&s.call_id.to_string()).await;
        tokio::time::sleep(Duration::from_millis(600)).await;
        ui.call_state.set(None);
    });
}

/// Từ chối cuộc gọi đến và tự động gửi câu trả lời nhanh vào khung chat người gọi.
pub(crate) fn call_decline_with_reply(mut ui: Ui, message: String) {
    system::sound::stop_ringtone_loop();
    let Some(mut s) = ui.call_state.read().clone() else {
        return;
    };
    let peer = s.peer_uid.clone();
    let cid = s.call_id.to_string();
    let trimmed = message.trim().to_string();
    s.state = "incoming-ended".into();
    ui.call_state.set(Some(s));
    spawn_forever(async move {
        let _ = api::call_decline(&cid).await;
        if !peer.is_empty() && !trimmed.is_empty() {
            match api::send_text(&peer, &trimmed).await {
                Ok((cli, mid)) => {
                    api::invalidate_thread_msg_cache(&peer);
                    let ts = crate::ui::common::now_ms();
                    sync_thread_preview(ui, &peer, &trimmed, ts);
                    if ui.active.read().as_deref() == Some(peer.as_str()) {
                        let new_id = if mid.is_empty() { cli.clone() } else { mid.clone() };
                        let mut list = ui.messages.write();
                        let dup = list.iter().any(|m| {
                            (!new_id.is_empty() && m.id == new_id)
                                || (!cli.is_empty() && m.cli_id == cli)
                        });
                        if !dup {
                            list.push(api::Message {
                                id: new_id,
                                cli_id: cli,
                                text: trimmed.clone(),
                                ts,
                                mine: true,
                                kind: "webchat".into(),
                                ..Default::default()
                            });
                        }
                        drop(list);
                        let next_scroll = *ui.scroll_seq.read() + 1;
                        ui.scroll_seq.set(next_scroll);
                    }
                    toast(
                        ui,
                        crate::i18n::t(
                            ui.lang(),
                            "Đã từ chối và gửi lời nhắn nhanh",
                            "Declined and sent quick reply",
                        ),
                        false,
                    );
                }
                Err(e) => toast(
                    ui,
                    format!(
                        "{}: {e}",
                        crate::i18n::t(
                            ui.lang(),
                            "Đã từ chối nhưng gửi tin lỗi",
                            "Declined, but failed to send reply",
                        )
                    ),
                    true,
                ),
            }
        }
        tokio::time::sleep(Duration::from_millis(600)).await;
        ui.call_state.set(None);
    });
}

pub(crate) fn call_hangup(mut ui: Ui) {
    system::sound::stop_ringtone_loop();
    let Some(mut s) = ui.call_state.read().clone() else {
        return;
    };
    s.state = "ended".into();
    s.minimized = false;
    ui.call_state.set(Some(s.clone()));
    spawn_forever(async move {
        let _ = api::call_hangup(&s.call_id.to_string()).await;
        tokio::time::sleep(Duration::from_millis(800)).await;
        ui.call_state.set(None);
    });
}

pub(crate) fn call_toggle_mute(mut ui: Ui) {
    let Some(mut s) = ui.call_state.read().clone() else {
        return;
    };
    s.muted = !s.muted;
    let muted = s.muted;
    ui.call_state.set(Some(s.clone()));
    spawn_forever(async move {
        let _ = api::call_mute(&s.call_id.to_string(), muted).await;
    });
}

pub(crate) fn call_toggle_speaker(mut ui: Ui) {
    let Some(mut s) = ui.call_state.read().clone() else {
        return;
    };
    s.speaker_off = !s.speaker_off;
    let off = s.speaker_off;
    ui.call_state.set(Some(s));
    spawn_forever(async move {
        let _ = api::call_speaker_off(off).await;
    });
}

pub(crate) fn call_toggle_camera(mut ui: Ui) {
    let Some(mut s) = ui.call_state.read().clone() else {
        return;
    };
    s.cam_on = !s.cam_on;
    let on = s.cam_on;
    if on {
        // Bật camera giữa cuộc gọi thoại → chuyển ngay UI sang chế độ video.
        s.video = true;
    }
    ui.call_state.set(Some(s));
    spawn_forever(async move {
        let _ = api::call_camera(on).await;
    });
}

pub(crate) fn call_toggle_minimize(mut ui: Ui) {
    let Some(mut s) = ui.call_state.read().clone() else {
        return;
    };
    s.minimized = !s.minimized;
    if s.minimized {
        s.maximized = false;
    }
    ui.call_state.set(Some(s));
}

pub(crate) fn call_toggle_maximize(mut ui: Ui) {
    let Some(mut s) = ui.call_state.read().clone() else {
        return;
    };
    s.maximized = !s.maximized;
    ui.call_state.set(Some(s));
}

pub(crate) fn group_toggle_minimize(mut ui: Ui) {
    let Some(mut g) = ui.group_call.read().clone() else {
        return;
    };
    g.minimized = !g.minimized;
    if g.minimized {
        g.maximized = false;
    }
    ui.group_call.set(Some(g));
}

pub(crate) fn group_toggle_maximize(mut ui: Ui) {
    let Some(mut g) = ui.group_call.read().clone() else {
        return;
    };
    g.maximized = !g.maximized;
    ui.group_call.set(Some(g));
}

pub(crate) fn call_set_audio_device(ui: Ui, input: Option<String>, output: Option<String>) {
    spawn_forever(async move {
        if let Err(e) = api::call_set_audio_device(input, output).await {
            toast(ui, e, true);
        } else {
            toast(
                ui,
                crate::i18n::t(
                    ui.lang(),
                    "Đã đổi thiết bị âm thanh",
                    "Changed audio device",
                ),
                false,
            );
        }
    });
}

fn json_id(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn sync_summary(v: &Value) -> String {
    let status = v.get("status").and_then(|x| x.as_str()).unwrap_or("");
    let running = v.get("running").and_then(|x| x.as_bool()).unwrap_or(false);
    let msgs = v.get("messages").and_then(|x| x.as_u64()).unwrap_or(0);
    if status.is_empty() {
        return if running {
            crate::i18n::tr("Đang đồng bộ…", "Syncing…").into()
        } else {
            crate::i18n::tr("Chưa đồng bộ", "Not synced").into()
        };
    }
    let mut out = status.to_string();
    if msgs > 0 && !out.contains(&msgs.to_string()) {
        out.push_str(&format!(
            " · {msgs} {}",
            crate::i18n::tr("tin", "messages")
        ));
    }
    out
}

pub(crate) fn sync_check(mut ui: Ui) {
    ui.sync_msg.set(
        crate::i18n::t(ui.lang(), "Đang kiểm tra…", "Checking…").into(),
    );
    spawn_forever(async move {
        match api::sync_status().await {
            Ok(v) => {
                ui.sync_progress.set(SyncProgress::from_value(&v));
                ui.sync_msg.set(sync_summary(&v));
            }
            Err(e) => ui.sync_msg.set(e),
        }
    });
}

pub(crate) fn sync_start_now(ui: Ui) {
    sync_start_mode(ui, false);
}

pub(crate) fn sync_start_full_now(ui: Ui) {
    sync_start_mode(ui, true);
}

fn sync_start_mode(mut ui: Ui, full: bool) {
    let lang = ui.lang();
    ui.sync_msg.set(
        crate::i18n::t(
            lang,
            "Đang gửi yêu cầu đồng bộ tới điện thoại…",
            "Sending sync request to your phone…",
        )
        .into(),
    );
    ui.sync_progress.set(SyncProgress {
        running: true,
        phase: "conversation".into(),
        status: crate::i18n::t(
            lang,
            "Đang gửi yêu cầu tới điện thoại…",
            "Sending request to your phone…",
        )
        .into(),
        percent: 8,
        ..Default::default()
    });
    spawn_forever(async move {
        let res = if full {
            api::sync_start_full().await
        } else {
            api::sync_start().await
        };
        match res {
            Ok(v) => {
                ui.sync_progress.set(SyncProgress::from_value(&v));
                ui.sync_msg.set(sync_summary(&v));
            }
            Err(e) => {
                ui.sync_msg.set(e.clone());
                ui.sync_progress.set(SyncProgress {
                    running: false,
                    done: true,
                    error: Some(e),
                    ..Default::default()
                });
            }
        }
    });
}

pub(crate) fn copy_text(ui: Ui, text: String) {
    let esc = serde_json::to_string(&text).unwrap_or_else(|_| "\"\"".into());
    let js = format!(
        "(async()=>{{try{{await navigator.clipboard.writeText({esc});}}catch(_){{const t=document.createElement('textarea');t.value={esc};document.body.appendChild(t);t.select();document.execCommand('copy');t.remove();}}}})()"
    );
    let _ = document::eval(&js);
    toast(
        ui,
        crate::i18n::t(ui.lang(), "Đã copy tin nhắn", "Copied to clipboard"),
        false,
    );
}

pub(crate) fn reply_to_msg(mut ui: Ui, idx: usize) {
    let Some(m) = msg_at(&ui, idx) else { return };
    if m.text.trim().is_empty() && m.attachment.is_none() && m.sticker.is_none() {
        return;
    }
    ui.sticker_open.set(false);
    ui.reply_to.set(Some(m));
    let _ = document::eval("document.getElementById('draft')?.focus();");
}

pub(crate) fn open_msg_detail(mut ui: Ui, idx: usize) {
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    let is_group = ui
        .threads
        .read()
        .iter()
        .find(|t| t.id == tid)
        .map(|t| t.group)
        .unwrap_or(false);
    let cached = api::get_msg_status_cached(&tid);
    let mut member_ids: Vec<String> = {
        let gi = ui.group_info.read();
        if gi.id == tid {
            gi.members
                .iter()
                .map(|m| m.uid.clone())
                .filter(|id| !id.is_empty())
                .collect()
        } else {
            Vec::new()
        }
    };
    ui.msg_detail.set(Some(MsgDetailState {
        idx,
        loading: true,
        entries: cached,
        error: None,
    }));
    spawn_forever(async move {
        if is_group && member_ids.is_empty() {
            let gi = api::group_info(&tid).await;
            member_ids = gi
                .members
                .iter()
                .map(|m| m.uid.clone())
                .filter(|id| !id.is_empty())
                .collect();
            if ui.active.read().as_deref() == Some(tid.as_str()) {
                ui.group_info.set(gi);
            }
        }
        match api::get_msg_status(&tid, &member_ids).await {
            Ok(entries) => {
                // Cập nhật luôn trạng thái tick Đã nhận / Đã xem trên danh sách tin hiện tại.
                let max_seen = entries.iter().map(|e| e.seen_msg_id).max().unwrap_or(0);
                let max_deliv = entries.iter().map(|e| e.deliver_msg_id).max().unwrap_or(0);
                if max_seen > 0 || max_deliv > 0 {
                    let mut list = ui.messages.read().clone();
                    let mut changed = false;
                    for m in list.iter_mut() {
                        if !m.mine {
                            continue;
                        }
                        if let Ok(mid) = m.id.trim().parse::<i64>() {
                            if mid > 0 {
                                let s = max_seen > 0 && mid <= max_seen;
                                let d = s || (max_deliv > 0 && mid <= max_deliv);
                                if (s && !m.seen) || (d && !m.delivered) {
                                    m.seen = m.seen || s;
                                    m.delivered = m.delivered || d;
                                    changed = true;
                                }
                            }
                        }
                    }
                    if changed {
                        ui.messages.set(list);
                    }
                }
                let cur_det = ui.msg_detail.read().clone();
                if let Some(cur) = cur_det {
                    if cur.idx == idx {
                        ui.msg_detail.set(Some(MsgDetailState {
                            idx,
                            loading: false,
                            entries,
                            error: None,
                        }));
                    }
                }
            }
            Err(e) => {
                let cur_det = ui.msg_detail.read().clone();
                if let Some(mut cur) = cur_det {
                    if cur.idx == idx {
                        cur.loading = false;
                        cur.error = Some(e);
                        ui.msg_detail.set(Some(cur));
                    }
                }
            }
        }
    });
}

pub(crate) fn copy_msg(ui: Ui, idx: usize) {
    let Some(m) = msg_at(&ui, idx) else { return };
    let text = if m.text.trim().is_empty() {
        api::preview_text(&m)
    } else {
        m.text.clone()
    };
    copy_text(ui, text);
}

pub(crate) fn remind_msg(mut ui: Ui, idx: usize) {
    let Some(m) = msg_at(&ui, idx) else { return };
    let Some(tid) = ui.active.read().clone() else {
        return;
    };
    let title = if m.text.trim().is_empty() {
        api::preview_text(&m)
    } else {
        m.text.clone()
    };
    let start = crate::ui::common::now_ms() + 10 * 60 * 1000;
    spawn_forever(async move {
        match api::reminder_create_at(&tid, &title, start).await {
            Ok(()) => {
                toast(
                    ui,
                    crate::i18n::t(
                        ui.lang(),
                        "Đã tạo nhắc hẹn sau 10 phút",
                        "Reminder set for 10 minutes from now",
                    ),
                    false,
                );
                if *ui.show_info.read() {
                    let list = api::reminders(&tid).await;
                    ui.reminders.set(list);
                }
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

pub(crate) fn sync_cancel_now(mut ui: Ui) {
    ui.sync_msg.set(
        crate::i18n::t(ui.lang(), "Đang huỷ…", "Cancelling…").into(),
    );
    spawn_forever(async move {
        match api::sync_cancel().await {
            Ok(v) => ui.sync_msg.set(format!("{v}")),
            Err(e) => ui.sync_msg.set(e),
        }
    });
}

// ---------------------------------------------------------------------------
// Tiện ích
// ---------------------------------------------------------------------------

/// Chu kỳ hiển thị toast (ms). Đặt cùng nguồn cho timer + test.
pub(crate) const TOAST_MS: u64 = 3500;

/// Seq cho toast mới: luôn tăng — timer cũ so seq để nhường toast mới.
pub(crate) fn next_toast_seq(cur: u64) -> u64 {
    cur.wrapping_add(1)
}

/// Timer của toast chỉ xoá khi seq của nó vẫn là MỚI NHẤT: toast chồng nhau
/// thì timer cũ bỏ qua, toast mới tự có timer riêng (lifecycle thuần, test được).
pub(crate) fn toast_should_clear(latest: u64, started: u64) -> bool {
    latest == started
}

pub(crate) fn toast(mut ui: Ui, msg: impl Into<String>, error: bool) {
    let msg = msg.into();
    let seq = next_toast_seq(*ui.toast_seq.read());
    ui.toast.set(msg);
    ui.toast_error.set(error);
    ui.toast_seq.set(seq);
    // spawn_forever (KHÔNG `spawn`): timer gắn component scope sẽ bị huỷ khi
    // scope unmount — bấm "Tải về" làm ô store chuyển section (Đã tải) và
    // remount, task chết giữa chừng → toast "Đã lưu…" treo vĩnh viễn. Chạy
    // ở scope gốc để toast LUÔN tự tắt sau TOAST_MS.
    spawn_forever(async move {
        tokio::time::sleep(Duration::from_millis(TOAST_MS)).await;
        if toast_should_clear(*ui.toast_seq.read(), seq) {
            ui.toast.set(String::new());
        }
    });
}

fn open_system_target(target: &str) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(target).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", target])
            .spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(target).spawn();
    }
}

/// Nhận diện URL thuộc hệ sinh thái Zalo cần đăng nhập (mở trong WebView popup
/// đính kèm sẵn session cookie thay vì ném ra trình duyệt ngoài yêu cầu đăng nhập lại).
/// Chỉ chấp nhận HTTPS và xác thực chặt authority/host để chặn mọi bypass (`?`, `#`, `@`, `\`, `http://`).
pub(crate) fn is_zalo_auth_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("https://") else {
        return false;
    };
    if zalo_app::rich::is_static_asset_url(trimmed) {
        return false;
    }
    let no_q = lower.split(['?', '#']).next().unwrap_or(&lower);
    if [
        ".png", ".jpg", ".jpeg", ".webp", ".gif", ".svg", ".ico", ".mp4", ".webm", ".mp3", ".ogg",
        ".pdf", ".zip", ".rar", ".7z", ".exe", ".dmg", ".apk",
    ]
    .iter()
    .any(|ext| no_q.ends_with(ext))
    {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') || authority.contains('\\') {
        return false;
    }
    let (host, port_opt) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if let Some(p) = port_opt {
        if p.is_empty() || !p.chars().all(|c| c.is_ascii_digit()) {
            return false;
        }
    }
    if host.is_empty() || host.starts_with('.') || host.contains("..") {
        return false;
    }
    let is_zalo_host = |d: &str| host == d || host.ends_with(&format!(".{d}"));
    is_zalo_host("zalo.me")
        || is_zalo_host("zalo.vn")
        || is_zalo_host("zaloapp.com")
        || is_zalo_host("zalo.video")
        || is_zalo_host("zadn.vn")
}

fn zalo_webview_cookies_path() -> std::path::PathBuf {
    let dir = zalo_app::default_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("zalux-r"));
    dir.join("webview-session-cookies.txt")
}

fn delete_zalo_webview_cookies_file() {
    let _ = std::fs::remove_file(zalo_webview_cookies_path());
}

#[cfg(target_os = "linux")]
fn write_zalo_webview_cookies_file() -> Option<std::path::PathBuf> {
    let raw_cookies = api::session_cookie_header();
    if raw_cookies.trim().is_empty() {
        return None;
    }
    let path = zalo_webview_cookies_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let expiry = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() + 86400 * 30)
        .unwrap_or(1_999_999_999);
    let mut lines = String::from("# Netscape HTTP Cookie File\n");
    let domains = [".zalo.me", ".zalo.vn", ".zaloapp.com", ".zalo.video", ".zadn.vn"];
    for part in raw_cookies.split(';') {
        let kv = part.trim();
        let Some((k, v)) = kv.split_once('=') else {
            continue;
        };
        let k = k.trim();
        let v = v.trim();
        if k.is_empty() || k.contains('\t') || k.contains('\n') || v.contains('\t') || v.contains('\n') {
            continue;
        }
        for dom in &domains {
            lines.push_str(&format!("{dom}\tTRUE\t/\tTRUE\t{expiry}\t{k}\t{v}\n"));
        }
    }
    if std::fs::write(&path, lines).is_err() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Some(path)
}

#[cfg(target_os = "linux")]
fn open_zalo_webview_popup(url: &str) {
    let url = url.to_string();
    gtk::glib::idle_add_once(move || {
        use gtk::prelude::*;
        use webkit2gtk::{
            CookieManagerExt, CookiePersistentStorage, SettingsExt, WebContext, WebContextExt,
            WebView, WebViewExt,
        };

        let ctx = WebContext::new();
        if let Some(cookie_path) = write_zalo_webview_cookies_file() {
            if let Some(cm) = ctx.cookie_manager() {
                if let Some(s) = cookie_path.to_str() {
                    cm.set_persistent_storage(s, CookiePersistentStorage::Text);
                }
            }
        }

        let win = gtk::Window::new(gtk::WindowType::Toplevel);
        win.set_title("Zalo Web — Zalux-r");
        win.set_default_size(980, 720);
        win.set_position(gtk::WindowPosition::Center);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        bar.set_margin_top(6);
        bar.set_margin_bottom(6);
        bar.set_margin_start(8);
        bar.set_margin_end(8);

        let btn_back = gtk::Button::with_label("←");
        btn_back.set_tooltip_text(Some(crate::i18n::tr("Quay lại", "Back")));
        let btn_reload = gtk::Button::with_label("↻");
        btn_reload.set_tooltip_text(Some(crate::i18n::tr("Tải lại", "Reload")));
        let lbl_url = gtk::Label::new(Some(&url));
        lbl_url.set_xalign(0.0);
        lbl_url.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        lbl_url.set_hexpand(true);
        let btn_ext = gtk::Button::with_label(crate::i18n::tr("Mở trình duyệt", "Open in browser"));

        bar.pack_start(&btn_back, false, false, 0);
        bar.pack_start(&btn_reload, false, false, 0);
        bar.pack_start(&lbl_url, true, true, 4);
        bar.pack_end(&btn_ext, false, false, 0);

        let wv = WebView::with_context(&ctx);
        if let Some(s) = WebViewExt::settings(&wv) {
            s.set_enable_javascript(true);
            s.set_enable_html5_local_storage(true);
            s.set_enable_smooth_scrolling(true);
            s.set_user_agent(Some(
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36",
            ));
        }
        wv.set_hexpand(true);
        wv.set_vexpand(true);
        wv.load_uri(&url);

        {
            let wv_c = wv.clone();
            btn_back.connect_clicked(move |_| {
                if wv_c.can_go_back() {
                    wv_c.go_back();
                }
            });
        }
        {
            let wv_c = wv.clone();
            btn_reload.connect_clicked(move |_| {
                wv_c.reload();
            });
        }
        {
            let wv_c = wv.clone();
            let fallback_url = url.clone();
            btn_ext.connect_clicked(move |_| {
                let target = wv_c
                    .uri()
                    .map(|u| u.to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| fallback_url.clone());
                open_system_target(&target);
            });
        }
        {
            let lbl_c = lbl_url.clone();
            let win_c = win.clone();
            wv.connect_uri_notify(move |w| {
                if let Some(u) = w.uri() {
                    lbl_c.set_text(u.as_str());
                }
            });
            wv.connect_title_notify(move |w| {
                if let Some(t) = w.title() {
                    if !t.trim().is_empty() {
                        win_c.set_title(&format!("{} — Zalux-r", t.trim()));
                    }
                }
            });
        }

        root.pack_start(&bar, false, false, 0);
        root.pack_start(&wv, true, true, 0);
        win.add(&root);
        win.connect_destroy(move |_| {
            delete_zalo_webview_cookies_file();
            gtk::glib::idle_add_once(delete_zalo_webview_cookies_file);
        });
        win.show_all();
    });
}

pub(crate) fn open_external(url: &str) {
    let url = url.trim();
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return;
    }
    #[cfg(target_os = "linux")]
    if is_zalo_auth_url(url) {
        open_zalo_webview_popup(url);
        return;
    }
    open_system_target(url);
}

/// Mở file đã tải về máy bằng app mặc định của hệ thống ("Xem ngoài"): file
/// là sản phẩm của `save_media` (thư mục `downloads`), chỉ cần kiểm tra tồn tại.
pub(crate) fn open_local(path: &str) {
    if !is_openable_local(path) {
        return;
    }
    open_system_target(path);
}

/// Guard thuần của `open_local` (test được): chỉ mở file thường đang tồn tại.
pub(crate) fn is_openable_local(path: &str) -> bool {
    std::path::Path::new(path).is_file()
}

/// Lưu media (tải về `downloads`) rồi mở bằng app hệ thống — đường "Xem ngoài"
/// cho file lớn/không decode nổi trong webview. Toast kết quả.
/// Luồng tải & mở tệp THỐNG NHẤT toàn app (1-1, Nhóm, Panel Thông tin, Menu chuột phải, Tin nhắn ẩn):
/// - Nếu tệp đã tồn tại trên đĩa → mở ngay bằng ứng dụng hệ thống (không tải lại).
/// - Nếu chưa có → tải về `<data_dir>/downloads`, cập nhật ngay signal reactive `saved_files`
///   để mọi thẻ tệp chuyển trạng thái "Đã tải — bấm để mở", và tự mở nếu `open_after = true`.
pub(crate) fn open_or_download_file(
    mut ui: Ui,
    url: String,
    name: String,
    known_local: String,
    open_after: bool,
) {
    let known = known_local.trim().to_string();
    if !known.is_empty() && std::path::Path::new(&known).exists() {
        if !url.trim().is_empty() {
            ui.saved_files.write().insert(url, known.clone());
        }
        if open_after {
            open_local(&known);
        }
        return;
    }
    let url = url.trim().to_string();
    if url.is_empty() {
        toast(
            ui,
            crate::i18n::t(
                ui.lang(),
                "Tin nhắn không có link để tải tệp",
                "Message has no link to download file",
            ),
            true,
        );
        return;
    }
    if let Some(existing) = ui.saved_files.read().get(&url).cloned() {
        if !existing.is_empty() && std::path::Path::new(&existing).exists() {
            if open_after {
                open_local(&existing);
            }
            return;
        }
    }
    if ui.downloading_files.read().contains(&url) {
        return;
    }
    ui.downloading_files.write().insert(url.clone());
    let name_clean = if name.trim().is_empty() {
        crate::ui::media::file_name_hint("file", "", &url)
    } else {
        name.trim().to_string()
    };
    spawn_forever(async move {
        if let Some(local) = api::lookup_saved_file(&name_clean, &url).await {
            if !local.is_empty() && std::path::Path::new(&local).exists() {
                ui.downloading_files.write().remove(&url);
                ui.saved_files.write().insert(url, local.clone());
                if open_after {
                    open_local(&local);
                }
                return;
            }
        }
        match api::save_media(&url, &name_clean).await {
            Ok(path) => {
                ui.downloading_files.write().remove(&url);
                ui.saved_files.write().insert(url, path.clone());
                if open_after {
                    open_local(&path);
                }
                toast(
                    ui,
                    format!("{}: {name_clean}", crate::i18n::t(ui.lang(), "Đã tải", "Downloaded")),
                    false,
                );
                if *ui.show_info.read() {
                    load_info_now(ui);
                }
            }
            Err(e) => {
                ui.downloading_files.write().remove(&url);
                toast(ui, e, true);
            }
        }
    });
}

pub(crate) fn view_outside(ui: Ui, url: String, name: String) {
    open_or_download_file(ui, url, name, String::new(), true);
}

/// Ghi góc xoay của ảnh vào signal + localStorage (media-rot.ts v2: key URL
/// gốc, góc 0..359, về 0 xoá key).
pub(crate) fn media_rot_store(mut ui: Ui, key: &str, deg: u32) {
    if key.trim().is_empty() {
        return;
    }
    let mut map = ui.media_rot.read().clone();
    crate::ui::media::rot_set(&mut map, key, deg);
    let dump = serde_json::to_string(&map).unwrap_or_else(|_| "{}".into());
    ui.media_rot.set(map);
    let js = format!(
        "try{{localStorage.setItem('zlx_media_rot_v2','{js}')}}catch(e){{}}",
        js = dump.replace('\\', "\\\\").replace('\'', "\\'"),
    );
    let _ = document::eval(&js);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_seq_tang_va_timer_chi_xoa_toast_moi_nhat() {
        // Lifecycle toast: seq tăng dần; timer_started chỉ xoá khi vẫn là
        // seq mới nhất (toast chồng nhau nhường timer cũ).
        let s0 = next_toast_seq(0);
        let s1 = next_toast_seq(s0);
        assert_eq!(s1, 2, "seq tăng 1 mỗi lần toast");
        assert!(toast_should_clear(s0, s0), "không có toast mới → xoá");
        assert!(!toast_should_clear(s1, s0), "toast mới hơn → timer cũ bỏ qua");
        assert!(toast_should_clear(s1, s1));
        assert!(!toast_should_clear(s0, s1));
    }

    #[test]
    fn pack_inflight_cung_bo_chung_khoa_khac_bo_khac_khoa() {
        // Hai caller nạp cùng bộ → chung lock (fetch gộp 1); bộ khác → lock
        // riêng (không chặn lẫn nhau).
        let a = pack_inflight(9);
        let a2 = pack_inflight(9);
        let b = pack_inflight(10);
        assert!(std::sync::Arc::ptr_eq(&a, &a2), "cùng cat → cùng lock");
        assert!(!std::sync::Arc::ptr_eq(&a, &b), "khác cat → lock riêng");
    }

    #[test]
    fn lightbox_state_single_current_va_clamp_index() {
        // 1 mục: current luôn mục đó, clamp giữ index 0.
        let s = LightboxState::single(LightboxItem::photo("https://z/a.png".into()));
        assert_eq!(s.index, 0);
        assert_eq!(s.current().map(|i| i.url.as_str()), Some("https://z/a.png"));
        assert_eq!(s.clamp_index(5), 0);

        // Nhiều mục: current theo index, clamp không vượt list.
        let s = LightboxState {
            items: vec![
                LightboxItem::photo("https://z/a.png".into()),
                LightboxItem::media("https://z/b.mp4".into(), "https://z/b.jpg".into(), true),
            ],
            index: 1,
        };
        assert_eq!(s.current().map(|i| i.video), Some(true));
        assert_eq!(s.clamp_index(0), 0);
        assert_eq!(s.clamp_index(1), 1);
        assert_eq!(s.clamp_index(9), 1);

        // Danh sách rỗng: clamp về 0 (caller tự đóng lightbox), current None.
        let s = LightboxState::default();
        assert_eq!(s.clamp_index(3), 0);
        assert!(s.current().is_none());
    }

    #[test]
    fn open_local_chi_file_ton_tai_mo_duoc() {
        // Guard thuần: đường không tồn tại / thư mục / rỗng → không mở.
        assert!(!is_openable_local(""));
        assert!(!is_openable_local("/khong-ton-tai/zalux.bin"));
        assert!(!is_openable_local("/tmp"));
    }

    #[test]
    fn zalo_auth_url_and_link_filters_work() {
        // Link hệ sinh thái Zalo mở trong WebView popup đăng nhập sẵn
        assert!(is_zalo_auth_url("https://task.chat.zalo.me/"));
        assert!(is_zalo_auth_url("https://oa.zalo.me/manage/detail"));
        assert!(is_zalo_auth_url("https://zalo.me/g/abc123"));
        assert!(is_zalo_auth_url("https://zalo.vn/home"));
        assert!(is_zalo_auth_url("https://id.zalo.me:443/account"));
        assert!(is_zalo_auth_url("https://zaloapp.com/qr/p/123"));
        // Chặn các vector giả mạo authority / scheme (`?`, `#`, `@`, `\`, `http://`, leading dot)
        assert!(!is_zalo_auth_url("https://attacker.com?.zalo.me"));
        assert!(!is_zalo_auth_url("https://attacker.com#.zalo.me"));
        assert!(!is_zalo_auth_url("https://zalo.me@attacker.com"));
        assert!(!is_zalo_auth_url("http://id.zalo.me"));
        assert!(!is_zalo_auth_url("https://attacker.com\\.zalo.me"));
        assert!(!is_zalo_auth_url("https://.zalo.me/login"));
        assert!(!is_zalo_auth_url("https://evil-zalo.me/login"));
        assert!(!is_zalo_auth_url("https://zalo.me:notaport/login"));
        // File tài nguyên tĩnh .js/.png không mở WebView popup
        assert!(!is_zalo_auth_url("https://zinstant.zadn.vn/static/js/Common_Zinstant_Utility_v1_0.js"));
        assert!(!is_zalo_auth_url("https://s120-ava-talk.zadn.vn/a.jpg"));
        // Link ngoài mở trình duyệt hệ thống
        assert!(!is_zalo_auth_url("https://github.com/todo-laterx/zalux-r"));
        // Bộ lọc link thư viện sidebar
        assert!(ui::profile::is_user_shared_link("https://vnexpress.net/thoi-tiet"));
        assert!(!ui::profile::is_user_shared_link("https://zgif-a.zadn.vn/123.gif"));
        assert!(!ui::profile::is_user_shared_link("https://zinstant.zadn.vn/static/js/Common_Zinstant_Utility_v1_0.js"));
        assert!(!ui::profile::is_user_shared_link("https://zaloapp.com"));
        // Anti-recall trích nội dung gốc
        let m = api::Message {
            kind: "chat.undo".into(),
            text: "Tin nhắn đã được thu hồi".into(),
            raw: r#"{"recalled":true,"orig_type":"webchat","orig_text":"Hẹn 15h nhé"}"#.into(),
            ..Default::default()
        };
        assert_eq!(ui::chat::recalled_orig_text(&m).as_deref(), Some("Hẹn 15h nhé"));
    }

    #[test]
    fn dedupe_messages_merges_id_cli_id_and_exact_preserving_richer() {
        let mut list = vec![
            // Optimistic entry without server id
            api::Message {
                id: String::new(),
                cli_id: "cli_1".into(),
                ts: 1000,
                mine: true,
                kind: "webchat".into(),
                text: "Xin chào".into(),
                pending: true,
                ..Default::default()
            },
            // Server entry with same cli_id, real id, raw content & reaction
            api::Message {
                id: "srv_1".into(),
                cli_id: "cli_1".into(),
                ts: 1002,
                mine: true,
                kind: "webchat".into(),
                text: "Xin chào".into(),
                raw: r#"{"msg":"Xin chào"}"#.into(),
                reactions: vec![api::Reaction {
                    icon: "/-heart".into(),
                    count: 1,
                    ..Default::default()
                }],
                pending: false,
                ..Default::default()
            },
            // Exact duplicate with same id but missing reactions
            api::Message {
                id: "srv_1".into(),
                cli_id: String::new(),
                ts: 1002,
                mine: true,
                kind: "webchat".into(),
                text: "Xin chào".into(),
                ..Default::default()
            },
            // Exact (ts, mine, kind, text) duplicate without id/cli_id
            api::Message {
                id: String::new(),
                cli_id: String::new(),
                ts: 2000,
                mine: false,
                kind: "webchat".into(),
                text: "Đi ăn trưa".into(),
                ..Default::default()
            },
            api::Message {
                id: "srv_2".into(),
                cli_id: "cli_2".into(),
                ts: 2000,
                mine: false,
                kind: "webchat".into(),
                text: "Đi ăn trưa".into(),
                raw: r#"{"msg":"Đi ăn trưa"}"#.into(),
                ..Default::default()
            },
            // Two distinct album photos at exact same ms with different id & raw must stay separate
            api::Message {
                id: "img_1".into(),
                ts: 3000,
                mine: false,
                kind: "chat.photo".into(),
                text: String::new(),
                raw: r#"{"href":"https://a/1.jpg"}"#.into(),
                ..Default::default()
            },
            api::Message {
                id: "img_2".into(),
                ts: 3000,
                mine: false,
                kind: "chat.photo".into(),
                text: String::new(),
                raw: r#"{"href":"https://a/2.jpg"}"#.into(),
                ..Default::default()
            },
        ];

        dedupe_messages(&mut list);
        assert_eq!(list.len(), 4);
        assert_eq!(list[0].id, "srv_1");
        assert_eq!(list[0].cli_id, "cli_1");
        assert_eq!(list[0].reactions.len(), 1);
        assert!(!list[0].pending);
        assert_eq!(list[1].id, "srv_2");
        assert_eq!(list[2].id, "img_1");
        assert_eq!(list[3].id, "img_2");
    }

    #[test]
    fn zasset_ram_cache_bounds_bytes_and_skips_oversized_items() {
        let mut cache = ZassetRamCache::new();
        // Oversized (> 256 KiB) must not enter RAM cache.
        cache.insert("big.png".into(), vec![7u8; ZASSET_RAM_MAX_ITEM_BYTES + 1]);
        assert!(cache.get("big.png").is_none());
        assert_eq!(cache.bytes, 0);

        // Insert 120 × 64 KiB = 7.5 MiB -> must evict oldest to stay <= 6 MiB.
        for i in 0..120 {
            cache.insert(format!("f{i}.png"), vec![1u8; ZASSET_RAM_MAX_ITEM_BYTES]);
            assert!(cache.bytes <= ZASSET_RAM_MAX_BYTES);
        }
        assert!(cache.get("f0.png").is_none());
        assert!(cache.get("f119.png").is_some());

        cache.clear();
        assert_eq!(cache.bytes, 0);
        assert!(cache.get("f119.png").is_none());
    }

    #[test]
    fn sliding_dom_message_window_trims_oldest_when_over_cap() {
        let mut msgs: Vec<api::Message> = (0..180)
            .map(|i| {
                let mut m = api::Message::default();
                m.id = format!("m{i}");
                m.ts = i as i64;
                m
            })
            .collect();
        assert!(trim_messages_vec_to_window(&mut msgs));
        assert_eq!(msgs.len(), DOM_MSG_WINDOW_KEEP);
        assert_eq!(msgs[0].id, "m60");
        assert_eq!(msgs.last().unwrap().id, "m179");
        assert!(!trim_messages_vec_to_window(&mut msgs));
    }
}
