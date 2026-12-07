//! Rail dọc 64px: avatar, hàng tab Tin nhắn/Bạn bè/Thông báo/Cloud/Thùng rác/
//! Tiện ích, spacer, reload + settings. Port mở rộng từ
//! `Zalo Linux/src/lib/components/shell/Rail.svelte` (bộ tab Zalo PC).

use dioxus::prelude::*;

use crate::api;
use crate::i18n::{t, Lang};
use crate::ui::common::Icon;
use crate::Ui;

/// Tab rail gọn gàng, không dư thừa: Tin nhắn · Bạn bè · Thông báo · Thùng rác.
/// (Mọi nhắc hẹn, lời mời kết bạn, cuộc gọi nhỡ & hoạt động nhóm hợp nhất vào Thông báo.)
pub const RAIL_TABS: &[(usize, &str, &str)] = &[
    (0, "Tin nhắn", "chat"),
    (1, "Bạn bè", "user-plus"),
    (2, "Thông báo", "bell"),
    (4, "Thùng rác", "trash"),
];

fn rail_tab_label(tab: usize, lang: Lang, fallback: &'static str) -> &'static str {
    match tab {
        0 => t(lang, "Tin nhắn", "Messages"),
        1 => t(lang, "Bạn bè", "Contacts"),
        2 => t(lang, "Thông báo", "Notifications"),
        4 => t(lang, "Thùng rác", "Trash"),
        _ => fallback,
    }
}

#[component]
pub fn Rail(ui: Ui) -> Element {
    let lang = ui.lang();
    let total_unread: i64 = ui
        .threads
        .read()
        .iter()
        .filter(|t| !t.hidden && !t.muted)
        .map(|t| t.unread.max(0))
        .sum();
    // Badge Thùng rác: chỉ tin nhắn đã chuyển vào thùng rác (hội thoại ẩn
    // không liên quan thùng rác nữa).
    let trash_count = ui
        .hidden_msgs_cache
        .read()
        .iter()
        .filter(|x| x.trashed)
        .count();
    let seen_ts = *ui.notifs_seen_ts.read();
    let incoming_friend_cnt = ui
        .incoming_reqs
        .read()
        .iter()
        .filter(|r| r.incoming)
        .count();
    let unseen_notifs = ui
        .notifications
        .read()
        .iter()
        .filter(|n| {
            n.kind == "friend_req"
                || (seen_ts > 0 && n.ts > seen_ts)
                || (seen_ts == 0 && (n.missed || n.kind == "unread"))
        })
        .count()
        .max(incoming_friend_cnt);
    // Avatar chính mình: profile thật từ `me-v2` (đúng người, nạp sau login/
    // restore), fallback ảnh QR login nếu me chưa kịp nạp. Hết hạn → rỗng.
    let me = ui.me.read().clone();
    let qr_avatar = ui.qr_avatar.read().clone();
    let avatar = if me.avatar.is_empty() { qr_avatar } else { me.avatar.clone() };
    let name = me.name.clone();
    // Chữ cái fallback theo tên thật; KHÔNG rút chữ số cuối từ "uid <id>".
    let initial = crate::ui::common::initial_of(if name.is_empty() { "Zalux" } else { &name });
    let mut img_failed = use_signal(|| false);
    use_effect(move || {
        let _ = ui.me.read().clone();
        let _ = ui.qr_avatar.read().clone();
        img_failed.set(false);
    });
    let show_img = !avatar.is_empty() && !*img_failed.read();
    let current = *ui.rail_tab.read();

    rsx! {
        nav { class: "rail",
            button {
                class: "rail-me",
                title: if name.is_empty() { "Zalux".to_string() } else { name.clone() },
                aria_label: t(lang, "Trang cá nhân", "Profile"),
                onclick: move |_| {
                    // Self card: chỉ dữ liệu thật (me-v2), không bịa.
                    crate::open_person_card(
                        ui,
                        api::GroupMember {
                            uid: ui.my_uid.read().clone(),
                            name: name.clone(),
                            avatar: avatar.clone(),
                            ..Default::default()
                        },
                    );
                },
                if show_img {
                    img {
                        class: "rail-avatar",
                        src: "{avatar}",
                        alt: "Zalux",
                        draggable: "false",
                        onerror: move |_| img_failed.set(true),
                    }
                } else {
                    span { class: "rail-me-fb on", "{initial}" }
                }
                span { class: "rail-online", title: t(lang, "Đang hoạt động", "Online") }
            }

            for (tab, fallback_title, icon) in RAIL_TABS.iter() {
                {
                    let title = rail_tab_label(*tab, lang, fallback_title);
                    rsx! {
                        button {
                            key: "{tab}",
                            class: if current == *tab { "rail-btn active" } else { "rail-btn" },
                            title: "{title}",
                            aria_label: "{title}",
                            aria_pressed: current == *tab,
                            onclick: move |_| {
                                let mut ui = ui;
                                ui.rail_tab.set(*tab);
                                ui.chat_menu.set(false);
                                ui.show_info.set(false);
                            },
                            Icon { name: icon.to_string(), size: 20 }
                            if *tab == 0 && total_unread > 0 {
                                span { class: "rail-dot",
                                    if total_unread > 99 { "99+" } else { "{total_unread}" }
                                }
                            }
                            if *tab == 2 && unseen_notifs > 0 {
                                span { class: "rail-dot",
                                    if unseen_notifs > 99 { "99+" } else { "{unseen_notifs}" }
                                }
                            }
                            if *tab == 4 && trash_count > 0 {
                                span { class: "rail-sub", "{trash_count}" }
                            }
                        }
                    }
                }
            }

            div { class: "rail-spacer" }

            button {
                class: if *ui.settings_open.read() { "rail-btn studio active" } else { "rail-btn studio" },
                title: t(lang, "Thiết lập Zalux (Ctrl+Shift+P)", "Zalux Settings (Ctrl+Shift+P)"),
                aria_label: t(lang, "Thiết lập Zalux", "Zalux Settings"),
                onclick: move |_| {
                    let mut ui = ui;
                    ui.settings_open.set(true);
                },
                Icon { name: "settings".to_string(), size: 19 }
            }
        }
    }
}
