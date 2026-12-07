//! Overlay gọn nhẹ trong cửa sổ chat chính cho cuộc gọi 1-1 & cuộc gọi nhóm:
//! - **Cuộc gọi đến (Incoming)** khi cửa sổ chính đang focus: hiển thị thẻ xanh Zalux
//!   kèm hover Quick-Reply (khi ở nền đã có cửa sổ nổi GTK3 native `call_window.rs`).
//! - **Cuộc gọi đang diễn ra**: toàn bộ màn hình video/nhóm đã tách sang cửa sổ OS độc lập
//!   120Hz ([`crate::ui::active_call_window`]). Cửa sổ chat chính chỉ hiển thị **Floating CallPill**
//!   siêu nhẹ (không video, không blur, 0 VDOM lag) để vừa chat vừa theo dõi thời lượng, tắt/bật
//!   micro, kết thúc, hoặc bấm đưa cửa sổ Call lên trước.

use dioxus::prelude::*;
use std::time::Duration;

use crate::i18n::t;
use crate::ui::common::{now_ms, Avatar, Icon};
use crate::Ui;

fn fmt_elapsed(started_ms: i64, now: i64) -> String {
    if started_ms <= 0 {
        return String::new();
    }
    let elapsed = ((now - started_ms).max(0) / 1000) as u64;
    format!("{:02}:{:02}", elapsed / 60, elapsed % 60)
}

#[component]
pub fn CallOverlay(ui: Ui) -> Element {
    let mut now = use_signal(now_ms);
    let mut show_qr = use_signal(|| false);
    let mut qr_leave_gen = use_signal(|| 0u64);

    use_future(move || async move {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            now.set(now_ms());
        }
    });

    let lang = ui.lang();
    let Some(call) = ui.call_state.read().clone() else {
        return rsx! {};
    };
    let duration = fmt_elapsed(call.started_ms, *now.read());
    let incoming = call.state == "incoming";
    let ended = call.state == "ended" || call.state == "incoming-ended";
    let state_text = match call.state.as_str() {
        "calling" => t(lang, "Đang gọi…", "Calling…"),
        "incoming" => {
            if call.video {
                t(lang, "Cuộc gọi video đến", "Incoming video call")
            } else {
                t(lang, "Cuộc gọi thoại đến", "Incoming voice call")
            }
        }
        "connecting" => t(lang, "Đang kết nối…", "Connecting…"),
        "connected" => t(lang, "Đang gọi", "In call"),
        "ended" => t(lang, "Cuộc gọi đã kết thúc", "Call ended"),
        "incoming-ended" => t(lang, "Đã từ chối", "Declined"),
        other => other,
    };

    if ended {
        return rsx! {};
    }

    // --- Giao diện Cuộc gọi đến trong cửa sổ chính (khi không dùng popup GTK ngoài) ---
    if incoming {
        if crate::ui::call_window::is_open() {
            return rsx! {};
        }
        let cfg = ui.shell_settings.read().clone();
        let qr_enabled = cfg.quick_reply_enabled && !cfg.quick_replies.is_empty();
        let qr_open = *show_qr.read() && qr_enabled;
        let replies = cfg.quick_replies.clone();

        return rsx! {
            div { class: "call-overlay floating",
                div {
                    class: if qr_open { "incoming-card qr-open" } else { "incoming-card" },
                    "data-drag-box": "call-incoming",
                    div { class: "incoming-bg", aria_hidden: "true",
                        div { class: "incoming-glow" }
                    }

                    div {
                        class: "incoming-top",
                        "data-drag-handle": "call-incoming",
                        title: t(lang, "Kéo để di chuyển", "Drag to move"),
                        span { class: "incoming-badge",
                            if call.video { Icon { name: "video".to_string(), size: 13 } }
                            else { Icon { name: "phone".to_string(), size: 13 } }
                            span { "{state_text}" }
                        }
                        button {
                            class: "incoming-close",
                            title: t(lang, "Từ chối", "Decline"),
                            onclick: move |_| {
                                show_qr.set(false);
                                crate::call_decline(ui);
                            },
                            Icon { name: "close".to_string(), size: 15 }
                        }
                    }

                    div { class: "incoming-caller",
                        div { class: "call-halo ringing",
                            Avatar { src: call.avatar.clone(), name: call.name.clone(), size: 84, group: false }
                        }
                        div { class: "incoming-name", "{call.name}" }
                        div { class: "incoming-sub", {t(lang, "Đang đổ chuông…", "Ringing…")} }
                    }

                    div { class: "incoming-actions",
                        if call.video {
                            div { class: "call-ctrl-col",
                                button {
                                    class: "call-circle soft",
                                    title: t(lang, "Nhận cuộc gọi không bật camera", "Answer without camera"),
                                    onclick: move |_| {
                                        show_qr.set(false);
                                        crate::call_accept_opts(ui, true);
                                    },
                                    Icon { name: "video-off".to_string(), size: 22 }
                                }
                                span { class: "call-ctrl-lbl", {t(lang, "Không mở camera", "No camera")} }
                            }
                        }
                        div { class: "call-ctrl-col",
                            button {
                                class: "call-circle accept",
                                title: if call.video {
                                    t(lang, "Trả lời video", "Answer video")
                                } else {
                                    t(lang, "Nghe máy", "Answer")
                                },
                                onclick: move |_| {
                                    show_qr.set(false);
                                    crate::call_accept(ui);
                                },
                                Icon { name: if call.video { "video".to_string() } else { "phone".to_string() }, size: 22 }
                            }
                            span {
                                class: "call-ctrl-lbl",
                                {if call.video {
                                    t(lang, "Trả lời video", "Answer video")
                                } else {
                                    t(lang, "Trả lời", "Answer")
                                }}
                            }
                        }

                        div {
                            class: "call-ctrl-col reject-wrap",
                            onmouseenter: move |_| {
                                if qr_enabled {
                                    let next = qr_leave_gen.read().wrapping_add(1);
                                    qr_leave_gen.set(next);
                                    show_qr.set(true);
                                }
                            },
                            onmouseleave: move |_| {
                                if qr_enabled {
                                    let g = qr_leave_gen.read().wrapping_add(1);
                                    qr_leave_gen.set(g);
                                    spawn(async move {
                                        tokio::time::sleep(Duration::from_millis(180)).await;
                                        if *qr_leave_gen.read() == g {
                                            show_qr.set(false);
                                        }
                                    });
                                }
                            },

                            if qr_enabled {
                                div {
                                    class: if qr_open { "qr-popover is-open" } else { "qr-popover" },
                                    role: "menu",
                                    aria_label: t(lang, "Từ chối và gửi tin nhắn nhanh", "Decline and send quick reply"),
                                    div { class: "qr-pop-head",
                                        Icon { name: "message".to_string(), size: 13 }
                                        span { {t(lang, "Từ chối & gửi tin nhắn nhanh", "Decline & send quick reply")} }
                                    }
                                    div { class: "qr-pop-list",
                                        for (i, msg) in replies.iter().enumerate() {
                                            button {
                                                key: "inc-qr-{i}",
                                                class: "qr-pop-item",
                                                style: "--stagger-idx:{i}",
                                                r#type: "button",
                                                onclick: {
                                                    let m = msg.clone();
                                                    move |_| {
                                                        show_qr.set(false);
                                                        crate::call_decline_with_reply(ui, m.clone());
                                                    }
                                                },
                                                span { class: "qr-pop-text", "{msg}" }
                                                span { class: "qr-pop-send", Icon { name: "send".to_string(), size: 13 } }
                                            }
                                        }
                                    }
                                }
                            }

                            button {
                                class: "call-circle end",
                                title: if qr_enabled {
                                    t(lang, "Từ chối (Rê chuột để nhắn nhanh)", "Decline (Hover for quick reply)")
                                } else {
                                    t(lang, "Từ chối cuộc gọi", "Decline call")
                                },
                                onclick: move |_| {
                                    show_qr.set(false);
                                    crate::call_decline(ui);
                                },
                                Icon { name: "phone-off".to_string(), size: 22 }
                            }
                            span { class: "call-ctrl-lbl", {t(lang, "Từ chối", "Decline")} }
                        }
                    }
                }
            }
        };
    }

    // --- Cuộc gọi 1:1 đang chạy trong cửa sổ OS độc lập → Tab neo mép phải (ăn 1 nửa vào mép, hover bung ra, kéo lên/xuống) ---
    rsx! {
        div {
            class: "call-pill edge-dock",
            "data-edge-pill": "call-pill",
            title: t(
                lang,
                "Rê chuột để mở rộng · Kéo lên/xuống dọc mép phải · Bấm để quay lại cuộc gọi",
                "Hover to expand · Drag up/down along right edge · Click to return to call",
            ),
            div { class: "call-pill-grip", aria_hidden: "true", span {} span {} span {} }
            button {
                class: "call-pill-main",
                r#type: "button",
                title: t(lang, "Mở lại cửa sổ cuộc gọi", "Focus call window"),
                onclick: move |_| crate::ui::active_call_window::focus_window(),
                div { class: "call-pill-av",
                    Avatar { src: call.avatar.clone(), name: call.name.clone(), size: 32, group: false }
                    span { class: "call-pill-dot" }
                }
                div { class: "call-pill-meta",
                    div { class: "call-pill-name", "{call.name}" }
                    div { class: "call-pill-sub",
                        "{state_text}"
                        if !duration.is_empty() { " · {duration}" }
                    }
                }
            }
            button {
                class: if call.muted { "call-pill-btn off" } else { "call-pill-btn" },
                r#type: "button",
                "data-no-drag": "1",
                title: if call.muted {
                    t(lang, "Bật micro", "Unmute microphone")
                } else {
                    t(lang, "Tắt micro", "Mute microphone")
                },
                onclick: move |_| crate::call_toggle_mute(ui),
                Icon { name: if call.muted { "mic-off".to_string() } else { "mic".to_string() }, size: 15 }
            }
            button {
                class: "call-pill-btn end",
                r#type: "button",
                "data-no-drag": "1",
                title: t(lang, "Kết thúc cuộc gọi", "End call"),
                onclick: move |_| crate::call_hangup(ui),
                Icon { name: "phone-off".to_string(), size: 16 }
            }
        }
    }
}

/// Mời thành viên nhóm vào phòng gọi nhóm hiện tại (12435).
/// Modal chọn thành viên để bắt đầu cuộc gọi nhóm (thoại/video) — đối chiếu
/// Zalo PC: bấm gọi nhóm → hiện danh sách thành viên nhóm để chọn rồi gọi.
#[derive(dioxus::prelude::Props, Clone, PartialEq)]
pub struct GroupCallInviteModalProps {
    pub ui: Ui,
}

#[derive(dioxus::prelude::Props, Clone, PartialEq)]
pub struct GroupCallPickModalProps {
    pub ui: Ui,
}

pub fn GroupCallPickModal(props: GroupCallPickModalProps) -> Element {
    let ui = props.ui;
    let info = ui.group_info.read().clone();
    let my_uid = ui.my_uid.read().clone();
    let members: Vec<_> = info
        .members
        .iter()
        .filter(|m| !m.uid.trim().is_empty() && m.uid != my_uid)
        .cloned()
        .collect();
    let query = use_signal(String::new);
    let mut picked = use_signal(std::collections::HashSet::<String>::new);
    let mut auto_selected_gid = use_signal(String::new);
    let mut busy = use_signal(|| false);

    // Mặc định chọn sẵn các thành viên khác (tối đa 7 người) ngay khi danh sách nhóm nạp xong.
    use_effect(move || {
        let info = ui.group_info.read().clone();
        let my_uid = ui.my_uid.read().clone();
        let gid = info.id.clone();
        let others: Vec<String> = info
            .members
            .iter()
            .filter(|m| !m.uid.trim().is_empty() && m.uid != my_uid)
            .take(7)
            .map(|m| m.uid.clone())
            .collect();
        if !others.is_empty() && *auto_selected_gid.peek() != gid {
            auto_selected_gid.set(gid);
            picked.set(others.into_iter().collect());
        }
    });

    let lang = ui.lang();
    let q = query.read().to_lowercase();
    let title = if info.name.is_empty() {
        t(lang, "Gọi nhóm", "Group call").to_string()
    } else {
        format!("{} {}", t(lang, "Gọi nhóm", "Group call"), info.name)
    };

    rsx! {
        crate::ui::common::Modal {
            title,
            on_close: {
                let mut ui = ui;
                move |_| ui.group_call_pick_open.set(false)
            },
            div { class: "poll-form",
                input {
                    class: "input small",
                    placeholder: t(lang, "Tìm thành viên…", "Search members…"),
                    value: query.read().clone(),
                    oninput: {
                        let mut q = query;
                        move |e| q.set(e.value())
                    },
                }
                if members.is_empty() {
                    div { class: "muted tiny", {t(lang, "Đang tải danh sách thành viên nhóm…", "Loading group members…")} }
                } else {
                    for m in members
                        .iter()
                        .filter(|m| q.is_empty() || m.name.to_lowercase().contains(&q))
                    {
                        {
                            let uid = m.uid.clone();
                            let sel = picked.read().contains(&uid);
                            rsx! {
                                label { class: "check-row", key: "gcp-{uid}",
                                    input {
                                        r#type: "checkbox",
                                        checked: sel,
                                        onchange: {
                                            let uid = uid.clone();
                                            move |e| {
                                                let mut set = picked.read().clone();
                                                if e.checked() {
                                                    set.insert(uid.clone());
                                                } else {
                                                    set.remove(&uid);
                                                }
                                                picked.set(set);
                                            }
                                        },
                                    }
                                    Avatar { src: m.avatar.clone(), name: m.name.clone(), size: 24, group: false, oa: false }
                                    span { "{m.name}" }
                                }
                            }
                        }
                    }
                }
            }
            div { class: "modal-actions",
                button {
                    class: "btn ghost",
                    onclick: {
                        let mut ui = ui;
                        move |_| ui.group_call_pick_open.set(false)
                    },
                    {t(lang, "Huỷ", "Cancel")}
                }
                button {
                    class: "btn primary",
                    disabled: *busy.read() || picked.read().is_empty(),
                    onclick: {
                        let mut ui = ui;
                        move |_| {
                            let ids: Vec<String> = picked.peek().iter().cloned().collect();
                            ui.group_call_pick_open.set(false);
                            crate::start_group_call_from_pick(ui, true, ids);
                        }
                    },
                    Icon { name: "video".to_string(), size: 14 }
                    {t(lang, "Gọi video", "Video call")}
                }
            }
        }
    }
}

pub fn GroupCallInviteModal(props: GroupCallInviteModalProps) -> Element {
    let ui = props.ui;
    let lang = ui.lang();
    let members = ui.group_info.read().clone().members;
    let in_call: std::collections::HashSet<String> = ui
        .group_call
        .read()
        .as_ref()
        .map(|g| g.members.iter().map(|m| m.id.clone()).collect())
        .unwrap_or_default();
    let mut picked = use_signal(std::collections::HashSet::<String>::new);
    let mut busy = use_signal(|| false);
    let options: Vec<_> = members
        .into_iter()
        .filter(|m| !in_call.contains(&m.uid) && !in_call.contains(&m.global))
        .collect();

    rsx! {
        crate::ui::common::Modal {
            title: t(lang, "Mời vào cuộc gọi nhóm", "Invite to group call").to_string(),
            on_close: {
                let mut ui = ui;
                move |_| ui.group_call_invite_open.set(false)
            },
            div { class: "poll-form",
                if options.is_empty() {
                    div { class: "muted tiny", {t(lang, "Tất cả thành viên đã ở trong cuộc gọi.", "All members are already in the call.")} }
                } else {
                    for m in options.iter() {
                        label { class: "check-row", key: "gci-{m.uid}",
                            input {
                                r#type: "checkbox",
                                checked: picked.read().contains(&m.uid),
                                onchange: {
                                    let uid = m.uid.clone();
                                    let mut p = picked;
                                    move |e| {
                                        let mut set = p.read().clone();
                                        if e.checked() { set.insert(uid.clone()); } else { set.remove(&uid); }
                                        p.set(set);
                                    }
                                },
                            }
                            Avatar { src: m.avatar.clone(), name: m.name.clone(), size: 24, group: false, oa: false }
                            span { "{m.name}" }
                        }
                    }
                }
            }
            div { class: "modal-actions",
                button {
                    class: "btn ghost",
                    onclick: {
                        let mut ui = ui;
                        move |_| ui.group_call_invite_open.set(false)
                    },
                    {t(lang, "Huỷ", "Cancel")}
                }
                button {
                    class: "btn primary",
                    disabled: *busy.read() || picked.read().is_empty(),
                    onclick: {
                        let mut ui = ui;
                        move |_| {
                            let ids: Vec<String> = picked.peek().iter().cloned().collect();
                            if ids.is_empty() {
                                return;
                            }
                            busy.set(true);
                            ui.group_call_invite_open.set(false);
                            crate::group_invite_call_members(ui, ids);
                        }
                    },
                    {t(lang, "Mời vào cuộc gọi", "Invite to call")}
                }
            }
        }
    }
}

#[component]
pub fn GroupCallOverlay(ui: Ui) -> Element {
    let mut now = use_signal(now_ms);

    use_future(move || async move {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            now.set(now_ms());
        }
    });

    let lang = ui.lang();
    let Some(g) = ui.group_call.read().clone() else {
        return rsx! {};
    };
    let duration = fmt_elapsed(g.started_ms, *now.read());
    let incoming = g.incoming();
    let ended = g.state == "ended" || g.state == "incoming-ended";
    if ended {
        return rsx! {};
    }

    let active_count = g
        .members
        .iter()
        .filter(|m| m.me || !matches!(m.call_state, 0 | 4))
        .count()
        .max(g.count.max(0) as usize);

    if incoming {
        if crate::ui::call_window::is_open() {
            return rsx! {};
        }
        let incoming_sub = if active_count > 0 {
            if lang.is_en() {
                if active_count == 1 {
                    "1 person in the call".to_string()
                } else {
                    format!("{active_count} people in the call")
                }
            } else {
                format!("{active_count} người đang trong cuộc gọi")
            }
        } else {
            t(lang, "Đang đổ chuông…", "Ringing…").to_string()
        };
        return rsx! {
            div { class: "call-overlay floating",
                div {
                    class: "incoming-card",
                    "data-drag-box": "gcall-incoming",
                    div { class: "incoming-bg", aria_hidden: "true",
                        div { class: "incoming-glow" }
                    }
                    div {
                        class: "incoming-top",
                        "data-drag-handle": "gcall-incoming",
                        span { class: "incoming-badge",
                            Icon { name: if g.video { "video".to_string() } else { "phone".to_string() }, size: 13 }
                            span {
                                {if g.video {
                                    t(lang, "Cuộc gọi video nhóm đến", "Incoming group video call")
                                } else {
                                    t(lang, "Cuộc gọi nhóm đến", "Incoming group call")
                                }}
                            }
                        }
                        button {
                            class: "incoming-close",
                            title: t(lang, "Từ chối", "Decline"),
                            onclick: move |_| crate::group_decline(ui),
                            Icon { name: "close".to_string(), size: 15 }
                        }
                    }
                    div { class: "incoming-caller",
                        div { class: "call-halo ringing",
                            Avatar { src: g.avatar.clone(), name: g.name.clone(), size: 84, group: true }
                        }
                        div { class: "incoming-name", "{g.name}" }
                        div { class: "incoming-sub", "{incoming_sub}" }
                    }
                    div { class: "incoming-actions",
                        div { class: "call-ctrl-col",
                            button {
                                class: "call-circle accept",
                                title: t(lang, "Tham gia cuộc gọi nhóm", "Join group call"),
                                onclick: move |_| crate::group_accept(ui),
                                Icon { name: if g.video { "video".to_string() } else { "phone".to_string() }, size: 22 }
                            }
                            span { class: "call-ctrl-lbl", {t(lang, "Tham gia", "Join")} }
                        }
                        div { class: "call-ctrl-col",
                            button {
                                class: "call-circle end",
                                title: t(lang, "Từ chối", "Decline"),
                                onclick: move |_| crate::group_decline(ui),
                                Icon { name: "phone-off".to_string(), size: 22 }
                            }
                            span { class: "call-ctrl-lbl", {t(lang, "Từ chối", "Decline")} }
                        }
                    }
                }
            }
        };
    }

    let pill_sub = if active_count > 0 {
        if lang.is_en() {
            if active_count == 1 {
                "1 participant".to_string()
            } else {
                format!("{active_count} participants")
            }
        } else {
            format!("{active_count} người")
        }
    } else {
        t(lang, "Cuộc gọi nhóm", "Group call").to_string()
    };

    // --- Cuộc gọi nhóm đang chạy trong cửa sổ OS độc lập → Tab neo mép phải ---
    rsx! {
        div {
            class: "call-pill edge-dock",
            "data-edge-pill": "gcall-pill",
            title: t(
                lang,
                "Rê chuột để mở rộng · Kéo lên/xuống dọc mép phải · Bấm để quay lại cuộc gọi nhóm",
                "Hover to expand · Drag up/down along right edge · Click to return to group call",
            ),
            div { class: "call-pill-grip", aria_hidden: "true", span {} span {} span {} }
            button {
                class: "call-pill-main",
                r#type: "button",
                title: t(lang, "Mở lại cửa sổ gọi nhóm", "Focus group call window"),
                onclick: move |_| crate::ui::active_call_window::focus_window(),
                div { class: "call-pill-av",
                    Avatar { src: g.avatar.clone(), name: g.name.clone(), size: 32, group: true }
                    span { class: "call-pill-dot" }
                }
                div { class: "call-pill-meta",
                    div { class: "call-pill-name", "{g.name}" }
                    div { class: "call-pill-sub",
                        "{pill_sub}"
                        if !duration.is_empty() { " · {duration}" }
                    }
                }
            }
            button {
                class: "call-pill-btn",
                r#type: "button",
                "data-no-drag": "1",
                title: t(lang, "Mời thêm thành viên vào cuộc gọi", "Invite more members to the call"),
                onclick: {
                    let mut ui = ui;
                    move |_| {
                        ui.group_call_invite_open.set(true);
                        crate::load_info_now(ui);
                    }
                },
                Icon { name: "add-member".to_string(), size: 15 }
            }
            button {
                class: if g.muted { "call-pill-btn off" } else { "call-pill-btn" },
                r#type: "button",
                "data-no-drag": "1",
                title: if g.muted {
                    t(lang, "Bật micro", "Unmute microphone")
                } else {
                    t(lang, "Tắt micro", "Mute microphone")
                },
                onclick: move |_| crate::group_toggle_mute(ui),
                Icon { name: if g.muted { "mic-off".to_string() } else { "mic".to_string() }, size: 15 }
            }
            button {
                class: "call-pill-btn end",
                r#type: "button",
                "data-no-drag": "1",
                title: t(lang, "Rời cuộc gọi nhóm", "Leave group call"),
                onclick: move |_| crate::group_hangup(ui),
                Icon { name: "phone-off".to_string(), size: 16 }
            }
        }
    }
}
