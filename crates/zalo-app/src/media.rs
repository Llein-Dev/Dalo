//! Media trong hội thoại — port từ `src-tauri/src/commands.rs` (`get_thread_media`,
//! `send_file`) và `src-tauri/src/photo.rs` (`get_photo_thumb`).
//!
//! Shape JSON giữ nguyên bản Tauri:
//! - `thread_media()` → `{photos:[{url,thumb,href,type}], files:[{title,href,size,description}]}`
//! - `photo_thumb()` → đường dẫn file JPEG đã scale (cache `<data_dir>/thumbs`)
//! - `send_file()` → upload chunk 2MB lên `tt-files` (`photo_original/upload` cho
//!   ảnh, `asyncfile/upload` cho file/video) rồi gửi `photo_original/send` /
//!   `asyncfile/msg`; phát `upload-progress` từng chunk.
//! - `send_voice()` → WAV PCM → Opus 16k mono (zalo-media); upload voice còn TODO
//!   (cần xác định container + endpoint `message/voice/upload`).

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::core::AppCore;

/// Giới hạn tải ảnh, giống `src-tauri/src/photo.rs`.
const MAX_BYTES: usize = 32 * 1024 * 1024;
const DEFAULT_THUMB_WIDTH: u32 = 560;
const MIN_THUMB_WIDTH: u32 = 120;
const MAX_THUMB_WIDTH: u32 = 2400;

/// Upload chunk 2MB theo `docs/protocol-map.md` §4 (`up_file`).
pub const UPLOAD_CHUNK_BYTES: usize = 2 * 1024 * 1024;
/// Giới hạn file gửi — TODO verify với `settings.features.sharefile` của session
/// (hiện là giá trị bảo thủ thường gặp ở client Zalo).
pub const MAX_IMAGE_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_VIDEO_BYTES: u64 = 100 * 1024 * 1024;
pub const MAX_FILE_BYTES: u64 = 100 * 1024 * 1024;
pub const MAX_VOICE_BYTES: u64 = 5 * 1024 * 1024;

/// Lỗi trả khi file local đã hợp lệ nhưng chưa có capture để POST.
/// Giữ chuỗi ổn định để test offline + script kiểm tra đúng nhánh.
pub const UPLOAD_CAPTURE_TODO: &str = "chưa có capture upload (up_file/media_store) — xem docs/protocol-map.md §7.6 TODO capture acc phụ";

/// Metadata gom cụm ảnh (album) theo đúng giao thức Zalo Web (`fBUP.sendMsgPhotoAsync`),
/// giúp Zalo Mobile / Zalo Web bên nhận hiển thị nhiều ảnh thành 1 cụm duy nhất.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhotoGroupMeta {
    pub group_layout_id: String,
    pub id_in_group: usize,
    pub total_item_in_group: usize,
}

/// Kiểm tra đường dẫn tệp có phải ảnh tĩnh gom được vào cụm album (không gồm GIF/video).
pub fn is_groupable_image_path(path: &str) -> bool {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "jpg" | "jpeg" | "png" | "webp" | "bmp" | "heic" | "heif" | "avif" | "jxl"
    )
}

/// Loại file gửi (nhận dạng theo đuôi, không sniff content).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadKind {
    Image,
    Video,
    Voice,
    File,
}

impl UploadKind {
    pub fn as_str(self) -> &'static str {
        match self {
            UploadKind::Image => "image",
            UploadKind::Video => "video",
            UploadKind::Voice => "voice",
            UploadKind::File => "file",
        }
    }

    pub fn size_limit(self) -> u64 {
        match self {
            UploadKind::Image => MAX_IMAGE_BYTES,
            UploadKind::Video => MAX_VIDEO_BYTES,
            UploadKind::Voice => MAX_VOICE_BYTES,
            UploadKind::File => MAX_FILE_BYTES,
        }
    }
}

/// Kế hoạch upload đã validate local: loại, dung lượng, md5 toàn file + từng
/// chunk 2MB, kích thước ảnh (nếu là ảnh).
#[derive(Debug, Clone)]
pub struct UploadPlan {
    pub kind: UploadKind,
    pub size: u64,
    pub chunks: u64,
    pub md5: String,
    pub chunk_md5: Vec<String>,
    pub width: Option<i32>,
    pub height: Option<i32>,
}

impl AppCore {
    /// Ảnh/video + file + link trong một hội thoại (đọc từ SQLite local trên blocking pool
    /// với index `idx_messages_thread_ts_id`, không chặn luồng Tokio hay UI).
    pub async fn thread_media(&self, thread_id: &str) -> Result<Value, String> {
        let db = self.db.clone();
        let data_dir = self.data_dir.clone();
        let tid = thread_id.to_string();
        tokio::task::spawn_blocking(move || -> Result<Value, String> {
            let rows = db.with_read(|conn| -> Result<Vec<(String, String, String, i64)>, String> {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT COALESCE(msg_type,''), text, COALESCE(content,''), ts FROM messages
                         WHERE thread_id=?1 AND msg_type NOT IN ('chat.delete','chat.undo')
                           AND COALESCE(trashed,0)=0 AND COALESCE(hidden,0)=0
                         ORDER BY ts DESC, id DESC LIMIT 1000",
                    )
                    .map_err(|e| e.to_string())?;
                let rows = stmt
                    .query_map(rusqlite::params![tid], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, i64>(3)?,
                        ))
                    })
                    .map_err(|e| e.to_string())?;
                Ok(rows.flatten().collect())
            })??;
            Ok(media_from_rows_with_ts(rows, Some(&data_dir)))
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// File đã tải về máy cho một (title, href) — dùng bubble tệp trong khung
    /// chat để bấm mở trực tiếp thay vì tải lại từ URL remote (hay chết token).
    pub fn saved_file(&self, title: &str, href: &str) -> Option<String> {
        local_saved_path(&self.data_dir, title, href)
    }

    /// Tải ảnh Zalo, scale JPEG bằng `gdk-pixbuf`, cache `<data_dir>/thumbs`.
    ///
    /// Chỉ cho phép **https** + host CDN Zalo (`.zdn.vn`/`.zadn.vn`) để tránh SSRF.
    /// Trả về đường dẫn file JPEG đã scale (renderer đọc qua protocol asset).
    pub async fn photo_thumb(&self, url: &str, width: u32) -> Result<PathBuf, String> {
        let w = normalize_width(width);
        let parsed = url::Url::parse(url).map_err(|e| e.to_string())?;
        if parsed.scheme() != "https" {
            return Err("chỉ tải ảnh https".into());
        }
        if !photo_host_allowed(parsed.host_str().unwrap_or("")) {
            return Err("host ảnh không hợp lệ".into());
        }
        if parsed.path().ends_with("/default") {
            return Err("avatar mặc định trống".into());
        }

        let dir = self.data_dir.join("thumbs");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let key = cache_key(url, w);
        // PNG để giữ alpha (ảnh JXL/PNG có alpha không lưu được JPEG).
        let out = dir.join(format!("{key}-{w}.png"));
        if let Ok(md) = std::fs::metadata(&out) {
            if md.len() > 0 {
                return Ok(out);
            }
        }

        let client = self.http_client()?;
        let resp = client.get(url).send().await.map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("tải ảnh: HTTP {}", resp.status()));
        }
        let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
        if bytes.len() > MAX_BYTES {
            return Err("ảnh quá lớn".into());
        }

        let tmp = dir.join(format!("{key}-{w}-{}.src", nonce()));
        std::fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;

        let out_tmp = dir.join(format!("{key}-{w}-{}.png.tmp", nonce()));
        let tmp_for_task = tmp.clone();
        let out_for_task = out_tmp.clone();
        // Decode/scale ảnh trên blocking pool (Linux: gdk-pixbuf; Windows/macOS: pure-Rust image).
        // Không bao giờ upscale ảnh gốc nhỏ hơn `w` để tránh làm mờ ảnh avatar/cover khi mở lightbox.
        let res = tokio::task::spawn_blocking(move || -> Result<(), String> {
            #[cfg(target_os = "linux")]
            {
                let native_w = gdk_pixbuf::Pixbuf::file_info(&tmp_for_task)
                    .map(|(_, nw, _)| nw)
                    .unwrap_or(0);
                let pb = if native_w > 0 && native_w <= w as i32 {
                    gdk_pixbuf::Pixbuf::from_file(&tmp_for_task).map_err(|e| e.to_string())?
                } else {
                    gdk_pixbuf::Pixbuf::from_file_at_scale(&tmp_for_task, w as i32, -1, true)
                        .map_err(|e| e.to_string())?
                };
                pb.savev(&out_for_task, "png", &[])
                    .map_err(|e| e.to_string())
            }
            #[cfg(not(target_os = "linux"))]
            {
                let img = image::open(&tmp_for_task).map_err(|e| e.to_string())?;
                if img.width() <= w {
                    img.save_with_format(&out_for_task, image::ImageFormat::Png)
                        .map_err(|e| e.to_string())
                } else {
                    let scaled = img.resize(w, u32::MAX, image::imageops::FilterType::Lanczos3);
                    scaled
                        .save_with_format(&out_for_task, image::ImageFormat::Png)
                        .map_err(|e| e.to_string())
                }
            }
        })
        .await
        .map_err(|e| e.to_string())?;

        let _ = std::fs::remove_file(&tmp);
        if let Err(e) = res {
            let _ = std::fs::remove_file(&out_tmp);
            return Err(e);
        }

        // Rename atomic để request đồng thời không đọc file dở.
        std::fs::rename(&out_tmp, &out).map_err(|e| e.to_string())?;
        Ok(out)
    }

    /// Tải và cache nguyên gốc dải sprite sticker động (`sprite?eid={id}&size=130`) không nén/resize
    /// để giữ đủ các khung hình ngang (`frames = width / height`). Trả `(path, width, height)`.
    pub async fn sticker_sprite_raw(&self, id: i64) -> Result<(PathBuf, u32, u32), String> {
        if id <= 0 {
            return Err("sticker id không hợp lệ".into());
        }
        let dir = self.data_dir.join("thumbs");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        for ext in ["webp", "png"] {
            let existing = dir.join(format!("stk-sprite-{id}.{ext}"));
            if let Ok(md) = std::fs::metadata(&existing) {
                if md.len() > 0 {
                    if let Ok((w, h)) = image::image_dimensions(&existing) {
                        return Ok((existing, w, h));
                    }
                }
            }
        }
        let url = format!("https://zalo-api.zadn.vn/api/emoticon/sprite?eid={id}&size=130");
        let client = self.http_client()?;
        let resp = client.get(&url).send().await.map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("sprite HTTP {}", resp.status()));
        }
        let ctype = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
        if bytes.is_empty() || bytes.len() > MAX_BYTES {
            return Err("sprite rỗng/quá lớn".into());
        }
        let ext = if ctype.contains("webp")
            || (bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
        {
            "webp"
        } else {
            "png"
        };
        let out = dir.join(format!("stk-sprite-{id}.{ext}"));
        let tmp = dir.join(format!("stk-sprite-{id}-{}.{ext}", nonce()));
        // Đọc kích thước trực tiếp từ magic bytes trong RAM (tránh `image_dimensions(&tmp)` lỗi khi đuôi `.tmp`).
        let dims = image::ImageReader::new(std::io::Cursor::new(&bytes))
            .with_guessed_format()
            .map_err(|e| e.to_string())?
            .into_dimensions()
            .map_err(|e| e.to_string());
        match dims {
            Ok((w, h)) if w > 0 && h > 0 => {
                std::fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
                std::fs::rename(&tmp, &out).map_err(|e| e.to_string())?;
                Ok((out, w, h))
            }
            Ok(_) => Err("kích thước sprite không hợp lệ".into()),
            Err(e) => Err(e),
        }
    }

    /// Lưu nguyên vẹn một media Zalo về máy ("Lưu về máy" trong menu tin nhắn).
    /// Cùng chính sách SSRF với `photo_thumb` (https + host CDN `.zdn.vn`/
    /// `.zadn.vn`), ghi bytes gốc vào `<data_dir>/downloads` — không scale,
    /// giữ đúng loại file theo đuôi URL. Trả đường dẫn tuyệt đối để toast.
    pub async fn save_original(&self, url: &str, file_name: &str) -> Result<PathBuf, String> {
        self.save_original_to_dir(url, file_name, &self.data_dir.join("downloads"))
            .await
    }

    /// Tải nguyên vẹn media Zalo vào thư mục đích `dir` (cùng chính sách SSRF + HTTPS như `save_original`).
    pub(crate) async fn save_original_to_dir(
        &self,
        url: &str,
        file_name: &str,
        dir: &Path,
    ) -> Result<PathBuf, String> {
        let parsed = url::Url::parse(url).map_err(|e| e.to_string())?;
        if parsed.scheme() != "https" {
            return Err("chỉ lưu link https".into());
        }
        if !photo_host_allowed(parsed.host_str().unwrap_or("")) {
            return Err("host media không hợp lệ".into());
        }

        let name = sanitize_download_name(file_name, parsed.path());
        if name.is_empty() {
            return Err("tên file không hợp lệ".into());
        }
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let out = dir.join(&name);
        if let Ok(md) = std::fs::metadata(&out) {
            if md.len() > 0 {
                return Ok(out);
            }
        }

        let cookie_hdr = self
            .session_parts()
            .ok()
            .map(|p| p.cookies.trim().to_string())
            .unwrap_or_default();
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(90))
            .build()
            .map_err(|e| e.to_string())?;
        let mut req = client
            .get(url)
            .header("Referer", "https://chat.zalo.me/")
            .header(
                "User-Agent",
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) ZaloPC/26.0 Chrome/126.0.0.0 Safari/537.36",
            );
        if !cookie_hdr.is_empty() {
            req = req.header("Cookie", cookie_hdr);
        }
        let resp = req.send().await.map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("tải media: HTTP {}", resp.status()));
        }
        let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
        if bytes.len() > MAX_BYTES {
            return Err("media quá lớn".into());
        }
        let tmp = dir.join(format!(".{}.tmp", nonce()));
        std::fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &out).map_err(|e| e.to_string())?;
        Ok(out)
    }

    /// Gửi file/ảnh (A1 thật): upload chunk 2MB lên `up_file` rồi gửi message
    /// `photo_original/send` (ảnh) hoặc `asyncfile/msg` (file/video).
    /// Shape port từ zca-js `uploadAttachment` + `sendMessage` và bundle PC
    /// (`/api/message/asyncfile/upload|msg`, `/api/message/photo_original/upload|send`).
    pub async fn send_file(&self, thread_id: &str, path: &str) -> Result<Value, String> {
        self.send_file_with_caption(thread_id, path, "").await
    }

    /// Gửi ảnh/tệp kèm tuỳ chọn chữ chú thích (`desc` của Zalo `photo_original/send`).
    pub async fn send_file_with_caption(
        &self,
        thread_id: &str,
        path: &str,
        caption: &str,
    ) -> Result<Value, String> {
        self.send_file_with_options(thread_id, path, caption, None).await
    }

    /// Gửi ảnh/tệp kèm chú thích và tuỳ chọn metadata gom cụm ảnh (`PhotoGroupMeta`).
    pub async fn send_file_with_options(
        &self,
        thread_id: &str,
        path: &str,
        caption: &str,
        photo_group: Option<&PhotoGroupMeta>,
    ) -> Result<Value, String> {
        let p = std::path::Path::new(path);
        let plan = plan_upload(p)?;
        if plan.kind == UploadKind::Voice {
            return Err("file âm thanh: dùng send_voice".into());
        }
        let parts = self.session_parts()?;
        let up = self.upload_chunks(thread_id, p, &plan, &parts).await?;
        self.send_uploaded_message(thread_id, p, &plan, &up, &parts, caption, photo_group)
            .await
    }

    /// Upload từng chunk 2MB: multipart `chunkContent` + `params` mã hoá ở query.
    async fn upload_chunks(
        &self,
        thread_id: &str,
        path: &std::path::Path,
        plan: &UploadPlan,
        parts: &crate::core::SessionParts,
    ) -> Result<Value, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("không đọc được file: {e}"))?;
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("file")
            .to_string();
        let is_group = self.is_group(thread_id);
        let host = zalo_core::api::resolve_host(&self.service_map_value(), &["file"])
            .unwrap_or_else(|| "https://tt-files-wpa.chat.zalo.me".to_string());
        let base = if is_group { "/api/group" } else { "/api/message" };
        let up_path = if plan.kind == UploadKind::Image {
            format!("{base}/photo_original/upload")
        } else {
            format!("{base}/asyncfile/upload")
        };
        let type_param = if is_group { "11" } else { "2" };
        let upload_id = upload_id(thread_id);
        let client_id = now_ms();
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(|e| e.to_string())?;
        let mut last = json!({});
        for (i, chunk) in bytes.chunks(UPLOAD_CHUNK_BYTES).enumerate() {
            let mut params = json!({
                "totalChunk": plan.chunks,
                "fileName": file_name,
                "clientId": client_id,
                "totalSize": plan.size,
                "imei": parts.imei,
                "isE2EE": 0,
                "jxl": 0,
                "chunkId": (i + 1) as u64,
            });
            if is_group {
                params["grid"] = json!(thread_id);
            } else {
                params["toid"] = json!(thread_id);
            }
            let enc = zalo_core::crypto::encode_aes_secret(
                &parts.secret,
                params.to_string().as_bytes(),
            )
            .map_err(|e| e.to_string())?;
            let url = format!(
                "{host}{up_path}?type={type_param}&zpw_ver={}&zpw_type={}&params={}",
                parts.ctx.api_version,
                parts.ctx.api_type,
                pct_encode(&enc)
            );
            let boundary = format!("----ZaloLiteBoundary{}", nonce());
            let body = multipart_chunk(&boundary, "chunkContent", &file_name, chunk);
            let resp = client
                .post(&url)
                .header("origin", "https://chat.zalo.me")
                .header("referer", "https://chat.zalo.me/")
                .header("cookie", &parts.cookies)
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(body)
                .send()
                .await
                .map_err(|e| format!("upload chunk: {e}"))?;
            let v: Value = resp
                .json()
                .await
                .map_err(|e| format!("upload chunk json: {e}"))?;
            let decoded = zalo_core::api::pc_decode_envelope(&parts.secret, &v)
                .map_err(|e| e.to_string())?;
            // Envelope giải ra còn bọc `data`; lấy phần trong cho đồng nhất.
            last = decoded
                .get("data")
                .cloned()
                .unwrap_or(decoded);
            self.emit(
                "upload-progress",
                json!({"id": upload_id, "done": (i + 1) as u64, "total": plan.chunks}),
            );
        }
        if std::env::var("ZALO_SIDECAR_DEBUG").is_ok() {
            eprintln!("[upload] chunk result: {last}");
        }
        Ok(last)
    }

    /// Gửi message tham chiếu file vừa upload (ảnh: `photo_original/send`,
    /// file/video: `asyncfile/msg`).
    async fn send_uploaded_message(
        &self,
        thread_id: &str,
        path: &std::path::Path,
        plan: &UploadPlan,
        up: &Value,
        parts: &crate::core::SessionParts,
        caption: &str,
        photo_group: Option<&PhotoGroupMeta>,
    ) -> Result<Value, String> {
        let is_group = self.is_group(thread_id);
        let base = if is_group { "/api/group" } else { "/api/message" };
        let host = zalo_core::api::resolve_host(&self.service_map_value(), &["file"])
            .unwrap_or_else(|| "https://tt-files-wpa.chat.zalo.me".to_string());
        let mut ctx = parts.ctx.clone();
        ctx.api_type = zalo_core::context::PC_API_TYPE;
        ctx.api_version = zalo_core::context::PC_API_VERSION;
        match plan.kind {
            UploadKind::Image => {
                let width = plan.width.ok_or_else(|| "không đọc được kích thước ảnh".to_string())?;
                let height = plan.height.ok_or_else(|| "không đọc được kích thước ảnh".to_string())?;
                let desc = caption.trim();
                let mut p = json!({
                    "photoId": up.get("photoId").cloned().unwrap_or(Value::Null),
                    "clientId": now_ms().to_string(),
                    "desc": desc,
                    "width": width,
                    "height": height,
                    "rawUrl": up.get("normalUrl").cloned().unwrap_or(Value::Null),
                    "hdUrl": up.get("hdUrl").cloned().unwrap_or(Value::Null),
                    "thumbUrl": up.get("thumbUrl").cloned().unwrap_or(Value::Null),
                    "hdSize": plan.size.to_string(),
                    "imei": parts.imei,
                    "zsource": -1,
                    "ttl": 0,
                    "jcp": "{\"convertible\":\"jxl\"}",
                });
                if let Some(pg) = photo_group.filter(|g| g.total_item_in_group > 1 && !g.group_layout_id.is_empty()) {
                    p["groupLayoutId"] = json!(pg.group_layout_id);
                    p["idInGroup"] = json!(pg.id_in_group);
                    p["isGroupLayout"] = json!(1);
                    p["totalItemInGroup"] = json!(pg.total_item_in_group);
                    p["extMsgProp"] = json!(
                        json!({"groupMediaMsg": {"groupLayoutId": pg.group_layout_id}}).to_string()
                    );
                }
                if is_group {
                    p["grid"] = json!(thread_id);
                    p["oriUrl"] = up.get("normalUrl").cloned().unwrap_or(Value::Null);
                } else {
                    p["toid"] = json!(thread_id);
                    p["normalUrl"] = up.get("normalUrl").cloned().unwrap_or(Value::Null);
                }
                let path = format!("{base}/photo_original/send");
                let resp = zalo_core::api::pc_post(
                    &ctx,
                    &parts.secret,
                    &host,
                    &path,
                    &p,
                    Some(&parts.cookies),
                )
                .await
                .map_err(|e| e.to_string())?;
                let cli = p
                    .get("clientId")
                    .and_then(|x| x.as_str())
                    .unwrap_or_default()
                    .to_string();
                let mut params_meta = json!({
                    "width": width,
                    "height": height,
                    "hd": up.get("hdUrl").cloned().unwrap_or(Value::Null),
                    "rawUrl": up.get("normalUrl").cloned().unwrap_or(Value::Null),
                    "hdSize": plan.size,
                });
                if let Some(pg) = photo_group.filter(|g| g.total_item_in_group > 1 && !g.group_layout_id.is_empty()) {
                    params_meta["is_group_layout"] = json!(1);
                    params_meta["group_layout_id"] = json!(pg.group_layout_id);
                    params_meta["id_in_group"] = json!(pg.id_in_group);
                    params_meta["total_item_in_group"] = json!(pg.total_item_in_group);
                }
                self.cache_sent_media(
                    thread_id,
                    "chat.photo",
                    &cli,
                    json!({
                        "title": desc,
                        "description": desc,
                        "href": up.get("normalUrl").cloned().unwrap_or(Value::Null),
                        "thumb": up.get("thumbUrl").cloned().unwrap_or(Value::Null),
                        "normalUrl": up.get("normalUrl").cloned().unwrap_or(Value::Null),
                        "hdUrl": up.get("hdUrl").cloned().unwrap_or(Value::Null),
                        "thumbUrl": up.get("thumbUrl").cloned().unwrap_or(Value::Null),
                        "params": params_meta.to_string(),
                    }),
                    &resp,
                );
                return Ok(resp);
            }
            _ => {
                let file_name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("file");
                let ext = path
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let file_id = up
                    .get("fileId")
                    .map(|x| match x {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    })
                    .unwrap_or_default();
                // fileUrl chỉ có trong WS `file_done` (cmd 601) sau khi upload xong.
                let file_url = match up.get("fileUrl").and_then(|x| x.as_str()) {
                    Some(u) => Some(u.to_string()),
                    None => self.wait_file_done(&file_id).await,
                };
                let mut p = json!({
                    "fileId": up.get("fileId").cloned().unwrap_or(Value::Null),
                    "checksum": plan.md5,
                    "checksumSha": "",
                    "extention": ext,
                    "totalSize": plan.size,
                    "fileName": file_name,
                    "clientId": up.get("clientFileId").cloned().unwrap_or(json!(now_ms())),
                    "fType": 1,
                    "fileCount": 0,
                    "fdata": "{}",
                    "fileUrl": file_url.map(Value::String).unwrap_or(Value::Null),
                    "zsource": -1,
                    "ttl": 0,
                });
                if is_group {
                    p["grid"] = json!(thread_id);
                } else {
                    p["toid"] = json!(thread_id);
                }
                let path = format!("{base}/asyncfile/msg");
                let resp = zalo_core::api::pc_post(
                    &ctx,
                    &parts.secret,
                    &host,
                    &path,
                    &p,
                    Some(&parts.cookies),
                )
                .await
                .map_err(|e| e.to_string())?;
                let cli = p
                    .get("clientId")
                    .map(|x| match x {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    })
                    .unwrap_or_default();
                self.cache_sent_media(
                    thread_id,
                    if plan.kind == UploadKind::Video { "chat.video.msg" } else { "share.file" },
                    &cli,
                    json!({
                        "href": p.get("fileUrl").cloned().unwrap_or(Value::Null),
                        "title": p.get("fileName").cloned().unwrap_or(Value::Null),
                        "params": p.to_string(),
                    }),
                    &resp,
                );
                Ok(resp)
            }
        }
    }

    /// Ghi tin media vừa gửi vào SQLite để history/UI thấy ngay (1-1 history
    /// đọc local, không gọi server) và cập nhật preview `conversations` đồng bộ.
    fn cache_sent_media(
        &self,
        thread_id: &str,
        msg_type: &str,
        cli_msg_id: &str,
        content: Value,
        resp: &Value,
    ) {
        if let Some(ec) = resp.get("error_code").and_then(Value::as_i64) {
            if ec != 0 {
                return;
            }
        }
        let msg_id = resp
            .pointer("/data/msgId")
            .or_else(|| resp.pointer("/data/msg_id"))
            .map(|x| match x {
                Value::String(s) => s.trim().to_string(),
                Value::Number(n) => n.to_string(),
                _ => String::new(),
            })
            .filter(|s| !s.is_empty() && s != "0")
            .unwrap_or_default();
        let cli = if cli_msg_id.trim().is_empty() {
            None
        } else {
            Some(cli_msg_id.trim())
        };
        let ts = now_ms();
        let label = crate::chat::media_label(msg_type);
        let _ = self.db.cache_message(
            thread_id,
            "me",
            "Bạn",
            label,
            ts,
            if msg_id.is_empty() { None } else { Some(msg_id.as_str()) },
            cli,
            msg_type,
            &content.to_string(),
        );
        let ctype = if self.is_group(thread_id) {
            "group"
        } else if self.send2me_id().as_deref() == Some(thread_id) {
            "cloud"
        } else {
            "user"
        };
        self.db.update_conversation_last(
            thread_id,
            ctype,
            label,
            msg_type,
            ts,
            &msg_id,
            cli.unwrap_or(""),
        );
    }

    /// Chờ WS `file_done` cho `fileId` (tối đa 30s) để lấy fileUrl.
    /// Upload asyncfile trả `fileId` ngay nhưng URL đến sau qua control.
    async fn wait_file_done(&self, file_id: &str) -> Option<String> {
        self.wait_file_done_with_timeout(file_id, Duration::from_secs(30))
            .await
    }

    async fn wait_file_done_with_timeout(
        &self,
        file_id: &str,
        timeout: Duration,
    ) -> Option<String> {
        struct UploadWaiterGuard {
            waiters: std::sync::Arc<
                std::sync::Mutex<
                    std::collections::HashMap<String, tokio::sync::oneshot::Sender<String>>,
                >,
            >,
            key: String,
        }
        impl Drop for UploadWaiterGuard {
            fn drop(&mut self) {
                if let Ok(mut map) = crate::core::AppCore::lock(&self.waiters) {
                    map.remove(&self.key);
                }
            }
        }

        if file_id.is_empty() {
            return None;
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        if let Ok(mut map) = crate::core::AppCore::lock(&self.upload_waiters) {
            map.insert(file_id.to_string(), tx);
        } else {
            return None;
        }
        let _guard = UploadWaiterGuard {
            waiters: self.upload_waiters.clone(),
            key: file_id.to_string(),
        };
        tokio::time::timeout(timeout, rx)
            .await
            .ok()
            .and_then(|r| r.ok())
    }

    /// Gửi tin thoại (A2). WAV PCM → Opus 16k mono qua `zalo-media`
    /// (đúng tham số thoại Zalo), phát `upload-progress`, rồi cùng TODO upload
    /// như `send_file` (endpoint `chat.voice` chưa có capture).
    pub async fn send_voice(&self, thread_id: &str, path: &str) -> Result<Value, String> {
        let src = std::path::Path::new(path);
        let packets = prepare_voice_packets(src)?;
        let upload_id = upload_id(thread_id);
        let total = packets.len() as u64;
        for (i, _) in packets.iter().enumerate() {
            self.emit(
                "upload-progress",
                json!({"id": upload_id, "done": (i + 1) as u64, "total": total}),
            );
        }
        let _ = packets;
        Err(UPLOAD_CAPTURE_TODO.into())
    }
}

fn normalize_width(width: u32) -> u32 {
    if width == 0 {
        DEFAULT_THUMB_WIDTH
    } else {
        width.clamp(MIN_THUMB_WIDTH, MAX_THUMB_WIDTH)
    }
}

fn cache_key(url: &str, width: u32) -> String {
    // Chỉ loại bỏ các tham số query đổi động theo phiên (`key`, `time`, `sig`,
    // `expires`, `token`…); GIỮ NGUYÊN các tham số định danh tài nguyên như
    // `eid`/`size`/`id`/`sid`/`cid` (vd. `/api/emoticon/sticker/webpc?eid=26236&size=130`)
    // để mọi sticker có cache đĩa tách biệt hoàn toàn!
    let (base, query_opt) = match url.split_once('?') {
        Some((b, q)) => (b, Some(q.split('#').next().unwrap_or(q))),
        None => (url.split('#').next().unwrap_or(url), None),
    };
    let mut kept: Vec<(&str, &str)> = Vec::new();
    if let Some(q) = query_opt {
        for pair in q.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            let kl = k.to_ascii_lowercase();
            if matches!(
                kl.as_str(),
                "key" | "time" | "t" | "ts" | "expires" | "expire" | "sig" | "signature" | "token" | "_"
            ) {
                continue;
            }
            kept.push((k, v));
        }
        kept.sort_unstable();
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    base.hash(&mut h);
    if !kept.is_empty() {
        b'?'.hash(&mut h);
        for (k, v) in kept {
            k.hash(&mut h);
            b'='.hash(&mut h);
            v.hash(&mut h);
            b'&'.hash(&mut h);
        }
    }
    width.hash(&mut h);
    format!("{:016x}", h.finish())
}

/// Chỉ host CDN Zalo & OA chính thức (VNG/Zalo/Báo Mới); kiểm tra cả host gốc và subdomain.
/// Thêm `zalo.me` — file Zalo nhiều khi nằm trên `*.chat.zalo.me`/
/// `tt-files-wpa.chat.zalo.me` (asyncfile), trước đây bị chặn
/// "host media không hợp lệ" với tin đồng bộ từ điện thoại.
pub fn photo_host_allowed(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    matches!(
        h.as_str(),
        "zdn.vn"
            | "zadn.vn"
            | "dlfl.vn"
            | "dlmd.me"
            | "zedcdn.me"
            | "bmcdn.me"
            | "zaloapp.com"
            | "giphy.com"
            | "zalo.me"
    ) || h.ends_with(".zdn.vn")
        || h.ends_with(".zadn.vn")
        || h.ends_with(".dlfl.vn")
        || h.ends_with(".dlmd.me")
        || h.ends_with(".zedcdn.me")
        || h.ends_with(".bmcdn.me")
        || h.ends_with(".zaloapp.com")
        || h.ends_with(".giphy.com")
        || h.ends_with(".zalo.me")
}

/// Tra cứu file đã lưu trong `downloads/` theo (title, href) — cùng quy tắc
/// đặt tên với `save_original` (media tabs cũng dùng). Trả đường tuyệt đối khi
/// file tồn tại trên đĩa; `None` = chưa từng tải về.
pub fn local_saved_path(data_dir: &std::path::Path, title: &str, href: &str) -> Option<String> {
    let url_path = url::Url::parse(href)
        .ok()
        .map(|u| u.path().to_string())
        .unwrap_or_default();
    let safe_name = sanitize_download_name(title, &url_path);
    if safe_name.is_empty() {
        return None;
    }
    let cand = data_dir.join("downloads").join(&safe_name);
    cand.is_file().then(|| cand.to_string_lossy().to_string())
}

/// Tên file an toàn cho "Lưu về máy": bỏ path separators, ký tự điều khiển,
/// ký tự window-quan trọng, rút ngắn độ dài; đuôi lấy từ URL nếu tên thiếu.
/// Trả rỗng khi không dừng lại được tên hợp lệ nào.
pub fn sanitize_download_name(name: &str, url_path: &str) -> String {
    let mut base = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if (c as u32) < 0x20 => '_',
            c => c,
        })
        .collect::<String>()
        .trim()
        .trim_matches('.')
        .to_string();

    // Đuôi thật từ URL (bỏ query); rút gọn để chống đuôi giả lập.
    let url_ext = url_path
        .rsplit_once('.')
        .and_then(|(_, e)| {
            let e = e.split(['?', '#']).next().unwrap_or("");
            let ok = !e.is_empty()
                && e.len() <= 8
                && e.chars().all(|c| c.is_ascii_alphanumeric());
            ok.then(|| e.to_ascii_lowercase())
        })
        .unwrap_or_default();

    if !url_ext.is_empty() {
        let has_ext = base.rsplit_once('.').is_some_and(|(b, e)| {
            !b.is_empty() && e.len() <= 8 && e.chars().all(|c| c.is_ascii_alphanumeric())
        });
        if !has_ext {
            if !base.is_empty() {
                base = format!("{base}.{url_ext}");
            } else {
                base = format!("media.{url_ext}");
            }
        }
    }

    if base.is_empty() {
        return String::new();
    }
    const MAX: usize = 120;
    let cut: String = base.chars().take(MAX).collect();
    cut.trim_matches('.').to_string()
}

fn nonce() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Percent-encode cho giá trị `params` trên query string.
fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Body multipart 1 field nhị phân (`chunkContent`), khớp zca-js uploadAttachment.
fn multipart_chunk(boundary: &str, field: &str, filename: &str, bytes: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(bytes.len() + 256);
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

/// Gom ảnh/file từ các dòng `(msg_type, text, content_json)` (mới → cũ).
/// Tách hàm thuần để test mapping không cần DB.
#[cfg_attr(not(test), allow(dead_code))]
fn media_from_rows(rows: Vec<(String, String, String)>) -> Value {
    let with_ts = rows.into_iter().map(|(a, b, c)| (a, b, c, 0i64)).collect();
    media_from_rows_with_ts(with_ts, None)
}

fn file_ext_badge(title: &str, href: &str) -> String {
    let from_title = Path::new(title)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.trim().to_ascii_uppercase())
        .filter(|s| !s.is_empty() && s.len() <= 5);
    if let Some(ext) = from_title {
        return ext;
    }
    if let Ok(u) = url::Url::parse(href) {
        if let Some(ext) = Path::new(u.path())
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty() && s.len() <= 5)
        {
            return ext;
        }
    }
    "FILE".to_string()
}

fn extract_http_urls(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for tok in text.split_whitespace() {
        let trimmed = tok.trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | '<' | '>' | '"' | '\'' | ',' | ';'));
        if (trimmed.starts_with("https://") || trimmed.starts_with("http://")) && trimmed.len() > 10 {
            let clean = trimmed.trim_end_matches(['.', '!', '?']).to_string();
            if !out.contains(&clean) {
                out.push(clean);
            }
        }
    }
    out
}

fn host_of_url(raw: &str) -> String {
    url::Url::parse(raw)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default()
}

fn media_from_rows_with_ts(
    rows: Vec<(String, String, String, i64)>,
    data_dir: Option<&Path>,
) -> Value {
    let mut photos: Vec<Value> = Vec::new();
    let mut files: Vec<Value> = Vec::new();
    let mut links: Vec<Value> = Vec::new();
    let mut seen_photo = std::collections::HashSet::new();
    let mut seen_file = std::collections::HashSet::new();
    let mut seen_link = std::collections::HashSet::new();

    for (mt, text, content, ts) in rows {
        let c = serde_json::from_str::<Value>(&content).unwrap_or(Value::Null);
        match mt.as_str() {
            // GIF Zalo (`chat.gif`) được tính như sticker — KHÔNG gom vào mục Ảnh/Video.
            "chat.photo" | "chat.doodle" | "chat.video.msg" | "chat.video" => {
                let thumb = c.get("thumb").and_then(|x| x.as_str()).unwrap_or("");
                let href = c.get("href").and_then(|x| x.as_str()).unwrap_or("");
                let url = if !thumb.is_empty() { thumb } else { href };
                if !url.is_empty() && seen_photo.insert(url.to_string()) {
                    photos.push(json!({
                        "url": url,
                        "thumb": if thumb.is_empty() { url } else { thumb },
                        "href": if href.is_empty() { url } else { href },
                        "type": mt,
                        "ts": ts,
                    }));
                }
            }
            "share.file" | "chat.file" => {
                let title = c
                    .get("title")
                    .and_then(|x| x.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&text)
                    .to_string();
                let href = c
                    .get("href")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                let key = format!("{title}|{href}");
                let size = c
                    .get("params")
                    .and_then(|x| x.as_str())
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .and_then(|p| p.get("fileSize").and_then(|x| x.as_i64()))
                    .or_else(|| c.get("fileSize").and_then(|x| x.as_i64()))
                    .unwrap_or(0);
                if !title.is_empty() && seen_file.insert(key) {
                    let ext = file_ext_badge(&title, &href);
                    let (synced, local_path) = data_dir
                        .and_then(|base| local_saved_path(base, &title, &href))
                        .map(|p| (true, p))
                        .unwrap_or((false, String::new()));
                    files.push(json!({
                        "title": title,
                        "href": href,
                        "size": size,
                        "description": c
                            .get("description")
                            .and_then(|x| x.as_str())
                            .unwrap_or(""),
                        "ts": ts,
                        "ext": ext,
                        "synced": synced,
                        "local_path": local_path,
                    }));
                }
            }
            "chat.recommended" | "chat.list.action" | "chat.webcontent" | "chat.webcontent.v2" => {
                let href = c.get("href").and_then(|x| x.as_str()).unwrap_or("").trim();
                let action = c.get("action").and_then(|x| x.as_str()).unwrap_or("");
                if !href.is_empty()
                    && (href.starts_with("https://") || href.starts_with("http://"))
                    && !action.to_ascii_lowercase().contains("call")
                    && seen_link.insert(href.to_string())
                {
                    let title = c
                        .get("title")
                        .and_then(|x| x.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(href)
                        .to_string();
                    let thumb = c.get("thumb").and_then(|x| x.as_str()).unwrap_or("").to_string();
                    links.push(json!({
                        "url": href,
                        "title": title,
                        "host": host_of_url(href),
                        "thumb": thumb,
                        "ts": ts,
                    }));
                }
            }
            _ => {
                for u in extract_http_urls(&text) {
                    if seen_link.insert(u.clone()) {
                        let host = host_of_url(&u);
                        links.push(json!({
                            "url": u,
                            "title": u,
                            "host": host,
                            "thumb": "",
                            "ts": ts,
                        }));
                    }
                }
            }
        }
    }
    json!({ "photos": photos, "files": files, "links": links })
}

/// Cache dir cho thumbnail (`<data_dir>/thumbs`). Dùng trong test/UI nếu cần.
pub fn thumbs_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("thumbs")
}

/// Nhận dạng loại upload theo đuôi file (không sniff content).
/// Trả `Err` khi đuôi trống hoặc path không có tên file.
pub fn kind_of(path: &Path) -> Result<UploadKind, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .filter(|e| !e.is_empty())
        .ok_or_else(|| "file thiếu đuôi mở rộng".to_string())?;
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" => Ok(UploadKind::Image),
        "mp4" | "mov" | "avi" | "mkv" | "webm" => Ok(UploadKind::Video),
        "opus" | "ogg" | "mp3" | "m4a" | "wav" | "amr" => Ok(UploadKind::Voice),
        _ => Ok(UploadKind::File),
    }
}

/// Validate file + đo đạc local cho upload (không chạm mạng):
/// tồn tại, trong giới hạn loại, md5 toàn file + từng chunk 2MB,
/// kích thước ảnh qua gdk-pixbuf (`imageMetadataGetter` ở client Zalo).
pub fn plan_upload(path: &Path) -> Result<UploadPlan, String> {
    let md = std::fs::metadata(path).map_err(|e| format!("không đọc được file: {e}"))?;
    if !md.is_file() {
        return Err("không phải file".into());
    }
    let size = md.len();
    if size == 0 {
        return Err("file rỗng".into());
    }
    let kind = kind_of(path)?;
    if size > kind.size_limit() {
        return Err(format!(
            "file quá lớn ({} byte, giới hạn {} loại {})",
            size,
            kind.size_limit(),
            kind.as_str()
        ));
    }
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| format!("không đọc được file: {e}"))?;
    let mut reader = std::io::BufReader::with_capacity(64 * 1024, file);
    let mut total_ctx = md5::Context::new();
    let mut chunk_ctx = md5::Context::new();
    let mut chunk_md5 = Vec::new();
    let mut chunk_filled = 0usize;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("không đọc được file: {e}"))?;
        if n == 0 {
            break;
        }
        total_ctx.consume(&buf[..n]);
        let mut offset = 0usize;
        while offset < n {
            let take = (UPLOAD_CHUNK_BYTES - chunk_filled).min(n - offset);
            chunk_ctx.consume(&buf[offset..offset + take]);
            chunk_filled += take;
            offset += take;
            if chunk_filled == UPLOAD_CHUNK_BYTES {
                chunk_md5.push(format!("{:x}", chunk_ctx.compute()));
                chunk_ctx = md5::Context::new();
                chunk_filled = 0;
            }
        }
    }
    if chunk_filled > 0 {
        chunk_md5.push(format!("{:x}", chunk_ctx.compute()));
    }
    let md5 = format!("{:x}", total_ctx.compute());
    let chunks = chunk_md5.len() as u64;
    let (width, height) = if kind == UploadKind::Image {
        image_dimensions(path)
    } else {
        (None, None)
    };
    Ok(UploadPlan {
        kind,
        size,
        chunks,
        md5,
        chunk_md5,
        width,
        height,
    })
}

/// Kích thước ảnh (width/height), tương đương `imageMetadataGetter` của client Zalo.
/// `None` khi không decode được.
fn image_dimensions(path: &Path) -> (Option<i32>, Option<i32>) {
    #[cfg(target_os = "linux")]
    {
        match gdk_pixbuf::Pixbuf::file_info(path) {
            Some((_fmt, w, h)) if w > 0 && h > 0 => (Some(w), Some(h)),
            _ => (None, None),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        match image::image_dimensions(path) {
            Ok((w, h)) => (Some(w as i32), Some(h as i32)),
            Err(_) => (None, None),
        }
    }
}

/// Mã upload id cho event `upload-progress`.
fn upload_id(thread_id: &str) -> String {
    format!(
        "{thread_id}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    )
}

/// Đọc lại file theo chunk 2MB, phát `upload-progress {id,done,total}`.
/// Dùng sau `plan_upload` (file đã validate) để UI có tiến trình ngay cả khi
/// bước POST cuối còn TODO capture.
fn hash_chunks_with_progress(path: &Path, plan: &UploadPlan, upload_id: &str, core: &AppCore) {
    use std::io::Read;
    let Ok(mut f) = std::fs::File::open(path) else {
        return;
    };
    let mut buf = vec![0u8; UPLOAD_CHUNK_BYTES];
    let mut done: u64 = 0;
    loop {
        match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let _ = md5::compute(&buf[..n]);
                done += 1;
                core.emit(
                    "upload-progress",
                    serde_json::json!({"id": upload_id, "done": done, "total": plan.chunks}),
                );
                if n < UPLOAD_CHUNK_BYTES {
                    break;
                }
            }
            Err(_) => break,
        }
    }
}

/// Chuẩn bị gói Opus cho tin thoại (A2): đọc WAV PCM → mono → resample 16kHz
/// → encode từng frame 20ms bằng `zalo-media` (đúng tham số thoại Zalo:
/// 16kHz mono). File `.opus`/`.ogg` có sẵn thì validate đuôi + trả rỗng
/// (TODO remux khi có capture). Định dạng khác cần ffmpeg transcode (TODO).
pub fn prepare_voice_packets(path: &Path) -> Result<Vec<Vec<u8>>, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "opus" | "ogg" => {
            let md =
                std::fs::metadata(path).map_err(|e| format!("không đọc được file: {e}"))?;
            if md.len() == 0 || md.len() > MAX_VOICE_BYTES {
                return Err("file voice không hợp lệ/quá lớn".into());
            }
            Ok(Vec::new())
        }
        "wav" => encode_wav_to_opus(path),
        _ => Err("voice chỉ nhận .wav (PCM) hoặc .opus/.ogg; định dạng khác cần ffmpeg (TODO)".into()),
    }
}

/// WAV PCM16 → Opus packets. Hỗ trợ mono/stereo, mọi sample rate
/// (resample linear về 16kHz qua `zalo-media`). Frame cuối thiếu được pad 0.
fn encode_wav_to_opus(path: &Path) -> Result<Vec<Vec<u8>>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("không đọc được file: {e}"))?;
    if bytes.len() > MAX_VOICE_BYTES as usize + 44 {
        return Err("file voice quá lớn".into());
    }
    let (pcm_mono, rate) = parse_wav_mono16(&bytes)?;
    if pcm_mono.is_empty() {
        return Err("file voice rỗng".into());
    }
    // i16 → f32 → resample 16k → i16.
    let float_in: Vec<f32> = pcm_mono.iter().map(|s| *s as f32 / 32768.0).collect();
    let resampled = zalo_media::audio::resample_linear(&float_in, rate, 16000);
    let pcm16: Vec<i16> = resampled
        .iter()
        .map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16)
        .collect();
    let mut enc = zalo_media::audio::OpusEncoder::new().map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for frame in pcm16.chunks(zalo_media::audio::FRAME_SAMPLES) {
        let mut buf = [0i16; zalo_media::audio::FRAME_SAMPLES];
        buf[..frame.len()].copy_from_slice(frame);
        out.push(enc.encode(&buf).map_err(|e| e.to_string())?);
    }
    if out.is_empty() {
        return Err("file voice rỗng".into());
    }
    Ok(out)
}

/// Parse WAV PCM16 (header 44 byte tối thiểu) → (mẫu mono, sample rate).
/// Stereo gộp trung bình 2 kênh.
fn parse_wav_mono16(bytes: &[u8]) -> Result<(Vec<i16>, u32), String> {
    if bytes.len() < 44 {
        return Err("không phải WAV PCM16".into());
    }
    if &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("không phải WAV PCM16".into());
    }
    let channels = u16::from_le_bytes([bytes[22], bytes[23]]);
    let rate = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
    let bits = u16::from_le_bytes([bytes[34], bytes[35]]);
    if bits != 16 || (channels != 1 && channels != 2) || rate == 0 {
        return Err("chỉ hỗ trợ WAV PCM16 mono/stereo".into());
    }
    if &bytes[36..40] != b"data" {
        return Err("WAV không có chunk data".into());
    }
    let data_len = u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]) as usize;
    let start = 44usize;
    let end = start.saturating_add(data_len).min(bytes.len());
    if end <= start {
        return Err("file voice rỗng".into());
    }
    let raw = &bytes[start..end];
    let mut mono = Vec::with_capacity(raw.len() / (2 * channels as usize));
    if channels == 1 {
        for c in raw.chunks_exact(2) {
            mono.push(i16::from_le_bytes([c[0], c[1]]));
        }
    } else {
        for c in raw.chunks_exact(4) {
            let l = i16::from_le_bytes([c[0], c[1]]) as i32;
            let r = i16::from_le_bytes([c[2], c[3]]) as i32;
            mono.push(((l + r) / 2) as i16);
        }
    }
    Ok((mono, rate))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn test_core(tag: &str) -> (AppCore, PathBuf) {
        let seq = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("zalo-app-media-{tag}-{}-{seq}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let core = AppCore::new(dir.clone(), tx).expect("AppCore::new");
        (core, dir)
    }

    #[test]
    fn host_allowlist_only_zalo_cdn() {
        for ok in [
            "zdn.vn",
            "zadn.vn",
            "photo.zdn.vn",
            "a.b.zadn.vn",
            // File Zalo thường nằm trên *.chat.zalo.me (sync từ điện thoại).
            "zalo.me",
            "tt-files-wpa.chat.zalo.me",
            "dlfl.vn",
            "file-stal-13.dlfl.vn",
            "dlmd.me",
            "video-stal-35.dlmd.me",
        ] {
            assert!(photo_host_allowed(ok), "{ok} phải được phép");
        }
        for bad in [
            "evilzdn.vn",
            "zdn.vn.evil.com",
            "zalo.me.evil.com",
            "",
            "cdn.example.com",
        ] {
            assert!(!photo_host_allowed(bad), "{bad} không được phép");
        }
    }

    #[test]
    fn thumb_width_is_clamped_and_zero_uses_default() {
        assert_eq!(normalize_width(0), DEFAULT_THUMB_WIDTH);
        assert_eq!(normalize_width(1), MIN_THUMB_WIDTH);
        assert_eq!(normalize_width(560), 560);
        assert_eq!(normalize_width(9999), MAX_THUMB_WIDTH);
    }

    #[test]
    fn cache_key_depends_on_url_and_width() {
        assert_eq!(
            cache_key("https://a.zdn.vn/x.jpg", 560),
            cache_key("https://a.zdn.vn/x.jpg", 560)
        );
        assert_ne!(
            cache_key("https://a.zdn.vn/x.jpg", 560),
            cache_key("https://a.zdn.vn/x.jpg", 300)
        );
        assert_ne!(
            cache_key("https://a.zdn.vn/x.jpg", 560),
            cache_key("https://a.zdn.vn/y.jpg", 560)
        );
        // Sticker URLs cùng path `/webpc` nhưng khác `?eid=` PHẢI có cache_key khác nhau!
        assert_ne!(
            cache_key("https://zalo-api.zadn.vn/api/emoticon/sticker/webpc?eid=26236&size=130", 130),
            cache_key("https://zalo-api.zadn.vn/api/emoticon/sticker/webpc?eid=26237&size=130", 130)
        );
        // Avatar query động (`?key=...&time=...`) vẫn trúng cùng 1 cache.
        assert_eq!(
            cache_key("https://s120-ava-talk.zadn.vn/a.jpg?key=abc&time=111", 96),
            cache_key("https://s120-ava-talk.zadn.vn/a.jpg?key=xyz&time=222", 96)
        );
    }

    #[test]
    fn media_mapping_matches_tauri_shape() {
        let rows = vec![
            (
                "chat.photo".to_string(),
                "[Ảnh]".to_string(),
                r#"{"thumb":"https://a.zdn.vn/t.jpg","href":"https://a.zdn.vn/f.jpg"}"#
                    .to_string(),
            ),
            // trùng URL ảnh → dedupe
            (
                "chat.photo".to_string(),
                "[Ảnh]".to_string(),
                r#"{"thumb":"https://a.zdn.vn/t.jpg","href":"https://a.zdn.vn/f.jpg"}"#
                    .to_string(),
            ),
            // GIF: ưu tiên href .gif thay vì thumb .p
            (
                "chat.gif".to_string(),
                "[GIF]".to_string(),
                r#"{"thumb":"https://a.zdn.vn/g.p","href":"https://a.zdn.vn/g.gif"}"#
                    .to_string(),
            ),
            (
                "share.file".to_string(),
                "report.pdf".to_string(),
                r#"{"title":"report.pdf","href":"https://a.zdn.vn/r.pdf","params":"{\"fileSize\":123}"}"#
                    .to_string(),
            ),
            // file không title → fallback text
            (
                "share.file".to_string(),
                "no-title.bin".to_string(),
                r#"{"href":"https://a.zdn.vn/n.bin"}"#.to_string(),
            ),
            ("chat.text".to_string(), "hi".to_string(), "".to_string()),
        ];
        let v = media_from_rows(rows);
        let photos = v["photos"].as_array().unwrap();
        let files = v["files"].as_array().unwrap();
        assert_eq!(photos.len(), 1, "phải dedupe ảnh trùng và loại chat.gif khỏi Ảnh/Video");
        assert_eq!(photos[0]["url"], "https://a.zdn.vn/t.jpg");
        assert_eq!(photos[0]["type"], "chat.photo");
        assert_eq!(files.len(), 2);
        assert_eq!(files[0]["title"], "report.pdf");
        assert_eq!(files[0]["size"], 123);
        assert_eq!(files[0]["ext"], "PDF");
        assert_eq!(files[1]["title"], "no-title.bin");
        assert_eq!(files[1]["ext"], "BIN");
    }

    #[test]
    fn media_from_rows_with_ts_detects_synced_files_and_links() {
        let dir = std::env::temp_dir().join(format!(
            "zalux-media-sync-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let dl = dir.join("downloads");
        std::fs::create_dir_all(&dl).unwrap();
        std::fs::write(dl.join("MR-547-review.md"), b"# review").unwrap();

        let rows = vec![
            (
                "share.file".to_string(),
                "MR-547-review.md".to_string(),
                r#"{"title":"MR-547-review.md","href":"https://f.zdn.vn/a.md","params":"{\"fileSize\":2048}"}"#.to_string(),
                1_700_000_000_000i64,
            ),
            (
                "share.file".to_string(),
                "unsynced.zip".to_string(),
                r#"{"title":"unsynced.zip","href":"https://f.zdn.vn/b.zip"}"#.to_string(),
                1_700_000_001_000i64,
            ),
            (
                "chat.recommended".to_string(),
                "Zalux Docs".to_string(),
                r#"{"title":"Zalux Docs","href":"https://example.com/docs","thumb":"https://example.com/icon.png"}"#.to_string(),
                1_700_000_002_000i64,
            ),
        ];
        let v = media_from_rows_with_ts(rows, Some(&dir));
        let files = v["files"].as_array().unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0]["synced"], true);
        assert_eq!(files[0]["ext"], "MD");
        assert_eq!(files[1]["synced"], false);
        let links = v["links"].as_array().unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0]["host"], "example.com");
        assert_eq!(links[0]["title"], "Zalux Docs");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn media_mapping_ignores_invalid_content_and_empty_urls() {
        let rows = vec![
            (
                "chat.photo".to_string(),
                "[Ảnh]".to_string(),
                "not-json".to_string(),
            ),
            (
                "chat.photo".to_string(),
                "[Ảnh]".to_string(),
                "{}".to_string(),
            ),
            ("share.file".to_string(), "".to_string(), "{}".to_string()),
        ];
        let v = media_from_rows(rows);
        assert_eq!(v["photos"].as_array().unwrap().len(), 0);
        assert_eq!(v["files"].as_array().unwrap().len(), 0);
    }

    #[tokio::test]
    async fn thread_media_reads_sqlite_and_scopes_thread() {
        let (core, dir) = test_core("thread");
        core.db.cache_message(
            "t1",
            "them",
            "An",
            "[Ảnh]",
            1_000,
            Some("m1"),
            Some("c1"),
            "chat.photo",
            r#"{"thumb":"https://a.zdn.vn/t.jpg","href":"https://a.zdn.vn/f.jpg"}"#,
        );
        core.db
            .cache_message(            "t1", "me", "", "hello", 2_000, None, None, "chat.text", "");
        core.db.cache_message(
            "t2",
            "them",
            "Bình",
            "[Ảnh]",
            3_000,
            Some("m2"),
            Some("c2"),
            "chat.photo",
            r#"{"thumb":"https://a.zdn.vn/other.jpg"}"#,
        );
        let v = core.thread_media("t1").await.expect("thread_media");
        let photos = v["photos"].as_array().unwrap();
        assert_eq!(photos.len(), 1);
        assert_eq!(photos[0]["url"], "https://a.zdn.vn/t.jpg");
        assert_eq!(v["files"].as_array().unwrap().len(), 0);
        assert!(core.thread_media("missing").await.unwrap()["photos"]
            .as_array()
            .unwrap()
            .is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn photo_thumb_rejects_bad_scheme_and_host_before_network() {
        let (core, dir) = test_core("thumb");
        let e = core
            .photo_thumb("http://a.zdn.vn/x.jpg", 560)
            .await
            .unwrap_err();
        assert_eq!(e, "chỉ tải ảnh https");
        let e = core
            .photo_thumb("https://evil.example.com/x.jpg", 560)
            .await
            .unwrap_err();
        assert_eq!(e, "host ảnh không hợp lệ");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn send_file_rejects_missing_file_before_capture_todo() {
        let (core, dir) = test_core("file");
        let e = core
            .send_file("t1", "/duong/khong/ton/tai/x.pdf")
            .await
            .unwrap_err();
        assert!(
            e.contains("không đọc được file"),
            "file thiếu phải báo lỗi file, nhận: {e}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn send_file_valid_file_requires_login_before_upload() {
        let (core, dir) = test_core("file2");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let core_ev = AppCore::new(dir.clone(), tx).expect("AppCore::new");
        let p = dir.join("note.pdf");
        std::fs::write(&p, b"hello upload").unwrap();
        let e = core_ev
            .send_file("t1", p.to_str().unwrap())
            .await
            .unwrap_err();
        // File hợp lệ: dừng ở kiểm tra phiên trước khi chạm mạng.
        assert!(e.contains("đăng nhập"), "unexpected: {e}");
        let _ = core;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn send_voice_rejects_unsupported_format() {
        let (core, dir) = test_core("voice");
        let p = dir.join("clip.mp3");
        std::fs::write(&p, b"fake").unwrap();
        let e = core
            .send_voice("t1", p.to_str().unwrap())
            .await
            .unwrap_err();
        assert!(e.contains("ffmpeg"), "unexpected: {e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn kind_detection_by_extension() {
        use std::path::Path;
        assert_eq!(kind_of(Path::new("a.JPG")).unwrap(), UploadKind::Image);
        assert_eq!(kind_of(Path::new("a.mp4")).unwrap(), UploadKind::Video);
        assert_eq!(kind_of(Path::new("a.opus")).unwrap(), UploadKind::Voice);
        assert_eq!(kind_of(Path::new("a.pdf")).unwrap(), UploadKind::File);
        assert!(kind_of(Path::new("noext")).is_err());
    }

    #[test]
    fn plan_upload_hashes_chunks_and_limits_size() {
        let dir = std::env::temp_dir().join(format!(
            "zalo-app-media-plan-{}-{}",
            std::process::id(),
            nonce()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.bin");
        let data = vec![7u8; UPLOAD_CHUNK_BYTES + 10];
        std::fs::write(&p, &data).unwrap();
        let plan = plan_upload(&p).expect("plan");
        assert_eq!(plan.kind, UploadKind::File);
        assert_eq!(plan.size, data.len() as u64);
        assert_eq!(plan.chunks, 2);
        assert_eq!(plan.chunk_md5.len(), 2);
        assert_eq!(plan.md5, format!("{:x}", md5::compute(&data)));
        assert!(plan.width.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plan_upload_rejects_empty_and_oversize() {
        let dir = std::env::temp_dir().join(format!(
            "zalo-app-media-limits-{}-{}",
            std::process::id(),
            nonce()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let empty = dir.join("e.png");
        std::fs::write(&empty, b"").unwrap();
        assert!(plan_upload(&empty).is_err());
        // Giả giới hạn ảnh bằng file .jpg vượt MAX_IMAGE_BYTES (sparse, không tốn RAM).
        let big = dir.join("big.jpg");
        let f = std::fs::File::create(&big).unwrap();
        f.set_len(MAX_IMAGE_BYTES + 1).unwrap();
        let e = plan_upload(&big).unwrap_err();
        assert!(e.contains("quá lớn"), "unexpected: {e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Tạo WAV PCM16 mono tối giản (header 44 byte) cho test encode.
    fn write_test_wav(path: &Path, rate: u32, samples: &[i16]) {
        let mut v = Vec::new();
        let data_len = (samples.len() * 2) as u32;
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&(36 + data_len).to_le_bytes());
        v.extend_from_slice(b"WAVEfmt ");
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes()); // PCM
        v.extend_from_slice(&1u16.to_le_bytes()); // mono
        v.extend_from_slice(&rate.to_le_bytes());
        v.extend_from_slice(&(rate * 2).to_le_bytes());
        v.extend_from_slice(&2u16.to_le_bytes());
        v.extend_from_slice(&16u16.to_le_bytes());
        v.extend_from_slice(b"data");
        v.extend_from_slice(&data_len.to_le_bytes());
        for s in samples {
            v.extend_from_slice(&s.to_le_bytes());
        }
        std::fs::write(path, v).unwrap();
    }

    #[test]
    fn wav_to_opus_encodes_16k_mono_frames() {
        let dir = std::env::temp_dir().join(format!(
            "zalo-app-media-wav-{}-{}",
            std::process::id(),
            nonce()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        // 8kHz 0.1s sóng sine → resample lên 16k → 5 frame 20ms.
        let samples: Vec<i16> = (0..800)
            .map(|i| ((i as f32 * 0.1).sin() * 20000.0) as i16)
            .collect();
        let p = dir.join("sine.wav");
        write_test_wav(&p, 8000, &samples);
        let packets = prepare_voice_packets(&p).expect("encode");
        assert_eq!(packets.len(), 5, "0.1s @16k = 5 frame");
        assert!(packets.iter().all(|pkt| !pkt.is_empty()));
        // .opus có sẵn thì validate đuôi, không encode lại.
        let o = dir.join("ready.opus");
        std::fs::write(&o, b"OpusHeadfake").unwrap();
        assert!(prepare_voice_packets(&o).expect("opus").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wav_parser_rejects_non_wav() {
        assert!(parse_wav_mono16(b"ngan").is_err());
        assert!(prepare_voice_packets(std::path::Path::new("x.mp3")).is_err());
    }

    #[test]
    fn ten_luu_ve_may_an_toan() {
        // Bỏ path separator + ký tự window-quan trọng + đuôi chấm đầu tên.
        assert_eq!(sanitize_download_name("../a:b?c.jpg", ""), "_a_b_c.jpg");
        // Đuôi lấy từ URL khi tên thiếu đuôi.
        assert_eq!(
            sanitize_download_name("ảnh hóa học", "/f/chem.png?w=1"),
            "ảnh hóa học.png"
        );
        // Đuôi URL quá dài / lạ → không thêm.
        assert_eq!(sanitize_download_name("tệp", "/f/tệp.exeXXXXXX"), "tệp");
        // Giữ đuôi có sẵn trong tên.
        assert_eq!(sanitize_download_name("báo cáo.pdf", "/x/bc.pdf"), "báo cáo.pdf");
        // Chỉ dấu chấm → rỗng.
        assert_eq!(sanitize_download_name("...", ""), "");
        assert_eq!(sanitize_download_name("", ""), "");
        // Rút ngắn tên dài.
        let long = "x".repeat(200);
        let out = sanitize_download_name(&long, "");
        assert_eq!(out.chars().count(), 120);
    }

    #[test]
    fn plan_upload_streaming_md5_matches_exact_chunk_boundaries() {
        let dir = std::env::temp_dir().join(format!(
            "zalo-app-media-stream-md5-{}-{}",
            std::process::id(),
            nonce()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("exact2mb.bin");
        // Đúng 2 MiB với dữ liệu biến thiên để kiểm tra MD5 tổng & từng chunk theo streaming BufReader.
        let data: Vec<u8> = (0..UPLOAD_CHUNK_BYTES).map(|i| (i % 251) as u8).collect();
        std::fs::write(&p, &data).unwrap();
        let plan = plan_upload(&p).expect("plan exact chunk");
        assert_eq!(plan.chunks, 1);
        assert_eq!(plan.chunk_md5.len(), 1);
        let expected = format!("{:x}", md5::compute(&data));
        assert_eq!(plan.md5, expected);
        assert_eq!(plan.chunk_md5[0], expected);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn wait_file_done_cleans_waiter_on_timeout_and_cancel() {
        let dir = std::env::temp_dir().join(format!(
            "zalo-app-media-waiter-{}-{}",
            std::process::id(),
            nonce()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let core = AppCore::new(dir.clone(), tx).expect("core");

        // 1) Timeout phải tự dọn key khỏi `upload_waiters`.
        let res = core
            .wait_file_done_with_timeout("fid_timeout", Duration::from_millis(10))
            .await;
        assert!(res.is_none());
        assert!(
            !AppCore::lock(&core.upload_waiters)
                .unwrap()
                .contains_key("fid_timeout"),
            "waiter phải bị xoá sau khi timeout"
        );

        // 2) Huỷ future giữa chừng (drop) cũng phải tự dọn key qua RAII Drop guard.
        {
            use std::future::Future;
            let fut = core.wait_file_done_with_timeout("fid_cancel", Duration::from_secs(30));
            let mut fut = std::pin::pin!(fut);
            std::future::poll_fn(|cx| {
                let _ = fut.as_mut().poll(cx);
                std::task::Poll::Ready(())
            })
            .await;
            assert!(
                AppCore::lock(&core.upload_waiters)
                    .unwrap()
                    .contains_key("fid_cancel"),
                "waiter phải đã đăng ký khi đang chờ"
            );
        }
        assert!(
            !AppCore::lock(&core.upload_waiters)
                .unwrap()
                .contains_key("fid_cancel"),
            "waiter phải bị xoá khi future bị drop/huỷ"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
