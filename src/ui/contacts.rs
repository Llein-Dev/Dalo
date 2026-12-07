//! Không gian Danh bạ / Bạn bè chuẩn Zalo PC:
//! - Sidebar trái: 4 mục điều hướng (Danh sách bạn bè · Danh sách nhóm ·
//!   Lời mời kết bạn · Tìm & Thêm bạn bằng SĐT).
//! - Khung chính (`ContactsPane`): dữ liệu API thật từ `/api/social/friend/getfriends`,
//!   `/api/social/friend/onlines`, `/api/friend/recommendsv2/list`,
//!   `/api/friend/requested/list`, `/api/friend/profile/get`, `/api/friend/sendreq`,
//!   `/api/friend/accept`, `/api/friend/reject`, `/api/friend/undo`, `/api/friend/remove`,
//!   `/api/friend/block`, và `/api/group/create/v2` + `/api/group/invite/v2`.

use dioxus::prelude::*;

use crate::api;
use crate::i18n::t;
use crate::ui::common::{thread_time, Avatar, Icon, Modal};
use crate::Ui;

/// Sidebar điều hướng khi `rail_tab == 1` (Bạn bè / Danh bạ).
#[component]
pub fn ContactsSidebar(ui: Ui) -> Element {
    let lang = ui.lang();
    let tab = *ui.contacts_tab.read();
    let friends_count = ui.friends.read().len();
    let groups_count = ui.threads.read().iter().filter(|t| t.group).count();
    let incoming_count = ui
        .incoming_reqs
        .read()
        .iter()
        .filter(|r| r.incoming)
        .count();
    let sent_count = ui.sent_reqs.read().len();
    let loading = *ui.friends_loading.read() || *ui.reqs_loading.read();

    // Tự đồng bộ danh sách bạn bè & lời mời ĐÚNG 1 LẦN khi mở tab Danh bạ
    // (dùng `peek()` để KHÔNG tạo vòng lặp vô hạn khi `friends_loading` đổi `true -> false`!).
    let mut mounted_loaded = use_signal(|| false);
    use_effect(move || {
        if !*mounted_loaded.peek() {
            mounted_loaded.set(true);
            crate::load_contacts_now(ui);
        }
    });

    rsx! {
        div { class: "side-head",
            div { class: "side-title",
                span { class: "side-title-ico", Icon { name: "users".to_string(), size: 16 } }
                div { style: "flex:1;min-width:0",
                    div { class: "brand", "{t(lang, \"Danh bạ\", \"Contacts\")}" }
                    div { class: "muted tiny",
                        "{friends_count} {t(lang, \"bạn bè\", \"friends\")} · {groups_count} {t(lang, \"nhóm\", \"groups\")}"
                    }
                }
                button {
                    class: if loading { "icon-btn busy" } else { "icon-btn" },
                    title: "{t(lang, \"Tải lại danh bạ & lời mời\", \"Reload contacts & requests\")}",
                    disabled: loading,
                    onclick: move |_| crate::load_contacts_force(ui),
                    Icon { name: "refresh".to_string(), size: 15 }
                }
            }
        }
        div { class: "contacts-nav",
            button {
                class: if tab == 0 { "cnav-row on" } else { "cnav-row" },
                onclick: move |_| {
                    let mut ui = ui;
                    ui.contacts_tab.set(0);
                    crate::load_contacts_now(ui);
                },
                span { class: "cnav-ico", Icon { name: "users".to_string(), size: 17 } }
                span { class: "cnav-label", "{t(lang, \"Danh sách bạn bè\", \"Friends list\")}" }
                if friends_count > 0 {
                    span { class: "cnav-count", "{friends_count}" }
                }
            }
            button {
                class: if tab == 1 { "cnav-row on" } else { "cnav-row" },
                onclick: move |_| {
                    let mut ui = ui;
                    ui.contacts_tab.set(1);
                },
                span { class: "cnav-ico", Icon { name: "chat".to_string(), size: 17 } }
                span { class: "cnav-label", "{t(lang, \"Danh sách nhóm\", \"Groups list\")}" }
                if groups_count > 0 {
                    span { class: "cnav-count", "{groups_count}" }
                }
            }
            button {
                class: if tab == 2 { "cnav-row on" } else { "cnav-row" },
                onclick: move |_| {
                    let mut ui = ui;
                    ui.contacts_tab.set(2);
                    crate::load_friend_requests_now(ui);
                },
                span { class: "cnav-ico", Icon { name: "user-plus".to_string(), size: 17 } }
                span { class: "cnav-label", "{t(lang, \"Lời mời kết bạn\", \"Friend requests\")}" }
                if incoming_count > 0 {
                    span { class: "cnav-badge", "{incoming_count}" }
                } else if sent_count > 0 {
                    span { class: "cnav-count", "{sent_count}" }
                }
            }
            button {
                class: if tab == 3 { "cnav-row on" } else { "cnav-row" },
                onclick: move |_| {
                    let mut ui = ui;
                    ui.contacts_tab.set(3);
                },
                span { class: "cnav-ico", Icon { name: "search".to_string(), size: 17 } }
                span { class: "cnav-label", "{t(lang, \"Tìm & Thêm bạn (SĐT)\", \"Find & Add friend (Phone)\")}" }
            }
        }
        div { class: "contacts-side-actions",
            button {
                class: "btn primary small full",
                onclick: move |_| {
                    let mut ui = ui;
                    if ui.friends.read().is_empty() {
                        crate::load_contacts_now(ui);
                    }
                    ui.create_group_open.set(true);
                },
                Icon { name: "add-member".to_string(), size: 15 }
                "{t(lang, \"Tạo nhóm mới\", \"Create new group\")}"
            }
        }
    }
}

/// Khung chính của tab Danh bạ (thay cho ChatPane khi `rail_tab == 1`).
#[component]
pub fn ContactsPane(ui: Ui) -> Element {
    let tab = *ui.contacts_tab.read();
    rsx! {
        section { class: "contacts-pane",
            match tab {
                0 => rsx! { FriendsDirectory { ui } },
                1 => rsx! { GroupsDirectory { ui } },
                2 => rsx! { FriendRequestsView { ui } },
                _ => rsx! { AddFriendByPhoneView { ui } },
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Tab 0: Danh sách bạn bè đầy đủ từ API
// ---------------------------------------------------------------------------

#[component]
fn FriendsDirectory(ui: Ui) -> Element {
    let lang = ui.lang();
    let mut q = use_signal(String::new);
    let mut only_online = use_signal(|| false);
    let mut sort_az = use_signal(|| true);

    let loading = *ui.friends_loading.read();
    let all = ui.friends.read().clone();
    let online_cnt = all.iter().filter(|f| f.online).count();
    let query = q.read().trim().to_lowercase();
    let online_only = *only_online.read();
    let az = *sort_az.read();

    let mut rows: Vec<api::FriendItem> = all
        .into_iter()
        .filter(|f| !online_only || f.online)
        .filter(|f| {
            query.is_empty()
                || f.name.to_lowercase().contains(&query)
                || f.zalo_name.to_lowercase().contains(&query)
        })
        .collect();
    rows.sort_by(|a, b| {
        if az {
            a.name.to_lowercase().cmp(&b.name.to_lowercase())
        } else {
            b.online
                .cmp(&a.online)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        }
    });

    rsx! {
        header { class: "contacts-head",
            div { class: "contacts-head-left",
                Icon { name: "users".to_string(), size: 18 }
                div {
                    h2 { "{t(lang, \"Danh sách bạn bè\", \"Friends list\")}" }
                    span { class: "muted tiny",
                        "{rows.len()} {t(lang, \"hiển thị\", \"shown\")} · {online_cnt} {t(lang, \"đang hoạt động\", \"online\")}"
                    }
                }
            }
            button {
                class: "btn ghost small",
                disabled: loading,
                onclick: move |_| crate::load_contacts_force(ui),
                Icon { name: "refresh".to_string(), size: 14 }
                if loading { "{t(lang, \"Đang tải…\", \"Loading…\")}" } else { "{t(lang, \"Làm mới\", \"Refresh\")}" }
            }
        }
        div { class: "contacts-toolbar",
            div { class: "search-wrap", style: "flex:1",
                span { class: "search-icon", Icon { name: "search".to_string(), size: 14 } }
                input {
                    class: "search",
                    placeholder: "{t(lang, \"Tìm bạn bè theo tên…\", \"Search friends by name…\")}",
                    value: "{q}",
                    oninput: move |e| q.set(e.value()),
                }
            }
            button {
                class: if !online_only { "chip on" } else { "chip" },
                onclick: move |_| only_online.set(false),
                "{t(lang, \"Tất cả\", \"All\")}"
            }
            button {
                class: if online_only { "chip on" } else { "chip" },
                onclick: move |_| only_online.set(true),
                "{t(lang, \"Đang hoạt động\", \"Online\")} ({online_cnt})"
            }
            button {
                class: "chip",
                title: "{t(lang, \"Đổi thứ tự sắp xếp\", \"Toggle sort order\")}",
                onclick: move |_| sort_az.set(!az),
                if az { "{t(lang, \"Tên A → Z\", \"Name A → Z\")}" } else { "{t(lang, \"Online trước\", \"Online first\")}" }
            }
        }
        div { class: "contacts-body",
            if loading && rows.is_empty() {
                div { class: "empty-note", "{t(lang, \"Đang tải danh sách bạn bè từ Zalo…\", \"Loading friends list from Zalo…\")}" }
            } else if rows.is_empty() {
                div { class: "empty-note", "{t(lang, \"Không tìm thấy bạn bè phù hợp\", \"No matching friends found\")}" }
            } else {
                div { class: "contacts-grid",
                    for f in rows {
                        {
                            let uid = f.uid.clone();
                            let name = f.name.clone();
                            let avatar = f.avatar.clone();
                            let uid_msg = uid.clone();
                            let uid_prof = uid.clone();
                            let name_prof = name.clone();
                            let av_prof = avatar.clone();
                            let uid_rm = uid.clone();
                            let name_rm = name.clone();
                            rsx! {
                                div { key: "f-{uid}", class: "contact-card",
                                    span { class: "row-avatar",
                                        Avatar {
                                            src: avatar,
                                            name: name.clone(),
                                            size: 44,
                                            group: false,
                                            oa: false,
                                        }
                                        if f.online {
                                            span { class: "online-dot", title: "{t(lang, \"Đang hoạt động\", \"Online\")}" }
                                        }
                                    }
                                    div { class: "contact-meta",
                                        div { class: "contact-name", "{name}" }
                                        div { class: if f.online { "contact-sub friend-online" } else { "contact-sub" },
                                            if f.online {
                                                "{t(lang, \"Đang hoạt động\", \"Online\")}"
                                            } else if !f.sdob.is_empty() {
                                                "{t(lang, \"Sinh nhật\", \"Birthday\")}: {f.sdob}"
                                            } else {
                                                "{t(lang, \"Bạn bè\", \"Friend\")}"
                                            }
                                        }
                                    }
                                    div { class: "contact-actions",
                                        button {
                                            class: "btn primary small",
                                            title: "{t(lang, \"Nhắn tin\", \"Message\")}",
                                            onclick: move |_| crate::open_direct_chat(ui, uid_msg.clone()),
                                            "{t(lang, \"Nhắn tin\", \"Message\")}"
                                        }
                                        button {
                                            class: "btn ghost small",
                                            title: "{t(lang, \"Xem hồ sơ\", \"View profile\")}",
                                            onclick: move |_| {
                                                crate::open_person_card(
                                                    ui,
                                                    api::GroupMember {
                                                        uid: uid_prof.clone(),
                                                        name: name_prof.clone(),
                                                        avatar: av_prof.clone(),
                                                        ..Default::default()
                                                    },
                                                );
                                            },
                                            "{t(lang, \"Hồ sơ\", \"Profile\")}"
                                        }
                                        button {
                                            class: "icon-btn danger",
                                            title: "{t(lang, \"Huỷ kết bạn\", \"Unfriend\")}",
                                            onclick: move |_| crate::remove_friend_now(ui, uid_rm.clone(), name_rm.clone()),
                                            Icon { name: "trash".to_string(), size: 14 }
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

// ---------------------------------------------------------------------------
// Tab 1: Danh sách nhóm + Tạo nhóm mới
// ---------------------------------------------------------------------------

#[component]
fn GroupsDirectory(ui: Ui) -> Element {
    let lang = ui.lang();
    let mut q = use_signal(String::new);
    let query = q.read().trim().to_lowercase();
    let groups: Vec<api::Thread> = ui
        .threads
        .read()
        .iter()
        .filter(|t| t.group)
        .filter(|t| query.is_empty() || t.name.to_lowercase().contains(&query))
        .cloned()
        .collect();

    rsx! {
        header { class: "contacts-head",
            div { class: "contacts-head-left",
                Icon { name: "chat".to_string(), size: 18 }
                div {
                    h2 { "{t(lang, \"Danh sách nhóm\", \"Groups list\")} ({groups.len()})" }
                    span { class: "muted tiny", "{t(lang, \"Nhóm đã tham gia đồng bộ từ Zalo\", \"Joined groups synced from Zalo\")}" }
                }
            }
            button {
                class: "btn primary small",
                onclick: move |_| {
                    let mut ui = ui;
                    if ui.friends.read().is_empty() {
                        crate::load_contacts_now(ui);
                    }
                    ui.create_group_open.set(true);
                },
                Icon { name: "add-member".to_string(), size: 14 }
                "{t(lang, \"Tạo nhóm mới\", \"Create new group\")}"
            }
        }
        div { class: "contacts-toolbar",
            div { class: "search-wrap", style: "flex:1",
                span { class: "search-icon", Icon { name: "search".to_string(), size: 14 } }
                input {
                    class: "search",
                    placeholder: "{t(lang, \"Tìm nhóm theo tên…\", \"Search groups by name…\")}",
                    value: "{q}",
                    oninput: move |e| q.set(e.value()),
                }
            }
        }
        div { class: "contacts-body",
            if groups.is_empty() {
                div { class: "empty-note", "{t(lang, \"Chưa có nhóm nào khớp\", \"No matching groups\")}" }
            } else {
                div { class: "contacts-grid",
                    for g in groups {
                        {
                            let gid = g.id.clone();
                            let gname = g.name.clone();
                            let gid_open = gid.clone();
                            let gid_leave = gid.clone();
                            let gname_leave = gname.clone();
                            rsx! {
                                div { key: "g-{gid}", class: "contact-card",
                                    Avatar {
                                        src: g.avatar.clone(),
                                        name: gname.clone(),
                                        size: 44,
                                        group: true,
                                        oa: false,
                                    }
                                    div { class: "contact-meta",
                                        div { class: "contact-name", "{gname}" }
                                        div { class: "contact-sub",
                                            if g.member > 0 {
                                                "{g.member} {t(lang, \"thành viên\", \"members\")}"
                                            } else {
                                                "{t(lang, \"Nhóm trò chuyện\", \"Group chat\")}"
                                            }
                                        }
                                    }
                                    div { class: "contact-actions",
                                        button {
                                            class: "btn primary small",
                                            onclick: move |_| crate::open_direct_chat(ui, gid_open.clone()),
                                            "{t(lang, \"Mở nhóm\", \"Open group\")}"
                                        }
                                        button {
                                            class: "btn ghost small danger-text",
                                            onclick: move |_| crate::group_leave_now(ui, gid_leave.clone(), gname_leave.clone()),
                                            "{t(lang, \"Rời nhóm\", \"Leave group\")}"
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

// ---------------------------------------------------------------------------
// Tab 2: Lời mời kết bạn (Đã nhận · Đã gửi · Gợi ý)
// ---------------------------------------------------------------------------

#[component]
fn FriendRequestsView(ui: Ui) -> Element {
    let lang = ui.lang();
    let loading = *ui.reqs_loading.read();
    let incoming_all = ui.incoming_reqs.read().clone();
    let incoming: Vec<api::FriendRequest> = incoming_all
        .iter()
        .filter(|r| r.incoming)
        .cloned()
        .collect();
    let suggestions: Vec<api::FriendRequest> = incoming_all
        .iter()
        .filter(|r| !r.incoming)
        .cloned()
        .collect();
    let sent = ui.sent_reqs.read().clone();

    rsx! {
        header { class: "contacts-head",
            div { class: "contacts-head-left",
                Icon { name: "user-plus".to_string(), size: 18 }
                div {
                    h2 { "{t(lang, \"Lời mời kết bạn\", \"Friend requests\")}" }
                    span { class: "muted tiny",
                        "{incoming.len()} {t(lang, \"đã nhận\", \"received\")} · {sent.len()} {t(lang, \"đã gửi\", \"sent\")}"
                    }
                }
            }
            button {
                class: "btn ghost small",
                disabled: loading,
                onclick: move |_| crate::load_friend_requests_now(ui),
                Icon { name: "refresh".to_string(), size: 14 }
                if loading { "{t(lang, \"Đang tải…\", \"Loading…\")}" } else { "{t(lang, \"Làm mới\", \"Refresh\")}" }
            }
        }
        div { class: "contacts-body",
            // --- 1. Lời mời đã nhận ---
            div { class: "req-section",
                h3 { class: "req-sec-title", "{t(lang, \"Lời mời đã nhận\", \"Received requests\")} ({incoming.len()})" }
                if incoming.is_empty() {
                    div { class: "req-empty muted tiny",
                        if loading {
                            "{t(lang, \"Đang kiểm tra lời mời…\", \"Checking friend requests…\")}"
                        } else {
                            "{t(lang, \"Không có lời mời kết bạn nào đang chờ\", \"No pending friend requests\")}"
                        }
                    }
                } else {
                    div { class: "req-cards",
                        for r in incoming {
                            {
                                let uid_acc = r.uid.clone();
                                let name_acc = r.name.clone();
                                let uid_rej = r.uid.clone();
                                let when = thread_time(r.ts);
                                rsx! {
                                    div { key: "in-{r.uid}", class: "req-card",
                                        div { class: "req-card-head",
                                            Avatar {
                                                src: r.avatar.clone(),
                                                name: r.name.clone(),
                                                size: 46,
                                                group: false,
                                                oa: false,
                                            }
                                            div { class: "contact-meta",
                                                div { class: "contact-name", "{r.name}" }
                                                if !when.is_empty() {
                                                    div { class: "contact-sub", "{when}" }
                                                }
                                            }
                                        }
                                        if !r.msg.trim().is_empty() {
                                            div { class: "req-msg", "{r.msg}" }
                                        }
                                        div { class: "req-actions",
                                            button {
                                                class: "btn ghost small",
                                                onclick: move |_| crate::reject_friend_now(ui, uid_rej.clone()),
                                                "{t(lang, \"Từ chối\", \"Decline\")}"
                                            }
                                            button {
                                                class: "btn primary small",
                                                onclick: move |_| crate::accept_friend_now(ui, uid_acc.clone(), name_acc.clone()),
                                                "{t(lang, \"Đồng ý\", \"Accept\")}"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // --- 2. Lời mời đã gửi ---
            div { class: "req-section",
                h3 { class: "req-sec-title", "{t(lang, \"Lời mời đã gửi\", \"Sent requests\")} ({sent.len()})" }
                if sent.is_empty() {
                    div { class: "req-empty muted tiny", "{t(lang, \"Bạn chưa có lời mời kết bạn nào đang chờ phản hồi\", \"You have no pending sent requests\")}" }
                } else {
                    div { class: "req-cards",
                        for r in sent {
                            {
                                let uid_undo = r.uid.clone();
                                let when = thread_time(r.ts);
                                rsx! {
                                    div { key: "out-{r.uid}", class: "req-card",
                                        div { class: "req-card-head",
                                            Avatar {
                                                src: r.avatar.clone(),
                                                name: r.name.clone(),
                                                size: 46,
                                                group: false,
                                                oa: false,
                                            }
                                            div { class: "contact-meta",
                                                div { class: "contact-name", "{r.name}" }
                                                div { class: "contact-sub",
                                                    if when.is_empty() {
                                                        "{t(lang, \"Đã gửi lời mời\", \"Request sent\")}"
                                                    } else {
                                                        "{t(lang, \"Đã gửi\", \"Sent\")} · {when}"
                                                    }
                                                }
                                            }
                                        }
                                        if !r.msg.trim().is_empty() {
                                            div { class: "req-msg", "{r.msg}" }
                                        }
                                        div { class: "req-actions",
                                            button {
                                                class: "btn ghost small",
                                                onclick: move |_| crate::undo_friend_req_now(ui, uid_undo.clone()),
                                                "{t(lang, \"Thu hồi lời mời\", \"Withdraw request\")}"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // --- 3. Gợi ý kết bạn ---
            if !suggestions.is_empty() {
                div { class: "req-section",
                    h3 { class: "req-sec-title", "{t(lang, \"Có thể bạn quen\", \"People you may know\")} ({suggestions.len()})" }
                    div { class: "req-cards",
                        for r in suggestions.into_iter().take(12) {
                            {
                                let uid_add = r.uid.clone();
                                let name_add = r.name.clone();
                                rsx! {
                                    div { key: "sg-{r.uid}", class: "req-card",
                                        div { class: "req-card-head",
                                            Avatar {
                                                src: r.avatar.clone(),
                                                name: r.name.clone(),
                                                size: 44,
                                                group: false,
                                                oa: false,
                                            }
                                            div { class: "contact-meta",
                                                div { class: "contact-name", "{r.name}" }
                                                div { class: "contact-sub", "{t(lang, \"Gợi ý kết bạn\", \"Friend suggestion\")}" }
                                            }
                                        }
                                        div { class: "req-actions",
                                            button {
                                                class: "btn primary small",
                                                onclick: move |_| {
                                                    crate::send_friend_req_now(
                                                        ui,
                                                        uid_add.clone(),
                                                        name_add.clone(),
                                                        t(ui.lang(), "Xin chào, mình muốn kết bạn!", "Hi, I'd like to connect!").to_string(),
                                                    );
                                                },
                                                "{t(lang, \"Kết bạn\", \"Add friend\")}"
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

// ---------------------------------------------------------------------------
// Tab 3: Tìm kiếm bằng số điện thoại & Gửi lời mời kết bạn
// ---------------------------------------------------------------------------

#[component]
fn AddFriendByPhoneView(ui: Ui) -> Element {
    let lang = ui.lang();
    let mut phone = use_signal(String::new);
    let mut greeting = use_signal(|| {
        t(
            ui.lang(),
            "Xin chào, mình muốn kết bạn với bạn!",
            "Hi, I'd like to add you as a friend!",
        )
        .to_string()
    });
    let mut searching = use_signal(|| false);
    let mut found = use_signal(|| Option::<api::UserProfileDetail>::None);
    let mut err_msg = use_signal(String::new);

    let mut do_search = move || {
        let p = phone.read().trim().to_string();
        if p.is_empty() {
            return;
        }
        searching.set(true);
        err_msg.set(String::new());
        found.set(None);
        spawn(async move {
            match api::find_user_by_phone(&p).await {
                Ok(u) => found.set(Some(u)),
                Err(e) => err_msg.set(e),
            }
            searching.set(false);
        });
    };

    rsx! {
        header { class: "contacts-head",
            div { class: "contacts-head-left",
                Icon { name: "search".to_string(), size: 18 }
                div {
                    h2 { "{t(lang, \"Tìm & Thêm bạn bằng số điện thoại\", \"Find & Add friend by phone number\")}" }
                    span { class: "muted tiny", {t(lang, "Nhập số điện thoại Việt Nam (vd: 09xxxxxxxx)", "Enter phone number (e.g. 09xxxxxxxx)")} }
                }
            }
        }
        div { class: "contacts-body add-friend-body",
            div { class: "add-friend-box",
                div { class: "row",
                    input {
                        class: "input",
                        placeholder: "{t(lang, \"Nhập số điện thoại…\", \"Enter phone number…\")}",
                        value: "{phone}",
                        oninput: move |e| phone.set(e.value()),
                        onkeydown: move |e| {
                            if e.key() == Key::Enter {
                                do_search();
                            }
                        },
                    }
                    button {
                        class: "btn primary",
                        disabled: *searching.read(),
                        onclick: move |_| do_search(),
                        if *searching.read() { "{t(lang, \"Đang tìm…\", \"Searching…\")}" } else { "{t(lang, \"Tìm kiếm\", \"Search\")}" }
                    }
                }
                if !err_msg.read().is_empty() {
                    div { class: "err-banner", "{err_msg}" }
                }
                if let Some(u) = found.read().clone() {
                    div { class: "found-user-card",
                        div { class: "found-user-top",
                            Avatar {
                                src: u.avatar.clone(),
                                name: u.name.clone(),
                                size: 58,
                                group: false,
                                oa: u.oa,
                            }
                            div { class: "contact-meta",
                                div { class: "contact-name", style: "font-size:15px", "{u.name}" }
                                div { class: "contact-sub",
                                    if u.gender == 1 { "{t(lang, \"Nữ\", \"Female\")}" } else { "{t(lang, \"Nam\", \"Male\")}" }
                                    if !u.sdob.is_empty() { " · {u.sdob}" }
                                }
                            }
                        }
                        if u.is_friend {
                            div { class: "req-actions",
                                button {
                                    class: "btn primary",
                                    onclick: move |_| crate::open_direct_chat(ui, u.uid.clone()),
                                    "{t(lang, \"Nhắn tin ngay\", \"Message now\")}"
                                }
                            }
                        } else {
                            input {
                                class: "input",
                                placeholder: "{t(lang, \"Lời chào kết bạn…\", \"Greeting message…\")}",
                                value: "{greeting}",
                                oninput: move |e| greeting.set(e.value()),
                            }
                            div { class: "req-actions",
                                button {
                                    class: "btn ghost",
                                    onclick: {
                                        let uid = u.uid.clone();
                                        move |_| crate::open_direct_chat(ui, uid.clone())
                                    },
                                    "{t(lang, \"Nhắn tin\", \"Message\")}"
                                }
                                button {
                                    class: "btn primary",
                                    onclick: {
                                        let uid = u.uid.clone();
                                        let uname = u.name.clone();
                                        move |_| {
                                            crate::send_friend_req_now(
                                                ui,
                                                uid.clone(),
                                                uname.clone(),
                                                greeting.read().clone(),
                                            );
                                        }
                                    },
                                    "{t(lang, \"Gửi lời mời kết bạn\", \"Send friend request\")}"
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
// Modal Tạo nhóm mới (`/api/group/create/v2`)
// ---------------------------------------------------------------------------

#[component]
pub fn CreateGroupModal(ui: Ui) -> Element {
    let lang = ui.lang();
    let mut gname = use_signal(String::new);
    let mut q = use_signal(String::new);
    let mut picked = use_signal(Vec::<String>::new);
    let mut busy = use_signal(|| false);

    let friends = ui.friends.read().clone();
    let ql = q.read().trim().to_lowercase();
    let rows: Vec<api::FriendItem> = friends
        .into_iter()
        .filter(|f| ql.is_empty() || f.name.to_lowercase().contains(&ql))
        .collect();
    let selected = picked.read().clone();
    let count = selected.len();

    rsx! {
        Modal {
            title: t(lang, "Tạo nhóm trò chuyện mới", "Create new group chat").to_string(),
            on_close: move |_| {
                let mut ui = ui;
                ui.create_group_open.set(false);
            },
            input {
                class: "input",
                placeholder: "{t(lang, \"Nhập tên nhóm (tuỳ chọn)…\", \"Enter group name (optional)…\")}",
                value: "{gname}",
                oninput: move |e| gname.set(e.value()),
            }
            input {
                class: "input",
                placeholder: "{t(lang, \"Tìm bạn bè để thêm vào nhóm…\", \"Search friends to add…\")}",
                value: "{q}",
                oninput: move |e| q.set(e.value()),
            }
            div { class: "forward-list",
                if rows.is_empty() {
                    div { class: "empty-note small", "{t(lang, \"Đang tải danh sách bạn bè…\", \"Loading friends list…\")}" }
                }
                for f in rows {
                    {
                        let is_on = selected.iter().any(|x| x == &f.uid);
                        let uid = f.uid.clone();
                        rsx! {
                            button {
                                key: "cg-{f.uid}",
                                class: if is_on { "forward-row picked" } else { "forward-row" },
                                onclick: move |_| {
                                    let mut cur = picked.read().clone();
                                    if let Some(pos) = cur.iter().position(|x| x == &uid) {
                                        cur.remove(pos);
                                    } else {
                                        cur.push(uid.clone());
                                    }
                                    picked.set(cur);
                                },
                                span { class: if is_on { "fwd-check on" } else { "fwd-check" },
                                    if is_on { Icon { name: "check".to_string(), size: 12 } }
                                }
                                Avatar {
                                    src: f.avatar.clone(),
                                    name: f.name.clone(),
                                    size: 34,
                                    group: false,
                                    oa: false,
                                }
                                div { class: "file-meta",
                                    div { class: "file-name", "{f.name}" }
                                }
                            }
                        }
                    }
                }
            }
            div { class: "modal-actions forward-foot",
                span { class: "muted tiny",
                    "{t(lang, \"Đã chọn\", \"Selected\")} {count} {t(lang, \"thành viên (tối thiểu 2)\", \"members (minimum 2)\")}"
                }
                button {
                    class: "btn primary",
                    disabled: count < 2 || *busy.read(),
                    onclick: move |_| {
                        busy.set(true);
                        let name = gname.read().clone();
                        let members = picked.read().clone();
                        spawn(async move {
                            match api::create_group(&name, &members).await {
                                Ok(gid) => {
                                    let mut ui = ui;
                                    ui.create_group_open.set(false);
                                    crate::toast(ui, t(ui.lang(), "Đã tạo nhóm mới", "New group created"), false);
                                    crate::load_threads(ui).await;
                                    if !gid.is_empty() {
                                        crate::open_direct_chat(ui, gid);
                                    }
                                }
                                Err(e) => crate::toast(ui, e, true),
                            }
                            busy.set(false);
                        });
                    },
                    if *busy.read() { "{t(lang, \"Đang tạo…\", \"Creating…\")}" } else { "{t(lang, \"Tạo nhóm\", \"Create group\")}" }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Modal Thêm thành viên vào nhóm đang mở (`/api/group/invite/v2`)
// ---------------------------------------------------------------------------

#[component]
pub fn InviteMembersModal(ui: Ui) -> Element {
    let lang = ui.lang();
    let mut q = use_signal(String::new);
    let mut picked = use_signal(Vec::<String>::new);
    let mut busy = use_signal(|| false);

    let existing: std::collections::HashSet<String> = ui
        .group_info
        .read()
        .members
        .iter()
        .map(|m| m.uid.clone())
        .collect();
    let ql = q.read().trim().to_lowercase();
    let rows: Vec<api::FriendItem> = ui
        .friends
        .read()
        .iter()
        .filter(|f| !existing.contains(&f.uid))
        .filter(|f| ql.is_empty() || f.name.to_lowercase().contains(&ql))
        .cloned()
        .collect();
    let selected = picked.read().clone();
    let count = selected.len();

    rsx! {
        Modal {
            title: t(lang, "Thêm thành viên vào nhóm", "Add members to group").to_string(),
            on_close: move |_| {
                let mut ui = ui;
                ui.invite_group_open.set(false);
            },
            input {
                class: "input",
                placeholder: "{t(lang, \"Tìm bạn bè để mời…\", \"Search friends to invite…\")}",
                value: "{q}",
                oninput: move |e| q.set(e.value()),
            }
            div { class: "forward-list",
                if rows.is_empty() {
                    div { class: "empty-note small", "{t(lang, \"Không còn bạn bè nào ngoài nhóm\", \"No other friends outside this group\")}" }
                }
                for f in rows {
                    {
                        let is_on = selected.iter().any(|x| x == &f.uid);
                        let uid = f.uid.clone();
                        rsx! {
                            button {
                                key: "inv-{f.uid}",
                                class: if is_on { "forward-row picked" } else { "forward-row" },
                                onclick: move |_| {
                                    let mut cur = picked.read().clone();
                                    if let Some(pos) = cur.iter().position(|x| x == &uid) {
                                        cur.remove(pos);
                                    } else {
                                        cur.push(uid.clone());
                                    }
                                    picked.set(cur);
                                },
                                span { class: if is_on { "fwd-check on" } else { "fwd-check" },
                                    if is_on { Icon { name: "check".to_string(), size: 12 } }
                                }
                                Avatar {
                                    src: f.avatar.clone(),
                                    name: f.name.clone(),
                                    size: 34,
                                    group: false,
                                    oa: false,
                                }
                                div { class: "file-meta",
                                    div { class: "file-name", "{f.name}" }
                                }
                            }
                        }
                    }
                }
            }
            div { class: "modal-actions forward-foot",
                span { class: "muted tiny", "{t(lang, \"Đã chọn\", \"Selected\")} {count} {t(lang, \"người\", \"people\")}" }
                button {
                    class: "btn primary",
                    disabled: count == 0 || *busy.read(),
                    onclick: move |_| {
                        let Some(gid) = ui.active.read().clone() else {
                            return;
                        };
                        busy.set(true);
                        let members = picked.read().clone();
                        spawn(async move {
                            match api::group_invite_members(&gid, &members).await {
                                Ok(()) => {
                                    let mut ui = ui;
                                    ui.invite_group_open.set(false);
                                    crate::toast(ui, t(ui.lang(), "Đã thêm thành viên vào nhóm", "Added members to group"), false);
                                    crate::load_info_now(ui);
                                }
                                Err(e) => crate::toast(ui, e, true),
                            }
                            busy.set(false);
                        });
                    },
                    if *busy.read() { "{t(lang, \"Đang mời…\", \"Inviting…\")}" } else { "{t(lang, \"Thêm vào nhóm\", \"Add to group\")}" }
                }
            }
        }
    }
}
