//! Xuất toàn bộ cuộc hội thoại đầy đủ thông tin (HTML + JSON + TXT + thư mục `media/`).
//!
//! Toàn bộ thao tác mở hộp thoại chọn thư mục, đọc SQLite, copy media và ghi tệp chạy nền
//! trên Tokio (`spawn_bg` + `spawn_blocking`) để tuyệt đối không chặn luồng UI GPUI.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use gpui::{App, AsyncApp, Entity};
use serde_json::{json, Value};

use crate::api::{self, GroupInfo, Message};
use crate::app::{open_local, pick_folder_native, spawn_bg, AppStore};
use crate::i18n::{t, Lang};

struct ExportMeta {
    thread_id: String,
    thread_name: String,
    is_group: bool,
    is_oa: bool,
    is_cloud: bool,
    my_uid: String,
    me_name: String,
}

struct ExportSummary {
    export_dir: PathBuf,
    message_count: usize,
    media_copied: usize,
}

fn sanitize_path_segment(raw: &str, fallback: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(64));
    for ch in raw.trim().chars() {
        let bad = matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            || ch.is_control();
        if bad {
            out.push('_');
        } else {
            out.push(ch);
        }
        if out.chars().count() >= 56 {
            break;
        }
    }
    let trimmed = out.trim().trim_matches('.').trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

fn fmt_ts_local(ts_ms: i64) -> String {
    if ts_ms <= 0 {
        return String::new();
    }
    let secs = ts_ms / 1000;
    let Ok(utc) = time::OffsetDateTime::from_unix_timestamp(secs) else {
        return ts_ms.to_string();
    };
    let dt = time::UtcOffset::current_local_offset()
        .map(|off| utc.to_offset(off))
        .unwrap_or(utc);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        dt.year(),
        dt.month() as u8,
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second()
    )
}

fn fmt_now_stamp() -> String {
    let now = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        now.year(),
        now.month() as u8,
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn is_image_ext(path: &str) -> bool {
    let low = path.to_ascii_lowercase();
    low.ends_with(".png")
        || low.ends_with(".jpg")
        || low.ends_with(".jpeg")
        || low.ends_with(".webp")
        || low.ends_with(".gif")
        || low.ends_with(".bmp")
}

fn unique_media_name(used: &mut HashSet<String>, preferred: &str, fallback_prefix: &str) -> String {
    let clean = sanitize_path_segment(preferred, fallback_prefix);
    if used.insert(clean.to_ascii_lowercase()) {
        return clean;
    }
    let path = Path::new(&clean);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(fallback_prefix);
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    for i in 1..10_000 {
        let cand = if ext.is_empty() {
            format!("{stem}_{i}")
        } else {
            format!("{stem}_{i}.{ext}")
        };
        if used.insert(cand.to_ascii_lowercase()) {
            return cand;
        }
    }
    format!("{fallback_prefix}_{}", used.len())
}

fn write_export_bundle(
    dest_parent: &Path,
    meta: &ExportMeta,
    pairs: &[(Message, Value)],
    local_files: &[zalo_app::db::LocalFileRow],
    group_info: Option<&GroupInfo>,
) -> Result<ExportSummary, String> {
    let folder_name = format!(
        "Dalo-Export-{}-{}",
        sanitize_path_segment(&meta.thread_name, &meta.thread_id),
        fmt_now_stamp()
    );
    let export_dir = dest_parent.join(folder_name);
    let media_dir = export_dir.join("media");
    fs::create_dir_all(&media_dir)
        .map_err(|e| format!("Không thể tạo thư mục xuất {}: {e}", export_dir.display()))?;

    // 1. Copy toàn bộ tệp/ảnh cục bộ của hội thoại sang `media/` và ánh xạ theo `msg_id`.
    let mut used_names = HashSet::<String>::new();
    let mut media_by_msg: HashMap<String, Vec<String>> = HashMap::new();
    let mut copied_files_json: Vec<Value> = Vec::new();
    let mut media_copied = 0usize;

    for (idx, row) in local_files.iter().enumerate() {
        let src = Path::new(&row.local_path);
        if !src.is_file() {
            continue;
        }
        let pref = if !row.file_name.trim().is_empty() {
            row.file_name.trim().to_string()
        } else {
            src.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file.bin")
                .to_string()
        };
        let target_name = unique_media_name(&mut used_names, &pref, &format!("media_{idx}"));
        let dst = media_dir.join(&target_name);
        if fs::copy(src, &dst).is_ok() {
            media_copied += 1;
            let rel = format!("media/{target_name}");
            if !row.msg_id.trim().is_empty() {
                media_by_msg
                    .entry(row.msg_id.clone())
                    .or_default()
                    .push(rel.clone());
            }
            copied_files_json.push(json!({
                "msg_id": row.msg_id,
                "kind": row.kind,
                "file_name": row.file_name,
                "size_bytes": row.size_bytes,
                "relative_path": rel,
            }));
        }
    }

    let exported_at = fmt_ts_local(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0),
    );

    // 2. Dựng dữ liệu JSON đầy đủ + TXT + HTML trong một lượt duyệt.
    let mut json_msgs: Vec<Value> = Vec::with_capacity(pairs.len());
    let mut txt_buf = String::with_capacity(pairs.len() * 96 + 512);
    let mut html_rows = String::with_capacity(pairs.len() * 240);

    txt_buf.push_str(&format!("=== DALO CONVERSATION EXPORT ===\n"));
    txt_buf.push_str(&format!("Hội thoại : {}\n", meta.thread_name));
    txt_buf.push_str(&format!("Thread ID : {}\n", meta.thread_id));
    txt_buf.push_str(&format!(
        "Loại      : {}\n",
        if meta.is_group {
            "Nhóm"
        } else if meta.is_cloud {
            "Cloud / My Documents"
        } else if meta.is_oa {
            "Official Account"
        } else {
            "Cá nhân (1-1)"
        }
    ));
    txt_buf.push_str(&format!("Tài khoản : {} ({})\n", meta.me_name, meta.my_uid));
    txt_buf.push_str(&format!("Xuất lúc  : {exported_at}\n"));
    txt_buf.push_str(&format!(
        "Tổng cộng : {} tin nhắn · {} tệp đính kèm cục bộ\n",
        pairs.len(),
        media_copied
    ));
    if let Some(gi) = group_info {
        if !gi.members.is_empty() {
            txt_buf.push_str(&format!("Thành viên ({}):\n", gi.members.len()));
            for m in &gi.members {
                let role = if m.uid == gi.creator_id {
                    " [Trưởng nhóm]"
                } else if m.admin {
                    " [Phó nhóm]"
                } else {
                    ""
                };
                txt_buf.push_str(&format!("  - {} ({}){role}\n", m.name, m.uid));
            }
        }
    }
    txt_buf.push_str("================================\n\n");

    for (msg, raw_row) in pairs {
        let time_str = fmt_ts_local(msg.ts);
        let sender_label = if msg.mine {
            if meta.me_name.is_empty() {
                "Bạn".to_string()
            } else {
                meta.me_name.clone()
            }
        } else if !msg.sender.trim().is_empty() {
            msg.sender.clone()
        } else if !msg.sender_uid.is_empty() {
            msg.sender_uid.clone()
        } else {
            meta.thread_name.clone()
        };

        let local_paths: Vec<String> = media_by_msg
            .get(&msg.id)
            .or_else(|| media_by_msg.get(&msg.cli_id))
            .cloned()
            .unwrap_or_default();

        // JSON entry (giữ 100% thông tin)
        let att_json = msg.attachment.as_ref().map(|a| {
            json!({
                "kind": a.kind,
                "title": a.title,
                "url": a.url,
                "href": a.href,
                "thumb": a.thumb,
                "size": a.size,
                "detail": a.detail,
            })
        });
        let quote_json = msg.quote.as_ref().map(|q| {
            json!({
                "owner": q.owner,
                "owner_id": q.owner_id,
                "msg": q.msg,
                "msg_id": q.msg_id,
                "ts": q.ts,
            })
        });
        let reacts_json: Vec<Value> = msg
            .reactions
            .iter()
            .map(|r| {
                json!({
                    "icon": r.icon,
                    "emoji": r.emoji,
                    "count": r.count,
                    "users": r.users,
                    "uids": r.uids,
                })
            })
            .collect();

        json_msgs.push(json!({
            "id": msg.id,
            "cli_id": msg.cli_id,
            "ts": msg.ts,
            "time": time_str,
            "mine": msg.mine,
            "sender": sender_label,
            "sender_uid": msg.sender_uid,
            "kind": msg.kind,
            "text": msg.text,
            "starred": msg.starred,
            "hidden": msg.hidden,
            "quote": quote_json,
            "attachment": att_json,
            "sticker": msg.sticker,
            "reactions": reacts_json,
            "local_media": local_paths,
            "raw": raw_row,
        }));

        // TXT entry
        txt_buf.push_str(&format!("[{time_str}] {sender_label}: "));
        if let Some(q) = &msg.quote {
            txt_buf.push_str(&format!("(Trả lời {}: \"{}\") ", q.owner, q.msg));
        }
        if !msg.text.is_empty() {
            txt_buf.push_str(&msg.text);
        } else if let Some(a) = &msg.attachment {
            let link = if !a.href.is_empty() { &a.href } else { &a.url };
            txt_buf.push_str(&format!("[{}] {} {}", a.kind, a.title, link));
        } else if let Some((sid, cid)) = msg.sticker {
            txt_buf.push_str(&format!("[Sticker id={sid} cat={cid}]"));
        } else {
            txt_buf.push_str(&format!("[{}]", msg.kind));
        }
        if !local_paths.is_empty() {
            txt_buf.push_str(&format!(" | Tệp cục bộ: {}", local_paths.join(", ")));
        }
        if !msg.reactions.is_empty() {
            let r_str: Vec<String> = msg
                .reactions
                .iter()
                .map(|r| {
                    let sym = if !r.emoji.is_empty() { &r.emoji } else { &r.icon };
                    format!("{sym}×{}", r.count)
                })
                .collect();
            txt_buf.push_str(&format!(" | Reactions: {}", r_str.join(" ")));
        }
        txt_buf.push('\n');

        // HTML entry
        let side_cls = if msg.mine { "msg mine" } else { "msg other" };
        let has_media_attr = if msg.attachment.is_some() || !local_paths.is_empty() {
            "1"
        } else {
            "0"
        };
        html_rows.push_str(&format!(
            "<article class=\"{side_cls}\" data-media=\"{has_media_attr}\">"
        ));
        html_rows.push_str(&format!(
            "<header><span class=\"sender\">{}</span><time>{}</time></header>",
            escape_html(&sender_label),
            escape_html(&time_str)
        ));
        if let Some(q) = &msg.quote {
            html_rows.push_str(&format!(
                "<blockquote class=\"quote\"><strong>{}</strong>: {}</blockquote>",
                escape_html(&q.owner),
                escape_html(&q.msg)
            ));
        }
        if !msg.text.is_empty() {
            html_rows.push_str(&format!(
                "<div class=\"body\">{}</div>",
                escape_html(&msg.text).replace('\n', "<br>")
            ));
        }
        if let Some(a) = &msg.attachment {
            let href = if !a.href.is_empty() { &a.href } else { &a.url };
            let label = if !a.title.is_empty() {
                a.title.as_str()
            } else if !a.kind.is_empty() {
                a.kind.as_str()
            } else {
                "Tệp đính kèm"
            };
            html_rows.push_str(&format!(
                "<div class=\"att\">[{}] <a href=\"{}\" target=\"_blank\" rel=\"noopener\">{}</a></div>",
                escape_html(&a.kind),
                escape_html(href),
                escape_html(label)
            ));
        }
        for rel in &local_paths {
            if is_image_ext(rel) {
                html_rows.push_str(&format!(
                    "<div class=\"media-box\"><a href=\"{0}\" target=\"_blank\"><img src=\"{0}\" loading=\"lazy\" alt=\"media\"></a></div>",
                    escape_html(rel)
                ));
            } else {
                html_rows.push_str(&format!(
                    "<div class=\"att local\">Tệp cục bộ: <a href=\"{0}\" target=\"_blank\">{0}</a></div>",
                    escape_html(rel)
                ));
            }
        }
        if !msg.reactions.is_empty() {
            html_rows.push_str("<div class=\"reacts\">");
            for r in &msg.reactions {
                let sym = if !r.emoji.is_empty() { &r.emoji } else { &r.icon };
                html_rows.push_str(&format!(
                    "<span>{} {}</span>",
                    escape_html(sym),
                    r.count
                ));
            }
            html_rows.push_str("</div>");
        }
        html_rows.push_str("</article>\n");
    }

    // Ghi conversation.json
    let members_json: Vec<Value> = group_info
        .map(|gi| {
            gi.members
                .iter()
                .map(|m| {
                    json!({
                        "uid": m.uid,
                        "name": m.name,
                        "admin": m.admin,
                        "creator": m.uid == gi.creator_id,
                        "avatar": m.avatar,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let full_json = json!({
        "exporter": "Dalo",
        "exported_at": exported_at,
        "conversation": {
            "id": meta.thread_id,
            "name": meta.thread_name,
            "is_group": meta.is_group,
            "is_oa": meta.is_oa,
            "is_cloud": meta.is_cloud,
            "account_name": meta.me_name,
            "account_uid": meta.my_uid,
            "total_messages": pairs.len(),
            "total_local_media": media_copied,
            "members": members_json,
        },
        "local_files": copied_files_json,
        "messages": json_msgs,
    });
    let json_path = export_dir.join("conversation.json");
    let mut jf = fs::File::create(&json_path)
        .map_err(|e| format!("Không thể ghi conversation.json: {e}"))?;
    serde_json::to_writer_pretty(&mut jf, &full_json)
        .map_err(|e| format!("Lỗi tuần tự hóa JSON: {e}"))?;
    let _ = jf.flush();

    // Ghi conversation.txt
    fs::write(export_dir.join("conversation.txt"), txt_buf)
        .map_err(|e| format!("Không thể ghi conversation.txt: {e}"))?;

    // Ghi conversation.html (tối giản, sạch AI slop, có tìm kiếm & lọc media)
    let members_html = group_info
        .filter(|gi| !gi.members.is_empty())
        .map(|gi| {
            let items: String = gi
                .members
                .iter()
                .map(|m| {
                    let role = if m.uid == gi.creator_id {
                        " · Trưởng nhóm"
                    } else if m.admin {
                        " · Phó nhóm"
                    } else {
                        ""
                    };
                    format!("<li>{} <small>({}){role}</small></li>", escape_html(&m.name), escape_html(&m.uid))
                })
                .collect();
            format!(
                "<details class=\"members\"><summary>Thành viên nhóm ({})</summary><ul>{items}</ul></details>",
                gi.members.len()
            )
        })
        .unwrap_or_default();

    let html_doc = format!(
        r#"<!doctype html>
<html lang="vi">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title} — Dalo Export</title>
<style>
:root {{ --bg:#0d0e11; --surface:#16181e; --mine:#1b3459; --border:rgba(255,255,255,.1); --text:#f1f3f7; --muted:#949cab; --accent:#3b82f6; }}
@media (prefers-color-scheme: light) {{
  :root {{ --bg:#f4f4f2; --surface:#ffffff; --mine:#e6f0ff; --border:rgba(15,23,42,.12); --text:#111827; --muted:#525866; --accent:#0068ff; }}
}}
* {{ box-sizing:border-box; }}
body {{ margin:0; font:14px/1.5 -apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif; background:var(--bg); color:var(--text); }}
.wrap {{ max-width:860px; margin:0 auto; padding:20px 16px 48px; }}
.top {{ position:sticky; top:0; background:var(--bg); padding:12px 0; border-bottom:1px solid var(--border); z-index:10; }}
.top h1 {{ margin:0 0 4px; font-size:18px; }}
.meta {{ color:var(--muted); font-size:12px; font-variant-numeric:tabular-nums; }}
.tools {{ display:flex; gap:8px; margin-top:10px; }}
.tools input {{ flex:1; padding:7px 10px; border-radius:8px; border:1px solid var(--border); background:var(--surface); color:var(--text); font:inherit; }}
.tools button {{ padding:7px 12px; border-radius:8px; border:1px solid var(--border); background:var(--surface); color:var(--text); cursor:pointer; font:inherit; }}
.tools button.on {{ border-color:var(--accent); color:var(--accent); }}
.members {{ margin:12px 0; padding:10px 12px; background:var(--surface); border:1px solid var(--border); border-radius:10px; }}
.members ul {{ margin:8px 0 0; padding-left:18px; columns:2; font-size:12.5px; color:var(--muted); }}
.list {{ display:flex; flex-direction:column; gap:8px; margin-top:16px; }}
.msg {{ max-width:82%; padding:9px 12px; border-radius:12px; border:1px solid var(--border); background:var(--surface); }}
.msg.mine {{ align-self:flex-end; background:var(--mine); }}
.msg.other {{ align-self:flex-start; }}
.msg header {{ display:flex; justify-content:space-between; gap:12px; margin-bottom:4px; font-size:12px; }}
.sender {{ font-weight:600; }}
time {{ color:var(--muted); font-variant-numeric:tabular-nums; }}
.quote {{ margin:4px 0 6px; padding:4px 8px; border-left:2px solid var(--accent); color:var(--muted); font-size:12.5px; }}
.body {{ white-space:pre-wrap; word-break:break-word; }}
.att {{ margin-top:6px; font-size:12.5px; color:var(--muted); }}
.att a {{ color:var(--accent); text-decoration:none; }}
.media-box {{ margin-top:6px; }}
.media-box img {{ max-width:340px; max-height:320px; border-radius:8px; border:1px solid var(--border); display:block; }}
.reacts {{ display:flex; flex-wrap:wrap; gap:6px; margin-top:6px; font-size:11.5px; color:var(--muted); }}
.reacts span {{ padding:1px 6px; border-radius:999px; border:1px solid var(--border); }}
</style>
</head>
<body>
<div class="wrap">
  <div class="top">
    <h1>{title}</h1>
    <div class="meta">Thread ID: {tid} · {count} tin nhắn · {media_count} tệp cục bộ · Xuất lúc {exported_at}</div>
    <div class="tools">
      <input id="q" type="search" placeholder="Tìm nội dung, người gửi, thời gian…">
      <button id="onlyMedia" type="button">Chỉ ảnh / tệp</button>
    </div>
  </div>
  {members_html}
  <main class="list" id="list">
{rows}
  </main>
</div>
<script>
const q=document.getElementById('q'), btn=document.getElementById('onlyMedia'), items=[...document.querySelectorAll('.msg')];
let mediaOnly=false;
function apply(){{ const kw=q.value.trim().toLowerCase(); for(const el of items){{ const okM=!mediaOnly||el.dataset.media==='1'; const okT=!kw||el.textContent.toLowerCase().includes(kw); el.style.display=(okM&&okT)?'':'none'; }} }}
q.addEventListener('input', apply);
btn.addEventListener('click', ()=>{{ mediaOnly=!mediaOnly; btn.classList.toggle('on', mediaOnly); apply(); }});
</script>
</body>
</html>"#,
        title = escape_html(&meta.thread_name),
        tid = escape_html(&meta.thread_id),
        count = pairs.len(),
        media_count = media_copied,
        exported_at = escape_html(&exported_at),
        members_html = members_html,
        rows = html_rows,
    );
    fs::write(export_dir.join("conversation.html"), html_doc)
        .map_err(|e| format!("Không thể ghi conversation.html: {e}"))?;

    Ok(ExportSummary {
        export_dir,
        message_count: pairs.len(),
        media_copied,
    })
}

/// Sao chép nhanh tối đa 100 tin nhắn gần nhất (hoặc toàn bộ tin chưa đọc) theo định dạng gọn
/// `[YYYY-MM-DD HH:MM] Người gửi: Nội dung` vào clipboard để tóm tắt nhanh.
pub fn copy_recent_digest(store: Entity<AppStore>, thread_id: String, cx: &mut App) {
    let (session_gen, lang, thread_name, unread, me_name) = {
        let s = store.read(cx);
        let th = s.threads.iter().find(|x| x.id == thread_id);
        (
            s.session_gen,
            s.lang(),
            th.map(|x| x.name.clone())
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| thread_id.clone()),
            th.map(|x| x.unread.max(0) as usize).unwrap_or(0),
            s.me.name.trim().to_string(),
        )
    };
    let take_n = if unread > 0 {
        unread.clamp(10, 150)
    } else {
        80
    };
    let weak = store.downgrade();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let tid_bg = thread_id.clone();
        let res = spawn_bg(async move {
            tokio::task::spawn_blocking(move || api::export_thread_snapshot(&tid_bg))
                .await
                .map_err(|e| e.to_string())?
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);

        let _ = weak.update(cx, |s, cx| {
            if s.session_gen != session_gen {
                return;
            }
            match res {
                Ok((pairs, _)) => {
                    let start = pairs.len().saturating_sub(take_n);
                    let slice = &pairs[start..];
                    let mut out = format!("=== {thread_name} ({} tin gần nhất) ===\n", slice.len());
                    for (m, _) in slice {
                        let ts = fmt_ts_local(m.ts);
                        let who = if m.mine {
                            if me_name.is_empty() { "Bạn" } else { me_name.as_str() }
                        } else if !m.sender.trim().is_empty() {
                            m.sender.as_str()
                        } else {
                            thread_name.as_str()
                        };
                        let body = if !m.text.trim().is_empty() {
                            m.text.trim().to_string()
                        } else if let Some(a) = &m.attachment {
                            format!("[{}] {}", a.kind, a.title)
                        } else {
                            format!("[{}]", m.kind)
                        };
                        out.push_str(&format!("[{ts}] {who}: {body}\n"));
                    }
                    if crate::app::copy_to_clipboard(&out) {
                        let msg = if lang == Lang::Vi {
                            format!("Đã sao chép {} tin nhắn gọn vào clipboard", slice.len())
                        } else {
                            format!("Copied {} recent messages to clipboard", slice.len())
                        };
                        s.show_toast(msg, false, cx);
                    } else {
                        s.show_toast(
                            t(lang, "Không thể ghi vào clipboard", "Could not copy to clipboard"),
                            true,
                            cx,
                        );
                    }
                }
                Err(err) => {
                    s.show_toast(format!("{}: {err}", t(lang, "Lỗi đọc tin nhắn", "Read failed")), true, cx);
                }
            }
        });
    })
    .detach();
}
pub fn export_conversation(store: Entity<AppStore>, thread_id: String, cx: &mut App) {
    let (session_gen, lang, meta, initial_dir) = {
        let s = store.read(cx);
        let th = s.threads.iter().find(|x| x.id == thread_id);
        let meta = ExportMeta {
            thread_id: thread_id.clone(),
            thread_name: th
                .map(|x| x.name.clone())
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| thread_id.clone()),
            is_group: th.map(|x| x.group).unwrap_or(false),
            is_oa: th.map(|x| x.oa).unwrap_or(false),
            is_cloud: th.map(|x| x.cloud).unwrap_or(false),
            my_uid: s.my_uid.clone(),
            me_name: s.me.name.trim().to_string(),
        };
        let dl = s.shell_settings.download_dir.trim().to_string();
        let dir = if dl.is_empty() {
            None
        } else {
            Some(PathBuf::from(dl))
        };
        (s.session_gen, s.lang(), meta, dir)
    };

    let weak = store.downgrade();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let dlg_title = t(
            lang,
            "Chọn thư mục lưu toàn bộ hội thoại",
            "Choose folder to export full conversation",
        )
        .to_string();
        let chosen = spawn_bg(async move {
            pick_folder_native(&dlg_title, initial_dir.as_deref()).await
        })
        .await
        .ok()
        .flatten();

        let Some(dest_str) = chosen else {
            return;
        };

        let _ = weak.update(cx, |s, cx| {
            if s.session_gen != session_gen {
                return;
            }
            s.show_toast(
                t(
                    lang,
                    "Đang xuất toàn bộ hội thoại…",
                    "Exporting full conversation…",
                ),
                false,
                cx,
            );
        });

        let tid_bg = meta.thread_id.clone();
        let is_group = meta.is_group;
        let result = spawn_bg(async move {
            let group_info = if is_group {
                Some(api::group_info(&tid_bg).await)
            } else {
                None
            };
            let tid_db = tid_bg.clone();
            let (pairs, local_files) =
                tokio::task::spawn_blocking(move || api::export_thread_snapshot(&tid_db))
                    .await
                    .map_err(|e| e.to_string())??;
            let dest = PathBuf::from(dest_str);
            tokio::task::spawn_blocking(move || {
                write_export_bundle(&dest, &meta, &pairs, &local_files, group_info.as_ref())
            })
            .await
            .map_err(|e| e.to_string())?
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);

        let _ = weak.update(cx, |s, cx| {
            if s.session_gen != session_gen {
                return;
            }
            match result {
                Ok(summary) => {
                    let msg = if lang == Lang::Vi {
                        format!(
                            "Đã xuất {} tin nhắn · {} tệp",
                            summary.message_count, summary.media_copied
                        )
                    } else {
                        format!(
                            "Exported {} messages · {} files",
                            summary.message_count, summary.media_copied
                        )
                    };
                    s.show_toast(msg, false, cx);
                    open_local(&summary.export_dir.to_string_lossy());
                }
                Err(err) => {
                    s.show_toast(
                        format!("{}: {err}", t(lang, "Xuất hội thoại lỗi", "Export failed")),
                        true,
                        cx,
                    );
                }
            }
        });
    })
    .detach();
}
