//! Khung hội thoại: header, banner ghim, danh sách tin đã gom nhóm, popover,
//! composer + neo đáy ổn định. Layout port từ MessageList/MessageItem Svelte.

use dioxus::prelude::*;

use crate::api;
use crate::i18n::{t, tr, Lang};
use crate::ui::bubbles::{
    active_upload, decor_class_of, parse_bank_syntax, poll_of, quote_of, BankBubble, CallBubble,
    ContactBubble, FileBubble, LinkBubble, LocationBubble, MediaBubble, PhotoGroupBubble,
    PollBubble, QuoteBubble, SenderAvatar, SystemNote, Tick, VoiceBubble,
};
use crate::ui::common::{
    clock, day_label, now_ms, presence_text, split_mentions, Avatar, EmojiText, GroupAvatar, Icon,
    Img, Logo, MentionSegment, ReactGlyph, SkeletonRows,
};
use crate::ui::rich::RichCard;
use crate::ui::rows::{build_rows, Row};
use crate::Ui;

/// 6 cảm xúc Zalo cho thanh nhanh (mã thô, nhãn, glyph sprite).
#[allow(dead_code)]
pub const QUICK_REACTIONS: &[(&str, &str)] = &[
    ("/-heart", "Thả tim"),
    ("/-strong", "Thả like"),
    (":>", "Haha"),
    (":o", "Wow"),
    (":-(( ", "Buồn"),
    (":-h", "Phẫn nộ"),
];

/// 30 phút — mốc chèn divider giờ (như Zalo Web).
const TIME_HINT: &str = "Xuống tin mới nhất";

/// Tin sticker mới gửi/nhận trong ~15 giây gần nhất tự chạy animation 2 nhịp rồi đứng;
/// tin lịch sử cũ đứng yên (hover chuột vào sẽ chạy lại 2 nhịp).
fn is_fresh_sticker_ts(ts_ms: i64) -> bool {
    if ts_ms <= 0 {
        return false;
    }
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    now_ms >= ts_ms && now_ms - ts_ms <= 15_000
}

#[component]
pub fn ChatPane(ui: Ui) -> Element {
    let lang = ui.lang();
    // Khung `#msgs` dùng `flex-direction: column-reverse` nên `scrollTop = 0` luôn nằm ngay
    // tại đáy hội thoại từ frame đầu tiên (0 flicker, 0 nhảy khi ảnh/card giải mã).
    // `scroll_seq` chỉ cần đưa `scrollTop = 0` khi người dùng gửi tin mới hoặc bấm nút xuống cuối.
    use_effect(move || {
        let seq = *ui.scroll_seq.read();
        if seq == 0 {
            return;
        }
        let _ = document::eval(
            "(()=>{const el=document.getElementById('msgs');if(!el)return;el.scrollTop=0;requestAnimationFrame(()=>{el.scrollTop=0;});})()",
        );
    });

    let Some(tid) = ui.active.read().clone() else {
        return rsx! {
            section { class: "chat empty-pane",
                div { class: "empty-hero",
                    Logo { size: 56, class: "empty-logo".to_string() }
                    h2 { "{t(lang, \"Chọn một hội thoại\", \"Select a conversation\")}" }
                    p { class: "muted", "{t(lang, \"Tin nhắn sẽ hiện ở đây.\", \"Messages will appear here.\")}" }
                }
            }
        };
    };

    rsx! {
        section { class: "chat",
            // Sprite SVG dùng chung 1 lần cho toàn bộ nút hover trong khung chat
            // (1 node `<use>` thay vì 5–8 `<path>` lặp lại trên 150 dòng tin nhắn).
            svg {
                style: "position:absolute;width:0;height:0;overflow:hidden",
                "aria-hidden": "true",
                defs {
                    symbol { id: "ch-reply", view_box: "0 0 24 24", fill: "none", stroke: "currentColor", stroke_width: "1.8", stroke_linecap: "round", stroke_linejoin: "round",
                        polyline { points: "9 14 4 9 9 4" }
                        path { d: "M20 20v-7a4 4 0 0 0-4-4H4" }
                    }
                    symbol { id: "ch-fwd", view_box: "0 0 24 24", fill: "none", stroke: "currentColor", stroke_width: "1.8", stroke_linecap: "round", stroke_linejoin: "round",
                        polyline { points: "15 14 20 9 15 4" }
                        path { d: "M4 20v-7a4 4 0 0 1 4-4h12" }
                    }
                    symbol { id: "ch-smile", view_box: "0 0 24 24", fill: "none", stroke: "currentColor", stroke_width: "1.8", stroke_linecap: "round", stroke_linejoin: "round",
                        circle { cx: "12", cy: "12", r: "9" }
                        path { d: "M8 14s1.5 2 4 2 4-2 4-2" }
                        line { x1: "9", y1: "9", x2: "9.01", y2: "9" }
                        line { x1: "15", y1: "9", x2: "15.01", y2: "9" }
                    }
                    symbol { id: "ch-more", view_box: "0 0 24 24", fill: "none", stroke: "currentColor", stroke_width: "2", stroke_linecap: "round", stroke_linejoin: "round",
                        circle { cx: "5", cy: "12", r: "1.3" }
                        circle { cx: "12", cy: "12", r: "1.3" }
                        circle { cx: "19", cy: "12", r: "1.3" }
                    }
                }
            }
            // Tách Header/Pinned, Danh sách tin nhắn và Footer thành 3 component độc lập:
            // đổi presence/typing/group_info/pinned/threads KHÔNG BAO GIỜ re-render danh sách tin!
            ChatHeaderHost { ui, tid: tid.clone() }
            ChatMessagesPane { ui, tid: tid.clone() }
            ChatFooterHost { ui }
        }
    }
}

#[component]
fn ChatHeaderHost(ui: Ui, tid: String) -> Element {
    let lang = ui.lang();
    let thread = ui.threads.read().iter().find(|t| t.id == tid).cloned();
    let title = thread
        .as_ref()
        .map(|t| t.name.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| tid.clone());
    let is_group = thread.as_ref().map(|t| t.group).unwrap_or(false);
    let is_oa = thread.as_ref().map(|t| t.oa).unwrap_or(false);
    let is_cloud = thread.as_ref().map(|t| t.cloud).unwrap_or(false);
    let avatar = thread
        .as_ref()
        .map(|t| t.avatar.clone())
        .unwrap_or_default();
    let typing = *ui.typing_until.read() > now_ms() as u64;
    let (member_total, header_member_avatars) = {
        let gi = ui.group_info.read();
        let th_member = thread.as_ref().map(|x| x.member).unwrap_or(0);
        let gi_matches = gi.id == tid;
        let gi_total = if gi_matches { gi.total } else { 0 };
        let total = gi_total.max(th_member);
        let th_avatars = thread
            .as_ref()
            .map(|x| x.member_avatars.clone())
            .unwrap_or_default();
        let avatars = if gi_matches && !gi.member_avatars.is_empty() {
            gi.member_avatars.clone()
        } else {
            th_avatars
        };
        (total, avatars)
    };
    let is_online = !typing
        && !is_oa
        && !is_group
        && matches!(thread.as_ref().map(|x| x.presence.as_str()), Some("online" | "1"));
    let sub = if typing {
        t(lang, "đang nhập…", "typing…").to_string()
    } else if is_oa {
        t(lang, "Tài khoản Zalo", "Zalo Official Account").to_string()
    } else if is_group {
        if member_total > 0 {
            if lang.is_en() {
                if member_total == 1 {
                    "1 member".to_string()
                } else {
                    format!("{member_total} members")
                }
            } else {
                format!("{member_total} thành viên")
            }
        } else {
            thread
                .as_ref()
                .map(|t| t.presence.clone())
                .unwrap_or_default()
        }
    } else if is_online {
        t(lang, "Đang hoạt động", "Online").to_string()
    } else {
        let raw_p = thread.as_ref().map(|t| t.presence.as_str()).unwrap_or("");
        let mapped = presence_text(raw_p);
        if !mapped.is_empty() {
            mapped.to_string()
        } else if raw_p.starts_with("Truy cập") || raw_p.starts_with("Active ") || raw_p.starts_with("Last seen ") {
            raw_p.to_string()
        } else {
            String::new()
        }
    };
    let loading = *ui.loading_chat.read();
    let chat_search_open = *ui.chat_search_open.read();
    let pinned = ui.pinned.read().clone();
    let pinned_hidden = *ui.pinned_hidden.read();

    rsx! {
            header { class: "chat-head",
                div { class: "chat-id",
                    // Bấm avatar/tên → mở trang cá nhân (1-1) hoặc panel thông tin (Nhóm/OA).
                    button {
                        class: "chat-id-open",
                        title: if !is_group && !is_oa && !is_cloud {
                            t(lang, "Xem trang cá nhân & đổi tên gợi nhớ", "View profile & edit alias")
                        } else {
                            t(lang, "Thông tin hội thoại", "Conversation info")
                        },
                        onclick: {
                            let tid_open = tid.clone();
                            move |_| {
                                if !tid_open.is_empty() {
                                    crate::open_thread_profile(ui, tid_open.clone());
                                }
                            }
                        },
                        if is_group {
                            GroupAvatar {
                                src: avatar.clone(),
                                name: title.clone(),
                                size: 40,
                                member_avatars: header_member_avatars,
                                member_count: member_total,
                            }
                        } else {
                            Avatar {
                                src: avatar.clone(),
                                name: title.clone(),
                                size: 36,
                                group: false,
                                oa: is_oa,
                            }
                        }
                    }
                    div {
                        div { class: "chat-title", "{title}" }
                        div {
                            class: if typing { "chat-sub typing" } else if is_online { "chat-sub online" } else { "chat-sub" },
                            if is_online {
                                span { class: "status-dot" }
                            }
                            "{sub}"
                        }
                    }
                }
                div { class: "chat-actions",
                    if loading { span { class: "spin-dot" } }
                    button {
                        class: if chat_search_open { "icon-btn on" } else { "icon-btn" },
                        title: t(lang, "Tìm tin nhắn trong hội thoại (Ctrl+F)", "Search messages in conversation (Ctrl+F)"),
                        onclick: move |_| {
                            let mut ui = ui;
                            let next = !*ui.chat_search_open.read();
                            ui.chat_search_open.set(next);
                            if next {
                                spawn(async move {
                                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                                    let _ = document::eval(
                                        "document.getElementById('chat-search-input')?.focus();",
                                    );
                                });
                            }
                        },
                        Icon { name: "search".to_string(), size: 16 }
                    }
                    if is_oa {
                        // OA không hỗ trợ gọi: giữ nút nhưng disabled rõ ràng.
                        button {
                            class: "icon-btn off",
                            title: t(lang, "OA không hỗ trợ gọi", "OA does not support calling"),
                            aria_disabled: true,
                            disabled: true,
                            Icon { name: "phone".to_string(), size: 16 }
                        }
                        button {
                            class: "icon-btn off",
                            title: t(lang, "OA không hỗ trợ gọi video", "OA does not support video calls"),
                            aria_disabled: true,
                            disabled: true,
                            Icon { name: "video".to_string(), size: 16 }
                        }
                    } else {
                        if !is_group {
                            button {
                                class: "icon-btn",
                                title: t(lang, "Gọi thoại", "Voice call"),
                                onclick: move |_| crate::start_call(ui, false),
                                Icon { name: "phone".to_string(), size: 16 }
                            }
                        }
                        button {
                            class: "icon-btn",
                            title: if is_group {
                                t(lang, "Gọi video nhóm", "Group video call")
                            } else {
                                t(lang, "Gọi video", "Video call")
                            },
                            onclick: move |_| crate::start_call(ui, true),
                            Icon { name: "video".to_string(), size: 16 }
                        }
                    }
                    button {
                        class: if *ui.chat_menu.read() { "icon-btn on" } else { "icon-btn" },
                        title: t(lang, "Menu hội thoại", "Conversation menu"),
                        onclick: move |_| {
                            let mut ui = ui;
                            let next = !*ui.chat_menu.read();
                            ui.chat_menu.set(next);
                        },
                        Icon { name: "more".to_string(), size: 17 }
                    }
                    button {
                        class: if *ui.show_info.read() { "icon-btn info-toggle on" } else { "icon-btn info-toggle" },
                        title: t(lang, "Thông tin hội thoại", "Conversation info"),
                        onclick: move |_| crate::toggle_info(ui),
                        Icon { name: "info".to_string(), size: 16 }
                    }
                }
            }

            if *ui.chat_menu.read() {
                ChatMenu { ui, thread: thread.clone() }
            }

            if chat_search_open {
                ChatSearchBar { ui }
            }

            if !pinned.is_empty() && !pinned_hidden {
                PinnedBar { ui, items: pinned }
            }
    }
}

#[component]
fn ChatMessagesPane(ui: Ui, tid: String) -> Element {
    let lang = ui.lang();
    // Dùng `.peek()` cho metadata thread để `ChatMessagesPane` KHÔNG subscribe `ui.threads`:
    // tin mới ở hội thoại khác / typing / presence sẽ không re-render danh sách tin đang mở!
    let (title, is_group, avatar) = {
        let th = ui.threads.peek();
        let found = th.iter().find(|t| t.id == tid);
        (
            found
                .map(|t| t.name.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| tid.clone()),
            found.map(|t| t.group).unwrap_or(false),
            found.map(|t| t.avatar.clone()).unwrap_or_default(),
        )
    };
    let visible_msgs = ui.messages.read().clone();
    let rows = build_rows(&visible_msgs, is_group);
    let loading = *ui.loading_chat.read();
    let can_older = *ui.has_older.read();
    let older_busy = *ui.load_older_busy.read();
    let flash_ts = *ui.flash_ts.read();
    // Subscribe 1 lần vào `ui.emoji_css` để tin nhắn Tầng 1 vừa render lúc khởi động tự nâng cấp
    // sang ô PNG 64×64 sắc nét ngay khi gói emoji nạp xong (~100ms đầu).
    let _emoji_ready = !ui.emoji_css.read().is_empty();
    let quick_code = ui.quick_react_code.read().clone();
    let quick_icon_url = crate::ui::reaction::reaction_sprite_pos(&quick_code)
        .or_else(|| api::emoji_pos(&quick_code))
        .and_then(|pos| api::emoji_cell_url(&pos));
    let quick_css_var = quick_icon_url
        .as_deref()
        .map(|u| format!("--quick-icon: url(\"{u}\")"))
        .unwrap_or_default();
    let has_messages = !visible_msgs.is_empty();
    let mut chat_drag_depth = use_signal(|| 0i32);
    let chat_dragging = *chat_drag_depth.read() > 0;

    rsx! {
        div {
            class: "messages-stage",
            ondragenter: move |e| {
                if crate::ui::common::is_os_file_drag(&e) {
                    e.prevent_default();
                    let next = chat_drag_depth.peek().saturating_add(1);
                    chat_drag_depth.set(next);
                }
            },
            ondragover: move |e| {
                if crate::ui::common::is_os_file_drag(&e) {
                    e.prevent_default();
                    if *chat_drag_depth.peek() <= 0 {
                        chat_drag_depth.set(1);
                    }
                }
            },
            ondragleave: move |_| {
                let next = (*chat_drag_depth.peek() - 1).max(0);
                chat_drag_depth.set(next);
            },
            ondrop: move |e| {
                chat_drag_depth.set(0);
                if crate::ui::common::is_os_file_drag(&e) {
                    e.prevent_default();
                    e.stop_propagation();
                    let paths = crate::ui::common::extract_dropped_file_paths(&e);
                    if !paths.is_empty() {
                        crate::send_files_now(ui, paths);
                    }
                }
            },
            input {
                id: "scroll-probe",
                class: "vp-probe",
                value: "",
                tabindex: "-1",
                aria_hidden: "true",
                oninput: move |e| {
                    let mut ui = ui;
                    let v = e.value();
                    if let Some(rest) = v.strip_prefix("near:") {
                        let near = rest == "1";
                        if *ui.at_bottom.read() != near {
                            ui.at_bottom.set(near);
                        }
                        if near && *ui.unread_below.read() > 0 {
                            ui.unread_below.set(0);
                        }
                        if near {
                            crate::mark_active_read_now(ui);
                        }
                    } else if v.starts_with("top:") {
                        if *ui.has_older.read()
                            && !*ui.loading_chat.read()
                            && !*ui.load_older_busy.read()
                            && !ui.messages.read().is_empty()
                        {
                            crate::load_older(ui);
                        }
                    } else if v.starts_with("menu:") {
                        if ui.msg_menu.read().is_some() {
                            ui.msg_menu.set(None);
                            ui.menu_more.set(false);
                        }
                        // Không tự đóng bảng emoji khi người dùng đang mở lưới `+` / tuỳ chỉnh
                        // (tránh cuộn nhẹ làm tắt nhầm popup).
                        if ui.react_for.read().is_some() && !*ui.react_more_open.read() {
                            ui.react_for.set(None);
                        }
                    }
                },
            }

            div {
                key: "msgs-{tid}",
                class: "messages",
                id: "msgs",
                style: "{quick_css_var}",
                onclick: move |_| crate::mark_active_read_now(ui),
                oncontextmenu: move |e| e.prevent_default(),
                onmounted: move |_| {
                    let _ = document::eval(
                        r#"(()=>{
                            const el = document.getElementById('msgs');
                            if (!el) return;
                            el.scrollTop = 0;
                            if (el.__zaluxScrollBound) return;
                            el.__zaluxScrollBound = true;
                            let lastNear = true;
                            let lastTop = 0;
                            let scrollCheckTimer = 0;
                            const emit = (val) => {
                                const p = document.getElementById('scroll-probe');
                                if (!p) return;
                                p.value = val;
                                p.dispatchEvent(new Event('input', { bubbles: true }));
                            };
                            // Với `flex-direction: column-reverse`, `scrollTop = 0` nằm ở đáy và
                            // giảm dần về `-maxScroll` khi cuộn lên trên.
                            const checkScroll = () => {
                                scrollCheckTimer = 0;
                                const maxScroll = Math.max(0, el.scrollHeight - el.clientHeight);
                                const gap = Math.abs(el.scrollTop);
                                const near = gap < 90;
                                if (near !== lastNear) {
                                    lastNear = near;
                                    emit(near ? 'near:1' : 'near:0');
                                }
                                const distFromTop = Math.max(0, maxScroll - gap);
                                const now = performance.now();
                                if (distFromTop < 600 && maxScroll > 80 && now - lastTop > 300) {
                                    lastTop = now;
                                    emit('top:' + Math.floor(now));
                                }
                            };
                            el.addEventListener('scroll', () => {
                                if (!scrollCheckTimer) {
                                    scrollCheckTimer = setTimeout(checkScroll, 80);
                                }
                            }, { passive: true });
                        })()"#,
                    );
                },
                div { class: "msgs-stack",
                    if can_older {
                        div { class: "load-older",
                            button {
                                class: "btn ghost small",
                                disabled: older_busy,
                                onclick: move |_| crate::load_older(ui),
                                if older_busy {
                                    "{t(lang, \"Đang tải…\", \"Loading…\")}"
                                } else {
                                    "{t(lang, \"Tải tin cũ hơn\", \"Load older messages\")}"
                                }
                            }
                        }
                    }
                    if visible_msgs.is_empty() {
                        if loading {
                            SkeletonRows { rows: 5, variant: "msg".to_string() }
                        } else {
                            div { class: "empty-note", "{t(lang, \"Chưa có tin nhắn trong phiên này\", \"No messages in this session yet\")}" }
                        }
                    }
                    for row in rows {
                        match row {
                            Row::Day { ts } => rsx! {
                                div { key: "day-{ts}", class: "day-sep", span { "{day_label(ts)}" } }
                            },
                            Row::Time { ts } => rsx! {
                                div { key: "time-{ts}", class: "time-sep", span { "{clock(ts)}" } }
                            },
                            Row::Msg { idx, run, mine, system, show_avatar, show_sender, first_of_group, last_of_group } => {
                                let Some(msg) = visible_msgs.get(idx).cloned() else {
                                    return rsx! {};
                                };
                                let sticker_items: Vec<(i64, i64)> = if msg.sticker.is_some() && run.len() > 1 {
                                    run.iter()
                                        .filter_map(|i| visible_msgs.get(*i).and_then(|x| x.sticker))
                                        .collect()
                                } else {
                                    Vec::new()
                                };
                                let photo_run: Vec<api::Message> = if msg.sticker.is_none() && run.len() > 1 {
                                    run.iter()
                                        .filter_map(|i| visible_msgs.get(*i).cloned())
                                        .collect()
                                } else {
                                    Vec::new()
                                };
                                let row_key = visible_msgs
                                    .get(run[0])
                                    .map(|m| {
                                        if !m.id.is_empty() {
                                            format!("m-{}", m.id)
                                        } else if !m.cli_id.is_empty() {
                                            format!("c-{}", m.cli_id)
                                        } else {
                                            format!("t-{}", m.ts)
                                        }
                                    })
                                    .unwrap_or_else(|| format!("t-{}", msg.ts));
                                let is_flash = flash_ts > 0 && msg.ts == flash_ts;
                                rsx! {
                                    MessageRow {
                                        key: "{row_key}",
                                        ui,
                                        row_key: row_key.clone(),
                                        m: msg,
                                        sticker_items,
                                        photo_run,
                                        mine,
                                        system,
                                        show_avatar,
                                        show_sender,
                                        first_of_group,
                                        last_of_group,
                                        is_group,
                                        thread_avatar: avatar.clone(),
                                        thread_name: title.clone(),
                                        quick_code: quick_code.clone(),
                                        quick_icon_url: quick_icon_url.clone(),
                                        flash: is_flash,
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Nút xuống cuối tách thành component riêng → đổi `at_bottom` khi cuộn
            // KHÔNG bao giờ làm re-render `ChatMessagesPane` hay danh sách `MessageRow`!
            ToBottomButton { ui, has_messages }
            if chat_dragging {
                div { class: "drop-overlay chat-drop-overlay",
                    div { class: "drop-overlay-card",
                        Icon { name: "upload".to_string(), size: 28 }
                        span { class: "drop-overlay-title", "{t(lang, \"Thả tệp để gửi ngay\", \"Drop files to send now\")}" }
                        span { class: "drop-overlay-sub", "{t(lang, \"Kéo vào khung nhập bên dưới để đính kèm kèm tin nhắn\", \"Drop onto the input box below to attach with text\")}" }
                    }
                }
            }
        }
    }
}

#[component]
fn ChatFooterHost(ui: Ui) -> Element {
    let lang = ui.lang();
    let upload = active_upload(ui);
    rsx! {
            // Tiến trình upload tệp/ảnh (event `upload-progress`).
            if let Some(pct) = upload.and_then(|(d, t)| {
                if t > 0 && d < t {
                    Some((d as f64 / t as f64 * 100.0).round() as i64)
                } else {
                    None
                }
            }) {
                div { class: "up-strip",
                    span { class: "up-label", "{t(lang, \"Đang tải lên\", \"Uploading\")} · {pct}%" }
                    div { class: "up-bar", div { class: "up-fill", style: "width:{pct}%" } }
                }
            }

            if *ui.select_mode.read() {
                MultiSelectBar { ui }
            } else {
                crate::ui::composer::Composer { ui }
            }
    }
}

/// Thanh thao tác đáy khi ở chế độ Chọn nhiều tin nhắn (giống Zalo gốc):
/// bên trái `[N] Đã chọn`, bên phải `Sao chép · Chia sẻ · Thu hồi · Xoá · Huỷ`.
#[component]
fn MultiSelectBar(ui: Ui) -> Element {
    let lang = ui.lang();
    let picked = ui.selected_msgs.read().clone();
    let count = picked.len();
    let msgs = ui.messages.read();
    let can_recall = picked
        .iter()
        .any(|i| msgs.get(*i).map(|m| m.mine).unwrap_or(false));
    rsx! {
        div { class: "select-bar",
            div { class: "select-bar-left",
                span { class: "select-bar-badge", "{count}" }
                span { class: "select-bar-label", "{t(lang, \"Đã chọn\", \"Selected\")}" }
            }
            div { class: "select-bar-actions",
                button {
                    class: "select-bar-btn",
                    r#type: "button",
                    disabled: count == 0,
                    onclick: move |_| crate::copy_selected_msgs(ui),
                    Icon { name: "copy".to_string(), size: 14 }
                    span { "{t(lang, \"Sao chép\", \"Copy\")}" }
                }
                button {
                    class: "select-bar-btn",
                    r#type: "button",
                    disabled: count == 0,
                    onclick: move |_| crate::forward_selected_msgs(ui),
                    Icon { name: "share".to_string(), size: 14 }
                    span { "{t(lang, \"Chia sẻ\", \"Share\")}" }
                }
                button {
                    class: "select-bar-btn danger",
                    r#type: "button",
                    disabled: !can_recall,
                    onclick: move |_| crate::recall_selected_msgs(ui),
                    Icon { name: "refresh".to_string(), size: 14 }
                    span { "{t(lang, \"Thu hồi\", \"Recall\")}" }
                }
                button {
                    class: "select-bar-btn danger",
                    r#type: "button",
                    disabled: count == 0,
                    onclick: move |_| crate::delete_selected_msgs(ui),
                    Icon { name: "trash".to_string(), size: 14 }
                    span { "{t(lang, \"Xoá\", \"Delete\")}" }
                }
                button {
                    class: "select-bar-btn cancel",
                    r#type: "button",
                    onclick: move |_| crate::exit_select_mode(ui),
                    "{t(lang, \"Huỷ\", \"Cancel\")}"
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Thanh tìm kiếm tin nhắn trong hội thoại (Ctrl+F / nút kính lúp)
// ---------------------------------------------------------------------------

#[component]
fn ChatSearchBar(ui: Ui) -> Element {
    let lang = ui.lang();
    let q = ui.chat_search_q.read().clone();
    let hits = ui.chat_search_hits.read().clone();
    let idx = *ui.chat_search_idx.read();
    let total = hits.len();
    let mut show_list = use_signal(|| false);

    rsx! {
        div { class: "chat-search-wrap",
            div { class: "chat-search-bar",
                span { class: "chat-search-ico", Icon { name: "search".to_string(), size: 14 } }
                input {
                    id: "chat-search-input",
                    class: "chat-search-input",
                    placeholder: t(lang, "Tìm tin nhắn trong hội thoại này…", "Search messages in this conversation…"),
                    value: "{q}",
                    oninput: move |e| {
                        show_list.set(true);
                        crate::run_chat_search(ui, e.value());
                    },
                    onkeydown: move |e| {
                        if e.key() == Key::Enter {
                            e.prevent_default();
                            let delta = if e.modifiers().shift() { -1 } else { 1 };
                            crate::chat_search_step(ui, delta);
                        } else if e.key() == Key::Escape {
                            let mut ui = ui;
                            ui.chat_search_open.set(false);
                        }
                    },
                }
                if !q.trim().is_empty() {
                    span { class: "chat-search-count",
                        if total == 0 {
                            "{t(lang, \"0 kết quả\", \"0 results\")}"
                        } else {
                            "{idx + 1} / {total}"
                        }
                    }
                }
                button {
                    class: "icon-btn tiny-btn",
                    title: t(lang, "Kết quả cũ hơn (Enter)", "Older result (Enter)"),
                    disabled: total == 0,
                    onclick: move |_| crate::chat_search_step(ui, 1),
                    Icon { name: "chevron-up".to_string(), size: 15 }
                }
                button {
                    class: "icon-btn tiny-btn",
                    title: t(lang, "Kết quả mới hơn (Shift+Enter)", "Newer result (Shift+Enter)"),
                    disabled: total == 0,
                    onclick: move |_| crate::chat_search_step(ui, -1),
                    Icon { name: "chevron-down".to_string(), size: 15 }
                }
                if total > 1 {
                    button {
                        class: if *show_list.read() { "chip on small" } else { "chip small" },
                        onclick: move |_| {
                            let cur = *show_list.read();
                            show_list.set(!cur);
                        },
                        "{t(lang, \"Danh sách\", \"List\")}"
                    }
                }
                button {
                    class: "icon-btn tiny-btn",
                    title: t(lang, "Đóng tìm kiếm (Esc)", "Close search (Esc)"),
                    onclick: move |_| {
                        let mut ui = ui;
                        ui.chat_search_open.set(false);
                    },
                    Icon { name: "close".to_string(), size: 14 }
                }
            }
            if *show_list.read() && !hits.is_empty() {
                div { class: "chat-search-hits",
                    for (hi, h) in hits.iter().take(8).enumerate() {
                        {
                            let mid = h.msg_id.clone();
                            let cid = h.cli_id.clone();
                            let ts = h.ts;
                            let who = if h.mine {
                                t(lang, "Bạn", "You").to_string()
                            } else if h.sender.is_empty() {
                                t(lang, "Người gửi", "Sender").to_string()
                            } else {
                                h.sender.clone()
                            };
                            let when = crate::ui::common::thread_time(ts);
                            let snippet: String = h.text.chars().take(96).collect();
                            let active_hit = hi == idx;
                            rsx! {
                                button {
                                    key: "hit-{hi}-{ts}",
                                    class: if active_hit { "chat-search-hit on" } else { "chat-search-hit" },
                                    onclick: {
                                        let who_fb = who.clone();
                                        let body_fb = h.text.clone();
                                        move |_| {
                                            let mut ui = ui;
                                            ui.chat_search_idx.set(hi);
                                            show_list.set(false);
                                            let url_fb = body_fb
                                                .split_whitespace()
                                                .find(|w| w.starts_with("http://") || w.starts_with("https://"))
                                                .unwrap_or("")
                                                .to_string();
                                            crate::jump_to_with_preview(
                                                ui,
                                                mid.clone(),
                                                cid.clone(),
                                                ts,
                                                Some(crate::MsgPreviewModalState {
                                                    title: t(lang, "Tin nhắn", "Message").to_string(),
                                                    sender: who_fb.clone(),
                                                    body: body_fb.clone(),
                                                    url: url_fb,
                                                    ts,
                                                    hint: t(
                                                        lang,
                                                        "Tin nhắn nằm ngoài trang lịch sử đã tải",
                                                        "Message is outside loaded history",
                                                    )
                                                    .to_string(),
                                                    restore_item: None,
                                                }),
                                            );
                                        }
                                    },
                                    div { class: "chat-search-hit-top",
                                        span { class: "chat-search-who", "{who}" }
                                        span { class: "chat-search-when", "{when}" }
                                    }
                                    div { class: "chat-search-snippet", "{snippet}" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Menu hội thoại (⋮) — giữ nguyên hành vi, tách component cho gọn ChatPane
// ---------------------------------------------------------------------------

#[component]
fn ChatMenu(ui: Ui, thread: Option<api::Thread>) -> Element {
    let lang = ui.lang();
    rsx! {
        div {
            class: "chat-menu-scrim",
            onclick: move |_| {
                let mut ui = ui;
                ui.chat_menu.set(false);
            },
        }
        div { class: "chat-menu",
            // Chỉ giữ mục KHÔNG trùng toolbar (toolbar đã có: Tìm kiếm,
            // Gọi thoại/video, Thông tin). Mọi mục đều chạy thật.
            if let Some(th) = thread.as_ref() {
                button {
                    class: "menu-row",
                    onclick: {
                        let pinned = th.pinned;
                        move |_| {
                            let mut ui = ui;
                            ui.chat_menu.set(false);
                            crate::conv_now(ui, "pin", !pinned);
                        }
                    },
                    Icon { name: "pin".to_string(), size: 15 }
                    span {
                        if th.pinned {
                            "{t(lang, \"Bỏ ghim hội thoại\", \"Unpin conversation\")}"
                        } else {
                            "{t(lang, \"Ghim hội thoại\", \"Pin conversation\")}"
                        }
                    }
                }
                button {
                    class: "menu-row",
                    onclick: {
                        let muted = th.muted;
                        move |_| {
                            let mut ui = ui;
                            ui.chat_menu.set(false);
                            crate::conv_now(ui, "mute", !muted);
                        }
                    },
                    Icon { name: "mute".to_string(), size: 15 }
                    span {
                        if th.muted {
                            "{t(lang, \"Bật thông báo\", \"Unmute notifications\")}"
                        } else {
                            "{t(lang, \"Tắt thông báo\", \"Mute notifications\")}"
                        }
                    }
                }
                button {
                    class: "menu-row",
                    onclick: {
                        let (tid_hide, tname_hide) = (th.id.clone(), th.name.clone());
                        let was_hidden = th.hidden;
                        move |_| {
                            let mut ui = ui;
                            ui.chat_menu.set(false);
                            if was_hidden {
                                crate::unhide_conv_now(ui, tid_hide.clone());
                            } else {
                                // Ẩn kèm tuỳ chọn mật mã 4 chữ số (chuẩn Zalo gốc).
                                ui.hide_conv_for.set(Some((tid_hide.clone(), tname_hide.clone())));
                            }
                        }
                    },
                    Icon { name: "close".to_string(), size: 15 }
                    span {
                        if th.hidden {
                            "{t(lang, \"Bỏ ẩn hội thoại\", \"Unhide conversation\")}"
                        } else {
                            "{t(lang, \"Ẩn hội thoại\", \"Hide conversation\")}"
                        }
                    }
                }
                if th.group {
                    button {
                        class: "menu-row",
                        onclick: move |_| {
                            let mut ui = ui;
                            ui.chat_menu.set(false);
                            ui.poll_modal_open.set(true);
                        },
                        Icon { name: "tools".to_string(), size: 15 }
                        span { "{t(lang, \"Tạo bình chọn\", \"Create poll\")}" }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Thanh ghim

// ---------------------------------------------------------------------------

#[component]
fn PinnedBar(ui: Ui, items: Vec<api::PinnedItem>) -> Element {
    let lang = ui.lang();
    let mut expanded = use_signal(|| false);
    let count = items.len();
    let idx = (*ui.pinned_index.read()).min(count.saturating_sub(1));
    let first = items.get(idx).cloned().unwrap_or_default();
    let title = if first.title.is_empty() {
        if first.sender.is_empty() {
            t(lang, "Tin nhắn đã ghim", "Pinned message").to_string()
        } else {
            first.sender.clone()
        }
    } else {
        first.title.clone()
    };
    let msg_id = first.msg_id.clone();
    let cli_id = first.cli_id.clone();
    let ts = first.ts;
    let is_open = *expanded.read();
    rsx! {
        div { class: "pinned-wrap",
            div { class: "pinned-bar",
                button {
                    class: "pinned-main",
                    title: t(lang, "Nhấn để tới tin được ghim · Chuột phải để mở tuỳ chọn", "Click to jump · Right-click for options"),
                    oncontextmenu: {
                        let pid = first.id.clone();
                        let pmid = msg_id.clone();
                        let pcid = cli_id.clone();
                        let psender = first.sender.clone();
                        let ptitle = title.clone();
                        move |ev| {
                            ev.prevent_default();
                            ev.stop_propagation();
                            let c = ev.client_coordinates();
                            let mut ui = ui;
                            ui.msg_menu.set(None);
                            ui.thread_menu.set(None);
                            ui.side_ctx.set(Some(crate::SideCtxMenu {
                                target: crate::SideCtxTarget::Pinned {
                                    id: pid.clone(),
                                    msg_id: pmid.clone(),
                                    cli_id: pcid.clone(),
                                    ts,
                                    sender: psender.clone(),
                                    title: ptitle.clone(),
                                },
                                x: c.x,
                                y: c.y,
                            }));
                        }
                    },
                    onclick: {
                        let pin_sender = first.sender.clone();
                        let pin_title = title.clone();
                        move |_| {
                            let url_fb = pin_title
                                .split_whitespace()
                                .find(|w| w.starts_with("http://") || w.starts_with("https://"))
                                .unwrap_or("")
                                .to_string();
                            let fb = crate::MsgPreviewModalState {
                                title: t(lang, "Tin nhắn đã ghim", "Pinned message").to_string(),
                                sender: pin_sender.clone(),
                                body: pin_title.clone(),
                                url: url_fb,
                                ts,
                                hint: t(
                                    lang,
                                    "Tin ghim nằm trước mốc lịch sử đã đồng bộ trên máy",
                                    "Pinned message is older than locally synced history",
                                )
                                .to_string(),
                                restore_item: None,
                            };
                            if !msg_id.is_empty() || !cli_id.is_empty() || ts > 0 {
                                crate::jump_to_with_preview(
                                    ui,
                                    msg_id.clone(),
                                    cli_id.clone(),
                                    ts,
                                    Some(fb),
                                );
                            } else {
                                let mut ui = ui;
                                ui.msg_preview_modal.set(Some(fb));
                            }
                        }
                    },
                    span { class: "pin-ico", Icon { name: "pin".to_string(), size: 13 } }
                    div { class: "pin-copy",
                        span { class: "pin-kicker",
                            if !first.sender.is_empty() {
                                "{t(lang, \"Tin ghim\", \"Pinned\")} · {first.sender}"
                            } else {
                                "{t(lang, \"Tin nhắn đã ghim\", \"Pinned message\")}"
                            }
                        }
                        span { class: "pin-title", "{title}" }
                    }
                }
                if count > 1 {
                    div { class: "pinned-nav",
                        button {
                            class: "icon-btn",
                            title: t(lang, "Ghim trước", "Previous pin"),
                            onclick: move |_| {
                                let mut ui = ui;
                                let cur = (*ui.pinned_index.read()).min(count.saturating_sub(1));
                                ui.pinned_index.set(if cur == 0 { count - 1 } else { cur - 1 });
                            },
                            Icon { name: "chevron-left".to_string(), size: 14 }
                        }
                        button {
                            class: if is_open { "pin-more-pill on" } else { "pin-more-pill" },
                            title: t(lang, "Xem tất cả tin ghim", "View all pinned messages"),
                            onclick: move |_| expanded.set(!is_open),
                            "+{count} {t(lang, \"ghim\", \"pinned\")}"
                        }
                        button {
                            class: "icon-btn",
                            title: t(lang, "Ghim sau", "Next pin"),
                            onclick: move |_| {
                                let mut ui = ui;
                                let cur = (*ui.pinned_index.read()).min(count.saturating_sub(1));
                                ui.pinned_index.set((cur + 1) % count);
                            },
                            Icon { name: "chevron-right".to_string(), size: 14 }
                        }
                    }
                }
                if !first.id.is_empty() {
                    button {
                        class: "icon-btn",
                        title: t(lang, "Bỏ ghim tin nhắn này", "Unpin this message"),
                        onclick: {
                            let topic_id = first.id.clone();
                            move |_| crate::unpin_msg_now(ui, topic_id.clone())
                        },
                        Icon { name: "trash".to_string(), size: 13 }
                    }
                }
                button {
                    class: "icon-btn",
                    title: t(lang, "Ẩn thanh ghim", "Hide pinned bar"),
                    onclick: move |_| {
                        let mut ui = ui;
                        ui.pinned_hidden.set(true);
                    },
                    Icon { name: "close".to_string(), size: 14 }
                }
            }
            if is_open && count > 1 {
                div { class: "pinned-drop",
                    for (i, p) in items.iter().enumerate() {
                        button {
                            key: "pd-{i}",
                            class: if i == idx { "pinned-drop-row on" } else { "pinned-drop-row" },
                            oncontextmenu: {
                                let pid = p.id.clone();
                                let pmid = p.msg_id.clone();
                                let pcid = p.cli_id.clone();
                                let pts = p.ts;
                                let psender = p.sender.clone();
                                let ptitle = p.title.clone();
                                move |ev| {
                                    ev.prevent_default();
                                    ev.stop_propagation();
                                    let c = ev.client_coordinates();
                                    let mut ui = ui;
                                    ui.msg_menu.set(None);
                                    ui.thread_menu.set(None);
                                    ui.side_ctx.set(Some(crate::SideCtxMenu {
                                        target: crate::SideCtxTarget::Pinned {
                                            id: pid.clone(),
                                            msg_id: pmid.clone(),
                                            cli_id: pcid.clone(),
                                            ts: pts,
                                            sender: psender.clone(),
                                            title: ptitle.clone(),
                                        },
                                        x: c.x,
                                        y: c.y,
                                    }));
                                }
                            },
                            onclick: {
                                let mid = p.msg_id.clone();
                                let cid = p.cli_id.clone();
                                let pts = p.ts;
                                let psender = p.sender.clone();
                                let ptitle = p.title.clone();
                                move |_| {
                                    let mut ui = ui;
                                    ui.pinned_index.set(i);
                                    expanded.set(false);
                                    let url_fb = ptitle
                                        .split_whitespace()
                                        .find(|w| w.starts_with("http://") || w.starts_with("https://"))
                                        .unwrap_or("")
                                        .to_string();
                                    let fb = crate::MsgPreviewModalState {
                                        title: t(lang, "Tin nhắn đã ghim", "Pinned message").to_string(),
                                        sender: psender.clone(),
                                        body: ptitle.clone(),
                                        url: url_fb,
                                        ts: pts,
                                        hint: t(
                                            lang,
                                            "Tin ghim nằm trước mốc lịch sử đã đồng bộ trên máy",
                                            "Pinned message is older than locally synced history",
                                        )
                                        .to_string(),
                                        restore_item: None,
                                    };
                                    crate::jump_to_with_preview(ui, mid.clone(), cid.clone(), pts, Some(fb));
                                }
                            },
                            span { class: "pin-ico", Icon { name: "pin".to_string(), size: 12 } }
                            div { class: "pinned-drop-meta",
                                div { class: "pinned-drop-title",
                                    if p.title.is_empty() {
                                        "{t(lang, \"Tin nhắn đã ghim\", \"Pinned message\")}"
                                    } else {
                                        "{p.title}"
                                    }
                                }
                                div { class: "muted tiny",
                                    if !p.sender.is_empty() { "{p.sender} · " }
                                    "{clock(p.ts)}"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Hàng tin (đã gom nhóm bởi rows::build_rows)
// ---------------------------------------------------------------------------

/// Nút cuộn về tin mới nhất (tách riêng khỏi `ChatPane` để tránh re-render cả danh sách tin khi cuộn).
#[component]
fn ToBottomButton(ui: Ui, has_messages: bool) -> Element {
    let lang = ui.lang();
    let at_bottom = *ui.at_bottom.read();
    let unread_below = *ui.unread_below.read();
    if !has_messages || at_bottom {
        return rsx! {};
    }
    let hint = t(lang, TIME_HINT, "Jump to latest messages");
    rsx! {
        button {
            class: "to-bottom",
            title: hint,
            aria_label: hint,
            onclick: move |_| {
                let mut ui = ui;
                crate::trim_messages_window_at_bottom(ui);
                ui.at_bottom.set(true);
                ui.unread_below.set(0);
                let next = *ui.scroll_seq.read() + 1;
                ui.scroll_seq.set(next);
            },
            if unread_below > 0 {
                span { class: "to-bottom-badge",
                    if unread_below > 99 { "99+" } else { "{unread_below}" }
                }
            }
            Icon { name: "down".to_string(), size: 17 }
        }
    }
}

/// Hiệu ứng hạt tim / cảm xúc bay lên 120Hz GPU (tách riêng khỏi `MessageRow` để
/// khi bắn tim chỉ re-render đúng lớp hiệu ứng, không diff lại nội dung bong bóng).
#[component]
fn HeartBurstLayer(ui: Ui, msg_id: String, cli_id: String) -> Element {
    let bursts: Vec<(u64, String)> = ui
        .heart_bursts
        .read()
        .iter()
        .filter(|(_, k, _)| (!msg_id.is_empty() && k == &msg_id) || (!cli_id.is_empty() && k == &cli_id))
        .map(|(s, _, ic)| (*s, ic.clone()))
        .collect();
    if bursts.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "react-burst-layer", aria_hidden: "true",
            for (bseq, bicon) in bursts {
                for (pi, &(bx, by, rot, delay)) in [
                    (-22, -62, -16, 0),
                    (0, -78, 4, 45),
                    (24, -64, 18, 90),
                    (-12, -48, -10, 130),
                    (14, -54, 12, 170),
                ]
                .iter()
                .enumerate() {
                    span {
                        key: "rb-{bseq}-{pi}",
                        class: "react-burst-p",
                        style: "--bx:{bx}px;--by:{by}px;--rot:{rot}deg;--bd:{delay}ms",
                        ReactGlyph { code: bicon.clone(), size: 18 }
                    }
                }
            }
        }
    }
}

/// Tra index hiện tại của 1 tin nhắn trong `ui.messages` bằng `.peek()` (0 subscribe,
/// chỉ chạy khi user click/mở menu — tránh truyền `idx` bị dịch chuyển làm re-render toàn bộ
/// `MessageRow` cũ mỗi khi `load_older` nối thêm tin phía trên).
fn resolve_msg_idx(ui: Ui, id: &str, cli_id: &str, ts: i64) -> Option<usize> {
    let msgs = ui.messages.peek();
    if !id.is_empty() {
        if let Some(p) = msgs.iter().position(|x| x.id == id) {
            return Some(p);
        }
    }
    if !cli_id.is_empty() {
        if let Some(p) = msgs.iter().position(|x| x.cli_id == cli_id) {
            return Some(p);
        }
    }
    msgs.iter().position(|x| x.ts == ts)
}

#[component]
fn MessageRow(
    ui: Ui,
    row_key: String,
    m: api::Message,
    sticker_items: Vec<(i64, i64)>,
    photo_run: Vec<api::Message>,
    mine: bool,
    system: bool,
    show_avatar: bool,
    show_sender: bool,
    first_of_group: bool,
    last_of_group: bool,
    is_group: bool,
    thread_avatar: String,
    thread_name: String,
    quick_code: String,
    #[props(default = None)]
    quick_icon_url: Option<String>,
    #[props(default = false)]
    flash: bool,
) -> Element {
    let lang = ui.lang();
    let m_id = m.id.clone();
    let m_cli = m.cli_id.clone();
    let m_ts = m.ts;
    let is_sticker = m.sticker.is_some()
        || m.attachment
            .as_ref()
            .and_then(crate::ui::bubbles::sticker_url_hint)
            .is_some();

    let mut cls = String::from("msg");
    if mine {
        cls.push_str(" mine");
    }
    if is_sticker {
        cls.push_str(" stk");
    }
    if m.pending {
        cls.push_str(" pending");
    }
    if m.failed {
        cls.push_str(" failed");
    }
    if m.hidden {
        cls.push_str(" hidden-revealed");
    }
    if !first_of_group {
        cls.push_str(" cont");
    }
    match (first_of_group, last_of_group) {
        (true, true) => cls.push_str(" grp-single"),
        (true, false) => cls.push_str(" grp-first"),
        (false, false) => cls.push_str(" grp-mid"),
        (false, true) => cls.push_str(" grp-last"),
    }

    let quote = if is_sticker { None } else { quote_of(&m) };
    let time = clock(m.ts);
    let sender_label = if !m.sender.is_empty() { m.sender.clone() } else { thread_name.clone() };
    let is_rich = m.rich.as_ref().map(|r| r.renderable()).unwrap_or(false);
    let is_poll = !is_sticker && poll_of(&m).is_some();
    let is_zstyle_card = !is_sticker
        && !is_poll
        && m.rtf
            .as_ref()
            .is_some_and(|d| d.is_renderable() && d.card_bg.is_some());
    let has_media = !is_sticker
        && !is_rich
        && !is_poll
        && !is_zstyle_card
        && m.attachment
            .as_ref()
            .map(|a| matches!(a.kind.as_str(), "image" | "gif" | "video"))
            .unwrap_or(false);
    let has_media_caption = if photo_run.len() > 1 {
        photo_run.iter().any(|p| !api::photo_caption_of(p).is_empty())
    } else {
        !api::photo_caption_of(&m).is_empty()
    };
    let is_media_only = has_media && quote.is_none() && !has_media_caption;
    let card_footer_label: Option<&'static str> = if is_sticker || has_media {
        None
    } else if is_poll {
        Some(t(lang, "Bình chọn nhóm", "Group poll"))
    } else if is_zstyle_card {
        Some("ZStyle")
    } else if is_rich {
        let is_reminder_card = m.rich.as_ref().is_some_and(|r| {
            r.blocks.iter().any(|b| match b {
                zalo_app::rich::RichBlock::Button { action, .. } => {
                    action.contains("calendar") || action.contains("reminder")
                }
                _ => false,
            })
        }) || m.text.to_lowercase().contains("nhắc hẹn");
        if is_reminder_card {
            Some(t(lang, "Nhắc hẹn", "Reminder"))
        } else {
            Some(t(lang, "Thông báo OA", "OA Notification"))
        }
    } else {
        match m.attachment.as_ref().map(|a| a.kind.as_str()) {
            Some("link") => Some(t(lang, "Liên kết", "Link")),
            Some("call") => Some(t(lang, "Cuộc gọi", "Call")),
            Some("file") => Some(t(lang, "Tệp đính kèm", "Attachment")),
            Some("location") => Some(t(lang, "Vị trí", "Location")),
            Some("contact") => Some(t(lang, "Danh thiếp", "Contact")),
            Some("bank") => Some(t(lang, "Chuyển khoản", "Bank transfer")),
            _ => None,
        }
    };
    let is_recalled = m.kind == "chat.undo";
    let is_card_bubble = !is_recalled && card_footer_label.is_some();
    let mut bcls = if is_recalled {
        String::from("bubble recalled")
    } else if is_sticker {
        String::from("bubble bare")
    } else if is_media_only {
        String::from("bubble media-only")
    } else if has_media {
        String::from("bubble has-media")
    } else if is_card_bubble {
        String::from("bubble card-bubble")
    } else {
        String::from("bubble")
    };
    if flash {
        bcls.push_str(" flash");
    }
    let reaction_total: usize = m.reactions.iter().map(|r| r.count).sum();
    let reaction_top: Vec<String> = m.reactions.iter().take(3).map(|r| r.icon.clone()).collect();

    let open_ctx = {
        let mut ui = ui;
        let id = m_id.clone();
        let cli = m_cli.clone();
        move |e: MouseEvent| {
            e.prevent_default();
            e.stop_propagation();
            let Some(body_idx) = resolve_msg_idx(ui, &id, &cli, m_ts) else {
                return;
            };
            let p = e.client_coordinates();
            ui.msg_menu.set(Some((body_idx, p.x, p.y)));
            ui.menu_more.set(false);
            ui.react_for.set(None);
        }
    };
    let open_dots = {
        let mut ui = ui;
        let id = m_id.clone();
        let cli = m_cli.clone();
        move |e: MouseEvent| {
            e.stop_propagation();
            let Some(body_idx) = resolve_msg_idx(ui, &id, &cli, m_ts) else {
                return;
            };
            let p = e.client_coordinates();
            // Bấm lần nữa khi menu đã mở của CHÍNH tin này → đóng (như Zalo).
            let already = matches!(*ui.msg_menu.read(), Some((i, _, _)) if i == body_idx);
            if already {
                ui.msg_menu.set(None);
                ui.menu_more.set(false);
            } else {
                // Mở ngay dưới nút ⋯ (pill hover), kẹp viewport trong menu.rs.
                ui.msg_menu.set(Some((body_idx, p.x - 4.0, p.y + 22.0)));
                ui.menu_more.set(false);
                ui.react_for.set(None);
            }
        }
    };
    let open_react = {
        let mut ui = ui;
        let id = m_id.clone();
        let cli = m_cli.clone();
        move |e: MouseEvent| {
            e.prevent_default();
            e.stop_propagation();
            let Some(body_idx) = resolve_msg_idx(ui, &id, &cli, m_ts) else {
                return;
            };
            let p = e.client_coordinates();
            let next = if *ui.react_for.read() == Some(body_idx) {
                None
            } else {
                ui.react_at.set((p.x, p.y));
                ui.react_more_open.set(false);
                Some(body_idx)
            };
            ui.react_for.set(next);
            ui.msg_menu.set(None);
        }
    };

    let is_greeting = m
        .rich
        .as_ref()
        .is_some_and(|r| r.greeting.is_some());
    if is_greeting {
        if let Some(rich) = m.rich.clone() {
            return rsx! {
                div { class: "msg ecard-row", id: "msg-{row_key}", "data-ts": "{m_ts}", oncontextmenu: open_ctx,
                    RichCard { ui, rich }
                }
            };
        }
    }

    if system {
        return rsx! {
            div { class: "{cls} sys", id: "msg-{row_key}", "data-ts": "{m_ts}", oncontextmenu: open_ctx,
                SystemNote { ui, m: m.clone() }
            }
        };
    }

    let is_poll = crate::ui::bubbles::poll_of(&m).is_some();
    let in_select_mode = *ui.select_mode.read();
    let is_selected = in_select_mode
        && resolve_msg_idx(ui, &m_id, &m_cli, m_ts)
            .is_some_and(|bi| ui.selected_msgs.read().contains(&bi));
    let mut cls = if is_poll {
        format!("{cls} poll-row")
    } else {
        cls
    };
    if in_select_mode {
        cls.push_str(" select-mode");
    }
    if is_selected {
        cls.push_str(" selected");
    }
    rsx! {
        div { class: "{cls}", id: "msg-{row_key}", "data-ts": "{m_ts}",
            // Chuột phải mở menu ở MỌI bề mặt hàng tin; KHÔNG gắn onmouseenter/onmouseleave
            // IPC lên 150 dòng (dùng thuần CSS `:hover` để cuộn đạt tốc độ GPU tối đa!).
            oncontextmenu: open_ctx.clone(),
            onclick: {
                let id = m_id.clone();
                let cli = m_cli.clone();
                move |e| {
                    if *ui.select_mode.read() {
                        e.stop_propagation();
                        if let Some(bi) = resolve_msg_idx(ui, &id, &cli, m_ts) {
                            crate::toggle_select_msg(ui, bi);
                        }
                    }
                }
            },
            if in_select_mode {
                span {
                    class: if is_selected { "select-check on" } else { "select-check" },
                    aria_hidden: "true",
                    if is_selected {
                        Icon { name: "check".to_string(), size: 11 }
                    }
                }
            }
            if !mine {
                if show_avatar {
                    SenderAvatar {
                        ui,
                        m: m.clone(),
                        thread_avatar: thread_avatar.clone(),
                        thread_name: thread_name.clone(),
                        is_group,
                    }
                } else {
                    span { class: "av-spacer", aria_hidden: "true" }
                }
            }
            div { class: "msg-col",
                if !mine && show_sender {
                    div { class: "msg-sender", "{sender_label}" }
                }
                div {
                    class: "{bcls}",
                    role: "group",
                    aria_label: t(lang, "Tin nhắn", "Message"),
                    oncontextmenu: open_ctx.clone(),
                    onclick: {
                        let id = m_id.clone();
                        let cli = m_cli.clone();
                        move |e| {
                            if *ui.select_mode.read() {
                                e.stop_propagation();
                                if let Some(bi) = resolve_msg_idx(ui, &id, &cli, m_ts) {
                                    crate::toggle_select_msg(ui, bi);
                                }
                                return;
                            }
                            let mut ui = ui;
                            if ui.msg_menu.read().is_some() {
                                ui.msg_menu.set(None);
                                ui.menu_more.set(false);
                                e.stop_propagation();
                            }
                        }
                    },

                    // Toolbar hiện bằng thuần CSS `.msg:hover` (0 IPC, 0 VDOM diff lúc cuộn).
                    if !is_recalled && !in_select_mode {
                    div { class: "hov",
                        button {
                            class: "hov-btn",
                            title: t(lang, "Trả lời", "Reply"),
                            aria_label: t(lang, "Trả lời", "Reply"),
                            r#type: "button",
                            onclick: {
                                let id = m_id.clone();
                                let cli = m_cli.clone();
                                move |e| {
                                    e.stop_propagation();
                                    if let Some(bi) = resolve_msg_idx(ui, &id, &cli, m_ts) {
                                        crate::reply_to_msg(ui, bi);
                                    }
                                }
                            },
                            svg { width: "15", height: "15", r#use { href: "#ch-reply" } }
                        }
                        button {
                            class: "hov-btn",
                            title: t(lang, "Chuyển tiếp", "Forward"),
                            aria_label: t(lang, "Chuyển tiếp", "Forward"),
                            r#type: "button",
                            onclick: {
                                let id = m_id.clone();
                                let cli = m_cli.clone();
                                move |e| {
                                    e.stop_propagation();
                                    let mut ui = ui;
                                    if let Some(bi) = resolve_msg_idx(ui, &id, &cli, m_ts) {
                                        ui.forward_for.set(Some(bi));
                                    }
                                }
                            },
                            svg { width: "15", height: "15", r#use { href: "#ch-fwd" } }
                        }
                        button {
                            class: "hov-btn",
                            title: t(lang, "Chọn cảm xúc mặc định để thả nhanh", "Choose default quick reaction"),
                            aria_label: t(lang, "Chọn cảm xúc", "Choose reaction"),
                            r#type: "button",
                            onclick: open_react.clone(),
                            svg { width: "15", height: "15", r#use { href: "#ch-smile" } }
                        }
                        button {
                            class: "hov-btn",
                            title: t(lang, "Tuỳ chọn tin nhắn (chuột phải cũng mở)", "Message options (right-click also opens)"),
                            aria_label: t(lang, "Tuỳ chọn tin nhắn", "Message options"),
                            aria_haspopup: "menu",
                            r#type: "button",
                            onclick: open_dots,
                            svg { width: "15", height: "15", r#use { href: "#ch-more" } }
                        }
                    }
                    }

                    if is_card_bubble {
                        div { class: "card-shell",
                            if m.hidden {
                                div { class: "hidden-msg-bar",
                                    span { class: "hidden-msg-tag",
                                        Icon { name: "eye".to_string(), size: 11 }
                                        "{t(lang, \"Tin nhắn đã ẩn\", \"Hidden message\")}"
                                    }
                                    button {
                                        class: "hidden-msg-unhide",
                                        r#type: "button",
                                        onclick: {
                                            let id = m_id.clone();
                                            let cli = m_cli.clone();
                                            move |e| {
                                                e.stop_propagation();
                                                if let Some(bi) = resolve_msg_idx(ui, &id, &cli, m_ts) {
                                                    crate::toggle_msg_hidden_now(ui, bi, false);
                                                }
                                            }
                                        },
                                        "{t(lang, \"Hiện lại\", \"Unhide\")}"
                                    }
                                }
                            }
                            div { class: "card-top",
                                if let Some(q) = quote {
                                    QuoteBubble { ui, quote: q }
                                }
                                {bubble_body(ui, &m, &sticker_items, &photo_run, is_group)}
                            }
                            div { class: "bmeta card-foot",
                                span { class: "card-foot-label",
                                    "{card_footer_label.unwrap_or_default()}"
                                }
                                span { class: "card-foot-meta",
                                    if m.starred {
                                        span {
                                            class: "meta-star",
                                            title: t(lang, "Đã đánh dấu", "Starred"),
                                            aria_label: t(lang, "Đã đánh dấu", "Starred"),
                                            Icon { name: "star".to_string(), size: 10 }
                                        }
                                    }
                                    span { class: "btime", "{time}" }
                                    if mine {
                                        Tick { m: m.clone(), lang }
                                    }
                                }
                            }
                        }
                    } else {
                        if m.hidden {
                            div { class: "hidden-msg-bar",
                                span { class: "hidden-msg-tag",
                                    Icon { name: "eye".to_string(), size: 11 }
                                    "{t(lang, \"Tin nhắn đã ẩn\", \"Hidden message\")}"
                                }
                                button {
                                    class: "hidden-msg-unhide",
                                    r#type: "button",
                                    onclick: {
                                        let id = m_id.clone();
                                        let cli = m_cli.clone();
                                        move |e| {
                                            e.stop_propagation();
                                            if let Some(bi) = resolve_msg_idx(ui, &id, &cli, m_ts) {
                                                crate::toggle_msg_hidden_now(ui, bi, false);
                                            }
                                        }
                                    },
                                    "{t(lang, \"Hiện lại\", \"Unhide\")}"
                                }
                            }
                        }

                        if let Some(q) = quote {
                            QuoteBubble { ui, quote: q }
                        }

                        {bubble_body(ui, &m, &sticker_items, &photo_run, is_group)}

                        div { class: "bmeta",
                            if m.starred {
                                span {
                                    class: "meta-star",
                                    title: t(lang, "Đã đánh dấu", "Starred"),
                                    aria_label: t(lang, "Đã đánh dấu", "Starred"),
                                    Icon { name: "star".to_string(), size: 10 }
                                }
                            }
                            span { class: "btime", "{time}" }
                            if mine {
                                Tick { m: m.clone(), lang }
                            }
                        }
                    }

                    // Nút thả tim/cảm xúc nhanh góc dưới bong bóng (hiện bằng thuần CSS :hover):
                    // - Click trái: thả/spam ngay +1 cảm xúc mặc định (KHÔNG bật popup khi rê chuột!)
                    // - Chuột phải: mở bảng chọn cảm xúc khác để đặt mặc định spam hoặc gỡ.
                    if !is_recalled {
                    button {
                        class: "quick-zone",
                        r#type: "button",
                        title: t(lang, "Click để thả nhanh (+1) · Chuột phải chọn cảm xúc mặc định khác", "Click to quick react (+1) · Right-click to choose default reaction"),
                        aria_label: t(lang, "Thả cảm xúc nhanh", "Quick reaction"),
                        onclick: {
                            let id = m_id.clone();
                            let cli = m_cli.clone();
                            move |e| {
                                e.stop_propagation();
                                let mut ui = ui;
                                ui.react_for.set(None);
                                if let Some(bi) = resolve_msg_idx(ui, &id, &cli, m_ts) {
                                    crate::spam_quick_reaction(ui, bi);
                                }
                            }
                        },
                        oncontextmenu: open_react.clone(),
                        if let Some(qurl) = quick_icon_url.as_deref() {
                            span {
                                key: "qic-{quick_code}",
                                class: "quick-ic",
                                style: "background-image:url(\"{qurl}\")",
                                aria_hidden: "true",
                            }
                        } else {
                            ReactGlyph { code: quick_code.clone(), size: 16 }
                        }
                    }
                    }

                    HeartBurstLayer {
                        ui,
                        msg_id: m.id.clone(),
                        cli_id: m.cli_id.clone(),
                    }
                }

                if !m.reactions.is_empty() {
                    div { class: "reactions",
                        button {
                            class: "reaction-pill",
                            r#type: "button",
                            title: if lang.is_en() {
                                if reaction_total == 1 {
                                    "1 reaction · click to view".to_string()
                                } else {
                                    format!("{reaction_total} reactions · click to view")
                                }
                            } else {
                                format!("{reaction_total} lượt cảm xúc · bấm để xem")
                            },
                            onclick: {
                                let id = m_id.clone();
                                let cli = m_cli.clone();
                                move |e| {
                                    e.stop_propagation();
                                    let mut ui = ui;
                                    if let Some(bi) = resolve_msg_idx(ui, &id, &cli, m_ts) {
                                        ui.react_detail.set(Some(bi));
                                    }
                                }
                            },
                            span { class: "pill-icons",
                                for code in reaction_top {
                                    span { class: "pill-ic", key: "{code}", ReactGlyph { code, size: 15 } }
                                }
                            }
                            span { class: "reaction-count", "{reaction_total}" }
                        }
                    }
                }
            }
        }
    }
}

fn reminder_of(m: &api::Message, lang: Lang) -> Option<crate::ReminderDetailState> {
    let raw = m.raw.trim();
    let v = serde_json::from_str::<serde_json::Value>(raw).ok();
    let title_raw = v
        .as_ref()
        .and_then(|o| o.get("title").and_then(|x| x.as_str()))
        .unwrap_or("");
    let desc_raw = v
        .as_ref()
        .and_then(|o| o.get("description").and_then(|x| x.as_str()))
        .unwrap_or("");
    let href_raw = v
        .as_ref()
        .and_then(|o| o.get("href").and_then(|x| x.as_str()))
        .unwrap_or("");
    let is_rem_ecard = m.kind == "chat.ecard"
        && (href_raw.contains("reminder")
            || title_raw.contains('⏰')
            || title_raw.to_lowercase().contains("nhắc hẹn")
            || m.text.to_lowercase().contains("nhắc hẹn"));
    let is_rem_webcontent = m.kind == "chat.webcontent"
        && (raw.contains("templateId=11366") || raw.contains("templateId=10709"));
    if !is_rem_ecard && !is_rem_webcontent {
        return None;
    }
    if is_rem_webcontent {
        let params = v
            .as_ref()
            .and_then(|o| o.get("params"))
            .and_then(|p| match p {
                serde_json::Value::String(s) => serde_json::from_str::<serde_json::Value>(s).ok(),
                other => Some(other.clone()),
            })
            .unwrap_or(serde_json::Value::Null);
        let hls = params
            .pointer("/customMsg/highLightsV2")
            .and_then(|x| x.as_array())
            .cloned()
            .unwrap_or_default();
        let is_new = raw.contains("templateId=11366");
        let creator = if is_new {
            hls.first()
                .and_then(|h| h.get("dpn").and_then(|x| x.as_str()))
                .unwrap_or("")
                .trim()
                .to_string()
        } else {
            String::new()
        };
        let title_from_hl = hls
            .iter()
            .find(|h| {
                let uid = h.get("uid").and_then(|x| x.as_i64()).unwrap_or(-1);
                let ty = h.get("type").and_then(|x| x.as_i64()).unwrap_or(-1);
                uid == 0 && ty == 0
            })
            .and_then(|h| h.get("dpn").and_then(|x| x.as_str()))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let text_trim = m.text.trim();
        let (title, due_text) = if let Some(t) = title_from_hl {
            let due = text_trim
                .split_once('–')
                .or_else(|| text_trim.split_once(" - "))
                .map(|(_, d)| d.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| clock(m.ts));
            (t, due)
        } else if let Some((l, r)) = text_trim.split_once('–') {
            (
                l.trim()
                    .trim_start_matches("Nhắc hẹn:")
                    .trim()
                    .to_string(),
                r.trim().to_string(),
            )
        } else {
            (text_trim.to_string(), clock(m.ts))
        };
        let repeat_label = if is_new && !creator.is_empty() {
            if lang.is_en() {
                format!("{creator} created a reminder")
            } else {
                format!("{creator} đã tạo nhắc hẹn")
            }
        } else {
            t(lang, "Nhắc hẹn", "Reminder").to_string()
        };
        let creator = if !creator.is_empty() {
            creator
        } else if m.mine {
            t(lang, "Bạn", "You").to_string()
        } else if !m.sender.trim().is_empty() {
            m.sender.trim().to_string()
        } else {
            t(lang, "Thành viên", "Member").to_string()
        };
        return Some(crate::ReminderDetailState {
            id: m.id.clone(),
            title,
            creator,
            created_ts: m.ts,
            due_text,
            due_ts: m.ts,
            repeat_label,
        });
    }
    let clean_title = title_raw
        .trim()
        .trim_start_matches('⏰')
        .trim()
        .to_string();
    let title = if !clean_title.is_empty() {
        clean_title
    } else {
        m.text.trim().to_string()
    };
    let due_text = if !desc_raw.trim().is_empty() {
        desc_raw.trim().to_string()
    } else if m.text.trim() != title {
        m.text.trim().to_string()
    } else {
        clock(m.ts)
    };
    let repeat_label = v
        .as_ref()
        .and_then(|o| o.get("repeat"))
        .and_then(|x| x.as_i64())
        .map(|r| match r {
            1 => t(lang, "Nhắc theo ngày", "Daily"),
            2 => t(lang, "Nhắc theo tuần", "Weekly"),
            3 => t(lang, "Nhắc theo tháng", "Monthly"),
            _ => t(lang, "Không lặp lại", "Does not repeat"),
        })
        .unwrap_or(t(lang, "Không lặp lại", "Does not repeat"))
        .to_string();
    let creator = if m.mine {
        t(lang, "Bạn", "You").to_string()
    } else if !m.sender.trim().is_empty() {
        m.sender.trim().to_string()
    } else {
        t(lang, "Thành viên", "Member").to_string()
    };
    Some(crate::ReminderDetailState {
        id: m.id.clone(),
        title,
        creator,
        created_ts: m.ts,
        due_text,
        due_ts: m.ts,
        repeat_label,
    })
}

/// Nội dung bubble theo loại tin — sticker cluster / photo album / media / file / voice /
/// location / call / link / text, thống nhất một đường render.
fn bubble_body(
    ui: Ui,
    m: &api::Message,
    sticker_items: &[(i64, i64)],
    photo_run: &[api::Message],
    is_group: bool,
) -> Element {
    let lang = ui.lang();
    // Tin đã ẩn vẫn render bubble gốc kèm thanh "Tin nhắn đã ẩn / Hiện lại"
    // ngay phía trên (chat.rs MessageRow) — chuẩn Zalo, không cần nút mắt riêng.
    if let Some((id, cat)) = m.sticker {
        let is_pack_owned = |cid: i64| -> bool {
            cid <= 0
                || ui.sticker_packs.read().iter().any(|p| p.id == cid)
                || ui.saved_packs.read().iter().any(|p| p.id == cid)
                || ui.owned_packs.read().contains(&cid)
        };
        if sticker_items.len() > 1 {
            let size = if sticker_items.len() > 3 { 110 } else { 130 };
            return rsx! {
                div { class: "stkgrid",
                    for (cell, (sid, scid)) in sticker_items.iter().copied().enumerate() {
                        {
                            let owned = is_pack_owned(scid);
                            let tip = if scid > 0 && !owned {
                                t(lang, "Nhấn để xem trước và tải bộ sticker", "Click to preview and download sticker pack")
                            } else if scid > 0 {
                                t(lang, "Nhấn để xem bộ sticker", "Click to view sticker pack")
                            } else {
                                "Sticker"
                            };
                            rsx! {
                                span {
                                    class: if scid > 0 { "stkcell clickable" } else { "stkcell" },
                                    key: "{cell}-{sid}",
                                    title: "{tip}",
                                    onclick: move |e| {
                                        if scid > 0 {
                                            e.stop_propagation();
                                            crate::open_sticker_pack_preview(ui, scid);
                                        }
                                    },
                                    crate::ui::bubbles::AnimatedSticker {
                                        id: sid,
                                        size,
                                        autoplay: is_fresh_sticker_ts(m.ts),
                                    }
                                }
                            }
                        }
                    }
                }
            };
        }
        let owned = is_pack_owned(cat);
        let show_dl = cat > 0 && !owned;
        let tip = if show_dl {
            t(lang, "Nhấn để xem trước và tải bộ sticker", "Click to preview and download sticker pack")
        } else if cat > 0 {
            t(lang, "Nhấn để xem bộ sticker", "Click to view sticker pack")
        } else {
            "Sticker"
        };
        let autoplay = is_fresh_sticker_ts(m.ts);
        return rsx! {
            div { class: if m.mine { "stk-wrap mine" } else { "stk-wrap" },
                span {
                    class: if cat > 0 { "stk-hit clickable" } else { "stk-hit" },
                    title: "{tip}",
                    onclick: move |e| {
                        if cat > 0 {
                            e.stop_propagation();
                            crate::open_sticker_pack_preview(ui, cat);
                        }
                    },
                    crate::ui::bubbles::AnimatedSticker { id, size: 130, autoplay }
                }
                if show_dl {
                    button {
                        class: "stk-dl-btn",
                        r#type: "button",
                        title: t(lang, "Xem & tải bộ sticker này", "View & download this sticker pack"),
                        aria_label: t(lang, "Tải bộ sticker", "Download sticker pack"),
                        onclick: move |e| {
                            e.stop_propagation();
                            crate::open_sticker_pack_preview(ui, cat);
                        },
                        Icon { name: "download".to_string(), size: 15 }
                    }
                }
            }
        };
    }

    if photo_run.len() > 1 {
        return rsx! {
            PhotoGroupBubble { ui, photos: photo_run.to_vec() }
        };
    }

    // Bình chọn nhóm (group.poll): hiển thị thẻ bình chọn tương tác.
    if let Some(poll) = poll_of(m) {
        return rsx! {
            PollBubble { ui, initial: poll, msg: m.clone() }
        };
    }

    // Thẻ nhắc hẹn (`chat.ecard` reminder / nhắc hẹn): hiển thị thẻ gọn, bấm mở popup "Chi tiết nhắc hẹn".
    if let Some(rem) = reminder_of(m, lang) {
        let rem_open = rem.clone();
        return rsx! {
            div {
                class: "rem-bubble clickable",
                title: t(lang, "Nhấn để xem chi tiết nhắc hẹn", "Click to view reminder details"),
                onclick: move |e| {
                    e.stop_propagation();
                    let mut ui = ui;
                    ui.reminder_detail.set(Some(rem_open.clone()));
                },
                div { class: "rem-bubble-ico",
                    Icon { name: "clock".to_string(), size: 18 }
                }
                div { class: "rem-bubble-meta",
                    div { class: "rem-bubble-kicker", "{t(lang, \"Nhắc hẹn\", \"Reminder\")}" }
                    div { class: "rem-bubble-title", "{rem.title}" }
                    if !rem.due_text.is_empty() {
                        div { class: "rem-bubble-due", "{rem.due_text}" }
                    }
                }
            }
        };
    }

    // Tin định dạng RTF / ZStyle (`action: "rtf"` + `params.styles[]` / nền ZStyle).
    if let Some(rtf) = m.rtf.as_ref().filter(|d| d.is_renderable()) {
        return render_rtf_doc(ui, rtf, lang);
    }

    // OA/ZInstant phải thắng nhánh attachment/link cũ để hiển thị đủ banner,
    // bullet, heading, CTA; text thuần vẫn đi xuống fallback. Model chỉ còn
    // metadata OA (icon/broadcastId, nội dung nằm trong ZInstant HTML) →
    // không renderable → rơi bubble text, tránh khung icon trống.
    if let Some(rich) = m.rich.as_ref().filter(|r| r.renderable()) {
        return rsx! {
            RichCard { ui, rich: rich.clone() }
        };
    }

    if let Some(a) = &m.attachment {
        match a.kind.as_str() {
            "image" | "gif" | "video" => {
                // Sticker động gửi dạng GIF/ảnh (không có field `sticker`):
                // render trần tuyệt đối như sticker thường, không khung media.
                if let Some(surl) = crate::ui::bubbles::sticker_url_hint(a) {
                    return rsx! {
                        Img {
                            src: surl,
                            class: "sticker-img".to_string(),
                            width: 130,
                            fallback: String::new(),
                        }
                    };
                }
                let caption = api::photo_caption_of(m);
                let dur_raw = crate::ui::bubbles::voice_duration(m);
                let duration_secs = if dur_raw > 3600 { dur_raw / 1000 } else { dur_raw };
                return rsx! {
                    MediaBubble {
                        ui,
                        att: a.clone(),
                        caption,
                        dims: crate::ui::media::media_dims(&m.raw),
                        duration_secs,
                    }
                };
            }
            "call" => {
                return rsx! {
                    CallBubble { ui, m: m.clone(), att: a.clone(), is_group }
                };
            }
            "file" => {
                return rsx! {
                    FileBubble { ui, m: m.clone(), att: a.clone() }
                };
            }
            "voice" => {
                return rsx! {
                    VoiceBubble { ui, m: m.clone(), att: a.clone() }
                };
            }
            "location" => {
                let (s_av, s_name) = if m.mine {
                    let me = ui.me.read().clone();
                    (me.avatar, if me.name.is_empty() { t(lang, "Bạn", "You").to_string() } else { me.name })
                } else {
                    let av = if is_group {
                        ui.group_info
                            .read()
                            .members
                            .iter()
                            .find(|mem| {
                                (!m.sender_uid.is_empty() && mem.uid == m.sender_uid)
                                    || (!m.sender.is_empty() && mem.name == m.sender)
                            })
                            .map(|mem| mem.avatar.clone())
                            .unwrap_or_default()
                    } else {
                        ui.active
                            .read()
                            .as_ref()
                            .and_then(|tid| ui.threads.read().iter().find(|t| &t.id == tid).map(|t| t.avatar.clone()))
                            .unwrap_or_default()
                    };
                    (av, m.sender.clone())
                };
                return rsx! {
                    LocationBubble { ui, att: a.clone(), sender_avatar: s_av, sender_name: s_name }
                };
            }
            "contact" => {
                return rsx! {
                    ContactBubble { ui, att: a.clone() }
                };
            }
            "bank" => {
                return rsx! {
                    BankBubble { ui, data_url: a.url.clone() }
                };
            }
            "link" => {
                return rsx! {
                    LinkBubble { ui, att: a.clone() }
                };
            }
            _ => {}
        }
    }

    if m.kind == "chat.undo" {
        let orig = recalled_orig_text(m);
        return rsx! {
            RecalledBubble { lang, orig, reveal_all: false }
        };
    }

    let text = if m.text.trim().is_empty() {
        if m.kind.is_empty() {
            t(lang, "[Tin nhắn]", "[Message]").to_string()
        } else {
            kind_fallback_text(&m.kind)
        }
    } else {
        m.text.clone()
    };
    let big_emoji = api::emoji_only_count(&text).is_some();
    let emoji_sz = if big_emoji { 38 } else { 22 };
    let bank_info = if !big_emoji {
        parse_bank_syntax(&text)
    } else {
        None
    };
    let decor_cls = if !big_emoji && bank_info.is_none() {
        decor_class_of(&m.raw)
    } else {
        None
    };
    let text_cls = if big_emoji {
        "msg-text emoji-big"
    } else if let Some(dc) = decor_cls {
        dc
    } else {
        "msg-text"
    };
    // Link https/meet trong tin text thuần: card preview có ảnh web (parselink
    // 11285, cache), bấm mở ngoài (meet → mở họp). Chỉ áp cho tin không có
    // attachment/rich (nhánh riêng đã return sớm phía trên).
    let link_url = if m.attachment.is_none() {
        crate::ui::rich::extract_first_url(&text)
    } else {
        None
    };
    rsx! {
        div { class: "msg-text-wrap",
            div { class: "{text_cls}",
                if big_emoji {
                    EmojiText { text, size: emoji_sz }
                } else {
                    MentionEmojiText { ui, text, mentions: m.mentions.clone(), size: emoji_sz }
                }
            }
            if let Some(u) = link_url {
                crate::ui::rich::LinkPreviewCard { ui, url: u }
            }
        }
        if let Some(bank) = bank_info {
            BankBubble { ui, info: Some(bank) }
        }
    }
}

/// Mở popup thông tin người dùng khi nhấn vào thẻ `@mention`.
fn open_mention_profile(ui: Ui, uid: &str, label: &str) {
    let uid = uid.trim();
    if uid.is_empty() || uid == "-1" {
        return;
    }
    let fallback_name = label.trim_start_matches('@').trim().to_string();
    let member = ui
        .group_info
        .read()
        .members
        .iter()
        .find(|mem| mem.uid == uid || (!mem.global.is_empty() && mem.global == uid))
        .cloned()
        .or_else(|| {
            ui.threads
                .read()
                .iter()
                .find(|th| !th.group && th.id == uid)
                .map(|th| api::GroupMember {
                    uid: uid.to_string(),
                    name: if th.name.trim().is_empty() {
                        fallback_name.clone()
                    } else {
                        th.name.clone()
                    },
                    avatar: th.avatar.clone(),
                    ..Default::default()
                })
        })
        .unwrap_or_else(|| api::GroupMember {
            uid: uid.to_string(),
            name: fallback_name,
            ..Default::default()
        });
    crate::open_person_card(ui, member);
}

/// Render nội dung tin nhắn có hỗ trợ thẻ nhắc tên `@user` / `@All` dạng quote xanh
/// (nhấn vào người dùng mở ngay popup thông tin) và vẫn giữ đầy đủ emoji sprite.
#[component]
pub fn MentionEmojiText(
    ui: Ui,
    text: String,
    mentions: Vec<api::MentionSpan>,
    #[props(default = 18)] size: u32,
) -> Element {
    // Fast-path: tin nhắn không có mention & không chứa `@` → tránh đọc signal `group_info`/`me`.
    if mentions.is_empty() && !text.contains('@') {
        return rsx! { EmojiText { text, size } };
    }

    let members = if mentions.is_empty() {
        ui.group_info.read().members.clone()
    } else {
        Vec::new()
    };
    let segs = split_mentions(&text, &mentions, &members);
    if !segs
        .iter()
        .any(|s| matches!(s, MentionSegment::Mention { .. }))
    {
        return rsx! { EmojiText { text, size } };
    }

    let lang = ui.lang();
    let my_uid = {
        let u = ui.me.read().uid.clone();
        if u.is_empty() {
            ui.my_uid.read().clone()
        } else {
            u
        }
    };

    rsx! {
        for (i, seg) in segs.into_iter().enumerate() {
            {
                match seg {
                    MentionSegment::Text(s) => rsx! {
                        span { key: "mt-{i}",
                            EmojiText { text: s, size }
                        }
                    },
                    MentionSegment::Mention { text: label, uid, is_all } => {
                        let is_me = !is_all && !uid.is_empty() && !my_uid.is_empty() && uid == my_uid;
                        let clickable = !is_all && !uid.is_empty() && uid != "-1";
                        let mut cls = String::from("mention-tag");
                        if is_all {
                            cls.push_str(" is-all");
                        } else if is_me {
                            cls.push_str(" is-me");
                        }
                        if clickable {
                            cls.push_str(" clickable");
                        }
                        let tip = if clickable {
                            t(lang, "Nhấn để xem thông tin người dùng", "Click to view user info")
                        } else if is_all {
                            t(lang, "Nhắc tất cả thành viên", "Mentions all members")
                        } else {
                            ""
                        };
                        let uid_click = uid.clone();
                        let label_click = label.clone();
                        let uid_key = uid;
                        let label_key = label.clone();
                        if clickable {
                            rsx! {
                                span {
                                    key: "mm-{i}",
                                    class: "{cls}",
                                    role: "button",
                                    tabindex: "0",
                                    title: "{tip}",
                                    onclick: move |e| {
                                        e.stop_propagation();
                                        open_mention_profile(ui, &uid_click, &label_click);
                                    },
                                    onkeydown: move |e| {
                                        if matches!(e.key(), Key::Enter) {
                                            e.prevent_default();
                                            e.stop_propagation();
                                            open_mention_profile(ui, &uid_key, &label_key);
                                        }
                                    },
                                    "{label}"
                                }
                            }
                        } else {
                            rsx! {
                                span {
                                    key: "mm-{i}",
                                    class: "{cls}",
                                    title: "{tip}",
                                    "{label}"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Render an toàn tài liệu Zalo RTF / ZStyle (không dùng `innerHTML`).
fn render_rtf_doc(ui: Ui, doc: &zalo_app::rtf::RtfDocument, lang: Lang) -> Element {
    use zalo_app::rtf::RtfListKind;
    let mut box_style = String::new();
    let mut cls = String::from("msg-text rtf-doc");
    if let Some(bg) = &doc.card_bg {
        cls.push_str(" zstyle-card");
        box_style.push_str(&format!("background:{bg};"));
    }
    if let Some(fg) = &doc.card_fg {
        box_style.push_str(&format!("color:{fg};"));
    }
    let urgency_label = match doc.urgency {
        1 => Some((t(lang, "Quan trọng", "Important"), "imp")),
        2 => Some((t(lang, "Khẩn cấp", "Urgent"), "urg")),
        _ => None,
    };
    let mut ord_idx = 0usize;
    rsx! {
        div { class: "{cls}", style: "{box_style}",
            if let Some((lbl, kind)) = urgency_label {
                span { class: "rtf-urgency {kind}", "{lbl}" }
            }
            for (li, line) in doc.lines.iter().enumerate() {
                {
                    let bullet = match line.list {
                        RtfListKind::Unordered => {
                            ord_idx = 0;
                            Some("•".to_string())
                        }
                        RtfListKind::Ordered => {
                            ord_idx += 1;
                            Some(format!("{ord_idx}."))
                        }
                        RtfListKind::None => {
                            ord_idx = 0;
                            None
                        }
                    };
                    let lstyle = if line.indent > 0 {
                        format!("padding-left:{}px;", line.indent)
                    } else {
                        String::new()
                    };
                    rsx! {
                        div { key: "rl-{li}", class: "rtf-line", style: "{lstyle}",
                            if let Some(b) = bullet {
                                span { class: "rtf-bullet", "{b}" }
                            }
                            span { class: "rtf-line-body",
                                for (ri, run) in line.runs.iter().enumerate() {
                                    {
                                        let mut st = String::new();
                                        if run.bold {
                                            st.push_str("font-weight:700;");
                                        }
                                        if run.italic {
                                            st.push_str("font-style:italic;");
                                        }
                                        if run.underline && run.strike {
                                            st.push_str("text-decoration:underline line-through;");
                                        } else if run.underline {
                                            st.push_str("text-decoration:underline;");
                                        } else if run.strike {
                                            st.push_str("text-decoration:line-through;");
                                        }
                                        if let Some(c) = &run.color {
                                            st.push_str(&format!("color:{c};"));
                                        }
                                        if let Some(bg) = &run.bg_color {
                                            st.push_str(&format!("background:{bg};padding:0 3px;border-radius:4px;"));
                                        }
                                        if let Some(px) = run.font_size {
                                            st.push_str(&format!("font-size:{px}px;"));
                                        }
                                        rsx! {
                                            span { key: "rr-{ri}", style: "{st}",
                                                MentionEmojiText { ui, text: run.text.clone(), mentions: Vec::new(), size: 18 }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Trích xuất nội dung gốc đã được lưu cục bộ trước khi tin nhắn bị thu hồi (`chat.undo`).
pub(crate) fn recalled_orig_text(m: &api::Message) -> Option<String> {
    if m.raw.trim().is_empty() {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(&m.raw).ok()?;
    let orig_text = v
        .get("orig_text")
        .and_then(|x| x.as_str())
        .map(str::trim)
        .unwrap_or("");
    if !orig_text.is_empty() && orig_text != "Tin nhắn đã được thu hồi" {
        return Some(orig_text.to_string());
    }
    let orig_type = v.get("orig_type").and_then(|x| x.as_str()).unwrap_or("");
    let orig_content = v.get("orig_content").and_then(|x| x.as_str()).unwrap_or("");
    if !orig_content.trim().is_empty() {
        if let Ok(cv) = serde_json::from_str::<serde_json::Value>(orig_content) {
            if let Some(t) = cv.get("title").and_then(|x| x.as_str()).filter(|s| !s.trim().is_empty()) {
                return Some(t.trim().to_string());
            }
            if let Some(d) = cv.get("description").and_then(|x| x.as_str()).filter(|s| !s.trim().is_empty()) {
                return Some(d.trim().to_string());
            }
        }
    }
    match orig_type {
        "chat.photo" => Some(tr("[Ảnh đã thu hồi]", "[Recalled photo]").to_string()),
        "chat.video.msg" => Some(tr("[Video đã thu hồi]", "[Recalled video]").to_string()),
        "chat.voice" => Some(tr("[Tin nhắn thoại đã thu hồi]", "[Recalled voice message]").to_string()),
        "chat.sticker" => Some(tr("[Sticker đã thu hồi]", "[Recalled sticker]").to_string()),
        "share.file" => Some(tr("[Tệp đính kèm đã thu hồi]", "[Recalled attachment]").to_string()),
        _ => None,
    }
}

#[component]
fn RecalledBubble(lang: Lang, orig: Option<String>, reveal_all: bool) -> Element {
    let mut expanded = use_signal(|| false);
    let shown = reveal_all || *expanded.read();
    rsx! {
        div { class: "msg-recalled-wrap",
            div { class: "msg-recalled",
                Icon { name: "undo".to_string(), size: 13 }
                span { "{t(lang, \"Tin nhắn đã được thu hồi\", \"Message recalled\")}" }
                if orig.is_some() && !reveal_all {
                    button {
                        class: "msg-recalled-toggle",
                        r#type: "button",
                        onclick: move |e| {
                            e.stop_propagation();
                            let next = !*expanded.read();
                            expanded.set(next);
                        },
                        if *expanded.read() {
                            "{t(lang, \"Ẩn gốc\", \"Hide original\")}"
                        } else {
                            "{t(lang, \"Xem gốc\", \"View original\")}"
                        }
                    }
                }
            }
            if shown {
                if let Some(orig_txt) = orig {
                    div { class: "msg-recalled-orig",
                        EmojiText { text: orig_txt, size: 18 }
                    }
                }
            }
        }
    }
}

/// Nhãn fallback cho tin không render nổi ở dạng nào — thay vì `[chat.ecard]`
/// thô (lịch sử chào hỏi ban đầu hay dính), hiện nhãn đọc được theo ngôn ngữ.
fn kind_fallback_text(kind: &str) -> String {
    match kind {
        "chat.ecard" => tr("Lời chào", "Greeting").to_string(),
        "chat.webcontent" | "chat.webcontent.v2" | "webchat" => {
            tr("Thẻ nội dung", "Content card").to_string()
        }
        "chat.list.action" | "msginfo.actionlist" => {
            tr("Cập nhật hội thoại", "Conversation update").to_string()
        }
        other => format!("[{other}]"),
    }
}

#[cfg(test)]
mod link_tests {
    use super::kind_fallback_text;

    #[test]
    fn fallback_kind_ke_doc_duoc() {
        assert_eq!(kind_fallback_text("chat.ecard"), "Lời chào");
        assert_eq!(kind_fallback_text("webchat"), "Thẻ nội dung");
        assert_eq!(kind_fallback_text("chat.thing"), "[chat.thing]");
    }
}
