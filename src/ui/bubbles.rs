//! Bubble theo loại tin: quote/trả lời, voice (audio thật), file/ảnh/video/GIF,
//! location, call, system + tick trạng thái đã đọc + chip tiến trình upload.
//! Reference: `Zalo Linux/src/lib/components/chat/bubbles/*`.

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use serde_json::Value;

use crate::api;
use crate::i18n::{t, tr, Lang};
use crate::ui::common::{fmt_size, initial_of, Avatar, EmojiText, Icon, Img};
use crate::ui::media as m;
use crate::Ui;

/// Trích dẫn đã parse từ payload `content.quote|quoted|reply` gốc.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct QuoteInfo {
    pub owner: String,
    pub owner_id: String,
    pub msg: String,
    pub msg_id: String,
    pub cli_id: String,
    pub cli_msg_type: i64,
    pub ts: i64,
}

fn quote_fallback_label(cli_msg_type: i64) -> &'static str {
    match cli_msg_type {
        31 => tr("[Tin nhắn thoại]", "[Voice message]"),
        32 | 37 => tr("[Hình ảnh]", "[Photo]"),
        36 => "[Sticker]",
        38 => tr("[Danh thiếp]", "[Contact]"),
        40 => tr("[Liên kết]", "[Link]"),
        43 => tr("[Vị trí]", "[Location]"),
        44 => "[Video]",
        46 => tr("[Tệp]", "[File]"),
        49 => "[GIF]",
        52 | 61 => tr("[Nội dung chia sẻ]", "[Shared content]"),
        _ => "",
    }
}

/// Parse JSON content thô (kiểu proto sync-v2 + WS/history + optimistic gửi đi).
pub fn parse_quote(content: &Value) -> Option<QuoteInfo> {
    let raw = content.get("quote").or_else(|| content.get("quoted")).or_else(|| content.get("reply"))?;
    let obj = match raw {
        Value::Object(_) => raw.clone(),
        Value::String(s) => {
            let t = s.trim();
            if !t.starts_with('{') {
                return None;
            }
            serde_json::from_str::<Value>(t).ok()?
        }
        _ => return None,
    };
    let text = |keys: &[&str]| -> String {
        for k in keys {
            if let Some(v) = obj.get(*k) {
                match v {
                    Value::String(s) if !s.trim().is_empty() => return s.trim().to_string(),
                    Value::Number(n) => return n.to_string(),
                    _ => {}
                }
            }
        }
        String::new()
    };
    let owner = text(&["owner", "ownerName", "fromD", "name", "username"]);
    let owner_id = text(&["ownerId", "fromUid", "qmsgOwner"]);
    let msg_id = text(&["globalMsgId", "msgId", "qmsgId"]);
    let cli_id = text(&["cliMsgId", "qmsgCliId", "clientId"]);
    let cli_msg_type = obj
        .get("cliMsgType")
        .or_else(|| obj.get("qmsgType"))
        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.trim().parse().ok()))
        .unwrap_or(0);
    let mut msg = text(&["msg", "text", "message", "content", "partialQuote"]);
    if msg.is_empty() {
        msg = text(&["title", "description"]);
    }
    if msg.is_empty() {
        // Nếu `attach` là JSON (ảnh/file/link), trích `title`/`description` thay vì hiện JSON thô.
        if let Some(att_str) = obj.get("attach").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
            if let Ok(att_v) = serde_json::from_str::<Value>(att_str.trim()) {
                msg = att_v
                    .get("title")
                    .or_else(|| att_v.get("description"))
                    .or_else(|| att_v.get("href"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
            }
        }
    }
    if msg.is_empty() {
        let fb = quote_fallback_label(cli_msg_type);
        if !fb.is_empty() {
            msg = fb.to_string();
        }
    }
    let ts = match obj.get("ts").or_else(|| obj.get("time")).or_else(|| obj.get("msgTime")) {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    };
    if owner.is_empty() && msg.is_empty() && ts == 0 && msg_id.is_empty() && cli_id.is_empty() {
        return None;
    }
    Some(QuoteInfo {
        owner,
        owner_id,
        msg,
        msg_id,
        cli_id,
        cli_msg_type,
        ts,
    })
}

/// Quote từ payload gốc của tin (str JSON hoặc rỗng).
pub fn quote_of(m: &api::Message) -> Option<QuoteInfo> {
    let t = m.raw.trim_start();
    if !t.starts_with('{') {
        return None;
    }
    let v = serde_json::from_str::<Value>(&m.raw).ok()?;
    parse_quote(&v)
}

fn as_i64(v: &Value, keys: &[&str]) -> i64 {
    for k in keys {
        if let Some(x) = v.get(*k) {
            let n = match x {
                Value::Number(n) => n.as_i64().unwrap_or(0),
                Value::String(s) => s.trim().parse::<i64>().unwrap_or(0),
                _ => 0,
            };
            if n > 0 {
                return n;
            }
        }
    }
    0
}

/// Thời lượng voice (giây) đọc từ `duration|length|msgTime` trong content.
pub fn voice_duration(m: &api::Message) -> i64 {
    let t = m.raw.trim_start();
    if !t.starts_with('{') {
        return 0;
    }
    match serde_json::from_str::<Value>(&m.raw) {
        Ok(v) => as_i64(&v, &["duration", "length", "msgTime", "voiceDuration"]),
        Err(_) => 0,
    }
}

pub fn mmss(secs: i64) -> String {
    let s = secs.max(0);
    format!("{}:{:02}", s / 60, s % 60)
}

/// Vị trí bong bóng sticker cụm: URL sprite/ảnh từng sticker.
pub fn sticker_src(id: i64) -> String {
    api::sticker_url(id, 130)
}

/// Tạo CSS inline cho dải sprite sticker.
/// Luân phiên giữa 2 `@keyframes` giống nhau (`stk-strip-run-a` / `stk-strip-run-b`)
/// mỗi khi `play_gen` tăng để WebKitGTK luôn khởi động lại animation từ khung 0
/// trên mọi lần rê chuột mà không cần remount thẻ `<img>`.
fn sticker_strip_style(frames: u32, size: u32, play_gen: u64) -> String {
    let frames = frames.max(2);
    let strip_w = frames * size;
    if play_gen == 0 {
        return format!("width:{strip_w}px;height:{size}px;");
    }
    let dur_ms = (frames * 78).clamp(480, 2600);
    let anim_name = if play_gen % 2 == 1 {
        "stk-strip-run-a"
    } else {
        "stk-strip-run-b"
    };
    format!(
        "width:{strip_w}px;height:{size}px;will-change:transform;animation:{anim_name} {dur_ms}ms steps({frames}, end) 2;"
    )
}

/// Sticker thông minh: tự phát hiện sprite động (`frames >= 2`).
/// - Tin mới nhận/gửi (`autoplay = true`): chạy 2 nhịp rồi tự dừng ở khung đầu.
/// - Tin lịch sử cũ: đứng yên (0% CPU), rê chuột vào (`onmouseenter`) chạy lại 2 nhịp.
/// - Sticker tĩnh hoặc đang tải sprite: hiển thị ảnh tĩnh sắc nét bình thường.
#[component]
pub fn AnimatedSticker(
    id: i64,
    #[props(default = 130)] size: u32,
    #[props(default = false)] autoplay: bool,
) -> Element {
    let sprite = use_resource(use_reactive!(|id| async move {
        api::sticker_sprite_meta(id).await
    }));
    let mut play_gen = use_signal(move || if autoplay { 1u64 } else { 0u64 });
    let meta_opt = sprite.read().as_ref().and_then(|x| x.clone());

    if let Some(meta) = meta_opt {
        let gen = *play_gen.read();
        let strip_style = sticker_strip_style(meta.frames, size, gen);
        return rsx! {
            span {
                class: "sticker-anim-wrap",
                style: "width:{size}px;height:{size}px",
                onmouseenter: move |_| {
                    let next = *play_gen.peek() + 1;
                    play_gen.set(next);
                },
                img {
                    class: "sticker-strip",
                    src: "{meta.uri}",
                    style: "{strip_style}",
                    alt: "Sticker",
                    draggable: "false",
                }
            }
        };
    }

    rsx! {
        Img {
            src: sticker_src(id),
            class: "sticker-img".to_string(),
            width: size,
            fallback: "Sticker".to_string(),
        }
    }
}

/// Nhận diện sticker gửi dưới dạng GIF/ảnh (`chat.gif`/`chat.photo`) mà KHÔNG có
/// field `sticker` (điện thoại hay gửi sticker động kiểu này): URL nằm trên CDN
/// sticker Zalo (`zalo-api.zadn.vn`/`zadn.vn` + `emoticon`/`sticker`). Trả về
/// URL render trần — nếu không, tin rơi vào `MediaBubble` bị bọc khung
/// `.media-hit` (nền + bo góc) mà Zalo render trần tuyệt đối.
pub fn sticker_url_hint(att: &api::Attachment) -> Option<String> {
    if !matches!(att.kind.as_str(), "gif" | "image") {
        return None;
    }
    for cand in [&att.href, &att.url, &att.thumb] {
        let u = cand.trim();
        if u.is_empty() {
            continue;
        }
        let low = u.to_ascii_lowercase();
        if (low.contains("zadn.vn") || low.contains("zaloapp.com"))
            && (low.contains("emoticon") || low.contains("sticker"))
        {
            return Some(u.to_string());
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Tick trạng thái đã gửi (pending/sent/delivered/seen/failed) — SVG, không
// glyph unicode. Backend: chat-event {type:"delivered"|"seen", ts} đánh dấu
// các tin mine có ts <= mốc (wire trong main.rs).
// ---------------------------------------------------------------------------

#[component]
pub fn Tick(m: api::Message, #[props(default = crate::i18n::current())] lang: Lang) -> Element {
    if !m.mine {
        return rsx! {};
    }
    if m.failed {
        let lbl = t(lang, "Gửi lỗi", "Failed to send");
        return rsx! {
            span { class: "tick failed", title: lbl, aria_label: lbl,
                Icon { name: "warn".to_string(), size: 11 }
            }
        };
    }
    if m.pending {
        let lbl = t(lang, "Đang gửi", "Sending");
        return rsx! {
            span { class: "tick pending", title: lbl, aria_label: lbl,
                Icon { name: "clock".to_string(), size: 11 }
            }
        };
    }
    if m.seen {
        let lbl = t(lang, "Đã xem", "Seen");
        return rsx! {
            span { class: "tick seen", title: lbl, aria_label: lbl,
                Icon { name: "double-check".to_string(), size: 12 }
            }
        };
    }
    if m.delivered {
        let lbl = t(lang, "Đã nhận", "Delivered");
        return rsx! {
            span { class: "tick delivered", title: lbl, aria_label: lbl,
                Icon { name: "double-check".to_string(), size: 12 }
            }
        };
    }
    let lbl = t(lang, "Đã gửi", "Sent");
    rsx! {
        span { class: "tick", title: lbl, aria_label: lbl,
            Icon { name: "check".to_string(), size: 11 }
        }
    }
}

// ---------------------------------------------------------------------------
// Quote / reply rendered từ payload gốc
// ---------------------------------------------------------------------------

#[component]
pub fn QuoteBubble(ui: Ui, quote: QuoteInfo) -> Element {
    let lang = ui.lang();
    let ts = quote.ts;
    let msg_id = quote.msg_id.clone();
    let cli_id = quote.cli_id.clone();
    let can_jump = ts > 0 || !msg_id.is_empty() || !cli_id.is_empty();
    let body = if quote.msg.is_empty() {
        t(lang, "Nội dung không khả dụng", "Content unavailable").to_string()
    } else {
        quote.msg.clone()
    };
    let owner = if !quote.owner.is_empty() {
        quote.owner.clone()
    } else if !quote.owner_id.is_empty() {
        let my_uid = ui.my_uid.read().clone();
        if quote.owner_id == my_uid {
            t(lang, "Bạn", "You").to_string()
        } else {
            ui.group_info
                .read()
                .members
                .iter()
                .find(|m| m.uid == quote.owner_id)
                .map(|m| m.name.clone())
                .or_else(|| {
                    ui.threads
                        .read()
                        .iter()
                        .find(|t| t.id == quote.owner_id)
                        .map(|t| t.name.clone())
                })
                .unwrap_or_default()
        }
    } else {
        String::new()
    };
    let preview_fallback = crate::MsgPreviewModalState {
        title: t(lang, "Tin nhắn gốc", "Original message").to_string(),
        sender: owner.clone(),
        body: body.clone(),
        url: body
            .split_whitespace()
            .find(|w| w.starts_with("http://") || w.starts_with("https://"))
            .unwrap_or("")
            .to_string(),
        ts,
        hint: t(
            lang,
            "Tin nhắn nằm ngoài phạm vi lịch sử hiện có trên máy",
            "Message is outside locally synced history",
        )
        .to_string(),
        restore_item: None,
    };
    if can_jump {
        rsx! {
            button {
                class: "quote",
                title: t(lang, "Nhấn để xem tin gốc", "Click to view original message"),
                aria_label: t(lang, "Xem tin gốc được trả lời", "View original replied message"),
                r#type: "button",
                onclick: move |e| {
                    e.stop_propagation();
                    crate::jump_to_with_preview(
                        ui,
                        msg_id.clone(),
                        cli_id.clone(),
                        ts,
                        Some(preview_fallback.clone()),
                    );
                },
                span { class: "qbar" }
                span { class: "qmain",
                    if !owner.is_empty() {
                        b { "{owner}" }
                    }
                    span { class: "qtext", "{body}" }
                }
                span { class: "qgo", Icon { name: "chevron-right".to_string(), size: 14 } }
            }
        }
    } else {
        rsx! {
            button {
                class: "quote",
                r#type: "button",
                title: t(lang, "Nhấn để xem nội dung tin được trả lời", "Click to preview replied message"),
                aria_label: t(lang, "Tin được trả lời", "Replied message"),
                onclick: move |e| {
                    e.stop_propagation();
                    let mut ui = ui;
                    ui.msg_preview_modal.set(Some(preview_fallback.clone()));
                },
                span { class: "qbar" }
                span { class: "qmain",
                    if !owner.is_empty() {
                        b { "{owner}" }
                    }
                    span { class: "qtext", "{body}" }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Voice bubble: audio player thật + thời lượng + trạng thái gửi
// ---------------------------------------------------------------------------

fn sanitize_dom_id(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect()
}

fn voice_audio_dom_id(msg_id: &str, ts: i64) -> String {
    let clean = sanitize_dom_id(msg_id);
    if clean.is_empty() {
        format!("va-{}", ts.unsigned_abs())
    } else {
        format!("va-{clean}")
    }
}

fn voice_toggle_js(audio_id: &str, play: bool) -> String {
    let safe_id = sanitize_dom_id(audio_id);
    let id_js = serde_json::to_string(&safe_id).unwrap_or_else(|_| "\"\"".to_string());
    if play {
        format!(
            "(()=>{{const a=document.getElementById({id_js});if(a){{document.querySelectorAll('audio.v-audio-hidden').forEach(x=>{{if(x!==a)x.pause();}});a.play().catch(()=>{{}});}}}})()"
        )
    } else {
        format!("(()=>{{const a=document.getElementById({id_js});if(a)a.pause();}})()")
    }
}

#[component]
pub fn VoiceBubble(ui: Ui, m: api::Message, att: api::Attachment) -> Element {
    let mut playing = use_signal(|| false);
    let lang = ui.lang();
    let dur = if att.size > 0 { att.size } else { voice_duration(&m) };
    let upload = upload_for(ui, &m);
    let label = if dur > 0 {
        mmss(dur)
    } else {
        t(lang, "Tin nhắn thoại", "Voice message").into()
    };
    if att.url.is_empty() {
        // Chưa có href (đang upload / backend TODO): khung giữ chỗ + progress.
        let pct = upload.map(|(d, t)| if t > 0 { (d * 100) / t } else { 0 });
        return rsx! {
            div { class: "voice-bubble pending",
                span { class: "v-ico", Icon { name: "mic".to_string(), size: 16 } }
                div { class: "v-meta",
                    div { class: "v-label", "{label}" }
                    if let Some(p) = pct {
                        div { class: "up-bar", div { class: "up-fill", style: "width:{p}%" } }
                    }
                }
                if let Some(p) = pct {
                    span { class: "v-up", "{p}%" }
                } else if m.pending {
                    span { class: "spin-dot" }
                }
            }
        };
    }
    let audio_id = voice_audio_dom_id(&m.id, m.ts);
    let aid_toggle = audio_id.clone();
    rsx! {
        div { class: if *playing.read() { "voice-bubble playing" } else { "voice-bubble" },
            button {
                class: "v-play",
                r#type: "button",
                title: if *playing.read() {
                    t(lang, "Tạm dừng", "Pause")
                } else {
                    t(lang, "Phát tin nhắn thoại", "Play voice message")
                },
                onclick: move |e| {
                    e.stop_propagation();
                    let next = !*playing.read();
                    playing.set(next);
                    let js = voice_toggle_js(&aid_toggle, next);
                    let _ = dioxus::document::eval(&js);
                },
                Icon {
                    name: if *playing.read() { "pause".to_string() } else { "play".to_string() },
                    size: 14,
                }
            }
            div { class: "v-wave", aria_hidden: "true",
                for (wi, h) in WAVE_HEIGHTS.iter().enumerate() {
                    {
                        let delay = (wi * 70) % 490;
                        rsx! {
                            span {
                                key: "{wi}",
                                class: "v-bar",
                                style: "height:{h}%;animation-delay:{delay}ms",
                            }
                        }
                    }
                }
            }
            div { class: "v-meta",
                div { class: "v-label", "{label}" }
            }
            audio {
                id: "{audio_id}",
                src: "{att.url}",
                preload: "metadata",
                class: "v-audio-hidden",
                onended: move |_| playing.set(false),
                onpause: move |_| playing.set(false),
                onplay: move |_| playing.set(true),
            }
        }
    }
}

/// Dải thanh waveform trang trí (tỉ lệ %, không đổi theo audio thật —
/// WebKitGTK không đọc được duration từ JXL/ogg đủ tin cậy).
const WAVE_HEIGHTS: &[u32] = &[38, 62, 90, 55, 74, 45, 84, 60, 34, 70, 92, 50, 66, 40, 78];

// ---------------------------------------------------------------------------
// File bubble + upload progress từ event `upload-progress`
// ---------------------------------------------------------------------------

/// Tiến trình upload đang chạy cho tin này (match theo id/kl_id chứa mã
/// upload) — `None` nếu không có luồng nào khớp.
pub fn upload_for(_ui: Ui, _m: &api::Message) -> Option<(i64, i64)> {
    // Backend hiện phát `upload-progress {id,done,total}` với id sinh theo
    // thread (`up-<tid>-<nanos>`), chưa gắn vào tin optimistic → không map
    // được từng tin. Tiến trình hiển thị qua chip toàn composer.
    None
}

/// Progress mới nhất đang chạy (done < total) để gắn vào pending file row.
pub fn active_upload(ui: Ui) -> Option<(i64, i64)> {
    let map = ui.uploads.read().clone();
    map.values()
        .copied()
        .find(|&(d, t)| t > 0 && d < t)
        .or_else(|| map.values().next().copied())
}

/// Bubble liên kết (thumb + title + desc + host, bấm mở ngoài). Thumb của
/// payload hay là ảnh CDN hết hạn (photo-stal 404) → hiện Zx placeholder to
/// đùng; khi đó rẽ sang card `parselink` (ảnh web thật, title/desc từ payload
/// làm dự phòng) — xử lý hooks riêng nên component tách khỏi `bubble_body`.
#[component]
pub fn LinkBubble(ui: Ui, att: api::Attachment) -> Element {
    let mut thumb_failed = use_signal(|| false);
    let open_url = att.url.trim().to_string();
    let href_url = if att.href.trim().is_empty() {
        open_url.clone()
    } else {
        att.href.trim().to_string()
    };
    let card_url = if href_url.is_empty() { open_url.clone() } else { href_url.clone() };
    let domain_hint = open_url
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or("")
        .to_string();
    let show_thumb = !att.thumb.is_empty() && !*thumb_failed.read();
    if show_thumb {
        let t = att.thumb.clone();
        let t_title = att.title.clone();
        let t_detail = att.detail.clone();
        let t_hint = domain_hint.clone();
        let cu = card_url.clone();
        rsx! {
            button {
                class: "link-bubble msg-link-preview clickable",
                r#type: "button",
                title: cu.clone(),
                onclick: move |_| crate::open_external(&cu),
                Img {
                    key: "lt-{t}",
                    src: t,
                    class: "link-thumb".to_string(),
                    width: 240,
                    fallback: String::new(),
                    on_error: move |_| thumb_failed.set(true),
                }
                div { class: "link-meta",
                    div { class: "link-title", "{t_title}" }
                    if !t_detail.is_empty() {
                        div { class: "muted tiny link-desc", "{t_detail}" }
                    }
                    if !t_hint.is_empty() {
                        div { class: "link-host tiny", "{t_hint}" }
                    }
                }
            }
        }
    } else {
        rsx! {
            crate::ui::rich::LinkPreviewCard {
                ui,
                url: card_url,
                fallback_title: if att.title.is_empty() { None } else { Some(att.title.clone()) },
                fallback_desc: if att.detail.is_empty() { None } else { Some(att.detail.clone()) },
            }
        }
    }
}

fn file_ext_label(title: &str, url: &str) -> String {    let pick = |s: &str| {
        let base = s.split('?').next().unwrap_or(s);
        let seg = base.rsplit('/').next().unwrap_or(base);
        seg.rsplit_once('.')
            .map(|(_, e)| e.trim().to_ascii_uppercase())
            .filter(|e| !e.is_empty() && e.len() <= 5 && e.chars().all(|c| c.is_ascii_alphanumeric()))
    };
    pick(title).or_else(|| pick(url)).unwrap_or_else(|| "FILE".to_string())
}

fn file_ext_tone(ext: &str) -> &'static str {
    match ext {
        "PDF" => "fext-red",
        "DOC" | "DOCX" | "MD" | "TXT" | "RTF" => "fext-blue",
        "XLS" | "XLSX" | "CSV" => "fext-green",
        "PPT" | "PPTX" | "ZIP" | "RAR" | "7Z" => "fext-orange",
        "PNG" | "JPG" | "JPEG" | "WEBP" | "GIF" | "SVG" => "fext-purple",
        _ => "fext-cyan",
    }
}

#[component]
pub fn FileBubble(ui: Ui, m: api::Message, att: api::Attachment) -> Element {
    let lang = ui.lang();
    let size = fmt_size(att.size);
    let pct = upload_for(ui, &m).map(|(d, t)| if t > 0 { (d * 100 / t).min(100) } else { 0 });
    let url = if att.href.is_empty() { att.url.clone() } else { att.href.clone() };
    let name = m::file_name_hint("file", &att.title, &url);
    let ext = file_ext_label(&att.title, &url);
    let tone = file_ext_tone(&ext);
    let savable = !url.trim().is_empty();
    // File đã từng tải về máy (downloads/): mở trực tiếp từ đĩa thay vì tải lại
    // URL remote (token hay chết với tin cũ/sync) — tra cứu async một lần.
    let lookup_title = att.title.clone();
    let lookup_url = url.clone();
    let local_res =
        use_resource(use_reactive!(|lookup_title, lookup_url| async move {
            api::lookup_saved_file(&lookup_title, &lookup_url).await
        }));
    let cached_saved = ui.saved_files.read().get(&url).cloned();
    let local_path = cached_saved
        .filter(|p| !p.is_empty())
        .or_else(|| local_res.read().as_ref().and_then(|x| x.clone()));
    let has_local = local_path.as_deref().is_some_and(|p| !p.is_empty());
    let local_path_open = local_path.clone().unwrap_or_default();
    let is_downloading = ui.downloading_files.read().contains(&url);
    let has_light_thumb = !att.thumb.trim().is_empty();
    // Thumb file chết (CDN hết hạn → 404) thì ẩn hẳn preview, đỡ hiện
    // placeholder Zx to đùng như thẻ lỗi.
    let mut thumb_failed = use_signal(|| false);
    let show_thumb = has_light_thumb && !*thumb_failed.read();
    let thumb_src = att.thumb.clone();
    let open_url = url.clone();
    let open_name = name.clone();
    let open_local_arg = local_path_open.clone();
    rsx! {
        div { class: "file-bubble-wrap",
            if show_thumb {
                button {
                    class: "file-thumb-preview",
                    r#type: "button",
                    title: t(lang, "Xem nhanh ảnh gốc", "Quick preview original image"),
                    onclick: {
                        let full = att.thumb.clone();
                        move |e| {
                            e.stop_propagation();
                            crate::open_media_lightbox(ui, crate::LightboxItem::photo(full.clone()));
                        }
                    },
                    Img {
                        key: "ft-{thumb_src}",
                        src: thumb_src,
                        class: "file-thumb-img".to_string(),
                        width: 320,
                        fallback: String::new(),
                        on_error: move |_| thumb_failed.set(true),
                    }
                }
            }
            div {
                class: "file-bubble",
                title: if has_local {
                    t(lang, "Tệp đã có trên máy — nhấn để mở ngay", "File saved locally — click to open")
                } else if is_downloading {
                    t(lang, "Đang tải tệp về máy…", "Downloading file…")
                } else if savable {
                    t(lang, "Nhấn để tải về máy và mở ngay", "Click to download and open")
                } else {
                    t(lang, "Tệp không còn tải được từ máy chủ (chỉ còn trên thiết bị đã gửi)", "File is no longer available on the server (only on sender's device)")
                },
                onclick: move |e| {
                    if has_local || savable {
                        e.stop_propagation();
                        crate::open_or_download_file(ui, open_url.clone(), open_name.clone(), open_local_arg.clone(), true);
                    }
                },
                span { class: "info-fext {tone}", "{ext}" }
                div { class: "file-meta",
                    div { class: "file-name", "{att.title}" }
                    div { class: "file-sub",
                        if is_downloading {
                            "{t(lang, \"Đang tải về máy…\", \"Downloading…\")}"
                        } else if has_local {
                            if size.is_empty() {
                                "{t(lang, \"Đã tải về máy — bấm để mở\", \"Downloaded — click to open\")}"
                            } else {
                                "{size} · {t(lang, \"Đã tải — bấm để mở\", \"Downloaded — click to open\")}"
                            }
                        } else if size.is_empty() && !savable {
                            "{t(lang, \"Tệp không còn tồn tại trên máy chủ\", \"File no longer available on server\")}"
                        } else if size.is_empty() {
                            "{t(lang, \"Tệp đính kèm — bấm để tải & mở\", \"Attachment — click to download & open\")}"
                        } else if !savable {
                            "{size} · {t(lang, \"không còn link tải\", \"download link expired\")}"
                        } else {
                            "{size}"
                        }
                    }
                    if let Some(p) = pct {
                        div { class: "up-bar", div { class: "up-fill", style: "width:{p}%" } }
                    }
                }
                div { class: "file-actions",
                    if has_local {
                        button {
                            class: "icon-btn",
                            title: t(lang, "Mở tệp đã lưu trên máy", "Open local file"),
                            onclick: {
                                let p = local_path_open.clone();
                                move |e| {
                                    e.stop_propagation();
                                    crate::open_local(&p);
                                }
                            },
                            Icon { name: "folder".to_string(), size: 14 }
                        }
                    } else if savable {
                        button {
                            class: "icon-btn",
                            disabled: is_downloading,
                            title: t(lang, "Tải xuống máy", "Download"),
                            onclick: {
                                let url = url.clone();
                                let name = name.clone();
                                move |e| {
                                    e.stop_propagation();
                                    crate::open_or_download_file(ui, url.clone(), name.clone(), String::new(), false);
                                }
                            },
                            Icon { name: "download".to_string(), size: 14 }
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Ảnh / GIF / video bubble (thống nhất badge + lightbox)
// ---------------------------------------------------------------------------

#[component]
pub fn MediaBubble(
    ui: Ui,
    att: api::Attachment,
    caption: String,
    /// Kích thước khai báo trong content JSON (thumb_width/width…) — dùng làm
    /// `aspect-ratio` của khung trước khi ảnh về, tránh nhảy layout.
    #[props(default)]
    dims: Option<(u32, u32)>,
    /// Thời lượng video (giây) nếu có trong metadata JSON.
    #[props(default = 0)]
    duration_secs: i64,
) -> Element {
    let lang = ui.lang();
    let src = m::media_src(&att.kind, &att.thumb, &att.url, &att.href);
    // Xoay key theo URL GỐC (khớp key lightbox lưu), không theo thumb —
    // như `getMediaRot(href || rawUrl)` của Image.svelte.
    let rot = m::rot_get(&ui.media_rot.read(), &src.full);
    let ratio = m::ratio_css(dims, rot);
    let lightbox_item = crate::LightboxItem::media(
        src.full.clone(),
        src.preview.clone(),
        src.video,
    );
    let kind_label = match m::MediaKind::from(&att.kind, &src.preview) {
        m::MediaKind::Image => t(lang, "Ảnh", "Photo"),
        m::MediaKind::Gif => "GIF",
        m::MediaKind::Video => "Video",
    };

    // --- GIF dạng video (chat.gif href mp4/webm): <video autoplay loop muted>,
    // dừng ngoài viewport nhờ IntersectionObserver (js một lần toàn app). ---
    if src.video && att.kind == "gif" {
        let video_src = src.preview.clone();
        return rsx! {
            div { class: "media-bubble",
                div {
                    class: "media-hit",
                    title: t(lang, "Mở GIF", "Open GIF"),
                    onclick: move |e| {
                        e.stop_propagation();
                        crate::open_media_lightbox(ui, lightbox_item.clone());
                    },
                    video {
                        class: "msg-video animated",
                        src: "{video_src}",
                        autoplay: true,
                        loop: true,
                        muted: true,
                        playsinline: true,
                        preload: "metadata",
                        style: "aspect-ratio:{ratio}",
                        draggable: "false",
                    }
                    span { class: "gif-badge", "GIF" }
                }
                if !caption.is_empty() {
                    div { class: "media-caption", "{caption}" }
                }
            }
        };
    }

    // --- video thật: khung thẻ video riêng biệt (poster + badge VIDEO/thời lượng + nút Play kính mờ). ---
    if src.video {
        let open_item = lightbox_item.clone();
        return rsx! {
            div { class: "media-bubble",
                MediaVideoCard {
                    ui,
                    poster: src.poster.clone(),
                    open_item,
                    caption: caption.clone(),
                    ratio,
                    duration_secs,
                }
            }
        };
    }

    // --- ảnh / GIF file: khung tỉ lệ khai báo + xoay theo lightbox. ---
    let preview = src.preview.clone();
    let open_item = lightbox_item.clone();
    let fallback_url = if src.full.is_empty() { preview.clone() } else { src.full.clone() };
    let fallback_name = m::file_name_hint(&att.kind, &att.title, &fallback_url);
    rsx! {
        MediaImageCard {
            ui,
            preview,
            open_item,
            caption: caption.clone(),
            ratio,
            rot,
            kind_label,
            fallback_url,
            fallback_name,
        }
    }
}

/// Hiển thị cụm nhiều ảnh (album) gom gọn trong 1 bong bóng duy nhất (kèm text chú thích nếu có),
/// bố cục mosaic cân đối theo số ảnh (2: 2 cột, 3: 1 lớn + 2 nhỏ, 4: 2×2, 5+: lưới 3 cột).
#[component]
pub fn PhotoGroupBubble(ui: Ui, photos: Vec<api::Message>) -> Element {
    let lang = ui.lang();
    let total = photos.len();
    let grid_cls = match total {
        0..=1 => "photo-album n1",
        2 => "photo-album n2",
        3 => "photo-album n3",
        4 => "photo-album n4",
        _ => "photo-album n5",
    };
    let mut captions: Vec<String> = Vec::new();
    for p in &photos {
        let cap = api::photo_caption_of(p);
        if !cap.is_empty() && !captions.contains(&cap) {
            captions.push(cap);
        }
    }
    let caption = captions.join("\n");
    let show_cap = total.min(9);
    let extra = total.saturating_sub(9);

    rsx! {
        div { class: "media-bubble photo-album-wrap",
            div { class: "{grid_cls}",
                for (idx, p) in photos.iter().take(show_cap).enumerate() {
                    if let Some(att) = p.attachment.as_ref() {
                        {
                            let src = m::media_src(&att.kind, &att.thumb, &att.url, &att.href);
                            let preview = src.preview.clone();
                            let open_item = crate::LightboxItem::media(
                                if src.full.is_empty() { preview.clone() } else { src.full.clone() },
                                preview.clone(),
                                src.video,
                            );
                            let tile_cls = if total == 3 && idx == 0 {
                                "photo-album-tile span2"
                            } else {
                                "photo-album-tile"
                            };
                            let more_badge = extra > 0 && idx + 1 == show_cap;
                            rsx! {
                                div {
                                    key: "alb-{idx}-{p.ts}",
                                    class: "{tile_cls}",
                                    title: t(lang, "Nhấn để xem ảnh lớn", "Click to view full photo"),
                                    onclick: move |e| {
                                        e.stop_propagation();
                                        crate::open_media_lightbox(ui, open_item.clone());
                                    },
                                    Img {
                                        src: preview,
                                        class: "photo-album-img".to_string(),
                                        width: 360,
                                        fallback: String::new(),
                                    }
                                    if more_badge {
                                        div { class: "photo-album-more", "+{extra}" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if !caption.is_empty() {
                div { class: "media-caption", "{caption}" }
            }
        }
    }
}

/// Khung thẻ video riêng biệt cho chat: poster sắc nét theo đúng tỉ lệ, lớp phủ
/// scrim giúp phân biệt ngay với ảnh tĩnh, badge góc trái trên (`VIDEO` + thời lượng),
/// và nút Play tròn kính mờ căn tâm quang học mở trực tiếp trình phát Lightbox.
#[component]
fn MediaVideoCard(
    ui: Ui,
    poster: String,
    open_item: crate::LightboxItem,
    caption: String,
    ratio: String,
    duration_secs: i64,
) -> Element {
    let lang = ui.lang();
    let dur_text = if duration_secs > 0 {
        mmss(duration_secs)
    } else {
        String::new()
    };
    let open_click = open_item.clone();
    let open_key = open_item;

    rsx! {
        div {
            class: "media-hit video-card",
            style: "aspect-ratio:{ratio}",
            role: "button",
            tabindex: "0",
            title: t(lang, "Nhấn để xem video", "Click to play video"),
            onclick: move |e| {
                e.stop_propagation();
                crate::open_media_lightbox(ui, open_click.clone());
            },
            onkeydown: move |e| {
                if e.key() == Key::Enter || matches!(e.key(), Key::Character(ref s) if s == " ") {
                    e.prevent_default();
                    crate::open_media_lightbox(ui, open_key.clone());
                }
            },
            if !poster.is_empty() {
                Img {
                    src: poster,
                    class: "video-poster-img".to_string(),
                    width: 560,
                    fallback: String::new(),
                }
            } else {
                div { class: "video-poster-empty",
                    Icon { name: "video".to_string(), size: 32 }
                }
            }
            div { class: "video-scrim", aria_hidden: "true" }
            div { class: "video-chip",
                Icon { name: "video".to_string(), size: 12 }
                span { "VIDEO" }
                if !dur_text.is_empty() {
                    span { class: "video-chip-sep", "·" }
                    span { class: "video-chip-dur", "{dur_text}" }
                }
            }
            span { class: "video-play-btn", aria_hidden: "true",
                Icon { name: "play".to_string(), size: 22 }
            }
        }
        if !caption.is_empty() {
            div { class: "media-caption", "{caption}" }
        }
    }
}

/// Thẻ ảnh (kèm placeholder tỉ lệ + fallback "Xem ngoài" khi decode hỏng).
/// Tách component riêng để giữ signal `failed` theo từng ảnh.
#[component]
fn MediaImageCard(
    ui: Ui,
    preview: String,
    open_item: crate::LightboxItem,
    caption: String,
    ratio: String,
    rot: u32,
    kind_label: &'static str,
    fallback_url: String,
    fallback_name: String,
) -> Element {
    let lang = ui.lang();
    let mut failed = use_signal(|| false);
    let open = {
        let item = open_item.clone();
        move |_: ()| {
            crate::open_media_lightbox(ui, item.clone());
        }
    };

    if *failed.read() {
        return rsx! {
            div { class: "media-bubble",
                div { class: "media-fallback",
                    span { class: "mf-ico", Icon { name: "image".to_string(), size: 18 } }
                    span { class: "mf-text", "{kind_label} {t(lang, \"quá lớn hoặc không xem nổi trong khung chat\", \"is too large or cannot be displayed in chat\")}" }
                    span { class: "mf-actions",
                        button {
                            class: "btn ghost small",
                            title: t(lang, "Tải về rồi mở bằng app hệ thống", "Download and open with system app"),
                            onclick: {
                                let url = fallback_url.clone();
                                let name = fallback_name.clone();
                                move |_| crate::view_outside(ui, url.clone(), name.clone())
                            },
                            "{t(lang, \"Xem ngoài\", \"Open externally\")}"
                        }
                        button {
                            class: "btn ghost small",
                            title: t(lang, "Mở liên kết trong trình duyệt", "Open link in browser"),
                            onclick: {
                                let url = fallback_url.clone();
                                move |_| crate::open_external(&url)
                            },
                            "{t(lang, \"Mở liên kết\", \"Open link\")}"
                        }
                    }
                }
                if !caption.is_empty() {
                    div { class: "media-caption", "{caption}" }
                }
            }
        };
    }

    let tf = if rot != 0 {
        format!("transform:rotate({rot}deg)")
    } else {
        String::new()
    };
    rsx! {
        div { class: "media-bubble",
            button {
                class: "media-hit",
                title: t(lang, "Mở ảnh", "Open photo"),
                r#type: "button",
                style: "aspect-ratio:{ratio}",
                onclick: move |e| {
                    e.stop_propagation();
                    open(());
                },
                div { class: "media-rot", style: "{tf}",
                    Img {
                        src: preview.clone(),
                        class: "msg-img".to_string(),
                        width: 560,
                        fallback: String::new(),
                        on_error: move |_| failed.set(true),
                    }
                }
            }
            if !caption.is_empty() {
                div { class: "media-caption", "{caption}" }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Location bubble — bản đồ trực quan (OSM tiles / ảnh tĩnh) + Avatar check-in pin
// ---------------------------------------------------------------------------

/// Trích toạ độ `(lat, lon)` từ chuỗi `"10.77,106.70"` hoặc URL Google Maps (`?q=lat,lon`, `@lat,lon`).
pub fn parse_lat_lon(att: &api::Attachment) -> Option<(f64, f64)> {
    fn from_pair(s: &str) -> Option<(f64, f64)> {
        let mut parts = s.split(',');
        let lat: f64 = parts.next()?.trim().parse().ok()?;
        let lon: f64 = parts
            .next()?
            .trim()
            .split(|c: char| !c.is_ascii_digit() && c != '.' && c != '-' && c != '+')
            .next()?
            .parse()
            .ok()?;
        if (-85.0..=85.0).contains(&lat) && (-180.0..=180.0).contains(&lon) && (lat != 0.0 || lon != 0.0) {
            Some((lat, lon))
        } else {
            None
        }
    }
    for cand in [&att.href, &att.detail] {
        if let Some(pair) = from_pair(cand) {
            return Some(pair);
        }
    }
    for marker in ["q=", "query=", "ll=", "@"] {
        if let Some(pos) = att.url.find(marker) {
            let tail = &att.url[pos + marker.len()..];
            if let Some(pair) = from_pair(tail) {
                return Some(pair);
            }
        }
    }
    None
}

/// Tính `(tile_x, tile_y, offset_px_x, offset_px_y)` Web Mercator ở zoom `z` (mỗi tile 256×256px).
fn lat_lon_to_tile(lat: f64, lon: f64, z: u32) -> (i32, i32, f64, f64) {
    let n = (1u64 << z) as f64;
    let xf = (lon + 180.0) / 360.0 * n;
    let lat_rad = lat.to_radians();
    let yf = (1.0 - (lat_rad.tan() + 1.0 / lat_rad.cos()).ln() / std::f64::consts::PI) / 2.0 * n;
    let tx = xf.floor() as i32;
    let ty = yf.floor() as i32;
    let px = (xf - tx as f64) * 256.0;
    let py = (yf - ty as f64) * 256.0;
    (tx, ty, px, py)
}

#[component]
pub fn LocationBubble(
    ui: Ui,
    att: api::Attachment,
    sender_avatar: String,
    sender_name: String,
) -> Element {
    let lang = ui.lang();
    let maps_url = if !att.url.trim().is_empty() {
        att.url.clone()
    } else {
        format!("https://www.google.com/maps/search/?api=1&query={}", urlencoding(&att.title))
    };
    let coords = parse_lat_lon(&att);
    let copy_addr = att.title.clone();
    let map_open_url = maps_url.clone();
    let zoom = 15u32;
    let tile_grid = coords.map(|(lat, lon)| {
        let (tx, ty, px, py) = lat_lon_to_tile(lat, lon, zoom);
        // Khung hiển thị bản đồ 300×156px; tâm lưới 3×3 (768×768px) ở tile giữa (offset 256 + px, 256 + py).
        let shift_x = 150.0 - (256.0 + px);
        let shift_y = 78.0 - (256.0 + py);
        let max_t = (1i32 << zoom) - 1;
        let mut urls = Vec::with_capacity(9);
        for dy in -1..=1 {
            for dx in -1..=1 {
                let x = (tx + dx).rem_euclid(max_t + 1);
                let y = (ty + dy).clamp(0, max_t);
                urls.push(format!("https://tile.openstreetmap.org/{zoom}/{x}/{y}.png"));
            }
        }
        (shift_x, shift_y, urls)
    });
    let pin_label = if sender_name.trim().is_empty() {
        t(lang, "Vị trí", "Location").to_string()
    } else {
        sender_name
    };

    rsx! {
        div { class: "loc-bubble",
            div {
                class: "loc-map-stage",
                title: "{map_open_url}",
                onclick: {
                    let u = map_open_url.clone();
                    move |e| {
                        e.stop_propagation();
                        crate::open_external(&u);
                    }
                },
                if !att.thumb.is_empty() {
                    Img { src: att.thumb.clone(), class: "loc-map".to_string(), width: 320, fallback: String::new() }
                } else if let Some((sx, sy, tiles)) = tile_grid {
                    div {
                        class: "loc-tile-grid",
                        style: "transform: translate({sx:.1}px, {sy:.1}px);",
                        for (i, turl) in tiles.into_iter().enumerate() {
                            img {
                                key: "tile-{i}",
                                class: "loc-tile",
                                src: "{turl}",
                                alt: "",
                                draggable: "false",
                            }
                        }
                    }
                } else {
                    div { class: "loc-map ph",
                        div { class: "loc-grid-bg", aria_hidden: "true" }
                    }
                }
                // Avatar check-in pin đặt đúng tâm tọa độ giống bản đồ Zalo
                div { class: "loc-avatar-pin",
                    span { class: "loc-pin-pulse", aria_hidden: "true" }
                    div { class: "loc-pin-head",
                        Avatar { src: sender_avatar.clone(), name: pin_label.clone(), size: 32, group: false }
                    }
                    span { class: "loc-pin-tip", aria_hidden: "true" }
                }
                span { class: "loc-gmaps-chip",
                    Icon { name: "pin-map".to_string(), size: 11 }
                    span { "Google Maps" }
                }
            }
            div {
                class: "loc-meta clickable",
                title: "{maps_url}",
                onclick: {
                    let u = maps_url.clone();
                    move |e| {
                        e.stop_propagation();
                        crate::open_external(&u);
                    }
                },
                div { class: "loc-meta-text",
                    div { class: "loc-title", "{att.title}" }
                    if !att.detail.is_empty() && att.detail != att.title {
                        div { class: "muted tiny", "{att.detail}" }
                    }
                }
                button {
                    class: "icon-btn loc-copy-btn",
                    r#type: "button",
                    title: t(lang, "Sao chép địa chỉ", "Copy address"),
                    onclick: move |e| {
                        e.stop_propagation();
                        crate::copy_text(ui, copy_addr.clone());
                    },
                    Icon { name: "copy".to_string(), size: 13 }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Danh thiếp kèm SĐT (`recommened.user` / `chat.contact`)
// ---------------------------------------------------------------------------

#[component]
pub fn ContactBubble(ui: Ui, att: api::Attachment) -> Element {
    let lang = ui.lang();
    let phone = att.detail.trim().to_string();
    let uid = att.href.trim().to_string();
    let qr_url = att.url.trim().to_string();
    let name = att.title.clone();
    rsx! {
        div { class: "vcard-bubble",
            div { class: "vcard-top",
                Avatar { src: att.thumb.clone(), name: name.clone(), size: 46, group: false }
                div { class: "vcard-meta",
                    div { class: "vcard-kicker",
                        Icon { name: "contact".to_string(), size: 12 }
                        span { "{t(lang, \"Danh thiếp Zalo\", \"Zalo Contact\")}" }
                    }
                    div { class: "vcard-name", "{name}" }
                    if !phone.is_empty() {
                        div { class: "vcard-phone", "{phone}" }
                    }
                }
                if !qr_url.is_empty() {
                    button {
                        class: "vcard-qr-btn",
                        r#type: "button",
                        title: t(lang, "Xem mã QR danh thiếp", "View contact QR code"),
                        onclick: {
                            let q = qr_url.clone();
                            move |e| {
                                e.stop_propagation();
                                crate::open_media_lightbox(ui, crate::LightboxItem::photo(q.clone()));
                            }
                        },
                        Img { src: qr_url.clone(), class: "vcard-qr-img".to_string(), width: 96, fallback: "QR".to_string() }
                    }
                }
            }
            div { class: "vcard-acts",
                if !phone.is_empty() {
                    button {
                        class: "vcard-btn",
                        r#type: "button",
                        onclick: {
                            let p = phone.clone();
                            move |e| {
                                e.stop_propagation();
                                crate::copy_text(ui, p.clone());
                            }
                        },
                        Icon { name: "copy".to_string(), size: 12 }
                        span { "{t(lang, \"Sao chép SĐT\", \"Copy phone\")}" }
                    }
                }
                if !uid.is_empty() && uid != "0" {
                    button {
                        class: "vcard-btn primary",
                        r#type: "button",
                        onclick: {
                            let target = uid.clone();
                            move |e| {
                                e.stop_propagation();
                                crate::open_direct_chat(ui, target.clone());
                            }
                        },
                        Icon { name: "chat".to_string(), size: 12 }
                        span { "{t(lang, \"Nhắn tin\", \"Message\")}" }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Thẻ tài khoản ngân hàng + VietQR (từ `zinstant.bankcard` hoặc cú pháp text)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct BankCardInfo {
    pub bin: String,
    pub short_name: String,
    pub bank_name: String,
    pub account_no: String,
    pub holder: String,
}

impl BankCardInfo {
    pub fn vietqr_url(&self) -> String {
        if self.bin.is_empty() || self.account_no.is_empty() {
            return String::new();
        }
        let mut url = format!(
            "https://img.vietqr.io/image/{}-{}-compact.png",
            self.bin, self.account_no
        );
        if !self.holder.trim().is_empty() {
            url.push_str(&format!("?accountName={}", urlencoding(self.holder.trim())));
        }
        url
    }
}

const VN_BANKS: &[(&str, &str, &str, &[&str])] = &[
    ("970436", "VCB", "Vietcombank", &["vcb", "vietcombank"]),
    ("970407", "TCB", "Techcombank", &["tcb", "techcombank"]),
    ("970416", "ACB", "Ngân hàng ACB", &["acb"]),
    ("970422", "MB", "MB Bank", &["mb", "mbbank", "mb bank"]),
    ("970418", "BIDV", "BIDV", &["bidv"]),
    ("970415", "VTB", "VietinBank", &["vtb", "vietinbank", "vietin"]),
    ("970432", "VPB", "VPBank", &["vpb", "vpbank"]),
    ("970423", "TPB", "TPBank", &["tpb", "tpbank"]),
    ("970403", "STB", "Sacombank", &["stb", "sacombank"]),
    ("970437", "HDB", "HDBank", &["hdb", "hdbank"]),
    ("970441", "VIB", "VIB", &["vib"]),
    ("970443", "SHB", "SHB", &["shb"]),
    ("970448", "OCB", "OCB", &["ocb"]),
    ("970426", "MSB", "MSB", &["msb", "maritimebank"]),
    ("970440", "SEAB", "SeABank", &["seab", "seabank"]),
    ("970405", "AGR", "Agribank", &["agr", "agribank"]),
    ("970429", "SCB", "SCB", &["scb"]),
    ("970431", "EIB", "Eximbank", &["eib", "eximbank"]),
    ("970449", "LPB", "LPBank", &["lpb", "lpbank", "lienvietpostbank"]),
    ("970428", "NAB", "Nam A Bank", &["nab", "namabank"]),
    ("970425", "ABB", "ABBank", &["abb", "abbank"]),
    ("970409", "BAB", "Bac A Bank", &["bab", "bacabank"]),
    ("970406", "DAB", "DongA Bank", &["dab", "dongabank"]),
    ("970438", "BVB", "BaoViet Bank", &["bvb", "baovietbank"]),
    ("970414", "OJB", "OceanBank", &["oceanbank"]),
    ("970419", "NCB", "NCB", &["ncb"]),
    ("970446", "COOP", "Co-opBank", &["coopbank"]),
    ("546034", "CAKE", "CAKE by VPBank", &["cake"]),
    ("546035", "UBANK", "Ubank by VPBank", &["ubank"]),
    ("963388", "TIMO", "Timo Digital Bank", &["timo"]),
];

fn lookup_bank_by_bin(bin: &str) -> Option<(&'static str, &'static str)> {
    VN_BANKS
        .iter()
        .find(|(b, _, _, _)| *b == bin.trim())
        .map(|(_, short, full, _)| (*short, *full))
}

/// Nhận diện cú pháp tài khoản ngân hàng Việt Nam trong tin nhắn text (cả chiều gửi & chiều nhận),
/// ví dụ: `"ACB 123456\nNguyen Van A"`, `"VCB 0123456789"`, `"STK 123456 - ACB"`.
pub fn parse_bank_syntax(text: &str) -> Option<BankCardInfo> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > 260 || trimmed.contains("http://") || trimmed.contains("https://") {
        return None;
    }
    let mut found_bank: Option<(&'static str, &'static str, &'static str)> = None;
    let mut found_acc: Option<String> = None;
    let mut holder_lines: Vec<String> = Vec::new();

    for (line_idx, raw_line) in trimmed.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let mut line_had_bank_or_acc = false;
        let low_line = line.to_ascii_lowercase();
        if found_bank.is_none() {
            for &(bin, short, full, aliases) in VN_BANKS {
                let matched = aliases.iter().any(|al| {
                    low_line
                        .split(|c: char| !c.is_ascii_alphanumeric())
                        .any(|tok| tok == *al)
                        || (al.contains(' ') && low_line.contains(al))
                });
                if matched {
                    found_bank = Some((bin, short, full));
                    line_had_bank_or_acc = true;
                    break;
                }
            }
        }
        if found_acc.is_none() {
            for tok in line.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')) {
                let digits: String = tok.chars().filter(|c| c.is_ascii_digit()).collect();
                // Số tài khoản NH Việt Nam: 5–20 chữ số, tránh nhận nhầm năm/ngày/giờ hoặc SĐT có +84.
                if (5..=20).contains(&digits.len()) && !tok.contains(':') {
                    found_acc = Some(digits);
                    line_had_bank_or_acc = true;
                    break;
                }
            }
        }
        if !line_had_bank_or_acc && line_idx > 0 && holder_lines.is_empty() {
            let clean = line
                .trim_start_matches(|c: char| matches!(c, '-' | ':' | '•' | ' '))
                .trim();
            if (3..=56).contains(&clean.len()) && clean.chars().all(|c| c.is_alphabetic() || c.is_whitespace()) {
                holder_lines.push(clean.to_string());
            }
        }
    }

    let (bin, short, full) = found_bank?;
    let acc = found_acc?;
    Some(BankCardInfo {
        bin: bin.to_string(),
        short_name: short.to_string(),
        bank_name: full.to_string(),
        account_no: acc,
        holder: holder_lines.into_iter().next().unwrap_or_default(),
    })
}

fn parse_bankcard_html(html: &str) -> Option<BankCardInfo> {
    let extract_by_id_or_class = |needle: &str| -> String {
        let Some(pos) = html.find(needle) else {
            return String::new();
        };
        let after = &html[pos + needle.len()..];
        let Some(gt) = after.find('>') else {
            return String::new();
        };
        let rest = &after[gt + 1..];
        let end = rest.find('<').unwrap_or(rest.len());
        rest[..end].trim().to_string()
    };
    let bin = extract_by_id_or_class("id=\"bank_bin\"");
    let number = extract_by_id_or_class("number_text");
    let mut name = extract_by_id_or_class("bank_info");
    if name.is_empty() {
        name = extract_by_id_or_class("normal_text");
    }
    if bin.is_empty() && number.is_empty() {
        return None;
    }
    let (short, fallback_name) = lookup_bank_by_bin(&bin).unwrap_or(("BANK", tr("Ngân hàng", "Bank")));
    let bank_name = if name.is_empty() {
        fallback_name.to_string()
    } else {
        name
    };
    Some(BankCardInfo {
        bin,
        short_name: short.to_string(),
        bank_name,
        account_no: number,
        holder: String::new(),
    })
}

#[component]
pub fn BankBubble(
    ui: Ui,
    #[props(default)]
    info: Option<BankCardInfo>,
    #[props(default)]
    data_url: String,
) -> Element {
    let lang = ui.lang();
    let mut loaded = use_signal(move || info.clone());
    let mut fetched = use_signal(|| false);
    let url_src = data_url.clone();
    use_effect(move || {
        if loaded.peek().is_none() && !*fetched.peek() && !url_src.is_empty() {
            fetched.set(true);
            let u = url_src.clone();
            spawn(async move {
                if let Ok(html) = zalo_app::rich::fetch_zinstant_payload(
                    &u,
                    &api::rich_cache_dir(),
                )
                .await
                {
                    if let Some(parsed) = parse_bankcard_html(&html) {
                        loaded.set(Some(parsed));
                    }
                }
            });
        }
    });

    let Some(card) = loaded.read().clone() else {
        return rsx! {
            div { class: "bank-bubble loading",
                span { class: "bank-badge", Icon { name: "bank".to_string(), size: 15 } }
                div { class: "bank-meta",
                    div { class: "bank-name", "{t(lang, \"Tài khoản ngân hàng\", \"Bank account\")}" }
                    div { class: "muted tiny", "{t(lang, \"Đang tải thông tin chuyển khoản…\", \"Loading transfer details…\")}" }
                }
            }
        };
    };

    let qr_url = card.vietqr_url();
    let acc_copy = card.account_no.clone();
    let full_copy = if card.holder.is_empty() {
        format!("{} {}", card.short_name, card.account_no)
    } else {
        format!("{} {} - {}", card.short_name, card.account_no, card.holder)
    };
    rsx! {
        div { class: "bank-bubble",
            div { class: "bank-head",
                span { class: "bank-badge", "{card.short_name}" }
                div { class: "bank-head-meta",
                    div { class: "bank-name", "{card.bank_name}" }
                    div { class: "muted tiny", "{t(lang, \"Chuyển khoản nhanh VietQR\", \"VietQR Quick Transfer\")}" }
                }
            }
            div { class: "bank-body",
                div { class: "bank-info-col",
                    div { class: "bank-acc-lbl", "{t(lang, \"Số tài khoản\", \"Account number\")}" }
                    div { class: "bank-acc-no", "{card.account_no}" }
                    if !card.holder.is_empty() {
                        div { class: "bank-holder", "{card.holder}" }
                    }
                }
                if !qr_url.is_empty() {
                    button {
                        class: "bank-qr-btn",
                        r#type: "button",
                        title: t(lang, "Phóng to mã VietQR để quét", "Enlarge VietQR code to scan"),
                        onclick: {
                            let q = qr_url.clone();
                            move |e| {
                                e.stop_propagation();
                                crate::open_media_lightbox(ui, crate::LightboxItem::photo(q.clone()));
                            }
                        },
                        img {
                            class: "bank-qr-img",
                            src: "{qr_url}",
                            alt: "VietQR",
                            loading: "lazy",
                        }
                    }
                }
            }
            div { class: "bank-acts",
                button {
                    class: "bank-btn primary",
                    r#type: "button",
                    onclick: move |e| {
                        e.stop_propagation();
                        crate::copy_text(ui, acc_copy.clone());
                    },
                    Icon { name: "copy".to_string(), size: 12 }
                    span { "{t(lang, \"Sao chép STK\", \"Copy account\")}" }
                }
                button {
                    class: "bank-btn",
                    r#type: "button",
                    onclick: move |e| {
                        e.stop_propagation();
                        crate::copy_text(ui, full_copy.clone());
                    },
                    span { "{t(lang, \"Chép tất cả\", \"Copy all\")}" }
                }
            }
        }
    }
}

/// Nhận diện tin nhắn chữ kèm Style / Typo của Zalo (`propertyExt.ext.decorInfo`).
pub fn decor_class_of(raw: &str) -> Option<&'static str> {
    let t = raw.trim_start();
    if !t.starts_with('{') || !t.contains("decorInfo") {
        return None;
    }
    let v = serde_json::from_str::<Value>(t).ok()?;
    let ext_str = v.pointer("/propertyExt/ext").and_then(Value::as_str)?;
    let ext = serde_json::from_str::<Value>(ext_str).ok()?;
    let decor = ext.get("decorInfo")?;
    let dtype = decor.get("decorType").and_then(Value::as_i64).unwrap_or(0);
    let typo_id = decor.get("typoId").and_then(Value::as_i64).unwrap_or(0);
    if dtype <= 0 && typo_id <= 0 {
        return None;
    }
    let variant = ((typo_id.unsigned_abs() + dtype.unsigned_abs()) % 5) as usize;
    Some(match variant {
        0 => "msg-decor deco-0",
        1 => "msg-decor deco-1",
        2 => "msg-decor deco-2",
        3 => "msg-decor deco-3",
        _ => "msg-decor deco-4",
    })
}

fn urlencoding(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => {
                out.push(*b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Call / System
// ---------------------------------------------------------------------------

#[component]
pub fn CallBubble(ui: Ui, m: api::Message, att: api::Attachment, is_group: bool) -> Element {
    let lang = ui.lang();
    let dl = att.detail.to_lowercase();
    let miss = dl.contains("misscall");
    let is_video = dl.contains("|video");
    let title = if is_group {
        if miss {
            if is_video {
                t(lang, "Cuộc gọi video nhóm nhỡ", "Missed group video call")
            } else {
                t(lang, "Cuộc gọi nhóm nhỡ", "Missed group call")
            }
        } else if is_video {
            t(lang, "Cuộc gọi video nhóm", "Group video call")
        } else {
            t(lang, "Cuộc gọi nhóm", "Group call")
        }
    } else if miss {
        if m.mine {
            t(lang, "Cuộc gọi nhỡ", "Missed call")
        } else {
            t(lang, "Bạn bị nhỡ", "Missed call")
        }
    } else if is_video {
        if m.mine {
            t(lang, "Cuộc gọi video đi", "Outgoing video call")
        } else {
            t(lang, "Cuộc gọi video đến", "Incoming video call")
        }
    } else if m.mine {
        t(lang, "Cuộc gọi thoại đi", "Outgoing voice call")
    } else {
        t(lang, "Cuộc gọi thoại đến", "Incoming voice call")
    };
    let dur = if att.size > 0 { mmss(att.size) } else { String::new() };
    let caller = if is_group && !m.sender.trim().is_empty() {
        m.sender.trim().to_string()
    } else {
        String::new()
    };
    rsx! {
        div { class: if miss { "call-bubble bad" } else { "call-bubble" },
            div { class: "call-title", "{title}" }
            if !caller.is_empty() {
                div { class: "call-sub muted small", "{caller}" }
            }
            div { class: "call-sub",
                if is_group {
                    Icon { name: if is_video { "video".to_string() } else { "users".to_string() }, size: 14 }
                    span {
                        if is_video {
                            "{t(lang, \"Cuộc gọi video nhóm\", \"Group video call\")}"
                        } else {
                            "{t(lang, \"Cuộc gọi nhóm\", \"Group call\")}"
                        }
                    }
                } else if is_video {
                    Icon { name: "video".to_string(), size: 14 }
                    span { "{t(lang, \"Cuộc gọi video\", \"Video call\")}" }
                } else {
                    Icon { name: "phone".to_string(), size: 14 }
                    span { "{t(lang, \"Cuộc gọi thoại\", \"Voice call\")}" }
                }
                if !dur.is_empty() {
                    span { class: "call-dur-inline", "· {dur}" }
                }
            }
            button {
                class: "call-again",
                r#type: "button",
                onclick: move |e| {
                    e.stop_propagation();
                    crate::start_call(ui, is_video);
                },
                Icon { name: if is_video { "video".to_string() } else { "phone".to_string() }, size: 14 }
                span {
                    if is_group {
                        "{t(lang, \"Gọi nhóm\", \"Group call\")}"
                    } else {
                        "{t(lang, \"Gọi lại\", \"Call back\")}"
                    }
                }
            }
        }
    }
}

/// Đọc `params.highLightsV2` của system note (msginfo.actionlist): danh sách
/// `(tên, type, uid)` — type 0 = người, type 1 = tin nhắn được tham chiếu
/// (ghim / đổi lựa chọn bình chọn...). Đối chiếu Zalo Web: tên in màu accent,
/// bấm tên người mở card profile.
fn system_highlights(raw: &str) -> Vec<(String, u8, String)> {
    let t = raw.trim_start();
    let Ok(v) = serde_json::from_str::<serde_json::Value>(t) else {
        return Vec::new();
    };
    let params = v
        .get("params")
        .cloned()
        .unwrap_or_default();
    let params = if params.is_object() {
        params
    } else if let Some(s) = params.as_str() {
        serde_json::from_str::<serde_json::Value>(s).unwrap_or_default()
    } else {
        return Vec::new();
    };
    let arr = params
        .get("highLightsV2")
        .or_else(|| params.pointer("/customMsg/highLightsV2"))
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default();
    arr.iter()
        .filter_map(|h| {
            let name = h.get("dpn").and_then(|x| x.as_str())?.to_string();
            let ty = h.get("type").and_then(|x| x.as_u64()).unwrap_or(0) as u8;
            let uid = h
                .get("uid")
                .map(|x| x.to_string())
                .unwrap_or_default();
            Some((name, ty, uid))
        })
        .collect()
}

/// "Xem" của system note (ghim / đổi lựa chọn bình chọn...): raw không mang
/// msgId, chỉ mang tên tin được tham chiếu (`highLightsV2` type 1) → tìm tin
/// khớp tên trong thread hiện tại rồi nhảy tới (khớp chính xác trước, rồi khớp
/// chứa). Không tìm thấy → toast thông báo.
fn jump_to_referenced_msg(ui: Ui, needle: &str) {
    let lang = ui.lang();
    let list = ui.messages.read().clone();
    let n = needle.trim().to_lowercase();
    if n.is_empty() {
        crate::toast(
            ui,
            t(lang, "Không tìm thấy tin nhắn được nhắc tới", "Referenced message not found"),
            false,
        );
        return;
    }
    let find = |exact: bool| {
        list.iter().rev().find(|mm| {
            let t = mm.text.trim().to_lowercase();
            if t.is_empty() {
                return false;
            }
            if exact {
                t == n
            } else {
                t.contains(&n)
            }
        })
    };
    let target = find(true).or_else(|| find(false));
    match target {
        Some(m) => crate::jump_to(ui, m.id.clone(), m.cli_id.clone(), m.ts),
        None => crate::toast(
            ui,
            t(
                lang,
                "Tin nhắn được nhắc tới không còn trong hội thoại",
                "Referenced message is no longer in this conversation",
            ),
            false,
        ),
    }
}

#[component]
pub fn SystemNote(ui: Ui, m: api::Message) -> Element {
    let lang = ui.lang();
    let text = if m.text.trim().is_empty() {
        t(lang, "[Tin nhắn hệ thống]", "[System message]").to_string()
    } else {
        m.text.clone()
    };
    // Tách text thành đoạn thường + đoạn highlight (match tên highLightsV2,
    // duyệt tuần tự để mỗi tên chỉ ăn đúng một vị trí).
    let hls = system_highlights(&m.raw);
    let mut segments: Vec<(String, Option<(String, u8, String)>)> = Vec::new();
    let mut rest = text.clone();
    for (name, ty, uid) in hls.iter() {
        if name.is_empty() {
            continue;
        }
        if let Some(pos) = rest.find(name.as_str()) {
            if pos > 0 {
                segments.push((rest[..pos].to_string(), None));
            }
            segments.push((name.clone(), Some((name.clone(), *ty, uid.clone()))));
            rest = rest[pos + name.len()..].to_string();
        }
    }
    if !rest.is_empty() {
        segments.push((rest.to_string(), None));
    }

    let is_rem_deleted = m.kind == "chat.webcontent"
        && (m.raw.contains("templateId=11397") || m.raw.contains("action.group.create.reminder"));
    let has_referenced = !is_rem_deleted && hls.iter().any(|h| h.1 == 1);
    let ref_name = hls
        .iter()
        .find(|h| h.1 == 1)
        .map(|h| h.0.clone())
        .unwrap_or_default();
    rsx! {
        div { class: if is_rem_deleted { "sysmsg sysmsg-rem-del" } else { "sysmsg" },
            if is_rem_deleted {
                span { class: "sysmsg-rem-ico",
                    Icon { name: "clock".to_string(), size: 13 }
                }
            }
            for (idx, (seg, hl)) in segments.iter().enumerate() {
                if let Some((name, ty, uid)) = hl {
                    span {
                        class: if *ty == 0 && !uid.is_empty() && uid != "0" { "sysmsg-hl clickable" } else { "sysmsg-hl" },
                        key: "sys-hl-{idx}",
                        onclick: {
                            let member = api::GroupMember {
                                uid: uid.clone(),
                                name: name.clone(),
                                avatar: String::new(),
                                global: String::new(),
                                admin: false,
                            };
                            let is_person = *ty == 0 && !uid.is_empty() && uid != "0";
                            move |e: dioxus::prelude::MouseEvent| {
                                e.stop_propagation();
                                if is_person {
                                    crate::open_person_card(ui, member.clone());
                                }
                            }
                        },
                        "{name}"
                    }
                } else {
                    span { key: "sys-seg-{idx}", "{seg}" }
                }
            }
            if is_rem_deleted {
                span {
                    class: "sysmsg-hl clickable",
                    onclick: move |e: dioxus::prelude::MouseEvent| {
                        e.stop_propagation();
                        let mut ui = ui;
                        ui.show_info.set(true);
                        ui.info_tab.set(2);
                        crate::load_info_now(ui);
                    },
                    "{t(lang, \"Tạo mới\", \"Create new\")}"
                }
            } else if has_referenced {
                span {
                    class: "sysmsg-hl clickable",
                    onclick: {
                        let n = ref_name.clone();
                        move |e: dioxus::prelude::MouseEvent| {
                            e.stop_propagation();
                            jump_to_referenced_msg(ui, &n);
                        }
                    },
                    "{t(lang, \"Xem\", \"View\")}"
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Bình chọn nhóm (Group Poll — group.poll / poll_detail / poll_vote)
// ---------------------------------------------------------------------------

pub fn poll_of(m: &api::Message) -> Option<api::PollInfo> {
    let is_poll_kind = m.kind.to_lowercase().contains("poll");
    let t = m.raw.trim_start();
    if !t.starts_with('{') {
        return None;
    }
    let v = serde_json::from_str::<Value>(&m.raw).ok()?;
    let looks_poll = is_poll_kind
        || v.get("poll_detail").is_some()
        || v.get("pollDetail").is_some()
        || v.get("poll_id").is_some()
        || v.get("pollId").is_some();
    if !looks_poll {
        return None;
    }
    api::parse_poll_value(&v)
}

#[component]
pub fn PollBubble(ui: Ui, initial: api::PollInfo, msg: api::Message) -> Element {
    let lang = ui.lang();
    let start = ui
        .poll_cache
        .read()
        .get(&initial.poll_id)
        .cloned()
        .unwrap_or_else(|| initial.clone());
    let mut poll = use_signal(move || start.clone());
    let mut busy = use_signal(|| false);
    let mut add_draft = use_signal(String::new);
    let mut fetched = use_signal(|| false);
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

    // Cập nhật realtime: chỉ chạy lại khi `poll_rev` tăng (WS poll / người dùng vote),
    // dùng `.peek()` cho `poll` & `poll_cache` để KHÔNG tự kích hoạt vòng lặp 400ms.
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
    let total = cur.total_votes.max(
        cur.options.iter().map(|o| o.votes).sum::<i64>(),
    );
    let is_busy = *busy.read();
    let draft = add_draft.read().clone();
    let creator = poll_creator_of(&msg.raw);
    let member_map: std::collections::HashMap<String, (String, String)> = ui
        .group_info
        .read()
        .members
        .iter()
        .map(|m| (m.uid.clone(), (m.name.clone(), m.avatar.clone())))
        .collect();

    let st = api::PollModalState {
        poll: cur.clone(),
        msg: msg.clone(),
        creator: creator.clone(),
    };
    let open_card = {
        let st = st.clone();
        move |e: dioxus::prelude::MouseEvent| {
            e.stop_propagation();
            ui.poll_detail_modal.set(Some(st.clone()));
        }
    };
    let open_detail_btn = {
        let st = st.clone();
        move |e: dioxus::prelude::MouseEvent| {
            e.stop_propagation();
            ui.poll_detail_modal.set(Some(st.clone()));
        }
    };
    rsx! {
        div {
            class: "poll-card poll-preview",
            onclick: open_card,
            div { class: "poll-head",
                span { class: "poll-kicker",
                    Icon { name: "tools".to_string(), size: 12 }
                    if cur.closed {
                        "{t(lang, \"Bình chọn đã khoá\", \"Poll closed\")}"
                    } else {
                        "{t(lang, \"Bình chọn nhóm\", \"Group poll\")}"
                    }
                }
                if cur.allow_multi {
                    span { class: "poll-tag", "{t(lang, \"Chọn nhiều\", \"Multiple choice\")}" }
                }
                if cur.is_anonymous {
                    span { class: "poll-tag", "{t(lang, \"Ẩn danh\", \"Anonymous\")}" }
                }
            }
            div { class: "poll-q", "{cur.question}" }
            div { class: "poll-preview-opts",
                for opt in cur.options.iter() {
                    {
                        let oid = opt.id;
                        let voted = opt.voted;
                        let voters = opt.voters.clone();
                        let pct = if total > 0 {
                            ((opt.votes * 100) / total).clamp(0, 100)
                        } else {
                            0
                        };
                        let pid_v = cur.poll_id;
                        let mut busy_l = busy;
                        let mut poll_sig = poll;
                        let mut ui_v = ui;
                        rsx! {
                            button {
                                key: "ppo-{oid}",
                                class: if voted { "poll-opt voted" } else { "poll-opt" },
                                r#type: "button",
                                disabled: cur.closed || is_busy || pid_v <= 0,
                                onclick: move |e: dioxus::prelude::MouseEvent| {
                                    e.stop_propagation();
                                    if *busy_l.peek() {
                                        return;
                                    }
                                    let mut ids: Vec<i64> = poll_sig
                                        .read()
                                        .options
                                        .iter()
                                        .filter(|o| o.voted)
                                        .map(|o| o.id)
                                        .collect();
                                    if poll_sig.read().allow_multi {
                                        if let Some(pos) = ids.iter().position(|x| *x == oid) {
                                            ids.remove(pos);
                                        } else {
                                            ids.push(oid);
                                        }
                                    } else {
                                        ids.clear();
                                        if !voted {
                                            ids.push(oid);
                                        }
                                    }
                                    let backup = poll_sig.read().clone();
                                    let mut next = backup.clone();
                                    api::poll_apply_vote(&mut next, &ids);
                                    poll_sig.set(next.clone());
                                    ui_v.poll_cache.write().insert(pid_v, next);
                                    busy_l.set(true);
                                    spawn_forever(async move {
                                        match api::poll_vote(pid_v, &ids).await {
                                            Ok(Some(updated)) => {
                                                poll_sig.set(updated.clone());
                                                ui_v.poll_cache.write().insert(pid_v, updated);
                                            }
                                            Ok(None) => {
                                                if let Ok(fresh) = api::poll_detail(pid_v).await {
                                                    poll_sig.set(fresh.clone());
                                                    ui_v.poll_cache.write().insert(pid_v, fresh);
                                                }
                                            }
                                            Err(err) => {
                                                poll_sig.set(backup);
                                                crate::toast(ui_v, err, true);
                                            }
                                        }
                                        ui_v.poll_rev += 1;
                                        busy_l.set(false);
                                    });
                                },
                                span { class: "poll-opt-bar", style: "width:{pct}%" }
                                span { class: if voted { "poll-chk on" } else { "poll-chk" },
                                    if voted { Icon { name: "check".to_string(), size: 10 } }
                                }
                                span { class: "poll-opt-text", "{opt.content}" }
                                if !voters.is_empty() && !cur.is_anonymous {
                                    span { class: "poll-voter-inline",
                                        for (vname, vavatar) in voters.iter().take(3).map(|v| {
                                            member_map.get(v).cloned().unwrap_or_else(|| (crate::api::user_name_of(v), String::new()))
                                        }) {
                                            Avatar { src: vavatar, name: vname, size: 16, group: false, oa: false }
                                        }
                                    }
                                }
                                span { class: "poll-opt-pct", "{opt.votes}" }
                            }
                        }
                    }
                }
            }
            div { class: "poll-preview-meta",
                span { class: "muted tiny",
                    if lang.is_en() {
                        if total == 1 {
                            "1 vote"
                        } else {
                            "{total} votes"
                        }
                    } else {
                        "{total} lượt bình chọn"
                    }
                }
            }
            div { class: "poll-preview-actions",
                button {
                    class: "poll-lock-btn accent",
                    r#type: "button",
                    onclick: open_detail_btn,
                    "{t(lang, \"Xem chi tiết\", \"View details\")}"
                }
            }
        }
    }
}

/// Tên người tạo bình chọn từ raw `params` (`dName`).
fn poll_creator_of(raw: &str) -> String {
    let t = raw.trim_start();
    let Ok(v) = serde_json::from_str::<serde_json::Value>(t) else {
        return String::new();
    };
    let params = v.get("params").cloned().unwrap_or_default();
    let inner = if params.is_object() {
        params
    } else if let Some(s) = params.as_str() {
        serde_json::from_str::<serde_json::Value>(s).unwrap_or_default()
    } else {
        return String::new();
    };
    inner
        .get("dName")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string()
}

pub fn sender_avatar_src(
    sender: &str,
    is_group: bool,
    thread_avatar: &str,
    thread_name: &str,
    members: &[api::GroupMember],
) -> (String, String, String) {
    if is_group {
        let name = sender.trim();
        if let Some(mm) = members
            .iter()
            .find(|mm| !name.is_empty() && mm.name == name && !mm.avatar.is_empty())
        {
            return (mm.avatar.clone(), name.to_string(), initial_of(name));
        }
        (String::new(), name.to_string(), initial_of(name))
    } else {
        let name = if sender.trim().is_empty() {
            thread_name.trim()
        } else {
            sender.trim()
        };
        (thread_avatar.to_string(), name.to_string(), initial_of(name))
    }
}

/// Avatar của tin đến: member avatar (nếu group_info đã nạp và khớp tên),
/// 1-1/OA dùng avatar thread, không có ảnh → initial màu Zalo. Bấm avatar
/// (khi khớp người thật) mở card profile — không bịa dữ liệu.
#[component]
pub fn SenderAvatar(
    ui: Ui,
    m: api::Message,
    thread_avatar: String,
    thread_name: String,
    is_group: bool,
) -> Element {
    let lang = ui.lang();
    let members = ui.group_info.read().members.clone();
    let (src, name, initial) =
        sender_avatar_src(&m.sender, is_group, &thread_avatar, &thread_name, &members);
    if src.is_empty() {
        rsx! {
            div { class: "msg-av-f", title: "{name}", "{initial}" }
        }
    } else {
        // Người thật: nhóm khớp tên thành viên; 1-1/OA là chính người đối diện
        // (uid = thread id). Không khớp → không bấm được (không bịa profile).
        let person = if is_group {
            members
                .iter()
                .find(|mm| !name.trim().is_empty() && mm.name == name)
                .cloned()
        } else {
            ui.active.read().as_ref().map(|tid| api::GroupMember {
                uid: tid.clone(),
                name: name.clone(),
                avatar: thread_avatar.clone(),
                ..Default::default()
            })
        };
        match person {
            Some(p) => rsx! {
                span {
                    class: "msg-av-open",
                    title: t(lang, "Xem trang cá nhân", "View profile"),
                    onclick: move |_| {
                        crate::open_person_card(ui, p.clone());
                    },
                    Avatar { src, name, size: 28, group: false }
                }
            },
            None => rsx! {
                Avatar { src, name, size: 28, group: false }
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Text bubble helper (sprite emoji nhất quán)
// ---------------------------------------------------------------------------

#[component]
pub fn TextBubble(text: String, size: u32) -> Element {
    rsx! {
        EmojiText { text, size }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_quote_object_va_string() {
        let q = parse_quote(&json!({ "quote": { "owner": "An", "msg": "tin gốc", "ts": 1700000000000i64 } }))
            .expect("quote object");
        assert_eq!(q.owner, "An");
        assert_eq!(q.msg, "tin gốc");
        assert_eq!(q.ts, 1700000000000);

        let inner = json!({ "fromD": "Bình", "text": "nhắn", "ts": "1700000001000" });
        let q2 = parse_quote(&json!({ "quoted": inner.to_string() })).expect("quote string");
        assert_eq!(q2.owner, "Bình");
        assert_eq!(q2.msg, "nhắn");
        assert_eq!(q2.ts, 1700000001000);

        assert!(parse_quote(&json!({ "text": "không quote" })).is_none());
        assert!(parse_quote(&json!({ "quote": "" })).is_none());
    }

    #[test]
    fn voice_duration_va_mmss() {
        let m = api::Message {
            raw: json!({ "href": "https://x/y", "duration": 75 }).to_string(),
            ..Default::default()
        };
        assert_eq!(voice_duration(&m), 75);
        assert_eq!(mmss(75), "1:15");
        assert_eq!(mmss(0), "0:00");
    }

    fn member(name: &str, avatar: &str) -> api::GroupMember {
        api::GroupMember {
            uid: format!("u-{name}"),
            name: name.into(),
            avatar: avatar.into(),
            ..Default::default()
        }
    }

    #[test]
    fn avatar_theo_thanh_vien_khong_dung_avatar_nhom() {
        let members = vec![member("Nguyễn Văn An", "https://cdn.zadn.vn/an.png")];
        // Khớp thành viên → avatar của đúng người đó.
        let (src, name, initial) =
            sender_avatar_src("Nguyễn Văn An", true, "https://cdn.zadn.vn/grp.png", "Nhóm A", &members);
        assert_eq!(src, "https://cdn.zadn.vn/an.png");
        assert_eq!(name, "Nguyễn Văn An");
        assert_eq!(initial, "A");

        // Không khớp → initials, KHÔNG rớt về avatar nhóm (bug cũ).
        let (src, name, initial) =
            sender_avatar_src("Trần Bình", true, "https://cdn.zadn.vn/grp.png", "Nhóm A", &members);
        assert!(src.is_empty());
        assert_eq!(name, "Trần Bình");
        assert_eq!(initial, "B");

        // Thành viên khớp tên nhưng thiếu ảnh → initials.
        let members = vec![member("Trần Bình", "")];
        let (src, _, initial) =
            sender_avatar_src("Trần Bình", true, "https://cdn.zadn.vn/grp.png", "Nhóm A", &members);
        assert!(src.is_empty());
        assert_eq!(initial, "B");

        // Nhóm + sender rỗng → "?" — vẫn không dùng avatar nhóm.
        let (src, name, initial) =
            sender_avatar_src("", true, "https://cdn.zadn.vn/grp.png", "Nhóm A", &members);
        assert!(src.is_empty());
        assert!(name.is_empty());
        assert_eq!(initial, "?");
    }

    #[test]
    fn avatar_1v1_va_oa_dung_avatar_thread() {
        // 1-1: avatar thread là người đối thoại — kể cả sender rỗng.
        let (src, name, initial) =
            sender_avatar_src("", false, "https://cdn.zadn.vn/oa.png", "Zalo OA", &[]);
        assert_eq!(src, "https://cdn.zadn.vn/oa.png");
        assert_eq!(name, "Zalo OA");
        assert_eq!(initial, "O");

        // Sender có tên (tin group 1-1 đồng bộ) → ưu tiên tên sender cho label.
        let (src, name, _) =
            sender_avatar_src("An", false, "https://cdn.zadn.vn/oa.png", "Zalo OA", &[]);
        assert_eq!(src, "https://cdn.zadn.vn/oa.png");
        assert_eq!(name, "An");
    }

    #[test]
    fn parse_bank_syntax_and_decor_style_detect_correctly() {
        let b = parse_bank_syntax("ACB 123456\nNguyen Van A").expect("bank detected");
        assert_eq!(b.bin, "970416");
        assert_eq!(b.short_name, "ACB");
        assert_eq!(b.account_no, "123456");
        assert_eq!(b.holder, "Nguyen Van A");
        assert!(b.vietqr_url().contains("970416-123456-compact.png"));

        let b2 = parse_bank_syntax("STK: 0123456789 Vietcombank").expect("vcb detected");
        assert_eq!(b2.bin, "970436");
        assert_eq!(b2.account_no, "0123456789");

        // Tin nhắn bình thường không được nhận nhầm ngân hàng.
        assert!(parse_bank_syntax("Hẹn 12:30 ngày 05/12 nha").is_none());
        assert!(parse_bank_syntax("https://example.com/123456").is_none());

        // Nhận diện decorInfo (`typoId`).
        let raw = r#"{"text":"Ee","propertyExt":{"ext":"{\"decorInfo\":{\"decorType\":4,\"typoId\":15433}}"}}"#;
        assert!(decor_class_of(raw).is_some());
        assert!(decor_class_of("tin thường").is_none());
    }

    #[test]
    fn animated_sticker_alternates_keyframes_on_every_hover() {
        let idle = sticker_strip_style(10, 130, 0);
        assert_eq!(idle, "width:1300px;height:130px;");
        assert!(!idle.contains("animation:"));

        let run1 = sticker_strip_style(10, 130, 1);
        let run2 = sticker_strip_style(10, 130, 2);
        let run3 = sticker_strip_style(10, 130, 3);
        assert!(run1.contains("animation:stk-strip-run-a 780ms steps(10, end) 2;"));
        assert!(run2.contains("animation:stk-strip-run-b 780ms steps(10, end) 2;"));
        assert!(run3.contains("animation:stk-strip-run-a 780ms steps(10, end) 2;"));
        assert_ne!(run1, run2);
    }

    #[test]
    fn voice_bubble_sanitizes_and_escapes_malicious_dom_id() {
        let evil = "x');alert(1)//";
        let audio_id = voice_audio_dom_id(evil, 42);
        assert_eq!(audio_id, "va-xalert1");
        assert!(audio_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'));

        let js_play = voice_toggle_js(&audio_id, true);
        assert!(js_play.contains("document.getElementById(\"va-xalert1\")"));
        assert!(!js_play.contains("');"));
        assert!(!js_play.contains("alert(1)"));

        // Direct call with unsanitized input is also sanitized and JSON-quoted.
        let js_pause = voice_toggle_js(evil, false);
        assert!(js_pause.contains("document.getElementById(\"xalert1\")"));
        assert!(!js_pause.contains("alert(1)"));

        // Purely invalid message id falls back safely to timestamp.
        assert_eq!(voice_audio_dom_id("'\");<>", 12345), "va-12345");
    }
}
