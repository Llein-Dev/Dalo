//! Thiết lập Zalux hợp nhất (5 tab: Chung · Riêng tư · Âm thanh · Phản hồi nhanh · Hệ thống) + modal Đồng bộ.
//!
//! Thiết kế kế thừa `Zalux/runtime/plugins/zalux/za-setup-ui.js` kết hợp thẩm mỹ
//! kính mờ & ánh glow tinh tế kiểu `ytm-rs`:
//! - Tab pill trượt mượt (`--tab-idx`) + spring toggle switch (không dùng `<input checkbox>`/`<select>` thô).
//! - **Chung**: giao diện Sáng / Tối / Theo hệ thống, cỡ chữ tin nhắn, Enter gửi / Ctrl+Enter gửi, thông báo hệ thống, ẩn preview, thu xuống tray.
//! - **Riêng tư**: 3 lớp bảo vệ thật (chặn `typing_start`, `mark_delivered`, `mark_seen`) + thanh trạng thái xanh phát sáng.
//! - **Âm thanh**: kho 12 nhạc chuông & 14 âm báo Mixkit đi kèm, thẻ chọn có nút phát thử + sóng EQ động + nút `"✓ Đang dùng"`.
//! - **Phản hồi nhanh**: tối đa 5 câu trả lời mẫu tự gửi khi từ chối cuộc gọi đến.
//! - **Hệ thống**: tài khoản & màn hình phát hiện (Full Hz), chuyển chế độ Full Hz / 60Hz tức thì, tự khởi động, đồng bộ, đăng xuất, bảng trạng thái tính năng.

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use serde_json::json;
use std::path::PathBuf;

use crate::i18n::{t, Lang};
use crate::system::{sound, window_state, SystemManager};
use crate::ui::common::{Icon, Logo, Modal};
use crate::ui::features::{feature_groups_lang, FeatureCtx};
use crate::Ui;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    General,
    Privacy,
    Sound,
    QuickReply,
    System,
}

impl Tab {
    fn label(self, lang: Lang) -> &'static str {
        match self {
            Tab::General => t(lang, "Chung", "General"),
            Tab::Privacy => t(lang, "Riêng tư", "Privacy"),
            Tab::Sound => t(lang, "Âm thanh", "Sound"),
            Tab::QuickReply => t(lang, "Phản hồi", "Quick Reply"),
            Tab::System => t(lang, "Hệ thống", "System"),
        }
    }

    fn idx(self) -> usize {
        match self {
            Tab::General => 0,
            Tab::Privacy => 1,
            Tab::Sound => 2,
            Tab::QuickReply => 3,
            Tab::System => 4,
        }
    }

    fn all() -> [Tab; 5] {
        [
            Tab::General,
            Tab::Privacy,
            Tab::Sound,
            Tab::QuickReply,
            Tab::System,
        ]
    }
}

fn set_shell_flag(mut ui: Ui, key: &'static str, value: bool) {
    let next = SystemManager::update_shell_settings(json!({key: value}));
    ui.shell_settings.set(next);
}

fn set_shell_str(mut ui: Ui, key: &'static str, value: &str) {
    let next = SystemManager::update_shell_settings(json!({key: value}));
    ui.shell_settings.set(next);
}

fn set_shell_sound(mut ui: Ui, key: &'static str, value: String) {
    let next = SystemManager::update_shell_settings(json!({key: value}));
    ui.shell_settings.set(next);
}

fn set_quick_replies(mut ui: Ui, list: Vec<String>) {
    let next = SystemManager::update_shell_settings(json!({ "quick_replies": list }));
    ui.shell_settings.set(next);
}

fn sound_path(file: &str) -> PathBuf {
    sound::sounds_dir().join(file)
}

/// Toggle switch lò xo kiểu Zalux Studio (thay hoàn toàn checkbox thô).
#[component]
fn StudioSwitch(
    checked: bool,
    #[props(default = false)] disabled: bool,
    on_toggle: EventHandler<bool>,
) -> Element {
    rsx! {
        button {
            class: if checked { "za-switch on" } else { "za-switch" },
            r#type: "button",
            role: "switch",
            aria_checked: checked,
            disabled,
            onclick: move |e| {
                e.stop_propagation();
                on_toggle.call(!checked);
            },
            span { class: "za-knob" }
        }
    }
}

#[component]
pub fn Settings(ui: Ui) -> Element {
    let mut tab = use_signal(|| Tab::General);
    let mut sound_sub = use_signal(|| 0usize); // 0 = nhạc chuông gọi, 1 = âm báo tin nhắn
    let mut playing_file = use_signal(|| Option::<String>::None);
    let qr_draft = use_signal(String::new);

    // Đảm bảo thư mục âm thanh đã được nạp đủ bộ Mixkit khi mở Thiết lập.
    use_effect(move || {
        sound::prepare(&sound::sounds_dir());
    });

    let lang = ui.lang();
    let cfg = ui.shell_settings.read().clone();
    let tray_ok = SystemManager::tray_available();
    let active_tab = *tab.read();
    let tab_idx = active_tab.idx();
    let playing = playing_file.read().clone();

    let groups = feature_groups_lang(
        FeatureCtx {
            tray_ok,
            notifications: cfg.notifications,
            sound: cfg.sound,
            minimize_to_tray: cfg.minimize_to_tray,
        },
        lang,
    );

    let close_all = move |_| {
        sound::stop_preview();
        playing_file.set(None);
        let mut ui = ui;
        ui.settings_open.set(false);
    };

    rsx! {
        div {
            class: "settings-backdrop",
            onclick: close_all,
            div {
                class: "settings-modal za-studio",
                role: "dialog",
                aria_modal: "true",
                aria_label: t(lang, "Thiết lập Zalux", "Zalux Settings"),
                onclick: move |e| e.stop_propagation(),

                header { class: "settings-head",
                    div { class: "settings-brand",
                        Logo { size: 30, class: "logo-img small".to_string() }
                        strong { class: "za-brand-title", {t(lang, "Thiết lập Zalux", "Zalux Settings")} }
                        span { class: "settings-badge", "v{env!(\"CARGO_PKG_VERSION\")}" }
                    }
                    button {
                        class: "icon-btn",
                        title: t(lang, "Đóng (Esc)", "Close (Esc)"),
                        aria_label: t(lang, "Đóng", "Close"),
                        onclick: close_all,
                        Icon { name: "close".to_string(), size: 16 }
                    }
                }

                // Segmented pill tabs có viên trượt mượt theo `--tab-idx`
                div {
                    class: "za-tabs",
                    role: "tablist",
                    style: "--tab-idx:{tab_idx};--tab-count:5",
                    div { class: "za-tab-pill", aria_hidden: "true" }
                    for tab_item in Tab::all() {
                        button {
                            key: "tab-{tab_item.idx()}",
                            role: "tab",
                            aria_selected: active_tab == tab_item,
                            class: if active_tab == tab_item { "za-tab on" } else { "za-tab" },
                            onclick: move |_| {
                                if tab_item != Tab::Sound {
                                    sound::stop_preview();
                                    playing_file.set(None);
                                }
                                tab.set(tab_item);
                            },
                            "{tab_item.label(lang)}"
                        }
                    }
                }

                div { class: "settings-body",
                    div { key: "tab-panel-{tab_idx}", class: "settings-panel",
                        match active_tab {
                            Tab::General => rsx! {
                                GeneralPanel { ui, cfg: cfg.clone(), tray_ok }
                            },
                            Tab::Privacy => rsx! {
                                PrivacyPanel { ui, cfg: cfg.clone() }
                            },
                            Tab::Sound => rsx! {
                                SoundPanel {
                                    ui,
                                    cfg: cfg.clone(),
                                    sub: *sound_sub.read(),
                                    on_sub: move |s| {
                                        sound::stop_preview();
                                        playing_file.set(None);
                                        sound_sub.set(s);
                                    },
                                    playing: playing.clone(),
                                    on_play_toggle: move |(file, path): (String, PathBuf)| {
                                        if playing_file.read().as_deref() == Some(file.as_str()) {
                                            sound::stop_preview();
                                            playing_file.set(None);
                                        } else {
                                            playing_file.set(Some(file.clone()));
                                            spawn(async move {
                                                sound::play_preview(&path);
                                                tokio::time::sleep(std::time::Duration::from_secs(4)).await;
                                                if playing_file.read().as_deref() == Some(file.as_str()) {
                                                    playing_file.set(None);
                                                }
                                            });
                                        }
                                    },
                                }
                            },
                            Tab::QuickReply => rsx! {
                                QuickReplyPanel {
                                    ui,
                                    cfg: cfg.clone(),
                                    draft: qr_draft,
                                }
                            },
                            Tab::System => rsx! {
                                SystemPanel {
                                    ui,
                                    cfg: cfg.clone(),
                                    groups,
                                }
                            },
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn GeneralPanel(ui: Ui, cfg: window_state::ShellSettings, tray_ok: bool) -> Element {
    let lang = ui.lang();
    let cur_lang = lang.code();
    let theme = cfg.theme.clone();
    let font_size = cfg.font_size.clone();
    rsx! {
        div { class: "za-scroll-pane",
            div { class: "za-sec-title", {t(lang, "Giao diện & hiển thị", "Appearance & display")} }
            div { class: "za-card-list compact",
                // 1 dòng gọn cho Ngôn ngữ, Giao diện, Cỡ chữ (tránh tốn 2 tầng và dư cột trống)
                div { class: "za-inline-card",
                    div { class: "za-inline-left",
                        span { class: "za-row-ico sm", Icon { name: "globe".to_string(), size: 15 } }
                        span { class: "za-row-title", {t(lang, "Ngôn ngữ", "Language")} }
                    }
                    div { class: "za-seg-inline",
                        for (val, label) in [("vi", "Tiếng Việt"), ("en", "English")] {
                            button {
                                key: "lang-{val}",
                                r#type: "button",
                                class: if cur_lang == val { "za-seg-opt on" } else { "za-seg-opt" },
                                onclick: move |_| set_shell_str(ui, "lang", val),
                                span { "{label}" }
                            }
                        }
                    }
                }

                div { class: "za-inline-card",
                    div { class: "za-inline-left",
                        span { class: "za-row-ico sm",
                            Icon {
                                name: if theme == "light" { "sun".to_string() } else if theme == "system" { "monitor".to_string() } else { "moon".to_string() },
                                size: 15,
                            }
                        }
                        span { class: "za-row-title", {t(lang, "Giao diện", "Theme")} }
                    }
                    div { class: "za-seg-inline",
                        for (val, label, ico) in [
                            ("dark", t(lang, "Tối", "Dark"), "moon"),
                            ("light", t(lang, "Sáng", "Light"), "sun"),
                            ("system", t(lang, "Hệ thống", "System"), "monitor"),
                        ] {
                            button {
                                key: "theme-{val}",
                                r#type: "button",
                                class: if theme == val { "za-seg-opt on" } else { "za-seg-opt" },
                                onclick: move |_| set_shell_str(ui, "theme", val),
                                Icon { name: ico.to_string(), size: 13 }
                                span { "{label}" }
                            }
                        }
                    }
                }

                div { class: "za-inline-card",
                    div { class: "za-inline-left",
                        span { class: "za-row-ico sm", Icon { name: "sliders".to_string(), size: 15 } }
                        span { class: "za-row-title", {t(lang, "Cỡ chữ tin nhắn", "Font size")} }
                    }
                    div { class: "za-seg-inline",
                        for (val, label) in [
                            ("sm", t(lang, "Nhỏ", "Small")),
                            ("md", t(lang, "Vừa", "Medium")),
                            ("lg", t(lang, "Lớn", "Large")),
                        ] {
                            button {
                                key: "font-{val}",
                                r#type: "button",
                                class: if font_size == val { "za-seg-opt on" } else { "za-seg-opt" },
                                onclick: move |_| set_shell_str(ui, "font_size", val),
                                span { "{label}" }
                            }
                        }
                    }
                }
            }

            div { class: "za-sec-title", {t(lang, "Soạn thảo & thông báo", "Messaging & notifications")} }
            div { class: "za-card-list compact",
                div {
                    class: "za-row-card",
                    onclick: move |_| set_shell_flag(ui, "send_on_enter", !cfg.send_on_enter),
                    span { class: "za-row-ico sm", Icon { name: "send".to_string(), size: 15 } }
                    div { class: "za-row-meta",
                        div { class: "za-row-title", {t(lang, "Nhấn Enter để gửi tin nhắn", "Press Enter to send")} }
                        div { class: "za-row-desc",
                            if cfg.send_on_enter {
                                {t(lang, "Enter gửi · Shift+Enter xuống dòng", "Enter sends · Shift+Enter new line")}
                            } else {
                                {t(lang, "Ctrl+Enter gửi · Enter xuống dòng", "Ctrl+Enter sends · Enter new line")}
                            }
                        }
                    }
                    StudioSwitch {
                        checked: cfg.send_on_enter,
                        on_toggle: move |v| set_shell_flag(ui, "send_on_enter", v),
                    }
                }

                div {
                    class: "za-row-card",
                    onclick: move |_| set_shell_flag(ui, "notifications", !cfg.notifications),
                    span { class: "za-row-ico sm", Icon { name: "bell".to_string(), size: 15 } }
                    div { class: "za-row-meta",
                        div { class: "za-row-title", {t(lang, "Thông báo desktop", "Desktop notifications")} }
                        div { class: "za-row-desc", {t(lang, "Hiển thị thông báo hệ thống khi có tin nhắn mới", "Show system notifications for incoming messages")} }
                    }
                    StudioSwitch {
                        checked: cfg.notifications,
                        on_toggle: move |v| set_shell_flag(ui, "notifications", v),
                    }
                }

                div {
                    class: if cfg.notifications { "za-row-card" } else { "za-row-card disabled" },
                    onclick: move |_| {
                        if cfg.notifications {
                            set_shell_flag(ui, "notify_hide_preview", !cfg.notify_hide_preview);
                        }
                    },
                    span { class: "za-row-ico sm", Icon { name: "eye-off".to_string(), size: 15 } }
                    div { class: "za-row-meta",
                        div { class: "za-row-title", {t(lang, "Ẩn nội dung trên thông báo", "Hide message preview")} }
                        div { class: "za-row-desc", {t(lang, "Chỉ hiện tên người gửi để bảo mật màn hình", "Show sender name only for screen privacy")} }
                    }
                    StudioSwitch {
                        checked: cfg.notify_hide_preview,
                        disabled: !cfg.notifications,
                        on_toggle: move |v| set_shell_flag(ui, "notify_hide_preview", v),
                    }
                }

                div {
                    class: if cfg.notifications { "za-row-card" } else { "za-row-card disabled" },
                    onclick: move |_| {
                        if cfg.notifications {
                            set_shell_flag(ui, "notify_when_focused", !cfg.notify_when_focused);
                        }
                    },
                    span { class: "za-row-ico sm", Icon { name: "message".to_string(), size: 15 } }
                    div { class: "za-row-meta",
                        div { class: "za-row-title", {t(lang, "Thông báo cả khi đang mở cửa sổ", "Notify while window is focused")} }
                        div { class: "za-row-desc", {t(lang, "Vẫn bắn thông báo khi Zalux đang hiện phía trước", "Send alerts even when Zalux is in foreground")} }
                    }
                    StudioSwitch {
                        checked: cfg.notify_when_focused,
                        disabled: !cfg.notifications,
                        on_toggle: move |v| set_shell_flag(ui, "notify_when_focused", v),
                    }
                }

                div {
                    class: if tray_ok { "za-row-card" } else { "za-row-card disabled" },
                    onclick: move |_| {
                        if tray_ok {
                            set_shell_flag(ui, "minimize_to_tray", !cfg.minimize_to_tray);
                        }
                    },
                    span { class: "za-row-ico sm", Icon { name: "minimize".to_string(), size: 15 } }
                    div { class: "za-row-meta",
                        div { class: "za-row-title", {t(lang, "Thu xuống khay hệ thống khi bấm X", "Minimize to tray on close")} }
                        div { class: "za-row-desc",
                            if tray_ok {
                                {t(lang, "Giữ Zalux chạy nền nhận tin nhắn thay vì thoát hẳn", "Keep running in background instead of quitting")}
                            } else {
                                {t(lang, "Môi trường hiện tại chưa hỗ trợ khay hệ thống", "System tray is unavailable in this environment")}
                            }
                        }
                    }
                    StudioSwitch {
                        checked: cfg.minimize_to_tray && tray_ok,
                        disabled: !tray_ok,
                        on_toggle: move |v| set_shell_flag(ui, "minimize_to_tray", v),
                    }
                }
            }
        }
    }
}

#[component]
fn PrivacyPanel(ui: Ui, cfg: window_state::ShellSettings) -> Element {
    let lang = ui.lang();
    let count = cfg.privacy_count();
    let active_summary = if lang.is_en() {
        format!("{count}/3 privacy shields active across all conversations")
    } else {
        format!("Đang bật {count}/3 lớp bảo vệ riêng tư trên toàn bộ cuộc trò chuyện")
    };
    rsx! {
        div { class: "za-scroll-pane",
            div { class: "za-sec-title", {t(lang, "Lớp bảo vệ trạng thái hoạt động", "Activity privacy shields")} }
            div { class: "za-card-list",
                div {
                    class: "za-row-card",
                    onclick: move |_| set_shell_flag(ui, "hide_typing", !cfg.hide_typing),
                    span { class: "za-row-ico", Icon { name: "message".to_string(), size: 17 } }
                    div { class: "za-row-meta",
                        div { class: "za-row-title", {t(lang, "Ẩn trạng thái đang soạn tin", "Hide typing indicator")} }
                        div { class: "za-row-desc", {t(lang, "Người bên kia sẽ không thấy hiệu ứng \"Đang nhập…\" khi bạn gõ phím", "Others won't see \"Typing…\" while you compose a message")} }
                    }
                    StudioSwitch {
                        checked: cfg.hide_typing,
                        on_toggle: move |v| set_shell_flag(ui, "hide_typing", v),
                    }
                }

                div {
                    class: "za-row-card",
                    onclick: move |_| set_shell_flag(ui, "hide_delivered", !cfg.hide_delivered),
                    span { class: "za-row-ico", Icon { name: "check".to_string(), size: 17 } }
                    div { class: "za-row-meta",
                        div { class: "za-row-title", {t(lang, "Ẩn trạng thái đã nhận tin", "Hide delivered receipts")} }
                        div { class: "za-row-desc", {t(lang, "Chặn gửi tín hiệu \"Đã nhận\" tự động về máy của người gửi", "Block automatic \"Delivered\" receipts from being sent")} }
                    }
                    StudioSwitch {
                        checked: cfg.hide_delivered,
                        on_toggle: move |v| set_shell_flag(ui, "hide_delivered", v),
                    }
                }

                div {
                    class: "za-row-card",
                    onclick: move |_| set_shell_flag(ui, "hide_seen", !cfg.hide_seen),
                    span { class: "za-row-ico", Icon { name: "eye-off".to_string(), size: 17 } }
                    div { class: "za-row-meta",
                        div { class: "za-row-title", {t(lang, "Ẩn trạng thái đã xem", "Hide read receipts")} }
                        div { class: "za-row-desc", {t(lang, "Đọc tin nhắn thoải mái mà không hiển thị \"Đã xem\" cho đối phương", "Read messages freely without sending \"Seen\" receipts")} }
                    }
                    StudioSwitch {
                        checked: cfg.hide_seen,
                        on_toggle: move |v| set_shell_flag(ui, "hide_seen", v),
                    }
                }
            }

            div { class: "za-info-note",
                Icon { name: "info".to_string(), size: 15 }
                span {
                    {t(
                        lang,
                        "Các tuỳ chọn này hoạt động ngay tại ứng dụng Zalux trên máy tính mà không làm thay đổi cài đặt Zalo trên điện thoại.",
                        "These shields apply locally inside Zalux on desktop without modifying your Zalo mobile settings.",
                    )}
                }
            }
        }

        div {
            class: if count > 0 { "za-status-strip is-protected" } else { "za-status-strip" },
            span { class: "za-status-dot" }
            if count > 0 {
                span { "{active_summary}" }
            } else {
                span { {t(lang, "Chế độ mặc định — các trạng thái Đang nhập / Đã nhận / Đã xem được gửi bình thường", "Default mode — Typing / Delivered / Seen statuses are sent normally")} }
            }
        }
    }
}

#[component]
fn SoundPanel(
    ui: Ui,
    cfg: window_state::ShellSettings,
    sub: usize,
    on_sub: EventHandler<usize>,
    playing: Option<String>,
    on_play_toggle: EventHandler<(String, PathBuf)>,
) -> Element {
    let lang = ui.lang();
    let dir = sound::sounds_dir();
    let entries = sound::list_dir_names(&dir);
    let mut ringtones = sound::list_by_prefix(&entries, "ringtone-");
    // Thêm mục "Mặc định" ở đầu danh sách (tổng 12 nhạc chuông như Zalux Studio).
    ringtones.insert(
        0,
        sound::SoundItem {
            file: String::new(),
            name: t(lang, "Mặc định (Marimba)", "Default (Marimba)").into(),
        },
    );
    let notis: Vec<sound::SoundItem> = sound::list_by_prefix(&entries, "noti-")
        .into_iter()
        .filter(|i| i.file != sound::PLACEHOLDER_FILE)
        .collect();
    let ring_count = ringtones.len();
    let noti_count = notis.len();
    let list = if sub == 0 { ringtones } else { notis };
    let current_file = if sub == 0 {
        cfg.ringtone.clone()
    } else {
        cfg.noti_sound.clone()
    };

    rsx! {
        div { class: "za-sound-subtabs",
            button {
                class: if sub == 0 { "za-subtab on" } else { "za-subtab" },
                onclick: move |_| on_sub.call(0),
                Icon { name: "phone".to_string(), size: 14 }
                span { {t(lang, "Nhạc chuông gọi", "Call ringtones")} }
                span { class: "za-count-pill", "{ring_count}" }
            }
            button {
                class: if sub == 1 { "za-subtab on" } else { "za-subtab" },
                onclick: move |_| on_sub.call(1),
                Icon { name: "bell".to_string(), size: 14 }
                span { {t(lang, "Âm báo tin nhắn", "Message alerts")} }
                span { class: "za-count-pill", "{noti_count}" }
            }
        }

        div { class: "za-sound-list",
            for item in list {
                {
                    let is_selected = current_file == item.file;
                    let preview_file = if item.file.is_empty() {
                        "ringtone-marimba.mp3".to_string()
                    } else {
                        item.file.clone()
                    };
                    let preview_key = format!("{sub}:{}", preview_file);
                    let is_playing = playing.as_deref() == Some(preview_key.as_str());
                    let path = sound_path(&preview_file);
                    let file_val = item.file.clone();
                    let key_name = if sub == 0 { "ringtone" } else { "noti_sound" };
                    rsx! {
                        div {
                            key: "{sub}-{item.file}",
                            class: if is_playing { "za-sound-card is-playing" } else if is_selected { "za-sound-card is-selected" } else { "za-sound-card" },
                            button {
                                class: if is_playing { "za-play-btn playing" } else { "za-play-btn" },
                                r#type: "button",
                                title: if is_playing { t(lang, "Dừng nghe thử", "Stop preview") } else { t(lang, "Nghe thử", "Preview") },
                                onclick: move |_| on_play_toggle.call((preview_key.clone(), path.clone())),
                                Icon {
                                    name: if is_playing { "pause".to_string() } else { "play".to_string() },
                                    size: 13,
                                }
                            }
                            span { class: "za-sound-name", "{item.name}" }
                            if is_playing {
                                span { class: "za-eq", aria_hidden: "true",
                                    span {}
                                    span {}
                                    span {}
                                    span {}
                                }
                            }
                            if is_selected {
                                span { class: "za-using-pill",
                                    Icon { name: "check".to_string(), size: 12 }
                                    span { {t(lang, "Đang dùng", "In use")} }
                                }
                            } else {
                                button {
                                    class: "za-pick-btn",
                                    r#type: "button",
                                    onclick: move |_| set_shell_sound(ui, key_name, file_val.clone()),
                                    {t(lang, "Chọn", "Select")}
                                }
                            }
                        }
                    }
                }
            }
        }

        div { class: "za-mini-toggles",
            div {
                class: "za-mini-row",
                onclick: move |_| set_shell_flag(ui, "sound", !cfg.sound),
                span { class: "za-mini-label", {t(lang, "Bật âm báo tin nhắn & nhạc chuông cuộc gọi", "Enable message alerts & call ringtones")} }
                StudioSwitch {
                    checked: cfg.sound,
                    on_toggle: move |v| set_shell_flag(ui, "sound", v),
                }
            }
        }
    }
}

#[component]
fn QuickReplyRow(ui: Ui, idx: usize, value: String) -> Element {
    let lang = ui.lang();
    let mut text = use_signal(|| value.clone());
    let synced_prop = value.clone();
    use_effect(use_reactive!(|synced_prop| {
        if *text.peek() != synced_prop {
            text.set(synced_prop);
        }
    }));
    let dirty = text.read().trim() != value.trim();

    let commit = {
        let orig = value.clone();
        move || {
            let mut text = text;
            let cleaned = text.read().trim().to_string();
            if cleaned.is_empty() {
                text.set(orig.clone());
                return;
            }
            if cleaned == orig {
                return;
            }
            let mut next = ui.shell_settings.read().quick_replies.clone();
            if idx < next.len() {
                next[idx] = cleaned;
                set_quick_replies(ui, next);
            }
        }
    };

    let commit_blur = commit.clone();
    let commit_key = commit.clone();
    let commit_click = commit;

    rsx! {
        div { class: "za-qr-item",
            span { class: "za-qr-num", "{idx + 1}" }
            input {
                class: "za-qr-input",
                r#type: "text",
                maxlength: "160",
                placeholder: t(lang, "Nhập nội dung phản hồi nhanh…", "Enter quick reply message…"),
                value: "{text}",
                oninput: move |e| text.set(e.value()),
                onblur: move |_| commit_blur(),
                onkeydown: move |e| {
                    if e.key() == Key::Enter {
                        commit_key();
                    }
                },
            }
            if dirty {
                button {
                    class: "icon-btn accent",
                    r#type: "button",
                    title: t(lang, "Lưu câu thoại", "Save reply"),
                    onclick: move |_| commit_click(),
                    Icon { name: "check".to_string(), size: 14 }
                }
            }
            button {
                class: "icon-btn danger",
                r#type: "button",
                title: t(lang, "Xoá câu này", "Delete reply"),
                onclick: move |_| {
                    let mut next = ui.shell_settings.read().quick_replies.clone();
                    if idx < next.len() {
                        next.remove(idx);
                        set_quick_replies(ui, next);
                    }
                },
                Icon { name: "trash".to_string(), size: 14 }
            }
        }
    }
}

#[component]
fn QuickReplyPanel(ui: Ui, cfg: window_state::ShellSettings, mut draft: Signal<String>) -> Element {
    let lang = ui.lang();
    let replies = cfg.quick_replies.clone();
    let count = replies.len();
    let can_add = count < 5 && !draft.read().trim().is_empty();
    let qr_head_title = if lang.is_en() {
        format!("Quick reply templates ({count}/5) — click to edit")
    } else {
        format!("Câu trả lời mẫu ({count}/5) — nhấn trực tiếp để sửa")
    };

    let mut add_now = move |_: ()| {
        let text = draft.read().trim().to_string();
        if text.is_empty() {
            return;
        }
        let mut next = ui.shell_settings.read().quick_replies.clone();
        if next.len() >= 5 {
            return;
        }
        next.push(text);
        set_quick_replies(ui, next);
        draft.set(String::new());
    };

    rsx! {
        div {
            class: "za-row-card",
            onclick: move |_| set_shell_flag(ui, "quick_reply_enabled", !cfg.quick_reply_enabled),
            span { class: "za-row-ico", Icon { name: "zap".to_string(), size: 17 } }
            div { class: "za-row-meta",
                div { class: "za-row-title", {t(lang, "Phản hồi nhanh khi từ chối cuộc gọi", "Quick reply when declining calls")} }
                div { class: "za-row-desc", {t(lang, "Rê chuột vào nút Từ chối cuộc gọi đến (1-1) để chọn và gửi ngay", "Hover over the Decline button on incoming 1-on-1 calls to send a quick reply")} }
            }
            StudioSwitch {
                checked: cfg.quick_reply_enabled,
                on_toggle: move |v| set_shell_flag(ui, "quick_reply_enabled", v),
            }
        }

        div { class: "za-qr-head",
            span { class: "za-qr-title", "{qr_head_title}" }
            button {
                class: "za-qr-reset",
                r#type: "button",
                onclick: move |_| set_quick_replies(ui, window_state::default_quick_replies()),
                Icon { name: "restore".to_string(), size: 13 }
                span { {t(lang, "Khôi phục mẫu", "Reset defaults")} }
            }
        }

        div { class: "za-qr-list",
            for (idx, item) in replies.iter().enumerate() {
                QuickReplyRow {
                    key: "qr-{idx}",
                    ui,
                    idx,
                    value: item.clone(),
                }
            }
            if replies.is_empty() {
                div { class: "muted tiny pad-x", {t(lang, "Chưa có câu trả lời mẫu — thêm bên dưới hoặc bấm Khôi phục mẫu.", "No quick replies yet — add one below or click Reset defaults.")} }
            }
        }

        div { class: "za-qr-add",
            input {
                class: "input",
                placeholder: if count >= 5 {
                    t(lang, "Đã đạt tối đa 5 câu mẫu", "Maximum of 5 templates reached")
                } else {
                    t(lang, "Thêm câu phản hồi nhanh mới (tối đa 5 câu)…", "Add a new quick reply (up to 5)…")
                },
                disabled: count >= 5,
                value: "{draft}",
                oninput: move |e| draft.set(e.value()),
                onkeydown: move |e| {
                    if e.key() == Key::Enter {
                        add_now(());
                    }
                },
            }
            button {
                class: "btn primary small",
                disabled: !can_add,
                onclick: move |_| add_now(()),
                {t(lang, "Thêm", "Add")}
            }
        }
    }
}

#[component]
fn SystemPanel(
    ui: Ui,
    cfg: window_state::ShellSettings,
    groups: Vec<crate::ui::features::FeatureGroup>,
) -> Element {
    let lang = ui.lang();
    let me_name = ui.me.read().name.clone();
    let disp = crate::display_info();
    let disp_text = if disp.model.is_empty() {
        format!("{}Hz · @{}x", disp.hz, disp.scale)
    } else {
        format!("{} · {}Hz", disp.model, disp.hz)
    };
    let account_label = if me_name.is_empty() {
        t(lang, "Đã kết nối Zalo", "Connected to Zalo").to_string()
    } else {
        me_name
    };
    let total_feats: usize = groups.iter().map(|g| g.rows.len()).sum();
    let ready_feats: usize = groups
        .iter()
        .flat_map(|g| g.rows.iter())
        .filter(|r| r.status == crate::ui::features::FeatStatus::Ready)
        .count();
    let feat_summary = if lang.is_en() {
        format!("{ready_feats}/{total_feats} ready")
    } else {
        format!("{ready_feats}/{total_feats} hoạt động")
    };
    rsx! {
        div { class: "set-card",
            Logo { size: 34, class: "logo-img".to_string() }
            div { class: "set-card-meta",
                div { class: "set-card-name", "Zalux" }
                div { class: "muted tiny set-card-sub", "{account_label} · {disp_text}" }
            }
            span { class: "settings-badge", "v{env!(\"CARGO_PKG_VERSION\")}" }
        }

        div {
            class: "za-row-card",
            onclick: move |_| set_shell_flag(ui, "autostart", !cfg.autostart),
            span { class: "za-row-ico sm", Icon { name: "zap".to_string(), size: 15 } }
            div { class: "za-row-meta",
                div { class: "za-row-title", {t(lang, "Tự khởi động cùng hệ thống", "Start automatically on login")} }
                div { class: "za-row-desc", {t(lang, "Tự mở Zalux khi bạn đăng nhập máy tính", "Launch Zalux automatically when you sign in")} }
            }
            StudioSwitch {
                checked: cfg.autostart,
                on_toggle: move |v| set_shell_flag(ui, "autostart", v),
            }
        }

        div { class: "za-sec-row",
            span { class: "za-sec-title", {t(lang, "Trạng thái tính năng", "Feature status")} }
            span { class: "za-feat-summary", "{feat_summary}" }
        }

        div { class: "za-feat-scroll",
            div { class: "za-feat-wrap",
                for g in groups {
                    div { class: "feature-group", key: "{g.title}",
                        div { class: "feature-group-head",
                            Icon { name: g.icon.to_string(), size: 13 }
                            span { "{g.title}" }
                        }
                        for r in g.rows {
                            div { class: "feature-row", key: "{r.label}",
                                div { class: "feature-meta",
                                    div { class: "feature-label", "{r.label}" }
                                    div { class: "feature-detail muted tiny", "{r.detail}" }
                                }
                                span { class: r.status.css(), "{r.status.label_lang(lang)}" }
                            }
                        }
                    }
                }
            }
        }

        div { class: "za-shortcuts-note muted tiny",
            {t(lang, "Phím tắt: Ctrl+Shift+P Cài đặt · Ctrl+K Tìm hội thoại · Ctrl+V Dán ảnh/tệp", "Shortcuts: Ctrl+Shift+P Settings · Ctrl+K Search chats · Ctrl+V Paste media")}
        }
    }
}

#[component]
pub fn Sync(ui: Ui) -> Element {
    let lang = ui.lang();
    let msg = ui.sync_msg.read().clone();
    let prog = ui.sync_progress.read().clone();
    let step_idx = if prog.done && prog.error.is_none() {
        3
    } else if prog.phase == "message" || prog.status_code == 5 || prog.messages > 0 {
        2
    } else if prog.status_code == 4 || (prog.running && prog.phase == "conversation") {
        1
    } else {
        0
    };
    let show_bar = prog.running || (prog.done && prog.error.is_none() && prog.percent > 0);
    let progress_meta = if prog.messages > 0 {
        if lang.is_en() {
            format!("{} messages · {} chats", prog.messages, prog.conversations)
        } else {
            format!("{} tin nhắn · {} hội thoại", prog.messages, prog.conversations)
        }
    } else if prog.conversations > 0 {
        if lang.is_en() {
            format!("{} chats", prog.conversations)
        } else {
            format!("{} hội thoại", prog.conversations)
        }
    } else if prog.running {
        t(lang, "Đang chờ điện thoại gửi dữ liệu…", "Waiting for phone to send data…").to_string()
    } else {
        t(lang, "Hoàn tất", "Completed").to_string()
    };
    rsx! {
        Modal {
            title: t(lang, "Đồng bộ tin nhắn", "Sync messages").to_string(),
            on_close: move |_| {
                let mut ui = ui;
                ui.sync_open.set(false);
            },
            p { class: "muted small",
                {t(lang, "Mở Zalo trên điện thoại và bấm Đồng ý khi được hỏi. Toàn bộ dữ liệu sẽ đồng bộ liên tục trong một phiên duy nhất.", "Open Zalo on your phone and tap Confirm when prompted. All data will sync continuously in a single session.")}
            }
            if show_bar {
                div { class: "sync-progress-box",
                    div { class: "sync-steps",
                        span { class: if step_idx >= 1 { "sync-step done" } else { "sync-step active" }, {t(lang, "1. Xác nhận", "1. Confirm")} }
                        span { class: if step_idx >= 2 { "sync-step done" } else if step_idx == 1 { "sync-step active" } else { "sync-step" }, {t(lang, "2. Chuẩn bị", "2. Prepare")} }
                        span { class: if step_idx >= 3 { "sync-step done" } else if step_idx == 2 { "sync-step active" } else { "sync-step" }, {t(lang, "3. Đang tải tin", "3. Downloading")} }
                    }
                    div { class: "sync-bar-track",
                        div {
                            class: if prog.running { "sync-bar-fill active" } else { "sync-bar-fill done" },
                            style: "width:{prog.percent}%",
                        }
                    }
                    div { class: "sync-bar-meta",
                        span { "{prog.percent}%" }
                        span { "{progress_meta}" }
                    }
                }
            }
            div { class: "sync-status",
                if msg.is_empty() {
                    {t(lang, "Sẵn sàng đồng bộ", "Ready to sync")}
                } else {
                    "{msg}"
                }
            }
            div { class: "modal-actions",
                button {
                    class: "btn primary small",
                    disabled: prog.running,
                    onclick: move |_| crate::sync_start_now(ui),
                    if prog.running {
                        {t(lang, "Đang đồng bộ…", "Syncing…")}
                    } else {
                        {t(lang, "Bắt đầu đồng bộ", "Start sync")}
                    }
                }
                if prog.running {
                    button {
                        class: "btn ghost small",
                        onclick: move |_| crate::sync_cancel_now(ui),
                        {t(lang, "Huỷ đồng bộ", "Cancel sync")}
                    }
                } else {
                    button {
                        class: "btn ghost small",
                        title: t(lang, "Xoá mốc đồng bộ cũ và tải lại toàn bộ lịch sử từ điện thoại", "Clear sync watermarks and re-sync full history"),
                        onclick: move |_| crate::sync_start_full_now(ui),
                        {t(lang, "Đồng bộ lại toàn bộ", "Full resync")}
                    }
                }
                button {
                    class: "btn ghost small",
                    onclick: move |_| {
                        let mut ui = ui;
                        ui.sync_open.set(false);
                    },
                    if prog.running {
                        {t(lang, "Chạy nền", "Run in background")}
                    } else {
                        {t(lang, "Đóng", "Close")}
                    }
                }
            }
        }
    }
}
