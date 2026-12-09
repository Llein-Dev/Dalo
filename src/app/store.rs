//! `AppStore` — thực thể trạng thái trung tâm của Zalux trên GPUI.
//!
//! Chứa 100% trường trạng thái tương đương `struct Ui` bản Dioxus v1.0.0,
//! cộng với các hàm thuần thao tác dữ liệu (dedupe, trim, tìm kiếm, dựng
//! gallery lightbox, thống kê unread, quản lý toast).

use std::collections::{HashMap, HashSet};

use gpui::{Context, EventEmitter};
use serde_json::Value;

use crate::api;
use crate::app::types::*;
use crate::i18n::Lang;
use crate::system;
use crate::system::window_state::ShellSettings;

pub const MSG_WINDOW_MAX: usize = 200;
pub const MSG_WINDOW_KEEP: usize = 160;

pub struct AppStore {
    // --- Đăng nhập / Phiên ---
    pub logged_in: bool,
    pub account: String,
    pub my_uid: String,
    pub qr_image: Option<String>,
    pub qr_msg: String,
    pub qr_err: bool,
    pub qr_busy: bool,
    pub qr_name: String,
    pub qr_avatar: String,

    // --- Hội thoại & Tin nhắn ---
    pub threads: Vec<api::Thread>,
    pub active: Option<String>,
    pub messages: Vec<api::Message>,
    pub loading_threads: bool,
    pub loading_chat: bool,
    pub chat_seq: u64,
    pub has_older: bool,
    pub has_newer: bool,
    pub load_older_busy: bool,

    // --- Tìm kiếm, Bộ lọc, Nhãn, Ẩn hội thoại ---
    pub search: String,
    pub search_open: bool,
    pub search_scope: usize,
    pub search_msg_filter: Option<&'static str>,
    pub recent_searches: Vec<String>,
    pub only_unread: bool,
    pub only_groups: bool,
    pub stranger_filter: bool,
    pub label_filter: Option<i64>,
    pub label_manager_open: bool,
    pub conv_labels: Vec<api::ConvLabel>,
    pub thread_menu: Option<(String, f64, f64)>,
    pub thread_mute_sub: bool,
    pub side_ctx: Option<SideCtxMenu>,
    pub add_to_group_for: Option<String>,
    pub confirm_thread_act: Option<(String, String, String)>,
    pub hide_conv_for: Option<(String, String)>,
    pub unlocked_hidden: HashSet<String>,

    // --- Soạn tin & Đính kèm ---
    pub draft: String,
    pub pending_attachments: Vec<PendingAttachment>,
    pub composer_fmt_open: bool,
    pub composer_fmt: ComposerFmt,
    pub rich_styles_json: Option<Value>,
    pub typing_until: u64,

    // --- Panel Thông tin & Popup Nhóm/Người ---
    pub show_info: bool,
    pub group_popup_open: bool,
    pub group_popup_settings: bool,
    pub group_popup_members: bool,
    pub group_call_invite_open: bool,
    pub group_call_pick_open: bool,
    pub poll_detail_edit: bool,
    pub info_tab: usize,
    pub media: api::Media,
    pub group_info: api::GroupInfo,
    pub group_info_cache: HashMap<String, api::GroupInfo>,
    pub group_name_draft: String,
    pub pinned: Vec<api::PinnedItem>,
    pub pinned_hidden: bool,
    pub reminders: Vec<api::Reminder>,
    pub reminder_title: String,
    pub reminder_delay_mins: i64,
    pub todos: Vec<api::TodoItem>,
    pub todo_draft: String,
    pub todo_loading: bool,
    pub heart_bursts: Vec<(u64, String, String)>,
    pub burst_seq: u64,
    pub react_more_open: bool,
    pub alias: String,

    // --- Toast ---
    pub toast: String,
    pub toast_error: bool,
    pub toast_seq: u64,

    // --- Picker: Sticker / Emoji / GIF ---
    pub sticker_open: bool,
    pub pick_tab: usize,
    pub sticker_kw: String,
    pub sticker_hits: Vec<api::StickerHit>,
    pub sticker_packs: Vec<api::StickerPack>,
    pub sticker_store_packs: Vec<api::StickerPack>,
    pub saved_packs: Vec<api::StickerPack>,
    pub owned_packs: Vec<i64>,
    pub sticker_pack_hits: HashMap<i64, Vec<api::StickerHit>>,
    pub sticker_pack_loading: Vec<i64>,
    pub sticker_preview_pack: Option<i64>,
    pub sticker_preview_detail: Option<api::StickerPack>,
    pub sticker_cat: i64,
    pub sticker_loading: bool,
    pub sticker_recent: Vec<api::RecentSticker>,
    pub sticker_search_gen: u64,
    pub sticker_searching: bool,
    pub sticker_search_err: String,
    pub gif_items: Vec<api::GifItem>,
    pub gif_loading: bool,
    pub gif_err: String,
    pub gif_search_gen: u64,
    pub pick_big: bool,
    pub pick_store_view: bool,
    pub pick_store_tab: usize,
    pub pick_pack_view: Option<i64>,
    pub pick_pack_from_store: bool,

    // --- Tương tác tin nhắn, Modal & Đồng bộ ---
    pub react_for: Option<usize>,
    pub hovered_msg_idx: Option<usize>,
    pub hovered_msg_gen: u64,
    pub forward_for: Option<usize>,
    pub forward_search: String,
    pub reply_to: Option<api::Message>,
    pub logout_confirm: bool,
    pub logout_wipe: bool,
    pub settings_open: bool,
    pub sync_open: bool,
    pub storage_modal_open: bool,
    /// Mở modal Quản lý tương tác (`Some(0)` = Bạn bè, `Some(1)` = Nhóm).
    pub contact_manager_open: Option<usize>,
    pub sync_msg: String,
    pub sync_progress: SyncProgress,
    pub chat_menu: bool,
    pub pinned_index: usize,
    pub call_state: Option<CallUi>,
    pub group_call: Option<GroupUi>,
    pub emoji_entries: Vec<api::EmojiEntry>,
    pub lightbox: Option<LightboxState>,
    pub media_rot: HashMap<String, u32>,
    pub scroll_seq: u64,

    // --- Layout & Popover ---
    pub msg_menu: Option<(usize, f64, f64)>,
    pub menu_more: bool,
    pub viewport: (f64, f64),
    pub at_bottom: bool,
    pub unread_below: usize,
    pub chat_search_open: bool,
    pub chat_search_q: String,
    pub chat_search_hits: Vec<api::SearchHit>,
    pub chat_search_idx: usize,
    pub uploads: HashMap<String, (i64, i64)>,
    pub react_at: (f64, f64),
    pub quick_react_code: String,
    pub pending_own_reacts: Vec<(String, String, i64)>,
    pub react_detail: Option<usize>,
    pub msg_detail: Option<MsgDetailState>,
    pub flash_ts: i64,
    pub shell_settings: ShellSettings,

    // --- Hồ sơ & Điều hướng Rail/Sidebar ---
    pub me: api::MeProfile,
    pub person_card: Option<api::GroupMember>,
    pub rail_tab: usize,
    pub side_tab: usize,
    pub side_filter_open: bool,
    pub compact_layout: bool,
    pub compact_sidebar_open: bool,
    pub sidebar_drawer_gen: u64,
    pub info_drawer_gen: u64,

    // --- Danh bạ, Lời mời kết bạn, Bình chọn, Thông báo, Tin ẩn ---
    pub contacts_tab: usize,
    pub friends: Vec<api::FriendItem>,
    pub friends_loading: bool,
    pub incoming_reqs: Vec<api::FriendRequest>,
    pub sent_reqs: Vec<api::FriendRequest>,
    pub reqs_loading: bool,
    pub create_group_open: bool,
    pub invite_group_open: bool,
    pub poll_modal_open: bool,
    pub poll_prefill: Option<api::PollInfo>,
    pub poll_copy_detail: String,
    pub reminder_detail: Option<ReminderDetailState>,
    pub poll_detail_modal: Option<api::PollModalState>,
    pub poll_rev: u64,
    pub poll_cache: HashMap<i64, api::PollInfo>,
    pub hidden_msgs_cache: Vec<api::HiddenMsgItem>,
    pub recalled_msgs: Vec<api::HiddenMsgItem>,
    pub recalled_total: usize,
    pub recalled_has_more: bool,
    pub recalled_loading: bool,
    pub reveal_hidden_msgs: bool,
    pub notifications: Vec<api::NotificationItem>,
    pub notifs_loading: bool,
    pub notifs_seen_ts: i64,
    pub notifs_read_ids: HashSet<String>,
    pub notifs_state_loaded: bool,
    pub saved_files: HashMap<String, String>,
    pub downloading_files: HashSet<String>,
    pub select_mode: bool,
    pub selected_msgs: Vec<usize>,
    pub forward_batch: Option<Vec<usize>>,
    pub msg_preview_modal: Option<MsgPreviewModalState>,

    // --- Trạng thái phát âm thanh Voice & Trình xem hồ sơ ---
    pub playing_voice_url: Option<String>,
    pub profile_modal_open: bool,
    pub global_msg_search_hits: Vec<(String, api::Message)>,
    pub global_msg_search_limit: usize,
    pub media_cache_rev: u64,
}

impl EventEmitter<AppEvent> for AppStore {}

impl AppStore {
    pub fn new() -> Self {
        let dir = system::window_state::shell_data_dir();
        let settings = system::window_state::load_shell_settings(&dir);
        let quick_react_code = if !settings.quick_react_default.is_empty() {
            settings.quick_react_default.clone()
        } else {
            settings
                .quick_react_bar
                .first()
                .cloned()
                .unwrap_or_else(|| "/-heart".to_string())
        };
        let saved_packs = api::saved_packs();
        let sticker_recent = api::recent_stickers();
        let labels = api::cached_labels();
        Self {
            logged_in: false,
            account: String::new(),
            my_uid: String::new(),
            qr_image: None,
            qr_msg: String::new(),
            qr_err: false,
            qr_busy: false,
            qr_name: String::new(),
            qr_avatar: String::new(),
            threads: Vec::new(),
            active: None,
            messages: Vec::new(),
            loading_threads: false,
            loading_chat: false,
            chat_seq: 0,
            has_older: true,
            has_newer: false,
            load_older_busy: false,
            search: String::new(),
            search_open: false,
            search_scope: 0,
            search_msg_filter: None,
            recent_searches: Vec::new(),
            only_unread: false,
            only_groups: false,
            stranger_filter: false,
            label_filter: None,
            label_manager_open: false,
            conv_labels: labels.labels,
            thread_menu: None,
            thread_mute_sub: false,
            side_ctx: None,
            add_to_group_for: None,
            confirm_thread_act: None,
            hide_conv_for: None,
            unlocked_hidden: HashSet::new(),
            draft: String::new(),
            pending_attachments: Vec::new(),
            composer_fmt_open: false,
            composer_fmt: ComposerFmt::default(),
            rich_styles_json: None,
            typing_until: 0,
            show_info: false,
            group_popup_open: false,
            group_popup_settings: false,
            group_popup_members: false,
            group_call_invite_open: false,
            group_call_pick_open: false,
            poll_detail_edit: false,
            info_tab: 0,
            media: api::Media::default(),
            group_info: api::GroupInfo::default(),
            group_info_cache: HashMap::new(),
            group_name_draft: String::new(),
            pinned: Vec::new(),
            pinned_hidden: false,
            reminders: Vec::new(),
            reminder_title: String::new(),
            reminder_delay_mins: 15,
            todos: Vec::new(),
            todo_draft: String::new(),
            todo_loading: false,
            heart_bursts: Vec::new(),
            burst_seq: 0,
            react_more_open: false,
            alias: String::new(),
            toast: String::new(),
            toast_error: false,
            toast_seq: 0,
            sticker_open: false,
            pick_tab: 0,
            sticker_kw: String::new(),
            sticker_hits: Vec::new(),
            sticker_packs: saved_packs.clone(),
            sticker_store_packs: Vec::new(),
            saved_packs,
            owned_packs: Vec::new(),
            sticker_pack_hits: HashMap::new(),
            sticker_pack_loading: Vec::new(),
            sticker_preview_pack: None,
            sticker_preview_detail: None,
            sticker_cat: 0,
            sticker_loading: false,
            sticker_recent,
            sticker_search_gen: 0,
            sticker_searching: false,
            sticker_search_err: String::new(),
            gif_items: Vec::new(),
            gif_loading: false,
            gif_err: String::new(),
            gif_search_gen: 0,
            pick_big: false,
            pick_store_view: false,
            pick_store_tab: 0,
            pick_pack_view: None,
            pick_pack_from_store: false,
            react_for: None,
            hovered_msg_idx: None,
            hovered_msg_gen: 0,
            forward_for: None,
            forward_search: String::new(),
            reply_to: None,
            logout_confirm: false,
            logout_wipe: false,
            settings_open: false,
            sync_open: false,
            storage_modal_open: false,
            contact_manager_open: None,
            sync_msg: String::new(),
            sync_progress: SyncProgress::default(),
            chat_menu: false,
            pinned_index: 0,
            call_state: None,
            group_call: None,
            emoji_entries: Vec::new(),
            lightbox: None,
            media_rot: HashMap::new(),
            scroll_seq: 0,
            msg_menu: None,
            menu_more: false,
            viewport: (1180.0, 780.0),
            at_bottom: true,
            unread_below: 0,
            chat_search_open: false,
            chat_search_q: String::new(),
            chat_search_hits: Vec::new(),
            chat_search_idx: 0,
            uploads: HashMap::new(),
            react_at: (0.0, 0.0),
            quick_react_code,
            pending_own_reacts: Vec::new(),
            react_detail: None,
            msg_detail: None,
            flash_ts: 0,
            shell_settings: settings,
            me: api::MeProfile::default(),
            person_card: None,
            rail_tab: 0,
            side_tab: 0,
            side_filter_open: false,
            compact_layout: false,
            compact_sidebar_open: false,
            sidebar_drawer_gen: 0,
            info_drawer_gen: 0,
            contacts_tab: 0,
            friends: Vec::new(),
            friends_loading: false,
            incoming_reqs: Vec::new(),
            sent_reqs: Vec::new(),
            reqs_loading: false,
            create_group_open: false,
            invite_group_open: false,
            poll_modal_open: false,
            poll_prefill: None,
            poll_copy_detail: String::new(),
            reminder_detail: None,
            poll_detail_modal: None,
            poll_rev: 0,
            poll_cache: HashMap::new(),
            hidden_msgs_cache: Vec::new(),
            recalled_msgs: Vec::new(),
            recalled_total: 0,
            recalled_has_more: false,
            recalled_loading: false,
            reveal_hidden_msgs: false,
            notifications: Vec::new(),
            notifs_loading: false,
            notifs_seen_ts: 0,
            notifs_read_ids: HashSet::new(),
            notifs_state_loaded: false,
            saved_files: HashMap::new(),
            downloading_files: HashSet::new(),
            select_mode: false,
            selected_msgs: Vec::new(),
            forward_batch: None,
            msg_preview_modal: None,
            playing_voice_url: None,
            profile_modal_open: false,
            global_msg_search_hits: Vec::new(),
            global_msg_search_limit: 20,
            media_cache_rev: 0,
        }
    }

    pub fn lang(&self) -> Lang {
        Lang::from_code(&self.shell_settings.lang)
    }

    pub fn active_thread(&self) -> Option<&api::Thread> {
        let tid = self.active.as_deref()?;
        self.threads.iter().find(|t| t.id == tid)
    }

    pub fn unread_total(&self) -> i64 {
        self.threads
            .iter()
            .filter(|t| !t.muted && !t.hidden)
            .map(|t| t.unread.max(0))
            .sum()
    }

    pub fn has_hidden_unread(&self) -> bool {
        self.threads.iter().any(|t| t.hidden && t.unread > 0)
    }

    pub fn hidden_pin_count(&self) -> usize {
        self.threads
            .iter()
            .filter(|t| t.hidden && t.pin_protected)
            .count()
    }

    /// Nguồn chân lý duy nhất xác định 1 thông báo có đang ở trạng thái **chưa xem** hay không
    /// (dùng chung cho cả số đếm badge chuông lẫn màu nền/chữ thẻ thông báo).
    pub fn is_notif_unread(&self, n: &api::NotificationItem) -> bool {
        if self.notifs_read_ids.contains(&n.id) {
            return false;
        }
        if n.kind == "unread" {
            let still_unread = self
                .threads
                .iter()
                .find(|t| t.id == n.thread_id)
                .is_some_and(|t| t.unread > 0);
            if !still_unread {
                return false;
            }
            return self.notifs_seen_ts == 0 || n.ts > self.notifs_seen_ts;
        }
        if self.notifs_seen_ts > 0 {
            n.ts > self.notifs_seen_ts
        } else {
            n.kind == "friend_req" || n.missed || n.kind == "missed_call"
        }
    }

    pub fn unread_notifications_count(&self) -> usize {
        self.notifications
            .iter()
            .filter(|n| self.is_notif_unread(n))
            .count()
    }

    /// Đánh dấu toàn bộ thông báo hiện tại đã xem và lưu bền vững xuống SQLite theo tài khoản.
    pub fn mark_all_notifs_read(&mut self) {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let max_ts = self.notifications.iter().map(|n| n.ts).max().unwrap_or(0);
        self.notifs_seen_ts = now_ms.max(max_ts);
        for n in &self.notifications {
            if n.kind != "unread" {
                self.notifs_read_ids.insert(n.id.clone());
            }
        }
        self.notifs_state_loaded = true;
        api::save_notif_read_state(self.notifs_seen_ts, &self.notifs_read_ids);
    }

    /// Đánh dấu 1 thông báo cụ thể đã xem (lưu bền vững xuống SQLite).
    pub fn mark_notif_read(&mut self, notif_id: &str) {
        if notif_id.is_empty() {
            return;
        }
        if self.notifs_read_ids.insert(notif_id.to_string()) {
            api::save_notif_read_state(self.notifs_seen_ts, &self.notifs_read_ids);
        }
    }

    /// Đồng bộ trạng thái đã xem khi người dùng mở/đọc hội thoại `tid` ở tab Tin nhắn:
    /// tự động đánh dấu đã xem mọi thông báo gắn với `tid` (tin chưa đọc, nhắc tên, cuộc gọi nhỡ…).
    pub fn mark_thread_notifs_read(&mut self, tid: &str) -> bool {
        if tid.is_empty() {
            return false;
        }
        let mut changed = false;
        for n in &self.notifications {
            if n.thread_id == tid
                && n.kind != "unread"
                && self.notifs_read_ids.insert(n.id.clone())
            {
                changed = true;
            }
        }
        if changed {
            api::save_notif_read_state(self.notifs_seen_ts, &self.notifs_read_ids);
        }
        changed
    }

    pub fn sync_unread_badge(&self) {
        system::SystemManager::set_unread(self.unread_total());
    }

    pub fn downloaded_packs(&self) -> Vec<api::StickerPack> {
        api::merge_packs(
            &self.saved_packs,
            &self.owned_packs,
            &self.sticker_store_packs,
        )
    }

    pub fn resolve_cloud_id(&self) -> Option<String> {
        if let Some(id) = api::send2me_id().filter(|s| !s.is_empty()) {
            return Some(id);
        }
        if let Some(t) = self.threads.iter().find(|t| t.cloud) {
            return Some(t.id.clone());
        }
        None
    }

    pub fn close_popovers(&mut self) {
        self.msg_menu = None;
        self.menu_more = false;
        self.thread_menu = None;
        self.thread_mute_sub = false;
        self.side_ctx = None;
        self.chat_menu = false;
        self.react_for = None;
        self.react_more_open = false;
        self.side_filter_open = false;
    }

    pub fn close_overlay_modals(&mut self) {
        self.close_popovers();
        self.sticker_open = false;
        self.lightbox = None;
        self.forward_for = None;
        self.forward_batch = None;
        self.react_detail = None;
        self.msg_detail = None;
        self.person_card = None;
        self.group_popup_open = false;
        self.group_popup_settings = false;
        self.group_popup_members = false;
        self.group_call_invite_open = false;
        self.group_call_pick_open = false;
        self.create_group_open = false;
        self.invite_group_open = false;
        self.poll_modal_open = false;
        self.poll_detail_modal = None;
        self.reminder_detail = None;
        self.sticker_preview_pack = None;
        self.add_to_group_for = None;
        self.confirm_thread_act = None;
        self.hide_conv_for = None;
        self.msg_preview_modal = None;
        self.settings_open = false;
        self.sync_open = false;
        self.storage_modal_open = false;
        self.contact_manager_open = None;
        self.logout_confirm = false;
        self.profile_modal_open = false;
    }

    pub fn show_toast(&mut self, msg: impl Into<String>, error: bool, cx: &mut Context<Self>) {
        self.toast = msg.into();
        self.toast_error = error;
        self.toast_seq = self.toast_seq.wrapping_add(1);
        let started = self.toast_seq;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(3200))
                .await;
            let _ = this.update(cx, |store, cx| {
                if store.toast_seq == started {
                    store.toast.clear();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn emit_incoming_call_window(&mut self, cx: &mut Context<Self>) {
        let popup = if let Some(c) = self.call_state.as_ref().filter(|c| c.state == "incoming") {
            let quick_replies = if self.shell_settings.quick_reply_enabled {
                self.shell_settings.quick_replies.clone()
            } else {
                Vec::new()
            };
            Some(IncomingPopupState {
                call_id: c.call_id.to_string(),
                peer_uid: c.peer_uid.clone(),
                name: c.name.clone(),
                avatar: c.avatar.clone(),
                video: c.video,
                is_group: false,
                quick_replies,
            })
        } else if let Some(g) = self.group_call.as_ref().filter(|g| g.incoming()) {
            let quick_replies = if self.shell_settings.quick_reply_enabled {
                self.shell_settings.quick_replies.clone()
            } else {
                Vec::new()
            };
            Some(IncomingPopupState {
                call_id: g.call_id.clone(),
                peer_uid: g.conv_id.clone(),
                name: g.name.clone(),
                avatar: g.avatar.clone(),
                video: g.video,
                is_group: true,
                quick_replies,
            })
        } else {
            None
        };
        cx.emit(AppEvent::SyncIncomingCallWindow(popup));
    }

    pub fn emit_active_call_window(&mut self, cx: &mut Context<Self>) {
        let snap = if let Some(c) = self
            .call_state
            .as_ref()
            .filter(|c| c.state != "incoming" && c.state != "incoming-ended")
        {
            ActiveCallSnapshot::OneToOne(c.clone())
        } else if let Some(g) = self
            .group_call
            .as_ref()
            .filter(|g| !g.incoming() && g.state != "incoming-ended")
        {
            ActiveCallSnapshot::Group(g.clone())
        } else {
            ActiveCallSnapshot::None
        };
        cx.emit(AppEvent::SyncActiveCallWindow(snap));
    }
}

// ---------------------------------------------------------------------------
// Các hàm thuần xử lý gallery lightbox (port 1:1 từ main.rs)
// ---------------------------------------------------------------------------

pub fn lightbox_item_from_photo(p: &api::MediaPhoto) -> Option<LightboxItem> {
    let is_vid = photo_is_video(&p.kind) || is_video_media_url(&p.url) || is_video_media_url(&p.href);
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

pub fn build_lightbox_gallery(
    photos_desc: &[api::MediaPhoto],
    messages_asc: &[api::Message],
    fallback_item: &LightboxItem,
) -> (Vec<LightboxItem>, usize) {
    let mut items: Vec<LightboxItem> = Vec::new();
    let mut seen = HashSet::<String>::new();
    // Lập bản đồ URL -> (msg_id, cli_id) từ `messages_asc` để gắn mã tin nhắn vào cả ảnh từ gallery.
    let mut url_to_msg: HashMap<String, (String, String)> = HashMap::new();
    for m in messages_asc.iter() {
        let Some(att) = m.attachment.as_ref() else {
            continue;
        };
        if !matches!(att.kind.as_str(), "image" | "gif" | "video") {
            continue;
        }
        let ids = (m.id.clone(), m.cli_id.clone());
        for cand in [&att.url, &att.href, &att.thumb] {
            if !cand.is_empty() {
                url_to_msg.entry(cand.clone()).or_insert_with(|| ids.clone());
            }
        }
    }
    for p in photos_desc.iter().rev() {
        if let Some(mut it) = lightbox_item_from_photo(p) {
            if seen.insert(it.url.clone()) {
                if let Some((mid, cid)) = url_to_msg
                    .get(&it.url)
                    .or_else(|| url_to_msg.get(&it.thumb))
                {
                    it.msg_id = mid.clone();
                    it.cli_id = cid.clone();
                }
                items.push(it);
            }
        }
    }
    for m in messages_asc.iter() {
        let Some(att) = m.attachment.as_ref() else {
            continue;
        };
        if !matches!(att.kind.as_str(), "image" | "gif" | "video") {
            continue;
        }
        let full = if !att.url.is_empty() {
            att.url.clone()
        } else if !att.href.is_empty() {
            att.href.clone()
        } else {
            att.thumb.clone()
        };
        if full.is_empty() || !seen.insert(full.clone()) {
            continue;
        }
        let preview = if !att.thumb.is_empty() {
            att.thumb.clone()
        } else {
            full.clone()
        };
        let mut it = LightboxItem::media(
            full,
            preview,
            att.kind == "video" || is_video_media_url(&att.href),
        );
        it.msg_id = m.id.clone();
        it.cli_id = m.cli_id.clone();
        items.push(it);
    }
    let index = if let Some(pos) = items.iter().position(|it| it.url == fallback_item.url) {
        pos
    } else {
        let mut fb = fallback_item.clone();
        if fb.msg_id.is_empty() && fb.cli_id.is_empty() {
            if let Some((mid, cid)) = url_to_msg
                .get(&fb.url)
                .or_else(|| url_to_msg.get(&fb.thumb))
            {
                fb.msg_id = mid.clone();
                fb.cli_id = cid.clone();
            }
        }
        items.push(fb);
        items.len().saturating_sub(1)
    };
    (items, index)
}
