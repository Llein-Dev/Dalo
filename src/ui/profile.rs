//! Profile view "tunnel" — dựng thông tin profile từ dữ liệu thread **có sẵn**
//! (threads / messages / media / group_info): identity, lịch sử tin nhắn,
//! ảnh/video, file, link. Không gọi API mới, không bịa dữ liệu: thiếu gì thì
//! section rỗng với nhãn "chưa có".

use crate::api;

/// Loại profile: ảnh hưởng section + action (OA không gọi, nhóm có member…).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ProfileKind {
    User,
    Group,
    Oa,
}

impl ProfileKind {
    pub fn of_thread(t: &api::Thread) -> Self {
        if t.oa {
            ProfileKind::Oa
        } else if t.group {
            ProfileKind::Group
        } else {
            ProfileKind::User
        }
    }
}

// ---------------------------------------------------------------------------
// Lịch sử tin nhắn
// ---------------------------------------------------------------------------

/// Một dòng trong "Lịch sử tin nhắn" của panel.
#[allow(dead_code)]
#[derive(Clone, PartialEq, Debug)]
pub struct HistoryItem {
    /// Preview text: text thô hoặc placeholder "[Ảnh]"/"[Sticker]"…
    pub label: String,
    /// "Bạn" với tin mình; tên người gửi với nhóm; rỗng với 1-1.
    pub who: String,
    pub ts: i64,
    /// Index tin gốc trong `ui.messages` — để nhảy tới khi bấm.
    pub idx: usize,
}

/// Link trích từ tin nhắn (preview link như Zalo).
#[derive(Clone, PartialEq, Debug)]
pub struct LinkItem {
    pub url: String,
    /// Nhãn gọn: host + path rút ngắn.
    pub label: String,
}

// ---------------------------------------------------------------------------
// Identity
// ---------------------------------------------------------------------------

/// Dòng phụ dưới tên: presence 1-1 → "N thành viên" nhóm → nhãn OA → ID.
pub fn identity_sub(t: &api::Thread, group_total: i64) -> String {
    match ProfileKind::of_thread(t) {
        ProfileKind::Oa => crate::i18n::tr("Tài khoản Zalo OA", "Zalo Official Account").to_string(),
        ProfileKind::Group => {
            if group_total > 0 {
                format!("{group_total} {}", crate::i18n::tr("thành viên", "members"))
            } else {
                crate::i18n::tr("Nhóm", "Group").to_string()
            }
        }
        ProfileKind::User => {
            let presence = crate::ui::common::presence_text(&t.presence);
            if !presence.is_empty() {
                presence.to_string()
            } else if t.presence.starts_with("Truy cập")
                || t.presence.starts_with("Active ")
                || t.presence.starts_with("Last seen ")
            {
                t.presence.clone()
            } else {
                crate::i18n::tr("Tài khoản Zalo", "Zalo Account").to_string()
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Lịch sử tin nhắn
// ---------------------------------------------------------------------------

/// Preview text của tin: text thô, nếu không thì suy từ attachment/sticker.
/// Thuần — dùng cho panel + test.
#[allow(dead_code)]
pub fn message_preview(m: &api::Message) -> String {
    let text = m.text.trim();
    if !text.is_empty() {
        return text.to_string();
    }
    if m.sticker.is_some() {
        return "[Sticker]".to_string();
    }
    match m.attachment.as_ref() {
        Some(a) => match a.kind.as_str() {
            "image" | "gif" => crate::i18n::tr("[Ảnh]", "[Photo]").to_string(),
            "video" => "[Video]".to_string(),
            "file" => crate::i18n::tr("[Tệp]", "[File]").to_string(),
            "voice" => crate::i18n::tr("[Tin nhắn thoại]", "[Voice message]").to_string(),
            "location" => crate::i18n::tr("[Vị trí]", "[Location]").to_string(),
            _ => crate::i18n::tr("[Tin nhắn]", "[Message]").to_string(),
        },
        None => crate::i18n::tr("[Tin nhắn]", "[Message]").to_string(),
    }
}

/// N tin mới nhất (giữ thứ tự cũ → mới, mốc `idx` gốc) để panel "Lịch sử".
/// Tin hệ thống (thu hồi/thêm thành viên…) vẫn hiện vì là dữ liệu thật.
#[allow(dead_code)]
pub fn history_items(messages: &[api::Message], limit: usize, is_group: bool) -> Vec<HistoryItem> {
    let start = messages.len().saturating_sub(limit);
    messages
        .iter()
        .enumerate()
        .skip(start)
        .map(|(idx, m)| {
            let who = if m.mine {
                crate::i18n::tr("Bạn", "You").to_string()
            } else if is_group {
                if m.sender.is_empty() {
                    "?".to_string()
                } else {
                    m.sender.clone()
                }
            } else {
                String::new()
            };
            HistoryItem {
                label: message_preview(m),
                who,
                ts: m.ts,
                idx,
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Link preview
// ---------------------------------------------------------------------------

/// Lọc bỏ các đường dẫn nội bộ / hệ thống Zalo khỏi thư viện **Link** của sidebar:
/// GIF Zalo (`zgif*`), tài nguyên tĩnh (`res-zalo`, `zinst*`, `qr-talk`, `photo-stal`,
/// `file-stal`, `dlfl.vn`, `zalo-api`), link danh thiếp chia sẻ SĐT (`zaloapp.com` gốc),
/// ảnh/sticker/doodle/ecard. Chỉ giữ các liên kết web thật người dùng chia sẻ.
pub fn is_user_shared_link(url: &str) -> bool {
    let u = url.trim();
    if !(u.starts_with("http://") || u.starts_with("https://")) {
        return false;
    }
    let low = u.to_ascii_lowercase();
    let after_scheme = low
        .strip_prefix("https://")
        .or_else(|| low.strip_prefix("http://"))
        .unwrap_or(&low);
    let (host_port, path) = match after_scheme.find('/') {
        Some(i) => (&after_scheme[..i], &after_scheme[i..]),
        None => (after_scheme, ""),
    };
    let host = host_port.split(':').next().unwrap_or(host_port).trim_start_matches("www.");

    // Chặn các CDN media / GIF / sticker / QR / nhắc hẹn / file nội bộ của Zalo
    let blocked_host_prefix = [
        "zgif",
        "res-zalo.",
        "zinst",
        "qr-talk.",
        "photo-stal",
        "file-stal",
        "f-stal",
        "zalo-api.",
        "s120-ava-talk",
        "s240-ava-talk",
        "ava-grp-talk",
        "broadcast.api.zaloapp.com",
    ];
    if blocked_host_prefix.iter().any(|p| host.starts_with(p)) {
        return false;
    }
    if host.ends_with(".dlfl.vn") || host == "dlfl.vn" {
        return false;
    }
    // Danh thiếp / chia sẻ SĐT / nút mặc định Zalo hay gắn bare `https://zaloapp.com`
    if host == "zaloapp.com" && (path.is_empty() || path == "/") {
        return false;
    }
    // Chặn file GIF / tài nguyên tĩnh script/css/ảnh icon trực tiếp từ CDN Zalo
    let path_clean = path.split('?').next().unwrap_or(path);
    if (host.ends_with(".zdn.vn") || host.ends_with(".zadn.vn"))
        && (path_clean.ends_with(".gif")
            || path_clean.ends_with(".png")
            || path_clean.ends_with(".jpg")
            || path_clean.ends_with(".jpeg")
            || path_clean.ends_with(".webp")
            || path_clean.ends_with(".js")
            || path_clean.ends_with(".css"))
    {
        return false;
    }
    true
}

/// Trích URL http(s) trong text tin nhắn (tin link preview của Zalo là text
/// chứa URL). Quét từ mới → cũ, dedupe giữ lần đầu, cắt `cap` phần tử.
pub fn extract_links(messages: &[api::Message], cap: usize) -> Vec<LinkItem> {
    if cap == 0 {
        return Vec::new();
    }
    let mut out: Vec<LinkItem> = Vec::new();
    for m in messages.iter().rev() {
        if out.len() >= cap {
            break;
        }
        if matches!(
            m.kind.as_str(),
            "chat.gif" | "chat.ecard" | "chat.doodle" | "chat.sticker" | "chat.photo" | "chat.video.msg" | "share.file"
        ) {
            continue;
        }
        for url in urls_in(&m.text) {
            if !is_user_shared_link(&url) {
                continue;
            }
            if out.iter().any(|l| l.url == url) {
                continue;
            }
            out.push(LinkItem {
                label: link_label(&url),
                url,
            });
            if out.len() >= cap {
                break;
            }
        }
    }
    out
}

/// Tất cả URL http(s) trong một chuỗi: bắt đầu "http://"/"https://", kết thúc
/// ở ký tự khoảng trắng/ngăn cách. Đúng cho text tin nhắn (không HTML).
/// Duyệt bằng `match_indices` + `get(..)` để an toàn UTF-8 (tên tiếng Việt).
pub fn urls_in(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut starts: Vec<usize> = text
        .match_indices("http://")
        .chain(text.match_indices("https://"))
        .map(|(i, _)| i)
        .collect();
    starts.sort_unstable();
    starts.dedup();
    for start in starts {
        // Quét tới ký tự kết thúc (từ vị trí bắt đầu, theo char).
        let mut end = start;
        while end < text.len() {
            let Some(c) = text.get(end..).and_then(|s| s.chars().next()) else {
                break;
            };
            if c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | ')' | ']') {
                break;
            }
            end += c.len_utf8();
        }
        let mut url = text.get(start..end).unwrap_or("").to_string();
        // Bỏ dấu chấm/phẩy cuối (câu kết thúc bằng link).
        while url.ends_with('.') || url.ends_with(',') || url.ends_with(';') {
            url.pop();
        }
        // Phải còn host thật sau "://" (chặn "https://" trơ trọi).
        let scheme_len = if url.starts_with("https://") { 8 } else { 7 };
        let body = url.get(scheme_len..).unwrap_or("");
        if body.is_empty() || body.chars().all(|c| c == '/') {
            continue;
        }
        if !out.contains(&url) {
            out.push(url);
        }
    }
    out
}

/// Nhãn gọn cho link: host + path rút ngắn 32 ký tự.
pub fn link_label(url: &str) -> String {
    let no_scheme = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let host_end = no_scheme.find('/').unwrap_or(no_scheme.len());
    let (host, path) = no_scheme.split_at(host_end);
    let path = path.trim_end_matches('/');
    if path.is_empty() {
        host.to_string()
    } else {
        let mut shown: String = path.chars().take(32).collect();
        if path.chars().count() > 32 {
            shown.push('…');
        }
        format!("{host}{shown}")
    }
}

// ---------------------------------------------------------------------------
// Media preview mapping
// ---------------------------------------------------------------------------

/// Ô ảnh/video của Zalo có badge play (video) hay không.
pub fn photo_is_video(kind: &str) -> bool {
    kind == "chat.video.msg"
}

/// Ảnh để lưới panel: chỉ ô có ảnh thật (url/thumb), loại trùng URL.
/// `cap` = số ô tối đa (Zalo 9).
pub fn media_grid(media: &api::Media, cap: usize) -> Vec<api::MediaPhoto> {
    if cap == 0 {
        return Vec::new();
    }
    let mut out: Vec<api::MediaPhoto> = Vec::new();
    for p in &media.photos {
        let src = if p.thumb.is_empty() { p.url.clone() } else { p.thumb.clone() };
        if src.is_empty() || out.iter().any(|x| x.thumb == src || x.url == p.url) {
            continue;
        }
        out.push(p.clone());
        if out.len() >= cap {
            break;
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Member card (bấm avatar thành viên / chính mình)
// ---------------------------------------------------------------------------

/// Dòng phụ của card người: chính mình → "Đây là bạn", admin → "Quản trị
/// nhóm", còn lại → ID. Không bịa thêm thông tin nào khác.
pub fn person_sub(uid: &str, admin: bool, me_uid: &str) -> String {
    if !me_uid.is_empty() && uid == me_uid {
        crate::i18n::tr("Đây là bạn", "This is you").to_string()
    } else if admin {
        crate::i18n::tr("Quản trị nhóm", "Group admin").to_string()
    } else {
        crate::i18n::tr("Thành viên", "Member").to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(text: &str, mine: bool, sender: &str, ts: i64) -> api::Message {
        api::Message {
            text: text.to_string(),
            mine,
            sender: sender.to_string(),
            ts,
            ..Default::default()
        }
    }

    fn thread(group: bool, oa: bool, presence: &str, id: &str) -> api::Thread {
        api::Thread {
            group,
            oa,
            presence: presence.to_string(),
            id: id.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn identity_sub_theo_loai_thread() {
        // 1-1 có presence → presence; không → ID.
        assert_eq!(identity_sub(&thread(false, false, "1", "999"), 0), "Đang hoạt động");
        assert_eq!(identity_sub(&thread(false, false, "", "999"), 0), "Tài khoản Zalo");
        // Nhóm → số thành viên.
        assert_eq!(identity_sub(&thread(true, false, "", "g1"), 5), "5 thành viên");
        assert_eq!(identity_sub(&thread(true, false, "", "g1"), 0), "Nhóm");
        // OA → nhãn OA, kể cả presence.
        assert_eq!(identity_sub(&thread(false, true, "1", "oa"), 0), "Tài khoản Zalo OA");
    }

    #[test]
    fn history_keeps_tail_va_suy_preview() {
        let mut messages = Vec::new();
        for i in 0..18 {
            messages.push(msg(&format!("tin {i}"), i % 2 == 1, "An", 1_000 + i));
        }
        messages.push(api::Message {
            sticker: Some((1, 2)),
            text: String::new(),
            mine: true,
            ts: 2_000,
            ..Default::default()
        });
        // Tin 19: người gửi rỗng, không phải mình → nhóm fallback "?".
        messages.push(msg("", false, "", 2_100));
        let items = history_items(&messages, 3, true);
        assert_eq!(items.len(), 3);
        // idx 17: "tin 17", i lẻ → tin mình → "Bạn".
        assert_eq!(items[0].label, "tin 17");
        assert_eq!(items[0].who, "Bạn");
        // idx 18: sticker → preview placeholder.
        assert_eq!(items[1].label, "[Sticker]");
        assert_eq!(items[1].who, "Bạn");
        // idx 19: text rỗng + không attachment + sender rỗng trong nhóm → "?".
        assert_eq!(items[2].label, "[Tin nhắn]");
        assert_eq!(items[2].who, "?");
        assert_eq!(items[2].idx, 19);
        // 1-1: tin người kia không gắn who, tin mình → "Bạn" (để phân biệt).
        let items = history_items(&messages, 5, false);
        assert!(items.iter().all(|i| (i.who == "Bạn") == messages[i.idx].mine));
    }

    #[test]
    fn preview_tu_attachment() {
        let mut m = msg("", false, "", 1);
        m.attachment = Some(api::Attachment {
            kind: "video".to_string(),
            ..Default::default()
        });
        assert_eq!(message_preview(&m), "[Video]");
        m.attachment = Some(api::Attachment {
            kind: "file".to_string(),
            ..Default::default()
        });
        assert_eq!(message_preview(&m), "[Tệp]");
        assert_eq!(message_preview(&msg(" Xin chào ", false, "", 1)), "Xin chào");
    }

    #[test]
    fn links_trich_tu_text_dedupe_moi_nhat_truoc() {
        let messages = vec![
            msg("xem https://zalo.me/blog/chao-moi-nguoi nhé", false, "", 1),
            msg("https://zalo.me/blog/chao-moi-nguoi và https://zdn.vn/a", false, "", 2),
            msg("không có link", false, "", 3),
        ];
        let links = extract_links(&messages, 10);
        assert_eq!(links.len(), 2);
        // Tin mới (ts 2) trước; trong 1 tin giữ thứ tự text.
        assert_eq!(links[0].url, "https://zalo.me/blog/chao-moi-nguoi");
        assert_eq!(links[1].url, "https://zdn.vn/a");
        assert_eq!(links[0].label, "zalo.me/blog/chao-moi-nguoi");
        // Tin cũ bị dedupe bởi URL trùng → cap 1 vẫn là link mới nhất.
        assert_eq!(extract_links(&messages, 1)[0].url, "https://zalo.me/blog/chao-moi-nguoi");
        assert!(extract_links(&messages, 0).is_empty());
    }

    #[test]
    fn urls_in_cat_dung_va_bo_dau_cuoi_cau() {
        assert_eq!(
            urls_in("a https://zdn.vn/x.jpg, b"),
            vec!["https://zdn.vn/x.jpg"]
        );
        assert_eq!(
            urls_in("(https://zdn.vn/a?b=1)"),
            vec!["https://zdn.vn/a?b=1"]
        );
        assert!(urls_in("https://").is_empty());
        assert!(urls_in("ftp://nope").is_empty());
        // Tên có dấu trước link: lát theo char, không phá ranh giới UTF-8.
        assert_eq!(
            urls_in("trang Chủ https://zalo.me/x nhé"),
            vec!["https://zalo.me/x"]
        );
        assert_eq!(urls_in("https://zdn.vn"), vec!["https://zdn.vn"]);
    }

    #[test]
    fn link_label_rut_gon_path() {
        assert_eq!(link_label("https://zdn.vn"), "zdn.vn");
        let long = format!("https://zdn.vn/{}", "a".repeat(40));
        let label = link_label(&long);
        assert!(label.starts_with("zdn.vn/aaaa"));
        assert!(label.ends_with('…'));
    }

    #[test]
    fn media_grid_loc_trung_va_cap() {
        let media = api::Media {
            photos: vec![
                api::MediaPhoto { url: "u1".into(), thumb: "t1".into(), ..Default::default() },
                api::MediaPhoto { url: "u1".into(), thumb: "t1".into(), ..Default::default() }, // trùng
                api::MediaPhoto { url: "u2".into(), thumb: "t2".into(), ..Default::default() },
                api::MediaPhoto { url: "u3".into(), thumb: "t3".into(), ..Default::default() },
            ],
            files: vec![],
            links: vec![],
        };
        let grid = media_grid(&media, 2);
        assert_eq!(grid.len(), 2);
        assert_eq!(grid[0].url, "u1");
        assert_eq!(grid[1].url, "u2");
        assert!(media_grid(&media, 0).is_empty());
    }

    #[test]
    fn video_badge_va_person_sub() {
        assert!(photo_is_video("chat.video.msg"));
        assert!(!photo_is_video("chat.photo"));
        assert!(!photo_is_video(""));
        // Chính mình ưu tiên trên admin.
        assert_eq!(person_sub("u1", true, "u1"), "Đây là bạn");
        assert_eq!(person_sub("u2", true, "u1"), "Quản trị nhóm");
        assert_eq!(person_sub("u3", false, "u1"), "Thành viên");
        assert_eq!(person_sub("", false, "u1"), "Thành viên");
    }
}
