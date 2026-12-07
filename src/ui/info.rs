//! Panel phải — view profile "tunnel" từ dữ liệu thread có sẵn (như Zalo PC):
//! nhận diện + quick actions, lịch sử tin nhắn, thành viên nhóm, danh sách
//! nhắc hẹn, tin ghim, ảnh/video, file, link, tuỳ chọn (biệt danh/đổi tên
//! nhóm) và hàng danger ẩn/xoá lịch sử.
//!
//! Dữ liệu chỉ từ backend có sẵn (messages/media/pinned/reminders/group_info)
//! — không API mới, không dữ liệu giả: thiếu gì section hiển thị "chưa có".
//! `ui.info_tab` đóng vai trò neo cuộn: 0 nhận diện, 1 ghim, 2 nhắc hẹn,
//! 3 tuỳ chọn.

use dioxus::core::spawn_forever;
use dioxus::prelude::*;

use crate::api;
use crate::i18n::{t, Lang};
use crate::ui::common::{clock, fmt_size, thread_time, Avatar, EmojiText, GroupAvatar, Icon, Img};
use crate::ui::profile;
use crate::Ui;

fn current_uid(ui: &Ui) -> String {
    let m = ui.me.read().uid.clone();
    if !m.is_empty() {
        m
    } else {
        ui.my_uid.read().clone()
    }
}

fn group_roles(ui: &Ui, group: &api::GroupInfo) -> (bool, bool) {
    let me_uid = current_uid(ui);
    if me_uid.is_empty() {
        return (false, false);
    }
    let is_leader = !group.creator_id.is_empty() && group.creator_id == me_uid;
    let is_admin = is_leader
        || group.admin_ids.iter().any(|a| a == &me_uid)
        || group.members.iter().any(|m| m.uid == me_uid && m.admin);
    (is_leader, is_admin)
}

fn same_group_id(a: &str, b: &str) -> bool {
    let na = a.trim().strip_prefix("group/").unwrap_or(a.trim());
    let nb = b.trim().strip_prefix("group/").unwrap_or(b.trim());
    !na.is_empty() && na == nb
}

fn group_member_avatars(group: &api::GroupInfo, thread: &api::Thread, matched: bool) -> Vec<String> {
    if matched && !group.member_avatars.is_empty() {
        group.member_avatars.clone()
    } else if !thread.member_avatars.is_empty() {
        thread.member_avatars.clone()
    } else if matched {
        group
            .members
            .iter()
            .filter(|m| !m.avatar.is_empty())
            .take(4)
            .map(|m| m.avatar.clone())
            .collect()
    } else {
        Vec::new()
    }
}

/// Màu nhãn đuôi file giống Zalo PC (`MD`, `PDF`, `DOC`, `XLS`, `ZIP`...).
fn ext_color_class(ext: &str) -> &'static str {
    match ext {
        "PDF" => "fext-red",
        "DOC" | "DOCX" | "TXT" | "MD" => "fext-blue",
        "XLS" | "XLSX" | "CSV" => "fext-green",
        "PPT" | "PPTX" => "fext-orange",
        "ZIP" | "RAR" | "7Z" | "TAR" | "GZ" => "fext-purple",
        _ => "fext-cyan",
    }
}

fn ttl_label(ttl_ms: i64, lang: Lang) -> &'static str {
    match ttl_ms {
        0 => t(lang, "Không bao giờ", "Never"),
        1..=86_400_000 => t(lang, "1 ngày", "1 day"),
        86_400_001..=604_800_000 => t(lang, "7 ngày", "7 days"),
        _ => t(lang, "30 ngày", "30 days"),
    }
}

/// Scroll tới section neo theo `ui.info_tab` mỗi khi panel mở / tab đổi.
fn scroll_to_anchor(tab: usize) {
    let js = format!(
        "(()=>{{const el=document.getElementById('info-sec-{tab}');if(el)el.scrollIntoView({{block:'start'}});}})()"
    );
    let _ = dioxus::document::eval(&js);
}

#[component]
pub fn InfoPanel(ui: Ui) -> Element {
    let lang = ui.lang();
    // Accordion trạng thái thu gọn cho từng mục trong InfoPanel (mặc định thu gọn Nhắc hẹn để
    // Ảnh/Video 4x, File, Link, Thiết lập bảo mật hiện ngay đồng nhất cho cả 1-1 lẫn Nhóm).
    let mut collapsed = use_signal(|| {
        let mut s = std::collections::HashSet::<&'static str>::new();
        s.insert("reminders");
        s
    });
    // Mở rộng "Xem tất cả" trực tiếp trong sidepanel (None = tổng quan, Some(0/1/2) = Ảnh/Video, File, Link).
    let mut archive_tab = use_signal(|| None::<usize>);
    let mut archive_q = use_signal(String::new);
    // Tin nhắn tự xóa (TTL thật từ `/api/conv/autodelete/getConvers`).
    let mut auto_del_ttl = use_signal(|| 0i64);
    let mut auto_del_open = use_signal(|| false);
    let mut auto_del_tid = use_signal(String::new);
    let mut poll_hyd_tid = use_signal(String::new);
    let mut confirm_info_disperse = use_signal(|| false);

    use_effect(move || {
        let Some(t) = ui.active.read().clone() else {
            return;
        };
        if *auto_del_tid.peek() != t {
            auto_del_tid.set(t.clone());
            archive_tab.set(None);
            archive_q.set(String::new());
            auto_del_open.set(false);
            confirm_info_disperse.set(false);
            spawn(async move {
                let ttl = api::get_auto_delete_ttl(&t).await;
                if *auto_del_tid.peek() == t {
                    auto_del_ttl.set(ttl);
                }
            });
        }
    });

    use_effect(move || {
        let tab = *ui.info_tab.read();
        let open = *ui.show_info.read();
        if tab == 2 {
            collapsed.write().remove("reminders");
        }
        spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            if open {
                scroll_to_anchor(tab);
            }
        });
    });

    let Some(tid) = ui.active.read().clone() else {
        return rsx! {};
    };
    let thread = ui
        .threads
        .read()
        .iter()
        .find(|t| t.id == tid)
        .cloned()
        .unwrap_or_default();
    let media = ui.media.read().clone();
    let group = ui.group_info.read().clone();
    let reminders = ui.reminders.read().clone();
    let messages = ui.messages.read().clone();
    let is_group = thread.group;
    let is_oa = thread.oa;

    let is_closed = |k: &'static str| collapsed.read().contains(k);
    let mut toggle_sec = move |k: &'static str| {
        let mut set = collapsed.write();
        if !set.remove(k) {
            set.insert(k);
        }
    };

    // Hợp nhất link từ DB (`media.links`) + fallback trích từ `messages` đang mở (không trùng,
    // lọc bỏ link GIF Zalo, ảnh/file/ecard/doodle nội bộ và danh thiếp `zaloapp.com`).
    let all_links: Vec<api::MediaLink> = {
        let mut out: Vec<api::MediaLink> = media
            .links
            .iter()
            .filter(|l| profile::is_user_shared_link(&l.url))
            .cloned()
            .collect();
        for l in profile::extract_links(&messages, 64) {
            if !out.iter().any(|x| x.url == l.url) {
                let host = l
                    .url
                    .trim()
                    .split("://")
                    .nth(1)
                    .unwrap_or(l.url.trim())
                    .split('/')
                    .next()
                    .unwrap_or("")
                    .trim_start_matches("www.")
                    .to_string();
                let host = if host.is_empty() { l.label.clone() } else { host };
                out.push(api::MediaLink {
                    url: l.url,
                    title: l.label,
                    host,
                    thumb: String::new(),
                    ts: 0,
                });
            }
        }
        out
    };
    let photo_grid = profile::media_grid(&media, 8);

    // Chế độ xem mở rộng trong sidepanel khi bấm "Xem tất cả" (Ảnh/Video · File · Link).
    if let Some(atab) = *archive_tab.read() {
        let q_low = archive_q.read().trim().to_lowercase();
        let filt_files: Vec<api::MediaFile> = media
            .files
            .iter()
            .filter(|f| q_low.is_empty() || f.title.to_lowercase().contains(&q_low))
            .cloned()
            .collect();
        let filt_links: Vec<api::MediaLink> = all_links
            .iter()
            .filter(|l| {
                q_low.is_empty()
                    || l.title.to_lowercase().contains(&q_low)
                    || l.url.to_lowercase().contains(&q_low)
                    || l.host.to_lowercase().contains(&q_low)
            })
            .cloned()
            .collect();
        return rsx! {
            aside { class: "info",
                header { class: "info-head",
                    button {
                        class: "icon-btn",
                        title: "{t(lang, \"Quay lại\", \"Back\")}",
                        onclick: move |_| archive_tab.set(None),
                        Icon { name: "chevron-left".to_string(), size: 15 }
                    }
                    span { class: "info-head-title", "{t(lang, \"Kho lưu trữ\", \"Shared storage\")}" }
                    button {
                        class: "icon-btn",
                        title: "{t(lang, \"Đóng\", \"Close\")}",
                        onclick: move |_| {
                            let mut ui = ui;
                            ui.show_info.set(false);
                        },
                        Icon { name: "close".to_string(), size: 15 }
                    }
                }
                div { class: "info-arch-tabs",
                    for (ti, lbl, cnt) in [
                        (0usize, t(lang, "Ảnh/Video", "Photos/Videos"), media.photos.len()),
                        (1usize, t(lang, "File", "Files"), media.files.len()),
                        (2usize, t(lang, "Link", "Links"), all_links.len()),
                    ] {
                        button {
                            key: "at-{ti}",
                            class: if atab == ti { "info-arch-tab on" } else { "info-arch-tab" },
                            r#type: "button",
                            onclick: move |_| archive_tab.set(Some(ti)),
                            "{lbl} ({cnt})"
                        }
                    }
                }
                if atab != 0 {
                    div { class: "info-arch-search",
                        input {
                            class: "input",
                            placeholder: if atab == 1 {
                                t(lang, "Tìm tên file…", "Search files…")
                            } else {
                                t(lang, "Tìm liên kết…", "Search links…")
                            },
                            value: "{archive_q}",
                            oninput: move |e| archive_q.set(e.value()),
                        }
                    }
                }
                div { class: "info-body",
                    match atab {
                        0 => rsx! {
                            if media.photos.is_empty() {
                                div { class: "muted tiny pad-x", "{t(lang, \"Chưa có ảnh/video được đồng bộ trong hội thoại này\", \"No synced photos/videos in this conversation\")}" }
                            } else {
                                div { class: "photo-grid photo-grid-4x",
                                    for (i, p) in media.photos.iter().enumerate() {
                                        {render_photo_cell(ui, i, p)}
                                    }
                                }
                            }
                        },
                        1 => rsx! {
                            if filt_files.is_empty() {
                                div { class: "muted tiny pad-x", "{t(lang, \"Không có tệp nào phù hợp\", \"No matching files\")}" }
                            } else {
                                div { class: "file-list",
                                    for (i, f) in filt_files.iter().enumerate() {
                                        {render_file_row(ui, i, f)}
                                    }
                                }
                            }
                        },
                        _ => rsx! {
                            if filt_links.is_empty() {
                                div { class: "muted tiny pad-x", "{t(lang, \"Không có liên kết nào phù hợp\", \"No matching links\")}" }
                            } else {
                                div { class: "file-list",
                                    for (i, l) in filt_links.iter().enumerate() {
                                        {render_link_row(i, l)}
                                    }
                                }
                            }
                        },
                    }
                }
            }
        };
    }

    let head_title = if is_group {
        t(lang, "Thông tin nhóm", "Group info")
    } else {
        t(lang, "Thông tin hội thoại", "Conversation info")
    };
    let cur_ttl = *auto_del_ttl.read();
    let tid_sec_del = tid.clone();
    let tid_sec_leave = tid.clone();
    let tid_sec_hide = tid.clone();
    let tname_sec_del = thread.name.clone();
    let tname_sec_leave = thread.name.clone();
    let tname_sec_hide = thread.name.clone();

    let group_matched = same_group_id(&group.id, &tid);
    let (info_is_leader, info_is_admin) = if group_matched {
        group_roles(&ui, &group)
    } else {
        (false, false)
    };
    let info_can_edit_av = !group_matched || info_is_admin || !group.settings.block_name;
    let info_grp_av = if group_matched && !group.avatar.is_empty() {
        group.avatar.clone()
    } else {
        thread.avatar.clone()
    };
    let info_grp_mem_avs = group_member_avatars(&group, &thread, group_matched);
    let info_grp_total = if group_matched {
        group.total.max(thread.member).max(group.members.len() as i64)
    } else {
        thread.member
    };
    let tid_av_up = tid.clone();
    let tid_mgr = tid.clone();

    rsx! {
        aside { class: "info",
            header { class: "info-head",
                span { class: "info-head-title", "{head_title}" }
                button {
                    class: "icon-btn",
                    title: "{t(lang, \"Đóng\", \"Close\")}",
                    onclick: move |_| {
                        let mut ui = ui;
                        ui.show_info.set(false);
                    },
                    Icon { name: "close".to_string(), size: 15 }
                }
            }

            if is_group {
                div { class: "info-grp",
                    div { class: "gcard-av-wrap",
                        GroupAvatar {
                            src: info_grp_av,
                            name: thread.name.clone(),
                            member_avatars: info_grp_mem_avs,
                            member_count: info_grp_total,
                            size: 58,
                        }
                        button {
                            class: "gcard-av-cam",
                            r#type: "button",
                            disabled: !info_can_edit_av,
                            title: "{t(lang, \"Đổi ảnh đại diện nhóm\", \"Change group avatar\")}",
                            onclick: move |_| crate::pick_and_upload_group_avatar(ui, tid_av_up.clone()),
                            Icon { name: "camera".to_string(), size: 12 }
                        }
                    }
                    div { class: "info-name", "{thread.name}" }
                    if info_grp_total > 0 {
                        div { class: "info-sub", "{info_grp_total} {t(lang, \"thành viên\", \"members\")}" }
                    }
                }
            }

            div { class: "info-quick",
                if is_group {
                    // Nhóm chỉ hỗ trợ gọi video (bỏ gọi thoại nhóm).
                    button {
                        class: "q",
                        onclick: move |_| crate::start_call(ui, true),
                        span { class: "q-ic", Icon { name: "video".to_string(), size: 15 } }
                        span { "{t(lang, \"Gọi video\", \"Video call\")}" }
                    }
                    button {
                        class: "q",
                        title: "{t(lang, \"Thêm thành viên vào nhóm\", \"Add members to group\")}",
                        onclick: move |_| {
                            let mut ui = ui;
                            if ui.friends.read().is_empty() {
                                crate::load_contacts_now(ui);
                            }
                            ui.invite_group_open.set(true);
                        },
                        span { class: "q-ic", Icon { name: "add-member".to_string(), size: 15 } }
                        span { "{t(lang, \"Thêm\", \"Add\")}" }
                    }
                    button {
                        class: "q",
                        title: "{t(lang, \"Tạo bình chọn mới trong nhóm\", \"Create a new group poll\")}",
                        onclick: move |_| {
                            let mut ui = ui;
                            ui.poll_modal_open.set(true);
                        },
                        span { class: "q-ic", Icon { name: "tools".to_string(), size: 15 } }
                        span { "{t(lang, \"Bình chọn\", \"Poll\")}" }
                    }
                    button {
                        class: "q",
                        title: "{t(lang, \"Quản lý nhóm\", \"Manage group\")}",
                        onclick: move |_| crate::open_group_settings_popup(ui, tid_mgr.clone()),
                        span { class: "q-ic", Icon { name: "settings".to_string(), size: 15 } }
                        span { "{t(lang, \"Quản lý nhóm\", \"Manage group\")}" }
                    }
                } else {
                    if !thread.oa {
                        button {
                            class: "q",
                            onclick: move |_| crate::start_call(ui, false),
                            span { class: "q-ic", Icon { name: "phone".to_string(), size: 15 } }
                            span { "{t(lang, \"Gọi thoại\", \"Voice call\")}" }
                        }
                        button {
                            class: "q",
                            onclick: move |_| crate::start_call(ui, true),
                            span { class: "q-ic", Icon { name: "video".to_string(), size: 15 } }
                            span { "{t(lang, \"Gọi video\", \"Video call\")}" }
                        }
                    }
                    button {
                        class: if thread.pinned { "q active" } else { "q" },
                        onclick: move |_| crate::conv_now(ui, "pin", !thread.pinned),
                        span { class: "q-ic", Icon { name: "pin".to_string(), size: 15 } }
                        span { if thread.pinned { "{t(lang, \"Bỏ ghim\", \"Unpin\")}" } else { "{t(lang, \"Ghim\", \"Pin\")}" } }
                    }
                    button {
                        class: if thread.muted { "q active" } else { "q" },
                        onclick: move |_| crate::conv_now(ui, "mute", !thread.muted),
                        span { class: "q-ic", Icon { name: "mute".to_string(), size: 15 } }
                        span { if thread.muted { "{t(lang, \"Bật thông báo\", \"Unmute\")}" } else { "{t(lang, \"Tắt thông báo\", \"Mute\")}" } }
                    }
                }
            }

            div { class: "info-body",
                // --- thành viên nhóm + đổi tên ---
                if thread.group {
                    section { id: "info-sec-members", class: "block",
                        button {
                            class: "info-members-entry",
                            r#type: "button",
                            onclick: move |_| {
                                let mut ui = ui;
                                ui.group_popup_settings.set(false);
                                ui.group_popup_members.set(true);
                                ui.group_popup_open.set(true);
                            },
                            span { class: "info-members-entry-ic", Icon { name: "users".to_string(), size: 15 } }
                            span { class: "info-members-entry-lbl",
                                "{t(lang, \"Thành viên nhóm\", \"Group members\")}"
                            }
                            span { class: "info-members-entry-cnt",
                                "{group.total.max(group.members.len() as i64)}"
                            }
                            span { class: "chev", Icon { name: "chevron-right".to_string(), size: 12 } }
                        }
                        GroupLinkBlock { ui, gid: thread.id.clone() }
                    }
                }

                // --- lịch sử bình chọn ---
                if is_group {
                    section { id: "info-sec-polls", class: "block",
                        button {
                            class: if is_closed("polls") { "block-head closed" } else { "block-head" },
                            r#type: "button",
                            onclick: move |_| toggle_sec("polls"),
                            h4 { "{t(lang, \"Ghim, bình chọn\", \"Pins & polls\")}" }
                            span { class: "chev", Icon { name: "chevron-down".to_string(), size: 12 } }
                        }
                        div { class: if is_closed("polls") { "acc-wrap" } else { "acc-wrap open" },
                            div { class: "acc-inner",
                            div { class: "polls-list",
                                {
                                    let raw_polls = api::polls_for_thread(&thread.id);
                                    let cache_snap = ui.poll_cache.read().clone();
                                    let mut need_hydrate: Vec<i64> = Vec::new();
                                    let polls: Vec<(api::PollInfo, i64)> = raw_polls
                                        .into_iter()
                                        .map(|e| {
                                            let p = if let Some(cached) = cache_snap.get(&e.poll.poll_id) {
                                                let mut merged = cached.clone();
                                                if merged.question.trim().is_empty() {
                                                    merged.question = e.poll.question.clone();
                                                }
                                                let opt_sum: i64 = merged.options.iter().map(|o| o.votes).sum();
                                                merged.total_votes = merged.total_votes.max(opt_sum);
                                                merged
                                            } else {
                                                if e.poll.poll_id > 0
                                                    && (e.poll.question.trim().is_empty()
                                                        || e.poll.options.is_empty()
                                                        || e.poll.total_votes == 0)
                                                {
                                                    need_hydrate.push(e.poll.poll_id);
                                                }
                                                e.poll
                                            };
                                            (p, e.ts)
                                        })
                                        .collect();

                                    // Tự nạp ngầm chi tiết (`poll_detail`) cho các bình chọn chưa đủ
                                    // tiêu đề / số phiếu (mỗi hội thoại 1 đợt, lưu vào `ui.poll_cache`).
                                    if !need_hydrate.is_empty() {
                                        let hkey = format!("{}:{}", thread.id, need_hydrate.len());
                                        if *poll_hyd_tid.peek() != hkey {
                                            poll_hyd_tid.set(hkey);
                                            let mut ui_h = ui;
                                            spawn(async move {
                                                for pid in need_hydrate.into_iter().take(15) {
                                                    if let Ok(fresh) = api::poll_detail(pid).await {
                                                        if ui_h.poll_cache.peek().get(&pid) != Some(&fresh) {
                                                            ui_h.poll_cache.write().insert(pid, fresh);
                                                        }
                                                    }
                                                }
                                            });
                                        }
                                    }

                                    if polls.is_empty() {
                                        rsx! {
                                            div { class: "muted tiny pad-x", "{t(lang, \"Chưa có bình chọn nào trong nhóm.\", \"No polls in this group yet.\")}" }
                                        }
                                    } else {
                                        rsx! {
                                            for (i, (p, p_ts)) in polls.iter().enumerate() {
                                                {
                                                    let p_click = p.clone();
                                                    let p_ctx = p.clone();
                                                    let ts_val = *p_ts;
                                                    let votes = p.total_votes.max(p.options.iter().map(|o| o.votes).sum());
                                                    let q_disp = if p.question.trim().is_empty() {
                                                        format!("{} #{}", t(lang, "Bình chọn", "Poll"), p.poll_id)
                                                    } else {
                                                        p.question.clone()
                                                    };
                                                    rsx! {
                                                        button {
                                                            key: "poll-hist-{p.poll_id}-{i}",
                                                            class: "poll-hist-row",
                                                            r#type: "button",
                                                            title: "{t(lang, \"Bấm để xem · Chuột phải để tìm vị trí / tạo tương tự\", \"Click to view · Right-click to jump or duplicate\")}",
                                                            onclick: move |_| {
                                                                ui.poll_detail_modal.set(Some(api::PollModalState {
                                                                    poll: p_click.clone(),
                                                                    msg: api::Message::default(),
                                                                    creator: String::new(),
                                                                }));
                                                            },
                                                            oncontextmenu: move |ev| {
                                                                ev.prevent_default();
                                                                ev.stop_propagation();
                                                                let c = ev.client_coordinates();
                                                                let mut ui = ui;
                                                                ui.msg_menu.set(None);
                                                                ui.thread_menu.set(None);
                                                                ui.side_ctx.set(Some(crate::SideCtxMenu {
                                                                    target: crate::SideCtxTarget::Poll {
                                                                        poll: p_ctx.clone(),
                                                                        ts: ts_val,
                                                                    },
                                                                    x: c.x,
                                                                    y: c.y,
                                                                }));
                                                            },
                                                            div { class: "poll-hist-main",
                                                                div { class: "poll-hist-q", "{q_disp}" }
                                                                div { class: "poll-hist-meta",
                                                                    span { "{votes} {t(lang, \"phiếu\", \"votes\")}" }
                                                                    if p.closed {
                                                                        span { class: "poll-hist-closed", "{t(lang, \"Đã khoá\", \"Closed\")}" }
                                                                    }
                                                                    if p.allow_multi {
                                                                        span { "{t(lang, \"Chọn nhiều\", \"Multiple choice\")}" }
                                                                    }
                                                                    if p.is_anonymous {
                                                                        span { "{t(lang, \"Ẩn danh\", \"Anonymous\")}" }
                                                                    }
                                                                }
                                                            }
                                                            span { class: "chev", Icon { name: "chevron-right".to_string(), size: 12 } }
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

                // --- danh sách nhắc hẹn ---
                section { id: "info-sec-2", class: "block",
                    button {
                        class: if is_closed("reminders") { "block-head closed" } else { "block-head" },
                        r#type: "button",
                        onclick: move |_| toggle_sec("reminders"),
                        h4 { "{t(lang, \"Danh sách nhắc hẹn\", \"Reminders\")}" }
                        span { class: "chev", Icon { name: "chevron-down".to_string(), size: 12 } }
                    }
                    div { class: if is_closed("reminders") { "acc-wrap" } else { "acc-wrap open" },
                        div { class: "acc-inner",
                    div { class: "row",
                        input {
                            class: "input",
                            placeholder: "{t(lang, \"Nội dung nhắc hẹn\", \"Reminder content\")}",
                            value: "{ui.reminder_title}",
                            oninput: move |e| {
                                let mut ui = ui;
                                ui.reminder_title.set(e.value());
                            },
                            onkeydown: move |e| {
                                if e.key() == Key::Enter {
                                    crate::reminder_now(ui);
                                }
                            },
                        }
                        button {
                            class: "btn primary small",
                            onclick: move |_| crate::reminder_now(ui),
                            "{t(lang, \"Tạo\", \"Create\")}"
                        }
                    }
                    div { class: "reminder-presets",
                        for (vi_lbl, en_lbl, mins) in [
                            ("+15p", "+15m", 15i64),
                            ("+1 giờ", "+1 hour", 60),
                            ("+3 giờ", "+3 hours", 180),
                            ("Ngày mai", "Tomorrow", 1440),
                        ] {
                            button {
                                key: "rp-{mins}",
                                class: if *ui.reminder_delay_mins.read() == mins { "chip on" } else { "chip" },
                                r#type: "button",
                                onclick: move |_| {
                                    let mut ui = ui;
                                    ui.reminder_delay_mins.set(mins);
                                },
                                "{t(lang, vi_lbl, en_lbl)}"
                            }
                        }
                    }
                    if reminders.is_empty() {
                        div { class: "muted tiny pad-x", "{t(lang, \"Chưa có nhắc hẹn\", \"No reminders yet\")}" }
                    } else {
                        div { class: "pin-list",
                            for (i, r) in reminders.iter().enumerate() {
                                {
                                    let r_open = r.clone();
                                    let r_ctx = r.clone();
                                    let creator_name = thread.name.clone();
                                    let creator_ctx = thread.name.clone();
                                    rsx! {
                                        div {
                                            key: "{i}",
                                            class: "reminder-row clickable",
                                            title: "{t(lang, \"Nhấn để xem chi tiết · Chuột phải để mở tuỳ chọn\", \"Click to view · Right-click for options\")}",
                                            oncontextmenu: move |ev| {
                                                ev.prevent_default();
                                                ev.stop_propagation();
                                                let c = ev.client_coordinates();
                                                let mut ui = ui;
                                                ui.msg_menu.set(None);
                                                ui.thread_menu.set(None);
                                                ui.side_ctx.set(Some(crate::SideCtxMenu {
                                                    target: crate::SideCtxTarget::Reminder {
                                                        id: r_ctx.id.clone(),
                                                        title: r_ctx.title.clone(),
                                                        ts: r_ctx.ts,
                                                        creator: creator_ctx.clone(),
                                                    },
                                                    x: c.x,
                                                    y: c.y,
                                                }));
                                            },
                                            onclick: move |_| {
                                                let mut ui = ui;
                                                ui.reminder_detail.set(Some(crate::ReminderDetailState {
                                                    id: r_open.id.clone(),
                                                    title: r_open.title.clone(),
                                                    creator: creator_name.clone(),
                                                    created_ts: r_open.ts,
                                                    due_text: clock(r_open.ts),
                                                    due_ts: r_open.ts,
                                                    repeat_label: t(ui.lang(), "Không lặp lại", "Does not repeat").to_string(),
                                                }));
                                            },
                                            span { class: "reminder-emoji", EmojiText { text: r.emoji.clone(), size: 20 } }
                                            div { class: "file-meta",
                                                div { class: "file-name", "{r.title}" }
                                                div { class: "muted tiny", "{clock(r.ts)}" }
                                            }
                                            if !r.id.is_empty() {
                                                button {
                                                    class: "icon-btn danger",
                                                    title: "{t(lang, \"Xoá nhắc hẹn\", \"Delete reminder\")}",
                                                    onclick: {
                                                        let rid = r.id.clone();
                                                        move |e| {
                                                            e.stop_propagation();
                                                            crate::reminder_remove_now(ui, rid.clone());
                                                        }
                                                    },
                                                    Icon { name: "trash".to_string(), size: 13 }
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

                // --- ảnh / video (lưới 4×2 + nút Xem tất cả mở rộng ngay trong panel) ---
                section { id: "info-sec-media", class: "block",
                    button {
                        class: if is_closed("media") { "block-head closed" } else { "block-head" },
                        r#type: "button",
                        onclick: move |_| toggle_sec("media"),
                        h4 { "{t(lang, \"Ảnh/Video\", \"Photos/Videos\")}" }
                        span { class: "chev", Icon { name: "chevron-down".to_string(), size: 12 } }
                    }
                    div { class: if is_closed("media") { "acc-wrap" } else { "acc-wrap open" },
                        div { class: "acc-inner",
                    if photo_grid.is_empty() {
                        div { class: "muted tiny pad-x", "{t(lang, \"Chưa có ảnh/video được chia sẻ trong hội thoại này\", \"No photos/videos shared in this conversation\")}" }
                    } else {
                        div { class: "photo-grid photo-grid-4x",
                            for (i, p) in media.photos.iter().take(8).enumerate() {
                                {render_photo_cell(ui, i, p)}
                            }
                        }
                        button {
                            class: "info-see-all",
                            r#type: "button",
                            onclick: move |_| archive_tab.set(Some(0)),
                            if media.photos.len() > 8 {
                                "{t(lang, \"Xem tất cả\", \"View all\")} ({media.photos.len()})"
                            } else {
                                "{t(lang, \"Xem tất cả\", \"View all\")}"
                            }
                        }
                    }
                        }
                    }
                }

                // --- file (hiện định dạng + dung lượng + dấu tick xanh đã tải/đồng bộ + Xem tất cả) ---
                section { id: "info-sec-files", class: "block",
                    button {
                        class: if is_closed("files") { "block-head closed" } else { "block-head" },
                        r#type: "button",
                        onclick: move |_| toggle_sec("files"),
                        h4 { "{t(lang, \"File\", \"Files\")}" }
                        span { class: "chev", Icon { name: "chevron-down".to_string(), size: 12 } }
                    }
                    div { class: if is_closed("files") { "acc-wrap" } else { "acc-wrap open" },
                        div { class: "acc-inner",
                    if media.files.is_empty() {
                        div { class: "muted tiny pad-x", "{t(lang, \"Chưa có file được chia sẻ trong hội thoại này\", \"No files shared in this conversation\")}" }
                    } else {
                        div { class: "file-list",
                            for (i, f) in media.files.iter().take(3).enumerate() {
                                {render_file_row(ui, i, f)}
                            }
                        }
                        button {
                            class: "info-see-all",
                            r#type: "button",
                            onclick: move |_| archive_tab.set(Some(1)),
                            if media.files.len() > 3 {
                                "{t(lang, \"Xem tất cả\", \"View all\")} ({media.files.len()})"
                            } else {
                                "{t(lang, \"Xem tất cả\", \"View all\")}"
                            }
                        }
                    }
                        }
                    }
                }

                // --- link (logo domain + tiêu đề + host xanh + ngày + Xem tất cả) ---
                section { id: "info-sec-links", class: "block",
                    button {
                        class: if is_closed("links") { "block-head closed" } else { "block-head" },
                        r#type: "button",
                        onclick: move |_| toggle_sec("links"),
                        h4 { "{t(lang, \"Link\", \"Links\")}" }
                        span { class: "chev", Icon { name: "chevron-down".to_string(), size: 12 } }
                    }
                    div { class: if is_closed("links") { "acc-wrap" } else { "acc-wrap open" },
                        div { class: "acc-inner",
                    if all_links.is_empty() {
                        div { class: "muted tiny pad-x", "{t(lang, \"Chưa có liên kết được chia sẻ trong hội thoại này\", \"No links shared in this conversation\")}" }
                    } else {
                        div { class: "file-list",
                            for (i, l) in all_links.iter().take(3).enumerate() {
                                {render_link_row(i, l)}
                            }
                        }
                        button {
                            class: "info-see-all",
                            r#type: "button",
                            onclick: move |_| archive_tab.set(Some(2)),
                            if all_links.len() > 3 {
                                "{t(lang, \"Xem tất cả\", \"View all\")} ({all_links.len()})"
                            } else {
                                "{t(lang, \"Xem tất cả\", \"View all\")}"
                            }
                        }
                    }
                        }
                    }
                }

                // --- Thiết lập bảo mật (khớp chuẩn Zalo PC: Tự xóa, Ẩn trò chuyện switch, Báo xấu, Xoá lịch sử, Rời nhóm) ---
                // (Đổi tên gợi nhớ/biệt danh đã chuyển vào popup Trang cá nhân khi bấm vào avatar user.)
                section { id: "info-sec-security", class: "block",
                    button {
                        class: if is_closed("security") { "block-head closed" } else { "block-head" },
                        r#type: "button",
                        onclick: move |_| toggle_sec("security"),
                        h4 { "{t(lang, \"Thiết lập bảo mật\", \"Security settings\")}" }
                        span { class: "chev", Icon { name: "chevron-down".to_string(), size: 12 } }
                    }
                    div { class: if is_closed("security") { "acc-wrap" } else { "acc-wrap open" },
                        div { class: "acc-inner",
                    div { class: "sec-list",
                        if !thread.oa && !thread.cloud {
                            button {
                                class: "sec-row",
                                r#type: "button",
                                onclick: move |_| {
                                    let cur = *auto_del_open.read();
                                    auto_del_open.set(!cur);
                                },
                                span { class: "set-ico", Icon { name: "clock".to_string(), size: 15 } }
                                div { class: "sec-meta",
                                    div { class: "sec-title", "{t(lang, \"Tin nhắn tự xóa\", \"Disappearing messages\")}" }
                                    div { class: "sec-sub", "{ttl_label(cur_ttl, lang)}" }
                                }
                            }
                            if *auto_del_open.read() {
                                div { class: "sec-ttl-opts",
                                    for (vi_lbl, en_lbl, ttl_val) in [
                                        ("Không bao giờ", "Never", 0i64),
                                        ("1 ngày", "1 day", 86_400_000i64),
                                        ("7 ngày", "7 days", 604_800_000i64),
                                        ("30 ngày", "30 days", 2_592_000_000i64),
                                    ] {
                                        {
                                            let lbl = t(lang, vi_lbl, en_lbl);
                                            let t_upd = tid.clone();
                                            let active_ttl = cur_ttl == ttl_val;
                                            rsx! {
                                                button {
                                                    key: "ttl-{ttl_val}",
                                                    class: if active_ttl { "chip on" } else { "chip" },
                                                    r#type: "button",
                                                    onclick: move |_| {
                                                        auto_del_ttl.set(ttl_val);
                                                        auto_del_open.set(false);
                                                        let t2 = t_upd.clone();
                                                        spawn_forever(async move {
                                                            match api::set_auto_delete_ttl(&t2, ttl_val).await {
                                                                Ok(()) => crate::toast(
                                                                    ui,
                                                                    format!(
                                                                        "{}: {}",
                                                                        t(ui.lang(), "Đã đặt tin nhắn tự xóa", "Disappearing messages set to"),
                                                                        t(ui.lang(), vi_lbl, en_lbl)
                                                                    ),
                                                                    false,
                                                                ),
                                                                Err(e) => crate::toast(
                                                                    ui,
                                                                    format!(
                                                                        "{}: {e}",
                                                                        t(ui.lang(), "Không đổi được tự xóa", "Failed to update disappearing messages")
                                                                    ),
                                                                    true,
                                                                ),
                                                            }
                                                        });
                                                    },
                                                    "{lbl}"
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        div { class: "sec-row sec-toggle-row",
                            span { class: "set-ico", Icon { name: "eye-off".to_string(), size: 15 } }
                            div { class: "sec-meta",
                                div { class: "sec-title", "{t(lang, \"Ẩn trò chuyện\", \"Hide conversation\")}" }
                            }
                            button {
                                class: if thread.hidden { "za-switch on" } else { "za-switch" },
                                r#type: "button",
                                role: "switch",
                                aria_checked: "{thread.hidden}",
                                onclick: {
                                    let tid_hide = tid_sec_hide.clone();
                                    let tname_hide = tname_sec_hide.clone();
                                    move |_| {
                                        let mut ui = ui;
                                        if thread.hidden {
                                            crate::unhide_conv_now(ui, tid_hide.clone());
                                        } else {
                                            // Ẩn kèm tuỳ chọn mật mã 4 chữ số (modal).
                                            ui.hide_conv_for.set(Some((tid_hide.clone(), tname_hide.clone())));
                                        }
                                    }
                                },
                                span { class: "za-knob" }
                            }
                        }
                    }
                        }
                    }
                }

                // --- danger zone ---
                section { class: "block danger-zone",
                    if !thread.cloud {
                        button {
                            class: "set-row danger",
                            r#type: "button",
                            onclick: move |_| {
                                let mut ui = ui;
                                ui.confirm_thread_act.set(Some((
                                    tid_sec_del.clone(),
                                    "delete".to_string(),
                                    tname_sec_del.clone(),
                                )));
                            },
                            span { class: "set-ico", Icon { name: "trash".to_string(), size: 14 } }
                            span { class: "set-label", "{t(lang, \"Xoá lịch sử trò chuyện\", \"Delete chat history\")}" }
                        }
                    }
                    if thread.group {
                        button {
                            class: "set-row danger",
                            r#type: "button",
                            onclick: move |_| {
                                let mut ui = ui;
                                ui.confirm_thread_act.set(Some((
                                    tid_sec_leave.clone(),
                                    "leave".to_string(),
                                    tname_sec_leave.clone(),
                                )));
                            },
                            span { class: "set-ico", Icon { name: "logout".to_string(), size: 14 } }
                            span { class: "set-label", "{t(lang, \"Rời nhóm\", \"Leave group\")}" }
                        }
                        if info_is_leader {
                            if *confirm_info_disperse.read() {
                                div { class: "gset-confirm",
                                    div { class: "gset-confirm-txt",
                                        "{t(lang, \"Bạn có chắc chắn muốn giải tán nhóm này?\", \"Are you sure you want to disband this group?\")}"
                                    }
                                    div { class: "gset-confirm-btns",
                                        button {
                                            class: "btn ghost small",
                                            r#type: "button",
                                            onclick: move |_| confirm_info_disperse.set(false),
                                            "{t(lang, \"Huỷ\", \"Cancel\")}"
                                        }
                                        button {
                                            class: "btn danger small",
                                            r#type: "button",
                                            onclick: {
                                                let gid = thread.id.clone();
                                                let gname = thread.name.clone();
                                                move |_| {
                                                    confirm_info_disperse.set(false);
                                                    crate::group_disperse_now(ui, gid.clone(), gname.clone());
                                                }
                                            },
                                            "{t(lang, \"Xác nhận giải tán\", \"Confirm disband\")}"
                                        }
                                    }
                                }
                            } else {
                                button {
                                    class: "set-row danger",
                                    r#type: "button",
                                    onclick: move |_| confirm_info_disperse.set(true),
                                    span { class: "set-ico", Icon { name: "trash".to_string(), size: 14 } }
                                    span { class: "set-label", "{t(lang, \"Giải tán nhóm\", \"Disband group\")}" }
                                }
                            }
                        }
                    } else if !thread.oa && !thread.cloud {
                        button {
                            class: "set-row danger",
                            r#type: "button",
                            onclick: {
                                let fid = thread.id.clone();
                                let fname = thread.name.clone();
                                move |_| crate::remove_friend_now(ui, fid.clone(), fname.clone())
                            },
                            span { class: "set-ico", Icon { name: "trash".to_string(), size: 14 } }
                            span { class: "set-label", "{t(lang, \"Huỷ kết bạn\", \"Unfriend\")}" }
                        }
                        button {
                            class: "set-row danger",
                            r#type: "button",
                            onclick: {
                                let fid = thread.id.clone();
                                move |_| crate::block_friend_now(ui, fid.clone(), true)
                            },
                            span { class: "set-ico", Icon { name: "shield".to_string(), size: 14 } }
                            span { class: "set-label", "{t(lang, \"Chặn người dùng\", \"Block user\")}" }
                        }
                    }
                }
            }
        }
    }
}

/// Ô ảnh/video 4x đồng nhất mở Lightbox theo đúng chỉ số trong kho media.
fn render_photo_cell(ui: Ui, i: usize, p: &api::MediaPhoto) -> Element {
    let lang = ui.lang();
    let hint = if p.kind == "chat.video.msg" {
        "video"
    } else if p.kind == "chat.gif" {
        "gif"
    } else {
        "image"
    };
    let s = crate::ui::media::media_src(hint, &p.thumb, &p.url, &p.href);
    let is_video_item = s.video;
    let preview = if s.preview.is_empty() { s.full.clone() } else { s.preview.clone() };
    rsx! {
        button {
            key: "ph-{i}-{s.full}",
            class: "photo-cell",
            title: if is_video_item { t(lang, "Mở video", "Open video") } else { t(lang, "Mở ảnh", "Open photo") },
            aria_label: if is_video_item { t(lang, "Mở video", "Open video") } else { t(lang, "Mở ảnh", "Open photo") },
            r#type: "button",
            onclick: move |_| {
                let photos = ui.media.read().photos.clone();
                let items: Vec<crate::LightboxItem> = photos
                    .iter()
                    .map(|pp| {
                        let h = if pp.kind == "chat.video.msg" {
                            "video"
                        } else if pp.kind == "chat.gif" {
                            "gif"
                        } else {
                            "image"
                        };
                        let ss = crate::ui::media::media_src(h, &pp.thumb, &pp.url, &pp.href);
                        crate::LightboxItem::media(ss.full, ss.preview, ss.video)
                    })
                    .collect();
                let mut st = crate::LightboxState { items, index: 0 };
                st.index = st.clamp_index(i);
                let mut ui = ui;
                ui.lightbox.set(Some(st));
            },
            if is_video_item {
                span { class: "play-badge small",
                    Icon { name: "play".to_string(), size: 13 }
                }
            } else if hint == "gif" {
                span { class: "gif-badge", "GIF" }
            }
            Img {
                src: preview,
                class: "photo-thumb".to_string(),
                width: 240,
                fallback: String::new(),
            }
        }
    }
}

/// Hàng tệp chuẩn Zalo PC: badge đuôi file màu, tên, dung lượng + tick xanh đã đồng bộ/tải về máy, ngày & hành động hover.
fn render_file_row(ui: Ui, i: usize, f: &api::MediaFile) -> Element {
    let lang = ui.lang();
    let ext = if f.ext.is_empty() { "FILE" } else { f.ext.as_str() };
    let ext_cls = format!("info-fext {}", ext_color_class(ext));
    let date_lbl = thread_time(f.ts);
    let url_open = f.href.clone();
    let name_open = crate::ui::media::file_name_hint("file", &f.title, &f.href);
    let url_dl = f.href.clone();
    let name_dl = name_open.clone();
    let cached_local = ui.saved_files.read().get(&f.href).cloned().unwrap_or_default();
    let local_p = if !cached_local.is_empty() {
        cached_local
    } else {
        f.local_path.clone()
    };
    let synced = f.synced || !local_p.is_empty();
    let is_downloading = ui.downloading_files.read().contains(&f.href);
    let row_url = url_open.clone();
    let row_name = name_open.clone();
    let row_local = local_p.clone();
    rsx! {
        div {
            key: "fi-{i}-{f.title}",
            class: "file-row info-file-row clickable",
            onclick: move |_| {
                if synced || !row_url.is_empty() {
                    crate::open_or_download_file(ui, row_url.clone(), row_name.clone(), row_local.clone(), true);
                }
            },
            span { class: "{ext_cls}", "{ext}" }
            div { class: "file-meta",
                div { class: "file-name", "{f.title}" }
                div { class: "info-file-sub",
                    span { class: "muted tiny", "{fmt_size(f.size)}" }
                    if is_downloading {
                        span { class: "muted tiny", "{t(lang, \"Đang tải…\", \"Downloading…\")}" }
                    } else if synced {
                        span { class: "file-sync-ok", title: "{t(lang, \"Đã tải sẵn trên máy — bấm để mở\", \"Downloaded locally — click to open\")}",
                            Icon { name: "check".to_string(), size: 10 }
                        }
                    } else if url_dl.is_empty() {
                        span { class: "file-sync-cloud", title: "{t(lang, \"Không còn link tải từ máy chủ — chỉ còn trên thiết bị đã gửi\", \"Download link expired on server — only available on sender's device\")}",
                            Icon { name: "close".to_string(), size: 10 }
                        }
                    } else {
                        span { class: "file-sync-cloud", title: "{t(lang, \"Bấm để tải về máy và mở\", \"Click to download and open\")}",
                            Icon { name: "download".to_string(), size: 10 }
                        }
                    }
                    if !date_lbl.is_empty() {
                        span { class: "info-file-date", "{date_lbl}" }
                    }
                }
            }
            div { class: "info-file-acts",
                if synced && !local_p.is_empty() {
                    button {
                        class: "icon-btn tiny-btn",
                        title: "{t(lang, \"Mở file đã lưu\", \"Open saved file\")}",
                        r#type: "button",
                        onclick: move |e| {
                            e.stop_propagation();
                            crate::open_local(&local_p);
                        },
                        Icon { name: "folder".to_string(), size: 12 }
                    }
                } else if !url_dl.is_empty() {
                    button {
                        class: "icon-btn tiny-btn",
                        disabled: is_downloading,
                        title: "{t(lang, \"Tải về máy\", \"Download\")}",
                        r#type: "button",
                        onclick: move |e| {
                            e.stop_propagation();
                            crate::open_or_download_file(ui, url_dl.clone(), name_dl.clone(), String::new(), false);
                        },
                        Icon { name: "download".to_string(), size: 12 }
                    }
                }
            }
        }
    }
}

/// Hàng liên kết chuẩn Zalo PC: icon domain, tiêu đề, host màu xanh và ngày chia sẻ.
fn render_link_row(i: usize, l: &api::MediaLink) -> Element {
    let url = l.url.clone();
    let date_lbl = thread_time(l.ts);
    let host = if l.host.is_empty() { l.url.as_str() } else { l.host.as_str() };
    rsx! {
        button {
            key: "lk-{i}-{l.url}",
            class: "file-row info-link-row",
            r#type: "button",
            title: "{l.url}",
            onclick: move |_| crate::open_external(&url),
            if !l.thumb.is_empty() {
                Img {
                    src: l.thumb.clone(),
                    class: "info-link-thumb".to_string(),
                    width: 64,
                    fallback: String::new(),
                }
            } else {
                span { class: "info-link-ico", Icon { name: "link".to_string(), size: 14 } }
            }
            div { class: "file-meta",
                div { class: "file-name", "{l.title}" }
                div { class: "info-file-sub",
                    span { class: "info-link-host", "{host}" }
                    if !date_lbl.is_empty() {
                        span { class: "info-file-date", "{date_lbl}" }
                    }
                }
            }
        }
    }
}

/// Khối quản lý Link tham gia nhóm (`/api/group/link/{detail|new|disable}`).
#[component]
fn GroupLinkBlock(ui: Ui, gid: String) -> Element {
    let lang = ui.lang();
    let mut link = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let gid_load = gid.clone();
    let gid_new = gid.clone();
    let gid_off = gid.clone();

    rsx! {
        div { class: "group-link-box",
            div { class: "group-link-top",
                span { class: "muted tiny", "{t(lang, \"Link tham gia nhóm\", \"Group invite link\")}" }
                div { class: "group-link-btns",
                    button {
                        class: "btn ghost small",
                        disabled: *busy.read(),
                        onclick: move |_| {
                            busy.set(true);
                            let g = gid_load.clone();
                            spawn(async move {
                                match api::group_link(&g, "detail").await {
                                    Ok(l) if !l.is_empty() => link.set(l),
                                    Ok(_) => crate::toast(
                                        ui,
                                        t(ui.lang(), "Nhóm chưa bật link tham gia", "Group invite link is not enabled"),
                                        false,
                                    ),
                                    Err(e) => crate::toast(ui, e, true),
                                }
                                busy.set(false);
                            });
                        },
                        "{t(lang, \"Xem link\", \"View link\")}"
                    }
                    button {
                        class: "btn ghost small",
                        disabled: *busy.read(),
                        onclick: move |_| {
                            busy.set(true);
                            let g = gid_new.clone();
                            spawn(async move {
                                match api::group_link(&g, "new").await {
                                    Ok(l) => {
                                        link.set(l);
                                        crate::toast(
                                            ui,
                                            t(ui.lang(), "Đã tạo link tham gia mới", "Created new group invite link"),
                                            false,
                                        );
                                    }
                                    Err(e) => crate::toast(ui, e, true),
                                }
                                busy.set(false);
                            });
                        },
                        "{t(lang, \"Tạo mới\", \"Reset link\")}"
                    }
                    if !link.read().is_empty() {
                        button {
                            class: "btn ghost small danger-text",
                            disabled: *busy.read(),
                            onclick: move |_| {
                                busy.set(true);
                                let g = gid_off.clone();
                                spawn(async move {
                                    match api::group_link(&g, "disable").await {
                                        Ok(_) => {
                                            link.set(String::new());
                                            crate::toast(
                                                ui,
                                                t(ui.lang(), "Đã tắt link tham gia nhóm", "Disabled group invite link"),
                                                false,
                                            );
                                        }
                                        Err(e) => crate::toast(ui, e, true),
                                    }
                                    busy.set(false);
                                });
                            },
                            "{t(lang, \"Tắt\", \"Disable\")}"
                        }
                    }
                }
            }
            if !link.read().is_empty() {
                div { class: "group-link-row",
                    span { class: "group-link-url", "{link}" }
                    button {
                        class: "btn primary small",
                        onclick: move |_| crate::copy_text(ui, link.read().clone()),
                        "{t(lang, \"Sao chép\", \"Copy\")}"
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Card popup thông tin NHÓM (2 màn hình chuẩn Zalo Web):
// - View 1 (!in_settings): Thông tin nhóm (avatar + camera đổi ảnh, đổi tên
//   inline, nút Nhắn tin, dải thành viên, ảnh/video, Quản lý nhóm, Rời nhóm,
//   Giải tán nhóm cho Trưởng nhóm).
// - View 2 (in_settings): Quản lý nhóm (5 quyền checkbox cho thành viên,
//   4 công tắc switch cài đặt nhóm + tooltip, Giải tán nhóm).
// ---------------------------------------------------------------------------
#[component]
pub fn GroupCard(ui: Ui) -> Element {
    let lang = ui.lang();
    let thread = ui
        .active
        .read()
        .clone()
        .and_then(|tid| ui.threads.read().iter().find(|t| t.id == tid).cloned())
        .unwrap_or_default();
    let group = ui.group_info.read().clone();
    let media = ui.media.read().clone();

    let in_settings = *ui.group_popup_settings.read();
    let in_members = *ui.group_popup_members.read();
    let mut member_query = use_signal(String::new);
    let mut confirm_disperse = use_signal(|| false);
    let mut confirm_leave = use_signal(|| false);
    let mut editing_name = use_signal(|| false);

    let gid = if !thread.id.is_empty() {
        thread.id.clone()
    } else {
        group.id.clone()
    };
    let group_matched = same_group_id(&group.id, &gid);
    let gname = if !thread.name.is_empty() {
        thread.name.clone()
    } else {
        group.name.clone()
    };
    let av_src = if group_matched && !group.avatar.is_empty() {
        group.avatar.clone()
    } else {
        thread.avatar.clone()
    };
    let mem_avs = group_member_avatars(&group, &thread, group_matched);
    let mem_avs_fallback: Vec<String> = mem_avs.iter().take(4).cloned().collect();
    let total = if group_matched {
        group.total.max(thread.member).max(group.members.len() as i64)
    } else {
        thread.member
    };

    let (is_leader, is_admin) = if group_matched {
        group_roles(&ui, &group)
    } else {
        (false, false)
    };
    let s = if group_matched {
        group.settings.clone()
    } else {
        api::GroupSettings::default()
    };
    let can_edit_meta = is_admin || !s.block_name;

    let close = move |mut ui: Ui| {
        ui.group_popup_open.set(false);
        ui.group_popup_settings.set(false);
        ui.group_popup_members.set(false);
    };

    let members_strip: Vec<api::GroupMember> = if group_matched {
        group.members.iter().take(4).cloned().collect()
    } else {
        Vec::new()
    };

    let gid_av = gid.clone();
    let gname_edit = gname.clone();
    let gid_leave = gid.clone();
    let gname_leave = gname.clone();
    let gid_disperse_v1 = gid.clone();
    let gname_disperse_v1 = gname.clone();
    let gid_disperse_v2 = gid.clone();
    let gname_disperse_v2 = gname.clone();

    // Checkbox permission rows (Zalo stores inverted block/lock/only flags).
    let check_items: [(&'static str, &'static str, bool, usize); 5] = [
        (
            "Thay đổi tên & ảnh đại diện của nhóm",
            "Change group name & avatar",
            !s.block_name,
            0,
        ),
        (
            "Ghim tin nhắn, ghi chú, bình chọn lên đầu hội thoại",
            "Pin messages, notes & polls",
            !s.set_topic_only,
            1,
        ),
        (
            "Tạo mới ghi chú, nhắc hẹn",
            "Create notes & reminders",
            !s.lock_create_post,
            2,
        ),
        (
            "Tạo mới bình chọn",
            "Create polls",
            !s.lock_create_poll,
            3,
        ),
        (
            "Gửi tin nhắn",
            "Send messages",
            !s.lock_send_msg,
            4,
        ),
    ];

    // Toggle switch rows with tooltips.
    let switch_items: [(&'static str, &'static str, &'static str, &'static str, bool, usize); 4] = [
        (
            "Chế độ phê duyệt thành viên mới",
            "Membership approval",
            "Khi bật, thành viên mới phải được Trưởng/phó nhóm duyệt mới có thể tham gia nhóm.",
            "When enabled, new members must be approved by owner/admins to join.",
            s.join_appr,
            0,
        ),
        (
            "Đánh dấu tin nhắn từ trưởng/phó nhóm",
            "Highlight messages from owner/admins",
            "Hiển thị nhãn đánh dấu trên tin nhắn được gửi bởi Trưởng/phó nhóm.",
            "Show a badge on messages sent by group owner/admins.",
            s.sign_admin_msg,
            1,
        ),
        (
            "Cho phép thành viên mới đọc tin nhắn gần nhất",
            "Allow new members to read recent messages",
            "Thành viên mới tham gia có thể xem lại các tin nhắn gần đây trước khi vào nhóm.",
            "Newly joined members can read recent messages sent before joining.",
            s.enable_msg_history,
            2,
        ),
        (
            "Cho phép dùng link tham gia nhóm",
            "Allow joining via invite link",
            "Cho phép mọi người tham gia nhóm bằng đường dẫn liên kết mời.",
            "Allow people to join this group via an invite link.",
            s.enable_link,
            3,
        ),
    ];

    rsx! {
        div {
            class: "modal-backdrop",
            onclick: move |_| close(ui),
            oncontextmenu: move |e| { e.prevent_default(); close(ui); },
            div {
                class: "group-card",
                onclick: move |e| e.stop_propagation(),
                if !in_settings && !in_members {
                    // ---- View 1: Thông tin nhóm ----
                    header { class: "gcard-head",
                        span { class: "gcard-head-title", "{t(lang, \"Thông tin nhóm\", \"Group info\")}" }
                        button {
                            class: "icon-btn",
                            r#type: "button",
                            title: "{t(lang, \"Đóng\", \"Close\")}",
                            onclick: move |_| close(ui),
                            Icon { name: "close".to_string(), size: 15 }
                        }
                    }
                    div { class: "gcard-body",
                        // Hero: avatar + camera + group name + inline rename
                        div { class: "gcard-hero",
                            div { class: "gcard-av-wrap",
                                GroupAvatar {
                                    src: av_src,
                                    name: gname.clone(),
                                    member_avatars: mem_avs,
                                    member_count: total,
                                    size: 64,
                                }
                                button {
                                    class: "gcard-av-cam",
                                    r#type: "button",
                                    disabled: !can_edit_meta || gid_av.is_empty(),
                                    title: if can_edit_meta {
                                        t(lang, "Đổi ảnh đại diện nhóm", "Change group avatar")
                                    } else {
                                        t(lang, "Chỉ trưởng/phó nhóm mới có thể đổi ảnh nhóm", "Only owner/admins can change group avatar")
                                    },
                                    onclick: move |_| crate::pick_and_upload_group_avatar(ui, gid_av.clone()),
                                    Icon { name: "camera".to_string(), size: 13 }
                                }
                            }
                            div { class: "gcard-name-col",
                                if *editing_name.read() {
                                    div { class: "gcard-rename-row",
                                        input {
                                            class: "input gcard-rename-input",
                                            autofocus: true,
                                            value: "{ui.group_name_draft}",
                                            placeholder: "{t(lang, \"Tên nhóm\", \"Group name\")}",
                                            oninput: move |e| {
                                                let mut ui = ui;
                                                ui.group_name_draft.set(e.value());
                                            },
                                            onkeydown: move |e| {
                                                if e.key() == Key::Enter {
                                                    crate::rename_group_now(ui);
                                                    editing_name.set(false);
                                                } else if e.key() == Key::Escape {
                                                    editing_name.set(false);
                                                }
                                            },
                                        }
                                        button {
                                            class: "btn primary small",
                                            r#type: "button",
                                            onclick: move |_| {
                                                crate::rename_group_now(ui);
                                                editing_name.set(false);
                                            },
                                            "{t(lang, \"Lưu\", \"Save\")}"
                                        }
                                        button {
                                            class: "icon-btn",
                                            r#type: "button",
                                            title: "{t(lang, \"Huỷ\", \"Cancel\")}",
                                            onclick: move |_| editing_name.set(false),
                                            Icon { name: "close".to_string(), size: 13 }
                                        }
                                    }
                                } else {
                                    div { class: "gcard-title-row",
                                        span { class: "gc-title", "{gname}" }
                                        if can_edit_meta {
                                            button {
                                                class: "gcard-edit-btn",
                                                r#type: "button",
                                                title: "{t(lang, \"Đổi tên nhóm\", \"Rename group\")}",
                                                onclick: move |_| {
                                                    let mut ui = ui;
                                                    ui.group_name_draft.set(gname_edit.clone());
                                                    editing_name.set(true);
                                                },
                                                Icon { name: "edit".to_string(), size: 13 }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        // Full-width "Nhắn tin" button
                        button {
                            class: "gcard-primary-btn",
                            r#type: "button",
                            onclick: move |_| {
                                close(ui);
                                let _ = dioxus::document::eval(
                                    "document.getElementById('draft')?.focus()",
                                );
                            },
                            "{t(lang, \"Nhắn tin\", \"Message\")}"
                        }

                        // Thành viên ({total}) — liệt kê gọn ngay trong popup + mở rộng sang màn danh sách
                        div { class: "gcard-sec",
                            div { class: "gcard-sec-head",
                                div { class: "gcard-sec-title",
                                    "{t(lang, \"Thành viên\", \"Members\")} ({total})"
                                }
                                button {
                                    class: "gcard-sec-more",
                                    r#type: "button",
                                    onclick: move |_| {
                                        let mut ui = ui;
                                        ui.group_popup_settings.set(false);
                                        ui.group_popup_members.set(true);
                                    },
                                    span { "{t(lang, \"Mở rộng\", \"View all\")}" }
                                    Icon { name: "chevron-right".to_string(), size: 12 }
                                }
                            }
                            if !members_strip.is_empty() {
                                div { class: "gcard-mem-preview-list",
                                    for m in members_strip.iter().cloned() {
                                        {
                                            let p = m.clone();
                                            let is_owner_m = !group.creator_id.is_empty() && m.uid == group.creator_id;
                                            rsx! {
                                                button {
                                                    key: "gcm-{m.uid}",
                                                    class: "gcard-mem-preview-row",
                                                    r#type: "button",
                                                    onclick: move |_| {
                                                        close(ui);
                                                        crate::open_person_card(ui, p.clone());
                                                    },
                                                    Avatar {
                                                        src: m.avatar.clone(),
                                                        name: m.name.clone(),
                                                        size: 30,
                                                        group: false,
                                                        oa: false,
                                                    }
                                                    span { class: "gcard-mem-preview-name", "{m.name}" }
                                                    if is_owner_m {
                                                        span { class: "badge-admin", "{t(lang, \"Trưởng nhóm\", \"Owner\")}" }
                                                    } else if m.admin {
                                                        span { class: "badge-admin", "{t(lang, \"Phó nhóm\", \"Admin\")}" }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            } else {
                                div { class: "gcard-mem-strip",
                                    for (idx, av) in mem_avs_fallback.iter().enumerate() {
                                        span {
                                            key: "gcmfb-{idx}",
                                            class: "gcard-mem-av",
                                            Avatar {
                                                src: av.clone(),
                                                name: String::new(),
                                                size: 36,
                                                group: false,
                                                oa: false,
                                            }
                                        }
                                    }
                                    button {
                                        class: "gcard-mem-more",
                                        r#type: "button",
                                        title: "{t(lang, \"Xem tất cả thành viên\", \"View all members\")}",
                                        onclick: move |_| {
                                            let mut ui = ui;
                                            ui.group_popup_settings.set(false);
                                            ui.group_popup_members.set(true);
                                        },
                                        Icon { name: "more".to_string(), size: 16 }
                                    }
                                }
                            }
                        }

                        // Ảnh/Video
                        div { class: "gcard-sec",
                            div { class: "gcard-sec-title", "{t(lang, \"Ảnh/Video\", \"Photos/Videos\")}" }
                            if media.photos.is_empty() {
                                div { class: "gcard-empty-media",
                                    "{t(lang, \"Chưa có ảnh nào được chia sẻ trong nhóm này\", \"No photos shared in this group yet\")}"
                                }
                            } else {
                                div { class: "gcard-media-grid",
                                    for (i, p) in media.photos.iter().take(4).enumerate() {
                                        {
                                            let hint = if p.kind == "chat.video.msg" {
                                                "video"
                                            } else if p.kind == "chat.gif" {
                                                "gif"
                                            } else {
                                                "image"
                                            };
                                            let ms = crate::ui::media::media_src(hint, &p.thumb, &p.url, &p.href);
                                            let preview = if ms.preview.is_empty() {
                                                ms.full.clone()
                                            } else {
                                                ms.preview.clone()
                                            };
                                            let is_vid = ms.video;
                                            rsx! {
                                                button {
                                                    key: "gcph-{i}-{ms.full}",
                                                    class: "gcard-media-thumb",
                                                    r#type: "button",
                                                    title: if is_vid {
                                                        t(lang, "Mở video", "Open video")
                                                    } else {
                                                        t(lang, "Mở ảnh", "Open photo")
                                                    },
                                                    onclick: move |_| {
                                                        let photos = ui.media.read().photos.clone();
                                                        let items: Vec<crate::LightboxItem> = photos
                                                            .iter()
                                                            .map(|pp| {
                                                                let h = if pp.kind == "chat.video.msg" {
                                                                    "video"
                                                                } else if pp.kind == "chat.gif" {
                                                                    "gif"
                                                                } else {
                                                                    "image"
                                                                };
                                                                let ss = crate::ui::media::media_src(h, &pp.thumb, &pp.url, &pp.href);
                                                                crate::LightboxItem::media(ss.full, ss.preview, ss.video)
                                                            })
                                                            .collect();
                                                        let mut st = crate::LightboxState { items, index: 0 };
                                                        st.index = st.clamp_index(i);
                                                        let mut ui = ui;
                                                        ui.group_popup_open.set(false);
                                                        ui.group_popup_settings.set(false);
                                                        ui.lightbox.set(Some(st));
                                                    },
                                                    Img {
                                                        src: preview,
                                                        class: "gcard-media-img".to_string(),
                                                        width: 140,
                                                        fallback: String::new(),
                                                    }
                                                    if is_vid {
                                                        span { class: "gcard-media-play",
                                                            Icon { name: "play".to_string(), size: 11 }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        // Footer menu
                        div { class: "gcard-menu",
                            button {
                                class: "gcard-menu-row",
                                r#type: "button",
                                onclick: move |_| {
                                    let mut ui = ui;
                                    confirm_disperse.set(false);
                                    confirm_leave.set(false);
                                    ui.group_popup_settings.set(true);
                                },
                                span { class: "gcard-menu-ic", Icon { name: "settings".to_string(), size: 16 } }
                                span { class: "gcard-menu-lbl", "{t(lang, \"Quản lý nhóm\", \"Group management\")}" }
                                span { class: "gcard-menu-chev", Icon { name: "chevron-right".to_string(), size: 14 } }
                            }

                            if *confirm_leave.read() {
                                div { class: "gcard-confirm-box",
                                    div { class: "gcard-confirm-txt",
                                        "{t(lang, \"Bạn có chắc chắn muốn rời khỏi nhóm này?\", \"Are you sure you want to leave this group?\")}"
                                    }
                                    div { class: "gcard-confirm-btns",
                                        button {
                                            class: "btn ghost small",
                                            r#type: "button",
                                            onclick: move |_| confirm_leave.set(false),
                                            "{t(lang, \"Huỷ\", \"Cancel\")}"
                                        }
                                        button {
                                            class: "btn danger small",
                                            r#type: "button",
                                            onclick: move |_| {
                                                confirm_leave.set(false);
                                                close(ui);
                                                crate::group_leave_now(ui, gid_leave.clone(), gname_leave.clone());
                                            },
                                            "{t(lang, \"Rời nhóm\", \"Leave group\")}"
                                        }
                                    }
                                }
                            } else {
                                button {
                                    class: "gcard-menu-row danger",
                                    r#type: "button",
                                    onclick: move |_| {
                                        confirm_disperse.set(false);
                                        confirm_leave.set(true);
                                    },
                                    span { class: "gcard-menu-ic", Icon { name: "logout".to_string(), size: 16 } }
                                    span { class: "gcard-menu-lbl", "{t(lang, \"Rời nhóm\", \"Leave group\")}" }
                                }
                            }

                            if is_leader {
                                if *confirm_disperse.read() {
                                    div { class: "gcard-confirm-box",
                                        div { class: "gcard-confirm-txt",
                                            "{t(lang, \"Bạn có chắc chắn muốn giải tán nhóm này? Toàn bộ thành viên sẽ bị mời ra khỏi nhóm.\", \"Are you sure you want to disband this group? All members will be removed.\")}"
                                        }
                                        div { class: "gcard-confirm-btns",
                                            button {
                                                class: "btn ghost small",
                                                r#type: "button",
                                                onclick: move |_| confirm_disperse.set(false),
                                                "{t(lang, \"Huỷ\", \"Cancel\")}"
                                            }
                                            button {
                                                class: "btn danger small",
                                                r#type: "button",
                                                onclick: move |_| {
                                                    confirm_disperse.set(false);
                                                    crate::group_disperse_now(ui, gid_disperse_v1.clone(), gname_disperse_v1.clone());
                                                },
                                                "{t(lang, \"Xác nhận giải tán\", \"Confirm disband\")}"
                                            }
                                        }
                                    }
                                } else {
                                    button {
                                        class: "gcard-menu-row danger",
                                        r#type: "button",
                                        onclick: move |_| {
                                            confirm_leave.set(false);
                                            confirm_disperse.set(true);
                                        },
                                        span { class: "gcard-menu-ic", Icon { name: "trash".to_string(), size: 16 } }
                                        span { class: "gcard-menu-lbl", "{t(lang, \"Giải tán nhóm\", \"Disband group\")}" }
                                    }
                                }
                            }
                        }
                    }
                } else if in_members {
                    // ---- View 3: Danh sách thành viên nhóm (ngay trong popup) ----
                    header { class: "gcard-head",
                        button {
                            class: "gcard-back",
                            r#type: "button",
                            title: "{t(lang, \"Quay lại Thông tin nhóm\", \"Back to Group info\")}",
                            onclick: move |_| {
                                let mut ui = ui;
                                member_query.set(String::new());
                                ui.group_popup_members.set(false);
                            },
                            Icon { name: "chevron-left".to_string(), size: 16 }
                            span { "{t(lang, \"Thành viên\", \"Members\")} ({total})" }
                        }
                        div { class: "gcard-head-acts",
                            button {
                                class: "icon-btn",
                                r#type: "button",
                                title: "{t(lang, \"Thêm thành viên\", \"Add members\")}",
                                onclick: move |_| {
                                    let mut ui = ui;
                                    close(ui);
                                    if ui.friends.peek().is_empty() {
                                        crate::load_contacts_now(ui);
                                    }
                                    ui.invite_group_open.set(true);
                                },
                                Icon { name: "add-member".to_string(), size: 15 }
                            }
                            button {
                                class: "icon-btn",
                                r#type: "button",
                                title: "{t(lang, \"Đóng\", \"Close\")}",
                                onclick: move |_| close(ui),
                                Icon { name: "close".to_string(), size: 15 }
                            }
                        }
                    }
                    div { class: "gcard-members-screen",
                        div { class: "gcard-mem-search",
                            Icon { name: "search".to_string(), size: 14 }
                            input {
                                class: "input",
                                placeholder: "{t(lang, \"Tìm thành viên…\", \"Search members…\")}",
                                value: "{member_query}",
                                oninput: move |e| member_query.set(e.value()),
                            }
                        }
                        div { class: "gcard-mem-full-list",
                            {
                                let q = member_query.read().trim().to_lowercase();
                                let my_uid_cur = ui.my_uid.read().clone();
                                let filtered: Vec<api::GroupMember> = if group_matched {
                                    group
                                        .members
                                        .iter()
                                        .filter(|m| q.is_empty() || m.name.to_lowercase().contains(&q) || m.uid.contains(&q))
                                        .cloned()
                                        .collect()
                                } else {
                                    Vec::new()
                                };
                                if filtered.is_empty() {
                                    rsx! {
                                        div { class: "muted tiny pad-x",
                                            if !group_matched && group.id.is_empty() {
                                                "{t(lang, \"Đang tải danh sách thành viên…\", \"Loading members…\")}"
                                            } else {
                                                "{t(lang, \"Không tìm thấy thành viên\", \"No matching members\")}"
                                            }
                                        }
                                    }
                                } else {
                                    rsx! {
                                        for m in filtered {
                                            {
                                                let m_card = m.clone();
                                                let is_owner_m = !group.creator_id.is_empty() && m.uid == group.creator_id;
                                                let can_kick = is_admin && !m.uid.is_empty() && m.uid != my_uid_cur && !m.admin && !is_owner_m;
                                                let gid_kick = gid.clone();
                                                let muid_kick = m.uid.clone();
                                                let mname_kick = m.name.clone();
                                                rsx! {
                                                    div { key: "gmfull-{m.uid}", class: "member-wrap",
                                                        button {
                                                            class: "member-row clickable",
                                                            r#type: "button",
                                                            title: "{t(lang, \"Xem trang cá nhân\", \"View profile\")}",
                                                            onclick: move |_| {
                                                                close(ui);
                                                                crate::open_person_card(ui, m_card.clone());
                                                            },
                                                            Avatar {
                                                                src: m.avatar.clone(),
                                                                name: m.name.clone(),
                                                                size: 32,
                                                                group: false,
                                                            }
                                                            span { class: "member-name", "{m.name}" }
                                                            if is_owner_m {
                                                                span { class: "badge-admin", "{t(lang, \"Trưởng nhóm\", \"Owner\")}" }
                                                            } else if m.admin {
                                                                span { class: "badge-admin", "{t(lang, \"Phó nhóm\", \"Admin\")}" }
                                                            }
                                                        }
                                                        if can_kick {
                                                            button {
                                                                class: "icon-btn member-kick",
                                                                r#type: "button",
                                                                title: "{t(lang, \"Mời ra khỏi nhóm\", \"Remove from group\")}",
                                                                onclick: move |_| crate::group_kick_member_now(
                                                                    ui,
                                                                    gid_kick.clone(),
                                                                    muid_kick.clone(),
                                                                    mname_kick.clone(),
                                                                ),
                                                                Icon { name: "close".to_string(), size: 12 }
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
                } else {
                    // ---- View 2: Quản lý nhóm (< Thông tin nhóm) ----
                    header { class: "gcard-head",
                        button {
                            class: "gcard-back",
                            r#type: "button",
                            title: "{t(lang, \"Quay lại Thông tin nhóm\", \"Back to Group info\")}",
                            onclick: move |_| {
                                let mut ui = ui;
                                confirm_disperse.set(false);
                                ui.group_popup_settings.set(false);
                            },
                            Icon { name: "chevron-left".to_string(), size: 16 }
                            span { "{t(lang, \"Thông tin nhóm\", \"Group info\")}" }
                        }
                        button {
                            class: "icon-btn",
                            r#type: "button",
                            title: "{t(lang, \"Đóng\", \"Close\")}",
                            onclick: move |_| close(ui),
                            Icon { name: "close".to_string(), size: 15 }
                        }
                    }
                    div { class: "group-settings-list",
                        if !is_admin {
                            div { class: "gset-readonly-note",
                                Icon { name: "info".to_string(), size: 14 }
                                span { "{t(lang, \"Chỉ trưởng/phó nhóm mới có thể thay đổi cài đặt nhóm\", \"Only group owner/admins can change group settings\")}" }
                            }
                        }

                        div { class: "gset-group-title",
                            {t(lang, "Cho phép các thành viên trong nhóm:", "Allow group members to:")}
                        }

                        div { class: "gset-list",
                            for (vi_lbl, en_lbl, checked, idx) in check_items {
                                {
                                    let gid_upd = gid.clone();
                                    let cur_s = s.clone();
                                    rsx! {
                                        button {
                                            key: "gchk-{idx}",
                                            class: if is_admin { "gset-row" } else { "gset-row disabled" },
                                            r#type: "button",
                                            role: "checkbox",
                                            aria_checked: "{checked}",
                                            disabled: !is_admin,
                                            onclick: move |_| {
                                                if !is_admin || gid_upd.is_empty() {
                                                    return;
                                                }
                                                let mut next = cur_s.clone();
                                                match idx {
                                                    0 => next.block_name = !cur_s.block_name,
                                                    1 => next.set_topic_only = !cur_s.set_topic_only,
                                                    2 => next.lock_create_post = !cur_s.lock_create_post,
                                                    3 => next.lock_create_poll = !cur_s.lock_create_poll,
                                                    4 => next.lock_send_msg = !cur_s.lock_send_msg,
                                                    _ => {}
                                                }
                                                crate::update_group_settings_now(ui, gid_upd.clone(), next);
                                            },
                                            span { class: "gset-label", "{t(lang, vi_lbl, en_lbl)}" }
                                            span { class: if checked { "gset-check checked" } else { "gset-check" },
                                                if checked {
                                                    Icon { name: "check".to_string(), size: 12 }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        div { class: "gset-div" }

                        div { class: "gset-list",
                            for (vi_lbl, en_lbl, vi_tip, en_tip, on, idx) in switch_items {
                                {
                                    let gid_upd = gid.clone();
                                    let cur_s = s.clone();
                                    rsx! {
                                        button {
                                            key: "gsw-{idx}",
                                            class: if is_admin { "gset-row" } else { "gset-row disabled" },
                                            r#type: "button",
                                            role: "switch",
                                            aria_checked: "{on}",
                                            disabled: !is_admin,
                                            onclick: move |_| {
                                                if !is_admin || gid_upd.is_empty() {
                                                    return;
                                                }
                                                if idx == 3 {
                                                    crate::toggle_group_link_now(ui, gid_upd.clone(), !cur_s.enable_link);
                                                } else {
                                                    let mut next = cur_s.clone();
                                                    match idx {
                                                        0 => next.join_appr = !cur_s.join_appr,
                                                        1 => next.sign_admin_msg = !cur_s.sign_admin_msg,
                                                        2 => next.enable_msg_history = !cur_s.enable_msg_history,
                                                        _ => {}
                                                    }
                                                    crate::update_group_settings_now(ui, gid_upd.clone(), next);
                                                }
                                            },
                                            span { class: "gset-label-wrap",
                                                span { class: "gset-label", "{t(lang, vi_lbl, en_lbl)}" }
                                                span {
                                                    class: "gset-help",
                                                    title: "{t(lang, vi_tip, en_tip)}",
                                                    "?"
                                                }
                                            }
                                            span { class: if on { "gset-switch on" } else { "gset-switch" },
                                                span { class: "gset-switch-knob" }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        if is_leader {
                            div { class: "gset-div" }
                            if *confirm_disperse.read() {
                                div { class: "gcard-confirm-box",
                                    div { class: "gcard-confirm-txt",
                                        "{t(lang, \"Bạn có chắc chắn muốn giải tán nhóm này? Toàn bộ thành viên sẽ bị mời ra khỏi nhóm.\", \"Are you sure you want to disband this group? All members will be removed.\")}"
                                    }
                                    div { class: "gcard-confirm-btns",
                                        button {
                                            class: "btn ghost small",
                                            r#type: "button",
                                            onclick: move |_| confirm_disperse.set(false),
                                            "{t(lang, \"Huỷ\", \"Cancel\")}"
                                        }
                                        button {
                                            class: "btn danger small",
                                            r#type: "button",
                                            onclick: move |_| {
                                                confirm_disperse.set(false);
                                                crate::group_disperse_now(ui, gid_disperse_v2.clone(), gname_disperse_v2.clone());
                                            },
                                            "{t(lang, \"Xác nhận giải tán\", \"Confirm disband\")}"
                                        }
                                    }
                                }
                            } else {
                                button {
                                    class: "gcard-menu-row danger gset-disband-btn",
                                    r#type: "button",
                                    onclick: move |_| confirm_disperse.set(true),
                                    span { class: "gcard-menu-ic", Icon { name: "trash".to_string(), size: 15 } }
                                    span { class: "gcard-menu-lbl", "{t(lang, \"Giải tán nhóm\", \"Disband group\")}" }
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
// Card profile khi bấm avatar một người (thành viên nhóm / bạn bè / chính mình)
// Thiết kế native profile sheet: ảnh bìa full-bleed (nếu có), chỉnh sửa tên
// gợi nhớ inline ngay cạnh tên, ẩn ID thô, đầy đủ nút hành động & quản lý,
// hiển thị ảnh chia sẻ chung và nhóm chung từ API Zalo PC.
// ---------------------------------------------------------------------------

#[component]
pub fn PersonCard(ui: Ui, person: api::GroupMember) -> Element {
    let lang = ui.lang();
    let me_uid = ui.my_uid.read().clone();
    let is_self = !me_uid.is_empty() && person.uid == me_uid;
    let me = ui.me.read().clone();

    // Tải hồ sơ chi tiết (`/api/social/friend/getprofiles/v2` + `/api/social/profile/extra`).
    let uid_fetch = person.uid.clone();
    let detail_res = use_resource(use_reactive!(|uid_fetch, is_self| {
        let u = uid_fetch.clone();
        async move {
            if is_self || u.is_empty() {
                None
            } else {
                api::user_profile(&u).await.ok()
            }
        }
    }));
    let detail = detail_res.read().as_ref().and_then(|x| x.clone());

    // Tải ảnh chia sẻ chung & danh sách nhóm chung cho người khác (best-effort).
    let uid_extra = person.uid.clone();
    let shared_res = use_resource(use_reactive!(|uid_extra, is_self| {
        let u = uid_extra.clone();
        async move {
            if is_self || u.is_empty() {
                (Vec::new(), Vec::<String>::new())
            } else {
                let (m, g) = tokio::join!(api::media(&u), api::related_groups(&u));
                (m.photos, g.unwrap_or_default())
            }
        }
    }));
    let (shared_photos, related_gids) = shared_res
        .read()
        .as_ref()
        .cloned()
        .unwrap_or_else(|| (Vec::new(), Vec::new()));

    // Đối chiếu thread hiện có trong sidebar để đồng bộ tên gợi nhớ, pin, mute, online & nhóm chung.
    let (thread_match, mutual_groups) = {
        let threads = ui.threads.read();
        let tm = threads.iter().find(|t| t.id == person.uid).cloned();
        let mut groups: Vec<api::Thread> = related_gids
            .iter()
            .filter_map(|gid| threads.iter().find(|t| t.group && &t.id == gid).cloned())
            .collect();
        // Nếu server trả ít hơn hoặc chưa kịp đồng bộ, giữ gọn tối đa 6 nhóm chung tìm thấy.
        groups.truncate(6);
        (tm, groups)
    };

    // State chỉnh sửa biệt danh inline ngay bên cạnh tên.
    let mut alias_editing = use_signal(|| false);
    let mut alias_draft = use_signal(String::new);
    let mut alias_override = use_signal(|| Option::<String>::None);
    let mut alias_saving = use_signal(|| false);

    // State hành động phụ (chặn xem Nhật ký / xác nhận huỷ kết bạn / chặn).
    let mut feed_blocked = use_signal(|| false);
    let mut confirm_action = use_signal(|| Option::<&'static str>::None);

    let base_display = if is_self {
        if !me.name.is_empty() {
            me.name.clone()
        } else {
            person.name.clone()
        }
    } else if let Some(d) = detail.as_ref().filter(|x| !x.name.is_empty()) {
        d.name.clone()
    } else if let Some(t) = thread_match.as_ref().filter(|x| !x.name.is_empty()) {
        t.name.clone()
    } else if !person.name.is_empty() {
        person.name.clone()
    } else {
        t(lang, "Người dùng Zalo", "Zalo User").to_string()
    };
    let display = alias_override
        .read()
        .as_ref()
        .filter(|s| !s.trim().is_empty())
        .cloned()
        .unwrap_or(base_display);

    let avatar = if is_self && !me.avatar.is_empty() {
        me.avatar.clone()
    } else if let Some(d) = detail.as_ref().filter(|x| !x.avatar.is_empty()) {
        d.avatar.clone()
    } else if !person.avatar.is_empty() {
        person.avatar.clone()
    } else {
        thread_match
            .as_ref()
            .map(|t| t.avatar.clone())
            .unwrap_or_default()
    };

    let cover = if is_self {
        me.cover.clone()
    } else {
        detail
            .as_ref()
            .map(|d| d.cover.clone())
            .unwrap_or_default()
    };
    let bio = if is_self {
        me.status.trim().to_string()
    } else {
        detail
            .as_ref()
            .map(|d| d.status.trim().to_string())
            .unwrap_or_default()
    };
    let gender_val = if is_self {
        me.gender
    } else {
        detail.as_ref().map(|d| d.gender).unwrap_or(-1)
    };
    let sdob = if is_self {
        me.sdob.trim().to_string()
    } else {
        detail
            .as_ref()
            .map(|d| d.sdob.trim().to_string())
            .unwrap_or_default()
    };
    let phone = if is_self {
        me.phone.trim().to_string()
    } else {
        detail
            .as_ref()
            .map(|d| d.phone.trim().to_string())
            .unwrap_or_default()
    };
    let zalo_name = if is_self {
        String::new()
    } else {
        detail
            .as_ref()
            .map(|d| d.zalo_name.trim().to_string())
            .unwrap_or_default()
    };
    let is_oa = detail.as_ref().is_some_and(|d| d.oa)
        || thread_match.as_ref().is_some_and(|t| t.oa);
    let is_friend = detail.as_ref().is_some_and(|d| d.is_friend)
        || ui.friends.read().iter().any(|f| f.uid == person.uid);
    let is_online = !is_self
        && !is_oa
        && (thread_match
            .as_ref()
            .is_some_and(|t| t.presence.eq_ignore_ascii_case("online") || t.presence == "1")
            || detail.as_ref().is_some_and(|d| d.online));
    let is_pinned = thread_match.as_ref().is_some_and(|t| t.pinned);
    let is_muted = thread_match.as_ref().is_some_and(|t| t.muted);

    let mut cover_err = use_signal(|| false);

    // State chỉnh sửa hồ sơ cá nhân (chỉ khi is_self).
    let mut editing = use_signal(|| false);
    let init_name = display.clone();
    let init_gender = me.gender;
    let init_sdob = me.sdob.clone();
    let mut edit_name = use_signal(move || init_name.clone());
    let mut edit_gender = use_signal(move || init_gender);
    let mut edit_dob = use_signal(move || {
        let s = init_sdob.trim();
        let parts: Vec<&str> = s.split('/').collect();
        if parts.len() == 3 {
            format!("{}-{}-{}", parts[2], parts[1], parts[0])
        } else {
            s.to_string()
        }
    });
    let mut saving = use_signal(|| false);

    // State trình đổi & crop ảnh đại diện (chỉ khi is_self).
    let mut crop_path = use_signal(|| Option::<String>::None);
    let mut crop_preview = use_signal(String::new);
    let mut crop_zoom = use_signal(|| 1.0f32);
    let mut crop_x = use_signal(|| 0.0f32);
    let mut crop_y = use_signal(|| 0.0f32);
    let mut crop_busy = use_signal(|| false);

    let pick_avatar_file = move |_| {
        spawn(async move {
            let lang = ui.lang();
            let picked = rfd::AsyncFileDialog::new()
                .set_title(t(lang, "Chọn ảnh đại diện", "Choose profile photo"))
                .add_filter(t(lang, "Ảnh", "Images"), &["png", "jpg", "jpeg", "webp"])
                .pick_file()
                .await;
            if let Some(file) = picked {
                let p = file.path().to_string_lossy().to_string();
                let p2 = p.clone();
                match tokio::task::spawn_blocking(move || api::avatar_preview_data_uri(&p2)).await {
                    Ok(Ok(uri)) => {
                        crop_path.set(Some(p));
                        crop_preview.set(uri);
                        crop_zoom.set(1.0);
                        crop_x.set(0.0);
                        crop_y.set(0.0);
                    }
                    Ok(Err(e)) => crate::toast(ui, e, true),
                    Err(_) => {}
                }
            }
        });
    };

    let has_info_rows = (gender_val == 0 || gender_val == 1)
        || !sdob.is_empty()
        || !phone.is_empty()
        || (!zalo_name.is_empty() && zalo_name != display);

    let close_modal = move || {
        let mut ui = ui;
        ui.person_card.set(None);
    };

    let open_single_lightbox = move |url: String| {
        if url.is_empty() {
            return;
        }
        let mut ui = ui;
        ui.lightbox.set(Some(crate::LightboxState {
            items: vec![crate::LightboxItem::photo(url)],
            index: 0,
        }));
    };

    let save_alias_now = {
        let uid = person.uid.clone();
        let fallback_name = zalo_name.clone();
        move || {
            let a = alias_draft.read().trim().to_string();
            let u = uid.clone();
            let fb = fallback_name.clone();
            alias_saving.set(true);
            spawn(async move {
                match api::set_alias(&u, &a).await {
                    Ok(()) => {
                        if a.is_empty() {
                            alias_override.set(if fb.is_empty() { None } else { Some(fb) });
                            crate::toast(ui, t(ui.lang(), "Đã xoá tên gợi nhớ", "Removed alias"), false);
                        } else {
                            alias_override.set(Some(a));
                            crate::toast(ui, t(ui.lang(), "Đã lưu tên gợi nhớ", "Saved alias"), false);
                        }
                        alias_editing.set(false);
                        crate::load_threads(ui).await;
                    }
                    Err(e) => crate::toast(ui, e, true),
                }
                alias_saving.set(false);
            });
        }
    };

    let cover_for_lb = cover.clone();
    let avatar_for_lb = avatar.clone();

    rsx! {
        div {
            class: "modal-backdrop",
            onclick: move |_| close_modal(),
            div {
                class: "modal person-modal",
                onclick: move |e| e.stop_propagation(),

                // ---- Hero Cover Full-Bleed ----
                div {
                    class: if !cover.is_empty() && !*cover_err.read() { "pc-cover has-img" } else { "pc-cover" },
                    onclick: move |_| {
                        if !cover_for_lb.is_empty() && !*cover_err.read() {
                            open_single_lightbox(cover_for_lb.clone());
                        }
                    },
                    if !cover.is_empty() && !*cover_err.read() {
                        Img {
                            src: cover.clone(),
                            class: "pc-cover-img".to_string(),
                            width: 1200,
                            fallback: String::new(),
                            on_error: Some(EventHandler::new(move |_| cover_err.set(true))),
                        }
                    }
                    div { class: "pc-cover-scrim" }
                    button {
                        class: "pc-close-btn",
                        r#type: "button",
                        title: "{t(lang, \"Đóng\", \"Close\")}",
                        aria_label: "{t(lang, \"Đóng\", \"Close\")}",
                        onclick: move |e| {
                            e.stop_propagation();
                            close_modal();
                        },
                        Icon { name: "close".to_string(), size: 15 }
                    }
                }

                // ---- Scrollable Body ----
                div { class: "pc-scroll",
                    // ---- Identity Header ----
                    div { class: "pc-identity",
                        div { class: "pc-av-stage",
                            div {
                                class: if !avatar.is_empty() { "pc-av-ring clickable" } else { "pc-av-ring" },
                                title: if !avatar.is_empty() { t(lang, "Xem ảnh đại diện", "View profile photo") } else { "" },
                                onclick: move |_| {
                                    if !avatar_for_lb.is_empty() {
                                        open_single_lightbox(avatar_for_lb.clone());
                                    }
                                },
                                Avatar {
                                    src: avatar.clone(),
                                    name: display.clone(),
                                    size: 84,
                                    group: false,
                                }
                            }
                            if is_online {
                                span { class: "pc-online-dot", title: "{t(lang, \"Đang hoạt động\", \"Online\")}" }
                            }
                            if is_self {
                                button {
                                    class: "pc-av-cam-btn",
                                    r#type: "button",
                                    title: "{t(lang, \"Đổi ảnh đại diện\", \"Change profile photo\")}",
                                    aria_label: "{t(lang, \"Đổi ảnh đại diện\", \"Change profile photo\")}",
                                    onclick: pick_avatar_file,
                                    Icon { name: "camera".to_string(), size: 14 }
                                }
                            }
                        }

                        // ---- Name + Inline Rename ----
                        if !is_self && *alias_editing.read() {
                            div { class: "pc-inline-edit",
                                input {
                                    class: "pc-inline-input",
                                    autofocus: true,
                                    placeholder: "{t(lang, \"Nhập tên gợi nhớ…\", \"Enter alias…\")}",
                                    value: "{alias_draft}",
                                    oninput: move |e| alias_draft.set(e.value()),
                                    onkeydown: {
                                        let mut save_enter = save_alias_now.clone();
                                        move |e: KeyboardEvent| {
                                            if e.key() == Key::Enter {
                                                e.prevent_default();
                                                save_enter();
                                            } else if e.key() == Key::Escape {
                                                e.prevent_default();
                                                alias_editing.set(false);
                                            }
                                        }
                                    },
                                }
                                button {
                                    class: "pc-inline-act ok",
                                    r#type: "button",
                                    title: "{t(lang, \"Lưu tên gợi nhớ\", \"Save alias\")}",
                                    disabled: *alias_saving.read(),
                                    onclick: {
                                        let mut save_click = save_alias_now.clone();
                                        move |_| save_click()
                                    },
                                    Icon { name: "check".to_string(), size: 14 }
                                }
                                button {
                                    class: "pc-inline-act",
                                    r#type: "button",
                                    title: "{t(lang, \"Huỷ\", \"Cancel\")}",
                                    onclick: move |_| alias_editing.set(false),
                                    Icon { name: "close".to_string(), size: 13 }
                                }
                            }
                        } else {
                            div { class: "pc-name-row",
                                h3 { class: "pc-name", "{display}" }
                                if !is_self && !is_oa && !person.uid.is_empty() {
                                    button {
                                        class: "pc-edit-name-btn",
                                        r#type: "button",
                                        title: "{t(lang, \"Đổi tên gợi nhớ\", \"Edit alias\")}",
                                        aria_label: "{t(lang, \"Đổi tên gợi nhớ\", \"Edit alias\")}",
                                        onclick: {
                                            let cur = display.clone();
                                            move |_| {
                                                alias_draft.set(cur.clone());
                                                alias_editing.set(true);
                                            }
                                        },
                                        Icon { name: "edit".to_string(), size: 13 }
                                    }
                                } else if is_self {
                                    button {
                                        class: "pc-edit-name-btn",
                                        r#type: "button",
                                        title: "{t(lang, \"Chỉnh sửa thông tin cá nhân\", \"Edit personal info\")}",
                                        aria_label: "{t(lang, \"Chỉnh sửa thông tin cá nhân\", \"Edit personal info\")}",
                                        onclick: move |_| {
                                            let cur = *editing.read();
                                            editing.set(!cur);
                                        },
                                        Icon { name: "edit".to_string(), size: 13 }
                                    }
                                }
                            }
                        }

                        // ---- Subtle Status / Badges (KHÔNG hiện ID thô) ----
                        if is_online || person.admin || is_oa || is_self {
                            div { class: "pc-meta-badges",
                                if is_online {
                                    span { class: "pc-badge online", "{t(lang, \"Đang hoạt động\", \"Online\")}" }
                                }
                                if person.admin {
                                    span { class: "pc-badge accent", "{t(lang, \"Quản trị viên\", \"Admin\")}" }
                                }
                                if is_oa {
                                    span { class: "pc-badge accent", "{t(lang, \"Tài khoản chính thức\", \"Official Account\")}" }
                                }
                                if is_self {
                                    span { class: "pc-badge muted", "{t(lang, \"Tài khoản của bạn\", \"Your account\")}" }
                                }
                            }
                        }
                        if !bio.is_empty() {
                            p { class: "pc-bio", "{bio}" }
                        }
                    }

                    // ---- Self Avatar Cropper (khi đang chọn ảnh) ----
                    if is_self {
                        if let Some(path_sel) = crop_path.read().clone() {
                            {
                                let z = *crop_zoom.read();
                                let ox = *crop_x.read();
                                let oy = *crop_y.read();
                                let tx_px = ox * 240.0;
                                let ty_px = oy * 240.0;
                                let prev_src = crop_preview.read().clone();
                                rsx! {
                                    div { class: "av-crop-wrap pc-crop-box",
                                        div { class: "av-crop-stage",
                                            img {
                                                class: "av-crop-img",
                                                src: "{prev_src}",
                                                width: "240",
                                                height: "240",
                                                style: "transform: translate(calc(-50% + {tx_px:.1}px), calc(-50% + {ty_px:.1}px)) scale({z:.2});",
                                            }
                                            div { class: "av-crop-mask" }
                                        }
                                        div { class: "av-crop-ctrl",
                                            label { class: "av-crop-slider-row",
                                                span { "{t(lang, \"Thu phóng\", \"Zoom\")} ({z:.1}x)" }
                                                input {
                                                    r#type: "range",
                                                    min: "1.0",
                                                    max: "3.0",
                                                    step: "0.05",
                                                    value: "{z}",
                                                    oninput: move |e| {
                                                        if let Ok(v) = e.value().parse::<f32>() {
                                                            crop_zoom.set(v);
                                                        }
                                                    },
                                                }
                                            }
                                            label { class: "av-crop-slider-row",
                                                span { "{t(lang, \"Ngang\", \"Horizontal\")}" }
                                                input {
                                                    r#type: "range",
                                                    min: "-0.45",
                                                    max: "0.45",
                                                    step: "0.02",
                                                    value: "{ox}",
                                                    oninput: move |e| {
                                                        if let Ok(v) = e.value().parse::<f32>() {
                                                            crop_x.set(v);
                                                        }
                                                    },
                                                }
                                            }
                                            label { class: "av-crop-slider-row",
                                                span { "{t(lang, \"Dọc\", \"Vertical\")}" }
                                                input {
                                                    r#type: "range",
                                                    min: "-0.45",
                                                    max: "0.45",
                                                    step: "0.02",
                                                    value: "{oy}",
                                                    oninput: move |e| {
                                                        if let Ok(v) = e.value().parse::<f32>() {
                                                            crop_y.set(v);
                                                        }
                                                    },
                                                }
                                            }
                                            div { class: "row", style: "justify-content:flex-end;gap:8px;margin-top:4px",
                                                button {
                                                    class: "btn ghost small",
                                                    r#type: "button",
                                                    onclick: move |_| crop_path.set(None),
                                                    "{t(lang, \"Huỷ\", \"Cancel\")}"
                                                }
                                                button {
                                                    class: "btn primary small",
                                                    r#type: "button",
                                                    disabled: *crop_busy.read(),
                                                    onclick: move |_| {
                                                        let p = path_sel.clone();
                                                        let vz = *crop_zoom.read();
                                                        let vx = *crop_x.read();
                                                        let vy = *crop_y.read();
                                                        crop_busy.set(true);
                                                        spawn(async move {
                                                            let mut ui = ui;
                                                            match api::upload_profile_avatar(&p, vz, vx, vy).await {
                                                                Ok(()) => {
                                                                    let fresh = api::own_profile().await;
                                                                    if !fresh.uid.is_empty() || !fresh.avatar.is_empty() {
                                                                        ui.me.set(fresh);
                                                                    }
                                                                    crop_path.set(None);
                                                                    crate::toast(
                                                                        ui,
                                                                        t(ui.lang(), "Đã cập nhật ảnh đại diện", "Profile photo updated"),
                                                                        false,
                                                                    );
                                                                }
                                                                Err(e) => crate::toast(ui, e, true),
                                                            }
                                                            crop_busy.set(false);
                                                        });
                                                    },
                                                    if *crop_busy.read() { "{t(lang, \"Đang tải lên…\", \"Uploading…\")}" } else { "{t(lang, \"Lưu ảnh\", \"Save photo\")}" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // ---- Primary Action Bar (Cân đối, đầy đủ icon) ----
                    if is_self {
                        if !*editing.read() {
                            div { class: "pc-actions two-col",
                                button {
                                    class: "pc-act-btn primary",
                                    r#type: "button",
                                    onclick: move |_| editing.set(true),
                                    Icon { name: "edit".to_string(), size: 15 }
                                    span { "{t(lang, \"Chỉnh sửa hồ sơ\", \"Edit profile\")}" }
                                }
                                button {
                                    class: "pc-act-btn",
                                    r#type: "button",
                                    onclick: pick_avatar_file,
                                    Icon { name: "camera".to_string(), size: 15 }
                                    span { "{t(lang, \"Đổi ảnh đại diện\", \"Change avatar\")}" }
                                }
                            }
                        }
                    } else if !person.uid.is_empty() {
                        div {
                            class: if is_oa {
                                "pc-actions one-col"
                            } else if !is_friend {
                                "pc-actions four-col"
                            } else {
                                "pc-actions three-col"
                            },
                            button {
                                class: "pc-act-btn primary",
                                r#type: "button",
                                onclick: {
                                    let uid = person.uid.clone();
                                    move |_| crate::open_direct_chat(ui, uid.clone())
                                },
                                Icon { name: "message".to_string(), size: 15 }
                                span { "{t(lang, \"Nhắn tin\", \"Message\")}" }
                            }
                            if !is_oa {
                                button {
                                    class: "pc-act-btn",
                                    r#type: "button",
                                    title: "{t(lang, \"Gọi thoại\", \"Voice call\")}",
                                    onclick: {
                                        let uid = person.uid.clone();
                                        let nm = display.clone();
                                        let av = avatar.clone();
                                        move |_| crate::start_call_with_peer(ui, uid.clone(), nm.clone(), av.clone(), false)
                                    },
                                    Icon { name: "phone".to_string(), size: 15 }
                                    span { "{t(lang, \"Gọi thoại\", \"Voice call\")}" }
                                }
                                button {
                                    class: "pc-act-btn",
                                    r#type: "button",
                                    title: "{t(lang, \"Gọi video\", \"Video call\")}",
                                    onclick: {
                                        let uid = person.uid.clone();
                                        let nm = display.clone();
                                        let av = avatar.clone();
                                        move |_| crate::start_call_with_peer(ui, uid.clone(), nm.clone(), av.clone(), true)
                                    },
                                    Icon { name: "video".to_string(), size: 15 }
                                    span { "{t(lang, \"Gọi video\", \"Video call\")}" }
                                }
                                if !is_friend {
                                    button {
                                        class: "pc-act-btn accent-soft",
                                        r#type: "button",
                                        title: "{t(lang, \"Gửi lời mời kết bạn\", \"Send friend request\")}",
                                        onclick: {
                                            let uid = person.uid.clone();
                                            let uname = display.clone();
                                            move |_| crate::send_friend_req_now(
                                                ui,
                                                uid.clone(),
                                                uname.clone(),
                                                t(ui.lang(), "Xin chào, mình muốn kết bạn!", "Hi, I'd like to connect!").to_string(),
                                            )
                                        },
                                        Icon { name: "user-plus".to_string(), size: 15 }
                                        span { "{t(lang, \"Kết bạn\", \"Add friend\")}" }
                                    }
                                }
                            }
                        }
                    }

                    // ---- Self Edit Form ----
                    if is_self && *editing.read() {
                        div { class: "pc-section",
                            div { class: "pc-sec-head", "{t(lang, \"Chỉnh sửa thông tin\", \"Edit profile\")}" }
                            div { class: "profile-edit-form pc-edit-form",
                                label { class: "muted tiny", "{t(lang, \"Tên hiển thị\", \"Display name\")}" }
                                input {
                                    class: "input",
                                    value: "{edit_name}",
                                    oninput: move |e| edit_name.set(e.value()),
                                }
                                label { class: "muted tiny", "{t(lang, \"Giới tính\", \"Gender\")}" }
                                div { class: "row",
                                    button {
                                        class: if *edit_gender.read() == 0 { "chip on" } else { "chip" },
                                        r#type: "button",
                                        onclick: move |_| edit_gender.set(0),
                                        "{t(lang, \"Nam\", \"Male\")}"
                                    }
                                    button {
                                        class: if *edit_gender.read() == 1 { "chip on" } else { "chip" },
                                        r#type: "button",
                                        onclick: move |_| edit_gender.set(1),
                                        "{t(lang, \"Nữ\", \"Female\")}"
                                    }
                                }
                                label { class: "muted tiny", "{t(lang, \"Ngày sinh (YYYY-MM-DD)\", \"Birthday (YYYY-MM-DD)\")}" }
                                input {
                                    class: "input",
                                    placeholder: "1996-05-20",
                                    value: "{edit_dob}",
                                    oninput: move |e| edit_dob.set(e.value()),
                                }
                                div { class: "row", style: "justify-content:flex-end;gap:8px;margin-top:6px",
                                    button {
                                        class: "btn ghost small",
                                        r#type: "button",
                                        onclick: move |_| editing.set(false),
                                        "{t(lang, \"Huỷ\", \"Cancel\")}"
                                    }
                                    button {
                                        class: "btn primary small",
                                        r#type: "button",
                                        disabled: *saving.read(),
                                        onclick: move |_| {
                                            saving.set(true);
                                            let n = edit_name.read().clone();
                                            let g = *edit_gender.read();
                                            let d = edit_dob.read().clone();
                                            spawn(async move {
                                                match api::update_own_profile(&n, g, &d).await {
                                                    Ok(()) => {
                                                        crate::toast(
                                                            ui,
                                                            t(ui.lang(), "Đã cập nhật hồ sơ cá nhân", "Profile updated"),
                                                            false,
                                                        );
                                                        crate::load_me(ui);
                                                        editing.set(false);
                                                    }
                                                    Err(e) => crate::toast(ui, e, true),
                                                }
                                                saving.set(false);
                                            });
                                        },
                                        if *saving.read() { "{t(lang, \"Đang lưu…\", \"Saving…\")}" } else { "{t(lang, \"Lưu thay đổi\", \"Save changes\")}" }
                                    }
                                }
                            }
                        }
                    }

                    // ---- Personal Info Rows (Chỉ hiện các trường API có dữ liệu) ----
                    if has_info_rows {
                        div { class: "pc-section",
                            div { class: "pc-sec-head", "{t(lang, \"Thông tin cá nhân\", \"Personal info\")}" }
                            div { class: "pc-info-list",
                                if gender_val == 0 || gender_val == 1 {
                                    div { class: "pc-info-row",
                                        span { class: "pc-info-ic", Icon { name: "user".to_string(), size: 14 } }
                                        span { class: "pc-info-k", "{t(lang, \"Giới tính\", \"Gender\")}" }
                                        span { class: "pc-info-v", if gender_val == 1 { "{t(lang, \"Nữ\", \"Female\")}" } else { "{t(lang, \"Nam\", \"Male\")}" } }
                                    }
                                }
                                if !sdob.is_empty() {
                                    div { class: "pc-info-row",
                                        span { class: "pc-info-ic", Icon { name: "calendar".to_string(), size: 14 } }
                                        span { class: "pc-info-k", "{t(lang, \"Ngày sinh\", \"Birthday\")}" }
                                        span { class: "pc-info-v", "{sdob}" }
                                    }
                                }
                                if !phone.is_empty() {
                                    div { class: "pc-info-row",
                                        span { class: "pc-info-ic", Icon { name: "phone".to_string(), size: 14 } }
                                        span { class: "pc-info-k", "{t(lang, \"Điện thoại\", \"Phone\")}" }
                                        span { class: "pc-info-v", "{phone}" }
                                    }
                                }
                                if !zalo_name.is_empty() && zalo_name != display {
                                    div { class: "pc-info-row",
                                        span { class: "pc-info-ic", Icon { name: "contact".to_string(), size: 14 } }
                                        span { class: "pc-info-k", "{t(lang, \"Tên Zalo\", \"Zalo name\")}" }
                                        span { class: "pc-info-v", "{zalo_name}" }
                                    }
                                }
                            }
                        }
                    }

                    // ---- Self Account Actions (Đồng bộ tin nhắn & Đăng xuất) ----
                    if is_self && !*editing.read() {
                        div { class: "pc-section pc-self-actions",
                            div { class: "pc-sec-head", "{t(lang, \"Tài khoản & dữ liệu\", \"Account & data\")}" }
                            div { class: "pc-actions two-col pc-self-grid",
                                button {
                                    class: "pc-act-btn",
                                    r#type: "button",
                                    onclick: move |_| {
                                        let mut ui = ui;
                                        ui.person_card.set(None);
                                        ui.sync_open.set(true);
                                    },
                                    Icon { name: "cloud".to_string(), size: 15 }
                                    span { "{t(lang, \"Đồng bộ tin nhắn\", \"Sync messages\")}" }
                                }
                                button {
                                    class: "pc-act-btn danger",
                                    r#type: "button",
                                    onclick: move |_| {
                                        let mut ui = ui;
                                        ui.person_card.set(None);
                                        ui.logout_wipe.set(false);
                                        ui.logout_confirm.set(true);
                                    },
                                    Icon { name: "logout".to_string(), size: 15 }
                                    span { "{t(lang, \"Đăng xuất\", \"Sign out\")}" }
                                }
                            }
                        }
                    }

                    // ---- Shared Media (Ảnh/Video đã chia sẻ với người này) ----
                    if !is_self && !shared_photos.is_empty() {
                        div { class: "pc-section",
                            div { class: "pc-sec-head",
                                span { "{t(lang, \"Ảnh đã chia sẻ\", \"Shared photos\")}" }
                                span { class: "pc-sec-count", "{shared_photos.len()}" }
                            }
                            div { class: "pc-media-grid",
                                for (idx_p, item) in shared_photos.iter().take(8).enumerate() {
                                    {
                                        let is_vid = item.kind == "chat.video.msg" || item.kind == "chat.video";
                                        let hint = if is_vid {
                                            "video"
                                        } else if item.kind == "chat.gif" {
                                            "gif"
                                        } else {
                                            "image"
                                        };
                                        let src_info = crate::ui::media::media_src(hint, &item.thumb, &item.url, &item.href);
                                        let all_items = shared_photos.clone();
                                        rsx! {
                                            button {
                                                key: "pcm-{idx_p}",
                                                class: "pc-media-tile",
                                                r#type: "button",
                                                onclick: move |_| {
                                                    let items: Vec<crate::LightboxItem> = all_items
                                                        .iter()
                                                        .map(|pp| {
                                                            let h = if pp.kind == "chat.video.msg" || pp.kind == "chat.video" {
                                                                "video"
                                                            } else if pp.kind == "chat.gif" {
                                                                "gif"
                                                            } else {
                                                                "image"
                                                            };
                                                            let ss = crate::ui::media::media_src(h, &pp.thumb, &pp.url, &pp.href);
                                                            crate::LightboxItem::media(ss.full, ss.preview, ss.video)
                                                        })
                                                        .collect();
                                                    let mut st = crate::LightboxState { items, index: 0 };
                                                    st.index = st.clamp_index(idx_p);
                                                    let mut ui = ui;
                                                    ui.lightbox.set(Some(st));
                                                },
                                                Img {
                                                    src: src_info.preview,
                                                    class: "pc-media-img".to_string(),
                                                    width: 160,
                                                    fallback: String::new(),
                                                }
                                                if is_vid {
                                                    span { class: "pc-media-play",
                                                        Icon { name: "play".to_string(), size: 11 }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // ---- Mutual Groups (Nhóm chung từ /api/friend/group/related) ----
                    if !is_self && !mutual_groups.is_empty() {
                        div { class: "pc-section",
                            div { class: "pc-sec-head",
                                span { "{t(lang, \"Nhóm chung\", \"Mutual groups\")}" }
                                span { class: "pc-sec-count", "{mutual_groups.len()}" }
                            }
                            div { class: "pc-group-list",
                                for grp in mutual_groups.iter() {
                                    {
                                        let gid = grp.id.clone();
                                        rsx! {
                                            button {
                                                key: "pcg-{gid}",
                                                class: "pc-group-row",
                                                r#type: "button",
                                                onclick: move |_| crate::open_direct_chat(ui, gid.clone()),
                                                GroupAvatar {
                                                    src: grp.avatar.clone(),
                                                    name: grp.name.clone(),
                                                    member_avatars: grp.member_avatars.clone(),
                                                    member_count: grp.member,
                                                    size: 28,
                                                }
                                                span { class: "pc-group-name", "{grp.name}" }
                                                span { class: "pc-row-chev", Icon { name: "chevron-right".to_string(), size: 13 } }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // ---- Full Feature Management Actions (Đầy đủ tính năng cho người khác) ----
                    if !is_self && !person.uid.is_empty() {
                        div { class: "pc-section pc-manage-sec",
                            div { class: "pc-manage-list",
                                if thread_match.is_some() {
                                    button {
                                        class: "pc-manage-row",
                                        r#type: "button",
                                        onclick: {
                                            let uid = person.uid.clone();
                                            move |_| crate::conv_for_thread(ui, uid.clone(), "pin", !is_pinned)
                                        },
                                        span { class: "pc-m-ic", Icon { name: "pin".to_string(), size: 14 } }
                                        span { class: "pc-m-label",
                                            if is_pinned {
                                                "{t(lang, \"Bỏ ghim hội thoại\", \"Unpin conversation\")}"
                                            } else {
                                                "{t(lang, \"Ghim hội thoại\", \"Pin conversation\")}"
                                            }
                                        }
                                    }
                                    button {
                                        class: "pc-manage-row",
                                        r#type: "button",
                                        onclick: {
                                            let uid = person.uid.clone();
                                            move |_| crate::conv_for_thread(ui, uid.clone(), "mute", !is_muted)
                                        },
                                        span { class: "pc-m-ic",
                                            Icon {
                                                name: if is_muted { "bell".to_string() } else { "bell-off".to_string() },
                                                size: 14,
                                            }
                                        }
                                        span { class: "pc-m-label",
                                            if is_muted {
                                                "{t(lang, \"Bật thông báo\", \"Unmute notifications\")}"
                                            } else {
                                                "{t(lang, \"Tắt thông báo\", \"Mute notifications\")}"
                                            }
                                        }
                                    }
                                }
                                if !is_oa && is_friend {
                                    button {
                                        class: "pc-manage-row",
                                        r#type: "button",
                                        onclick: {
                                            let uid = person.uid.clone();
                                            move |_| {
                                                let next = !*feed_blocked.read();
                                                feed_blocked.set(next);
                                                crate::block_feed_now(ui, uid.clone(), next);
                                            }
                                        },
                                        span { class: "pc-m-ic",
                                            Icon {
                                                name: if *feed_blocked.read() { "eye".to_string() } else { "eye-off".to_string() },
                                                size: 14,
                                            }
                                        }
                                        span { class: "pc-m-label",
                                            if *feed_blocked.read() {
                                                "{t(lang, \"Bỏ chặn xem Nhật ký\", \"Unblock Moments\")}"
                                            } else {
                                                "{t(lang, \"Chặn xem Nhật ký\", \"Block Moments\")}"
                                            }
                                        }
                                    }
                                }
                                if !is_oa && is_friend {
                                    if *confirm_action.read() == Some("unfriend") {
                                        div { class: "pc-confirm-bar",
                                            span { "{t(lang, \"Huỷ kết bạn với\", \"Unfriend\")} {display}?" }
                                            div { class: "pc-confirm-btns",
                                                button {
                                                    class: "btn ghost small",
                                                    r#type: "button",
                                                    onclick: move |_| confirm_action.set(None),
                                                    "{t(lang, \"Huỷ\", \"Cancel\")}"
                                                }
                                                button {
                                                    class: "btn danger small",
                                                    r#type: "button",
                                                    onclick: {
                                                        let uid = person.uid.clone();
                                                        let uname = display.clone();
                                                        move |_| {
                                                            confirm_action.set(None);
                                                            crate::remove_friend_now(ui, uid.clone(), uname.clone());
                                                        }
                                                    },
                                                    "{t(lang, \"Xác nhận\", \"Confirm\")}"
                                                }
                                            }
                                        }
                                    } else {
                                        button {
                                            class: "pc-manage-row danger",
                                            r#type: "button",
                                            onclick: move |_| confirm_action.set(Some("unfriend")),
                                            span { class: "pc-m-ic", Icon { name: "user-x".to_string(), size: 14 } }
                                            span { class: "pc-m-label", "{t(lang, \"Huỷ kết bạn\", \"Unfriend\")}" }
                                        }
                                    }
                                }
                                if !is_oa {
                                    if *confirm_action.read() == Some("block") {
                                        div { class: "pc-confirm-bar",
                                            span { "{t(lang, \"Chặn tin nhắn & cuộc gọi?\", \"Block messages & calls?\")}" }
                                            div { class: "pc-confirm-btns",
                                                button {
                                                    class: "btn ghost small",
                                                    r#type: "button",
                                                    onclick: move |_| confirm_action.set(None),
                                                    "{t(lang, \"Huỷ\", \"Cancel\")}"
                                                }
                                                button {
                                                    class: "btn danger small",
                                                    r#type: "button",
                                                    onclick: {
                                                        let uid = person.uid.clone();
                                                        move |_| {
                                                            confirm_action.set(None);
                                                            crate::block_friend_now(ui, uid.clone(), true);
                                                        }
                                                    },
                                                    "{t(lang, \"Chặn\", \"Block\")}"
                                                }
                                            }
                                        }
                                    } else {
                                        button {
                                            class: "pc-manage-row danger",
                                            r#type: "button",
                                            onclick: move |_| confirm_action.set(Some("block")),
                                            span { class: "pc-m-ic", Icon { name: "ban".to_string(), size: 14 } }
                                            span { class: "pc-m-label", "{t(lang, \"Chặn tin nhắn & cuộc gọi\", \"Block messages & calls\")}" }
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
