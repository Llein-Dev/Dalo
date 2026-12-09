//! Session + QR login (port PC flow từ `src-tauri/src/commands.rs`).
//!
//! - Secret Service: service `me.zalo.lite.unofficial`, user `session`.
//! - Fallback plaintext `session.json` chỉ khi keyring không dùng được (có cảnh báo).
//! - Không log `secret_key`/cookie.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use zalo_core::context::{create_pc_context, PC_USER_AGENT};
use zalo_core::qr::{self, HttpClient};

use crate::core::AppCore;

#[cfg(not(test))]
const KEYRING_SERVICE: &str = "me.zalo.lite.unofficial";
#[cfg(not(test))]
const KEYRING_USER: &str = "session";
const SESSION_FILE: &str = "session.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SessionFile {
    #[serde(default)]
    uid: String,
    /// Bó `{secret_key, cookies}` đã mã hoá AES-256-GCM bằng `HKDF(master_key, "session-v1")` (AAD = `uid`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    encrypted_secrets: Option<String>,
    /// Chỉ còn khi OS Keyring không khả dụng (fallback plaintext hoặc phiên cũ trước khi migrate).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    secret_key: Option<String>,
    #[serde(default)]
    imei: Option<String>,
    /// Rỗng khi đã mã hoá trong `encrypted_secrets`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    cookies: String,
    #[serde(default)]
    service_map: Value,
    #[serde(default)]
    zpw_ws: Vec<String>,
}

pub fn session_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SESSION_FILE)
}

#[cfg(not(test))]
fn keyring_entry() -> Result<keyring::Entry, keyring::Error> {
    keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)
}

/// Đọc secret bản cũ (`user="session"`) từ keyring để migrate mượt sang `master_key_v1`.
fn load_legacy_secret() -> Option<String> {
    #[cfg(test)]
    {
        return None;
    }
    #[cfg(not(test))]
    {
        let entry = keyring_entry().ok()?;
        match entry.get_password() {
            Ok(s) if !s.is_empty() => Some(s),
            _ => None,
        }
    }
}

fn clear_legacy_secret() {
    #[cfg(not(test))]
    {
        if let Ok(e) = keyring_entry() {
            let _ = e.delete_credential();
        }
    }
}

pub(crate) fn peek_session_uid(data_dir: &Path) -> Option<String> {
    read_session(data_dir)
        .map(|s| s.uid)
        .filter(|u| !u.trim().is_empty())
}

fn read_session(data_dir: &Path) -> Option<SessionFile> {
    let path = session_path(data_dir);
    let raw = std::fs::read(&path).ok()?;
    match serde_json::from_slice::<SessionFile>(&raw) {
        Ok(s) if !s.uid.is_empty() => Some(s),
        Ok(_) => None,
        Err(e) => {
            // Không in nội dung file (có thể chứa secret/cookie).
            eprintln!("[session] session.json không hợp lệ: {e}");
            None
        }
    }
}

fn write_session(data_dir: &Path, sess: &SessionFile) -> Result<(), String> {
    let path = session_path(data_dir);
    let tmp = data_dir.join(format!("{SESSION_FILE}.tmp"));
    let raw = serde_json::to_vec_pretty(sess).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, raw).map_err(|e| format!("ghi {}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(md) = std::fs::metadata(&tmp) {
            let mut p = md.permissions();
            p.set_mode(0o600);
            let _ = std::fs::set_permissions(&tmp, p);
        }
    }
    std::fs::rename(&tmp, &path).map_err(|e| format!("đổi tên {}: {e}", path.display()))?;
    Ok(())
}

impl AppCore {
    pub async fn qr_status(&self) -> Value {
        self.last_status_value()
    }

    pub async fn qr_cancel(&self) -> Result<(), String> {
        self.set_cancel(true);
        Ok(())
    }

    /// Tương thích command Tauri `login_qr` (UI mới dùng `qr_start`).
    pub async fn login_qr(&self) -> Result<Value, String> {
        Err("dùng qr_start (màn hình QR mới)".into())
    }

    /// Bắt đầu QR PC flow. Poll loop chạy nền và emit `qr-status`/`qr-done`.
    pub async fn qr_start(&self) -> Result<Value, String> {
        eprintln!("[qr] qr_start (pc flow)");
        // Xoá cookie / HTTP client của phiên trước để không dính phiên cũ khi quét tài khoản khác.
        self.reset_account_caches();
        let client = self.http_client()?;
        let mut work_ctx = {
            let mut ctx = Self::lock(&self.ctx)?;
            *ctx = create_pc_context(None);
            ctx.imei = Some(zalo_core::utils::new_imei(PC_USER_AGENT));
            ctx.secret_key = None;
            ctx.uid = None;
            ctx.clone()
        };
        self.set_cancel(false);
        let generation = self.next_qr_generation();
        self.set_last_status(json!({"state": "starting"}));

        let begun = qr::request_qr(&client, &mut work_ctx).await.map_err(|e| {
            eprintln!("[qr] reqqr thất bại: {e}");
            e.to_string()
        })?;
        eprintln!(
            "[qr] pc QR ok img_len={} timeout={}",
            begun.qr_image_b64.len(),
            begun.timeout_secs
        );
        {
            let mut ctx = Self::lock(&self.ctx)?;
            *ctx = work_ctx;
        }

        let image = begun.qr_image_b64.clone();
        let expires_in = begun.timeout_secs;
        let poll_interval = begun.retry_secs.max(2);
        let scan_url = begun.scan_url;
        let confirm_url = begun.confirm_url;
        let timeout_secs = begun.timeout_secs.max(60);
        let interval_secs = begun.retry_secs.max(2);

        // Báo waiting + ảnh NGAY (không đợi poll_scan đầu tiên, vì mạng chậm/timeout
        // sẽ khiến `qr_status` kẹt ở `starting` và UI mất QR).
        self.emit_status(json!({"state": "waiting", "qr_image": image}));

        let core = self.clone();
        tokio::spawn(async move {
            core.qr_poll_loop(
                client,
                scan_url,
                confirm_url,
                timeout_secs,
                interval_secs,
                generation,
            )
            .await;
        });

        Ok(json!({
            "qr_image": image,
            "expires_in": expires_in,
            "poll_interval": poll_interval,
        }))
    }

    #[allow(clippy::too_many_arguments)]
    async fn qr_poll_loop(
        self,
        client: HttpClient,
        mut scan_url: String,
        mut confirm_url: String,
        timeout_secs: i64,
        interval_secs: i64,
        generation: u64,
    ) {
        let deadline = Instant::now() + Duration::from_secs(timeout_secs.max(60) as u64);

        loop {
            if generation != self.current_qr_generation() {
                return;
            }
            if self.cancel_flag() {
                self.emit_status(json!({"state": "cancelled"}));
                return;
            }
            if Instant::now() > deadline {
                self.emit_status(json!({"state": "expired"}));
                return;
            }
            match qr::poll_scan(&client, &scan_url).await {
                Ok(qr::QrStatus::NewQr {
                    qr_image_b64,
                    scan_url: s2,
                    confirm_url: c2,
                }) => {
                    scan_url = s2;
                    if !c2.is_empty() {
                        confirm_url = c2;
                    }
                    self.emit_status(json!({
                        "state": "waiting",
                        "qr_image": qr_image_b64,
                        "refreshed": true,
                    }));
                }
                Ok(qr::QrStatus::Waiting) | Ok(qr::QrStatus::Confirmed(_)) => {
                    self.emit_status(json!({"state": "waiting"}));
                }
                Ok(qr::QrStatus::Scanned { avatar, name }) => {
                    self.emit_status(json!({
                        "state": "scanned",
                        "avatar": avatar,
                        "name": name,
                    }));
                    break;
                }
                Ok(qr::QrStatus::Expired) => {
                    self.emit_status(json!({"state": "expired"}));
                    return;
                }
                Err(e) => {
                    eprintln!("[qr] scan poll: {e}");
                    self.emit_status(json!({"state": "waiting"}));
                }
            }
            tokio::time::sleep(Duration::from_secs(interval_secs.max(2) as u64)).await;
        }

        let confirm_deadline = deadline + Duration::from_secs(60);
        let confirm_data = loop {
            if generation != self.current_qr_generation() {
                return;
            }
            if self.cancel_flag() {
                self.emit_status(json!({"state": "cancelled"}));
                return;
            }
            if Instant::now() > confirm_deadline {
                self.emit_status(json!({"state": "expired"}));
                return;
            }
            match qr::poll_confirm(&client, &confirm_url).await {
                Ok(qr::QrStatus::Confirmed(data)) => {
                    break data;
                }
                Ok(qr::QrStatus::Expired) => {
                    self.emit_status(json!({"state": "expired"}));
                    return;
                }
                Ok(_) => {}
                Err(e) => eprintln!("[qr] confirm poll: {e}"),
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        };

        self.emit_status(json!({"state": "confirmed"}));
        eprintln!("[qr] confirmed -> complete_login");

        let mut work_ctx = match Self::lock(&self.ctx) {
            Ok(ctx) => ctx.clone(),
            Err(e) => {
                self.emit_status(json!({"state": "error", "message": e}));
                return;
            }
        };
        match qr::complete_login(&client, &mut work_ctx).await {
            Ok(sess) => {
                // 1) Cô lập tuyệt đối theo tài khoản trước khi nạp/lưu phiên mới:
                // chuyển SQLite sang `<data_dir>/accounts/<uid>/zalo-lite.db`, xoá sạch
                // cache RAM & trạng thái sync của tài khoản trước đó.
                if let Err(e) = self.db.switch_account(&self.data_dir, &sess.uid) {
                    eprintln!("[session] không chuyển được DB theo uid: {e}");
                    self.emit_status(json!({"state": "error", "message": e}));
                    return;
                }
                let cookies = zalo_core::webqr::cookie_header();
                self.reset_account_caches();
                zalo_core::webqr::seed_cookie_string(&cookies);
                crate::sync::reset_state(&self);

                if let Ok(mut ctx) = Self::lock(&self.ctx) {
                    *ctx = work_ctx.clone();
                }
                let encrypted_secrets = crate::vault::load_or_create_master_key().and_then(|mk| {
                    crate::vault::encrypt_session_secrets(&mk, &sess.uid, &sess.secret_key, &cookies)
                        .ok()
                });
                let sealed = encrypted_secrets.is_some();
                if sealed {
                    clear_legacy_secret();
                }
                eprintln!(
                    "[session] lưu phiên uid_len={} sealed_in_vault={} cookies_len={} services={}",
                    sess.uid.len(),
                    sealed,
                    cookies.len(),
                    sess.service_map
                        .as_object()
                        .map(|o| o.len())
                        .unwrap_or(0)
                );

                let file = SessionFile {
                    uid: sess.uid.clone(),
                    encrypted_secrets,
                    secret_key: if sealed {
                        None
                    } else {
                        Some(sess.secret_key.clone())
                    },
                    imei: Some(if sess.imei.is_empty() {
                        work_ctx.imei.clone().unwrap_or_default()
                    } else {
                        sess.imei.clone()
                    }),
                    cookies: if sealed {
                        String::new()
                    } else {
                        cookies.clone()
                    },
                    service_map: sess.service_map.clone(),
                    zpw_ws: sess.zpw_ws.clone(),
                };
                if let Err(e) = write_session(&self.data_dir, &file) {
                    // Vẫn dùng được trong RAM; chỉ mất phiên khi khởi động lại.
                    eprintln!("[session] không ghi được session.json: {e}");
                }

                {
                    if let Ok(mut ctx) = Self::lock(&self.ctx) {
                        ctx.uid = Some(sess.uid.clone());
                        ctx.secret_key = Some(sess.secret_key.clone());
                        ctx.imei = file.imei.clone();
                    }
                    if let Ok(mut c) = Self::lock(&self.cookies) {
                        *c = cookies;
                    }
                    if let Ok(mut sm) = Self::lock(&self.service_map) {
                        *sm = sess.service_map.clone();
                    }
                    if let Ok(mut ws) = Self::lock(&self.zpw_ws) {
                        *ws = sess.zpw_ws.clone();
                    }
                }

                // 2) Phát hiện tuỳ chọn tick đồng bộ từ điện thoại (hoặc DB tài khoản mới chưa đồng bộ).
                let sync_intent = qr::detect_mobile_sync_intent(&confirm_data, &sess.raw_login_info);
                let fresh_db = self.db.setting("initial_sync_done").is_none()
                    && self.db.message_count() == 0;
                let auto_sync = match sync_intent.enabled {
                    Some(true) => true,
                    Some(false) => {
                        self.db.set_setting("initial_sync_done", "skipped");
                        false
                    }
                    None => fresh_db,
                };
                eprintln!(
                    "[session] qr sync intent: enabled={:?} src={:?} has_temp_key={} fresh_db={} -> auto_sync={}",
                    sync_intent.enabled,
                    sync_intent.source_key,
                    sync_intent.temp_key.is_some(),
                    fresh_db,
                    auto_sync
                );

                self.emit(
                    "qr-done",
                    json!({"uid": sess.uid, "ws": sess.zpw_ws, "auto_sync": auto_sync}),
                );
                // Bắt đầu nhận tin realtime ngay sau khi có phiên.
                let core_arc = Arc::new(self.clone());
                crate::live::start(core_arc.clone());
                if auto_sync {
                    // Zalo PC (`SCpg.d.SyncFull = 0`) luôn dùng `syncType = 0` kể cả khi
                    // đồng bộ tự động sau QR với `tempKey = dkey` (`status = 5 BypassConfirmed`).
                    crate::sync::spawn_initial_sync(
                        core_arc,
                        sess.uid.clone(),
                        0,
                        sync_intent.temp_key,
                    );
                }
            }
            Err(e) => {
                eprintln!("[qr] complete_login thất bại: {e}");
                self.emit_status(json!({"state": "error", "message": e.to_string()}));
            }
        }
    }

    /// Trạng thái phiên: RAM → `session.json` (keyring/migrate) → validate API nhẹ.
    /// Shape giống command Tauri: `{logged_in, uid}` / `{logged_in:false}` /
    /// `{logged_in:false, expired:true}`.
    pub async fn session_status(&self) -> Value {
        // 1) Fast path: RAM đã có phiên dùng được.
        {
            let ram_uid = {
                let ctx = match Self::lock(&self.ctx) {
                    Ok(c) => c,
                    Err(_) => return json!({"logged_in": false}),
                };
                match (ctx.uid.clone(), ctx.secret_key.clone()) {
                    (Some(uid), Some(secret)) if !uid.is_empty() && !secret.is_empty() => Some(uid),
                    _ => None,
                }
            };
            if let Some(uid) = ram_uid {
                let cookies_ok = Self::lock(&self.cookies)
                    .map(|c| !c.is_empty())
                    .unwrap_or(false);
                if cookies_ok {
                    crate::live::start(Arc::new(self.clone()));
                    return json!({"logged_in": true, "uid": uid});
                }
            }
        }

        // 2-4) Đọc session.json + keyring + mở SQLite riêng của tài khoản trong `spawn_blocking`
        // để TUYỆT ĐỐI không chặn luồng UI / Tokio khi DB lớn chạy WAL recovery hoặc tạo index.
        let data_dir = self.data_dir.clone();
        let db = self.db.clone();
        let loaded = tokio::task::spawn_blocking(move || {
            let mut sess = read_session(&data_dir)?;
            let master_key = crate::vault::load_or_create_master_key();

            let (secret, cookies) = if let Some(ref enc) = sess.encrypted_secrets {
                let mk = master_key?;
                match crate::vault::decrypt_session_secrets(&mk, &sess.uid, enc) {
                    Ok(pair) => pair,
                    Err(e) => {
                        eprintln!("[session] {e}");
                        return None;
                    }
                }
            } else {
                // Phiên bản cũ (secret trong entry keyring `session` hoặc plaintext + cookies plaintext):
                // tự động migrate nguyên tử sang `encrypted_secrets` (AES-256-GCM) không cần quét QR lại.
                let secret = load_legacy_secret()
                    .or_else(|| sess.secret_key.clone().filter(|s| !s.is_empty()))?;
                let cookies = sess.cookies.clone();
                if cookies.is_empty() {
                    return None;
                }
                if let Some(mk) = master_key {
                    if let Ok(enc) =
                        crate::vault::encrypt_session_secrets(&mk, &sess.uid, &secret, &cookies)
                    {
                        sess.encrypted_secrets = Some(enc);
                        sess.secret_key = None;
                        sess.cookies.clear();
                        if let Err(e) = write_session(&data_dir, &sess) {
                            eprintln!("[session] không ghi được migrate session.json: {e}");
                        } else {
                            clear_legacy_secret();
                            eprintln!("[session] đã nâng cấp session.json sang mã hoá AES-256-GCM (OS Keyring)");
                        }
                    }
                }
                (secret, cookies)
            };

            if secret.is_empty() || cookies.is_empty() {
                return None;
            }
            if let Err(e) = db.switch_account(&data_dir, &sess.uid) {
                eprintln!("[session] không mở được DB riêng cho phiên: {e}");
                return None;
            }
            Some((sess, secret, cookies))
        })
        .await
        .ok()
        .flatten();

        let Some((sess, secret, cookies)) = loaded else {
            return json!({"logged_in": false});
        };

        {
            let mut ctx = match Self::lock(&self.ctx) {
                Ok(c) => c,
                Err(_) => return json!({"logged_in": false}),
            };
            ctx.uid = Some(sess.uid.clone());
            ctx.secret_key = Some(secret);
            ctx.imei = sess.imei.clone();
        }
        if let Ok(mut c) = Self::lock(&self.cookies) {
            *c = cookies.clone();
        }
        if let Ok(mut sm) = Self::lock(&self.service_map) {
            *sm = sess.service_map.clone();
        }
        if let Ok(mut ws) = Self::lock(&self.zpw_ws) {
            *ws = sess.zpw_ws.clone();
        }
        zalo_core::webqr::seed_cookie_string(&cookies);

        // Khởi động lạc quan (optimistic startup): trả logged_in ngay lập tức để UI hiện Tầng 1
        // từ SQLite trong < 50ms mà không bị treo chờ HTTP `validate_session()` tới 6 giây.
        // Kiểm tra tính hợp lệ phiên chạy ngầm; nếu server báo hết hạn (code 600) → `force_logout()`
        // tự phát `session-expired` đưa UI về QR.
        let core_arc = Arc::new(self.clone());
        crate::live::start(Arc::clone(&core_arc));
        tokio::spawn(async move {
            if matches!(core_arc.validate_session().await, Some(false)) {
                core_arc.force_logout();
            }
        });
        json!({"logged_in": true, "uid": sess.uid})
    }

    /// Gọi API nhẹ để kiểm tra phiên. `None` = không kết luận được (lỗi mạng).
    async fn validate_session(&self) -> Option<bool> {
        let (secret, cookies, imei, uid) = {
            let ctx = Self::lock(&self.ctx).ok()?;
            let secret = ctx.secret_key.clone()?;
            let imei = ctx.imei.clone().unwrap_or_default();
            let uid = ctx.uid.clone().unwrap_or_default();
            let cookies = Self::lock(&self.cookies).ok()?.clone();
            (secret, cookies, imei, uid)
        };
        if cookies.is_empty() {
            return Some(false);
        }
        let mut ctx = create_pc_context(None);
        ctx.uid = Some(uid);
        ctx.secret_key = Some(secret.clone());
        ctx.imei = Some(imei.clone());
        ctx.user_agent = Some(PC_USER_AGENT.into());
        let params = json!({"threadIdLocalMsgId": "{}", "imei": imei});
        let fut = zalo_core::api::pc_get_with_cookies(
            &ctx,
            &secret,
            "https://tt-convers-wpa.chat.zalo.me",
            "/api/preloadconvers/get-last-msgs",
            &params,
            Some(&cookies),
        );
        match tokio::time::timeout(Duration::from_secs(6), fut).await {
            Ok(Ok(_)) => Some(true),
            Ok(Err(zalo_core::error::ZaloApiError::Coded { code, .. })) if code == 600 => {
                Some(false)
            }
            _ => None,
        }
    }

    /// Xoá phiên khi server báo hết hạn; emit `session-expired`.
    pub(crate) fn force_logout(&self) {
        self.set_cancel(true);
        let _ = self.call.hangup();
        crate::group_engine::force_stop(self);
        crate::sync::reset_state(self);
        self.stop_live();
        let _ = self.clear_session_state();
        let _ = self.db.switch_to_empty();
        if let Err(e) = std::fs::remove_file(session_path(&self.data_dir)) {
            if e.kind() != std::io::ErrorKind::NotFound {
                eprintln!("[session] không xoá được session.json: {e}");
            }
        }
        clear_legacy_secret();
        self.emit("session-expired", json!({}));
    }

    /// Đăng xuất. `wipe=true` xoá luôn tin nhắn/settings/log của tài khoản hiện tại trên máy.
    pub async fn logout(&self, wipe: bool) -> Result<(), String> {
        let acct_dir = self.account_data_dir();
        // Báo máy chủ Zalo thu hồi phiên (`POST /api/v2/login/logOut`, 12743) best-effort trước khi xoá local.
        let _ = self.logout_server().await;
        self.set_cancel(true);
        let _ = self.call.hangup();
        crate::group_engine::force_stop(self);
        crate::sync::reset_state(self);
        self.stop_live();
        self.next_qr_generation();
        if wipe {
            self.db.wipe_all()?;
            for name in ["sync.log", "ws.log", "call.log", "ui.log", "zalux-packs.json"] {
                let _ = std::fs::remove_file(acct_dir.join(name));
                let _ = std::fs::remove_file(self.data_dir.join(name));
            }
        }
        self.clear_session_state()?;
        let _ = self.db.switch_to_empty();
        match std::fs::remove_file(session_path(&self.data_dir)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("xoá session.json: {e}")),
        }
        clear_legacy_secret();
        if wipe {
            self.emit("data-wiped", json!({}));
        }
        Ok(())
    }

    fn emit_status(&self, value: Value) {
        self.set_last_status(value.clone());
        self.emit("qr-status", value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_path_is_inside_data_dir() {
        let dir = PathBuf::from("/tmp/zalo-data");
        assert_eq!(session_path(&dir), dir.join("session.json"));
    }

    #[test]
    fn session_file_roundtrip_has_tauri_keys() {
        let dir = std::env::temp_dir().join(format!(
            "zalo-app-session-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let sess = SessionFile {
            uid: "123".into(),
            encrypted_secrets: None,
            secret_key: Some("plain-fallback".into()),
            imei: Some("imei".into()),
            cookies: "a=b".into(),
            service_map: json!({"chat": ["https://example"]}),
            zpw_ws: vec!["wss://ws".into()],
        };
        write_session(&dir, &sess).unwrap();
        let loaded = read_session(&dir).expect("read back");
        assert_eq!(loaded.uid, "123");
        assert_eq!(loaded.cookies, "a=b");
        assert_eq!(loaded.zpw_ws, vec!["wss://ws".to_string()]);
        // File phải là JSON object phẳng để Tauri store vẫn đọc được khi rollback.
        let raw = std::fs::read_to_string(session_path(&dir)).unwrap();
        let v: Value = serde_json::from_str(&raw).unwrap();
        assert!(v.get("uid").is_some());
        assert!(v.get("cookies").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_session_returns_none() {
        let dir = std::env::temp_dir().join(format!(
            "zalo-app-session-missing-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(read_session(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
