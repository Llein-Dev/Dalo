//! `RichCard` — render model `zalo_app::rich::RichMessage` theo block, KHÔNG
//! bao giờ innerHTML HTML remote (xem `crates/zalo-app/src/rich.rs`).
//!
//! Đã mount vào `src/ui/chat.rs::bubble_body` TRƯỚC nhánh `m.attachment`
//! (webcontent cũng có attachment link cũ → rich thắng).
//!
//! Hành vi hiển thị:
//! - Banner lấy biến thể dark của template (shell là dark theme); banner 404
//!   → thử ảnh block đầu tiên còn lại; không có gì → ẩn sạch (không khung
//!   placeholder trống).
//! - Hydrate `data_url` qua `api::hydrate_rich` (async, timeout + cache);
//!   đang chờ render bản local, lỗi mạng giữ fallback + nhãn "không tải được"
//!   thay vì chờ vô hạn.
//! - `bundle_data`: icons → hàng OA icon; `cta` → nút; single/multi giữ trong
//!   `oa` để render card list qua `items`.

use dioxus::prelude::*;
use zalo_app::rich::{
    banner_for_theme, fallback_image, RichBlock, RichGreeting, RichInline, RichMessage, RichSource,
};

use crate::api;
use crate::i18n::t;
use crate::ui::common::{Avatar, Icon, Img};
use crate::Ui;

/// Trạng thái nạp template ZInstant của `data_url`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RichLoad {
    /// Đang fetch `data_url` (hoặc không cần fetch).
    Pending,
    /// Đã gộp HTML (hoặc không có data_url).
    Done,
    /// Fetch lỗi → vẫn render bản local.
    Failed,
}

/// Thẻ rich hoàn chỉnh: greeting ecard có sticker gợi ý, OA icon, banner,
/// title/subtitle, blocks, cards, links.
#[component]
pub fn RichCard(ui: Ui, rich: RichMessage) -> Element {
    let lang = ui.lang();
    // Hydrate TRƯỚC khi rẽ nhánh GreetingEcard để thẻ ZInstant `new_friend`
    // (đã nhận diện sớm từ `templateId=16321` / `bundle_data.friend_uid`) vẫn
    // nạp đủ ảnh nền + 9 sticker thật từ `data_url` trong khi hiển thị ngay khung greeting.
    let res = use_resource(use_reactive!(|rich| async move {
        if rich.data_url.trim().is_empty() || rich.source == RichSource::ZinstantHtml {
            return Ok(rich.clone());
        }
        api::hydrate_rich(&rich).await
    }));
    let (view, load) = match res.read().clone() {
        Some(Ok(v)) => (v, RichLoad::Done),
        Some(Err(_)) => (rich.clone(), RichLoad::Failed),
        None => (rich.clone(), RichLoad::Pending),
    };

    // Banner 404: nhớ các URL đã hỏng, thử lần lượt [banner, ảnh block đầu
    // khác banner]; hết phương án → ẩn banner, không để khung logo trống.
    let mut failed_banners = use_signal(Vec::<String>::new);
    // Banner đổi (hydrate xong / tin khác chiếm hàng) → xoá danh sách lỗi cũ.
    // Read tracked của `res` khiến effect chạy lại khi hydrate xong.
    use_effect(move || {
        let _tracked = res.read();
        if !failed_banners.peek().is_empty() {
            failed_banners.set(Vec::new());
        }
    });

    if let Some(g) = view.greeting.clone() {
        return rsx! {
            GreetingEcard {
                ui,
                title: view.title.clone(),
                subtitle: view.subtitle.clone(),
                greeting: g,
            }
        };
    }

    // Chọn biến thể banner dark/light khớp theme người dùng đang bật.
    let is_dark = ui.shell_settings.read().theme != "light";
    let base_banner = banner_for_theme(&view.banner, view.banner_dark.clone(), is_dark);

    let failed = failed_banners.read().clone();
    // Ảnh block dự phòng: đầu tiên khác URL banner (banner hỏng mà fallback
    // chính nó thì vô nghĩa).
    let block_img = fallback_image(
        &view
            .blocks
            .iter()
            .filter(|b| matches!(b, RichBlock::Image { url, .. } if *url != base_banner))
            .cloned()
            .collect::<Vec<_>>(),
    );
    let mut candidates: Vec<String> = Vec::new();
    if !base_banner.is_empty() {
        candidates.push(base_banner.clone());
        if let Some(alt) = block_img.clone() {
            if alt != base_banner {
                candidates.push(alt);
            }
        }
    }
    let chosen = candidates
        .iter()
        .find(|u| !failed.contains(u))
        .cloned();
    // Ảnh block đang được "thăng cấp" làm banner → rút khỏi body khỏi lặp.
    let banner_from_block = chosen
        .as_ref()
        .zip(block_img.as_ref())
        .is_some_and(|(c, b)| c == b);
    let skip_in_body = banner_from_block.then(|| chosen.clone()).flatten();

    let body_first = view
        .blocks
        .iter()
        .filter(|b| !matches!(b, RichBlock::Button { .. }))
        .filter(|b| match (skip_in_body.as_deref(), b) {
            (Some(skip), RichBlock::Image { url, .. }) => *url != skip,
            _ => true,
        })
        .cloned()
        .collect::<Vec<_>>();
    let is_nav_url = |u: &str| {
        let t = u.trim();
        !t.is_empty() && !zalo_app::rich::is_static_asset_url(t)
    };
    let buttons = view
        .blocks
        .iter()
        .filter(|b| match b {
            RichBlock::Button { url, action, .. } => {
                let u = url.trim();
                if u.is_empty() {
                    !action.is_empty()
                } else {
                    is_nav_url(u)
                }
            }
            _ => false,
        })
        .cloned()
        .collect::<Vec<_>>();

    if view.is_empty() {
        return rsx! {};
    }

    let first_block_plain = body_first
        .iter()
        .find_map(|b| match b {
            RichBlock::Paragraph(i) | RichBlock::Heading(i) => Some(i.plain().trim().to_lowercase()),
            _ => None,
        })
        .unwrap_or_default();
    let title_norm = view.title.trim().to_lowercase();
    let hide_dup_title = view.title.is_empty()
        || (!first_block_plain.is_empty()
            && (first_block_plain == title_norm
                || first_block_plain.contains(&title_norm)
                || title_norm.contains(&first_block_plain)));
    // Xác định liên kết chính của thẻ OA: khi có link hợp lệ (bỏ URL .js/.css tĩnh),
    // người dùng bấm trực tiếp banner/tiêu đề/nội dung để mở.
    let single_url_btn = if buttons.len() == 1 {
        match &buttons[0] {
            RichBlock::Button { url, .. } if is_nav_url(url) => Some(url.trim().to_string()),
            _ => None,
        }
    } else {
        None
    };
    let primary_url: Option<String> = view
        .cards
        .first()
        .filter(|c| is_nav_url(&c.url) && (view.cards.len() == 1 || c.title == view.title))
        .map(|c| c.url.trim().to_string())
        .or_else(|| {
            view.links
                .iter()
                .find(|l| is_nav_url(&l.url))
                .map(|l| l.url.trim().to_string())
        })
        .or_else(|| single_url_btn.clone());

    let visible_buttons: Vec<RichBlock> = buttons
        .into_iter()
        .filter(|b| match b {
            RichBlock::Button { url, action, .. } => {
                let u = url.trim();
                if u.is_empty() {
                    // Giữ lại nút thao tác nội bộ (vd: Xem nhắc hẹn).
                    action.contains("calendar") || action.contains("reminder") || action.contains("grouptopic")
                } else {
                    // Bỏ nút mở URL riêng lẻ khi link đã gắn trực tiếp lên tiêu đề/nội dung thẻ OA.
                    primary_url.as_deref() != Some(u)
                }
            }
            _ => true,
        })
        .collect();

    let has_rendered_body = !hide_dup_title
        || !view.subtitle.is_empty()
        || !body_first.is_empty()
        || !view.cards.is_empty()
        || !visible_buttons.is_empty()
        || chosen.is_some();

    let banner_url = primary_url.clone();
    let title_url = primary_url.clone();
    let subtitle_url = primary_url.clone();
    let body_url = primary_url.clone();

    rsx! {
        div { class: "rich-card",
            // OA icon đầu tiên (bundle_data.icons) — dạng avatar nhỏ trên cùng.
            if let Some(icon) = view.oa.as_ref().and_then(|o| o.icons.first()) {
                div { class: "rich-oa",
                    Img {
                        key: "{icon}",
                        src: icon.clone(),
                        class: "rich-oa-ic".to_string(),
                        width: 64,
                        fallback: "OA".to_string(),
                    }
                }
            }
            if let Some(src) = chosen {
                if let Some(u) = banner_url {
                    div {
                        class: "rich-banner-link",
                        title: "{u}",
                        onclick: move |_| crate::open_external(&u),
                        Img {
                            key: "{src}",
                            src: src.clone(),
                            class: "rich-banner".to_string(),
                            width: 480,
                            fallback: String::new(),
                            on_error: move |_| {
                                let url = src.clone();
                                let mut f = failed_banners;
                                f.write().push(url);
                            },
                        }
                    }
                } else {
                    Img {
                        key: "{src}",
                        src: src.clone(),
                        class: "rich-banner".to_string(),
                        width: 480,
                        fallback: String::new(),
                        on_error: move |_| {
                            let url = src.clone();
                            let mut f = failed_banners;
                            f.write().push(url);
                        },
                    }
                }
            }
            if !hide_dup_title {
                if let Some(u) = title_url {
                    div {
                        class: "rich-title rich-linkable",
                        title: "{u}",
                        onclick: move |_| crate::open_external(&u),
                        "{view.title}"
                    }
                } else {
                    div { class: "rich-title", "{view.title}" }
                }
            }
            if !view.subtitle.is_empty()
                && view.subtitle.trim().to_lowercase() != title_norm
                && view.subtitle.trim().to_lowercase() != first_block_plain
            {
                if let Some(u) = subtitle_url {
                    div {
                        class: "rich-subtitle rich-linkable",
                        title: "{u}",
                        onclick: move |_| crate::open_external(&u),
                        "{view.subtitle}"
                    }
                } else {
                    div { class: "rich-subtitle", "{view.subtitle}" }
                }
            }
            for (idx, block) in body_first.iter().enumerate() {
                if let Some(u) = body_url.clone() {
                    div {
                        key: "{idx}",
                        class: "rich-row rich-linkable",
                        title: "{u}",
                        onclick: move |_| crate::open_external(&u),
                        {block_view(ui, block)}
                    }
                } else {
                    div { key: "{idx}", class: "rich-row", {block_view(ui, block)} }
                }
            }
            for card in &view.cards {
                // Tránh lặp đôi thẻ `l.a.header.only` khi banner + tiêu đề + mô tả
                // đã hiển thị và click mở link trực tiếp ở phần đầu RichCard.
                if view.cards.len() == 1
                    && !card.title.is_empty()
                    && card.title == view.title
                    && (card.description.is_empty() || card.description == view.subtitle)
                {
                    // Link đã gắn trực tiếp lên banner/tiêu đề/mô tả — không vẽ nút "Xem chi tiết" thừa.
                } else if is_nav_url(&card.url) {
                    {
                        let cu = card.url.trim().to_string();
                        rsx! {
                            div {
                                class: "rich-mini-card clickable",
                                title: "{cu}",
                                onclick: move |_| crate::open_external(&cu),
                                if !card.image.is_empty() {
                                    Img { src: card.image.clone(), class: "rich-mini-img".to_string(), width: 120, fallback: String::new() }
                                }
                                div { class: "rich-mini-meta",
                                    if !card.title.is_empty() {
                                        div { class: "rich-mini-title", "{card.title}" }
                                    }
                                    if !card.description.is_empty() {
                                        div { class: "rich-mini-desc", "{card.description}" }
                                    }
                                }
                            }
                        }
                    }
                } else {
                    div { class: "rich-mini-card",
                        if !card.image.is_empty() {
                            Img { src: card.image.clone(), class: "rich-mini-img".to_string(), width: 120, fallback: String::new() }
                        }
                        div { class: "rich-mini-meta",
                            if !card.title.is_empty() {
                                div { class: "rich-mini-title", "{card.title}" }
                            }
                            if !card.description.is_empty() {
                                div { class: "rich-mini-desc", "{card.description}" }
                            }
                        }
                    }
                }
            }
            if !visible_buttons.is_empty() {
                div { class: "rich-actions",
                    for b in visible_buttons {
                        {block_view(ui, &b)}
                    }
                }
            }
            for link in &view.links {
                if is_nav_url(&link.url) {
                    {
                        let lu = link.url.trim().to_string();
                        let lbl = if link.label.trim().is_empty() {
                            lu.clone()
                        } else {
                            link.label.clone()
                        };
                        // Nếu link duy nhất trùng `primary_url` và đã gắn trên tiêu đề/body, bỏ dòng lặp dư thừa.
                        let skip_dup = view.links.len() == 1
                            && primary_url.as_deref() == Some(lu.as_str())
                            && (!hide_dup_title || !body_first.is_empty());
                        if !skip_dup {
                            rsx! {
                                div {
                                    class: "rich-link-row clickable",
                                    title: "{lu}",
                                    onclick: move |_| crate::open_external(&lu),
                                    Icon { name: "link".to_string(), size: 13 }
                                    span { class: "rich-link-label", "{lbl}" }
                                }
                            }
                        } else {
                            rsx! {}
                        }
                    }
                }
            }
            match load {
                RichLoad::Pending if !view.data_url.is_empty() && !has_rendered_body => {
                    rsx! { div { class: "rich-loading muted tiny", "{t(lang, \"Đang tải nội dung…\", \"Loading content…\")}" } }
                }
                RichLoad::Failed if !view.data_url.is_empty() && !has_rendered_body => {
                    rsx! { div { class: "rich-loading muted tiny", "{t(lang, \"Không tải được nội dung đầy đủ\", \"Unable to load full content\")}" } }
                }
                _ => rsx! {}
            }
        }
    }
}

/// Một block rich → Element (model-based, không nhúng HTML thô).
fn block_view(ui: Ui, block: &RichBlock) -> Element {
    let lang = ui.lang();
    match block {
        RichBlock::Heading(inl) => rsx! { div { class: "rich-heading", {inline_view(inl)} } },
        RichBlock::Paragraph(inl) => rsx! { div { class: "rich-text", {inline_view(inl)} } },
        RichBlock::Image { url, alt } => rsx! {
            Img {
                key: "{url}",
                src: url.clone(),
                class: "rich-img".to_string(),
                width: 480,
                fallback: alt.clone(),
            }
        },
        RichBlock::Button { label, url, action } => {
            if !url.is_empty() {
                button_open(url.clone(), label)
            } else if action.contains("calendar") || action.contains("reminder") || action.contains("grouptopic") {
                let text = if label.is_empty() || label.starts_with("action.") {
                    if action.contains("create") {
                        t(lang, "Tạo nhắc hẹn", "Create reminder")
                    } else {
                        t(lang, "Xem nhắc hẹn", "View reminder")
                    }
                } else {
                    label.as_str()
                };
                rsx! {
                    button {
                        class: "rich-btn",
                        r#type: "button",
                        onclick: move |_| {
                            let mut ui = ui;
                            ui.show_info.set(true);
                            ui.info_tab.set(2);
                            crate::load_info_now(ui);
                        },
                        "{text}"
                    }
                }
            } else {
                // Action in-app chưa có URL ngoài: hiển thị nhãn gọn (không show raw `action.*`).
                let text = if label.starts_with("action.") {
                    t(lang, "Xem chi tiết", "View details")
                } else {
                    label.as_str()
                };
                rsx! {
                    span { class: "rich-btn ghost", title: action.clone(), "{text}" }
                }
            }
        }
        RichBlock::List(items) => rsx! {
            div { class: "rich-list",
                for (i, inl) in items.iter().enumerate() {
                    div { key: "{i}", class: "rich-list-row",
                        span { class: "rich-list-dot", "•" }
                        {inline_view(inl)}
                    }
                }
            }
        },
    }
}

/// RichInline → các span text (bold, italic, link) giữ đúng khoảng trắng biên.
fn inline_view(inl: &RichInline) -> Element {
    rsx! {
        for (i, span) in inl.0.iter().enumerate() {
            if let Some(href) = span.href.clone().filter(|h| !h.is_empty()) {
                span {
                    key: "{i}",
                    class: "rich-ext",
                    title: href.clone(),
                    onclick: move |_| crate::open_external(&href),
                    if span.bold {
                        b { "{span.text}" }
                    } else if span.italic {
                        i { "{span.text}" }
                    } else {
                        "{span.text}"
                    }
                }
            } else if span.bold {
                b { key: "{i}", "{span.text}" }
            } else if span.italic {
                i { key: "{i}", "{span.text}" }
            } else {
                span { key: "{i}", class: "rich-span", "{span.text}" }
            }
        }
    }
}

/// Trích tên bạn bè từ tiêu đề thẻ kết bạn nếu thread/friends chưa khớp.
fn infer_friend_name_from_title(title: &str) -> String {
    let t = title.trim();
    for prefix in ["Bạn vừa kết bạn với ", "Bạn đã kết bạn với "] {
        if let Some(rest) = t.strip_prefix(prefix) {
            let n = rest.trim().trim_end_matches('.').trim();
            if !n.is_empty() {
                return n.to_string();
            }
        }
    }
    for suffix in [" đã đồng ý kết bạn", " đang sử dụng Zalo", " is now your friend"] {
        if let Some(rest) = t.strip_suffix(suffix) {
            let n = rest.trim();
            if !n.is_empty() {
                return n.to_string();
            }
        }
    }
    String::new()
}

fn is_broken_friend_subtitle(s: &str) -> bool {
    let t = s.trim();
    t.is_empty() || t == "Bạn và ." || t == "Bạn và" || t.contains("Bạn và .") || t.ends_with("và .")
}

/// Thẻ chào mừng / kết bạn Zalo (`new_friend` / `chat.ecard`): hiển thị đủ 2 avatar
/// (mình + bạn) chồng nhẹ không cắt đầu, tên cả 2 người, dòng hướng dẫn trên dải sticker
/// và 5 sticker chào đã xác thực (tự loại sticker lỗi ảnh thay vì hiện khung xám).
#[component]
fn GreetingEcard(ui: Ui, title: String, subtitle: String, greeting: RichGreeting) -> Element {
    let lang = ui.lang();
    let cat_id = greeting.cat_id;
    let primary_sid = greeting.sticker_id;
    let primary_type = if greeting.sticker_type > 0 {
        greeting.sticker_type
    } else {
        7
    };
    let failed_sids = use_signal(Vec::<i64>::new);
    let pack_res = use_resource(use_reactive!(|cat_id| async move {
        let (hello, pack) = tokio::join!(api::greeting_stickers(), async {
            if cat_id > 0 {
                api::pack_stickers(cat_id).await.unwrap_or_default()
            } else {
                Vec::new()
            }
        });
        (hello, pack)
    }));

    // Ưu tiên danh sách sticker xác thực trực tiếp từ template (`greeting.stickers` đọc từ `zinstant-attr-theme`),
    // chỉ bổ sung từ `hello`/`pack` nếu thiếu dưới 5 mẫu.
    let mut pool: Vec<(i64, i64, i64, String)> = Vec::new();
    let failed_list = failed_sids.read().clone();
    let mut push_unique = |sid: i64, cid: i64, stype: i64, url: String| {
        if sid > 0
            && !failed_list.contains(&sid)
            && !pool.iter().any(|(id, _, _, _)| *id == sid)
        {
            pool.push((sid, cid, stype, url));
        }
    };
    for &(sid, scid, stype) in &greeting.stickers {
        push_unique(
            sid,
            if scid > 0 { scid } else { cat_id },
            if stype > 0 { stype } else { primary_type },
            crate::ui::bubbles::sticker_src(sid),
        );
    }
    if let Some((hello, pack)) = pack_res.read().as_ref() {
        for h in hello.iter().chain(pack.iter()) {
            push_unique(
                h.id,
                if h.cat_id > 0 { h.cat_id } else { cat_id },
                if h.kind > 0 { h.kind } else { primary_type },
                h.thumb_src(130),
            );
        }
    }
    if primary_sid > 0 {
        push_unique(
            primary_sid,
            cat_id,
            primary_type,
            crate::ui::bubbles::sticker_src(primary_sid),
        );
    }
    let suggested: Vec<(i64, i64, i64, String)> = pool.into_iter().take(5).collect();

    // Nhận diện đầy đủ 2 người: Mình (`ui.me` → fallback `ui.qr_avatar`) + Bạn (`friend_uid` → thread đang mở).
    let me = ui.me.read().clone();
    let self_av = if !me.avatar.is_empty() {
        me.avatar.clone()
    } else {
        ui.qr_avatar.read().clone()
    };
    let self_name = if !me.name.trim().is_empty() {
        me.name.trim().to_string()
    } else {
        t(lang, "Bạn", "You").to_string()
    };

    let (friend_av_lookup, friend_name_lookup) = {
        let fuid = greeting.friend_uid.trim();
        let from_friends = if !fuid.is_empty() {
            ui.friends
                .read()
                .iter()
                .find(|f| f.uid == fuid)
                .map(|f| (f.avatar.clone(), f.name.clone()))
        } else {
            None
        };
        let from_threads_uid = if from_friends.is_none() && !fuid.is_empty() {
            ui.threads
                .read()
                .iter()
                .find(|t| t.id == fuid)
                .map(|t| (t.avatar.clone(), t.name.clone()))
        } else {
            None
        };
        let from_active = ui.active.read().as_ref().and_then(|tid| {
            ui.threads
                .read()
                .iter()
                .find(|t| &t.id == tid && !t.group && !t.oa)
                .map(|t| (t.avatar.clone(), t.name.clone()))
        });
        from_friends
            .or(from_threads_uid)
            .or(from_active)
            .unwrap_or_default()
    };

    let peer_av = if !greeting.avatar_url.is_empty() {
        greeting.avatar_url.clone()
    } else {
        friend_av_lookup
    };
    let friend_name = if !friend_name_lookup.trim().is_empty() {
        friend_name_lookup.trim().to_string()
    } else {
        infer_friend_name_from_title(&title)
    };

    let headline = if !title.trim().is_empty() && !is_broken_friend_subtitle(&title) {
        title.trim().to_string()
    } else if !friend_name.is_empty() {
        if lang.is_en() {
            format!("You are now friends with {friend_name}")
        } else {
            format!("Bạn vừa kết bạn với {friend_name}")
        }
    } else {
        t(lang, "Hai bạn đã trở thành bạn bè", "You are now friends").to_string()
    };

    let pair_caption = if !friend_name.is_empty() {
        if lang.is_en() {
            format!("{self_name} and {friend_name} are now friends")
        } else {
            format!("{self_name} và {friend_name} đã trở thành bạn bè")
        }
    } else if !is_broken_friend_subtitle(&subtitle) && subtitle.trim() != headline {
        subtitle.trim().to_string()
    } else {
        t(lang, "Hãy gửi lời chào để bắt đầu trò chuyện", "Say hello to start chatting").to_string()
    };

    let prompt_label = if greeting.action_label.trim().is_empty() {
        t(lang, "Chọn một sticker dưới đây để gửi lời chào", "Pick a sticker below to say hello").to_string()
    } else {
        greeting.action_label.trim().to_string()
    };

    rsx! {
        div { class: "ecard-welcome",
            if !greeting.bg_url.is_empty() {
                Img {
                    key: "{greeting.bg_url}",
                    src: greeting.bg_url.clone(),
                    class: "ecard-bg".to_string(),
                    width: 480,
                    fallback: String::new(),
                }
            }
            div { class: "ecard-scrim" }
            div { class: "ecard-body",
                // Khung 2 avatar chồng nhau chuẩn Zalo (mình + bạn), căn giữa gọn không cắt mép.
                div { class: "ecard-av-stage",
                    div { class: "ecard-av-pair",
                        div { class: "ecard-av-ring ecard-av-first", title: "{self_name}",
                            Avatar {
                                src: self_av,
                                name: self_name.clone(),
                                size: 58,
                                group: false,
                                oa: false,
                            }
                        }
                        div { class: "ecard-av-ring ecard-av-second", title: "{friend_name}",
                            Avatar {
                                src: peer_av,
                                name: if friend_name.is_empty() { t(lang, "Bạn mới", "New friend").to_string() } else { friend_name.clone() },
                                size: 58,
                                group: false,
                                oa: false,
                            }
                        }
                    }
                    if !friend_name.is_empty() {
                        div { class: "ecard-names-row",
                            span { class: "ecard-name-pill", "{self_name}" }
                            span { class: "ecard-name-sep", "×" }
                            span { class: "ecard-name-pill", "{friend_name}" }
                        }
                    }
                }
                div { class: "ecard-title", "{headline}" }
                div { class: "ecard-sub", "{pair_caption}" }

                // Đường chia + câu nhắc nằm PHÍA TRÊN dải sticker giống thiết kế gốc Zalo.
                div { class: "ecard-divider",
                    span { class: "ecard-div-line" }
                    span { class: "ecard-div-label", "{prompt_label}" }
                    span { class: "ecard-div-line" }
                }

                if !suggested.is_empty() {
                    div { class: "ecard-stickers",
                        for (sid, cid, skind, ssrc) in suggested.iter().cloned() {
                            button {
                                key: "ec-stk-{sid}",
                                class: "ecard-stk-btn",
                                r#type: "button",
                                title: t(lang, "Bấm để gửi sticker chào", "Click to send greeting sticker"),
                                onclick: move |_| {
                                    crate::send_sticker_now(ui, sid, cid, skind);
                                },
                                Img {
                                    key: "ec-img-{sid}-{ssrc}",
                                    src: ssrc,
                                    class: "ecard-stk-img".to_string(),
                                    width: 84,
                                    fallback: String::new(),
                                    on_error: move |_| {
                                        let mut list = failed_sids;
                                        if !list.peek().contains(&sid) {
                                            list.write().push(sid);
                                        }
                                    },
                                }
                            }
                        }
                    }
                } else {
                    button {
                        class: "ecard-cta",
                        r#type: "button",
                        onclick: move |_| crate::open_picker(ui, 0),
                        Icon { name: "smile".to_string(), size: 15 }
                        span { "{t(lang, \"Mở kho sticker chào\", \"Open greeting stickers\")}" }
                    }
                }
            }
        }
    }
}

/// Nút mở URL ngoài — cùng lối mở với bubble link hiện hữu (`open_external`).
fn button_open(url: String, label: &str) -> Element {
    let label = label.to_string();
    rsx! {
        button {
            class: "rich-btn",
            title: url.clone(),
            onclick: {
                let u = url.clone();
                move |_| crate::open_external(&u)
            },
            "{label}"
        }
    }
}

// ---------------------------------------------------------------------------
// Link preview trong tin text thuần (https/meet...) — card ảnh web như Zalo
// ---------------------------------------------------------------------------

/// Meta link đã parse (endpoint 11285 `parselink`); `None` = lỗi/không có preview.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkMeta {
    pub title: String,
    pub desc: String,
    pub image: String,
    pub host: String,
}

const LINK_CACHE_MAX: usize = 256;

struct LinkCache {
    map: std::collections::HashMap<String, Option<LinkMeta>>,
    order: std::collections::VecDeque<String>,
}

impl LinkCache {
    fn new() -> Self {
        Self {
            map: std::collections::HashMap::new(),
            order: std::collections::VecDeque::new(),
        }
    }

    fn get(&self, url: &str) -> Option<Option<LinkMeta>> {
        self.map.get(url).cloned()
    }

    fn insert(&mut self, url: String, meta: Option<LinkMeta>) {
        if self.map.contains_key(&url) {
            self.map.insert(url, meta);
            return;
        }
        while self.map.len() >= LINK_CACHE_MAX {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            } else {
                self.map.clear();
                break;
            }
        }
        self.order.push_back(url.clone());
        self.map.insert(url, meta);
    }

    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }
}

fn link_cache() -> &'static std::sync::RwLock<LinkCache> {
    static CACHE: std::sync::OnceLock<std::sync::RwLock<LinkCache>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::RwLock::new(LinkCache::new()))
}

/// Xoá toàn bộ cache preview link (gọi khi đăng xuất).
#[allow(dead_code)]
pub fn clear_link_cache() {
    if let Ok(mut c) = link_cache().write() {
        c.clear();
    }
}

/// URL đầu tiên trong text thuần (http/https) — bỏ dấu câu/thẻ đuôi dòng.
pub fn extract_first_url(text: &str) -> Option<String> {
    let hay = text.as_bytes();
    let mut i = 0usize;
    while i < hay.len() {
        let (scheme_len, matched) = if hay[i..].starts_with(b"https://") {
            (8usize, true)
        } else if hay[i..].starts_with(b"http://") {
            (7usize, true)
        } else {
            (0usize, false)
        };
        if !matched {
            // Tiến tới ranh giới ký tự kế (an toàn với text tiếng Việt đa byte).
            i += 1;
            while i < hay.len() && (hay[i] & 0b1100_0000) == 0b1000_0000 {
                i += 1;
            }
            continue;
        }
        let start = i;
        i += scheme_len;
        while i < hay.len() {
            let ch = text[i..].chars().next().unwrap();
            if ch.is_whitespace() || matches!(ch, ')' | '>' | '"' | '<' | ']') {
                break;
            }
            i += ch.len_utf8();
        }
        // Cắt dấu câu đuôi.
        let mut end = i;
        while end > start
            && matches!(
                text[..end].chars().next_back().unwrap_or(' '),
                '.' | ',' | ';' | ':'
            )
        {
            end -= 1;
        }
        let url = &text[start..end];
        if url.len() > scheme_len + 3 {
            return Some(url.to_string());
        }
        i = end.max(start + scheme_len);
    }
    None
}

/// Link Google Meet (ưu tiên card "Tham gia họp" như Zalo).
pub fn is_meet_url(url: &str) -> bool {
    let low = url.to_ascii_lowercase();
    low.contains("meet.google.com") || low.contains("zavi.") || low.contains("/zv/")
}

fn host_of(url: &str) -> String {
    url.trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or("")
        .to_string()
}

fn meta_from_parse(v: &serde_json::Value) -> Option<LinkMeta> {
    let data = v.get("data").unwrap_or(v);
    if !data.is_object() {
        return None;
    }
    let pick_str = |keys: &[&str]| -> String {
        keys.iter()
            .find_map(|k| {
                data.get(k)
                    .and_then(|x| x.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_default()
    };
    let title = pick_str(&["title", "name"]);
    let desc = pick_str(&["description", "desc", "subtitle"]);
    let image = pick_str(&["image", "thumb", "thumbnail", "logo", "icon"]);
    let host = {
        let h = pick_str(&["host", "domain"]);
        if h.is_empty() {
            host_of(&pick_str(&["url", "link"]))
        } else {
            h
        }
    };
    if title.is_empty() && desc.is_empty() && image.is_empty() {
        return None;
    }
    Some(LinkMeta { title, desc, image, host })
}

/// Card preview link trong bubble text: fetch `parselink` (cache in-memory,
/// lỗi cũng cache), Google Meet tự có nhãn "Tham gia họp". Bấm → mở ngoài.
#[component]
pub fn LinkPreviewCard(
    ui: Ui,
    url: String,
    /// Dự phòng khi `parselink` không có meta (link bubble có title/desc sẵn).
    #[props(default)]
    fallback_title: Option<String>,
    #[props(default)]
    fallback_desc: Option<String>,
) -> Element {
    let lang = ui.lang();
    let is_meet = is_meet_url(&url);
    let meta_res = use_resource(use_reactive!(|url| async move {
        if let Some(hit) = link_cache().read().ok().and_then(|c| c.get(&url)) {
            return hit;
        }
        let fetched = match api::parse_link_preview(&url).await {
            Ok(v) => meta_from_parse(&v),
            Err(_) => None,
        };
        if let Ok(mut c) = link_cache().write() {
            c.insert(url.clone(), fetched.clone());
        }
        fetched
    }));
    let meta = meta_res.read().as_ref().and_then(|m| m.clone());
    let open_url = url.clone();
    let open = move |_| crate::open_external(&open_url);

    let (title, desc, image, host) = match meta {
        Some(m) => (
            if m.title.is_empty() {
                fallback_title.clone().unwrap_or_else(|| host_of(&url))
            } else {
                m.title
            },
            if m.desc.is_empty() {
                fallback_desc.clone().unwrap_or_default()
            } else {
                m.desc
            },
            m.image,
            if m.host.is_empty() { host_of(&url) } else { m.host },
        ),
        None => (
            fallback_title.clone().unwrap_or_else(|| {
                if is_meet {
                    "Google Meet".to_string()
                } else {
                    host_of(&url)
                }
            }),
            fallback_desc.clone().unwrap_or_else(|| {
                if is_meet {
                    t(lang, "Nhấn để mở liên kết họp ngoài trình duyệt", "Click to open meeting link in browser").to_string()
                } else {
                    String::new()
                }
            }),
            String::new(),
            host_of(&url),
        ),
    };
    let label = if is_meet {
        t(lang, "Tham gia họp", "Join meeting")
    } else {
        t(lang, "Mở liên kết", "Open link")
    };
    rsx! {
        button {
            class: "link-bubble msg-link-preview clickable",
            r#type: "button",
            title: url.clone(),
            onclick: open,
            if !image.is_empty() {
                Img {
                    src: image,
                    class: "link-thumb".to_string(),
                    width: 240,
                    fallback: String::new(),
                }
            }
            div { class: "link-meta",
                div { class: "link-title", "{title}" }
                if !desc.is_empty() {
                    div { class: "muted tiny link-desc", "{desc}" }
                }
                if !host.is_empty() {
                    div { class: "link-host tiny", "{host}" }
                }
                span { class: "link-open",
                    Icon { name: "external".to_string(), size: 12 }
                    span { "{label}" }
                }
            }
        }
    }
}

#[cfg(test)]
mod link_preview_tests {
    use super::{extract_first_url, is_meet_url};

    #[test]
    fn tach_url_dau_tien_trong_text() {
        assert_eq!(
            extract_first_url("họp nhé https://meet.google.com/abc-defg-hij lúc 3h"),
            Some("https://meet.google.com/abc-defg-hij".into())
        );
        // Dấu câu đuôi bị cắt.
        assert_eq!(
            extract_first_url("xem https://example.com/a."),
            Some("https://example.com/a".into())
        );
        assert_eq!(extract_first_url("không có link"), None);
        assert_eq!(extract_first_url("http://"), None);
    }

    #[test]
    fn meet_link_nhan_dien() {
        assert!(is_meet_url("https://meet.google.com/abc-defg-hij"));
        assert!(!is_meet_url("https://example.com/hop-ngay-mai"));
    }

    #[test]
    fn link_cache_bounded_and_clearable() {
        let mut cache = super::LinkCache::new();
        for i in 0..(super::LINK_CACHE_MAX + 20) {
            cache.insert(format!("https://example.com/{i}"), None);
        }
        assert_eq!(cache.map.len(), super::LINK_CACHE_MAX);
        assert!(cache.get("https://example.com/0").is_none());
        assert!(cache
            .get(&format!("https://example.com/{}", super::LINK_CACHE_MAX + 19))
            .is_some());

        if let Ok(mut global) = super::link_cache().write() {
            global.insert("https://example.com/logout-test".to_string(), None);
        }
        super::clear_link_cache();
        assert!(super::link_cache()
            .read()
            .unwrap()
            .get("https://example.com/logout-test")
            .is_none());
    }
}
