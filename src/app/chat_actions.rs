//! Toàn bộ hành động nghiệp vụ hội thoại & tin nhắn (GPUI `Entity<AppStore>` + Tokio).
//!
//! Mọi tác vụ I/O / HTTP / SQLite (`api::*`) đều chạy trên Tokio runtime qua
//! `crate::app::spawn_bg`, không bao giờ chặn luồng UI GPUI.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{App, AsyncApp, Context, Entity};
use serde_json::{json, Value};

use crate::api;
use crate::app::store::{AppStore, MSG_WINDOW_KEEP, MSG_WINDOW_MAX};
use crate::app::types::{
    AppEvent, ComposerFmt, LightboxItem, LightboxState, MsgDetailState, MsgPreviewModalState,
    PendingAttachment,
};
use crate::app::{
    copy_image_to_clipboard, copy_to_clipboard, is_image_path, open_local, pick_files_native,
    read_clipboard_media,
    spawn_bg, trim_c_heap_throttled,
};
use crate::{emoji_shortcode, i18n, reaction, system};

/// Số tin gần nhất nạp tức thì khi mở hội thoại (khớp `api::INITIAL_HISTORY_LIMIT` = 35).
pub const INITIAL_CHAT_LIMIT: usize = api::INITIAL_HISTORY_LIMIT as usize;

/// Mốc thời gian Unix hiện tại (milliseconds).
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Hàm thuần: khử trùng tin nhắn, tính độ giàu dữ liệu, tìm vị trí, cloud ID
// ---------------------------------------------------------------------------

pub fn msg_richness(m: &api::Message) -> usize {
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

pub fn merge_duplicate_message(existing: &mut api::Message, incoming: api::Message) {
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

/// Khử trùng tin nhắn theo `id`, `cli_id`, và bộ khớp chính xác `(ts, mine, kind, text)`,
/// luôn giữ bản giàu dữ liệu hơn và bảo vệ các ảnh album gửi chung ms.
pub fn dedupe_messages(list: &mut Vec<api::Message>) {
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

pub fn trim_messages_vec_to_window(list: &mut Vec<api::Message>) -> bool {
    if list.len() > MSG_WINDOW_MAX {
        let drop_n = list.len().saturating_sub(MSG_WINDOW_KEEP);
        list.drain(0..drop_n);
        true
    } else {
        false
    }
}

pub fn find_msg_pos(list: &[api::Message], msg_id: &str, cli_id: &str, ts: i64) -> Option<usize> {
    list.iter().position(|m| {
        (!msg_id.is_empty() && (m.id == msg_id || m.cli_id == msg_id))
            || (!cli_id.is_empty() && (m.id == cli_id || m.cli_id == cli_id))
            || (ts > 0 && (m.ts - ts).abs() < 4000)
    })
}

/// Chỉ nhận thread Cloud / "My Documents" thật hoặc `send2me_id`; không fallback về `my_uid`.
pub fn resolve_cloud_id(store: &AppStore) -> Option<String> {
    store
        .threads
        .iter()
        .find(|t| t.cloud && !t.id.is_empty())
        .map(|t| t.id.clone())
        .or_else(api::send2me_id)
}

pub fn is_weak_preview(s: &str) -> bool {
    matches!(s.trim(), "" | "[Tin nhắn]" | "Tin nhắn mới" | "[Cuộc gọi]")
}

fn file_name_hint(kind_hint: &str, title: &str, url: &str) -> String {
    let t = title.trim();
    if !t.is_empty() {
        return t.to_string();
    }
    let clean_url = url.split(['?', '#']).next().unwrap_or(url);
    if let Some(seg) = clean_url.rsplit('/').next().filter(|s| !s.is_empty()) {
        let decoded = crate::app::percent_decode_path(seg);
        if !decoded.trim().is_empty() && decoded.contains('.') {
            return decoded;
        }
    }
    match kind_hint {
        "image" => "image.jpg".to_string(),
        "video" => "video.mp4".to_string(),
        "gif" => "animation.gif".to_string(),
        "voice" => "voice.aac".to_string(),
        _ => "file.bin".to_string(),
    }
}

fn norm_rot_deg(deg: i64) -> u32 {
    (((deg % 360) + 360) % 360) as u32
}

fn rot_set(map: &mut HashMap<String, u32>, key: &str, deg: u32) {
    if key.is_empty() {
        return;
    }
    let n = norm_rot_deg(deg as i64);
    if n == 0 {
        map.remove(key);
    } else {
        map.insert(key.to_string(), n);
    }
}

fn media_rot_path() -> std::path::PathBuf {
    system::window_state::shell_data_dir().join("media-rot.json")
}

/// Đọc bản đồ góc xoay ảnh đã lưu trên đĩa (thay thế `localStorage` của WebKit).
pub fn load_media_rot_from_disk() -> HashMap<String, u32> {
    std::fs::read_to_string(media_rot_path())
        .ok()
        .and_then(|s| serde_json::from_str::<HashMap<String, u32>>(&s).ok())
        .unwrap_or_default()
}

fn save_media_rot_to_disk(map: HashMap<String, u32>) {
    spawn_bg(async move {
        let path = media_rot_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string(&map) {
            let tmp = format!("{}.tmp", path.display());
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
    });
}

fn msg_at(store: &AppStore, idx: usize) -> Option<api::Message> {
    store.messages.get(idx).cloned()
}

fn build_forward_payload(m: &api::Message) -> (Value, String) {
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
    (payload, msg_type)
}

fn compile_rich_draft(raw: &str, fmt: &ComposerFmt) -> (String, Option<Value>) {
    fmt.compile_for_send(raw)
}

// ---------------------------------------------------------------------------
// Nạp dữ liệu hồ sơ, emoji, danh sách hội thoại & thông báo
// ---------------------------------------------------------------------------

/// Nạp bộ sprite + bảng ánh xạ emoji Zalo (chỉ chạy 1 lần trong phiên).
pub fn load_emoji(store: Entity<AppStore>, cx: &mut App) {
    let already = !store.read(cx).emoji_entries.is_empty() || api::emoji_loaded();
    if already {
        return;
    }
    cx.spawn(async move |cx: &mut AsyncApp| {
        let Ok(pack) = spawn_bg(api::emoji_pack()).await else {
            return;
        };
        store.update(cx, |s, cx| {
            s.emoji_entries = pack.entries;
            cx.notify();
        });
    })
    .detach();
}

/// Nạp profile tài khoản hiện tại (`me-v2`).
pub fn load_me(store: Entity<AppStore>, cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        let Ok(me) = spawn_bg(api::own_profile()).await else {
            return;
        };
        store.update(cx, |s, cx| {
            s.me = me;
            cx.notify();
        });
    })
    .detach();
}

/// Tải danh sách thông báo gần đây (mentions, lời mời kết bạn, nhắc hẹn…).
pub fn load_notifications_now(store: Entity<AppStore>, cx: &mut App) {
    let params = store.update(cx, |s, cx| {
        if s.notifs_loading {
            return None;
        }
        s.notifs_loading = true;
        cx.notify();
        Some((
            s.me.name.clone(),
            s.threads.clone(),
            s.incoming_reqs.clone(),
            !s.notifs_state_loaded,
        ))
    });
    let Some((my_name, threads, incoming_reqs, need_state)) = params else {
        return;
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        let res = spawn_bg(async move {
            let persisted = if need_state {
                Some(
                    tokio::task::spawn_blocking(api::load_notif_read_state)
                        .await
                        .unwrap_or_default(),
                )
            } else {
                None
            };
            let items = api::load_notifications(&my_name, &threads, &incoming_reqs).await;
            (items, persisted)
        })
        .await;
        store.update(cx, |s, cx| {
            if let Ok((items, persisted)) = res {
                if let Some((seen_ts, read_ids)) = persisted {
                    s.notifs_seen_ts = s.notifs_seen_ts.max(seen_ts);
                    s.notifs_read_ids.extend(read_ids);
                    s.notifs_state_loaded = true;
                }
                s.notifications = items;
            }
            s.notifs_loading = false;
            cx.notify();
        });
    })
    .detach();
}

/// Mở khung chat với 1 thread/uid (từ Danh bạ, Hồ sơ bạn bè, hoặc sau khi tạo nhóm).
pub fn open_direct_chat(store: Entity<AppStore>, tid: String, cx: &mut App) {
    if tid.is_empty() {
        return;
    }
    store.update(cx, |s, cx| {
        s.rail_tab = 0;
        s.person_card = None;
        cx.notify();
    });
    select_thread(store, tid, cx);
}

/// Tầng 1 tức thì (< 10ms): dựng danh sách hội thoại + mở hội thoại đầu từ SQLite cục bộ.
pub fn hydrate_threads_local_instant(store: Entity<AppStore>, cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        hydrate_threads_local_instant_async(store, cx).await;
    })
    .detach();
}

pub async fn hydrate_threads_local_instant_async(store: Entity<AppStore>, cx: &mut AsyncApp) {
    let already_has = cx.update(|cx| !store.read(cx).threads.is_empty());
    if already_has {
        return;
    }
    let local = spawn_bg(api::threads_local_instant_async())
        .await
        .unwrap_or_default();
    if local.is_empty() {
        return;
    }
    let first_id = cx.update(|cx| {
        if !store.read(cx).threads.is_empty() {
            return None;
        }
        let first = if store.read(cx).active.is_none() {
            local.iter().find(|t| !t.hidden).map(|t| t.id.clone())
        } else {
            None
        };
        let prewarm_ids: Vec<String> = local.iter().take(6).map(|t| t.id.clone()).collect();
        let labels = api::cached_labels().labels;
        store.update(cx, |s, cx| {
            s.conv_labels = labels;
            s.threads = local;
            s.sync_unread_badge();
            cx.notify();
        });
        api::prewarm_top_threads(prewarm_ids);
        first
    });
    if let Some(fid) = first_id {
        cx.update(|cx| select_thread(store.clone(), fid, cx));
    }
}

/// Nạp danh sách hội thoại đầy đủ từ server + SQLite (bảo toàn `presence` & `last_reaction`).
pub fn load_threads(store: Entity<AppStore>, cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        load_threads_async(store, cx).await;
    })
    .detach();
}

pub async fn load_threads_async(store: Entity<AppStore>, cx: &mut AsyncApp) {
    let busy = cx.update(|cx| store.read(cx).loading_threads);
    if busy {
        return;
    }
    hydrate_threads_local_instant_async(store.clone(), cx).await;
    store.update(cx, |s, cx| {
        s.loading_threads = true;
        // Chỉ phát `cx.notify()` để hiện skeleton khi danh sách còn trống — tránh vẽ lại
        // toàn bộ sidebar thừa mỗi chu kỳ refresh 45s.
        if s.threads.is_empty() {
            cx.notify();
        }
    });
    let res = spawn_bg(api::threads()).await;
    match res {
        Ok(Ok(mut list)) => {
            let (first_to_open, active_1v1, reload_active, presence_uids) = cx.update(|cx| {
                let active = store.read(cx).active.clone();
                let prev_presence: HashMap<String, String> = store
                    .read(cx)
                    .threads
                    .iter()
                    .filter(|t| !t.presence.is_empty())
                    .map(|t| (t.id.clone(), t.presence.clone()))
                    .collect();
                let prev_reactions: HashMap<String, (String, String)> = store
                    .read(cx)
                    .threads
                    .iter()
                    .filter(|t| active.as_deref() != Some(t.id.as_str()))
                    .filter_map(|t| t.last_reaction.clone().map(|r| (t.id.clone(), r)))
                    .collect();
                let prev_last_ts: HashMap<String, i64> = store
                    .read(cx)
                    .threads
                    .iter()
                    .map(|t| (t.id.clone(), t.last_ts))
                    .collect();
                let prev_snapshot: HashMap<String, (String, String, String)> = store
                    .read(cx)
                    .threads
                    .iter()
                    .map(|t| (t.id.clone(), (t.last.clone(), t.name.clone(), t.avatar.clone())))
                    .collect();
                let active_max_msg_ts: i64 = store
                    .read(cx)
                    .messages
                    .iter()
                    .map(|m| m.ts)
                    .max()
                    .unwrap_or(0);
                for t in &mut list {
                    if t.presence.is_empty() {
                        if let Some(p) = prev_presence.get(&t.id) {
                            // Không giữ chấm xanh `"online"` cũ vô thời hạn nếu cache chuẩn đã hết TTL.
                            if p != "online" || api::cached_friend_presence(&t.id).is_some() {
                                t.presence = p.clone();
                            }
                        }
                    }
                    let prev_ts = prev_last_ts.get(&t.id).copied().unwrap_or(0);
                    if let Some((prev_last, prev_name, prev_av)) = prev_snapshot.get(&t.id) {
                        // Chống nháy nội dung / tên / avatar khi refresh định kỳ hoặc sau kết thúc cuộc gọi:
                        // cùng mốc `last_ts` thì không hạ cấp preview chi tiết (tên tệp / caption / cuộc gọi cụ thể)
                        // xuống nhãn chung (`[Tệp]`, `[Ảnh]`, `[Cuộc gọi]`, `[Tin nhắn]`...).
                        fn strip_me(s: &str) -> &str {
                            let t = s.trim();
                            t.strip_prefix("Bạn:")
                                .or_else(|| t.strip_prefix("You:"))
                                .unwrap_or(t)
                                .trim()
                        }
                        fn is_generic(s: &str) -> bool {
                            matches!(
                                strip_me(s),
                                "" | "[Tin nhắn]" | "Tin nhắn mới" | "[Cuộc gọi]" | "[Tệp]" | "[Ảnh]" | "[Hình ảnh]"
                            )
                        }
                        if t.last_ts == prev_ts && !is_generic(prev_last) && is_generic(&t.last) {
                            t.last = prev_last.clone();
                        }
                        let new_name_fallback = t.name.trim().is_empty()
                            || t.name == t.id
                            || t.name.starts_with("Nhóm ")
                            || t.name.starts_with("Người dùng");
                        if new_name_fallback && !prev_name.trim().is_empty() {
                            t.name = prev_name.clone();
                        }
                        if t.avatar.trim().is_empty() && !prev_av.trim().is_empty() {
                            t.avatar = prev_av.clone();
                        }
                    }
                    // Chỉ giữ `last_reaction` chưa xem nếu hội thoại không đang mở và không vừa có tin mới hơn.
                    if active.as_deref() != Some(t.id.as_str()) && t.last_ts <= prev_ts {
                        if let Some(r) = prev_reactions.get(&t.id) {
                            t.last_reaction = Some(r.clone());
                        }
                    }
                    // Nếu hội thoại có tin mới hơn mốc trước đó (vừa sync từ get-last-msgs /
                    // group/history vào SQLite) -> huỷ cache RAM để lần mở tới đọc bản mới nhất.
                    if t.last_ts > prev_ts {
                        api::invalidate_thread_msg_cache(&t.id);
                    }
                }
                let active_exists = active
                    .as_ref()
                    .map(|a| list.iter().any(|t| &t.id == a))
                    .unwrap_or(false);
                let reload_active = active.as_ref().and_then(|aid| {
                    let t = list.iter().find(|t| &t.id == aid)?;
                    let prev_ts = prev_last_ts.get(aid).copied().unwrap_or(0);
                    if t.last_ts > prev_ts || t.last_ts > active_max_msg_ts {
                        api::invalidate_thread_msg_cache(aid);
                        Some(aid.clone())
                    } else {
                        None
                    }
                });
                let active_1v1 = active.as_ref().and_then(|aid| {
                    list.iter()
                        .find(|t| &t.id == aid && !t.group && !t.oa && !t.cloud)
                        .map(|t| t.id.clone())
                });
                let first_to_open = if active.is_none() {
                    list.iter()
                        .find(|t| !t.hidden)
                        .or_else(|| list.first())
                        .map(|f| f.id.clone())
                } else {
                    None
                };
                let prewarm_ids: Vec<String> = list.iter().take(6).map(|t| t.id.clone()).collect();
                let mut presence_uids: Vec<String> = Vec::new();
                if let Some(ref aid) = active_1v1 {
                    presence_uids.push(aid.clone());
                }
                for t in list.iter().filter(|t| !t.group && !t.oa && !t.cloud && !t.hidden) {
                    if !presence_uids.iter().any(|u| u == &t.id) {
                        presence_uids.push(t.id.clone());
                    }
                    if presence_uids.len() >= 15 {
                        break;
                    }
                }
                let labels = api::cached_labels().labels;
                store.update(cx, |s, cx| {
                    let changed = s.threads != list
                        || s.conv_labels != labels
                        || (active.is_some() && !active_exists);
                    s.loading_threads = false;
                    if changed {
                        s.conv_labels = labels;
                        s.threads = list;
                        if active.is_some() && !active_exists {
                            s.active = None;
                        }
                        s.sync_unread_badge();
                        cx.notify();
                    }
                });
                api::prewarm_top_threads(prewarm_ids);
                load_notifications_now(store.clone(), cx);
                refresh_hidden_msgs_now(store.clone(), cx);
                (first_to_open, active_1v1, reload_active, presence_uids)
            });

            if !presence_uids.is_empty() {
                let store_p = store.clone();
                cx.spawn(async move |cx: &mut AsyncApp| {
                    if let Ok(updates) =
                        spawn_bg(async move { api::refresh_friends_presence_batch(presence_uids).await })
                            .await
                    {
                        if !updates.is_empty() {
                            store_p.update(cx, |s, cx| {
                                let mut any_changed = false;
                                for (uid, status_opt) in updates {
                                    let next = status_opt.unwrap_or_default();
                                    if let Some(t) = s.threads.iter_mut().find(|t| t.id == uid) {
                                        if t.presence != next {
                                            t.presence = next;
                                            any_changed = true;
                                        }
                                    }
                                }
                                if any_changed {
                                    cx.notify();
                                }
                            });
                        }
                    }
                })
                .detach();
            }

            if let Some(first_id) = first_to_open {
                cx.update(|cx| select_thread(store.clone(), first_id, cx));
            } else {
                if let Some(aid_reload) = reload_active {
                    let store_r = store.clone();
                    cx.spawn(async move |cx: &mut AsyncApp| {
                        let aid_bg = aid_reload.clone();
                        if let Ok(Ok(fresh)) =
                            spawn_bg(async move { api::history_local_fresh_async(&aid_bg).await })
                                .await
                        {
                            store_r.update(cx, |s, cx| {
                                if s.active.as_deref() == Some(aid_reload.as_str()) {
                                    apply_loaded_messages(s, &aid_reload, fresh, false, cx);
                                }
                            });
                        }
                    })
                    .detach();
                }
                let _ = active_1v1;
            }
        }
        Ok(Err(e)) => {
            store.update(cx, |s, cx| {
                s.loading_threads = false;
                s.show_toast(e, true, cx);
            });
        }
        Err(e) => {
            store.update(cx, |s, cx| {
                s.loading_threads = false;
                s.show_toast(e.to_string(), true, cx);
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Chọn hội thoại & nạp lịch sử tin nhắn (2 pha)
// ---------------------------------------------------------------------------

/// Chuyển hội thoại tức thì (< 2ms): đổ ngay cache RAM / SQLite vào `messages`
/// trước khi kích hoạt đồng bộ nền.
pub fn select_thread(store: Entity<AppStore>, tid: String, cx: &mut App) {
    select_thread_inner(store, tid, true, cx);
}

/// Mở hội thoại để nhảy thẳng tới 1 tin nhắn gốc (không tự kéo xuống đáy).
pub fn select_thread_for_jump(store: Entity<AppStore>, tid: String, cx: &mut App) {
    select_thread_inner(store, tid, false, cx);
}

fn select_thread_inner(store: Entity<AppStore>, tid: String, scroll_bottom: bool, cx: &mut App) {
    if tid.is_empty() {
        return;
    }
    if store.read(cx).active.as_deref() == Some(tid.as_str()) {
        store.update(cx, |s, cx| {
            if s.compact_sidebar_open {
                s.compact_sidebar_open = false;
                cx.notify();
            }
            cx.emit(AppEvent::FocusComposer);
        });
        if scroll_bottom {
            mark_active_read_now(store, cx);
        }
        return;
    }

    let (is_plain_friend, cleared_unread) = store.update(cx, |s, cx| {
        // BẮT BUỘC (chuẩn Zalo): mở khoá hội thoại ẩn chỉ để XEM — rời sang hội thoại khác
        // là thu hồi ngay, muốn vào lại phải nhập đúng mật mã.
        if !s.unlocked_hidden.is_empty() {
            s.unlocked_hidden.retain(|u| u == &tid);
        }

        let cleared_unread = clear_unread_in_store(s, &tid);

        s.sticker_open = false;
        s.compact_sidebar_open = false;
        if scroll_bottom {
            s.reveal_hidden_msgs = false;
        }
        s.chat_menu = false;
        s.msg_menu = None;
        s.menu_more = false;
        s.react_for = None;
        s.reply_to = None;
        s.pinned_index = 0;
        s.pinned.clear();
        s.media = api::media_cached(&tid).unwrap_or_default();
        if let Some(cached_gi) = s.group_info_cache.get(&tid).cloned() {
            s.group_name_draft = cached_gi.name.clone();
            s.group_info = cached_gi;
        } else {
            if s.group_info.total != 0 || !s.group_info.members.is_empty() || !s.group_info.id.is_empty() {
                s.group_info = api::GroupInfo::default();
            }
            s.group_name_draft.clear();
        }
        s.reminders.clear();
        s.pinned_hidden = false;
        s.typing_until = 0;
        s.unread_below = 0;
        s.chat_search_open = false;
        s.chat_search_q.clear();
        s.chat_search_hits.clear();
        s.chat_search_idx = 0;
        s.poll_modal_open = false;
        s.select_mode = false;
        s.selected_msgs.clear();
        s.forward_batch = None;
        s.side_ctx = None;
        s.thread_menu = None;
        s.thread_mute_sub = false;
        s.react_more_open = false;
        s.forward_for = None;

        trim_c_heap_throttled(20);

        match api::history_instant(&tid) {
            Ok(mut local) => {
                dedupe_messages(&mut local);
                if let Some(oldest_ts) = local.first().map(|m| m.ts).filter(|&t| t > 0) {
                    api::prewarm_older(tid.clone(), oldest_ts);
                }
                s.has_older = local.len() >= INITIAL_CHAT_LIMIT;
                s.has_newer = false;
                s.loading_chat = local.is_empty();
                s.messages = local;
            }
            Err(_) => {
                s.messages.clear();
                s.has_newer = false;
                s.loading_chat = true;
            }
        }

        s.at_bottom = scroll_bottom;
        if scroll_bottom {
            s.scroll_seq = s.scroll_seq.saturating_add(1);
            cx.emit(AppEvent::ScrollChatBottom);
        }

        let is_plain_friend = s
            .threads
            .iter()
            .find(|t| t.id == tid)
            .map(|t| !t.group && !t.oa && !t.cloud)
            .unwrap_or(false);

        s.active = Some(tid.clone());
        cx.emit(AppEvent::FocusComposer);
        cx.notify();
        (is_plain_friend, cleared_unread)
    });

    if cleared_unread {
        let tid_u = tid.clone();
        spawn_bg(async move {
            api::clear_unread_local(&tid_u).await;
        });
    }

    // Chạy pha 1 + pha 2 đồng bộ lịch sử/ghim/thành viên/mark_seen ở nền.
    load_chat(store.clone(), tid.clone(), cx);

    if is_plain_friend {
        let store_p = store.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let tid_bg = tid.clone();
            if let Ok(Ok(status_opt)) =
                spawn_bg(async move { api::friend_last_online_checked(&tid_bg).await }).await
            {
                let next = status_opt.unwrap_or_default();
                store_p.update(cx, |s, cx| {
                    if let Some(t) = s.threads.iter_mut().find(|t| t.id == tid) {
                        if t.presence != next {
                            t.presence = next;
                            cx.notify();
                        }
                    }
                });
            }
        })
        .detach();
    }
}

pub fn apply_loaded_messages(
    store: &mut AppStore,
    tid: &str,
    mut list: Vec<api::Message>,
    force_scroll: bool,
    cx: &mut Context<AppStore>,
) {
    dedupe_messages(&mut list);
    if let Some(last) = list
        .iter()
        .rev()
        .find(|m| !m.hidden && m.kind != "chat.delete")
    {
        let clean_body = api::preview_text(last);
        let should_update_meta = store
            .threads
            .iter()
            .find(|t| t.id == tid)
            .map(|t| last.ts > t.last_ts || (last.ts == t.last_ts && is_weak_preview(&t.last)))
            .unwrap_or(false);
        if should_update_meta {
            sync_thread_preview_in_store(store, tid, &clean_body, last.ts);
            for t in store.threads.iter_mut() {
                if t.id == tid && last.ts >= t.last_ts {
                    t.last_mine = last.mine;
                    t.last_sender = if last.mine {
                        String::new()
                    } else {
                        last.sender.clone()
                    };
                }
            }
        }
    }
    api::update_thread_msg_cache(tid, &list);

    // Nếu người dùng đang đứng ở cửa sổ lịch sử cũ (vừa nhảy tìm kiếm về quá khứ),
    // đồng bộ nền không được ghi đè cửa sổ đang xem trừ khi có `force_scroll`.
    if store.has_newer && !force_scroll {
        cx.notify();
        return;
    }
    if force_scroll {
        store.has_newer = false;
    }

    let existing = store.messages.clone();
    let preserve_older = !existing.is_empty()
        && !list.is_empty()
        && existing.len() > list.len()
        && existing
            .first()
            .zip(list.first())
            .is_some_and(|(e0, l0)| e0.ts > 0 && l0.ts > 0 && e0.ts < l0.ts);

    let mut final_list = if preserve_older {
        let mut merged = existing.clone();
        merged.extend(list);
        dedupe_messages(&mut merged);
        merged.sort_by_key(|m| m.ts);
        merged
    } else {
        store.has_older = list.len() >= INITIAL_CHAT_LIMIT;
        list
    };

    // Giữ cờ delivered/seen live qua vòng reload.
    let prev: HashMap<String, (bool, bool)> = existing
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
        store.messages = final_list;
    }
    if !unchanged && !preserve_older && (force_scroll || store.at_bottom) {
        store.scroll_seq = store.scroll_seq.saturating_add(1);
        store.at_bottom = true;
        cx.emit(AppEvent::ScrollChatBottom);
    }
    cx.notify();
}

pub fn load_chat(store: Entity<AppStore>, tid: String, cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        load_chat_async(store, tid, cx).await;
    })
    .detach();
}

pub fn load_chat_now(store: Entity<AppStore>, tid: String, cx: &mut App) {
    load_chat(store, tid, cx);
}

pub async fn load_chat_async(store: Entity<AppStore>, tid: String, cx: &mut AsyncApp) {
    let (seq, had_local, is_group, need_group_info, cleared_unread) = store.update(cx, |s, cx| {
        let seq = s.chat_seq.wrapping_add(1);
        s.chat_seq = seq;
        s.unread_below = 0;
        s.chat_search_open = false;
        s.chat_search_q.clear();
        s.chat_search_hits.clear();
        s.chat_search_idx = 0;

        let mut had_local = false;
        let was_empty = s.messages.is_empty();
        match api::history_instant(&tid) {
            Ok(mut local) => {
                dedupe_messages(&mut local);
                had_local = !local.is_empty();
                let already_hydrated = had_local && s.messages == local;
                if !already_hydrated {
                    apply_loaded_messages(s, &tid, local, was_empty, cx);
                }
            }
            Err(e) => s.show_toast(e, true, cx),
        }

        let is_group = s
            .threads
            .iter()
            .find(|t| t.id == tid)
            .map(|t| t.group)
            .unwrap_or(false);

        s.loading_chat = !had_local && is_group;
        s.typing_until = 0;

        let need_group_info = is_group
            && (s.group_info.id != tid || s.group_info.members.is_empty() || s.group_info.total <= 0);
        let cleared_unread = clear_unread_in_store(s, &tid);
        cx.notify();
        (seq, had_local, is_group, need_group_info, cleared_unread)
    });

    // 2a) Tin ghim
    {
        let store_pin = store.clone();
        let ptid = tid.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let ptid_bg = ptid.clone();
            let pins = spawn_bg(async move { api::pinned(&ptid_bg).await })
                .await
                .unwrap_or_default();
            store_pin.update(cx, |s, cx| {
                if s.chat_seq == seq && s.active.as_deref() == Some(ptid.as_str()) {
                    s.pinned = pins;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // 2b) Đồng bộ nhóm (/api/group/history) + xin reaction cũ (WS 610/611)
    {
        let store_sync = store.clone();
        let stid = tid.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let stid_bg = stid.clone();
            let res = spawn_bg(async move { api::sync_history_remote(&stid_bg).await }).await;
            store_sync.update(cx, |s, cx| {
                if s.chat_seq == seq && s.active.as_deref() == Some(stid.as_str()) {
                    if let Ok(Ok(Some(mut fresh))) = res {
                        dedupe_messages(&mut fresh);
                        if s.messages != fresh {
                            apply_loaded_messages(s, &stid, fresh, !had_local, cx);
                        }
                    }
                    s.loading_chat = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // 2c) Sĩ số + danh sách thành viên nhóm (luôn sync & cache theo group_id, tự retry 1 lần nếu trống,
    // đồng thời batch-resolve mọi `sender_uid` trong tin nhắn nhóm còn thiếu avatar!).
    if is_group {
        let store_grp = store.clone();
        let gtid = tid.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let gtid_bg = gtid.clone();
            let (mut g, fresh_res) = spawn_bg(async move {
                let mut g = api::group_info(&gtid_bg).await;
                if g.members.is_empty() {
                    tokio::time::sleep(Duration::from_millis(900)).await;
                    let retry = api::group_info(&gtid_bg).await;
                    if !retry.members.is_empty() || retry.total > g.total {
                        g = retry;
                    }
                }
                let fresh = api::history_local_fresh_async(&gtid_bg).await;
                (g, fresh)
            })
            .await
            .unwrap_or_else(|_| (api::GroupInfo::default(), Err(String::new())));

            let has_data = !g.id.is_empty() || !g.members.is_empty() || g.total > 0;
            let missing_senders: Vec<String> = store_grp.update(cx, |s, cx| {
                if has_data {
                    // Nếu lần trả về này không có members nhưng cache cũ có, giữ members cũ.
                    if g.members.is_empty() {
                        if let Some(prev) = s.group_info_cache.get(&gtid) {
                            if !prev.members.is_empty() {
                                g.members = prev.members.clone();
                                if g.member_avatars.is_empty() {
                                    g.member_avatars = prev.member_avatars.clone();
                                }
                            }
                        }
                    }
                    s.group_info_cache.insert(gtid.clone(), g.clone());
                    // Đồng bộ avatar/member_avatars/total lên danh sách thread sidebar luôn.
                    if let Some(th) = s.threads.iter_mut().find(|t| t.id == gtid) {
                        if !g.avatar.is_empty() && th.avatar.is_empty() {
                            th.avatar = g.avatar.clone();
                        }
                        if !g.member_avatars.is_empty() {
                            th.member_avatars = g.member_avatars.clone();
                        }
                        if g.total > 0 {
                            th.member = g.total;
                        }
                    }
                }
                if s.active.as_deref() == Some(gtid.as_str()) {
                    if has_data {
                        s.group_name_draft = g.name.clone();
                        s.group_info = g.clone();
                    }
                    if let Ok(mut fresh) = fresh_res {
                        dedupe_messages(&mut fresh);
                        if !fresh.is_empty() && s.messages != fresh {
                            apply_loaded_messages(s, &gtid, fresh, false, cx);
                        }
                    }
                    cx.notify();
                    // Gom tất cả sender_uid trong tin nhắn hiện tại còn thiếu avatar để batch-resolve.
                    let mut need = Vec::new();
                    let mut seen = HashSet::new();
                    for m in &s.messages {
                        if m.mine {
                            continue;
                        }
                        let uid = m.sender_uid.trim();
                        if uid.is_empty() || uid == "0" || !seen.insert(uid.to_string()) {
                            continue;
                        }
                        let has_av = s
                            .group_info
                            .members
                            .iter()
                            .any(|mm| (mm.uid == uid || mm.global == uid) && !mm.avatar.is_empty())
                            || api::cached_user_mini(uid).is_some_and(|u| !u.avatar.is_empty())
                            || s.friends.iter().any(|f| f.uid == uid && !f.avatar.is_empty())
                            || s.threads.iter().any(|t| !t.group && t.id == uid && !t.avatar.is_empty());
                        if !has_av {
                            need.push(uid.to_string());
                        }
                    }
                    need
                } else {
                    Vec::new()
                }
            });

            if !missing_senders.is_empty() {
                let fetched = spawn_bg(async move {
                    api::resolve_user_profiles_batch(missing_senders).await
                })
                .await
                .unwrap_or_default();
                if !fetched.is_empty() {
                    store_grp.update(cx, |s, cx| {
                        // Cập nhật vào group_info.members & cache để hiển thị ngay lập tức.
                        if s.active.as_deref() == Some(gtid.as_str()) {
                            for (uid, u) in &fetched {
                                if let Some(mm) = s
                                    .group_info
                                    .members
                                    .iter_mut()
                                    .find(|mm| mm.uid == *uid || mm.global == *uid)
                                {
                                    if mm.avatar.is_empty() && !u.avatar.is_empty() {
                                        mm.avatar = u.avatar.clone();
                                    }
                                    if (mm.name.is_empty() || mm.name == *uid) && !u.name.is_empty() {
                                        mm.name = u.name.clone();
                                    }
                                } else {
                                    s.group_info.members.push(api::GroupMember {
                                        uid: uid.clone(),
                                        name: u.name.clone(),
                                        avatar: u.avatar.clone(),
                                        global: String::new(),
                                        admin: false,
                                    });
                                }
                            }
                            s.group_info_cache.insert(gtid.clone(), s.group_info.clone());
                            cx.notify();
                        }
                    });
                }
            }
        })
        .detach();
    }
    let _ = need_group_info;

    // 2d) Persist clear unread cục bộ + báo server mark_seen ở nền
    let mtid = tid.clone();
    spawn_bg(async move {
        if cleared_unread {
            api::clear_unread_local(&mtid).await;
        }
        let _ = api::mark_seen(&mtid).await;
    });
}

/// Làm mới nhanh (< 2ms) danh sách tin nhắn từ SQLite sau khi gửi/sửa/xoá/thu hồi/nhận event.
pub fn reload_chat(store: Entity<AppStore>, tid: String, cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        reload_chat_async(store, tid, cx).await;
    })
    .detach();
}

pub async fn reload_chat_async(store: Entity<AppStore>, tid: String, cx: &mut AsyncApp) {
    api::invalidate_thread_msg_cache(&tid);
    let is_active = cx.update(|cx| store.read(cx).active.as_deref() == Some(tid.as_str()));
    if !is_active {
        return;
    }
    let tid_bg = tid.clone();
    let Ok(Ok(fresh)) =
        spawn_bg(async move { api::history_local_fresh_async(&tid_bg).await }).await
    else {
        return;
    };
    let should_reload_info = store.update(cx, |s, cx| {
        if s.active.as_deref() == Some(tid.as_str()) {
            apply_loaded_messages(s, &tid, fresh, true, cx);
            s.show_info
        } else {
            false
        }
    });
    if should_reload_info {
        cx.update(|cx| load_info_now(store, cx));
    }
}

pub(crate) fn clear_unread_in_store(store: &mut AppStore, tid: &str) -> bool {
    let mut changed = false;
    for t in store.threads.iter_mut() {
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
    if store.mark_thread_notifs_read(tid) {
        changed = true;
    }
    if changed {
        store.sync_unread_badge();
    }
    changed
}

pub fn clear_unread(store: Entity<AppStore>, tid: &str, cx: &mut App) {
    let changed = store.update(cx, |s, cx| {
        let c = clear_unread_in_store(s, tid);
        if c {
            cx.notify();
        }
        c
    });
    if changed && !tid.is_empty() {
        let tid2 = tid.to_string();
        spawn_bg(async move {
            api::clear_unread_local(&tid2).await;
        });
    }
}

/// Đánh dấu đã đọc ngay cho hội thoại đang mở.
pub fn mark_active_read_now(store: Entity<AppStore>, cx: &mut App) {
    let Some(tid) = store.read(cx).active.clone() else {
        return;
    };
    let need_clear = {
        let s = store.read(cx);
        s.threads
            .iter()
            .find(|t| t.id == tid)
            .map(|t| t.unread > 0 || t.last_reaction.is_some())
            .unwrap_or(false)
            || s.unread_below > 0
    };
    if !need_clear {
        return;
    }
    store.update(cx, |s, cx| {
        s.unread_below = 0;
        clear_unread_in_store(s, &tid);
        cx.notify();
    });
    spawn_bg(async move {
        api::clear_unread_local(&tid).await;
        let _ = api::mark_seen(&tid).await;
    });
}

pub(crate) fn sync_thread_preview_in_store(
    store: &mut AppStore,
    tid: &str,
    text: &str,
    ts: i64,
) -> bool {
    let mut changed = false;
    let mut need_sort = false;
    for t in store.threads.iter_mut() {
        if t.id != tid {
            continue;
        }
        if ts > t.last_ts {
            t.last_ts = ts;
            if !is_weak_preview(text) || is_weak_preview(&t.last) {
                t.last = text.to_string();
            }
            changed = true;
            need_sort = true;
        } else if ts == t.last_ts && is_weak_preview(&t.last) && !is_weak_preview(text) {
            t.last = text.to_string();
            changed = true;
        }
    }
    if need_sort {
        api::sort_threads(&mut store.threads);
    }
    changed
}

pub fn sync_thread_preview(store: Entity<AppStore>, tid: &str, text: &str, ts: i64, cx: &mut App) {
    store.update(cx, |s, cx| {
        if sync_thread_preview_in_store(s, tid, text, ts) {
            cx.notify();
        }
    });
}

/// Nạp panel Thông tin hội thoại (ảnh/file/link, ghim, nhắc hẹn, thông tin nhóm).
pub fn load_info_now(store: Entity<AppStore>, cx: &mut App) {
    let (tid, is_group) = {
        let s = store.read(cx);
        let Some(tid) = s.active.clone() else {
            return;
        };
        let is_group = s
            .threads
            .iter()
            .find(|t| t.id == tid)
            .map(|t| t.group)
            .unwrap_or(false);
        (tid, is_group)
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        let tid_bg = tid.clone();
        let Ok((media, pins, reminders, group)) = spawn_bg(async move {
            tokio::join!(
                api::media(&tid_bg),
                api::pinned(&tid_bg),
                api::reminders(&tid_bg),
                async {
                    if is_group {
                        api::group_info(&tid_bg).await
                    } else {
                        api::GroupInfo::default()
                    }
                }
            )
        })
        .await
        else {
            return;
        };
        store.update(cx, |s, cx| {
            if s.active.as_deref() == Some(tid.as_str()) {
                s.media = media;
                s.pinned = pins;
                s.reminders = reminders;
                if is_group {
                    s.group_name_draft = group.name.clone();
                }
                s.group_info = group;
                cx.notify();
            }
        });
    })
    .detach();
}

/// Nạp thêm trang tin cũ hơn khi cuộn lên đỉnh khung chat.
pub fn load_older(store: Entity<AppStore>, cx: &mut App) {
    let params = store.update(cx, |s, cx| {
        let tid = s.active.clone()?;
        if s.load_older_busy {
            return None;
        }
        let oldest = s.messages.first().map(|m| m.ts).unwrap_or(0);
        if oldest <= 0 {
            s.has_older = false;
            cx.notify();
            return None;
        }
        s.load_older_busy = true;
        cx.notify();
        Some((tid, oldest))
    });
    let Some((tid, oldest)) = params else {
        return;
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        let tid_bg = tid.clone();
        let older_res = spawn_bg(async move { api::history_before(&tid_bg, oldest).await }).await;
        store.update(cx, |s, cx| {
            if s.active.as_deref() == Some(tid.as_str()) {
                match older_res {
                    Ok(Ok(list)) if list.is_empty() => {
                        s.has_older = false;
                        let msg = i18n::t(s.lang(), "Đã hết tin cũ hơn", "No older messages");
                        s.show_toast(msg, false, cx);
                    }
                    Ok(Ok(list)) => {
                        let count = list.len();
                        let mut merged = s.messages.clone();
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
                        for m in list {
                            let dup = if !m.id.is_empty() {
                                seen_ids.contains(&m.id)
                            } else {
                                seen_fallback.contains(&(m.ts, m.text.clone()))
                            };
                            if !dup {
                                merged.push(m);
                            }
                        }
                        dedupe_messages(&mut merged);
                        merged.sort_by_key(|m| m.ts);
                        s.has_older = count >= api::OLDER_PAGE_LIMIT;
                        s.messages = merged;
                    }
                    Ok(Err(e)) => s.show_toast(e, true, cx),
                    Err(e) => s.show_toast(e.to_string(), true, cx),
                }
            }
            s.load_older_busy = false;
            cx.notify();
        });
    })
    .detach();
}

// ---------------------------------------------------------------------------
// Gửi tin nhắn, typing, đính kèm, clipboard
// ---------------------------------------------------------------------------

pub fn typing_ping(store: Entity<AppStore>, cx: &mut App) {
    let Some(tid) = store.read(cx).active.clone() else {
        return;
    };
    spawn_bg(async move {
        api::typing(&tid).await;
    });
}

pub fn send_text_now(store: Entity<AppStore>, cx: &mut App) {
    let (pending, draft, rich_styles) = {
        let s = store.read(cx);
        (
            s.pending_attachments.clone(),
            s.draft.clone(),
            s.rich_styles_json.clone(),
        )
    };
    if !pending.is_empty() {
        store.update(cx, |s, cx| {
            s.pending_attachments.clear();
            s.draft.clear();
            s.rich_styles_json = None;
            cx.emit(AppEvent::ComposerSetDraft(String::new()));
            cx.notify();
        });
        send_pending_with_caption(store, pending, draft.trim().to_string(), cx);
        return;
    }
    if draft.trim().is_empty() {
        return;
    }
    send_text_payload(store, draft, rich_styles, cx);
}

/// Đưa danh sách ảnh/tệp vào thanh preview phía trên ô soạn tin (tối đa 10 mục).
pub fn queue_pending_files(store: Entity<AppStore>, paths: Vec<String>, cx: &mut App) {
    if paths.is_empty() {
        return;
    }
    store.update(cx, |s, cx| {
        let mut added = 0usize;
        for path in paths {
            if s.pending_attachments.len() >= 10 {
                let msg = i18n::t(
                    s.lang(),
                    "Tối đa 10 ảnh/tệp trong một lượt gửi",
                    "Maximum 10 photos/files per send",
                );
                s.show_toast(msg, false, cx);
                break;
            }
            if s.pending_attachments.iter().any(|x| x.path == path) {
                continue;
            }
            let p = Path::new(&path);
            let name = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("image.png")
                .to_string();
            let is_img = is_image_path(&path);
            let preview_url = if is_img { path.clone() } else { String::new() };
            s.pending_attachments.push(PendingAttachment {
                path,
                name,
                preview_url,
                is_image: is_img,
            });
            added += 1;
        }
        if added > 0 {
            cx.emit(AppEvent::FocusComposer);
            cx.notify();
        }
    });
}

pub fn remove_pending_attachment(store: Entity<AppStore>, path: &str, cx: &mut App) {
    store.update(cx, |s, cx| {
        let before = s.pending_attachments.len();
        s.pending_attachments.retain(|x| x.path != path);
        if s.pending_attachments.len() != before {
            cx.notify();
        }
    });
}

pub fn clear_pending_attachments(store: Entity<AppStore>, cx: &mut App) {
    store.update(cx, |s, cx| {
        if !s.pending_attachments.is_empty() {
            s.pending_attachments.clear();
            cx.notify();
        }
    });
}

pub fn send_pending_with_caption(
    store: Entity<AppStore>,
    items: Vec<PendingAttachment>,
    caption: String,
    cx: &mut App,
) {
    let Some(tid) = store.read(cx).active.clone() else {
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
        now_ms().to_string()
    } else {
        String::new()
    };
    let total = items.len();
    store.update(cx, |s, cx| {
        let lang = s.lang();
        let msg = if total == 1 {
            i18n::t(lang, "Đang gửi ảnh…", "Sending photo…").to_string()
        } else if lang.is_en() {
            format!("Sending {total} photos/files…")
        } else {
            format!("Đang gửi {total} ảnh/tệp…")
        };
        s.show_toast(msg, false, cx);
    });

    cx.spawn(async move |cx: &mut AsyncApp| {
        let tid_bg = tid.clone();
        let caption_bg = caption.clone();
        let (sent, caption_attached, errors) = spawn_bg(async move {
            let mut sent = 0usize;
            let mut caption_attached = false;
            let mut img_pos = 0usize;
            let mut errors = Vec::new();
            for (i, item) in items.iter().enumerate() {
                let cap = if !caption_bg.is_empty() && last_img_idx == Some(i) {
                    caption_attached = true;
                    caption_bg.as_str()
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
                match api::send_file_with_options(&tid_bg, &item.path, cap, pg.as_ref()).await {
                    Ok(()) => sent += 1,
                    Err(e) => errors.push(e),
                }
            }
            (sent, caption_attached, errors)
        })
        .await
        .unwrap_or((0, false, Vec::new()));

        for err in errors {
            store.update(cx, |s, cx| s.show_toast(err, true, cx));
        }
        if !caption.is_empty() && !caption_attached {
            cx.update(|cx| send_text_payload(store.clone(), caption, None, cx));
        }
        if sent > 0 {
            reload_chat_async(store.clone(), tid, cx).await;
            load_threads_async(store, cx).await;
        }
    })
    .detach();
}

pub fn send_text_payload(
    store: Entity<AppStore>,
    raw_text: String,
    explicit_styles: Option<Value>,
    cx: &mut App,
) {
    let trimmed = raw_text
        .trim_matches(|c| c == '\u{200B}' || c == '\r')
        .to_string();
    if trimmed.trim().is_empty() {
        return;
    }

    let prepared = store.update(cx, |s, cx| {
        let tid = s.active.clone()?;
        let (compiled_text, rich_styles) = if let Some(st) =
            explicit_styles.filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
        {
            let active_fmt = s.composer_fmt.clone();
            if !active_fmt.line_lists.is_empty() {
                active_fmt.compile_for_send(&trimmed)
            } else {
                (trimmed.clone(), Some(st))
            }
        } else {
            let active_fmt = s.composer_fmt.clone();
            let fmt_enabled = s.composer_fmt_open || active_fmt.has_any();
            if fmt_enabled {
                compile_rich_draft(&trimmed, &active_fmt)
            } else {
                (trimmed.trim().to_string(), None)
            }
        };

        let text = if rich_styles.is_some() {
            compiled_text
        } else {
            emoji_shortcode::to_zalo_wire_emoticons(&emoji_shortcode::convert_all_shortcodes(
                &compiled_text,
            ))
        };

        s.draft.clear();
        s.composer_fmt.clear_content();
        s.rich_styles_json = None;
        s.sticker_open = false;
        cx.emit(AppEvent::ComposerSetDraft(String::new()));

        let reply = s.reply_to.take();
        let my_uid = if !s.me.uid.is_empty() {
            s.me.uid.clone()
        } else {
            s.my_uid.clone()
        };

        let quote = reply.map(|m| {
            let from_uid = if m.mine {
                my_uid.clone()
            } else if !m.sender_uid.is_empty() {
                m.sender_uid.clone()
            } else {
                s.group_info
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

        let ts = now_ms();
        let pending_id = format!("pending-{ts}");
        let text_props_str = rich_styles
            .as_ref()
            .map(|st| json!({ "styles": st, "ver": 0 }).to_string());
        let opt_raw = match (quote.as_ref(), text_props_str.as_ref()) {
            (Some(q), Some(tp)) => json!({
                "action": "rtf",
                "title": text,
                "text": text,
                "params": tp,
                "quote": q
            })
            .to_string(),
            (None, Some(tp)) => json!({
                "action": "rtf",
                "title": text,
                "text": text,
                "params": tp
            })
            .to_string(),
            (Some(q), None) => json!({ "text": text, "quote": q }).to_string(),
            (None, None) => String::new(),
        };
        let opt_rtf = if opt_raw.is_empty() {
            None
        } else {
            zalo_app::rtf::parse_rtf(&opt_raw)
        };

        if s.has_newer {
            s.has_newer = false;
            if let Ok(mut local) = api::history_instant(&tid) {
                dedupe_messages(&mut local);
                s.has_older = local.len() >= INITIAL_CHAT_LIMIT;
                s.messages = local;
            }
        }

        s.messages.push(api::Message {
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
        s.messages.sort_by_key(|m| m.ts);
        s.scroll_seq = s.scroll_seq.saturating_add(1);
        s.at_bottom = true;
        cx.emit(AppEvent::ScrollChatBottom);
        sync_thread_preview_in_store(s, &tid, &text, ts);
        cx.notify();

        Some((tid, text, quote, rich_styles, pending_id))
    });

    let Some((tid, text, quote, rich_styles, pending_id)) = prepared else {
        return;
    };

    let stop_tid = tid.clone();
    spawn_bg(async move {
        api::typing_stop(&stop_tid).await;
    });

    cx.spawn(async move |cx: &mut AsyncApp| {
        let tid_bg = tid.clone();
        let text_bg = text.clone();
        let (sent_res, quote_fallback_used) = spawn_bg(async move {
            if let Some(styles) = rich_styles {
                match api::send_text_styled(&tid_bg, &text_bg, quote.clone(), Some(styles)).await {
                    Ok(ids) => (Ok(ids), false),
                    Err(_) if quote.is_some() => (
                        api::send_text_styled(&tid_bg, &text_bg, None, None).await,
                        true,
                    ),
                    Err(e) => (Err(e), false),
                }
            } else {
                match quote {
                    Some(q) => match api::send_text_quote(&tid_bg, &text_bg, q).await {
                        Ok(ids) => (Ok(ids), false),
                        Err(_) => {
                            let r = api::send_text(&tid_bg, &text_bg).await;
                            let fb = r.is_ok();
                            (r, fb)
                        }
                    },
                    None => (api::send_text(&tid_bg, &text_bg).await, false),
                }
            }
        })
        .await
        .unwrap_or_else(|e| (Err(e.to_string()), false));

        store.update(cx, |s, cx| {
            if quote_fallback_used {
                let msg = i18n::t(
                    s.lang(),
                    "Không gửi được trích dẫn, đã gửi text",
                    "Could not send quote, sent text only",
                );
                s.show_toast(msg, true, cx);
            }
            match sent_res {
                Ok((cli, mid)) => {
                    if let Some(m) = s.messages.iter_mut().find(|m| m.id == pending_id) {
                        m.id = if mid.is_empty() { cli.clone() } else { mid };
                        m.cli_id = cli;
                        m.pending = false;
                        m.failed = false;
                    }
                    dedupe_messages(&mut s.messages);
                    api::invalidate_thread_msg_cache(&tid);
                }
                Err(e) => {
                    if let Some(m) = s.messages.iter_mut().find(|m| m.id == pending_id) {
                        m.pending = false;
                        m.failed = true;
                    }
                    s.show_toast(e, true, cx);
                }
            }
            cx.notify();
        });
    })
    .detach();
}

pub fn pick_file(store: Entity<AppStore>, cx: &mut App) {
    let lang = store.read(cx).lang();
    let title = i18n::t(
        lang,
        "Chọn tệp để gửi (tối đa 5)",
        "Choose files to send (up to 5)",
    )
    .to_string();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let mut paths = spawn_bg(async move { pick_files_native(&title, false, true).await })
            .await
            .unwrap_or_default();
        paths.truncate(5);
        if !paths.is_empty() {
            cx.update(|cx| send_files_now(store, paths, cx));
        }
    })
    .detach();
}

pub fn pick_image(store: Entity<AppStore>, cx: &mut App) {
    let lang = store.read(cx).lang();
    let title = i18n::t(
        lang,
        "Chọn ảnh để gửi (tối đa 10)",
        "Choose photos to send (up to 10)",
    )
    .to_string();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let mut paths = spawn_bg(async move { pick_files_native(&title, true, true).await })
            .await
            .unwrap_or_default();
        paths.truncate(10);
        if !paths.is_empty() {
            cx.update(|cx| queue_pending_files(store, paths, cx));
        }
    })
    .detach();
}

/// Gửi nhanh biểu tượng Like 👍 khi ô soạn tin trống (như Zalo PC).
pub fn send_quick_like(store: Entity<AppStore>, cx: &mut App) {
    send_text_payload(store, "👍".to_string(), None, cx);
}

/// Đọc ảnh hoặc danh sách tệp từ clipboard và đưa vào thanh đính kèm preview.
pub fn paste_clipboard_media(store: Entity<AppStore>, explicit: bool, cx: &mut App) {
    if store.read(cx).active.is_none() {
        return;
    }
    cx.spawn(async move |cx: &mut AsyncApp| {
        let res = spawn_bg(async move {
            tokio::task::spawn_blocking(read_clipboard_media)
                .await
                .ok()
                .flatten()
        })
        .await
        .ok()
        .flatten();
        match res {
            Some(paths) if !paths.is_empty() => {
                cx.update(|cx| queue_pending_files(store, paths, cx));
            }
            _ => {
                if explicit {
                    store.update(cx, |s, cx| {
                        let msg = i18n::t(
                            s.lang(),
                            "Clipboard hiện không có ảnh hoặc tệp để dán",
                            "Clipboard has no image or file to paste",
                        );
                        s.show_toast(msg, false, cx);
                    });
                }
            }
        }
    })
    .detach();
}

pub fn send_files_now(store: Entity<AppStore>, paths: Vec<String>, cx: &mut App) {
    let Some(tid) = store.read(cx).active.clone() else {
        return;
    };
    if paths.is_empty() {
        return;
    }
    let total = paths.len();
    store.update(cx, |s, cx| {
        let lang = s.lang();
        let msg = if total == 1 {
            i18n::t(lang, "Đang gửi tệp…", "Sending file…").to_string()
        } else if lang.is_en() {
            format!("Sending {total} files…")
        } else {
            format!("Đang gửi {total} tệp…")
        };
        s.show_toast(msg, false, cx);
    });
    let groupable_total = paths
        .iter()
        .filter(|p| zalo_app::media::is_groupable_image_path(p))
        .count();
    let group_layout_id = if groupable_total > 1 {
        now_ms().to_string()
    } else {
        String::new()
    };

    cx.spawn(async move |cx: &mut AsyncApp| {
        let tid_bg = tid.clone();
        let (sent, errors) = spawn_bg(async move {
            let mut sent = 0usize;
            let mut img_pos = 0usize;
            let mut errors = Vec::new();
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
                match api::send_file_with_options(&tid_bg, &path, "", pg.as_ref()).await {
                    Ok(()) => sent += 1,
                    Err(e) => errors.push(e),
                }
            }
            (sent, errors)
        })
        .await
        .unwrap_or((0, Vec::new()));

        for err in errors {
            store.update(cx, |s, cx| s.show_toast(err, true, cx));
        }
        if sent > 0 {
            store.update(cx, |s, cx| {
                let lang = s.lang();
                let msg = if sent == 1 {
                    i18n::t(lang, "Đã gửi tệp", "File sent").to_string()
                } else if lang.is_en() {
                    format!("Sent {sent}/{total} files")
                } else {
                    format!("Đã gửi {sent}/{total} tệp")
                };
                s.show_toast(msg, false, cx);
            });
            reload_chat_async(store, tid, cx).await;
        }
    })
    .detach();
}

// ---------------------------------------------------------------------------
// Cảm xúc (Reactions) & thanh cảm xúc cá nhân
// ---------------------------------------------------------------------------

/// Bắn hiệu ứng tim / cảm xúc bay lên ngay trên bong bóng tin nhắn (tự tắt sau 950ms).
pub fn trigger_reaction_burst(
    store: Entity<AppStore>,
    msg_id: String,
    cli_id: String,
    icon: String,
    cx: &mut App,
) {
    let key = if !msg_id.is_empty() { msg_id } else { cli_id };
    if key.is_empty() || icon.is_empty() {
        return;
    }
    let spawned_seqs: Vec<u64> = store.update(cx, |s, cx| {
        // Đếm mật độ burst đang bay trên cùng tin: bấm/nhận liên tiếp nhanh → phun nhiều emoji sinh động hơn!
        let active_on_msg = s.heart_bursts.iter().filter(|(_, k, _)| k == &key).count();
        let now_seed = (now_ms() as u64) ^ s.burst_seq.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let base_count = if active_on_msg >= 4 {
            4 + (now_seed as usize % 3) // 4..6 hạt khi spam nhanh
        } else {
            2 + (now_seed as usize % 3) // 2..4 hạt cho 1 cú bấm/nhận lẻ
        };
        let mut seqs = Vec::with_capacity(base_count);
        for _ in 0..base_count {
            let seq = s.burst_seq.wrapping_add(1);
            s.burst_seq = seq;
            s.heart_bursts.push((seq, key.clone(), icon.clone()));
            seqs.push(seq);
        }
        if s.heart_bursts.len() > 36 {
            let drain = s.heart_bursts.len() - 36;
            s.heart_bursts.drain(0..drain);
        }
        cx.notify();
        seqs
    });
    cx.spawn(async move |cx: &mut AsyncApp| {
        cx.background_executor()
            .timer(Duration::from_millis(1220))
            .await;
        store.update(cx, |s, cx| {
            let before = s.heart_bursts.len();
            s.heart_bursts.retain(|(b, _, _)| !spawned_seqs.contains(b));
            if s.heart_bursts.len() != before {
                cx.notify();
            }
        });
    })
    .detach();
}

pub fn react_to(store: Entity<AppStore>, idx: usize, code: &str, cx: &mut App) {
    let code_owned = code.to_string();
    let prepared = store.update(cx, |s, cx| {
        let m = msg_at(s, idx)?;
        let tid = s.active.clone()?;
        if !reaction::can_send_reaction(&m) {
            let msg = i18n::t(
                s.lang(),
                "Tin nhắn thiếu mã để thả cảm xúc",
                "Message is missing an ID to react",
            );
            s.show_toast(msg, true, cx);
            return None;
        }
        let uid = if !s.my_uid.trim().is_empty() {
            s.my_uid.clone()
        } else {
            s.me.uid.clone()
        };
        let target_id = if !m.id.is_empty() {
            m.id.clone()
        } else {
            m.cli_id.clone()
        };
        let now = now_ms();
        let norm_code = if code_owned.is_empty() {
            String::new()
        } else {
            reaction::norm_icon(&code_owned).to_string()
        };
        s.pending_own_reacts.retain(|(_, _, ts)| now - *ts < 10_000);
        s.pending_own_reacts
            .push((target_id.clone(), norm_code, now));

        let ev = reaction::ReactionEvent {
            thread_id: tid.as_str(),
            msg_id: target_id.as_str(),
            icon: code_owned.as_str(),
            uid: uid.as_str(),
            removed: code_owned.is_empty(),
        };
        if reaction::apply_reaction_active(Some(&tid), &mut s.messages, &ev) {
            api::update_thread_msg_cache(&tid, &s.messages);
            cx.notify();
        }
        Some((tid, m))
    });

    let Some((tid, m)) = prepared else {
        return;
    };
    if !code_owned.is_empty() {
        trigger_reaction_burst(
            store.clone(),
            m.id.clone(),
            m.cli_id.clone(),
            code_owned.clone(),
            cx,
        );
    }

    let before = m.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let tid_bg = tid.clone();
        let mid_bg = m.id.clone();
        let cid_bg = m.cli_id.clone();
        let code_bg = code_owned.clone();
        let res = spawn_bg(async move { api::react(&tid_bg, &mid_bg, &cid_bg, &code_bg).await })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        match res {
            Ok(()) => {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                let should_reload = cx.update(|cx| {
                    let s = store.read(cx);
                    if s.active.as_deref() != Some(tid.as_str()) {
                        return false;
                    }
                    s.messages
                        .iter()
                        .find(|x| x.id == before.id || x.cli_id == before.cli_id)
                        .map(|x| x.reactions == before.reactions)
                        .unwrap_or(false)
                });
                if should_reload {
                    reload_chat_async(store, tid, cx).await;
                }
            }
            Err(e) => {
                store.update(cx, |s, cx| s.show_toast(e, true, cx));
            }
        }
    })
    .detach();
}

/// Click trái nút cảm xúc nhanh góc tin nhắn: thả/spam +1 cảm xúc mặc định.
pub fn spam_quick_reaction(store: Entity<AppStore>, idx: usize, cx: &mut App) {
    let code = {
        let c = store.read(cx).quick_react_code.clone();
        if c.trim().is_empty() {
            reaction::HEART.to_string()
        } else {
            c
        }
    };
    react_to(store, idx, &code, cx);
}

/// Chọn cảm xúc từ popup: vừa thả +1 cảm xúc đó, vừa đặt làm mặc định và lưu bền.
pub fn pick_reaction(store: Entity<AppStore>, idx: usize, code: &str, cx: &mut App) {
    let trimmed = code.trim();
    if !trimmed.is_empty() {
        let updated = system::window_state::update_settings(&json!({
            "quick_react_default": trimmed,
        }));
        store.update(cx, |s, cx| {
            s.quick_react_code = trimmed.to_string();
            s.shell_settings = updated;
            cx.notify();
        });
    }
    react_to(store, idx, code, cx);
}

/// Chỉ đổi cảm xúc mặc định để click spam nhanh (không thả reaction ngay).
pub fn set_quick_react_default_only(store: Entity<AppStore>, code: &str, cx: &mut App) {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return;
    }
    let updated = system::window_state::update_settings(&json!({
        "quick_react_default": trimmed,
    }));
    store.update(cx, |s, cx| {
        s.quick_react_code = trimmed.to_string();
        s.shell_settings = updated;
        cx.notify();
    });
}

/// Thêm hoặc xoá một cảm xúc khỏi thanh cá nhân (giữ 1..=8 icon).
pub fn toggle_personal_quick_react(store: Entity<AppStore>, code: &str, cx: &mut App) {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return;
    }
    let norm = reaction::norm_icon(trimmed);
    store.update(cx, |s, cx| {
        let mut bar = s.shell_settings.quick_react_bar.clone();
        if bar.is_empty() {
            bar = system::window_state::default_quick_react_bar();
        }
        if let Some(pos) = bar.iter().position(|x| reaction::norm_icon(x) == norm) {
            if bar.len() <= 1 {
                let msg = i18n::t(
                    s.lang(),
                    "Thanh cá nhân cần giữ lại ít nhất 1 cảm xúc",
                    "Keep at least 1 reaction on your bar",
                );
                s.show_toast(msg, false, cx);
                return;
            }
            bar.remove(pos);
        } else {
            if bar.len() >= 8 {
                let msg = i18n::t(
                    s.lang(),
                    "Thanh cá nhân tối đa 8 cảm xúc — hãy xoá bớt trước khi thêm",
                    "Maximum 8 reactions on your bar — remove one first",
                );
                s.show_toast(msg, false, cx);
                return;
            }
            bar.push(trimmed.to_string());
        }
        let updated = system::window_state::update_settings(&json!({
            "quick_react_bar": bar,
        }));
        s.shell_settings = updated;
        cx.notify();
    });
}

/// Đổi vị trí cảm xúc trên thanh cá nhân (`from_idx` -> `to_idx`).
pub fn reorder_personal_quick_react(
    store: Entity<AppStore>,
    from_idx: usize,
    to_idx: usize,
    cx: &mut App,
) {
    if from_idx == to_idx {
        return;
    }
    store.update(cx, |s, cx| {
        let mut bar = s.shell_settings.quick_react_bar.clone();
        if bar.is_empty() {
            bar = system::window_state::default_quick_react_bar();
        }
        if from_idx >= bar.len() || to_idx >= bar.len() {
            return;
        }
        let item = bar.remove(from_idx);
        bar.insert(to_idx, item);
        let updated = system::window_state::update_settings(&json!({
            "quick_react_bar": bar,
        }));
        s.shell_settings = updated;
        cx.notify();
    });
}

/// Khôi phục thanh cảm xúc cá nhân về 6 cảm xúc mặc định của Zalo.
pub fn reset_personal_quick_react(store: Entity<AppStore>, cx: &mut App) {
    let def = system::window_state::default_quick_react_bar();
    let updated = system::window_state::update_settings(&json!({
        "quick_react_bar": def,
        "quick_react_default": reaction::HEART,
    }));
    store.update(cx, |s, cx| {
        s.quick_react_code = reaction::HEART.to_string();
        s.shell_settings = updated;
        cx.notify();
    });
}

// ---------------------------------------------------------------------------
// Ghim, gắn sao, chọn nhiều, chuyển tiếp, thu hồi, xoá, Cloud, ẩn / thùng rác
// ---------------------------------------------------------------------------

pub fn pin_msg(store: Entity<AppStore>, idx: usize, cx: &mut App) {
    let prepared = store.update(cx, |s, cx| {
        let m = msg_at(s, idx)?;
        let tid = s.active.clone()?;
        if m.id.is_empty() && m.cli_id.is_empty() {
            let msg = i18n::t(
                s.lang(),
                "Tin nhắn thiếu id để ghim",
                "Message is missing an ID to pin",
            );
            s.show_toast(msg, true, cx);
            return None;
        }
        let text = if m.text.trim().is_empty() {
            api::preview_text(&m)
        } else {
            m.text.clone()
        };
        let sender_uid = if m.mine {
            if !s.me.uid.is_empty() {
                s.me.uid.clone()
            } else {
                s.my_uid.clone()
            }
        } else if !m.sender_uid.is_empty() {
            m.sender_uid.clone()
        } else {
            tid.clone()
        };
        let sender_name = if m.mine {
            s.me.name.clone()
        } else {
            m.sender.clone()
        };
        Some((tid, m.id, m.cli_id, sender_uid, sender_name, text, m.kind))
    });
    let Some((tid, mid, cid, sender_uid, sender_name, text, msg_type)) = prepared else {
        return;
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        let tid_bg = tid.clone();
        let res = spawn_bg(async move {
            api::pin(
                &tid_bg,
                &mid,
                &cid,
                &sender_uid,
                &sender_name,
                &text,
                &msg_type,
            )
            .await
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
        match res {
            Ok(()) => {
                let tid_p = tid.clone();
                let pins = spawn_bg(async move { api::pinned(&tid_p).await })
                    .await
                    .unwrap_or_default();
                store.update(cx, |s, cx| {
                    let msg = i18n::t(s.lang(), "Đã ghim tin nhắn", "Message pinned");
                    s.show_toast(msg, false, cx);
                    if s.active.as_deref() == Some(tid.as_str()) {
                        s.pinned = pins;
                        s.pinned_hidden = false;
                    }
                    cx.notify();
                });
                reload_chat_async(store, tid, cx).await;
            }
            Err(e) => {
                store.update(cx, |s, cx| s.show_toast(e, true, cx));
            }
        }
    })
    .detach();
}

pub fn unpin_msg_now(store: Entity<AppStore>, topic_id: String, cx: &mut App) {
    let Some(tid) = store.read(cx).active.clone() else {
        return;
    };
    if topic_id.is_empty() {
        return;
    }
    cx.spawn(async move |cx: &mut AsyncApp| {
        let tid_bg = tid.clone();
        let res = spawn_bg(async move {
            api::unpin(&tid_bg, &topic_id).await?;
            Ok::<_, String>(api::pinned(&tid_bg).await)
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
        store.update(cx, |s, cx| match res {
            Ok(list) => {
                let msg = i18n::t(s.lang(), "Đã bỏ ghim tin nhắn", "Message unpinned");
                s.show_toast(msg, false, cx);
                if s.active.as_deref() == Some(tid.as_str()) {
                    s.pinned = list;
                }
                cx.notify();
            }
            Err(e) => s.show_toast(e, true, cx),
        });
    })
    .detach();
}

pub fn star_msg(store: Entity<AppStore>, idx: usize, cx: &mut App) {
    let prepared = store.update(cx, |s, cx| {
        let m = msg_at(s, idx)?;
        let tid = s.active.clone()?;
        let prev = m.starred;
        if let Some(x) = s.messages.get_mut(idx) {
            x.starred = !prev;
        }
        cx.notify();
        Some((tid, m.ts, m.text, prev))
    });
    let Some((tid, ts, text, prev)) = prepared else {
        return;
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        let res = spawn_bg(async move {
            tokio::task::spawn_blocking(move || api::star(&tid, ts, &text))
                .await
                .map_err(|e| e.to_string())?
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
        if let Err(e) = res {
            store.update(cx, |s, cx| {
                if let Some(x) = s.messages.get_mut(idx) {
                    x.starred = prev;
                }
                s.show_toast(e, true, cx);
            });
        }
    })
    .detach();
}

pub fn enter_select_mode(store: Entity<AppStore>, idx: usize, cx: &mut App) {
    store.update(cx, |s, cx| {
        s.msg_menu = None;
        s.menu_more = false;
        s.select_mode = true;
        if !s.selected_msgs.contains(&idx) {
            s.selected_msgs.push(idx);
            s.selected_msgs.sort_unstable();
        }
        cx.notify();
    });
}

pub fn toggle_select_msg(store: Entity<AppStore>, idx: usize, cx: &mut App) {
    store.update(cx, |s, cx| {
        if let Some(pos) = s.selected_msgs.iter().position(|x| *x == idx) {
            s.selected_msgs.remove(pos);
        } else {
            s.selected_msgs.push(idx);
            s.selected_msgs.sort_unstable();
        }
        cx.notify();
    });
}

pub fn exit_select_mode(store: Entity<AppStore>, cx: &mut App) {
    store.update(cx, |s, cx| {
        s.select_mode = false;
        s.selected_msgs.clear();
        cx.notify();
    });
}

pub fn copy_selected_msgs(store: Entity<AppStore>, cx: &mut App) {
    let joined = {
        let s = store.read(cx);
        if s.selected_msgs.is_empty() {
            return;
        }
        let lang = s.lang();
        let mut lines = Vec::new();
        for &idx in &s.selected_msgs {
            let Some(m) = s.messages.get(idx) else {
                continue;
            };
            let body = if m.text.trim().is_empty() {
                api::preview_text(m)
            } else {
                m.text.clone()
            };
            if !body.trim().is_empty() {
                let who = if m.mine {
                    i18n::t(lang, "Bạn", "You").to_string()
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
        lines.join("\n")
    };
    copy_text(store.clone(), joined, cx);
    exit_select_mode(store, cx);
}

pub fn forward_selected_msgs(store: Entity<AppStore>, cx: &mut App) {
    store.update(cx, |s, cx| {
        let mut indices = s.selected_msgs.clone();
        if indices.is_empty() {
            return;
        }
        indices.sort_unstable();
        indices.dedup();
        s.forward_for = None;
        s.forward_batch = Some(indices);
        cx.notify();
    });
}

pub fn forward_batch_now(
    store: Entity<AppStore>,
    indices: Vec<usize>,
    targets: Vec<String>,
    note: String,
    cx: &mut App,
) {
    let (tid, items) = {
        let s = store.read(cx);
        let Some(tid) = s.active.clone() else {
            return;
        };
        if indices.is_empty() || targets.is_empty() {
            return;
        }
        let mut items = Vec::new();
        for idx in indices {
            let Some(m) = s.messages.get(idx) else {
                continue;
            };
            items.push(build_forward_payload(m));
        }
        if items.is_empty() {
            return;
        }
        (tid, items)
    };

    let companion_note = note.trim().to_string();
    let msg_count = items.len();
    let target_count = targets.len();

    cx.spawn(async move |cx: &mut AsyncApp| {
        let targets_bg = targets.clone();
        let (ok_count, last_err) = spawn_bg(async move {
            let mut last_err: Option<String> = None;
            let mut ok_count = 0usize;
            for (payload, msg_type) in &items {
                match api::forward_many(&tid, &targets_bg, payload, msg_type).await {
                    Ok(()) => ok_count += 1,
                    Err(e) => last_err = Some(e),
                }
            }
            if ok_count > 0 && !companion_note.is_empty() {
                for target_id in &targets_bg {
                    let _ = api::send_text(target_id, &companion_note).await;
                }
            }
            for target_id in &targets_bg {
                api::invalidate_thread_msg_cache(target_id);
            }
            (ok_count, last_err)
        })
        .await
        .unwrap_or((0, Some("Task cancelled".into())));

        if ok_count > 0 {
            let active_hit = store.update(cx, |s, cx| {
                s.forward_batch = None;
                s.forward_search.clear();
                s.select_mode = false;
                s.selected_msgs.clear();
                let lang = s.lang();
                let text = if lang.is_en() {
                    format!(
                        "Shared {ok_count}/{msg_count} messages to {target_count} conversations"
                    )
                } else {
                    format!(
                        "Đã chia sẻ {ok_count}/{msg_count} tin nhắn tới {target_count} hội thoại"
                    )
                };
                s.show_toast(text, false, cx);
                s.active
                    .clone()
                    .filter(|aid| targets.iter().any(|t| t == aid))
            });
            if let Some(active_id) = active_hit {
                reload_chat_async(store.clone(), active_id, cx).await;
            }
            load_threads_async(store, cx).await;
        } else {
            store.update(cx, |s, cx| {
                let msg = last_err.unwrap_or_else(|| {
                    i18n::t(s.lang(), "Chia sẻ thất bại", "Share failed").to_string()
                });
                s.show_toast(msg, true, cx);
            });
        }
    })
    .detach();
}

pub fn recall_selected_msgs(store: Entity<AppStore>, cx: &mut App) {
    let prepared = store.update(cx, |s, cx| {
        let tid = s.active.clone()?;
        let targets: Vec<(String, String)> = s
            .selected_msgs
            .iter()
            .filter_map(|&i| s.messages.get(i))
            .filter(|m| m.mine && (!m.id.is_empty() || !m.cli_id.is_empty()))
            .map(|m| (m.id.clone(), m.cli_id.clone()))
            .collect();
        if targets.is_empty() {
            let msg = i18n::t(
                s.lang(),
                "Chỉ có thể thu hồi tin nhắn của chính bạn",
                "Only your own messages can be recalled",
            );
            s.show_toast(msg, true, cx);
            return None;
        }
        s.select_mode = false;
        s.selected_msgs.clear();
        cx.notify();
        Some((tid, targets))
    });
    let Some((tid, targets)) = prepared else {
        return;
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        let tid_bg = tid.clone();
        let ok = spawn_bg(async move {
            let mut ok = 0usize;
            for (mid, cid) in targets {
                if api::recall(&tid_bg, &mid, &cid).await.is_ok() {
                    ok += 1;
                }
            }
            ok
        })
        .await
        .unwrap_or(0);
        if ok > 0 {
            reload_chat_async(store.clone(), tid, cx).await;
            load_threads_async(store, cx).await;
        }
    })
    .detach();
}

pub fn delete_selected_msgs(store: Entity<AppStore>, cx: &mut App) {
    let prepared = store.update(cx, |s, cx| {
        let tid = s.active.clone()?;
        let targets: Vec<(String, String, String)> = s
            .selected_msgs
            .iter()
            .filter_map(|&i| s.messages.get(i))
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
            return None;
        }
        s.select_mode = false;
        s.selected_msgs.clear();
        cx.notify();
        Some((tid, targets))
    });
    let Some((tid, targets)) = prepared else {
        return;
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        let tid_bg = tid.clone();
        let ok = spawn_bg(async move {
            let mut ok = 0usize;
            for (mid, cid, owner) in targets {
                if api::delete_for_me(&tid_bg, &mid, &cid, &owner)
                    .await
                    .is_ok()
                {
                    ok += 1;
                }
            }
            ok
        })
        .await
        .unwrap_or(0);
        if ok > 0 {
            reload_chat_async(store.clone(), tid, cx).await;
            load_threads_async(store, cx).await;
        }
    })
    .detach();
}

pub fn recall_msg(store: Entity<AppStore>, idx: usize, cx: &mut App) {
    let (tid, mid, cid) = {
        let s = store.read(cx);
        let Some(m) = msg_at(s, idx) else { return };
        let Some(tid) = s.active.clone() else {
            return;
        };
        (tid, m.id, m.cli_id)
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        let tid_bg = tid.clone();
        let res = spawn_bg(async move { api::recall(&tid_bg, &mid, &cid).await })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        match res {
            Ok(()) => {
                reload_chat_async(store.clone(), tid, cx).await;
                load_threads_async(store, cx).await;
            }
            Err(e) => store.update(cx, |s, cx| s.show_toast(e, true, cx)),
        }
    })
    .detach();
}

pub fn delete_msg(store: Entity<AppStore>, idx: usize, cx: &mut App) {
    let (tid, mid, cid, owner_uid) = {
        let s = store.read(cx);
        let Some(m) = msg_at(s, idx) else { return };
        let Some(tid) = s.active.clone() else {
            return;
        };
        let owner_uid = if m.mine {
            String::new()
        } else if !m.sender_uid.is_empty() {
            m.sender_uid
        } else {
            tid.clone()
        };
        (tid, m.id, m.cli_id, owner_uid)
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        let tid_bg = tid.clone();
        let res =
            spawn_bg(async move { api::delete_for_me(&tid_bg, &mid, &cid, &owner_uid).await })
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
        match res {
            Ok(()) => {
                reload_chat_async(store.clone(), tid, cx).await;
                load_threads_async(store, cx).await;
            }
            Err(e) => store.update(cx, |s, cx| s.show_toast(e, true, cx)),
        }
    })
    .detach();
}

pub fn save_url_to_cloud_now(store: Entity<AppStore>, url: String, name: String, cx: &mut App) {
    let url = url.trim().to_string();
    if url.is_empty() {
        store.update(cx, |s, cx| {
            let msg = i18n::t(
                s.lang(),
                "Không có URL media để lưu vào Cloud",
                "No media URL to save to Cloud",
            );
            s.show_toast(msg, true, cx);
        });
        return;
    }
    let Some(cloud_id) = resolve_cloud_id(store.read(cx)) else {
        store.update(cx, |s, cx| {
            let msg = i18n::t(
                s.lang(),
                "Chưa tìm thấy hội thoại Cloud / My Documents",
                "Cloud / My Documents chat not found",
            );
            s.show_toast(msg, true, cx);
        });
        return;
    };

    static IN_FLIGHT_CLOUD: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let guard_set = IN_FLIGHT_CLOUD.get_or_init(|| Mutex::new(HashSet::new()));
    let inflight_key = format!("{cloud_id}:{url}");
    if let Ok(mut set) = guard_set.lock() {
        if !set.insert(inflight_key.clone()) {
            return;
        }
    }

    store.update(cx, |s, cx| {
        let msg = i18n::t(
            s.lang(),
            "Đang lưu vào My Documents…",
            "Saving to My Documents…",
        );
        s.show_toast(msg, false, cx);
    });

    cx.spawn(async move |cx: &mut AsyncApp| {
        let cid_bg = cloud_id.clone();
        let res = spawn_bg(async move { api::save_media_to_cloud(&cid_bg, &url, &name).await })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        if let Ok(mut set) = guard_set.lock() {
            set.remove(&inflight_key);
        }
        match res {
            Ok(()) => {
                api::invalidate_thread_msg_cache(&cloud_id);
                let is_active =
                    cx.update(|cx| store.read(cx).active.as_deref() == Some(cloud_id.as_str()));
                if is_active {
                    reload_chat_async(store.clone(), cloud_id, cx).await;
                }
                load_threads_async(store.clone(), cx).await;
                store.update(cx, |s, cx| {
                    let msg = i18n::t(
                        s.lang(),
                        "Đã lưu vào My Documents (Cloud)",
                        "Saved to My Documents (Cloud)",
                    );
                    s.show_toast(msg, false, cx);
                });
            }
            Err(e) => {
                store.update(cx, |s, cx| {
                    let prefix = i18n::t(s.lang(), "Lưu vào Cloud lỗi", "Failed to save to Cloud");
                    s.show_toast(format!("{prefix}: {e}"), true, cx);
                });
            }
        }
    })
    .detach();
}

pub fn forward_many_now(
    store: Entity<AppStore>,
    idx: usize,
    targets: Vec<String>,
    note: String,
    cx: &mut App,
) {
    let prepared = {
        let s = store.read(cx);
        let Some(m) = msg_at(s, idx) else { return };
        let Some(tid) = s.active.clone() else {
            return;
        };
        if targets.is_empty() {
            return;
        }
        let (payload, msg_type) = build_forward_payload(&m);
        let cloud_id = resolve_cloud_id(s);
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
                Some((u, file_name_hint(&a.kind, &a.title, &a.url)))
            }
        });
        (tid, payload, msg_type, is_cloud_only, fallback_media)
    };
    let (tid, payload, msg_type, is_cloud_only, fallback_media) = prepared;
    let count = targets.len();
    let companion_note = note.trim().to_string();

    cx.spawn(async move |cx: &mut AsyncApp| {
        let targets_bg = targets.clone();
        let outcome = spawn_bg(async move {
            match api::forward_many(&tid, &targets_bg, &payload, &msg_type).await {
                Ok(()) => {
                    if !companion_note.is_empty() {
                        for target_id in &targets_bg {
                            let _ = api::send_text(target_id, &companion_note).await;
                        }
                    }
                    for target_id in &targets_bg {
                        api::invalidate_thread_msg_cache(target_id);
                    }
                    Ok(false)
                }
                Err(e) => {
                    if is_cloud_only {
                        if let Some((media_url, media_name)) = fallback_media {
                            if api::save_media_to_cloud(&targets_bg[0], &media_url, &media_name)
                                .await
                                .is_ok()
                            {
                                if !companion_note.is_empty() {
                                    let _ = api::send_text(&targets_bg[0], &companion_note).await;
                                }
                                api::invalidate_thread_msg_cache(&targets_bg[0]);
                                return Ok(true);
                            }
                        }
                    }
                    Err(e)
                }
            }
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));

        match outcome {
            Ok(used_cloud_fallback) => {
                let active_hit = store.update(cx, |s, cx| {
                    s.forward_for = None;
                    s.forward_search.clear();
                    let lang = s.lang();
                    let msg = if used_cloud_fallback {
                        i18n::t(
                            lang,
                            "Đã lưu media vào My Documents (Cloud)",
                            "Saved media to My Documents (Cloud)",
                        )
                        .to_string()
                    } else if is_cloud_only {
                        i18n::t(
                            lang,
                            "Đã lưu vào My Documents (Cloud)",
                            "Saved to My Documents (Cloud)",
                        )
                        .to_string()
                    } else if count == 1 {
                        i18n::t(lang, "Đã chuyển tiếp", "Forwarded").to_string()
                    } else if lang.is_en() {
                        format!("Forwarded to {count} conversations")
                    } else {
                        format!("Đã chuyển tiếp tới {count} hội thoại")
                    };
                    s.show_toast(msg, false, cx);
                    s.active
                        .clone()
                        .filter(|aid| targets.iter().any(|t| t == aid))
                });
                if let Some(active_id) = active_hit {
                    reload_chat_async(store.clone(), active_id, cx).await;
                }
                load_threads_async(store, cx).await;
            }
            Err(e) => {
                store.update(cx, |s, cx| s.show_toast(e, true, cx));
            }
        }
    })
    .detach();
}

pub fn poll_create_now(
    store: Entity<AppStore>,
    group_id: String,
    question: String,
    options: Vec<String>,
    allow_multi: bool,
    allow_add: bool,
    is_anonymous: bool,
    cx: &mut App,
) {
    let q = question.trim().to_string();
    let clean_opts: Vec<String> = options
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if q.is_empty() || clean_opts.len() < 2 {
        store.update(cx, |s, cx| {
            let msg = i18n::t(
                s.lang(),
                "Nhập câu hỏi và ít nhất 2 lựa chọn",
                "Enter a question and at least 2 options",
            );
            s.show_toast(msg, true, cx);
        });
        return;
    }
    cx.spawn(async move |cx: &mut AsyncApp| {
        let gid_bg = group_id.clone();
        let res = spawn_bg(async move {
            api::poll_create(
                &gid_bg,
                &q,
                &clean_opts,
                allow_multi,
                allow_add,
                false,
                is_anonymous,
                0,
            )
            .await
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
        match res {
            Ok(_) => {
                store.update(cx, |s, cx| {
                    s.poll_modal_open = false;
                    s.poll_copy_detail.clear();
                    let msg = i18n::t(
                        s.lang(),
                        "Đã tạo bình chọn mới trong nhóm",
                        "Created new group poll",
                    );
                    s.show_toast(msg, false, cx);
                });
                reload_chat_async(store, group_id, cx).await;
            }
            Err(e) => store.update(cx, |s, cx| s.show_toast(e, true, cx)),
        }
    })
    .detach();
}

pub fn poll_copy_new(store: Entity<AppStore>, poll: api::PollInfo, cx: &mut App) {
    let pid = poll.poll_id;
    store.update(cx, |s, cx| {
        s.poll_prefill = Some(poll);
        s.poll_modal_open = true;
        cx.notify();
    });
    if pid > 0 {
        cx.spawn(async move |cx: &mut AsyncApp| {
            if let Ok(Ok(fresh)) = spawn_bg(async move { api::poll_detail(pid).await }).await {
                if !fresh.options.is_empty() {
                    store.update(cx, |s, cx| {
                        s.poll_prefill = Some(fresh);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }
}

pub fn toggle_msg_hidden_now(store: Entity<AppStore>, idx: usize, hidden: bool, cx: &mut App) {
    let (tid, m) = {
        let s = store.read(cx);
        let Some(m) = msg_at(s, idx) else { return };
        let Some(tid) = s.active.clone() else {
            return;
        };
        (tid, m)
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        let tid_bg = tid.clone();
        let mid_bg = m.id.clone();
        let cid_bg = m.cli_id.clone();
        let ts = m.ts;
        let res = spawn_bg(async move {
            tokio::task::spawn_blocking(move || {
                api::set_message_hidden(&tid_bg, &mid_bg, &cid_bg, ts, hidden)?;
                Ok::<_, String>(api::hidden_or_trashed_messages(500))
            })
            .await
            .map_err(|e| e.to_string())?
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));

        store.update(cx, |s, cx| match res {
            Ok(hidden_cache) => {
                if let Some(x) = s.messages.get_mut(idx) {
                    x.hidden = hidden;
                }
                let tail_start = s.messages.len().saturating_sub(api::THREAD_MSG_CACHE_MAX_LEN);
                api::update_thread_msg_cache(&tid, &s.messages[tail_start..]);
                s.hidden_msgs_cache = hidden_cache;
                let msg = if hidden {
                    i18n::t(
                        s.lang(),
                        "Đã ẩn tin nhắn (bấm biểu tượng Mắt trên thanh chat hoặc vào Thùng rác để xem)",
                        "Message hidden (click the Eye icon on the chat bar or open Trash to view)",
                    )
                } else {
                    i18n::t(s.lang(), "Đã hiển thị lại tin nhắn", "Message unhidden")
                };
                s.show_toast(msg, false, cx);
            }
            Err(e) => s.show_toast(e, true, cx),
        });
    })
    .detach();
}

pub fn trash_msg_now(store: Entity<AppStore>, idx: usize, cx: &mut App) {
    let (tid, m) = {
        let s = store.read(cx);
        let Some(m) = msg_at(s, idx) else { return };
        let Some(tid) = s.active.clone() else {
            return;
        };
        (tid, m)
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        let tid_bg = tid.clone();
        let mid_bg = m.id.clone();
        let cid_bg = m.cli_id.clone();
        let ts = m.ts;
        let res = spawn_bg(async move {
            tokio::task::spawn_blocking(move || {
                api::set_message_trashed(&tid_bg, &mid_bg, &cid_bg, ts, true)?;
                Ok::<_, String>(api::hidden_or_trashed_messages(500))
            })
            .await
            .map_err(|e| e.to_string())?
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));

        store.update(cx, |s, cx| match res {
            Ok(hidden_cache) => {
                if idx < s.messages.len() {
                    s.messages.remove(idx);
                }
                let tail_start = s
                    .messages
                    .len()
                    .saturating_sub(api::THREAD_MSG_CACHE_MAX_LEN);
                api::update_thread_msg_cache(&tid, &s.messages[tail_start..]);
                if let Some(prev) = s
                    .messages
                    .iter()
                    .rev()
                    .find(|m| !m.hidden && m.kind != "chat.delete")
                    .cloned()
                {
                    if let Some(th) = s.threads.iter_mut().find(|t| t.id == tid) {
                        th.last = api::preview_text(&prev);
                        th.last_ts = prev.ts;
                        th.last_mine = prev.mine;
                        th.last_sender = if prev.mine {
                            String::new()
                        } else {
                            prev.sender.clone()
                        };
                    }
                }
                s.hidden_msgs_cache = hidden_cache;
                let msg = i18n::t(
                    s.lang(),
                    "Đã chuyển tin nhắn vào Thùng rác",
                    "Moved message to Trash",
                );
                s.show_toast(msg, false, cx);
            }
            Err(e) => s.show_toast(e, true, cx),
        });
    })
    .detach();
}

const RECALLED_PAGE_SIZE: usize = 40;

pub fn load_recalled_page(store: Entity<AppStore>, reset: bool, cx: &mut App) {
    let before_ts = store.update(cx, |s, cx| {
        if !reset && (s.recalled_loading || !s.recalled_has_more) {
            return Err(());
        }
        s.recalled_loading = true;
        let cursor = if reset {
            None
        } else {
            s.recalled_msgs.last().map(|x| x.ts)
        };
        cx.notify();
        Ok(cursor)
    });
    let Ok(before_ts) = before_ts else {
        return;
    };

    cx.spawn(async move |cx: &mut AsyncApp| {
        let (page, total) = spawn_bg(async move {
            tokio::task::spawn_blocking(move || {
                api::recalled_messages_page(before_ts, RECALLED_PAGE_SIZE)
            })
            .await
            .unwrap_or_default()
        })
        .await
        .unwrap_or_default();

        store.update(cx, |s, cx| {
            let fetched_len = page.len();
            if reset {
                s.recalled_msgs = page;
            } else {
                for item in page {
                    let dup = s.recalled_msgs.iter().any(|x| {
                        x.thread_id == item.thread_id
                            && x.ts == item.ts
                            && x.msg_id == item.msg_id
                            && x.cli_id == item.cli_id
                    });
                    if !dup {
                        s.recalled_msgs.push(item);
                    }
                }
            }
            s.recalled_total = total.max(s.recalled_msgs.len());
            s.recalled_has_more = fetched_len >= RECALLED_PAGE_SIZE && s.recalled_msgs.len() < s.recalled_total;
            s.recalled_loading = false;
            cx.notify();
        });
    })
    .detach();
}

pub fn refresh_hidden_msgs_now(store: Entity<AppStore>, cx: &mut App) {
    load_recalled_page(store.clone(), true, cx);
    cx.spawn(async move |cx: &mut AsyncApp| {
        let items = spawn_bg(async move {
            tokio::task::spawn_blocking(|| api::hidden_or_trashed_messages(300))
                .await
                .unwrap_or_default()
        })
        .await
        .unwrap_or_default();
        store.update(cx, |s, cx| {
            s.hidden_msgs_cache = items;
            cx.notify();
        });
    })
    .detach();
}

pub fn restore_hidden_msg_now(store: Entity<AppStore>, item: api::HiddenMsgItem, cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        let tid = item.thread_id.clone();
        let res = spawn_bg(async move {
            tokio::task::spawn_blocking(move || {
                if item.trashed {
                    api::set_message_trashed(
                        &item.thread_id,
                        &item.msg_id,
                        &item.cli_id,
                        item.ts,
                        false,
                    )?;
                } else {
                    api::set_message_hidden(
                        &item.thread_id,
                        &item.msg_id,
                        &item.cli_id,
                        item.ts,
                        false,
                    )?;
                }
                let cache = api::hidden_or_trashed_messages(500);
                let fresh = api::history_local_fresh(&item.thread_id).ok();
                Ok::<_, String>((cache, fresh))
            })
            .await
            .map_err(|e| e.to_string())?
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));

        store.update(cx, |s, cx| match res {
            Ok((cache, fresh)) => {
                s.hidden_msgs_cache = cache;
                if s.active.as_deref() == Some(tid.as_str()) {
                    if let Some(list) = fresh {
                        s.messages = list;
                    }
                }
                let msg = i18n::t(s.lang(), "Đã khôi phục tin nhắn", "Message restored");
                s.show_toast(msg, false, cx);
            }
            Err(e) => s.show_toast(e, true, cx),
        });
    })
    .detach();
}

// ---------------------------------------------------------------------------
// Tìm kiếm tin nhắn trong hội thoại & nhảy tới tin gốc
// ---------------------------------------------------------------------------

pub fn run_chat_search(store: Entity<AppStore>, q: String, cx: &mut App) {
    let trimmed = q.trim().to_string();
    let prepared = store.update(cx, |s, cx| {
        s.chat_search_q = q;
        if trimmed.is_empty() {
            s.chat_search_hits.clear();
            s.chat_search_idx = 0;
            cx.notify();
            return None;
        }
        let tid = s.active.clone()?;
        cx.notify();
        Some((tid, s.messages.clone()))
    });
    let Some((tid, local_msgs)) = prepared else {
        return;
    };
    let q_lower = trimmed.to_lowercase();

    cx.spawn(async move |cx: &mut AsyncApp| {
        // Debounce 140ms tránh bắn truy vấn SQLite trên từng phím gõ khi tìm trong hội thoại.
        cx.background_executor()
            .timer(Duration::from_millis(140))
            .await;
        let still_same = cx.update(|cx| {
            let s = store.read(cx);
            s.chat_search_q.trim() == trimmed && s.active.as_deref() == Some(tid.as_str())
        });
        if !still_same {
            return;
        }
        let tid_bg = tid.clone();
        let trimmed_bg = trimmed.clone();
        let hits = spawn_bg(async move {
            let mut hits = api::search_messages(Some(&tid_bg), &trimmed_bg, 60).await;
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
                        thread_id: tid_bg.clone(),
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
            hits
        })
        .await
        .unwrap_or_default();

        let first = store.update(cx, |s, cx| {
            if s.chat_search_q.trim() != trimmed || s.active.as_deref() != Some(tid.as_str()) {
                return None;
            }
            let first = hits.first().cloned();
            s.chat_search_hits = hits;
            s.chat_search_idx = 0;
            cx.notify();
            first
        });
        if let Some(h) = first {
            cx.update(|cx| jump_to(store, h.msg_id, h.cli_id, h.ts, cx));
        }
    })
    .detach();
}

pub fn chat_search_step(store: Entity<AppStore>, delta: isize, cx: &mut App) {
    let hit = store.update(cx, |s, cx| {
        if s.chat_search_hits.is_empty() {
            return None;
        }
        let cur = s.chat_search_idx as isize;
        let len = s.chat_search_hits.len() as isize;
        let next = (cur + delta).rem_euclid(len) as usize;
        s.chat_search_idx = next;
        cx.notify();
        s.chat_search_hits.get(next).cloned()
    });
    if let Some(h) = hit {
        jump_to(store, h.msg_id, h.cli_id, h.ts, cx);
    }
}

fn scroll_and_flash(store: Entity<AppStore>, idx: usize, ts: i64, cx: &mut App) {
    let flash = store.update(cx, |s, cx| {
        s.at_bottom = false;
        let flash = s.messages.get(idx).map(|m| m.ts).unwrap_or(ts);
        cx.emit(AppEvent::ScrollChatToIndex(idx));
        if flash > 0 {
            s.flash_ts = flash;
        }
        cx.notify();
        flash
    });
    if flash > 0 {
        cx.spawn(async move |cx: &mut AsyncApp| {
            cx.background_executor()
                .timer(Duration::from_millis(2700))
                .await;
            store.update(cx, |s, cx| {
                if s.flash_ts == flash {
                    s.flash_ts = 0;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

pub fn jump_to(store: Entity<AppStore>, msg_id: String, cli_id: String, ts: i64, cx: &mut App) {
    jump_to_with_preview(store, msg_id, cli_id, ts, None, cx);
}

/// Nhảy tới tin nhắn gốc (tự nạp tối đa 10 trang lịch sử cũ hơn nếu cần) + bật glow highlight;
/// nếu không tìm thấy và có `fallback` -> mở Modal xem nội dung tin.
pub fn jump_to_with_preview(
    store: Entity<AppStore>,
    msg_id: String,
    cli_id: String,
    ts: i64,
    fallback: Option<MsgPreviewModalState>,
    cx: &mut App,
) {
    if let Some(i) = find_msg_pos(&store.read(cx).messages, &msg_id, &cli_id, ts) {
        scroll_and_flash(store, i, ts, cx);
        return;
    }
    let Some(tid) = store.read(cx).active.clone() else {
        if let Some(fb) = fallback {
            store.update(cx, |s, cx| {
                s.msg_preview_modal = Some(fb);
                cx.notify();
            });
        }
        return;
    };
    if ts <= 0 && msg_id.is_empty() && cli_id.is_empty() {
        store.update(cx, |s, cx| {
            if let Some(fb) = fallback {
                s.msg_preview_modal = Some(fb);
                cx.notify();
            } else {
                let msg = i18n::t(
                    s.lang(),
                    "Tin nhắn không có trong trang hiện tại",
                    "Message is not on the current page",
                );
                s.show_toast(msg, true, cx);
            }
        });
        return;
    }

    let initial_merged = store.read(cx).messages.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        // Nhánh nhanh O(log N): nếu có `ts > 0`, mở trực tiếp cửa sổ quanh `ts`
        // bằng 1 truy vấn SQLite duy nhất (`history_around`) thay vì cuộn từng trang.
        if ts > 0 {
            let tid_fast = tid.clone();
            if let Ok(Ok((mut win, has_older, has_newer))) =
                spawn_bg(async move { api::history_around(&tid_fast, ts, 35, 35).await }).await
            {
                dedupe_messages(&mut win);
                if let Some(i) = find_msg_pos(&win, &msg_id, &cli_id, ts) {
                    let still_active =
                        cx.update(|cx| store.read(cx).active.as_deref() == Some(tid.as_str()));
                    if !still_active {
                        return;
                    }
                    store.update(cx, |s, cx| {
                        s.messages = win;
                        s.has_older = has_older;
                        s.has_newer = has_newer;
                        s.at_bottom = !has_newer;
                        s.loading_chat = false;
                        cx.notify();
                    });
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                    cx.update(|cx| scroll_and_flash(store, i, ts, cx));
                    return;
                }
            }
        }

        let tid_bg = tid.clone();
        let mid_bg = msg_id.clone();
        let cid_bg = cli_id.clone();
        let (merged, exhausted) = spawn_bg(async move {
            let mut merged = initial_merged;
            let mut exhausted = false;
            for _ in 0..10 {
                let Some(oldest) = merged.first().map(|m| m.ts) else {
                    break;
                };
                if ts > 0 && oldest <= ts {
                    break;
                }
                let Ok(older) = api::history_before(&tid_bg, oldest).await else {
                    break;
                };
                if older.is_empty() {
                    exhausted = true;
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
                if find_msg_pos(&merged, &mid_bg, &cid_bg, ts).is_some() {
                    break;
                }
            }
            (merged, exhausted)
        })
        .await
        .unwrap_or_else(|_| (Vec::new(), false));

        let still_active = cx.update(|cx| store.read(cx).active.as_deref() == Some(tid.as_str()));
        if !still_active {
            return;
        }
        if exhausted {
            store.update(cx, |s, cx| {
                s.has_older = false;
                cx.notify();
            });
        }
        if let Some(i) = find_msg_pos(&merged, &msg_id, &cli_id, ts) {
            store.update(cx, |s, cx| {
                s.messages = merged;
                cx.notify();
            });
            cx.background_executor()
                .timer(Duration::from_millis(60))
                .await;
            cx.update(|cx| scroll_and_flash(store, i, ts, cx));
        } else {
            store.update(cx, |s, cx| {
                if let Some(fb) = fallback {
                    s.msg_preview_modal = Some(fb);
                    cx.notify();
                } else {
                    let msg = i18n::t(
                        s.lang(),
                        "Tin nhắn nằm quá xa hoặc đã bị xoá",
                        "Message is too far back or has been deleted",
                    );
                    s.show_toast(msg, true, cx);
                }
            });
        }
    })
    .detach();
}

/// Quay tức thì từ cửa sổ lịch sử cũ (`has_newer == true`) về các tin nhắn mới nhất.
pub fn jump_to_latest(store: Entity<AppStore>, cx: &mut App) {
    let tid_opt = store.update(cx, |s, cx| {
        let tid = s.active.clone()?;
        s.has_newer = false;
        s.at_bottom = true;
        s.unread_below = 0;
        if let Ok(mut local) = api::history_instant(&tid) {
            dedupe_messages(&mut local);
            s.has_older = local.len() >= INITIAL_CHAT_LIMIT;
            s.messages = local;
        }
        s.scroll_seq = s.scroll_seq.wrapping_add(1);
        cx.emit(AppEvent::ScrollChatBottom);
        cx.notify();
        Some(tid)
    });
    if tid_opt.is_some() {
        mark_active_read_now(store, cx);
    }
}

// ---------------------------------------------------------------------------
// Nhắc hẹn (Reminders) & Giao việc (Todos)
// ---------------------------------------------------------------------------

pub fn reminder_now(store: Entity<AppStore>, cx: &mut App) {
    let prepared = store.update(cx, |s, cx| {
        let tid = s.active.clone()?;
        let title = s.reminder_title.trim().to_string();
        if title.is_empty() {
            let msg = i18n::t(s.lang(), "Nhập nội dung nhắc hẹn", "Enter reminder content");
            s.show_toast(msg, true, cx);
            return None;
        }
        let delay_mins = s.reminder_delay_mins.max(1);
        let start_ms = now_ms() + delay_mins * 60_000;
        Some((tid, title, start_ms))
    });
    let Some((tid, title, start_ms)) = prepared else {
        return;
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        let tid_bg = tid.clone();
        let res = spawn_bg(async move {
            api::reminder_create_at(&tid_bg, &title, start_ms).await?;
            Ok::<_, String>(api::reminders(&tid_bg).await)
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
        match res {
            Ok(list) => {
                store.update(cx, |s, cx| {
                    s.reminder_title.clear();
                    if s.active.as_deref() == Some(tid.as_str()) {
                        s.reminders = list;
                    }
                    let msg = i18n::t(s.lang(), "Đã tạo nhắc hẹn", "Reminder created");
                    s.show_toast(msg, false, cx);
                });
                cx.update(|cx| load_notifications_now(store, cx));
            }
            Err(e) => store.update(cx, |s, cx| s.show_toast(e, true, cx)),
        }
    })
    .detach();
}

pub fn reminder_remove_now(store: Entity<AppStore>, rid: String, cx: &mut App) {
    let Some(tid) = store.read(cx).active.clone() else {
        return;
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        let tid_bg = tid.clone();
        let res = spawn_bg(async move {
            api::reminder_remove(&tid_bg, &rid).await?;
            Ok::<_, String>(api::reminders(&tid_bg).await)
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
        match res {
            Ok(list) => {
                store.update(cx, |s, cx| {
                    if s.active.as_deref() == Some(tid.as_str()) {
                        s.reminders = list;
                    }
                    let msg = i18n::t(s.lang(), "Đã xoá nhắc hẹn", "Reminder deleted");
                    s.show_toast(msg, false, cx);
                });
                cx.update(|cx| load_notifications_now(store, cx));
            }
            Err(e) => store.update(cx, |s, cx| s.show_toast(e, true, cx)),
        }
    })
    .detach();
}

pub fn load_todos_now(store: Entity<AppStore>, cx: &mut App) {
    let busy = store.update(cx, |s, cx| {
        if s.todo_loading {
            true
        } else {
            s.todo_loading = true;
            cx.notify();
            false
        }
    });
    if busy {
        return;
    }
    cx.spawn(async move |cx: &mut AsyncApp| {
        let res = spawn_bg(api::todo_list())
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        store.update(cx, |s, cx| {
            match res {
                Ok(list) => s.todos = list,
                Err(e) if e.contains("-69") => s.todos.clear(),
                Err(e) => {
                    let prefix = i18n::t(s.lang(), "Tải giao việc", "Load tasks failed");
                    s.show_toast(format!("{prefix}: {e}"), true, cx);
                }
            }
            s.todo_loading = false;
            cx.notify();
        });
    })
    .detach();
}

pub fn todo_create_now(
    store: Entity<AppStore>,
    content: String,
    tid: Option<String>,
    cx: &mut App,
) {
    let content = content.trim().to_string();
    if content.is_empty() {
        store.update(cx, |s, cx| {
            let msg = i18n::t(s.lang(), "Nhập nội dung công việc", "Enter task content");
            s.show_toast(msg, true, cx);
        });
        return;
    }
    let me = store.read(cx).my_uid.clone();
    let assignees = if me.is_empty() { vec![] } else { vec![me] };
    cx.spawn(async move |cx: &mut AsyncApp| {
        let res =
            spawn_bg(
                async move { api::todo_create(&content, &assignees, 0, tid.as_deref()).await },
            )
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        match res {
            Ok(()) => {
                store.update(cx, |s, cx| {
                    s.todo_draft.clear();
                    let msg = i18n::t(s.lang(), "Đã giao việc mới", "Task created");
                    s.show_toast(msg, false, cx);
                });
                cx.update(|cx| load_todos_now(store, cx));
            }
            Err(e) => store.update(cx, |s, cx| s.show_toast(e, true, cx)),
        }
    })
    .detach();
}

pub fn todo_toggle_now(store: Entity<AppStore>, id: String, done: bool, cx: &mut App) {
    store.update(cx, |s, cx| {
        if let Some(t) = s.todos.iter_mut().find(|x| x.id == id) {
            t.done = done;
            cx.notify();
        }
    });
    cx.spawn(async move |cx: &mut AsyncApp| {
        let res = spawn_bg(async move { api::todo_set_done(&id, done).await })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        if let Err(e) = res {
            store.update(cx, |s, cx| s.show_toast(e, true, cx));
            cx.update(|cx| load_todos_now(store, cx));
        }
    })
    .detach();
}

pub fn todo_delete_now(store: Entity<AppStore>, id: String, cx: &mut App) {
    store.update(cx, |s, cx| {
        s.todos.retain(|x| x.id != id);
        cx.notify();
    });
    cx.spawn(async move |cx: &mut AsyncApp| {
        let res = spawn_bg(async move { api::todo_delete(&id).await })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        match res {
            Ok(()) => {
                store.update(cx, |s, cx| {
                    let msg = i18n::t(s.lang(), "Đã xoá công việc", "Task deleted");
                    s.show_toast(msg, false, cx);
                });
            }
            Err(e) => {
                store.update(cx, |s, cx| s.show_toast(e, true, cx));
                cx.update(|cx| load_todos_now(store, cx));
            }
        }
    })
    .detach();
}

pub fn todo_from_msg(store: Entity<AppStore>, idx: usize, cx: &mut App) {
    let (content, tid) = {
        let s = store.read(cx);
        let Some(m) = msg_at(s, idx) else { return };
        let content = if m.text.trim().is_empty() {
            api::preview_text(&m)
        } else {
            m.text.chars().take(180).collect()
        };
        (content, s.active.clone())
    };
    todo_create_now(store, content, tid, cx);
}

// ---------------------------------------------------------------------------
// Copy, trả lời, chi tiết trạng thái tin, nhắc hẹn nhanh, tải/mở tệp, Lightbox
// ---------------------------------------------------------------------------

pub fn copy_text(store: Entity<AppStore>, text: String, cx: &mut App) {
    let ok = copy_to_clipboard(&text);
    store.update(cx, |s, cx| {
        let msg = if ok {
            i18n::t(s.lang(), "Đã copy tin nhắn", "Copied to clipboard")
        } else {
            i18n::t(
                s.lang(),
                "Không copy được vào clipboard",
                "Could not copy to clipboard",
            )
        };
        s.show_toast(msg, !ok, cx);
    });
}

pub fn reply_to_msg(store: Entity<AppStore>, idx: usize, cx: &mut App) {
    store.update(cx, |s, cx| {
        let Some(m) = msg_at(s, idx) else { return };
        if m.text.trim().is_empty() && m.attachment.is_none() && m.sticker.is_none() {
            return;
        }
        s.sticker_open = false;
        s.reply_to = Some(m);
        cx.emit(AppEvent::FocusComposer);
        cx.notify();
    });
}

pub fn open_msg_detail(store: Entity<AppStore>, idx: usize, cx: &mut App) {
    let prepared = store.update(cx, |s, cx| {
        let tid = s.active.clone()?;
        let is_group = s
            .threads
            .iter()
            .find(|t| t.id == tid)
            .map(|t| t.group)
            .unwrap_or(false);
        let cached = api::get_msg_status_cached(&tid);
        let member_ids: Vec<String> = if s.group_info.id == tid {
            s.group_info
                .members
                .iter()
                .map(|m| m.uid.clone())
                .filter(|id| !id.is_empty())
                .collect()
        } else {
            Vec::new()
        };
        s.msg_detail = Some(MsgDetailState {
            idx,
            loading: true,
            entries: cached,
            error: None,
        });
        cx.notify();
        Some((tid, is_group, member_ids))
    });
    let Some((tid, is_group, mut member_ids)) = prepared else {
        return;
    };

    cx.spawn(async move |cx: &mut AsyncApp| {
        let tid_bg = tid.clone();
        let (loaded_gi, status_res) = spawn_bg(async move {
            let mut loaded_gi = None;
            if is_group && member_ids.is_empty() {
                let gi = api::group_info(&tid_bg).await;
                member_ids = gi
                    .members
                    .iter()
                    .map(|m| m.uid.clone())
                    .filter(|id| !id.is_empty())
                    .collect();
                loaded_gi = Some(gi);
            }
            let res = api::get_msg_status(&tid_bg, &member_ids).await;
            (loaded_gi, res)
        })
        .await
        .unwrap_or_else(|e| (None, Err(e.to_string())));

        store.update(cx, |s, cx| {
            if let Some(gi) = loaded_gi {
                if s.active.as_deref() == Some(tid.as_str()) {
                    s.group_info = gi;
                }
            }
            match status_res {
                Ok(entries) => {
                    let max_seen = entries.iter().map(|e| e.seen_msg_id).max().unwrap_or(0);
                    let max_deliv = entries.iter().map(|e| e.deliver_msg_id).max().unwrap_or(0);
                    if max_seen > 0 || max_deliv > 0 {
                        for m in s.messages.iter_mut() {
                            if !m.mine {
                                continue;
                            }
                            if let Ok(mid) = m.id.trim().parse::<i64>() {
                                if mid > 0 {
                                    let seen = max_seen > 0 && mid <= max_seen;
                                    let deliv = seen || (max_deliv > 0 && mid <= max_deliv);
                                    if seen {
                                        m.seen = true;
                                    }
                                    if deliv {
                                        m.delivered = true;
                                    }
                                }
                            }
                        }
                    }
                    if let Some(cur) = s.msg_detail.as_ref() {
                        if cur.idx == idx {
                            s.msg_detail = Some(MsgDetailState {
                                idx,
                                loading: false,
                                entries,
                                error: None,
                            });
                        }
                    }
                }
                Err(e) => {
                    if let Some(cur) = s.msg_detail.as_mut() {
                        if cur.idx == idx {
                            cur.loading = false;
                            cur.error = Some(e);
                        }
                    }
                }
            }
            cx.notify();
        });
    })
    .detach();
}

/// Tải/đọc ảnh gốc từ cache hoặc CDN, xoay theo `rot` (0/90/180/270) nếu cần và ghi vào clipboard.
pub fn copy_image_url_now(store: Entity<AppStore>, url: String, rot: u32, cx: &mut App) {
    let clean = url.trim().to_string();
    if clean.is_empty() {
        return;
    }
    cx.spawn(async move |cx: &mut AsyncApp| {
        let res: Result<(), String> = spawn_bg(async move {
            let raw_bytes: Vec<u8> = if clean.starts_with("http://")
                || clean.starts_with("https://")
                || clean.starts_with("zasset://")
                || clean.starts_with("/zasset/")
            {
                api::photo_thumb_bytes(&clean, 0)
                    .await
                    .ok_or_else(|| "Không tải được dữ liệu hình ảnh".to_string())?
            } else {
                let path_str = clean.strip_prefix("file://").unwrap_or(&clean);
                tokio::fs::read(path_str)
                    .await
                    .map_err(|e| e.to_string())?
            };
            tokio::task::spawn_blocking(move || {
                let mut dyn_img =
                    image::load_from_memory(&raw_bytes).map_err(|e| e.to_string())?;
                dyn_img = match rot % 360 {
                    90 => dyn_img.rotate90(),
                    180 => dyn_img.rotate180(),
                    270 => dyn_img.rotate270(),
                    _ => dyn_img,
                };
                let rgba = dyn_img.to_rgba8();
                let (w, h) = rgba.dimensions();
                let mut png_buf = Vec::new();
                {
                    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
                    use image::ImageEncoder as _;
                    let enc = PngEncoder::new_with_quality(
                        &mut png_buf,
                        CompressionType::Fast,
                        FilterType::Sub,
                    );
                    enc.write_image(&rgba, w, h, image::ExtendedColorType::Rgba8)
                        .map_err(|e| e.to_string())?;
                }
                if copy_image_to_clipboard(&png_buf, w as usize, h as usize, rgba.into_raw()) {
                    Ok(())
                } else {
                    Err("Không ghi được hình ảnh vào clipboard".to_string())
                }
            })
            .await
            .map_err(|e| e.to_string())?
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));

        store.update(cx, |s, cx| match res {
            Ok(()) => s.show_toast(
                i18n::t(s.lang(), "Đã sao chép hình ảnh", "Image copied to clipboard"),
                false,
                cx,
            ),
            Err(e) => s.show_toast(e, true, cx),
        });
    })
    .detach();
}

pub fn copy_msg(store: Entity<AppStore>, idx: usize, cx: &mut App) {
    let target = {
        let s = store.read(cx);
        let Some(m) = msg_at(s, idx) else { return };
        if let Some(att) = m
            .attachment
            .as_ref()
            .filter(|a| matches!(a.kind.as_str(), "image" | "gif"))
        {
            let img_url = if !att.url.trim().is_empty() {
                att.url.clone()
            } else if !att.href.trim().is_empty() {
                att.href.clone()
            } else {
                att.thumb.clone()
            };
            if !img_url.trim().is_empty() {
                let rot = crate::ui::media::rot_get(&s.media_rot, &img_url);
                Some(Ok((img_url, rot)))
            } else {
                None
            }
        } else {
            let text = if m.text.trim().is_empty() {
                api::preview_text(&m)
            } else {
                m.text
            };
            Some(Err(text))
        }
    };
    match target {
        Some(Ok((img_url, rot))) => copy_image_url_now(store, img_url, rot, cx),
        Some(Err(text)) => copy_text(store, text, cx),
        None => {}
    }
}

pub fn remind_msg(store: Entity<AppStore>, idx: usize, cx: &mut App) {
    let (tid, title) = {
        let s = store.read(cx);
        let Some(m) = msg_at(s, idx) else { return };
        let Some(tid) = s.active.clone() else {
            return;
        };
        let title = if m.text.trim().is_empty() {
            api::preview_text(&m)
        } else {
            m.text
        };
        (tid, title)
    };
    let start = now_ms() + 10 * 60 * 1000;
    cx.spawn(async move |cx: &mut AsyncApp| {
        let tid_bg = tid.clone();
        let res = spawn_bg(async move { api::reminder_create_at(&tid_bg, &title, start).await })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        match res {
            Ok(()) => {
                let show_info = store.update(cx, |s, cx| {
                    let msg = i18n::t(
                        s.lang(),
                        "Đã tạo nhắc hẹn sau 10 phút",
                        "Reminder set for 10 minutes from now",
                    );
                    s.show_toast(msg, false, cx);
                    s.show_info
                });
                if show_info {
                    let tid_r = tid.clone();
                    let list = spawn_bg(async move { api::reminders(&tid_r).await })
                        .await
                        .unwrap_or_default();
                    store.update(cx, |s, cx| {
                        if s.active.as_deref() == Some(tid.as_str()) {
                            s.reminders = list;
                            cx.notify();
                        }
                    });
                }
            }
            Err(e) => store.update(cx, |s, cx| s.show_toast(e, true, cx)),
        }
    })
    .detach();
}

/// Lưu tệp ra thư mục người dùng chọn qua hộp thoại Save As gốc của OS:
/// - Mặc định trỏ sẵn vào thư mục Download đã chọn (hoặc tự nhận diện `Downloads` của OS).
/// - Nếu đã trùng tên trong thư mục đích, tự động gợi ý `ten (1).ext`, `ten (2).ext`…
/// - Nếu tệp đã có trong kho tài khoản (`accounts/<uid>/files/...`) thì copy tức thì không tải mạng lại;
///   chưa có thì stream trực tiếp không giới hạn dung lượng.
pub fn download_file_save_as(store: Entity<AppStore>, url: String, name: String, cx: &mut App) {
    let url = url.trim().to_string();
    if url.is_empty() {
        store.update(cx, |s, cx| {
            let msg = i18n::t(
                s.lang(),
                "Tin nhắn không có link để tải tệp",
                "Message has no link to download file",
            );
            s.show_toast(msg, true, cx);
        });
        return;
    }
    let name_clean = if name.trim().is_empty() {
        file_name_hint("file", "", &url)
    } else {
        name.trim().to_string()
    };
    let lang = store.read(cx).lang();
    let dlg_title = i18n::t(lang, "Lưu tệp về máy", "Save file as").to_string();

    cx.spawn(async move |cx: &mut AsyncApp| {
        let default_dir = crate::system::window_state::effective_download_dir();
        let suggested = api::next_download_file_name(&default_dir, &name_clean);
        let picked = spawn_bg(async move {
            crate::app::save_file_dialog_native(&dlg_title, &default_dir, &suggested).await
        })
        .await
        .ok()
        .flatten();
        let Some(dest_path) = picked else {
            return;
        };

        let (started, active_tid) = store.update(cx, |s, cx| {
            if s.downloading_files.contains(&url) {
                return (false, String::new());
            }
            s.downloading_files.insert(url.clone());
            let tid = s.active.clone().unwrap_or_default();
            cx.notify();
            (true, tid)
        });
        if !started {
            return;
        }

        let url_bg = url.clone();
        let dest_bg = dest_path.clone();
        let tid_bg = active_tid.clone();
        let res = spawn_bg(async move {
            api::export_media_to_path(&tid_bg, &url_bg, &dest_bg).await
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));

        let reload_info = store.update(cx, |s, cx| {
            s.downloading_files.remove(&url);
            match res {
                Ok(saved_path) => {
                    // Cập nhật `saved_files` để bubble & Info sidebar chuyển ngay sang "Đã tải"
                    // với nút Mở tệp / Mở thư mục trỏ thẳng tới file vừa lưu trong Downloads!
                    s.saved_files.insert(url, saved_path.clone());
                    let fname = Path::new(&saved_path)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or(name_clean);
                    let prefix = i18n::t(s.lang(), "Đã lưu", "Saved");
                    s.show_toast(format!("{prefix}: {fname}"), false, cx);
                    s.show_info
                }
                Err(e) => {
                    s.show_toast(e, true, cx);
                    false
                }
            }
        });
        if reload_info {
            cx.update(|cx| load_info_now(store, cx));
        }
    })
    .detach();
}

/// Luồng tải & mở tệp thống nhất toàn app:
/// - `open_after == true` (click trực tiếp vào tệp): lưu thẳng vào kho riêng của tài khoản
///   (`accounts/<uid>/files/<thread_id>/<key>/<tên_gốc>`) rồi mở ngay bằng ứng dụng mặc định.
/// - `open_after == false` (bấm nút tải `⬇` / chuột phải "Lưu về máy"): mở Save Dialog trỏ sẵn
///   vào thư mục Download mặc định với tên gợi ý tự đánh số `(n+1)` nếu trùng.
pub fn open_or_download_file(
    store: Entity<AppStore>,
    url: String,
    name: String,
    known_local: String,
    open_after: bool,
    cx: &mut App,
) {
    if !open_after {
        download_file_save_as(store, url, name, cx);
        return;
    }

    let known = known_local.trim().to_string();
    if !known.is_empty() && Path::new(&known).exists() {
        if !url.trim().is_empty() {
            store.update(cx, |s, cx| {
                s.saved_files.insert(url.trim().to_string(), known.clone());
                cx.notify();
            });
        }
        open_local(&known);
        return;
    }

    let url = url.trim().to_string();
    if url.is_empty() {
        store.update(cx, |s, cx| {
            let msg = i18n::t(
                s.lang(),
                "Tin nhắn không có link để tải tệp",
                "Message has no link to download file",
            );
            s.show_toast(msg, true, cx);
        });
        return;
    }

    if let Some(existing) = store.read(cx).saved_files.get(&url).cloned() {
        if !existing.is_empty() && Path::new(&existing).exists() {
            open_local(&existing);
            return;
        }
    }

    let (started, active_tid) = store.update(cx, |s, cx| {
        if s.downloading_files.contains(&url) {
            return (false, String::new());
        }
        s.downloading_files.insert(url.clone());
        let tid = s.active.clone().unwrap_or_default();
        cx.notify();
        (true, tid)
    });
    if !started {
        return;
    }

    let name_clean = if name.trim().is_empty() {
        file_name_hint("file", "", &url)
    } else {
        name.trim().to_string()
    };

    cx.spawn(async move |cx: &mut AsyncApp| {
        let url_bg = url.clone();
        let name_bg = name_clean.clone();
        let tid_bg = active_tid.clone();
        let res = spawn_bg(async move {
            if let Some(local) = api::lookup_saved_file(&name_bg, &url_bg).await {
                if !local.is_empty() && Path::new(&local).exists() {
                    return Ok((local, true));
                }
            }
            let path = api::save_media_for_thread(&tid_bg, "", "", &url_bg, &name_bg).await?;
            Ok::<_, String>((path, false))
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));

        let reload_info = store.update(cx, |s, cx| {
            s.downloading_files.remove(&url);
            match res {
                Ok((path, from_cache)) => {
                    s.saved_files.insert(url, path.clone());
                    open_local(&path);
                    if !from_cache {
                        let prefix = i18n::t(s.lang(), "Đã tải", "Downloaded");
                        s.show_toast(format!("{prefix}: {name_clean}"), false, cx);
                        s.show_info
                    } else {
                        cx.notify();
                        false
                    }
                }
                Err(e) => {
                    s.show_toast(e, true, cx);
                    false
                }
            }
        });
        if reload_info {
            cx.update(|cx| load_info_now(store, cx));
        }
    })
    .detach();
}

pub fn view_outside(store: Entity<AppStore>, url: String, name: String, cx: &mut App) {
    open_or_download_file(store, url, name, String::new(), true, cx);
}

/// Lưu góc xoay của ảnh vào state + file JSON (`media-rot.json`).
pub fn media_rot_store(store: Entity<AppStore>, key: &str, deg: u32, cx: &mut App) {
    if key.trim().is_empty() {
        return;
    }
    let snapshot = store.update(cx, |s, cx| {
        rot_set(&mut s.media_rot, key, deg);
        cx.notify();
        s.media_rot.clone()
    });
    save_media_rot_to_disk(snapshot);
}

/// Mở Lightbox media + lazy-hydrate toàn bộ kho ảnh/video lịch sử của hội thoại ở nền.
pub fn open_media_lightbox(store: Entity<AppStore>, clicked: LightboxItem, cx: &mut App) {
    let (active_tid, need_hydrate) = store.update(cx, |s, cx| {
        let active_tid = s.active.clone().unwrap_or_default();
        let cached_media = if !s.media.photos.is_empty() {
            s.media.photos.clone()
        } else if !active_tid.is_empty() {
            api::media_cached(&active_tid)
                .map(|m| m.photos)
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let (items, index) =
            crate::app::store::build_lightbox_gallery(&cached_media, &s.messages, &clicked);
        s.close_popovers();
        s.hovered_msg_idx = None;
        s.lightbox = Some(LightboxState { items, index });
        cx.notify();
        let need_hydrate = !active_tid.is_empty() && cached_media.is_empty();
        (active_tid, need_hydrate)
    });

    if need_hydrate {
        cx.spawn(async move |cx: &mut AsyncApp| {
            let tid_bg = active_tid.clone();
            let full_media = spawn_bg(async move { api::media(&tid_bg).await })
                .await
                .unwrap_or_default();
            if full_media.photos.is_empty() {
                return;
            }
            store.update(cx, |s, cx| {
                if s.active.as_deref() != Some(active_tid.as_str()) {
                    return;
                }
                if s.media.photos.is_empty() {
                    s.media = full_media.clone();
                }
                if let Some(lb) = s.lightbox.clone() {
                    if let Some(cur_item) = lb.items.get(lb.index).cloned() {
                        let (merged, new_idx) = crate::app::store::build_lightbox_gallery(
                            &full_media.photos,
                            &s.messages,
                            &cur_item,
                        );
                        if merged.len() > lb.items.len() {
                            s.lightbox = Some(LightboxState {
                                items: merged,
                                index: new_idx,
                            });
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
