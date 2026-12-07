//! Popover tin nhắn: menu chuột phải custom (không dùng menu trình duyệt),
//! thanh cảm xúc nhanh, modal chi tiết cảm xúc.
//!
//! Tất cả popover `position: fixed` render ở tầng Shell → thoát khỏi hộp
//! overflow của `.messages`; toạ độ clamp/flip theo viewport (signal
//! `ui.viewport`, nạp từ probe input trong Shell).
//!
//! Danh sách mục menu là **pure function** theo tầng hội thoại (task:
//! `menu_items(&MenuCtx)`) — 1-1 đủ bộ, OA bỏ recall/forward/ghim (backend
//! từ chối), media thêm mở/copy-link/lưu về máy.

use dioxus::prelude::*;

use crate::api;
use crate::i18n::{t, Lang};
use crate::ui::common::{
    full_datetime, person_needs_profile_fetch, resolve_person_identity, Avatar, EmptyState, Icon,
    Modal, ReactGlyph,
};
use crate::Ui;

pub const MENU_W: f64 = 244.0;
pub const SUB_W: f64 = 268.0;
#[allow(dead_code)]
pub const BAR_W: f64 = 272.0;
pub const BAR_H: f64 = 40.0;
pub const EDGE: f64 = 8.0;
/// Kích thước ước lượng 1 mục menu / separator / padding dọc — dùng clamp
/// chiều cao thay vì hằng số cố định (số mục đổi theo tầng hội thoại).
pub const ITEM_H: f64 = 40.0;
pub const SEP_H: f64 = 12.0;
pub const PAD_H: f64 = 16.0;

/// (x, y) thô từ sự kiện chuột → (x, y) đã kẹp trong viewport.
fn clamp_pos(x: f64, y: f64, w: f64, h: f64, vw: f64, vh: f64) -> (f64, f64) {
    let cx = x.max(EDGE).min((vw - w - EDGE).max(EDGE));
    let cy = y.max(EDGE).min((vh - h - EDGE).max(EDGE));
    (cx, cy)
}

/// Chiều cao menu ước lượng: padding + mỗi mục `ITEM_H` + mỗi separator `SEP_H`.
pub fn menu_h(items: usize, seps: usize) -> f64 {
    PAD_H + items as f64 * ITEM_H + seps as f64 * SEP_H
}

// ---------------------------------------------------------------------------
// Model menu theo tầng hội thoại — pure, unit test được
// ---------------------------------------------------------------------------

/// Bối cảnh một tin nhắn khi mở menu.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct MenuCtx {
    pub mine: bool,
    pub system: bool,
    pub group: bool,
    pub oa: bool,
    /// Tin optimistic chưa có id server → các action gọi API bị ẩn.
    pub pending: bool,
    /// Đủ `msgId` + `cliMsgId` (backend thu hồi/xoá/ghim đòi cả hai).
    pub has_ids: bool,
    pub starred: bool,
    pub hidden: bool,
    pub has_reactions: bool,
    /// Media https có thể mở/copy-link/lưu (ảnh, gif, video, tệp, sticker, giọng).
    pub media: Option<MediaMenu>,
    /// Bình chọn nhóm (dùng cho "tạo bình chọn mới từ bình chọn này").
    pub poll: Option<api::PollInfo>,
}

/// Media của tin cho phần menu media.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaMenu {
    pub url: String,
    /// Nhãn tiếng Việt: ảnh / video / tệp / sticker / giọng nói / liên kết.
    pub label: &'static str,
    /// Gợi ý tên file khi "Lưu về máy".
    pub name: String,
    /// Cho phép "Lưu về máy" (link ngoài chỉ mở/copy, không tải HTML về).
    pub savable: bool,
}

/// Mục menu chuột phải gọn gàng (loại bỏ `reply`, `forward`, `react` đã nằm sẵn
/// trên thanh hover nổi ngoài bong bóng tin nhắn để tránh trùng lặp).
pub fn menu_items(ctx: &MenuCtx) -> Vec<&'static str> {
    if ctx.system {
        let mut out = vec!["copy", "detail"];
        if ctx.has_ids && !ctx.pending {
            out.push("delete");
        }
        return out;
    }
    let mut out = vec!["copy", "select"];
    if ctx.poll.is_some() {
        out.push("copypoll");
    }
    if ctx.media.is_some() {
        out.extend(["open", "copylink"]);
        if ctx.media.as_ref().is_some_and(|m| m.savable) {
            out.push("save");
        }
    }
    if !ctx.oa && ctx.has_ids {
        out.push("pin");
    }
    out.push("star");
    if ctx.has_reactions {
        out.push("viewreact");
    }
    out.push("detail");
    out.push("more");
    if ctx.has_ids && !ctx.pending {
        out.push("delete");
    }
    out
}

/// Tính vị trí `position: fixed` cho submenu "Tuỳ chọn khác":
/// tách ngang 6px sang phải (hoặc lật trái nếu tràn phải, không bao giờ đè lên menu chính)
/// và kẹp dọc trong `[EDGE, vh - sub_h - EDGE]` để không bao giờ bị cắt mục cuối ("Thu hồi").
pub fn clamp_submenu_pos(
    menu_x: f64,
    menu_y: f64,
    more_idx: usize,
    sub_w: f64,
    sub_h: f64,
    vw: f64,
    vh: f64,
) -> (f64, f64, bool) {
    let gap = 6.0;
    let flip = menu_x + MENU_W + gap + sub_w > vw - EDGE;
    let sub_x = if flip {
        (menu_x - sub_w - gap).max(EDGE)
    } else {
        (menu_x + MENU_W + gap).min((vw - sub_w - EDGE).max(EDGE))
    };
    let anchor_y = menu_y + PAD_H * 0.5 + more_idx as f64 * ITEM_H;
    let sub_y = anchor_y.min((vh - sub_h - EDGE).max(EDGE)).max(EDGE);
    (sub_x, sub_y, flip)
}

/// Mục trong submenu "Tuỳ chọn khác" (thứ tự Zalo: lưu docs, nhắc hẹn, ẩn tin, thùng rác, thu hồi).
pub fn more_items(ctx: &MenuCtx) -> Vec<&'static str> {
    let mut out = vec!["savedoc"];
    if !ctx.system {
        out.push("remind");
        out.push("hidemsg");
        out.push("trashmsg");
    }
    // Thu hồi chỉ với tin mình gửi, đủ id, kênh 1-1/nhóm (OA trả 211).
    if ctx.mine && !ctx.oa && !ctx.system && ctx.has_ids && !ctx.pending {
        out.push("recall");
    }
    out
}

/// Thông tin media menu từ tin (sticker → URL sprite; ảnh/gif/video/tệp/giọng →
/// attachment; link ngoài → chỉ mở/copy).
pub fn media_menu_of(m: &crate::api::Message) -> Option<MediaMenu> {
    if let Some((id, _)) = m.sticker {
        let url = crate::ui::bubbles::sticker_src(id);
        if !url.is_empty() {
            return Some(MediaMenu {
                url,
                label: "sticker",
                name: format!("sticker-{id}"),
                savable: true,
            });
        }
        return None;
    }
    let a = m.attachment.as_ref()?;
    let (url, label, savable) = match a.kind.as_str() {
        "image" | "gif" => (pick_media_url(a), "ảnh", true),
        "video" => (pick_media_url(a), "video", true),
        "file" => (pick_media_url(a), "tệp", true),
        "voice" => (pick_media_url(a), "giọng nói", true),
        "link" => (a.url.clone(), "liên kết", false),
        _ => return None,
    };
    if url.is_empty() || !url.starts_with("https://") {
        return None;
    }
    // Ưu tiên link GỐC trong content (href/hdUrl/rawUrl) cho mở/lưu — att.url
    // của ảnh là thumbnail hiển thị. Rớt về thumb khi content không có.
    let url = original_media_url(&m.raw).unwrap_or(url);
    let name = media_file_name(a, label, &url);
    Some(MediaMenu {
        url,
        label,
        name,
        savable,
    })
}

/// Link gốc ảnh/video trong content JSON (`href` | `hdUrl` | `rawUrl`), chỉ
/// nhận https. Dùng cho "Mở" / "Lưu về máy" thay vì thumbnail hiển thị.
fn original_media_url(raw: &str) -> Option<String> {
    let t = raw.trim_start();
    if !t.starts_with('{') {
        return None;
    }
    let v = serde_json::from_str::<serde_json::Value>(t).ok()?;
    for k in ["href", "hdUrl", "rawUrl"] {
        if let Some(s) = v.get(k).and_then(|x| x.as_str()) {
            let s = s.trim();
            if s.starts_with("https://") {
                return Some(s.to_string());
            }
        }
    }
    None
}

/// URL tốt nhất của attachment (ảnh: url đã là thumb/href từ parser).
fn pick_media_url(a: &crate::api::Attachment) -> String {
    if a.url.is_empty() {
        a.thumb.clone()
    } else {
        a.url.clone()
    }
}

/// Gợi ý tên file: tên tệp thật nếu attachment có; ngược lại đuôi từ URL tự
/// ghép (sanitize ở backend sẽ rơi về `media.<ext>`).
fn media_file_name(a: &crate::api::Attachment, label: &str, url: &str) -> String {
    let t = a.title.trim();
    if !t.is_empty()
        && !t.starts_with('[')
        && t.rsplit_once('.').is_some_and(|(b, e)| {
            !b.is_empty() && e.len() <= 8 && e.chars().all(|c| c.is_ascii_alphanumeric())
        })
    {
        return t.to_string();
    }
    // Đoạn cuối URL thường là tên file gốc trên CDN.
    let seg = url
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .rsplit('/')
        .next()
        .unwrap_or("");
    if !seg.is_empty() && seg.contains('.') {
        return seg.to_string();
    }
    format!("{label}-zalo")
}

// ---------------------------------------------------------------------------

fn close_menu(mut ui: Ui) {
    ui.msg_menu.set(None);
    ui.menu_more.set(false);
}

/// Điểm danh một hành động menu theo mã tĩnh (đóng menu trước khi chạy).
/// `(x, y)` là toạ độ menu đã clamp — dùng neo thanh cảm xúc khi "react".
fn run_action(mut ui: Ui, idx: usize, flag: &'static str, x: f64, y: f64) {
    close_menu(ui);
    let media = ui
        .messages
        .read()
        .get(idx)
        .cloned()
        .and_then(|m| media_menu_of(&m));
    match flag {
        "reply" => crate::reply_to_msg(ui, idx),
        "forward" => ui.forward_for.set(Some(idx)),
        "copy" => crate::copy_msg(ui, idx),
        "select" => crate::enter_select_mode(ui, idx),
        "pin" => crate::pin_msg(ui, idx),
        "star" => crate::star_msg(ui, idx),
        "remind" => crate::remind_msg(ui, idx),
        "todo" => crate::todo_from_msg(ui, idx),
        "recall" => crate::recall_msg(ui, idx),
        "delete" => crate::delete_msg(ui, idx),
        "detail" => crate::open_msg_detail(ui, idx),
        "react" => {
            // Menu vừa đóng → mở ngay thanh 6 cảm xúc nhanh neo tại chỗ cũ.
            ui.react_at.set((x, y));
            ui.react_for.set(Some(idx));
        }
        "react_detail" => ui.react_detail.set(Some(idx)),
        "open" => {
            if let Some(mm) = media {
                if mm.savable {
                    crate::open_or_download_file(ui, mm.url, mm.name, String::new(), true);
                } else {
                    crate::open_external(&mm.url);
                }
            }
        }
        "copylink" => {
            if let Some(mm) = media {
                crate::copy_text(ui, mm.url);
            }
        }
        "save" => {
            if let Some(mm) = media {
                if mm.savable {
                    crate::open_or_download_file(ui, mm.url, mm.name, String::new(), false);
                }
            }
        }
        "savedoc" => {
            match crate::resolve_cloud_id(&ui) {
                Some(cid) => crate::forward_many_now(ui, idx, vec![cid], String::new(), None),
                None => crate::toast(
                    ui,
                    t(
                        ui.lang(),
                        "Chưa tìm thấy hội thoại Cloud / My Documents",
                        "Cloud / My Documents chat not found",
                    ),
                    true,
                ),
            }
        }
        "hidemsg" => {
            let currently_hidden = ui
                .messages
                .read()
                .get(idx)
                .map(|m| m.hidden)
                .unwrap_or(false);
            crate::toggle_msg_hidden_now(ui, idx, !currently_hidden);
        }
        "trashmsg" => {
            crate::trash_msg_now(ui, idx);
        }
        _ => {}
    }
}

/// Menu chuột phải / ⋯ của tin nhắn.
#[component]
pub fn MessageMenu(ui: Ui) -> Element {
    let lang = ui.lang();
    let Some((idx, raw_x, raw_y)) = *ui.msg_menu.read() else {
        return rsx! {};
    };
    let Some(m) = ui.messages.read().get(idx).cloned() else {
        return rsx! {};
    };
    let (vw, vh) = *ui.viewport.read();
    let (vw, vh) = (
        if vw <= 0.0 { 1280.0 } else { vw },
        if vh <= 0.0 { 800.0 } else { vh },
    );

    // Bối cảnh menu theo tầng hội thoại + loại tin.
    let active_id = ui.active.read().clone();
    let thread = active_id
        .as_ref()
        .and_then(|id| ui.threads.read().iter().find(|t| t.id == *id).cloned());
    let has_ids = !m.id.is_empty() && !m.cli_id.is_empty();
    let ctx = MenuCtx {
        mine: m.mine,
        system: crate::ui::rows::is_system(&m),
        group: thread.as_ref().map(|t| t.group).unwrap_or(false),
        oa: thread.as_ref().map(|t| t.oa).unwrap_or(false),
        pending: m.pending,
        has_ids,
        starred: m.starred,
        hidden: m.hidden,
        has_reactions: !m.reactions.is_empty(),
        media: media_menu_of(&m),
        poll: crate::ui::bubbles::poll_of(&m),
    };
    let items = menu_items(&ctx);
    let seps = 1; // trước mục "Xóa chỉ ở phía tôi"
    let h = menu_h(items.len(), seps);
    let (x, y) = clamp_pos(raw_x + 4.0, raw_y + 4.0, MENU_W, h, vw, vh);
    let sub_list = more_items(&ctx);
    let sub_seps = usize::from(sub_list.contains(&"recall"));
    let sub_h = menu_h(sub_list.len(), sub_seps);
    let more_idx = items.iter().position(|f| *f == "more").unwrap_or(items.len().saturating_sub(2));
    let (sub_x, sub_y, sub_flip) = clamp_submenu_pos(x, y, more_idx, SUB_W, sub_h, vw, vh);
    let more = *ui.menu_more.read();

    let item = |flag: &'static str| {
        let ui = ui;
        move |e: MouseEvent| {
            e.stop_propagation();
            run_action(ui, idx, flag, x, y);
        }
    };

    rsx! {
        div {
            class: "ctx-backdrop",
            onclick: move |_| close_menu(ui),
            oncontextmenu: move |e| {
                e.prevent_default();
                close_menu(ui);
            },
        }
        div {
            class: "ctx-menu",
            role: "menu",
            style: "left:{x}px;top:{y}px;width:{MENU_W}px",
            onclick: move |e| e.stop_propagation(),
            oncontextmenu: move |e| e.stop_propagation(),

            for flag in items {
                {match flag {
                    "reply" => rsx! {
                        MenuItem { icon: "reply", label: t(lang, "Trả lời", "Reply").to_string(), onpick: item("reply"), onhover: move |_| { let mut ui = ui; ui.menu_more.set(false); } }
                    },
                    "forward" => rsx! {
                        MenuItem { icon: "share", label: t(lang, "Chia sẻ", "Forward").to_string(), onpick: item("forward"), onhover: move |_| { let mut ui = ui; ui.menu_more.set(false); } }
                    },
                    "copy" => rsx! {
                        MenuItem { icon: "copy", label: t(lang, "Copy tin nhắn", "Copy message").to_string(), onpick: item("copy"), onhover: move |_| { let mut ui = ui; ui.menu_more.set(false); } }
                    },
                    "select" => rsx! {
                        MenuItem { icon: "check", label: t(lang, "Chọn nhiều tin nhắn", "Select multiple messages").to_string(), onpick: item("select"), onhover: move |_| { let mut ui = ui; ui.menu_more.set(false); } }
                    },
                    "copypoll" => {
                        let poll = ctx.poll.clone().unwrap_or_default();
                        rsx! {
                            MenuItem {
                                icon: "tools",
                                label: t(lang, "Tạo bình chọn tương tự", "Create similar poll").to_string(),
                                onhover: move |_| { let mut ui = ui; ui.menu_more.set(false); },
                                onpick: {
                                    move |e: MouseEvent| {
                                        e.stop_propagation();
                                        close_menu(ui);
                                        crate::poll_copy_new(ui, poll.clone());
                                    }
                                },
                            }
                        }
                    }
                    "open" => {
                        let media_lbl = match ctx.media.as_ref().map(|mm| mm.label) {
                            Some("ảnh") => t(lang, "ảnh", "photo"),
                            Some("video") => t(lang, "video", "video"),
                            Some("tệp") => t(lang, "tệp", "file"),
                            Some("sticker") => t(lang, "sticker", "sticker"),
                            Some("giọng nói") => t(lang, "giọng nói", "voice message"),
                            Some("liên kết") => t(lang, "liên kết", "link"),
                            _ => t(lang, "media", "media"),
                        };
                        rsx! {
                            MenuItem {
                                icon: "play",
                                label: format!("{} {media_lbl}", t(lang, "Mở", "Open")),
                                onpick: item("open"),
                                onhover: move |_| { let mut ui = ui; ui.menu_more.set(false); },
                            }
                        }
                    }
                    "copylink" => rsx! {
                        MenuItem { icon: "link", label: t(lang, "Copy liên kết", "Copy link").to_string(), onpick: item("copylink"), onhover: move |_| { let mut ui = ui; ui.menu_more.set(false); } }
                    },
                    "save" => rsx! {
                        MenuItem { icon: "download", label: t(lang, "Lưu về máy", "Save to device").to_string(), onpick: item("save"), onhover: move |_| { let mut ui = ui; ui.menu_more.set(false); } }
                    },
                    "pin" => rsx! {
                        MenuItem { icon: "pin", label: t(lang, "Ghim tin nhắn", "Pin message").to_string(), onpick: item("pin"), onhover: move |_| { let mut ui = ui; ui.menu_more.set(false); } }
                    },
                    "star" => rsx! {
                        MenuItem {
                            icon: "star",
                            label: if ctx.starred {
                                t(lang, "Bỏ đánh dấu", "Unstar message").to_string()
                            } else {
                                t(lang, "Đánh dấu tin nhắn", "Star message").to_string()
                            },
                            onpick: item("star"),
                            onhover: move |_| { let mut ui = ui; ui.menu_more.set(false); },
                        }
                    },
                    "react" => rsx! {
                        MenuItem { icon: "smile", label: t(lang, "Thả cảm xúc", "React").to_string(), onpick: item("react"), onhover: move |_| { let mut ui = ui; ui.menu_more.set(false); } }
                    },
                    "viewreact" => rsx! {
                        MenuItem { icon: "smile", label: t(lang, "Xem cảm xúc", "View reactions").to_string(), onpick: item("react_detail"), onhover: move |_| { let mut ui = ui; ui.menu_more.set(false); } }
                    },
                    "detail" => rsx! {
                        MenuItem { icon: "detail", label: t(lang, "Xem chi tiết", "View details").to_string(), onpick: item("detail"), onhover: move |_| { let mut ui = ui; ui.menu_more.set(false); } }
                    },
                    "more" => rsx! {
                        div {
                            class: "ctx-sub-wrap",
                            onmouseenter: move |_| {
                                let mut ui = ui;
                                ui.menu_more.set(true);
                            },
                            button {
                                class: if more { "ctx-item more-toggle active" } else { "ctx-item more-toggle" },
                                r#type: "button",
                                role: "menuitem",
                                aria_expanded: more,
                                aria_haspopup: "menu",
                                onclick: move |e| {
                                    e.stop_propagation();
                                    let mut ui = ui;
                                    ui.menu_more.set(true);
                                },
                                Icon { name: "more".to_string(), size: 17 }
                                span { "{t(lang, \"Tuỳ chọn khác\", \"More options\")}" }
                                span { class: if more { "ctx-chev open" } else { "ctx-chev" },
                                    Icon { name: "chevron-right".to_string(), size: 13 }
                                }
                            }
                        }
                    },
                    "delete" => rsx! {
                        div { class: "ctx-sep" }
                        button {
                            class: "ctx-item danger",
                            r#type: "button",
                            role: "menuitem",
                            onmouseenter: move |_| {
                                let mut ui = ui;
                                ui.menu_more.set(false);
                            },
                            onclick: item("delete"),
                            Icon { name: "trash".to_string(), size: 17 }
                            span { "{t(lang, \"Xóa chỉ ở phía tôi\", \"Delete for me only\")}" }
                        }
                    },
                    _ => rsx! {},
                }}
            }
        }
        // Submenu render ở tầng gốc (cùng cấp với `.ctx-menu`) để `position: fixed`
        // luôn neo theo viewport — không bao giờ bị containing-block từ animation
        // của `.ctx-menu` đẩy lệch toạ độ hay mất khi rê qua khe 6px.
        if more {
            div {
                class: if sub_flip { "ctx-sub flip" } else { "ctx-sub" },
                style: "left:{sub_x}px;top:{sub_y}px;width:{SUB_W}px",
                role: "menu",
                aria_label: "{t(lang, \"Tuỳ chọn khác\", \"More options\")}",
                onclick: move |e| e.stop_propagation(),
                oncontextmenu: move |e| e.stop_propagation(),
                for mflag in sub_list.iter().copied() {
                    {match mflag {
                        "savedoc" => rsx! {
                            MenuItem { icon: "save", label: t(lang, "Lưu vào My Documents", "Save to My Documents").to_string(), onpick: item("savedoc") }
                        },
                        "remind" => rsx! {
                            MenuItem { icon: "bell", label: t(lang, "Tạo nhắc hẹn (+10′)", "Create reminder (+10m)").to_string(), onpick: item("remind") }
                        },
                        "hidemsg" => rsx! {
                            MenuItem {
                                icon: if ctx.hidden { "eye" } else { "eye-off" },
                                label: if ctx.hidden {
                                    t(lang, "Bỏ ẩn tin nhắn", "Unhide message").to_string()
                                } else {
                                    t(lang, "Ẩn tin nhắn", "Hide message").to_string()
                                },
                                onpick: item("hidemsg"),
                            }
                        },
                        "trashmsg" => rsx! {
                            MenuItem {
                                icon: "trash",
                                label: t(lang, "Chuyển vào Thùng rác", "Move to Trash").to_string(),
                                onpick: item("trashmsg"),
                            }
                        },
                        "recall" => rsx! {
                            div { class: "ctx-sep" }
                            button {
                                class: "ctx-item",
                                r#type: "button",
                                role: "menuitem",
                                onclick: item("recall"),
                                Icon { name: "undo".to_string(), size: 17 }
                                span { "{t(lang, \"Thu hồi\", \"Recall\")}" }
                            }
                        },
                        _ => rsx! {},
                    }}
                }
            }
        }
    }
}

#[component]
fn MenuItem(
    icon: String,
    label: String,
    onpick: EventHandler<MouseEvent>,
    #[props(optional)] onhover: Option<EventHandler<MouseEvent>>,
) -> Element {
    rsx! {
        button {
            class: "ctx-item",
            r#type: "button",
            role: "menuitem",
            onmouseenter: move |e| {
                if let Some(cb) = &onhover {
                    cb.call(e);
                }
            },
            onclick: move |e| {
                e.stop_propagation();
                onpick.call(e);
            },
            Icon { name: icon, size: 17 }
            span { "{label}" }
        }
    }
}

/// Modal chi tiết cảm xúc (danh sách người thả theo từng loại, kèm avatar + resolve tên đầy đủ).
#[component]
pub fn ReactionDetail(ui: Ui) -> Element {
    let lang = ui.lang();
    let mut resolved = use_signal(std::collections::HashMap::<String, api::UserMini>::new);
    let mut last_fetch_key = use_signal(String::new);

    let Some(idx) = *ui.react_detail.read() else {
        return rsx! {};
    };
    let Some(m) = ui.messages.read().get(idx).cloned() else {
        return rsx! {};
    };
    let active_id = ui.active.read().clone();
    let (peer_name, is_group) = active_id
        .as_ref()
        .and_then(|id| ui.threads.read().iter().find(|t| t.id == *id).cloned())
        .map(|t| (t.name.clone(), t.group))
        .unwrap_or_default();
    let uid = ui.my_uid.read().clone();
    let _gi_ver = ui.group_info.read().members.len();
    let groups = crate::reaction::reaction_groups(&m);
    let raw_people = crate::reaction::reaction_people(&m, &uid, &peer_name, is_group);
    let total = crate::reaction::reaction_total(&m);

    let extra_map = resolved.read().clone();
    let mut missing_uids: Vec<String> = Vec::new();
    let people: Vec<(String, String, String, Vec<(String, usize)>)> = raw_people
        .into_iter()
        .map(|p| {
            let (mut name, avatar) = resolve_person_identity(ui, &p.uid, &p.name, &extra_map);
            if p.uid == uid {
                let you_lbl = t(lang, "Bạn", "You");
                if name.is_empty() || api::looks_unresolved_uid_name(&name, &p.uid) {
                    name = you_lbl.to_string();
                } else if name != you_lbl && !name.contains(&format!("({you_lbl})")) {
                    name = format!("{name} ({you_lbl})");
                }
            } else if person_needs_profile_fetch(&p.uid, &name, &avatar) {
                missing_uids.push(p.uid.clone());
            }
            (p.uid, name, avatar, p.counts)
        })
        .collect();

    if !missing_uids.is_empty() {
        let mut sorted_ids = missing_uids.clone();
        sorted_ids.sort();
        sorted_ids.dedup();
        let key = format!("{}:{idx}:{}", active_id.as_deref().unwrap_or(""), sorted_ids.join(","));
        if *last_fetch_key.peek() != key {
            last_fetch_key.set(key);
            spawn(async move {
                let fetched = api::resolve_user_profiles_batch(sorted_ids).await;
                if !fetched.is_empty() {
                    let mut map = resolved.peek().clone();
                    let mut changed = false;
                    for (k, v) in fetched {
                        if map.get(&k) != Some(&v) {
                            map.insert(k, v);
                            changed = true;
                        }
                    }
                    if changed {
                        resolved.set(map);
                    }
                }
            });
        }
    }

    rsx! {
        Modal {
            title: t(lang, "Cảm xúc", "Reactions").to_string(),
            on_close: move |_| {
                let mut ui = ui;
                ui.react_detail.set(None);
            },
            if groups.is_empty() {
                EmptyState { text: t(lang, "Chưa có cảm xúc", "No reactions yet").to_string(), icon: "smile".to_string() }
            } else {
                div { class: "react-modal-grid",
                    div { class: "react-summary",
                        div { class: "react-total", "{total} {t(lang, \"lượt cảm xúc\", \"reactions\")}" }
                        for group in groups {
                            div { class: "react-summary-line", key: "{group.icon}",
                                ReactGlyph { code: group.icon.clone(), size: 20 }
                                span { class: "react-count", "{group.count}" }
                            }
                        }
                    }
                    div { class: "react-people",
                        div { class: "react-people-title", "{t(lang, \"Người tham gia\", \"Participants\")}" }
                        for (p_uid, p_name, p_avatar, p_counts) in people {
                            div {
                                class: "react-person",
                                key: "{p_uid}",
                                onclick: {
                                    let p_uid = p_uid.clone();
                                    let p_name = p_name.clone();
                                    let p_avatar = p_avatar.clone();
                                    move |_| {
                                        if !p_uid.is_empty() && p_uid != "0" {
                                            crate::open_person_card(
                                                ui,
                                                api::GroupMember {
                                                    uid: p_uid.clone(),
                                                    name: p_name.clone(),
                                                    avatar: p_avatar.clone(),
                                                    ..Default::default()
                                                },
                                            );
                                        }
                                    }
                                },
                                div { class: "react-person-who",
                                    Avatar { src: p_avatar.clone(), name: p_name.clone(), size: 30, group: false }
                                    div { class: "react-person-name", "{p_name}" }
                                }
                                div { class: "react-person-icons",
                                    for (code, cnt) in p_counts {
                                        span { key: "{code}", class: "react-person-icon",
                                            ReactGlyph { code, size: 18 }
                                            if cnt > 1 {
                                                span { class: "react-person-cnt", "×{cnt}" }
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

/// Modal Thông tin tin nhắn chuẩn Zalo PC: preview tin, thời gian gửi, tình trạng
/// máy chủ, danh sách người Đã xem & Đã nhận từ `getStatusMsg` (12016/12017) + WS.
#[component]
pub fn MessageDetail(ui: Ui) -> Element {
    let lang = ui.lang();
    let Some(det) = ui.msg_detail.read().clone() else {
        return rsx! {};
    };
    let Some(m) = ui.messages.read().get(det.idx).cloned() else {
        return rsx! {};
    };
    let active_id = ui.active.read().clone();
    let thread = active_id
        .as_ref()
        .and_then(|id| ui.threads.read().iter().find(|t| t.id == *id).cloned());
    let peer_name = thread.as_ref().map(|t| t.name.clone()).unwrap_or_default();
    let peer_avatar = thread.as_ref().map(|t| t.avatar.clone()).unwrap_or_default();
    let is_group = thread.as_ref().map(|t| t.group).unwrap_or(false);
    let is_cloud = thread.as_ref().map(|t| t.cloud).unwrap_or(false);
    let my_uid = ui.my_uid.read().clone();
    let me_name = ui.me.read().name.clone();
    let me_avatar = ui.me.read().avatar.clone();
    let group_members: Vec<api::GroupMember> = if is_group {
        let gi = ui.group_info.read();
        if active_id.as_deref() == Some(gi.id.as_str()) {
            gi.members.clone()
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };

    let report = api::classify_msg_receipts(
        &m,
        &det.entries,
        &my_uid,
        &peer_name,
        &peer_avatar,
        is_group,
        &group_members,
    );
    let sender_name = if m.mine {
        let you = t(lang, "Bạn", "You");
        if me_name.is_empty() { you.to_string() } else { format!("{me_name} ({you})") }
    } else if !m.sender.is_empty() {
        m.sender.clone()
    } else if !peer_name.is_empty() {
        peer_name.clone()
    } else {
        t(lang, "Đối phương", "Recipient").to_string()
    };
    let sender_avatar = if m.mine {
        me_avatar
    } else if is_group {
        group_members
            .iter()
            .find(|gm| {
                (!m.sender_uid.is_empty() && gm.uid == m.sender_uid)
                    || (!m.sender.is_empty() && gm.name == m.sender)
            })
            .map(|gm| gm.avatar.clone())
            .unwrap_or_default()
    } else {
        peer_avatar.clone()
    };
    let preview = api::preview_text(&m);
    let sent_at = full_datetime(m.ts);
    let status_cls = match report.overall {
        "Đã xem" => "md-badge seen",
        "Đã nhận" => "md-badge delivered",
        "Gửi thất bại" => "md-badge failed",
        "Đang gửi…" => "md-badge pending",
        _ => "md-badge sent",
    };
    let overall_label = match report.overall {
        "Đã xem" => t(lang, "Đã xem", "Seen"),
        "Đã nhận" => t(lang, "Đã nhận", "Delivered"),
        "Gửi thất bại" => t(lang, "Gửi thất bại", "Failed to send"),
        "Đang gửi…" => t(lang, "Đang gửi…", "Sending…"),
        "Đã gửi" => t(lang, "Đã gửi", "Sent"),
        other => other,
    };

    rsx! {
        Modal {
            title: t(lang, "Thông tin tin nhắn", "Message details").to_string(),
            on_close: move |_| {
                let mut ui = ui;
                ui.msg_detail.set(None);
            },
            div { class: "md-wrap",
                // 1) Khối preview tin nhắn + thời gian gửi + trạng thái
                div { class: "md-preview",
                    div { class: "md-preview-head",
                        Avatar { src: sender_avatar, name: sender_name.clone(), size: 32, group: false }
                        div { class: "md-preview-meta",
                            div { class: "md-preview-who", "{sender_name}" }
                            div { class: "md-preview-time", "{sent_at}" }
                        }
                        span { class: "{status_cls}", "{overall_label}" }
                    }
                    div { class: "md-preview-body", "{preview}" }
                }

                // 2) Trạng thái đồng bộ danh sách người xem
                if det.loading {
                    div { class: "md-loading",
                        span { class: "spin-dot" }
                        span { "{t(lang, \"Đang cập nhật trạng thái…\", \"Updating status…\")}" }
                    }
                } else if det.error.is_some() {
                    div { class: "md-warn", "{t(lang, \"Chưa thể cập nhật trạng thái lúc này\", \"Unable to update status right now\")}" }
                }

                // 3) Danh sách người Đã xem / Đã nhận / Chưa xem (tin đi 1-1 và mọi tin trong nhóm)
                if (m.mine || is_group) && !is_cloud {
                    div { class: "md-sec",
                        div { class: "md-sec-head",
                            Icon { name: "check-double".to_string(), size: 14 }
                            span { "{t(lang, \"Đã xem\", \"Seen\")} ({report.seen.len()})" }
                        }
                        if report.seen.is_empty() {
                            div { class: "md-empty", "{t(lang, \"Chưa có ai xem tin nhắn này\", \"No one has seen this message yet\")}" }
                        } else {
                            div { class: "md-people-grid",
                                for u in report.seen {
                                    {
                                        let person = api::GroupMember {
                                            uid: u.uid.clone(),
                                            global: String::new(),
                                            name: u.name.clone(),
                                            avatar: u.avatar.clone(),
                                            admin: false,
                                        };
                                        rsx! {
                                            button {
                                                key: "seen-{u.uid}",
                                                class: "md-person",
                                                r#type: "button",
                                                title: "{t(lang, \"Xem hồ sơ\", \"View profile\")} {u.name}",
                                                onclick: move |_| {
                                                    let mut ui = ui;
                                                    ui.msg_detail.set(None);
                                                    ui.person_card.set(Some(person.clone()));
                                                },
                                                Avatar { src: u.avatar.clone(), name: u.name.clone(), size: 30, group: false }
                                                span { class: "md-person-name", "{u.name}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    div { class: "md-sec",
                        div { class: "md-sec-head",
                            Icon { name: "check".to_string(), size: 14 }
                            span { "{t(lang, \"Đã nhận\", \"Delivered\")} ({report.delivered.len()})" }
                        }
                        if report.delivered.is_empty() {
                            div { class: "md-empty", "{t(lang, \"Không có người nhận đang chờ xem\", \"No recipients waiting to view\")}" }
                        } else {
                            div { class: "md-people-grid",
                                for u in report.delivered {
                                    {
                                        let person = api::GroupMember {
                                            uid: u.uid.clone(),
                                            global: String::new(),
                                            name: u.name.clone(),
                                            avatar: u.avatar.clone(),
                                            admin: false,
                                        };
                                        rsx! {
                                            button {
                                                key: "deliv-{u.uid}",
                                                class: "md-person",
                                                r#type: "button",
                                                title: "{t(lang, \"Xem hồ sơ\", \"View profile\")} {u.name}",
                                                onclick: move |_| {
                                                    let mut ui = ui;
                                                    ui.msg_detail.set(None);
                                                    ui.person_card.set(Some(person.clone()));
                                                },
                                                Avatar { src: u.avatar.clone(), name: u.name.clone(), size: 30, group: false }
                                                span { class: "md-person-name", "{u.name}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    if is_group && !report.unseen.is_empty() {
                        div { class: "md-sec",
                            div { class: "md-sec-head",
                                Icon { name: "clock".to_string(), size: 14 }
                                span { "{t(lang, \"Chưa xem\", \"Not seen\")} ({report.unseen.len()})" }
                            }
                            div { class: "md-people-grid",
                                for u in report.unseen {
                                    {
                                        let person = api::GroupMember {
                                            uid: u.uid.clone(),
                                            global: String::new(),
                                            name: u.name.clone(),
                                            avatar: u.avatar.clone(),
                                            admin: false,
                                        };
                                        rsx! {
                                            button {
                                                key: "unseen-{u.uid}",
                                                class: "md-person",
                                                r#type: "button",
                                                title: "{t(lang, \"Xem hồ sơ\", \"View profile\")} {u.name}",
                                                onclick: move |_| {
                                                    let mut ui = ui;
                                                    ui.msg_detail.set(None);
                                                    ui.person_card.set(Some(person.clone()));
                                                },
                                                Avatar { src: u.avatar.clone(), name: u.name.clone(), size: 30, group: false }
                                                span { class: "md-person-name", "{u.name}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                } else if is_cloud {
                    div { class: "md-empty", "{t(lang, \"Cloud của tôi — tin nhắn đồng bộ riêng trên các thiết bị của bạn.\", \"My Cloud — messages synced privately across your devices.\")}" }
                }
            }
        }
    }
}

/// Kho cảm xúc mở rộng chuẩn Zalo (100% mã khớp sprite `emoji-map.json`) khi bấm `+`.
const EXTRA_REACTIONS: &[(&str, &str, &str)] = &[
    ("/-heart", "Tim", "Heart"),
    ("/-strong", "Like", "Like"),
    (":>", "Haha", "Haha"),
    (":o", "Wow", "Wow"),
    (":-((", "Buồn", "Sad"),
    (":-h", "Phẫn nộ", "Angry"),
    (":))", "Cười lăn", "ROFL"),
    (":D", "Cười tươi", "Grin"),
    (":)", "Mỉm cười", "Smile"),
    (";-)", "Nháy mắt", "Wink"),
    (":P", "Lè lưỡi", "Tongue"),
    ("B-)", "Ngầu", "Cool"),
    (":$", "Ngại", "Shy"),
    ("x-)", "Mê mẩn", "In love"),
    (":*", "Hôn", "Kiss"),
    (":')", "Rưng rưng", "Touched"),
    ("/-showlove", "Yêu thích", "Love"),
    ("/-loveu", "Thương", "Care"),
    ("/-rose", "Hoa hồng", "Rose"),
    ("/-fade", "Hoa héo", "Wilted rose"),
    ("/-beer", "Bia", "Beer"),
    ("/-coffee", "Cà phê", "Coffee"),
    ("/-cake", "Bánh kem", "Cake"),
    ("/-bd", "Quà tặng", "Gift"),
    ("/-ok", "OK", "OK"),
    ("/-thanks", "Cảm ơn", "Thanks"),
    (":handclap", "Vỗ tay", "Clap"),
    ("/-v", "Chiến thắng", "Victory"),
    ("/-punch", "Cố lên", "Cheer up"),
    ("/-share", "Chia sẻ", "Share"),
    ("/-weak", "Không thích", "Dislike"),
    ("/-bome", "Bom", "Bomb"),
    ("/-li", "Sét", "Lightning"),
    ("/-shit", "Hài hước", "Funny"),
    (":-bye", "Tạm biệt", "Bye"),
    (":-dig", "Ngạc nhiên", "Surprised"),
];

fn reaction_label_for(code: &str, lang: Lang) -> &'static str {
    let norm = crate::reaction::norm_icon(code);
    EXTRA_REACTIONS
        .iter()
        .find(|(c, _, _)| crate::reaction::norm_icon(c) == norm)
        .map(|(_, vi, en)| t(lang, vi, en))
        .unwrap_or_else(|| t(lang, "Cảm xúc", "Reaction"))
}

/// Chiều cao thật của `QuickReactBar` expanded — nguồn đơn nhất khớp `app.css`:
/// `.quick-bar.expanded` padding 8×2, `.quick-row` 34, `.quick-editor` margin-top 8
/// + padding-top 8 + border 1, `.quick-ed-head` ~24, flex gap 8 giữa
/// head/chips/grid, `.quick-pchip` 34 gap 7 (7 ô/hàng ở width 328),
/// `.quick-more-grid` 6 cột × `.quick-more-tile` 34 gap 4.
/// Trước đây hardcode 318px trong khi nội dung thật ~444px → clamp đáy sai,
/// popup bị cắt mất đáy ngoài viewport.
fn quick_bar_expanded_h(bar_count: usize) -> f64 {
    const TILE: f64 = 34.0;
    let grid_rows = (EXTRA_REACTIONS.len() + 5) / 6;
    let grid_h = grid_rows as f64 * TILE + grid_rows.saturating_sub(1) as f64 * 4.0;
    let chips_rows = (bar_count.max(1) + 6) / 7;
    let chips_h = chips_rows as f64 * TILE + chips_rows.saturating_sub(1) as f64 * 7.0;
    16.0 + TILE + 17.0 + 24.0 + 8.0 + chips_h + 8.0 + grid_h
}

/// Thanh cảm xúc nhanh (fixed, clamp + lật xuống dưới nếu sát mép trên) CHỈ mở
/// khi chuột phải nút cảm xúc nhanh / bấm nút Chọn cảm xúc (không tự bung khi rê chuột).
/// - Click bất kỳ emoji nào: vừa thả +1 vừa đặt làm emoji mặc định cho nút spam nhanh.
/// - Bấm `+`: mở trình quản lý thanh cảm xúc cá nhân (thêm/xoá emoji khỏi thanh, tối đa 8) + chọn nhanh.
#[component]
pub fn QuickReactBar(ui: Ui) -> Element {
    let mut drag_idx = use_signal(|| Option::<usize>::None);
    let lang = ui.lang();
    let Some(idx) = *ui.react_for.read() else {
        return rsx! {};
    };
    let more_open = *ui.react_more_open.read();
    if !more_open && drag_idx.read().is_some() {
        drag_idx.set(None);
    }

    let (raw_x, raw_y) = *ui.react_at.read();
    let (vw, vh) = *ui.viewport.read();
    let (vw, vh) = (
        if vw <= 0.0 { 1280.0 } else { vw },
        if vh <= 0.0 { 800.0 } else { vh },
    );
    let uid = ui.my_uid.read().clone();
    let msgs = ui.messages.read();
    let mine_reacted = crate::reaction::my_reaction(&msgs, idx, &uid).is_some();
    let personal_bar: Vec<String> = {
        let cur = ui.shell_settings.read().quick_react_bar.clone();
        if cur.is_empty() {
            crate::system::window_state::default_quick_react_bar()
        } else {
            cur
        }
    };
    let active_spam = ui.quick_react_code.read().clone();
    let bar_w = if more_open {
        328.0
    } else {
        (personal_bar.len() as f64 * 37.0 + if mine_reacted { 94.0 } else { 58.0 }).max(240.0)
    };
    let compact_h = BAR_H + 8.0;
    let bar_h = if more_open {
        quick_bar_expanded_h(personal_bar.len())
    } else {
        compact_h
    };
    let compact_y = if raw_y < EDGE + 20.0 {
        raw_y + 42.0
    } else {
        raw_y - compact_h - 8.0
    };
    let flipped = raw_y < EDGE + 20.0;
    let target_y = if more_open {
        if compact_y + bar_h <= vh - EDGE {
            compact_y
        } else {
            (vh - bar_h - EDGE).max(EDGE)
        }
    } else {
        compact_y
    };
    let pos = clamp_pos(raw_x - bar_w * 0.5, target_y, bar_w, bar_h, vw, vh);
    let bar_cls = match (flipped, more_open) {
        (true, true) => "quick-bar flipped expanded",
        (true, false) => "quick-bar flipped",
        (false, true) => "quick-bar expanded",
        (false, false) => "quick-bar",
    };

    let close_bar = move |_| {
        let mut ui = ui;
        drag_idx.set(None);
        ui.react_more_open.set(false);
        ui.react_for.set(None);
    };

    rsx! {
        div {
            class: "ctx-backdrop",
            onmouseup: move |_| drag_idx.set(None),
            onclick: close_bar,
            oncontextmenu: move |e| {
                e.prevent_default();
                let mut ui = ui;
                drag_idx.set(None);
                ui.react_more_open.set(false);
                ui.react_for.set(None);
            },
        }
        div {
            class: "{bar_cls}",
            role: "menu",
            aria_label: "{t(lang, \"Chọn cảm xúc\", \"Choose reaction\")}",
            style: if more_open {
                format!("left:{}px;top:{}px;width:328px", pos.0, pos.1)
            } else {
                format!("left:{}px;top:{}px", pos.0, pos.1)
            },
            onmousedown: move |e| e.stop_propagation(),
            onmouseup: move |_| drag_idx.set(None),
            onclick: move |e| e.stop_propagation(),
            oncontextmenu: move |e| e.stop_propagation(),
            div { class: "quick-row",
                for (i, code) in personal_bar.iter().enumerate() {
                    {
                        let c_click = code.clone();
                        let label = reaction_label_for(code, lang);
                        let is_def = crate::reaction::norm_icon(code) == crate::reaction::norm_icon(&active_spam);
                        rsx! {
                            button {
                                key: "pb-{code}",
                                class: if is_def { "quick-react is-default" } else { "quick-react" },
                                style: "--ri:{i}",
                                r#type: "button",
                                role: "menuitem",
                                aria_label: "{label}",
                                onclick: move |_| {
                                    let mut ui = ui;
                                    drag_idx.set(None);
                                    ui.react_more_open.set(false);
                                    ui.react_for.set(None);
                                    crate::pick_reaction(ui, idx, &c_click);
                                },
                                oncontextmenu: {
                                    let c_def = code.clone();
                                    move |e: MouseEvent| {
                                        e.prevent_default();
                                        e.stop_propagation();
                                        crate::set_quick_react_default_only(ui, &c_def);
                                    }
                                },
                                span { class: "quick-tip", "{label}" }
                                ReactGlyph { code: code.clone(), size: 24 }
                            }
                        }
                    }
                }
                span { class: "quick-sep" }
                button {
                    class: if more_open { "quick-plus on" } else { "quick-plus" },
                    r#type: "button",
                    title: if more_open { t(lang, "Thu gọn", "Collapse") } else { t(lang, "Tuỳ chỉnh cảm xúc", "Customize reactions") },
                    aria_label: "{t(lang, \"Tuỳ chỉnh cảm xúc\", \"Customize reactions\")}",
                    onclick: move |e| {
                        e.stop_propagation();
                        let mut ui = ui;
                        let next = !*ui.react_more_open.read();
                        if !next {
                            drag_idx.set(None);
                        }
                        ui.react_more_open.set(next);
                    },
                    Icon { name: if more_open { "chevron-up".to_string() } else { "plus".to_string() }, size: 15 }
                }
                if mine_reacted {
                    button {
                        class: "quick-x",
                        r#type: "button",
                        title: "{t(lang, \"Gỡ cảm xúc\", \"Remove reaction\")}",
                        aria_label: "{t(lang, \"Bỏ cảm xúc\", \"Remove reaction\")}",
                        onclick: move |_| {
                            let mut ui = ui;
                            drag_idx.set(None);
                            ui.react_more_open.set(false);
                            ui.react_for.set(None);
                            crate::react_to(ui, idx, "");
                        },
                        Icon { name: "close".to_string(), size: 13 }
                    }
                }
            }
            if more_open {
                div { class: "quick-editor",
                    div { class: "quick-ed-head",
                        span { class: "quick-ed-title", "{t(lang, \"Thanh cảm xúc\", \"Reaction bar\")} ({personal_bar.len()}/8)" }
                        div { class: "quick-ed-right",
                            button {
                                class: "quick-ed-reset",
                                r#type: "button",
                                onclick: move |_| crate::reset_personal_quick_react(ui),
                                "{t(lang, \"Mặc định\", \"Default\")}"
                            }
                            button {
                                class: "quick-ed-close",
                                r#type: "button",
                                title: "{t(lang, \"Đóng\", \"Close\")}",
                                onclick: close_bar,
                                Icon { name: "close".to_string(), size: 13 }
                            }
                        }
                    }

                    // Hàng icon đang có trên thanh: kéo thả đổi vị trí + bấm × để xoá
                    div { class: "quick-personal-chips",
                        for (pos_i, code) in personal_bar.iter().enumerate() {
                            {
                                let c_rm = code.clone();
                                let can_rm = personal_bar.len() > 1;
                                let is_dragging = *drag_idx.read() == Some(pos_i);
                                rsx! {
                                    div {
                                        key: "pc-{code}",
                                        class: if is_dragging { "quick-pchip dragging" } else { "quick-pchip" },
                                        title: "{t(lang, \"Kéo để đổi vị trí\", \"Drag to reorder\")}",
                                        onmousedown: move |e| {
                                            e.stop_propagation();
                                            drag_idx.set(Some(pos_i));
                                        },
                                        onmouseenter: move |_| {
                                            let cur_drag = *drag_idx.read();
                                            if let Some(from) = cur_drag {
                                                if from != pos_i {
                                                    crate::reorder_personal_quick_react(ui, from, pos_i);
                                                    drag_idx.set(Some(pos_i));
                                                }
                                            }
                                        },
                                        ReactGlyph { code: code.clone(), size: 20 }
                                        if can_rm {
                                            button {
                                                class: "quick-pchip-rm",
                                                r#type: "button",
                                                title: "{t(lang, \"Xoá\", \"Remove\")}",
                                                onmousedown: move |e| e.stop_propagation(),
                                                onclick: move |e| {
                                                    e.stop_propagation();
                                                    crate::toggle_personal_quick_react(ui, &c_rm);
                                                },
                                                "×"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // 1 màn lưới tick trực tiếp: bấm để thêm / bớt vào thanh (không tự tắt)
                    div { class: "quick-more-grid",
                        for (code, vi_lbl, en_lbl) in EXTRA_REACTIONS.iter() {
                            {
                                let label = t(lang, vi_lbl, en_lbl);
                                let norm_c = crate::reaction::norm_icon(code);
                                let in_bar = personal_bar
                                    .iter()
                                    .any(|x| crate::reaction::norm_icon(x) == norm_c);
                                rsx! {
                                    button {
                                        key: "ex-{code}",
                                        class: if in_bar { "quick-more-tile in-bar" } else { "quick-more-tile" },
                                        r#type: "button",
                                        title: "{label}",
                                        onclick: move |e| {
                                            e.stop_propagation();
                                            crate::toggle_personal_quick_react(ui, code);
                                        },
                                        oncontextmenu: move |e| {
                                            e.prevent_default();
                                            e.stop_propagation();
                                            crate::set_quick_react_default_only(ui, code);
                                        },
                                        ReactGlyph { code: code.to_string(), size: 22 }
                                        if in_bar {
                                            span { class: "quick-tile-badge on", "✓" }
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

/// Menu chuột phải hội thoại trên Sidebar (chuẩn Zalo PC: ghim, chuyển Khác/Ưu tiên,
/// phân loại thẻ màu, đánh dấu chưa đọc, tắt thông báo theo thời gian, thêm vào nhóm,
/// ẩn trò chuyện, rời nhóm / xoá lịch sử hội thoại).
#[component]
pub fn ThreadContextMenu(ui: Ui) -> Element {
    let lang = ui.lang();
    let Some((tid, raw_x, raw_y)) = ui.thread_menu.read().clone() else {
        return rsx! {};
    };
    let Some(thread) = ui.threads.read().iter().find(|x| x.id == tid).cloned() else {
        return rsx! {};
    };
    let labels = ui.conv_labels.read().clone();
    let mute_sub = *ui.thread_mute_sub.read();
    let (vw, vh) = *ui.viewport.read();
    let (vw, vh) = (
        if vw <= 0.0 { 1280.0 } else { vw },
        if vh <= 0.0 { 800.0 } else { vh },
    );
    let est_h = if labels.is_empty() { 340.0 } else { 408.0 };
    let pos = clamp_pos(raw_x, raw_y, 248.0, est_h, vw, vh);
    let mute_row_idx = if labels.is_empty() { 3 } else { 5 };
    let mute_sub_h = menu_h(4, 0);
    let (sub_x, sub_y, sub_flip) =
        clamp_submenu_pos(pos.0, pos.1, mute_row_idx, 224.0, mute_sub_h, vw, vh);
    let close = move |mut ui: Ui| {
        ui.thread_menu.set(None);
        ui.thread_mute_sub.set(false);
    };
    let close_mute = move |mut ui: Ui| {
        ui.thread_mute_sub.set(false);
    };
    let is_other = crate::ui::sidebar::is_other_thread(&thread);
    let tid_pin = tid.clone();
    let tid_arch = tid.clone();
    let tid_unread = tid.clone();
    let tid_mute = tid.clone();
    let tid_hide = tid.clone();
    let tid_grp = tid.clone();
    let tid_info = tid.clone();
    let tid_leave = tid.clone();
    let tid_del = tid.clone();
    let t_name_leave = thread.name.clone();
    let t_name_del = thread.name.clone();
    let t_name_hide = thread.name.clone();

    rsx! {
        div {
            class: "ctx-backdrop",
            onclick: move |_| close(ui),
            oncontextmenu: move |e| {
                e.prevent_default();
                close(ui);
            },
        }
        div {
            class: "ctx-menu thread-ctx-menu",
            role: "menu",
            aria_label: "{t(lang, \"Tuỳ chọn hội thoại\", \"Conversation options\")}",
            style: "left:{pos.0}px;top:{pos.1}px",
            onclick: move |e| e.stop_propagation(),
            MenuItem {
                icon: "pin".to_string(),
                label: if thread.pinned {
                    t(lang, "Bỏ ghim hội thoại", "Unpin conversation").to_string()
                } else {
                    t(lang, "Ghim hội thoại", "Pin conversation").to_string()
                },
                onhover: move |_| close_mute(ui),
                onpick: move |_| {
                    close(ui);
                    crate::conv_for_thread(ui, tid_pin.clone(), "pin", !thread.pinned);
                },
            }
            MenuItem {
                icon: "sort".to_string(),
                label: if is_other {
                    t(lang, "Chuyển sang Ưu tiên", "Move to Focused").to_string()
                } else {
                    t(lang, "Chuyển sang Khác", "Move to Other").to_string()
                },
                onhover: move |_| close_mute(ui),
                onpick: move |_| {
                    close(ui);
                    crate::conv_for_thread(ui, tid_arch.clone(), "archive", !thread.archived);
                },
            }
            MenuItem {
                icon: "message".to_string(),
                label: if thread.unread > 0 {
                    t(lang, "Đánh dấu đã đọc", "Mark as read").to_string()
                } else {
                    t(lang, "Đánh dấu chưa đọc", "Mark as unread").to_string()
                },
                onhover: move |_| close_mute(ui),
                onpick: move |_| {
                    close(ui);
                    crate::conv_for_thread(ui, tid_unread.clone(), "unread", thread.unread == 0);
                },
            }
            // Phân loại thẻ màu trực tiếp ngay trong menu chuột phải
            if !labels.is_empty() {
                div { class: "ctx-sep" }
                div { class: "ctx-label-block",
                    div { class: "ctx-label-head", "{t(lang, \"Phân loại\", \"Labels\")}" }
                    div { class: "ctx-label-chips",
                        for lb in labels {
                            button {
                                key: "clb-{lb.id}",
                                class: if thread.label_ids.contains(&lb.id) { "ctx-label-chip on" } else { "ctx-label-chip" },
                                r#type: "button",
                                onclick: {
                                    let tid_lb = tid.clone();
                                    let is_grp = thread.group;
                                    let lid = lb.id;
                                    move |_| {
                                        crate::toggle_thread_label_now(ui, tid_lb.clone(), is_grp, lid);
                                    }
                                },
                                span { class: "ctx-label-dot", style: "background:{lb.color}" }
                                span { "{lb.text}" }
                            }
                        }
                    }
                }
            }
            div { class: "ctx-sep" }
            if thread.muted {
                MenuItem {
                    icon: "bell".to_string(),
                    label: t(lang, "Bật lại thông báo", "Unmute notifications").to_string(),
                    onpick: move |_| {
                        close(ui);
                        crate::mute_thread_duration(
                            ui,
                            tid_mute.clone(),
                            false,
                            -1,
                            t(lang, "Đã bật lại thông báo", "Notifications unmuted"),
                        );
                    },
                }
            } else {
                div {
                    class: "ctx-sub-wrap",
                    onmouseenter: move |_| {
                        let mut ui = ui;
                        ui.thread_mute_sub.set(true);
                    },
                    button {
                        class: if mute_sub { "ctx-item more-toggle active" } else { "ctx-item more-toggle" },
                        r#type: "button",
                        role: "menuitem",
                        aria_expanded: mute_sub,
                        aria_haspopup: "menu",
                        onclick: move |e| {
                            e.stop_propagation();
                            let mut ui = ui;
                            ui.thread_mute_sub.set(true);
                        },
                        Icon { name: "mute".to_string(), size: 17 }
                        span { "{t(lang, \"Tắt thông báo\", \"Mute notifications\")}" }
                        span { class: if mute_sub { "ctx-chev open" } else { "ctx-chev" },
                            Icon { name: "chevron-right".to_string(), size: 13 }
                        }
                    }
                }
            }
            if !thread.group && !thread.oa && !thread.cloud {
                MenuItem {
                    icon: "add-member".to_string(),
                    label: t(lang, "Thêm vào nhóm", "Add to group").to_string(),
                    onhover: move |_| close_mute(ui),
                    onpick: move |_| {
                        close(ui);
                        let mut ui = ui;
                        ui.add_to_group_for.set(Some(tid_grp.clone()));
                    },
                }
            } else {
                MenuItem {
                    icon: "info".to_string(),
                    label: t(lang, "Xem thông tin hội thoại", "View conversation info").to_string(),
                    onhover: move |_| close_mute(ui),
                    onpick: move |_| {
                        close(ui);
                        crate::open_thread_profile(ui, tid_info.clone());
                    },
                }
            }
            MenuItem {
                icon: "eye-off".to_string(),
                label: if thread.hidden {
                    t(lang, "Bỏ ẩn trò chuyện", "Unhide conversation").to_string()
                } else {
                    t(lang, "Ẩn trò chuyện", "Hide conversation").to_string()
                },
                onhover: move |_| close_mute(ui),
                onpick: move |_| {
                    close(ui);
                    let mut ui = ui;
                    if thread.hidden {
                        crate::unhide_conv_now(ui, tid_hide.clone());
                    } else {
                        // Ẩn kèm tuỳ chọn mật mã (modal).
                        ui.hide_conv_for
                            .set(Some((tid_hide.clone(), t_name_hide.clone())));
                    }
                },
            }
            div { class: "ctx-sep" }
            if thread.group {
                button {
                    class: "ctx-item danger",
                    r#type: "button",
                    onmouseenter: move |_| close_mute(ui),
                    onclick: move |_| {
                        close(ui);
                        let mut ui = ui;
                        ui.confirm_thread_act
                            .set(Some((tid_leave.clone(), "leave".to_string(), t_name_leave.clone())));
                    },
                    Icon { name: "logout".to_string(), size: 17 }
                    span { "{t(lang, \"Rời nhóm\", \"Leave group\")}" }
                }
            }
            button {
                class: "ctx-item danger",
                r#type: "button",
                onmouseenter: move |_| close_mute(ui),
                onclick: move |_| {
                    close(ui);
                    let mut ui = ui;
                    ui.confirm_thread_act
                        .set(Some((tid_del.clone(), "delete".to_string(), t_name_del.clone())));
                },
                Icon { name: "trash".to_string(), size: 17 }
                span { "{t(lang, \"Xoá hội thoại\", \"Delete conversation\")}" }
            }
        }
        // Submenu "Tắt thông báo" render cùng cấp với `.ctx-menu` để không tràn đáy
        // màn hình và đồng nhất cơ chế `.ctx-sub` với `MessageMenu`.
        if mute_sub && !thread.muted {
            div {
                class: if sub_flip { "ctx-sub flip" } else { "ctx-sub" },
                style: "left:{sub_x}px;top:{sub_y}px;width:224px",
                role: "menu",
                aria_label: "{t(lang, \"Tắt thông báo\", \"Mute notifications\")}",
                onclick: move |e| e.stop_propagation(),
                oncontextmenu: move |e| e.stop_propagation(),
                for (vi_lbl, en_lbl, dur) in [
                    ("Trong 1 giờ", "For 1 hour", 3600i64),
                    ("Trong 4 giờ", "For 4 hours", 14400i64),
                    ("Đến 8:00 sáng", "Until 8:00 AM", 28800i64),
                    ("Cho đến khi mở lại", "Until turned back on", -1i64),
                ] {
                    button {
                        key: "{vi_lbl}",
                        class: "ctx-item",
                        r#type: "button",
                        role: "menuitem",
                        onclick: {
                            let tid_m = tid.clone();
                            move |_| {
                                close(ui);
                                crate::mute_thread_duration(
                                    ui,
                                    tid_m.clone(),
                                    true,
                                    dur,
                                    t(lang, "Đã tắt thông báo", "Notifications muted"),
                                );
                            }
                        },
                        Icon { name: "clock".to_string(), size: 15 }
                        span { "{t(lang, vi_lbl, en_lbl)}" }
                    }
                }
            }
        }
    }
}

/// Portal menu chuột phải dùng chung ở tầng gốc `Shell` (ngoài `.app` / `.info` / `.messages`)
/// cho Bình chọn, Danh sách nhắc hẹn và Tin ghim — đảm bảo `position: fixed` không bao giờ
/// bị lệch toạ độ hay bị cắt bởi containing-block / overflow của sidebar.
#[component]
pub fn SideContextMenu(ui: Ui) -> Element {
    let lang = ui.lang();
    let Some(menu) = ui.side_ctx.read().clone() else {
        return rsx! {};
    };
    let (vw, vh) = *ui.viewport.read();
    let (vw, vh) = (
        if vw <= 0.0 { 1280.0 } else { vw },
        if vh <= 0.0 { 800.0 } else { vh },
    );
    let mw = 240.0;
    let (item_cnt, sep_cnt) = match &menu.target {
        crate::SideCtxTarget::Poll { .. } => (3, 0),
        crate::SideCtxTarget::Reminder { id, .. } => {
            if id.is_empty() { (3, 0) } else { (4, 1) }
        }
        crate::SideCtxTarget::Pinned { id, .. } => {
            if id.is_empty() { (2, 0) } else { (3, 1) }
        }
    };
    let mh = menu_h(item_cnt, sep_cnt);
    let (mx, my) = clamp_pos(menu.x + 2.0, menu.y + 2.0, mw, mh, vw, vh);
    let close = move |mut ui: Ui| {
        ui.side_ctx.set(None);
    };

    rsx! {
        div {
            class: "ctx-backdrop",
            onclick: move |_| close(ui),
            oncontextmenu: move |e| {
                e.prevent_default();
                close(ui);
            },
        }
        div {
            class: "ctx-menu",
            role: "menu",
            style: "left:{mx}px;top:{my}px;width:{mw}px",
            onclick: move |e| e.stop_propagation(),
            oncontextmenu: move |e| e.stop_propagation(),
            match menu.target {
                crate::SideCtxTarget::Poll { poll, ts } => {
                    let cp_dup = poll.clone();
                    let cp_view = poll.clone();
                    rsx! {
                        MenuItem {
                            icon: "search".to_string(),
                            label: t(lang, "Tìm lại vị trí", "Jump to message").to_string(),
                            onpick: move |_| {
                                close(ui);
                                crate::jump_to(ui, String::new(), String::new(), ts);
                            },
                        }
                        MenuItem {
                            icon: "tools".to_string(),
                            label: t(lang, "Tạo bình chọn tương tự", "Create similar poll").to_string(),
                            onpick: move |_| {
                                close(ui);
                                crate::poll_copy_new(ui, cp_dup.clone());
                            },
                        }
                        MenuItem {
                            icon: "detail".to_string(),
                            label: t(lang, "Xem chi tiết", "View details").to_string(),
                            onpick: move |_| {
                                close(ui);
                                let mut ui = ui;
                                ui.poll_detail_modal.set(Some(api::PollModalState {
                                    poll: cp_view.clone(),
                                    msg: api::Message::default(),
                                    creator: String::new(),
                                }));
                            },
                        }
                    }
                }
                crate::SideCtxTarget::Reminder { id, title, ts, creator } => {
                    let id_open = id.clone();
                    let title_open = title.clone();
                    let title_copy = title.clone();
                    let id_del = id.clone();
                    rsx! {
                        MenuItem {
                            icon: "detail".to_string(),
                            label: t(lang, "Xem chi tiết", "View details").to_string(),
                            onpick: move |_| {
                                close(ui);
                                let mut ui = ui;
                                ui.reminder_detail.set(Some(crate::ReminderDetailState {
                                    id: id_open.clone(),
                                    title: title_open.clone(),
                                    creator: creator.clone(),
                                    created_ts: ts,
                                    due_text: crate::ui::common::clock(ts),
                                    due_ts: ts,
                                    repeat_label: t(ui.lang(), "Không lặp lại", "Does not repeat").to_string(),
                                }));
                            },
                        }
                        MenuItem {
                            icon: "search".to_string(),
                            label: t(lang, "Tìm lại vị trí", "Jump to message").to_string(),
                            onpick: move |_| {
                                close(ui);
                                crate::jump_to(ui, String::new(), String::new(), ts);
                            },
                        }
                        MenuItem {
                            icon: "copy".to_string(),
                            label: t(lang, "Copy nội dung", "Copy content").to_string(),
                            onpick: move |_| {
                                close(ui);
                                crate::copy_text(ui, title_copy.clone());
                            },
                        }
                        if !id_del.is_empty() {
                            div { class: "ctx-sep" }
                            button {
                                class: "ctx-item danger",
                                r#type: "button",
                                role: "menuitem",
                                onclick: move |_| {
                                    close(ui);
                                    crate::reminder_remove_now(ui, id_del.clone());
                                },
                                Icon { name: "trash".to_string(), size: 17 }
                                span { "{t(lang, \"Xoá nhắc hẹn\", \"Delete reminder\")}" }
                            }
                        }
                    }
                }
                crate::SideCtxTarget::Pinned { id, msg_id, cli_id, ts, sender, title } => {
                    let title_jump = title.clone();
                    let title_copy = title.clone();
                    let sender_jump = sender.clone();
                    let id_unpin = id.clone();
                    rsx! {
                        MenuItem {
                            icon: "search".to_string(),
                            label: t(lang, "Tìm lại vị trí", "Jump to message").to_string(),
                            onpick: move |_| {
                                close(ui);
                                let url_fb = title_jump
                                    .split_whitespace()
                                    .find(|w| w.starts_with("http://") || w.starts_with("https://"))
                                    .unwrap_or("")
                                    .to_string();
                                let fb = crate::MsgPreviewModalState {
                                    title: t(ui.lang(), "Tin nhắn đã ghim", "Pinned message").to_string(),
                                    sender: sender_jump.clone(),
                                    body: title_jump.clone(),
                                    url: url_fb,
                                    ts,
                                    hint: t(
                                        ui.lang(),
                                        "Tin ghim nằm trước mốc lịch sử đã đồng bộ trên máy",
                                        "Pinned message is older than locally synced history",
                                    )
                                    .to_string(),
                                    restore_item: None,
                                };
                                crate::jump_to_with_preview(ui, msg_id.clone(), cli_id.clone(), ts, Some(fb));
                            },
                        }
                        MenuItem {
                            icon: "copy".to_string(),
                            label: t(lang, "Copy nội dung", "Copy content").to_string(),
                            onpick: move |_| {
                                close(ui);
                                crate::copy_text(ui, title_copy.clone());
                            },
                        }
                        if !id_unpin.is_empty() {
                            div { class: "ctx-sep" }
                            button {
                                class: "ctx-item danger",
                                r#type: "button",
                                role: "menuitem",
                                onclick: move |_| {
                                    close(ui);
                                    crate::unpin_msg_now(ui, id_unpin.clone());
                                },
                                Icon { name: "pin".to_string(), size: 17 }
                                span { "{t(lang, \"Bỏ ghim\", \"Unpin\")}" }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_bar_expanded_h_khop_noi_dung_that() {
        // 8 ô cá nhân (2 hàng chips) + 37 emoji mở rộng (7 hàng grid) → ~444px,
        // KHÔNG phải 318px hardcode cũ gây cắt đáy popup.
        let h = quick_bar_expanded_h(8);
        assert!(h > 400.0 && h < 470.0, "expanded height {h} sai lệch CSS");
        // 1 ô cá nhân → chips 1 hàng, thấp hơn rõ.
        let h1 = quick_bar_expanded_h(1);
        assert!(h1 < h - 30.0, "1 chip phải thấp hơn 2 hàng chips");
    }

    #[test]
    fn clamp_trong_viewport() {
        // góc phải dưới tràn → lùi vào EDGE + kích thước menu
        let (x, y) = clamp_pos(1270.0, 790.0, 244.0, 496.0, 1280.0, 800.0);
        assert_eq!((x, y), (1280.0 - 244.0 - 8.0, 800.0 - 496.0 - 8.0));
        // góc trái trên tràn → kẹp mép 8
        let (x, y) = clamp_pos(1.0, 2.0, 244.0, 496.0, 1280.0, 800.0);
        assert_eq!((x, y), (8.0, 8.0));
    }

    #[test]
    fn clamp_menu_theo_chieu_cao_dong_ua() {
        // Menu 12 mục + 1 sep gần đáy viewport: đỉnh bị đẩy lên — vẫn nổi trên
        // composer (composer nằm ở đáy viewport, menu không tràn đáy).
        let h = menu_h(12, 1);
        let (x, y) = clamp_pos(600.0, 700.0, MENU_W, h, 1280.0, 800.0);
        assert_eq!(x, 600.0);
        assert!(y + h <= 800.0 - EDGE, "menu phải nằm trọn trong viewport");
        assert!(y < 700.0, "đỉnh menu bị đẩy lên trên điểm nhấn");
    }

    #[test]
    fn menu_1v1_du_bo_hanh_dong() {
        let ctx = MenuCtx {
            mine: false,
            group: false,
            oa: false,
            has_ids: true,
            ..Default::default()
        };
        let items = menu_items(&ctx);
        for expect in ["copy", "select", "pin", "star", "detail", "more", "delete"] {
            assert!(items.contains(&expect), "1-1 thiếu {expect}");
        }
        // Không lặp lại 3 nút đã có trên thanh hover nổi ngoài bong bóng.
        for dedup in ["reply", "forward", "react"] {
            assert!(!items.contains(&dedup), "menu chuột phải không nên trùng {dedup}");
        }
        // Thu hồi chỉ hiện với tin của mình.
        let mut mine = ctx.clone();
        mine.mine = true;
        let more = more_items(&mine);
        assert!(more.contains(&"recall"));
        assert!(!more_items(&ctx).contains(&"recall"));
    }

    #[test]
    fn submenu_clamp_khong_tran_day_va_khong_de_menu() {
        let (sx, sy, flip) = clamp_submenu_pos(960.0, 420.0, 6, SUB_W, 228.0, 1200.0, 700.0);
        assert!(flip, "gần mép phải phải lật sang trái");
        assert!(sx + SUB_W <= 960.0, "submenu không được chồng lên menu chính");
        assert!(sy + 228.0 <= 700.0 - EDGE + 0.01, "submenu không được cắt mép dưới");
    }

    #[test]
    fn menu_nhom_giong_1v1() {
        let ctx = MenuCtx {
            mine: true,
            group: true,
            has_ids: true,
            ..Default::default()
        };
        let items = menu_items(&ctx);
        assert!(items.contains(&"pin"));
        assert!(items.contains(&"delete"));
        assert!(more_items(&ctx).contains(&"recall"));
    }

    #[test]
    fn menu_oa_bo_recall_forward_ghim() {
        let ctx = MenuCtx {
            mine: true,
            oa: true,
            has_ids: true,
            ..Default::default()
        };
        let items = menu_items(&ctx);
        for gone in ["forward", "pin"] {
            assert!(!items.contains(&gone), "OA không được có {gone}");
        }
        assert!(!more_items(&ctx).contains(&"recall"), "OA không có thu hồi (211)");
        // Vẫn giữ phần có nghĩa.
        for keep in ["copy", "star", "remind"] {
            assert!(items.contains(&keep) || more_items(&ctx).contains(&keep), "OA thiếu {keep}");
        }
        assert!(items.contains(&"delete"));
    }

    #[test]
    fn menu_media_them_mo_copylink_luu() {
        let ctx = MenuCtx {
            has_ids: true,
            media: Some(MediaMenu {
                url: "https://sfarm-1.zdn.vn/a.jpg".into(),
                label: "ảnh",
                name: "a.jpg".into(),
                savable: true,
            }),
            ..Default::default()
        };
        let items = menu_items(&ctx);
        for expect in ["open", "copylink", "save"] {
            assert!(items.contains(&expect), "media thiếu {expect}");
        }
        // Link ngoài: chỉ mở + copy, không "Lưu về máy".
        let link = MenuCtx {
            media: Some(MediaMenu {
                url: "https://example.com/bai-viet".into(),
                label: "liên kết",
                name: "bai-viet".into(),
                savable: false,
            }),
            ..Default::default()
        };
        let items = menu_items(&link);
        assert!(items.contains(&"open") && items.contains(&"copylink"));
        assert!(!items.contains(&"save"));
    }

    #[test]
    fn menu_tin_he_thong_chi_copy_detail_delete() {
        let ctx = MenuCtx {
            system: true,
            has_ids: true,
            ..Default::default()
        };
        let items = menu_items(&ctx);
        assert_eq!(items, vec!["copy", "detail", "delete"]);
        assert!(more_items(&ctx).contains(&"savedoc"));
        assert!(!more_items(&ctx).contains(&"remind"));
        assert!(!more_items(&ctx).contains(&"recall"));
        // Tin hệ thống optimistic chưa có id → không có delete.
        let ctx = MenuCtx { system: true, ..Default::default() };
        assert_eq!(menu_items(&ctx), vec!["copy", "detail"]);
    }

    #[test]
    fn menu_tin_optimistic_an_action_can_id() {
        let ctx = MenuCtx {
            mine: true,
            pending: true,
            ..Default::default()
        };
        let items = menu_items(&ctx);
        assert!(!items.contains(&"react"));
        assert!(!items.contains(&"pin"));
        assert!(!items.contains(&"delete"));
    }

    #[test]
    fn media_menu_doc_dung_loai_tin() {
        use crate::api::{Attachment, Message};
        // Sticker → URL sprite + tên sticker-id.
        let st = Message { sticker: Some((42, 1)), ..Default::default() };
        let mm = media_menu_of(&st).unwrap();
        assert!(mm.url.contains("emoticon/sticker"));
        assert_eq!(mm.label, "sticker");
        assert!(mm.savable);

        // Tệp thật → tên file giữ nguyên, url https.
        let f = Message {
            attachment: Some(Attachment {
                kind: "file".into(),
                url: "https://sfarm-1.zdn.vn/bao%20cao.pdf".into(),
                title: "bao cao.pdf".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mm = media_menu_of(&f).unwrap();
        assert_eq!(mm.label, "tệp");
        assert_eq!(mm.name, "bao cao.pdf");
        assert!(mm.savable);

        // Link ngoài → không "Lưu về máy".
        let l = Message {
            attachment: Some(Attachment {
                kind: "link".into(),
                url: "https://vnexpress.net/x".into(),
                title: "Tin tức".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mm = media_menu_of(&l).unwrap();
        assert_eq!(mm.label, "liên kết");
        assert!(!mm.savable);

        // Tin text / vị trí / cuộc gọi → không có mục media.
        let t = Message { kind: "webchat".into(), text: "hi".into(), ..Default::default() };
        assert!(media_menu_of(&t).is_none());
    }

    #[test]
    fn link_goc_uu_tien_cho_mo_luu() {
        use serde_json::json;
        // chat.photo: att.url là thumb hiển thị; content.href là link gốc.
        let m = crate::api::message_from_row(&json!({
            "from": "them", "text": "[Ảnh]", "sender": "An", "ts": 1,
            "msg_type": "chat.photo",
            "content": r#"{"thumb":"https://s120-ava-talk.zadn.vn/t.jpg","href":"https://s-full.zadn.vn/full.jpg"}"#
        }));
        let mm = media_menu_of(&m).expect("ảnh có media menu");
        assert_eq!(mm.url, "https://s-full.zadn.vn/full.jpg");
        assert_eq!(mm.name, "full.jpg");
        assert!(mm.savable);

        // Content không có href → rớt về thumb.
        let m2 = crate::api::message_from_row(&json!({
            "from": "them", "text": "[Ảnh]", "ts": 2, "msg_type": "chat.photo",
            "content": r#"{"thumb":"https://s120-ava-talk.zadn.vn/t.jpg"}"#
        }));
        let mm2 = media_menu_of(&m2).unwrap();
        assert_eq!(mm2.url, "https://s120-ava-talk.zadn.vn/t.jpg");

        // hdUrl/rawUrl cũng được nhận.
        assert_eq!(
            original_media_url(r#"{"hdUrl":"https://a.zdn.vn/v.mp4"}"#),
            Some("https://a.zdn.vn/v.mp4".to_string())
        );
        // Chỉ http (không s) → bỏ.
        assert_eq!(original_media_url(r#"{"href":"http://a.zdn.vn/v.mp4"}"#), None);
        assert_eq!(original_media_url("không phải json"), None);
    }
}
