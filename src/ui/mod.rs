//! Shell và các overlay toàn cục.

pub mod active_call_window;
pub mod bubbles;
pub mod call;
pub mod call_window;
pub mod chat;
pub mod common;
pub mod composer;
pub mod contacts;
pub mod features;
pub mod info;
pub mod lightbox;
pub mod login;
pub mod media;
pub mod menu;
pub mod picker;
pub mod profile;
pub mod rail;
pub mod reaction;
pub mod rich;
pub mod rows;
pub mod settings;
pub mod sidebar;

use dioxus::core::spawn_forever;
use dioxus::prelude::*;

use crate::api;
use crate::i18n::t;
use crate::ui::call::{CallOverlay, GroupCallOverlay};
use crate::ui::chat::ChatPane;
use crate::ui::common::{Avatar, Icon, Img, Modal, Toast};
use crate::ui::info::{InfoPanel, PersonCard};
use crate::ui::lightbox::LightboxView;
use crate::ui::menu::{
    MessageDetail, MessageMenu, QuickReactBar, ReactionDetail, SideContextMenu, ThreadContextMenu,
};
use crate::ui::rail::Rail;
use crate::ui::settings::{Settings, Sync};
use crate::ui::sidebar::Sidebar;
use crate::Ui;

#[component]
pub fn Shell(ui: Ui) -> Element {
    let lang = ui.lang();
    let rail = *ui.rail_tab.read();
    let with_info = *ui.show_info.read() && rail != 1;
    let toast = ui.toast.read().clone();
    let toast_error = *ui.toast_error.read();

    rsx! {
        div { class: if with_info { "app with-info" } else { "app" },
            Rail { ui }
            Sidebar { ui }
            if rail == 1 {
                contacts::ContactsPane { ui }
            } else {
                ChatPane { ui }
                if with_info {
                    InfoPanel { ui }
                }
            }
        }

        // Popover tầng gốc: fixed + render ngoài mọi overflow container.
        MessageMenu { ui }
        ThreadContextMenu { ui }
        SideContextMenu { ui }
        QuickReactBar { ui }
        ReactionDetail { ui }
        MessageDetail { ui }

        // Card profile khi bấm avatar một người (thành viên nhóm / chính mình).
        if let Some(p) = ui.person_card.read().clone() {
            PersonCard { ui, person: p }
        }

        if *ui.group_call_invite_open.read() {
            call::GroupCallInviteModal { ui }
        }

        if *ui.group_call_pick_open.read() {
            call::GroupCallPickModal { ui }
        }

        // Popup card thông tin nhóm khi bấm avatar nhóm.
        if *ui.group_popup_open.read() {
            info::GroupCard { ui }
        }

        // Viewport probe: JS ghi "WxH" vào input ẩn → signal `ui.viewport`
        // dùng clamp/flip popover. DEBOUNCE ~120ms sau khi ngắt kéo: tránh
        // re-render toàn UI từng frame trong lúc resize (gây flicker chữ).
        input {
            id: "vp-probe",
            class: "vp-probe",
            value: "",
            tabindex: "-1",
            aria_hidden: "true",
            onmounted: move |_| {
                let _ = document::eval(
                    "(()=>{const el=document.getElementById('vp-probe');if(!el)return;let last='';let t=0;const s=()=>{const v=window.innerWidth+'x'+window.innerHeight;if(v===last)return;last=v;el.value=v;el.dispatchEvent(new Event('input',{bubbles:true}));};s();window.addEventListener('resize',()=>{clearTimeout(t);t=setTimeout(s,120);});window.addEventListener('beforeprint',s);})()",
                );
            },
            oninput: move |e| {
                let v = e.value();
                if let Some((w, h)) = v.split_once('x') {
                    if let (Ok(w), Ok(h)) = (w.parse::<f64>(), h.parse::<f64>()) {
                        let mut ui = ui;
                        ui.viewport.set((w, h));
                    }
                }
            },
        }

        if !toast.is_empty() {
            Toast { text: toast, error: toast_error }
        }

        // Lightbox xem ảnh/video toàn màn hình (zoom, xoay, filmstrip).
        if ui.lightbox.read().is_some() {
            LightboxView { ui }
        }

        if let Some(idx) = *ui.forward_for.read() {
            ForwardDialog { ui, indices: vec![idx] }
        } else if let Some(batch) = ui.forward_batch.read().clone() {
            ForwardDialog { ui, indices: batch }
        }
        if let Some(preview) = ui.msg_preview_modal.read().clone() {
            MsgPreviewModal { ui, preview }
        }
        if *ui.create_group_open.read() {
            contacts::CreateGroupModal { ui }
        }
        if *ui.invite_group_open.read() {
            contacts::InviteMembersModal { ui }
        }
        if *ui.poll_modal_open.read() {
            CreatePollModal { ui }
        }
        if let Some(rem) = ui.reminder_detail.read().clone() {
            ReminderDetailModal { ui, rem }
        }
        if let Some(cat) = *ui.sticker_preview_pack.read() {
            StickerPackPreviewModal { ui, cat }
        }
        if let Some(state) = ui.poll_detail_modal.read().clone() {
            PollDetailModal { ui, state }
        }
        if let Some(uid) = ui.add_to_group_for.read().clone() {
            AddToGroupModal { ui, uid }
        }
        if let Some((tid, act, name)) = ui.confirm_thread_act.read().clone() {
            ConfirmThreadModal { ui, tid, act, name }
        }
        if let Some((tid, name)) = ui.hide_conv_for.read().clone() {
            HideConvModal { ui, tid, name }
        }
        if *ui.settings_open.read() {
            Settings { ui }
        }
        if *ui.sync_open.read() {
            Sync { ui }
        }
        if ui.call_state.read().is_some() {
            CallOverlay { ui }
        }
        if ui.group_call.read().is_some() {
            GroupCallOverlay { ui }
        }

        if *ui.logout_confirm.read() {
            Modal {
                title: t(lang, "Đăng xuất", "Log out").to_string(),
                on_close: move |_| {
                    let mut ui = ui;
                    ui.logout_confirm.set(false);
                },
                p { class: "muted", "{t(lang, \"Bạn sẽ phải quét mã QR để đăng nhập lại trên máy này.\", \"You will need to scan a QR code to log in again on this device.\")}" }
                label { class: "check-row",
                    input {
                        r#type: "checkbox",
                        checked: *ui.logout_wipe.read(),
                        onchange: move |e| {
                            let mut ui = ui;
                            ui.logout_wipe.set(e.checked());
                        },
                    }
                    span { "{t(lang, \"Xoá dữ liệu trên máy (tin nhắn, khoá đồng bộ)\", \"Delete local data (messages, sync keys)\")}" }
                }
                div { class: "modal-actions",
                    button {
                        class: "btn ghost",
                        onclick: move |_| {
                            let mut ui = ui;
                            ui.logout_confirm.set(false);
                        },
                        "{t(lang, \"Huỷ\", \"Cancel\")}"
                    }
                    button {
                        class: "btn danger",
                        onclick: move |_| crate::logout_now(ui),
                        "{t(lang, \"Đăng xuất\", \"Log out\")}"
                    }
                }
            }
        }
    }
}

#[component]
fn ForwardDialog(ui: Ui, indices: Vec<usize>) -> Element {
    let mut picked = use_signal(Vec::<String>::new);
    let mut note = use_signal(String::new);
    let mut sending = use_signal(|| false);
    let lang = ui.lang();
    if indices.is_empty() {
        return rsx! {};
    }
    let all_msgs = ui.messages.read().clone();
    let Some(first_msg) = all_msgs.get(indices[0]).cloned() else {
        return rsx! {};
    };
    let Some(tid) = ui.active.read().clone() else {
        return rsx! {};
    };
    let q = ui.forward_search.read().trim().to_lowercase();
    let targets: Vec<api::Thread> = ui
        .threads
        .read()
        .iter()
        .filter(|t| t.id != tid && !t.oa)
        .filter(|t| q.is_empty() || t.name.to_lowercase().contains(&q))
        .cloned()
        .collect();
    let is_multi = indices.len() > 1;
    let snippet = if is_multi {
        if lang.is_en() {
            format!("{} selected messages", indices.len())
        } else {
            format!("{} tin nhắn đã chọn", indices.len())
        }
    } else if first_msg.text.trim().is_empty() {
        api::preview_text(&first_msg)
    } else {
        first_msg.text.chars().take(120).collect()
    };
    let selected = picked.read().clone();
    let selected_count = selected.len();
    let indices_enter = indices.clone();
    let indices_click = indices.clone();

    rsx! {
        Modal {
            title: if is_multi {
                if lang.is_en() {
                    format!("Share {} messages", indices.len())
                } else {
                    format!("Chia sẻ {} tin nhắn", indices.len())
                }
            } else {
                t(lang, "Chia sẻ tin nhắn", "Share message").to_string()
            },
            on_close: move |_| {
                let mut ui = ui;
                ui.forward_for.set(None);
                ui.forward_batch.set(None);
                ui.forward_search.set(String::new());
            },
            div { class: "forward-preview", "{snippet}" }
            input {
                class: "input",
                placeholder: t(lang, "Tìm người nhận, nhóm hoặc Cloud (có thể chọn nhiều)…", "Search contacts, groups, or Cloud (multi-select)…"),
                value: "{ui.forward_search}",
                oninput: move |e| {
                    let mut ui = ui;
                    ui.forward_search.set(e.value());
                },
            }
            div { class: "forward-list",
                if targets.is_empty() {
                    div { class: "empty-note small", "{t(lang, \"Không có hội thoại phù hợp\", \"No matching conversations\")}" }
                }
                for th in targets {
                    {
                        let is_picked = selected.iter().any(|x| x == &th.id);
                        let target = th.id.clone();
                        rsx! {
                            button {
                                key: "{th.id}",
                                class: if is_picked { "forward-row picked" } else { "forward-row" },
                                onclick: move |_| {
                                    let mut cur = picked.read().clone();
                                    if let Some(pos) = cur.iter().position(|x| x == &target) {
                                        cur.remove(pos);
                                    } else {
                                        cur.push(target.clone());
                                    }
                                    picked.set(cur);
                                },
                                span { class: if is_picked { "fwd-check on" } else { "fwd-check" },
                                    if is_picked {
                                        crate::ui::common::Icon { name: "check".to_string(), size: 12 }
                                    }
                                }
                                Avatar {
                                    src: th.avatar.clone(),
                                    name: th.name.clone(),
                                    size: 36,
                                    group: th.group,
                                    oa: th.oa,
                                }
                                div { class: "file-meta",
                                    div { class: "file-name", "{th.name}" }
                                    if th.cloud {
                                        div { class: "muted tiny", "{t(lang, \"Cloud của tôi\", \"My Cloud\")}" }
                                    } else if th.group {
                                        div { class: "muted tiny", "{t(lang, \"Nhóm\", \"Group\")}" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            div { class: "forward-note-wrap",
                textarea {
                    class: "forward-note-input",
                    rows: 2,
                    placeholder: t(lang, "Nhập tin nhắn kèm theo (tuỳ chọn)…", "Add a companion message (optional)…"),
                    value: "{note}",
                    oninput: move |e| note.set(e.value()),
                    onkeydown: move |e| {
                        if e.key() == Key::Enter && !e.modifiers().shift() {
                            e.prevent_default();
                            if *sending.read() {
                                return;
                            }
                            let list = picked.read().clone();
                            if !list.is_empty() {
                                sending.set(true);
                                let extra = note.read().clone();
                                if indices_enter.len() == 1 {
                                    crate::forward_many_now(ui, indices_enter[0], list, extra, Some(sending));
                                } else {
                                    crate::forward_batch_now(ui, indices_enter.clone(), list, extra, Some(sending));
                                }
                            }
                        }
                    },
                }
            }
            div { class: "modal-actions forward-foot",
                span { class: "muted tiny",
                    if selected_count == 0 {
                        "{t(lang, \"Chọn một hoặc nhiều hội thoại\", \"Select one or more conversations\")}"
                    } else {
                        "{t(lang, \"Đã chọn\", \"Selected\")} {selected_count} {t(lang, \"hội thoại\", \"conversations\")}"
                    }
                }
                div { class: "forward-foot-acts",
                    if selected_count > 0 {
                        button {
                            class: "btn ghost",
                            r#type: "button",
                            disabled: *sending.read(),
                            onclick: move |_| picked.set(Vec::new()),
                            "{t(lang, \"Bỏ chọn\", \"Clear\")}"
                        }
                    }
                    button {
                        class: "btn primary",
                        r#type: "button",
                        disabled: selected_count == 0 || *sending.read(),
                        onclick: move |_| {
                            if *sending.read() {
                                return;
                            }
                            sending.set(true);
                            let list = picked.read().clone();
                            let extra = note.read().clone();
                            if indices_click.len() == 1 {
                                crate::forward_many_now(ui, indices_click[0], list, extra, Some(sending));
                            } else {
                                crate::forward_batch_now(ui, indices_click.clone(), list, extra, Some(sending));
                            }
                        },
                        if *sending.read() {
                            "{t(lang, \"Đang gửi…\", \"Sending…\")}"
                        } else if selected_count > 1 {
                            "{t(lang, \"Chia sẻ\", \"Share\")} ({selected_count})"
                        } else {
                            "{t(lang, \"Chia sẻ\", \"Share\")}"
                        }
                    }
                }
            }
        }
    }
}

/// Modal xem nhanh nội dung tin nhắn khi tin quá cũ / không nằm trong lịch sử cục bộ
/// (tin ghim cũ, link ghim, quote sâu, thông báo nhóm — giao diện chuẩn Zalo gốc).
#[component]
fn MsgPreviewModal(ui: Ui, preview: crate::MsgPreviewModalState) -> Element {
    let lang = ui.lang();
    let title = if preview.title.trim().is_empty() {
        t(lang, "Tin nhắn", "Message").to_string()
    } else {
        preview.title.clone()
    };
    let copy_body = if preview.body.trim().is_empty() {
        preview.url.clone()
    } else {
        preview.body.clone()
    };
    let url_open = preview.url.clone();
    let has_url = !url_open.trim().is_empty();
    let when = if preview.ts > 0 {
        crate::ui::common::thread_time(preview.ts)
    } else {
        String::new()
    };
    rsx! {
        Modal {
            title,
            on_close: move |_| {
                let mut ui = ui;
                ui.msg_preview_modal.set(None);
            },
            div { class: "msg-preview-modal",
                if !preview.sender.trim().is_empty() {
                    div { class: "msg-preview-from",
                        "{t(lang, \"Từ\", \"From\")} {preview.sender}"
                        if !when.is_empty() {
                            span { class: "muted tiny", " · {when}" }
                        }
                    }
                }
                div { class: "msg-preview-card",
                    if has_url {
                        span { class: "msg-preview-ico",
                            crate::ui::common::Icon { name: "link".to_string(), size: 18 }
                        }
                    }
                    div { class: "msg-preview-text",
                        if has_url {
                            div { class: "muted tiny", "[Link]" }
                            button {
                                class: "msg-preview-link",
                                r#type: "button",
                                onclick: move |_| crate::open_external(&url_open),
                                "{preview.url}"
                            }
                            if !preview.body.trim().is_empty() && preview.body.trim() != preview.url.trim() {
                                div { class: "msg-preview-body", "{preview.body}" }
                            }
                        } else {
                            div { class: "msg-preview-body", "{preview.body}" }
                        }
                    }
                }
                if !preview.hint.trim().is_empty() {
                    div { class: "msg-preview-note",
                        crate::ui::common::Icon { name: "info".to_string(), size: 14 }
                        span { "{preview.hint}" }
                    }
                }
                div { class: "modal-actions msg-preview-foot",
                    button {
                        class: "icon-btn",
                        r#type: "button",
                        title: t(lang, "Sao chép nội dung", "Copy content"),
                        onclick: move |_| crate::copy_text(ui, copy_body.clone()),
                        crate::ui::common::Icon { name: "copy".to_string(), size: 15 }
                    }
                    div { class: "forward-foot-acts",
                        if let Some(item) = preview.restore_item.clone() {
                            button {
                                class: "btn primary",
                                r#type: "button",
                                onclick: move |_| {
                                    let mut ui = ui;
                                    ui.msg_preview_modal.set(None);
                                    let tid = item.thread_id.clone();
                                    let mid = item.msg_id.clone();
                                    let cid = item.cli_id.clone();
                                    let ts = item.ts;
                                    crate::restore_hidden_msg_now(ui, item.clone());
                                    ui.rail_tab.set(0);
                                    crate::select_thread_for_jump(ui, tid);
                                    spawn(async move {
                                        tokio::time::sleep(std::time::Duration::from_millis(140)).await;
                                        crate::jump_to(ui, mid, cid, ts);
                                    });
                                },
                                "{t(lang, \"Khôi phục & tới tin gốc\", \"Restore & jump\")}"
                            }
                        }
                        button {
                            class: "btn ghost",
                            r#type: "button",
                            onclick: move |_| {
                                let mut ui = ui;
                                ui.msg_preview_modal.set(None);
                            },
                            "{t(lang, \"Đóng\", \"Close\")}"
                        }
                    }
                }
            }
        }
    }
}

/// Modal chọn nhóm có sẵn để thêm 1 người bạn vào nhóm (từ menu chuột phải sidebar).
#[component]
fn AddToGroupModal(ui: Ui, uid: String) -> Element {
    let lang = ui.lang();
    let groups: Vec<api::Thread> = ui
        .threads
        .read()
        .iter()
        .filter(|t| t.group)
        .cloned()
        .collect();
    let user_name = ui
        .threads
        .read()
        .iter()
        .find(|t| t.id == uid)
        .map(|t| t.name.clone())
        .unwrap_or_else(|| uid.clone());
    rsx! {
        Modal {
            title: if lang.is_en() {
                format!("Add {user_name} to a group")
            } else {
                format!("Thêm {user_name} vào nhóm")
            },
            on_close: move |_| {
                let mut ui = ui;
                ui.add_to_group_for.set(None);
            },
            if groups.is_empty() {
                div { class: "empty-note", "{t(lang, \"Bạn chưa có nhóm chat nào. Hãy tạo nhóm mới.\", \"You don't have any group chats yet. Create a new one.\")}" }
            } else {
                div { class: "forward-list",
                    for g in groups {
                        button {
                            key: "ag-{g.id}",
                            class: "forward-row",
                            onclick: {
                                let uid = uid.clone();
                                let gid = g.id.clone();
                                let gname = g.name.clone();
                                move |_| {
                                    let mut ui = ui;
                                    ui.add_to_group_for.set(None);
                                    crate::add_user_to_group_now(ui, uid.clone(), gid.clone(), gname.clone());
                                }
                            },
                            Avatar {
                                src: g.avatar.clone(),
                                name: g.name.clone(),
                                size: 36,
                                group: true,
                                oa: false,
                            }
                            div { class: "file-meta",
                                div { class: "file-name", "{g.name}" }
                                if g.member > 0 {
                                    div { class: "muted tiny", "{g.member} {t(lang, \"thành viên\", \"members\")}" }
                                }
                            }
                        }
                    }
                }
            }
            div { class: "modal-actions",
                button {
                    class: "btn ghost",
                    onclick: move |_| {
                        let mut ui = ui;
                        ui.add_to_group_for.set(None);
                        if ui.friends.read().is_empty() {
                            crate::load_contacts_now(ui);
                        }
                        ui.create_group_open.set(true);
                    },
                    "{t(lang, \"Tạo nhóm mới\", \"Create new group\")}"
                }
            }
        }
    }
}

/// Bàn phím PIN 4 ô kiểu Zalo: input thật nằm phủ trên (trong suốt, tự focus),
/// ô hiển thị dot theo số đã gõ; không placeholder, không caret lơ lửng —
/// ô đang chờ có thanh caret nhấp nháy riêng.
#[component]
fn PinPad(value: String, #[props(default = false)] shake: bool, on_change: EventHandler<String>) -> Element {
    let len = value.chars().count();
    rsx! {
        div {
            class: if shake { "pinpad wrong" } else { "pinpad" },
            onclick: {
                move |_| {
                    let _ = document::eval(
                        "(()=>{const el=document.getElementById('pinpad-input');if(el){el.focus();}})()",
                    );
                }
            },
            input {
                id: "pinpad-input",
                class: "pinpad-input",
                r#type: "text",
                inputmode: "numeric",
                autocomplete: "off",
                maxlength: "4",
                aria_label: "{crate::i18n::tr(\"Mật mã 4 chữ số\", \"4-digit PIN\")}",
                value: "{value}",
                onmounted: move |_| {
                    // Focus ngay khi modal xuất hiện — gõ số là vào việc.
                    let _ = document::eval(
                        "(()=>{const el=document.getElementById('pinpad-input');if(el){el.focus();el.select();}})()",
                    );
                },
                oninput: move |e| {
                    let digits: String =
                        e.value().chars().filter(|c| c.is_ascii_digit()).take(4).collect();
                    on_change.call(digits);
                },
            }
            div { class: "pinpad-cells", aria_hidden: "true",
                for i in 0..4usize {
                    span {
                        key: "pc-{i}",
                        class: if i < len {
                            "pinpad-cell filled"
                        } else if i == len {
                            "pinpad-cell active"
                        } else {
                            "pinpad-cell"
                        },
                        if i < len {
                            span { key: "dot-{i}", class: "pinpad-dot" }
                        } else if i == len {
                            span { key: "caret-{i}", class: "pinpad-caret" }
                        }
                    }
                }
            }
        }
    }
}

/// Modal Ẩn hội thoại kèm tuỳ chọn mật mã 4 chữ số (chuẩn Zalo gốc):
/// đặt mã → hội thoại ẩn vẫn tìm được qua ô Tìm kiếm nhanh và mở bằng mật mã
/// (mã lưu trên server — `hiddenconvers/update-pin` — áp dụng mọi thiết bị);
/// không đặt mã → hội thoại ẩn không hiện ở tìm kiếm.
#[component]
fn HideConvModal(ui: Ui, tid: String, name: String) -> Element {
    let lang = ui.lang();
    let mut pin = use_signal(String::new);
    let cur = pin.read().clone();
    let pin_ok = cur.len() == 4;
    let close = {
        let mut ui = ui;
        move |_| {
            ui.hide_conv_for.set(None);
        }
    };
    let desc = if lang.is_en() {
        format!("Hide \"{name}\" from your chat list.")
    } else {
        format!("Ẩn hội thoại \"{name}\" khỏi danh sách tin nhắn.")
    };
    rsx! {
        Modal {
            title: t(lang, "Ẩn hội thoại", "Hide conversation").to_string(),
            on_close: close,
            p { class: "muted", "{desc}" }
            div { class: "pin-setup",
                div { class: "pin-setup-label", "{t(lang, \"Đặt mã ẩn trò chuyện (tuỳ chọn)\", \"Set hidden chat PIN (optional)\")}" }
                PinPad {
                    value: cur.clone(),
                    on_change: move |v: String| pin.set(v),
                }
                div { class: "pin-setup-hint",
                    {t(lang, "Mã 4 chữ số dùng cho MỌI thiết bị: hội thoại ẩn tìm lại bằng ô Tìm kiếm nhanh và phải nhập mã để mở. Bỏ trống: hội thoại ẩn sẽ không hiện ở tìm kiếm.", "4-digit PIN applies across ALL devices: search by PIN in Quick Search to find and unlock hidden chats. Leave empty to hide from search.")}
                }
            }
            div { class: "modal-actions",
                button {
                    class: "btn ghost",
                    onclick: move |_| {
                        let mut ui = ui;
                        ui.hide_conv_for.set(None);
                    },
                    "{t(lang, \"Huỷ\", \"Cancel\")}"
                }
                button {
                    class: "btn primary",
                    disabled: !pin_ok,
                    onclick: {
                        let tid = tid.clone();
                        move |_| {
                            let mut ui = ui;
                            ui.hide_conv_for.set(None);
                            crate::hide_conv_now(ui, tid.clone(), Some(cur.clone()));
                        }
                    },
                    "{t(lang, \"Ẩn với mã\", \"Hide with PIN\")}"
                }
                button {
                    class: "btn danger",
                    onclick: {
                        let tid = tid.clone();
                        move |_| {
                            let mut ui = ui;
                            ui.hide_conv_for.set(None);
                            crate::hide_conv_now(ui, tid.clone(), None);
                        }
                    },
                    "{t(lang, \"Ẩn\", \"Hide\")}"
                }
            }
        }
    }
}

/// Modal xác nhận hành động nguy hiểm trên hội thoại (Rời nhóm / Xoá lịch sử).
#[component]
fn ConfirmThreadModal(ui: Ui, tid: String, act: String, name: String) -> Element {
    let lang = ui.lang();
    let is_leave = act == "leave";
    let title = if is_leave {
        t(lang, "Rời khỏi nhóm", "Leave group")
    } else {
        t(lang, "Xoá hội thoại", "Delete conversation")
    };
    let desc = if is_leave {
        if lang.is_en() {
            format!("Are you sure you want to leave \"{name}\"?")
        } else {
            format!("Bạn có chắc muốn rời khỏi nhóm \"{name}\"?")
        }
    } else if lang.is_en() {
        format!("All chat history with \"{name}\" on this device will be deleted.")
    } else {
        format!("Toàn bộ lịch sử trò chuyện với \"{name}\" trên thiết bị này sẽ bị xoá.")
    };
    rsx! {
        Modal {
            title: title.to_string(),
            on_close: move |_| {
                let mut ui = ui;
                ui.confirm_thread_act.set(None);
            },
            p { class: "muted", "{desc}" }
            div { class: "modal-actions",
                button {
                    class: "btn ghost",
                    onclick: move |_| {
                        let mut ui = ui;
                        ui.confirm_thread_act.set(None);
                    },
                    "{t(lang, \"Huỷ\", \"Cancel\")}"
                }
                button {
                    class: "btn danger",
                    onclick: move |_| {
                        let mut ui = ui;
                        ui.confirm_thread_act.set(None);
                        if is_leave {
                            crate::group_leave_now(ui, tid.clone(), name.clone());
                        } else {
                            crate::delete_thread_now(ui, tid.clone());
                        }
                    },
                    if is_leave { "{t(lang, \"Rời nhóm\", \"Leave group\")}" } else { "{t(lang, \"Xoá hội thoại\", \"Delete conversation\")}" }
                }
            }
        }
    }
}

/// Quy đổi số ngày tính từ 1970-01-01 sang `(năm, tháng, ngày)` (Howard Hinnant algorithm).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

#[component]
fn ReminderDetailModal(ui: Ui, rem: crate::ReminderDetailState) -> Element {
    let lang = ui.lang();
    let mut editing = use_signal(|| false);
    let init_title = rem.title.clone();
    let mut title_draft = use_signal(move || init_title);
    let mut delay_mins = use_signal(|| 60i64);
    let mut show_opts = use_signal(|| false);

    let ts_ms = if rem.due_ts > 0 { rem.due_ts } else { crate::ui::common::now_ms() };
    let secs = ts_ms / 1000 + 7 * 3600;
    let days_since_epoch = secs.div_euclid(86_400);
    let dow = (days_since_epoch + 4).rem_euclid(7);
    let dow_label = match dow {
        0 => t(lang, "CHỦ NHẬT", "SUNDAY"),
        1 => t(lang, "THỨ HAI", "MONDAY"),
        2 => t(lang, "THỨ BA", "TUESDAY"),
        3 => t(lang, "THỨ TƯ", "WEDNESDAY"),
        4 => t(lang, "THỨ NĂM", "THURSDAY"),
        5 => t(lang, "THỨ SÁU", "FRIDAY"),
        _ => t(lang, "THỨ BẢY", "SATURDAY"),
    };
    let (_, month, day) = civil_from_days(days_since_epoch);
    let day_str = format!("{day:02}");
    let month_str = if lang.is_en() {
        match month {
            1 => "JAN",
            2 => "FEB",
            3 => "MAR",
            4 => "APR",
            5 => "MAY",
            6 => "JUN",
            7 => "JUL",
            8 => "AUG",
            9 => "SEP",
            10 => "OCT",
            11 => "NOV",
            _ => "DEC",
        }
        .to_string()
    } else {
        format!("THÁNG {month}")
    };
    let created_by = t(lang, "Tạo bởi", "Created by");
    let created_lbl = if rem.created_ts > 0 {
        format!(
            "{created_by} {} - {}",
            rem.creator,
            crate::ui::common::clock(rem.created_ts)
        )
    } else {
        format!("{created_by} {}", rem.creator)
    };
    let repeat_disp = if rem.repeat_label == "Không lặp lại" {
        t(lang, "Không lặp lại", "Does not repeat")
    } else {
        rem.repeat_label.as_str()
    };
    let is_editing = *editing.read();

    rsx! {
        Modal {
            title: t(lang, "Chi tiết nhắc hẹn", "Reminder details").to_string(),
            on_close: move |_| {
                let mut ui = ui;
                ui.reminder_detail.set(None);
            },
            div { class: "rem-detail-body",
                div { class: "rem-cal-card",
                    div { class: "rem-cal-head", "{dow_label}" }
                    div { class: "rem-cal-day", "{day_str}" }
                    div { class: "rem-cal-mon", "{month_str}" }
                }
                div { class: "rem-detail-info",
                    if is_editing {
                        input {
                            class: "input",
                            placeholder: "{t(lang, \"Nội dung nhắc hẹn…\", \"Reminder content…\")}",
                            value: "{title_draft}",
                            oninput: move |e| title_draft.set(e.value()),
                        }
                        div { class: "reminder-presets",
                            for (vi_lbl, en_lbl, mins) in [
                                ("+15p", "+15m", 15i64),
                                ("+1 giờ", "+1 hour", 60),
                                ("+3 giờ", "+3 hours", 180),
                                ("Ngày mai", "Tomorrow", 1440),
                            ] {
                                button {
                                    key: "rm-ed-{mins}",
                                    class: if *delay_mins.read() == mins { "chip on" } else { "chip" },
                                    r#type: "button",
                                    onclick: move |_| delay_mins.set(mins),
                                    "{t(lang, vi_lbl, en_lbl)}"
                                }
                            }
                        }
                    } else {
                        div { class: "rem-detail-title", "{rem.title}" }
                        div { class: "rem-detail-creator", "{created_lbl}" }
                        div { class: "rem-detail-row",
                            Icon { name: "clock".to_string(), size: 14 }
                            span { "{rem.due_text}" }
                        }
                        div { class: "rem-detail-row",
                            Icon { name: "refresh".to_string(), size: 14 }
                            span { "{repeat_disp}" }
                        }
                    }
                }
            }
            if *show_opts.read() && !rem.id.is_empty() {
                div { class: "rem-opts-bar",
                    button {
                        class: "btn danger small",
                        r#type: "button",
                        onclick: {
                            let rid = rem.id.clone();
                            move |_| {
                                let mut ui = ui;
                                crate::reminder_remove_now(ui, rid.clone());
                                ui.reminder_detail.set(None);
                            }
                        },
                        Icon { name: "trash".to_string(), size: 13 }
                        span { "{t(lang, \"Xoá nhắc hẹn này\", \"Delete this reminder\")}" }
                    }
                }
            }
            div { class: "modal-actions rem-modal-foot",
                button {
                    class: "icon-btn",
                    title: "{t(lang, \"Tuỳ chọn nhắc hẹn\", \"Reminder options\")}",
                    r#type: "button",
                    onclick: move |_| {
                        let cur = *show_opts.read();
                        show_opts.set(!cur);
                    },
                    Icon { name: "sliders".to_string(), size: 15 }
                }
                div { class: "row-actions",
                    button {
                        class: "btn ghost",
                        r#type: "button",
                        onclick: move |_| {
                            if is_editing {
                                editing.set(false);
                            } else {
                                let mut ui = ui;
                                ui.reminder_detail.set(None);
                            }
                        },
                        if is_editing { "{t(lang, \"Huỷ\", \"Cancel\")}" } else { "{t(lang, \"Đóng\", \"Close\")}" }
                    }
                    if is_editing {
                        button {
                            class: "btn primary",
                            r#type: "button",
                            onclick: move |_| {
                                let mut ui = ui;
                                let t = title_draft.read().trim().to_string();
                                if !t.is_empty() {
                                    ui.reminder_title.set(t);
                                    ui.reminder_delay_mins.set(*delay_mins.read());
                                    crate::reminder_now(ui);
                                    ui.reminder_detail.set(None);
                                }
                            },
                            "{t(lang, \"Lưu thay đổi\", \"Save changes\")}"
                        }
                    } else {
                        button {
                            class: "btn primary",
                            r#type: "button",
                            onclick: move |_| editing.set(true),
                            "{t(lang, \"Chỉnh sửa\", \"Edit\")}"
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn PollDetailModal(ui: Ui, state: api::PollModalState) -> Element {
    let lang = ui.lang();
    let poll0 = state.poll.clone();
    let mut poll = use_signal(move || poll0.clone());
    let msg = state.msg.clone();
    let creator = state.creator.clone();
    let mut sel = use_signal(move || {
        let set: std::collections::HashSet<i64> = state
            .poll
            .options
            .iter()
            .filter(|o| o.voted)
            .map(|o| o.id)
            .collect();
        set
    });
    let mut busy = use_signal(|| false);
    let mut menu_open = use_signal(|| false);
    // "Bạn đã đổi lựa chọn": bật khi vote lại với tập lựa chọn khác lần vote trước.
    let mut vote_changed = use_signal(|| false);
    // Màn danh sách người bình chọn: None = danh sách lựa chọn,
    // Some(0) = tất cả người bình chọn, Some(id) = người bình chọn 1 lựa chọn.
    let mut voter_view = use_signal(|| None::<i64>);
    let mut adding = use_signal(|| false);
    let mut add_draft = use_signal(String::new);
    let mut fetched = use_signal(|| false);
    let mut resolved_profiles = use_signal(std::collections::HashMap::<String, api::UserMini>::new);
    let mut last_profile_key = use_signal(String::new);
    let pid = poll.read().poll_id;

    use_effect(move || {
        if !*fetched.peek() && pid > 0 {
            fetched.set(true);
            spawn(async move {
                if let Ok(fresh) = api::poll_detail(pid).await {
                    if *poll.peek() != fresh {
                        poll.set(fresh.clone());
                    }
                    if ui.poll_cache.peek().get(&pid) != Some(&fresh) {
                        ui.poll_cache.write().insert(pid, fresh);
                    }
                }
            });
        }
    });
    // Tự nạp thành viên nhóm khi mở modal: tên/avatar người bình chọn resolve
    // đúng ngay cả khi chưa từng mở panel Thông tin nhóm.
    {
        let members_loaded = !ui.group_info.read().members.is_empty();
        let is_group = ui
            .active
            .read()
            .as_deref()
            .map(|tid| {
                ui.threads
                    .read()
                    .iter()
                    .any(|t| t.id == tid && t.group)
            })
            .unwrap_or(false);
        let tid_now = ui.active.read().clone().unwrap_or_default();
        if is_group && !members_loaded && !tid_now.is_empty() {
            spawn(async move {
                let g = api::group_info(&tid_now).await;
                if ui.active.read().as_deref() == Some(tid_now.as_str()) {
                    ui.group_info.set(g);
                }
            });
        }
    }
    // Đồng bộ realtime: chỉ chạy khi `poll_rev` tăng (tránh tự lặp 400ms).
    let mut last_rev = use_signal(|| *ui.poll_rev.peek());
    use_effect(move || {
        let rev = *ui.poll_rev.read();
        if pid <= 0 {
            return;
        }
        if let Some(cached) = ui.poll_cache.peek().get(&pid).cloned() {
            if *poll.peek() != cached {
                poll.set(cached);
            }
        }
        if rev == *last_rev.peek() {
            return;
        }
        last_rev.set(rev);
        spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(350)).await;
            if let Ok(fresh) = api::poll_detail(pid).await {
                if *poll.peek() != fresh {
                    poll.set(fresh.clone());
                }
                if ui.poll_cache.peek().get(&pid) != Some(&fresh) {
                    ui.poll_cache.write().insert(pid, fresh);
                }
            }
        });
    });

    let cur = poll.read().clone();
    let total = cur.total_votes.max(cur.options.iter().map(|o| o.votes).sum::<i64>());
    let voter_count = {
        let mut set: std::collections::HashSet<String> = Default::default();
        for o in cur.options.iter() {
            for v in o.voters.iter() {
                set.insert(v.clone());
            }
        }
        set.len() as i64
    };
    let is_busy = *busy.read();
    let draft = add_draft.read().clone();
    let _gi_len = ui.group_info.read().members.len();
    let extra_profiles = resolved_profiles.read().clone();
    let resolve_voter = |uid: &str, hint: &str| -> (String, String) {
        crate::ui::common::resolve_person_identity(ui, uid, hint, &extra_profiles)
    };
    let voter_groups: Vec<(i64, String, Vec<(String, String, String)>)> = cur
        .options
        .iter()
        .map(|o| {
            (
                o.id,
                o.content.clone(),
                o.voters
                    .iter()
                    .map(|v| {
                        let (n, av) = resolve_voter(v, "");
                        (v.clone(), n, av)
                    })
                    .collect(),
            )
        })
        .collect();
    let all_voter_ids: Vec<String> = {
        let mut seen: std::collections::HashSet<String> = Default::default();
        let mut out: Vec<String> = Vec::new();
        for o in cur.options.iter() {
            for v in o.voters.iter() {
                if seen.insert(v.clone()) {
                    out.push(v.clone());
                }
            }
        }
        out
    };
    let all_voters: Vec<(String, String)> =
        all_voter_ids.iter().map(|v| resolve_voter(v, "")).collect();
    // View "Ai đã tham gia & lựa chọn gì": mỗi người bình chọn kèm các lựa chọn
    // hiện tại của họ (API Zalo không trả lịch sử đổi lựa chọn — chỉ trạng thái sau cùng).
    let my_uid = ui.me.read().uid.clone();
    let you_lbl = t(lang, "Bạn", "You");
    let voter_choices: Vec<(String, String, String, Vec<String>)> = all_voter_ids
        .iter()
        .map(|uid| {
            let (name, avatar) = resolve_voter(uid, "");
            let name = if uid == &my_uid {
                if name.is_empty() { you_lbl.to_string() } else { format!("{name} ({you_lbl})") }
            } else {
                name
            };
            let choices: Vec<String> = cur
                .options
                .iter()
                .filter(|o| o.voters.iter().any(|v| v == uid))
                .map(|o| o.content.clone())
                .collect();
            (uid.clone(), name, avatar, choices)
        })
        .collect();
    let viewer = *voter_view.read();
    let vid = viewer.unwrap_or(0);
    let voter_title = if vid == 0 {
        t(lang, "Tất cả người bình chọn", "All voters").to_string()
    } else {
        cur.options
            .iter()
            .find(|o| o.id == vid)
            .map(|o| o.content.clone())
            .unwrap_or_default()
    };
    let selected_voters: Vec<(String, String, String)> = if vid == 0 {
        Vec::new()
    } else {
        voter_groups
            .iter()
            .find(|(id, _, _)| *id == vid)
            .map(|(_, _, v)| v.clone())
            .unwrap_or_default()
    };
    let close = {
        let mut ui = ui;
        move |e: dioxus::prelude::MouseEvent| {
            e.stop_propagation();
            ui.poll_detail_modal.set(None);
            ui.poll_detail_edit.set(false);
        }
    };
    // Nhật ký hoạt động (ai tạo/tham gia/đổi lựa chọn/thêm lựa chọn — lúc nào)
    // lấy từ lịch sử tin `group.poll` của nhóm: API detail chỉ trả trạng thái sau cùng.
    let events = {
        let tid_e = ui.active.read().clone().unwrap_or_default();
        if cur.poll_id > 0 && !tid_e.is_empty() {
            api::poll_events_for_thread(&tid_e, cur.poll_id, 14)
        } else {
            Vec::new()
        }
    };
    // Batch-resolve mọi voter & người trong nhật ký hoạt động còn thiếu tên hoặc avatar.
    {
        let mut missing_uids: Vec<String> = Vec::new();
        for uid in &all_voter_ids {
            let (n, av) = resolve_voter(uid, "");
            if crate::ui::common::person_needs_profile_fetch(uid, &n, &av) {
                missing_uids.push(uid.clone());
            }
        }
        for ev in &events {
            let (n, av) = resolve_voter(&ev.uid, &ev.d_name);
            if crate::ui::common::person_needs_profile_fetch(&ev.uid, &n, &av) {
                missing_uids.push(ev.uid.clone());
            }
        }
        if !missing_uids.is_empty() {
            missing_uids.sort();
            missing_uids.dedup();
            let pkey = format!("{pid}:{}", missing_uids.join(","));
            if *last_profile_key.peek() != pkey {
                last_profile_key.set(pkey);
                spawn(async move {
                    let fetched = api::resolve_user_profiles_batch(missing_uids).await;
                    if !fetched.is_empty() {
                        let mut map = resolved_profiles.peek().clone();
                        let mut changed = false;
                        for (k, v) in fetched {
                            if map.get(&k) != Some(&v) {
                                map.insert(k, v);
                                changed = true;
                            }
                        }
                        if changed {
                            resolved_profiles.set(map);
                        }
                    }
                });
            }
        }
    }
    let mut close_fn = {
        let mut ui = ui;
        move || {
            ui.poll_detail_modal.set(None);
            ui.poll_detail_edit.set(false);
        }
    };

    rsx! {
        crate::ui::common::Modal {
            title: if viewer.is_some() {
                t(lang, "Danh sách bình chọn", "Voters list").to_string()
            } else {
                t(lang, "Bình chọn", "Poll").to_string()
            },
            on_close: {
                let mut ui = ui;
                move |_| {
                    ui.poll_detail_modal.set(None);
                    ui.poll_detail_edit.set(false);
                }
            },
            div { class: "pd-body",
                if viewer.is_none() {
                div { class: "pd-question", "{cur.question}" }
                if !creator.is_empty() {
                    div { class: "muted tiny", "{t(lang, \"Tạo bởi\", \"Created by\")} {creator}" }
                }
                if cur.allow_multi {
                    div { class: "pd-multi-row",
                        span { class: "pd-multi-ico", "☰" }
                        span { "{t(lang, \"Chọn nhiều phương án\", \"Multiple choice allowed\")}" }
                    }
                }
                div { class: "pd-stats",
                    button {
                        class: "pd-stats-txt",
                        r#type: "button",
                        onclick: move |e: dioxus::prelude::MouseEvent| {
                            e.stop_propagation();
                            voter_view.set(Some(0));
                        },
                        if lang.is_en() {
                            "{voter_count} voters, {total} votes"
                        } else {
                            "{voter_count} người bình chọn, {total} lượt bình chọn"
                        }
                        Icon { name: "chevron-right".to_string(), size: 11 }
                    }
                    if *vote_changed.read() {
                        span { class: "pd-changed-pill", "{t(lang, \"Bạn đã đổi lựa chọn\", \"You changed your vote\")}" }
                    }
                }
                div { class: "pd-opts",
                    for opt in cur.options.iter() {
                        {
                            let oid = opt.id;
                            let pct = if total > 0 {
                                ((opt.votes * 100) / total).clamp(0, 100)
                            } else {
                                0
                            };
                            let is_sel = sel.read().contains(&oid);
                            let voters = opt.voters.clone();
                            let votes = opt.votes;
                            let mut sel_sig = sel;
                            let mut poll_sig = poll;
                            let mut busy_sig = busy;
                            let mut ui_v = ui;
                            let allow_multi = cur.allow_multi;
                            let closed = cur.closed;
                            let pid_vote = cur.poll_id;
                            rsx! {
                                div { class: "pd-opt-row", key: "pd-{oid}",
                                    button {
                                        class: "pd-opt-btn",
                                        r#type: "button",
                                        disabled: closed || is_busy,
                                        onclick: move |e: dioxus::prelude::MouseEvent| {
                                            e.stop_propagation();
                                            if closed || pid_vote <= 0 || *busy_sig.peek() {
                                                return;
                                            }
                                            let mut set = sel_sig.read().clone();
                                            if allow_multi {
                                                if !set.remove(&oid) { set.insert(oid); }
                                            } else if set.contains(&oid) {
                                                set.remove(&oid);
                                            } else {
                                                set.clear();
                                                set.insert(oid);
                                            }
                                            sel_sig.set(set.clone());
                                            let ids: Vec<i64> = {
                                                let mut v: Vec<i64> =
                                                    set.iter().copied().collect();
                                                v.sort_unstable();
                                                v
                                            };
                                            // Đổi lựa chọn = đã vote trước đó && tập mới khác tập cũ.
                                            {
                                                let mut prev: Vec<i64> = poll_sig
                                                    .read()
                                                    .options
                                                    .iter()
                                                    .filter(|o| o.voted)
                                                    .map(|o| o.id)
                                                    .collect();
                                                prev.sort_unstable();
                                                if !prev.is_empty() && prev != ids {
                                                    vote_changed.set(true);
                                                }
                                            }
                                            let backup = poll_sig.read().clone();
                                            let mut next = backup.clone();
                                            api::poll_apply_vote(&mut next, &ids);
                                            poll_sig.set(next.clone());
                                            ui_v.poll_cache.write().insert(pid_vote, next);
                                            busy_sig.set(true);
                                            spawn_forever(async move {
                                                match api::poll_vote(pid_vote, &ids).await {
                                                    Ok(Some(updated)) => {
                                                        poll_sig.set(updated.clone());
                                                        ui_v.poll_cache.write().insert(pid_vote, updated);
                                                    }
                                                    Ok(None) => {
                                                        if let Ok(fresh) = api::poll_detail(pid_vote).await {
                                                            poll_sig.set(fresh.clone());
                                                            ui_v.poll_cache.write().insert(pid_vote, fresh);
                                                        }
                                                    }
                                                    Err(err) => {
                                                        poll_sig.set(backup.clone());
                                                        ui_v.poll_cache.write().insert(pid_vote, backup);
                                                        crate::toast(ui_v, err, true);
                                                    }
                                                }
                                                ui_v.poll_rev += 1;
                                                busy_sig.set(false);
                                            });
                                        },
                                        span {
                                            class: if is_sel { "pd-radio on" } else { "pd-radio" },
                                            if is_sel { Icon { name: "check".to_string(), size: 11 } }
                                        }
                                        div {
                                            class: "pd-bar-wrap",
                                            style: "--pct: {pct}%;",
                                            span { class: "pd-opt-text", "{opt.content}" }
                                            if votes > 0 && !cur.is_anonymous {
                                                span {
                                                    class: "pd-voter-stack",
                                                    title: "{t(lang, \"Xem danh sách người bình chọn\", \"View voters list\")}",
                                                    onclick: {
                                                        let mut vv = voter_view;
                                                        move |e: dioxus::prelude::MouseEvent| {
                                                            e.stop_propagation();
                                                            vv.set(Some(oid));
                                                        }
                                                    },
                                                    for (vname, vavatar) in voters.iter().take(3).map(|v| resolve_voter(v, "")) {
                                                        Avatar { src: vavatar, name: vname, size: 18, group: false, oa: false }
                                                    }
                                                }
                                            }
                                        }
                                        span { class: "pd-vote-count", "{votes}" }
                                    }
                                }
                            }
                        }
                    }
                }
                if !events.is_empty() {
                    div { class: "pd-events",
                        div { class: "pd-events-title", "{t(lang, \"Hoạt động\", \"Activity\")}" }
                        for ev in events.iter() {
                            {
                                let (mut ev_name, ev_avatar) = resolve_voter(&ev.uid, &ev.d_name);
                                let you_tag = format!("({you_lbl})");
                                if ev.uid == my_uid && !ev_name.contains(&you_tag) {
                                    if ev_name.is_empty() {
                                        ev_name = you_lbl.to_string();
                                    } else {
                                        ev_name = format!("{ev_name} {you_tag}");
                                    }
                                }
                                let label = match ev.kind {
                                    "create" => t(lang, "đã tạo bình chọn", "created the poll"),
                                    "vote" => t(lang, "đã tham gia bình chọn", "voted in the poll"),
                                    "change" => t(lang, "đã đổi lựa chọn", "changed their vote"),
                                    _ => t(lang, "đã thêm lựa chọn mới", "added a new option"),
                                };
                                let ev_ts = ev.ts;
                                rsx! {
                                    div {
                                        key: "pe-{ev_ts}-{ev.uid}-{ev.kind}",
                                        class: "pd-event-row",
                                        Avatar { src: ev_avatar, name: ev_name.clone(), size: 22, group: false, oa: false }
                                        span { class: "pd-event-txt", "{ev_name} {label}" }
                                        span { class: "pd-event-time", "{crate::ui::common::thread_time(ev_ts)}" }
                                    }
                                }
                            }
                        }
                    }
                }
                if cur.allow_add && !cur.closed && cur.poll_id > 0 {
                    if *adding.read() {
                        {
                            let mut adding = adding;
                            let mut add_draft = add_draft;
                            let mut busy = busy;
                            let mut poll = poll;
                            let mut ui_v = ui;
                            let pid_add = cur.poll_id;
                            let voted_ids: Vec<i64> = sel.read().iter().copied().collect();
                            let mut submit = move || {
                                let text = add_draft.read().trim().to_string();
                                if text.is_empty() || *busy.peek() {
                                    return;
                                }
                                let backup = poll.read().clone();
                                let mut next = backup.clone();
                                next.options.push(api::PollOption {
                                    id: -1,
                                    content: text.clone(),
                                    votes: 0,
                                    voted: false,
                                    voters: Vec::new(),
                                });
                                poll.set(next.clone());
                                ui_v.poll_cache.write().insert(pid_add, next);
                                adding.set(false);
                                busy.set(true);
                                let voted = voted_ids.clone();
                                spawn_forever(async move {
                                    match api::poll_add_option(pid_add, &[text], &voted).await {
                                        Ok(Some(updated)) => {
                                            add_draft.set(String::new());
                                            poll.set(updated.clone());
                                            ui_v.poll_cache.write().insert(pid_add, updated);
                                        }
                                        Ok(None) => {
                                            add_draft.set(String::new());
                                            if let Ok(fresh) = api::poll_detail(pid_add).await {
                                                poll.set(fresh.clone());
                                                ui_v.poll_cache.write().insert(pid_add, fresh);
                                            }
                                        }
                                        Err(err) => {
                                            poll.set(backup.clone());
                                            ui_v.poll_cache.write().insert(pid_add, backup);
                                            crate::toast(ui_v, err, true);
                                        }
                                    }
                                    ui_v.poll_rev += 1;
                                    busy.set(false);
                                });
                            };
                            rsx! {
                                div { class: "pd-add-row",
                                    input {
                                        class: "input small",
                                        id: "pd-add-input",
                                        placeholder: "{t(lang, \"Tên lựa chọn mới… (Enter để thêm)\", \"New option… (Press Enter to add)\")}",
                                        value: "{draft}",
                                        oninput: move |e| add_draft.set(e.value()),
                                        onmounted: move |_| {
                                            let _ = document::eval(
                                                "document.getElementById('pd-add-input')?.focus();",
                                            );
                                        },
                                        onkeydown: move |e| {
                                            if e.key() == Key::Enter {
                                                e.prevent_default();
                                                e.stop_propagation();
                                                submit();
                                            } else if e.key() == Key::Escape {
                                                e.stop_propagation();
                                                adding.set(false);
                                            }
                                        },
                                    }
                                }
                            }
                        }
                    } else {
                        button {
                            class: "pd-add-btn",
                            r#type: "button",
                            disabled: is_busy,
                            onclick: {
                                let mut adding = adding;
                                move |e: dioxus::prelude::MouseEvent| {
                                    e.stop_propagation();
                                    adding.set(true);
                                }
                            },
                            Icon { name: "plus".to_string(), size: 14 }
                            "{t(lang, \"Thêm lựa chọn\", \"Add option\")}"
                        }
                    }
                }
                if *menu_open.read() || *adding.read() {
                    div {
                        class: "pd-menu-backdrop",
                        onclick: move |e: dioxus::prelude::MouseEvent| {
                            e.stop_propagation();
                            menu_open.set(false);
                            adding.set(false);
                        }
                    }
                }
                } else {
                    div { class: "pd-voter-screen",
                        div { class: "pd-voter-head",
                            button {
                                class: "pd-back",
                                r#type: "button",
                                onclick: move |e: dioxus::prelude::MouseEvent| {
                                    e.stop_propagation();
                                    voter_view.set(None);
                                },
                                "‹"
                            }
                            div { class: "pd-voter-title", "{voter_title}" }
                        }
                        div { class: "pd-voter-list",
                            if vid == 0 {
                                // "Ai đã tham gia, lựa chọn gì": mỗi người một hàng,
                                // kèm chip các lựa chọn hiện tại của họ.
                                for (vuid, vname, vavatar, vchoices) in voter_choices.iter() {
                                    div {
                                        class: "pd-voter-row clickable",
                                        key: "vc-{vuid}",
                                        onclick: {
                                            let vuid = vuid.clone();
                                            let vname = vname.clone();
                                            let vavatar = vavatar.clone();
                                            move |e: dioxus::prelude::MouseEvent| {
                                                e.stop_propagation();
                                                if !vuid.is_empty() && vuid != "0" {
                                                    crate::open_person_card(
                                                        ui,
                                                        api::GroupMember {
                                                            uid: vuid.clone(),
                                                            name: vname.clone(),
                                                            avatar: vavatar.clone(),
                                                            ..Default::default()
                                                        },
                                                    );
                                                }
                                            }
                                        },
                                        Avatar { src: vavatar.clone(), name: vname.clone(), size: 28, group: false, oa: false }
                                        div { class: "pd-voter-meta",
                                            span { class: "pd-voter-name", "{vname}" }
                                            div { class: "pd-voter-choices",
                                                for (ci, ch) in vchoices.iter().enumerate() {
                                                    span { class: "pd-voter-choice", key: "vc-c-{vuid}-{ci}", "{ch}" }
                                                }
                                            }
                                        }
                                    }
                                }
                                if all_voters.is_empty() {
                                    div { class: "pd-voter-empty", "{t(lang, \"Chưa có ai bình chọn\", \"No votes yet\")}" }
                                }
                            } else {
                                if selected_voters.is_empty() {
                                    div { class: "pd-voter-empty", "{t(lang, \"Chưa có ai bình chọn\", \"No votes yet\")}" }
                                } else {
                                    for (vuid, vname, vavatar) in selected_voters.iter() {
                                        div {
                                            class: "pd-voter-row clickable",
                                            key: "sv-{vuid}",
                                            onclick: {
                                                let vuid = vuid.clone();
                                                let vname = vname.clone();
                                                let vavatar = vavatar.clone();
                                                move |e: dioxus::prelude::MouseEvent| {
                                                    e.stop_propagation();
                                                    if !vuid.is_empty() && vuid != "0" {
                                                        crate::open_person_card(
                                                            ui,
                                                            api::GroupMember {
                                                                uid: vuid.clone(),
                                                                name: vname.clone(),
                                                                avatar: vavatar.clone(),
                                                                ..Default::default()
                                                            },
                                                        );
                                                    }
                                                }
                                            },
                                            Avatar { src: vavatar.clone(), name: vname.clone(), size: 28, group: false, oa: false }
                                            span { class: "pd-voter-name", "{vname}" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            div { class: "pd-foot",
                if viewer.is_none() {
                if !*menu_open.read() {
                    button {
                        class: "pd-gear",
                        r#type: "button",
                        onclick: move |e: dioxus::prelude::MouseEvent| {
                            e.stop_propagation();
                            menu_open.set(true);
                        },
                        Icon { name: "tools".to_string(), size: 15 }
                    }
                } else {
                    div { class: "pd-menu",
                        button {
                            class: "pd-menu-item",
                            r#type: "button",
                            onclick: {
                                let mut ui = ui;
                                let tid = ui.active.read().clone().unwrap_or_default();
                                let m2 = msg.clone();
                                let mut close = close_fn;
                                move |e: dioxus::prelude::MouseEvent| {
                                    e.stop_propagation();
                                    menu_open.set(false);
                                    close();
                                    let my_uid = ui.me.read().uid.clone();
                                    let my_name = ui.me.read().name.clone();
                                    let sender_uid = if m2.mine {
                                        my_uid
                                    } else if !m2.sender_uid.is_empty() {
                                        m2.sender_uid.clone()
                                    } else {
                                        tid.clone()
                                    };
                                    let sender_name = if m2.mine { my_name } else { m2.sender.clone() };
                                    let text = format!("{}: {}", t(lang, "Bình chọn", "Poll"), cur.question);
                                    let msg_type = m2.kind.clone();
                                    let tid = tid.clone();
                                    let m2 = m2.clone();
                                    spawn_forever(async move {
                                        match crate::api::pin(&tid, &m2.id, &m2.cli_id, &sender_uid, &sender_name, &text, &msg_type).await {
                                            Ok(()) => {
                                                crate::toast(ui, t(ui.lang(), "Đã ghim bình chọn", "Poll pinned"), false);
                                                let pins = crate::api::pinned(&tid).await;
                                                ui.pinned.set(pins);
                                            }
                                            Err(err) => crate::toast(ui, err, true),
                                        }
                                    });
                                }
                            },
                            "{t(lang, \"Ghim lên đầu trò chuyện\", \"Pin to top of chat\")}"
                        }
                        button {
                            class: "pd-menu-item",
                            r#type: "button",
                            onclick: {
                                let mut ui = ui;
                                let m2 = msg.clone();
                                move |e: dioxus::prelude::MouseEvent| {
                                    e.stop_propagation();
                                    menu_open.set(false);
                                    let idx = ui.messages.read().iter().position(|mm| mm.id == m2.id);
                                    if let Some(i) = idx {
                                        ui.poll_detail_modal.set(None);
                                        ui.poll_detail_edit.set(false);
                                        ui.forward_for.set(Some(i));
                                    } else {
                                        crate::toast(
                                            ui,
                                            t(ui.lang(), "Không tìm thấy tin bình chọn để chuyển tiếp", "Poll message not found to forward"),
                                            true,
                                        );
                                    }
                                }
                            },
                            "{t(lang, \"Gửi vào nhóm\", \"Forward to group\")}"
                        }
                        if !cur.closed && cur.poll_id > 0 {
                            button {
                                class: "pd-menu-item",
                                r#type: "button",
                                onclick: {
                                    let pid_lock = cur.poll_id;
                                    let mut close = close_fn;
                                    move |e: dioxus::prelude::MouseEvent| {
                                        e.stop_propagation();
                                        menu_open.set(false);
                                        let pid = pid_lock;
                                        busy.set(true);
                                        spawn(async move {
                                            match api::poll_lock(pid).await {
                                                Ok(()) => {
                                                    let mut p = poll.read().clone();
                                                    p.closed = true;
                                                    poll.set(p);
                                                    ui.poll_rev += 1;
                                                    crate::toast(ui, t(ui.lang(), "Đã khoá bình chọn", "Poll closed"), false);
                                                    close();
                                                }
                                                Err(err) => {
                                                    busy.set(false);
                                                    crate::toast(ui, err, true);
                                                }
                                            }
                                        });
                                    }
                                },
                                "{t(lang, \"Khoá bình chọn\", \"Close poll\")}"
                            }
                        }
                    }
                }
                div { class: "pd-foot-spacer" }
                button {
                    class: "btn ghost",
                    r#type: "button",
                    disabled: is_busy,
                    onclick: close,
                    "{t(lang, \"Đóng\", \"Close\")}"
                }
                } else {
                    div { class: "pd-foot-spacer" }
                    button {
                        class: "btn ghost",
                        r#type: "button",
                        onclick: close,
                        "{t(lang, \"Đóng\", \"Close\")}"
                    }
                }
            }
        }
    }
}

/// Modal tạo bình chọn mới trong nhóm (`POST {group_poll}/api/poll/create`, 12080).
#[component]
fn CreatePollModal(ui: Ui) -> Element {
    let lang = ui.lang();
    let Some(gid) = ui.active.read().clone() else {
        return rsx! {};
    };
    let mut question = use_signal(String::new);
    let mut options = use_signal(|| vec![String::new(), String::new()]);
    let mut allow_multi = use_signal(|| true);
    let mut allow_add = use_signal(|| true);
    let mut is_anonymous = use_signal(|| false);
    // Copy từ bình chọn có sẵn: điền sẵn câu hỏi + phương án. Nhận mọi bản
    // prefill (nhẹ trước, đủ sau) nhưng chỉ điền chỗ còn trống — không đè tay
    // người dùng; phần cài đặt chỉ áp một lần đầu.
    let mut settings_done = use_signal(|| false);
    use_effect(move || {
        let Some(p) = ui.poll_prefill.read().clone() else {
            return;
        };
        ui.poll_prefill.set(None);
        let opts: Vec<String> = p.options.iter().map(|o| o.content.clone()).collect();
        if question.read().trim().is_empty() && !p.question.is_empty() {
            question.set(p.question.clone());
        }
        if opts.len() >= 2 && options.read().iter().all(|s| s.trim().is_empty()) {
            options.set(opts);
        }
        if !*settings_done.read() {
            settings_done.set(true);
            allow_multi.set(p.allow_multi);
            allow_add.set(p.allow_add);
            is_anonymous.set(p.is_anonymous);
        }
    });

    let opts_now = options.read().clone();
    let valid_count = opts_now.iter().filter(|s| !s.trim().is_empty()).count();
    let can_submit = !question.read().trim().is_empty() && valid_count >= 2;

    rsx! {
        Modal {
            title: t(lang, "Tạo bình chọn nhóm", "Create group poll").to_string(),
            on_close: move |_| {
                let mut ui = ui;
                ui.poll_modal_open.set(false);
            },
            div { class: "poll-form",
                label { class: "field-lbl", "{t(lang, \"Chủ đề bình chọn\", \"Poll question\")}" }
                input {
                    class: "input",
                    id: "poll-question-input",
                    placeholder: "{t(lang, \"Đặt câu hỏi bình chọn…\", \"Ask a question…\")}",
                    value: "{question}",
                    oninput: move |e| question.set(e.value()),
                    onmounted: move |_| {
                        let _ = document::eval(
                            "document.getElementById('poll-question-input')?.focus();",
                        );
                    },
                }
                label { class: "field-lbl", "{t(lang, \"Các phương án\", \"Options\")}" }
                div { class: "poll-form-opts",
                    for (idx, val) in opts_now.iter().enumerate() {
                        div { key: "pf-{idx}", class: "row",
                            input {
                                class: "input",
                                placeholder: format!("{} {}", t(lang, "Phương án", "Option"), idx + 1),
                                value: "{val}",
                                oninput: move |e| {
                                    let mut cur = options.read().clone();
                                    if let Some(slot) = cur.get_mut(idx) {
                                        *slot = e.value();
                                    }
                                    options.set(cur);
                                },
                            }
                            if opts_now.len() > 2 {
                                button {
                                    class: "icon-btn danger",
                                    r#type: "button",
                                    title: "{t(lang, \"Xoá phương án\", \"Remove option\")}",
                                    onclick: move |_| {
                                        let mut cur = options.read().clone();
                                        if idx < cur.len() && cur.len() > 2 {
                                            cur.remove(idx);
                                            options.set(cur);
                                        }
                                    },
                                    crate::ui::common::Icon { name: "close".to_string(), size: 13 }
                                }
                            }
                        }
                    }
                    if opts_now.len() < 10 {
                        button {
                            class: "btn ghost small",
                            r#type: "button",
                            onclick: move |_| {
                                let mut cur = options.read().clone();
                                cur.push(String::new());
                                options.set(cur);
                            },
                            "{t(lang, \"+ Thêm phương án\", \"+ Add option\")}"
                        }
                    }
                }
                label { class: "check-row",
                    input {
                        r#type: "checkbox",
                        checked: *allow_multi.read(),
                        onchange: move |e| allow_multi.set(e.checked()),
                    }
                    span { "{t(lang, \"Cho phép chọn nhiều phương án\", \"Allow multiple choices\")}" }
                }
                label { class: "check-row",
                    input {
                        r#type: "checkbox",
                        checked: *allow_add.read(),
                        onchange: move |e| allow_add.set(e.checked()),
                    }
                    span { "{t(lang, \"Cho phép thành viên thêm phương án mới\", \"Allow members to add options\")}" }
                }
                label { class: "check-row",
                    input {
                        r#type: "checkbox",
                        checked: *is_anonymous.read(),
                        onchange: move |e| is_anonymous.set(e.checked()),
                    }
                    span { "{t(lang, \"Bình chọn ẩn danh\", \"Anonymous voting\")}" }
                }
            }
            div { class: "modal-actions",
                button {
                    class: "btn ghost",
                    onclick: move |_| {
                        let mut ui = ui;
                        ui.poll_modal_open.set(false);
                    },
                    "{t(lang, \"Huỷ\", \"Cancel\")}"
                }
                button {
                    class: "btn primary",
                    disabled: !can_submit,
                    onclick: move |_| {
                        crate::poll_create_now(
                            ui,
                            gid.clone(),
                            question.read().clone(),
                            options.read().clone(),
                            *allow_multi.read(),
                            *allow_add.read(),
                            *is_anonymous.read(),
                        );
                    },
                    "{t(lang, \"Tạo bình chọn\", \"Create poll\")}"
                }
            }
        }
    }
}

/// Modal xem trước bộ sticker khi click vào sticker trong khung chat,
/// cho phép tải/lưu bộ sticker về tài khoản (nếu chưa có) hoặc gửi ngay 1 sticker trong bộ.
#[component]
fn StickerPackPreviewModal(ui: Ui, cat: i64) -> Element {
    let lang = ui.lang();
    let saved_packs = ui.saved_packs.read().clone();
    let owned_ids = ui.owned_packs.read().clone();
    let store_packs = ui.sticker_store_packs.read().clone();
    let detail = ui.sticker_preview_detail.read().clone();
    let pack = detail
        .or_else(|| saved_packs.iter().find(|p| p.id == cat).cloned())
        .or_else(|| store_packs.iter().find(|p| p.id == cat).cloned())
        .or_else(|| ui.sticker_packs.read().iter().find(|p| p.id == cat).cloned());
    let pack_name = pack
        .as_ref()
        .map(|p| p.name.trim())
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| api::pack_display_name(cat, &saved_packs, &store_packs));
    let is_saved = saved_packs.iter().any(|p| p.id == cat);
    let is_owned = is_saved || owned_ids.contains(&cat);
    let hits = ui
        .sticker_pack_hits
        .read()
        .get(&cat)
        .cloned()
        .unwrap_or_default();
    let loading = ui.sticker_pack_loading.read().contains(&cat);
    let total = pack
        .as_ref()
        .map(|p| p.total)
        .filter(|&n| n > 0)
        .unwrap_or(hits.len() as i64);

    rsx! {
        Modal {
            title: t(lang, "Bộ sticker", "Sticker pack").to_string(),
            on_close: move |_| {
                let mut ui = ui;
                ui.sticker_preview_pack.set(None);
                ui.sticker_preview_detail.set(None);
            },
            div { class: "stk-preview-head",
                div { class: "stk-preview-meta",
                    div { class: "stk-preview-name", "{pack_name}" }
                    div { class: "muted small",
                        if total > 0 {
                            "{total} {t(lang, \"sticker\", \"stickers\")}"
                        } else {
                            "{t(lang, \"Đang tải thông tin bộ…\", \"Loading pack info…\")}"
                        }
                    }
                }
                if is_owned {
                    button {
                        class: "btn ghost",
                        r#type: "button",
                        onclick: move |_| crate::toggle_saved_pack(ui, cat),
                        if is_saved {
                            "{t(lang, \"Đã tải · Bỏ lưu\", \"Downloaded · Remove\")}"
                        } else {
                            "{t(lang, \"Đã sở hữu\", \"Owned\")}"
                        }
                    }
                } else {
                    button {
                        class: "btn primary",
                        r#type: "button",
                        onclick: move |_| crate::toggle_saved_pack(ui, cat),
                        Icon { name: "download".to_string(), size: 15 }
                        span { "{t(lang, \"Tải bộ sticker\", \"Download sticker pack\")}" }
                    }
                }
            }
            div { class: "stk-preview-grid",
                if loading && hits.is_empty() {
                    div { class: "empty-note", "{t(lang, \"Đang tải danh sách sticker…\", \"Loading stickers…\")}" }
                } else if hits.is_empty() {
                    div { class: "empty-note", "{t(lang, \"Không tải được preview của bộ sticker này.\", \"Could not load preview for this sticker pack.\")}" }
                } else {
                    for h in hits {
                        {
                            let sid = h.id;
                            let kind = h.kind;
                            let src = h.thumb_src(130);
                            rsx! {
                                button {
                                    key: "spv-{sid}",
                                    class: "stk-preview-cell",
                                    r#type: "button",
                                    title: "{t(lang, \"Nhấn để gửi sticker này\", \"Click to send this sticker\")}",
                                    onclick: move |_| {
                                        let mut ui = ui;
                                        ui.sticker_preview_pack.set(None);
                                        ui.sticker_preview_detail.set(None);
                                        crate::send_sticker_now(ui, sid, cat, kind);
                                    },
                                    Img {
                                        src,
                                        class: "sticker-img".to_string(),
                                        width: 82,
                                        fallback: String::new(),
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
