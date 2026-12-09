//! QR login for Zalo PC — reverse-engineered live 2026-10-28 (AppImage via mitmdump).
//!
//! Flow:
//! 1. `GET wpa.chat.zalo.me/api/login/reqqr?zcid&zcid_ext&enc_ver&params`
//!    (`params` = AES-128-CBC JSON `{computer_name, imei, language, ts}` with a
//!    per-request key derived from `(zcid, zcid_ext)`, same ParamsEncryptor math
//!    as chat; response `data` decrypts with the same key).
//!    Inner: `{base64_qr, token_id, qr_timeout, qr_retry, chk_wait_scan, ...}`.
//! 2. Poll `GET qr.id.zalo.me/polling/qr/pc-status?src=pc&code=<token_id>`
//!    until `data` carries `uid` (scanned+confirmed).
//! 3. `GET .../api/login/getServerInfo` (unsigned, then signed with
//!    `signkey=MD5("zsecure"+"getserverinfo"+values)`), then
//!    `GET .../api/login/getLoginInfo?...&params=` (per-request key again)
//!    → `loginInfo {uid, zpw_enk, zpw_ws, zpw_service_map_v3, ...}`.
//!
//! The session message key is `zpw_enk` (`setDecryptKey(loginData.zpw_enk)` in
//! pc-dist; AES-128-CBC, iv=0, for all `tt-*-wpa` API bodies).

use crate::context::Context;
use crate::crypto::aes_cbc_decrypt_request_key;
use crate::login::encrypt_params;
use crate::error::{Result, ZaloApiError};
use crate::utils::make_url;
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

pub const REQQR_URL: &str = "https://wpa.chat.zalo.me/api/login/reqqr";
pub const QR_POLL_URL: &str = "https://qr.id.zalo.me/polling/qr/pc-status";
pub const GET_SERVER_INFO_URL: &str = "https://wpa.chat.zalo.me/api/login/getServerInfo";
pub const GET_LOGIN_INFO_URL: &str = "https://wpa.chat.zalo.me/api/login/getLoginInfo";

/// Opaque HTTP client (reqwest) — constructed here so Tauri shell needs no reqwest dep.
pub type HttpClient = reqwest::Client;

fn millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn hostname() -> String {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "zalo-lite".to_string())
}

/// PC login payload — byte-exact shape reverse-engineered 2026-10-28:
/// `{"language","client_time"(sec),"imei","computer_name","logged_uids","self_g":0,"qr_form":0}`.
fn pc_login_payload(ctx: &Context, ts_sec: i64) -> serde_json::Value {
    serde_json::json!({
        "language": ctx.language,
        "client_time": ts_sec,
        "imei": ctx.imei.clone().unwrap_or_default(),
        "computer_name": hostname(),
        "logged_uids": ctx.uid.clone().unwrap_or_default(),
        "self_g": 0,
        "qr_form": 0,
    })
}

/// Lab-only HTTP(S) proxy (e.g. `ZALO_LAB_PROXY=http://127.0.0.1:8080`).
/// Our own app traffic then shows up in the mitmdump tap for verification.
pub fn lab_proxy() -> Option<String> {
    std::env::var("ZALO_LAB_PROXY").ok().filter(|s| !s.is_empty())
}

pub fn http_client_ua(ua: &str) -> Result<reqwest::Client> {
    let mut b = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .http1_only()
        .pool_idle_timeout(std::time::Duration::from_secs(15))
        .cookie_store(true)
        .user_agent(ua.to_string());
    if let Some(p) = lab_proxy() {
        b = b.proxy(reqwest::Proxy::all(p).map_err(|e| ZaloApiError::Message(e.to_string()))?);
    }
    b.build().map_err(|e| ZaloApiError::Message(e.to_string()))
}

pub fn http_client() -> Result<reqwest::Client> {
    let mut b = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        // Zalo CDN đôi khi đóng HTTP/2 stream giữa poll → ép HTTP/1.1 cho ổn định.
        .http1_only()
        .pool_idle_timeout(std::time::Duration::from_secs(15))
        .cookie_store(true)
        .user_agent(crate::context::PC_USER_AGENT);
    if let Some(p) = lab_proxy() {
        b = b.proxy(reqwest::Proxy::all(p).map_err(|e| ZaloApiError::Message(e.to_string()))?);
    }
    b.build().map_err(|e| ZaloApiError::Message(e.to_string()))
}

#[derive(Debug, Clone)]
pub struct QrBegin {
    /// `chk_wait_scan` URL (poll while waiting for the phone to scan).
    pub scan_url: String,
    /// `chk_wait_cfirm` URL (poll until the phone confirms).
    pub confirm_url: String,
    pub qr_image_b64: String,
    pub timeout_secs: i64,
    pub retry_secs: i64,
    pub imei: String,
}

#[allow(dead_code)]
fn find_code(v: &serde_json::Value) -> Option<String> {
    // token_id looks like `X3552.0.<ts>.<hex>`; accept any such string recursively.
    if let Some(s) = v.as_str() {
        if s.starts_with('X') && s.matches('.').count() >= 3 {
            return Some(s.to_string());
        }
        return None;
    }
    if let Some(o) = v.as_object() {
        for k in ["token_id", "code", "qr_code", "token"] {
            if let Some(s) = o.get(k).and_then(|x| x.as_str()) {
                return Some(s.to_string());
            }
        }
        for vv in o.values() {
            if let Some(s) = find_code(vv) {
                return Some(s);
            }
        }
    }
    if let Some(a) = v.as_array() {
        for vv in a {
            if let Some(s) = find_code(vv) {
                return Some(s);
            }
        }
    }
    None
}

/// Step 1: request a QR. Returns QR image (base64 PNG) + poll code.
pub async fn request_qr(client: &reqwest::Client, ctx: &mut Context) -> Result<QrBegin> {
    let imei = ctx.imei.clone().ok_or_else(|| ZaloApiError::MissingParam("imei".into()))?;
    let ts_ms = millis();
    let payload = pc_login_payload(ctx, ts_ms / 1000);
    // encryptParam faithful: per-request key (zcid từ Date.now ms) + type/ver + signkey tính sẵn.
    ctx.first_launch_ms = Some(ts_ms);
    let enc = encrypt_params(ctx, &payload, "reqqr", true)?;
    let encrypt_key = enc.enk.clone().ok_or_else(|| ZaloApiError::MissingParam("enk".into()))?;
    let p = enc.params;
    let url = make_url(ctx, REQQR_URL, &p, false)?;
    let http = client.get(&url).send().await?;
    crate::webqr::absorb_cookies(http.headers());
    let resp: serde_json::Value = http
        .json()
        .await
        .map_err(|e| ZaloApiError::Message(format!("reqqr http: {e}")))?;
    if resp.get("error_code").and_then(|c| c.as_i64()) != Some(0) {
        return Err(ZaloApiError::Message(format!("reqqr rejected: {resp}")));
    }
    let data_b64 = resp
        .get("data")
        .and_then(|d| d.as_str())
        .ok_or_else(|| ZaloApiError::Message("reqqr: missing data".into()))?;
    let inner: serde_json::Value =
        serde_json::from_slice(&aes_cbc_decrypt_request_key(&encrypt_key, data_b64)?)?;
    if inner.get("error_code").and_then(|c| c.as_i64()) != Some(0) {
        return Err(ZaloApiError::Message(format!("reqqr inner error: {inner}")));
    }
    let data = &inner["data"];
    let get = |k: &str| data.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let scan_url = get("chk_wait_scan");
    let confirm_url = get("chk_wait_cfirm");
    if scan_url.is_empty() || confirm_url.is_empty() {
        return Err(ZaloApiError::Message(
            "reqqr: missing chk_wait_scan/chk_wait_cfirm".into(),
        ));
    }
    Ok(QrBegin {
        scan_url,
        confirm_url,
        qr_image_b64: get("base64_qr"),
        timeout_secs: data.get("qr_timeout").and_then(|n| n.as_i64()).unwrap_or(180),
        retry_secs: data.get("qr_retry").and_then(|n| n.as_i64()).unwrap_or(3),
        imei,
    })
}

#[derive(Debug, Clone)]
pub enum QrStatus {
    Waiting,
    Scanned { avatar: String, name: String },
    Confirmed(serde_json::Value),
    Expired,
    /// Server xoay mã mới (kèm QR + URL poll mới): UI phải hiển thị lại.
    NewQr {
        qr_image_b64: String,
        scan_url: String,
        confirm_url: String,
    },
}

/// Step 2a: poll the `chk_wait_scan` URL. Scanned when avatar/display_name present.
pub async fn poll_scan(client: &reqwest::Client, scan_url: &str) -> Result<QrStatus> {
    let resp = fetch_json_tolerant(client, scan_url).await?;
    let Some(resp) = resp else { return Ok(QrStatus::Waiting) };
    let data = &resp["data"];
    if data.get("avatar").and_then(|a| a.as_str()).map(|s| !s.is_empty()).unwrap_or(false)
        || data.get("display_name").and_then(|n| n.as_str()).map(|s| !s.is_empty()).unwrap_or(false)
    {
        return Ok(QrStatus::Scanned {
            avatar: data.get("avatar").and_then(|a| a.as_str()).unwrap_or("").to_string(),
            name: data.get("display_name").and_then(|n| n.as_str()).unwrap_or("").to_string(),
        });
    }
    if let Some(nq) = extract_fresh_qr(&resp) {
        return Ok(nq);
    }
    Ok(expired_or(&resp))
}

/// Step 2b: poll the `chk_wait_cfirm` URL. Confirmed when `data.uid` appears.
pub async fn poll_confirm(client: &reqwest::Client, confirm_url: &str) -> Result<QrStatus> {
    let resp = fetch_json_tolerant(client, confirm_url).await?;
    let Some(resp) = resp else { return Ok(QrStatus::Waiting) };
    let data = &resp["data"];
    if data.get("uid").and_then(|u| u.as_str()).map(|s| !s.is_empty()).unwrap_or(false) {
        return Ok(QrStatus::Confirmed(data.clone()));
    }
    Ok(expired_or(&resp))
}

/// Server đôi khi trả QR mới ngay trong poll ("Vui lòng thử lại QR mới").
fn extract_fresh_qr(resp: &serde_json::Value) -> Option<QrStatus> {
    let data = resp.get("data")?;
    let img = data.get("base64_qr").and_then(|s| s.as_str()).unwrap_or("");
    let scan = data.get("chk_wait_scan").and_then(|s| s.as_str()).unwrap_or("");
    if img.is_empty() || scan.is_empty() {
        return None;
    }
    Some(QrStatus::NewQr {
        qr_image_b64: img.to_string(),
        scan_url: scan.to_string(),
        confirm_url: data.get("chk_wait_cfirm").and_then(|s| s.as_str()).unwrap_or("").to_string(),
    })
}

fn expired_or(resp: &serde_json::Value) -> QrStatus {
    let msg = resp
        .get("error_message")
        .and_then(|m| m.as_str())
        .unwrap_or("")
        .to_lowercase();
    if msg.contains("expir") || msg.contains("timeout") {
        QrStatus::Expired
    } else {
        QrStatus::Waiting
    }
}

/// Kết quả phân tích ý định đồng bộ từ điện thoại khi xác nhận QR login.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MobileSyncIntent {
    /// `Some(true)` = điện thoại tick đồng bộ ngay; `Some(false)` = điện thoại tắt đồng bộ;
    /// `None` = server không trả cờ plaintext trong payload (vd. mã hoá trong `zpw_kt`).
    pub enabled: Option<bool>,
    /// `tempKey` / `sync_key` tạm thời nếu payload xác nhận có gửi kèm.
    pub temp_key: Option<String>,
    /// Tên trường đã khớp (không chứa secret, dùng cho log chẩn đoán).
    pub source_key: Option<String>,
}

fn parse_sync_bool(v: &serde_json::Value) -> Option<bool> {
    match v {
        serde_json::Value::Bool(b) => Some(*b),
        serde_json::Value::Number(n) => n.as_i64().map(|x| x != 0),
        serde_json::Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" => Some(true),
            "0" | "false" | "no" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn scan_sync_value(
    v: &serde_json::Value,
    depth: u8,
    out: &mut MobileSyncIntent,
    dkey_fallback: &mut Option<String>,
) {
    if depth > 3 {
        return;
    }
    let Some(obj) = v.as_object() else {
        return;
    };
    const SYNC_KEYS: &[&str] = &[
        "needSyncMsg",
        "need_sync_msg",
        "is_sync",
        "isSync",
        "is_sync_msg",
        "isSyncMsg",
        "sync_msg",
        "syncMsg",
        "allow_sync",
        "allowSync",
        "auto_sync",
        "autoSync",
        "sync_history",
        "syncHistory",
        "sync_recent",
        "syncRecent",
        "need_sync",
        "needSync",
        "enable_sync",
        "enableSync",
        "sync_data",
        "syncData",
        "sync",
    ];
    if out.enabled.is_none() {
        for k in SYNC_KEYS {
            if let Some(val) = obj.get(*k) {
                if let Some(b) = parse_sync_bool(val) {
                    out.enabled = Some(b);
                    out.source_key = Some((*k).to_string());
                    break;
                }
            }
        }
    }
    if out.temp_key.is_none() {
        for k in ["tempKey", "temp_key", "sync_temp_key", "syncTempKey"] {
            if let Some(s) = obj.get(k).and_then(|x| x.as_str()).map(str::trim) {
                if !s.is_empty() {
                    out.temp_key = Some(s.to_string());
                    break;
                }
            }
        }
    }
    if dkey_fallback.is_none() {
        if let Some(s) = obj.get("dkey").and_then(|x| x.as_str()).map(str::trim) {
            if !s.is_empty() {
                *dkey_fallback = Some(s.to_string());
            }
        }
    }
    for (k, val) in obj {
        if val.is_object()
            && !matches!(k.as_str(), "zpw_service_map_v3" | "service_map" | "extra_ver")
        {
            scan_sync_value(val, depth + 1, out, dkey_fallback);
        }
    }
}

/// Phát hiện tuỳ chọn "Đồng bộ tin nhắn gần đây" từ payload xác nhận QR (`chk_wait_cfirm`)
/// và phản hồi `getLoginInfo` (không log hay rò rỉ khoá bí mật).
pub fn detect_mobile_sync_intent(
    confirm_data: &serde_json::Value,
    login_info: &serde_json::Value,
) -> MobileSyncIntent {
    let mut out = MobileSyncIntent::default();
    let mut dkey_fallback = None;
    scan_sync_value(confirm_data, 0, &mut out, &mut dkey_fallback);
    scan_sync_value(login_info, 0, &mut out, &mut dkey_fallback);
    if out.temp_key.is_none() {
        out.temp_key = dkey_fallback;
    }
    out
}

/// Tóm tắt an toàn các key non-secret của phản hồi poll QR (tuyệt đối không in `dkey`/`zpw_kt`/`token`).
fn safe_poll_summary(v: &serde_json::Value) -> String {
    let err = v.get("error_message").and_then(|x| x.as_str()).unwrap_or("");
    let keys: Vec<String> = v
        .get("data")
        .and_then(|d| d.as_object())
        .map(|o| {
            o.iter()
                .map(|(k, val)| {
                    let low = k.to_ascii_lowercase();
                    let sensitive = low.contains("key")
                        || low.contains("kt")
                        || low.contains("token")
                        || low.contains("secret")
                        || low.contains("cookie")
                        || low.contains("base64")
                        || low.contains("chk_wait");
                    if sensitive {
                        format!("{k}:<redacted>")
                    } else if val.is_boolean() || val.is_number() {
                        format!("{k}={val}")
                    } else if let Some(s) = val.as_str() {
                        format!("{k}:str({}B)", s.len())
                    } else {
                        k.clone()
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    format!("err={err:?} keys=[{}]", keys.join(","))
}

/// GET a poll URL; empty/non-JSON bodies mean "keep waiting", 5xx is a real error.
async fn fetch_json_tolerant(
    client: &reqwest::Client,
    url: &str,
) -> Result<Option<serde_json::Value>> {
    // Long-poll + cookie bắc cầu: cookie do reqqr cấp trên wpa.chat.zalo.me
    // phải gửi tường minh sang qr.id.zalo.me, nếu không server coi QR vô hiệu.
    let cookies = crate::webqr::cookie_header();
    let http = client
        .get(url)
        .timeout(std::time::Duration::from_secs(60))
        .header("cookie", cookies)
        .send()
        .await
        .map_err(|e| {
            let e = e.without_url();
            eprintln!("[qr] send err: {e}");
            ZaloApiError::Http(e)
        })?;
    crate::webqr::absorb_cookies(http.headers());
    let status = http.status();
    let raw = http.text().await.unwrap_or_default();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        eprintln!("[qr] poll {status} 0B");
        return Ok(None);
    }
    match serde_json::from_str::<serde_json::Value>(trimmed) {
        Ok(v) => {
            eprintln!("[qr] poll {status} {}B {}", trimmed.len(), safe_poll_summary(&v));
            Ok(Some(v))
        }
        Err(_) => {
            eprintln!("[qr] poll {status} non-json {}B", trimmed.len());
            let low = trimmed.to_lowercase();
            if low.contains("expir") || low.contains("timeout") {
                return Ok(Some(serde_json::json!({"error_message": "expired"})));
            }
            if status.as_u16() >= 500 {
                return Err(ZaloApiError::Message(format!(
                    "qr poll {status}: non-json {}B",
                    trimmed.len()
                )));
            }
            Ok(None)
        }
    }
}

#[allow(dead_code)]
fn urlencoding(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

#[derive(Debug, Clone)]
pub struct LoggedSession {
    pub uid: String,
    pub secret_key: String,
    pub imei: String,
    pub zpw_ws: Vec<String>,
    pub service_map: serde_json::Value,
    pub raw_login_info: serde_json::Value,
}

/// Step 3: after QR confirmed — getServerInfo (unsigned then signed) + getLoginInfo.
pub async fn complete_login(client: &reqwest::Client, ctx: &mut Context) -> Result<LoggedSession> {
    eprintln!("[login] 3a getServerInfo unsigned");
    // 3a. getServerInfo unsigned (mirrors official client first call; extra params best-effort).
    let mut p = BTreeMap::new();
    p.insert("imei".into(), ctx.imei.clone().unwrap_or_default());
    p.insert("type".into(), ctx.api_type.to_string());
    p.insert("client_version".into(), ctx.api_version.to_string());
    p.insert("computer_name".into(), hostname());
    let _srv1: serde_json::Value = client
        .get(&make_url(ctx, GET_SERVER_INFO_URL, &p, false)?)
        .send()
        .await?
        .json()
        .await
        .map_err(|e| ZaloApiError::Message(format!("getServerInfo(1): {e}")))?;
    eprintln!("[login] 3b getServerInfo signed");
    // 3b. getServerInfo signed (computer_name = hostname, như client PC thật).
    let sign = crate::login::server_signkey_for(ctx, &hostname());
    let mut p2 = p.clone();
    p2.insert("signkey".into(), sign);
    let _srv2: serde_json::Value = client
        .get(&make_url(ctx, GET_SERVER_INFO_URL, &p2, false)?)
        .send()
        .await?
        .json()
        .await
        .map_err(|e| ZaloApiError::Message(format!("getServerInfo(2): {e}")))?;
    eprintln!("[login] 3c getLoginInfo");
    // 3c. getLoginInfo with a fresh per-request key (same encryptParam shape as reqqr).
    let imei = ctx.imei.clone().unwrap_or_default();
    let payload = pc_login_payload(ctx, millis() / 1000);
    ctx.first_launch_ms = Some(millis());
    let enc = encrypt_params(ctx, &payload, "getlogininfo", true)?;
    let encrypt_key = enc.enk.clone().ok_or_else(|| ZaloApiError::MissingParam("enk".into()))?;
    let url = make_url(ctx, GET_LOGIN_INFO_URL, &enc.params, false)?;
    let resp: serde_json::Value = client
        .get(&url)
        .send()
        .await?
        .json()
        .await
        .map_err(|e| ZaloApiError::Message(format!("getLoginInfo http: {e}")))?;
    if resp.get("error_code").and_then(|c| c.as_i64()) != Some(0) {
        return Err(ZaloApiError::Message(format!("getLoginInfo rejected: {resp}")));
    }
    let data_b64 = resp.get("data").and_then(|d| d.as_str()).ok_or_else(|| {
        ZaloApiError::Message("getLoginInfo: missing data".into())
    })?;
    let inner: serde_json::Value =
        serde_json::from_slice(&aes_cbc_decrypt_request_key(&encrypt_key, data_b64)?)?;
    if inner.get("error_code").and_then(|c| c.as_i64()) != Some(0) {
        return Err(ZaloApiError::Message(format!("getLoginInfo inner: {inner}")));
    }
    eprintln!("[login] getLoginInfo ok, inner keys={}", inner["data"].as_object().map(|o| o.len()).unwrap_or(0));
    let info = inner["data"].clone();
    let uid = info.get("uid").and_then(|u| u.as_str()).unwrap_or("").to_string();
    let secret_key = info.get("zpw_enk").and_then(|s| s.as_str()).unwrap_or("").to_string();
    if uid.is_empty() || secret_key.is_empty() {
        return Err(ZaloApiError::Message("getLoginInfo: missing uid/zpw_enk".into()));
    }
    ctx.uid = Some(uid.clone());
    ctx.secret_key = Some(secret_key.clone());
    let zpw_ws = info
        .get("zpw_ws")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|s| s.as_str().map(|x| x.to_string())).collect())
        .unwrap_or_default();
    Ok(LoggedSession {
        uid,
        secret_key,
        imei,
        zpw_ws,
        service_map: info.get("zpw_service_map_v3").cloned().unwrap_or(serde_json::Value::Null),
        raw_login_info: info,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn detect_mobile_sync_reads_confirm_and_login_flags() {
        let intent = detect_mobile_sync_intent(
            &json!({"is_pcweb": 1, "is_sync": 1, "tempKey": "tk-abc"}),
            &json!({}),
        );
        assert_eq!(intent.enabled, Some(true));
        assert_eq!(intent.temp_key.as_deref(), Some("tk-abc"));
        assert_eq!(intent.source_key.as_deref(), Some("is_sync"));

        let disabled = detect_mobile_sync_intent(&json!({"isSyncMsg": false}), &json!({}));
        assert_eq!(disabled.enabled, Some(false));

        let from_login = detect_mobile_sync_intent(
            &json!({"is_pcweb": 1}),
            &json!({"ext_info": {"allow_sync": "1"}}),
        );
        assert_eq!(from_login.enabled, Some(true));
        assert_eq!(from_login.source_key.as_deref(), Some("allow_sync"));

        let unknown = detect_mobile_sync_intent(&json!({"is_pcweb": 1}), &json!({}));
        assert_eq!(unknown.enabled, None);
    }

    #[test]
    fn detect_mobile_sync_reads_need_sync_msg_and_dkey_fallback() {
        // Shape khớp payload live `chk_wait_cfirm` của Zalo.
        let intent = detect_mobile_sync_intent(
            &json!({
                "is_pcweb": 1,
                "uid": "123456",
                "dkey": "dkey-live-token",
                "needSyncMsg": true,
            }),
            &json!({}),
        );
        assert_eq!(intent.enabled, Some(true));
        assert_eq!(intent.source_key.as_deref(), Some("needSyncMsg"));
        assert_eq!(intent.temp_key.as_deref(), Some("dkey-live-token"));

        let disabled = detect_mobile_sync_intent(
            &json!({
                "is_pcweb": 1,
                "dkey": "dkey-live-token",
                "needSyncMsg": false,
            }),
            &json!({}),
        );
        assert_eq!(disabled.enabled, Some(false));
        assert_eq!(disabled.source_key.as_deref(), Some("needSyncMsg"));

        // `tempKey` tường minh luôn ưu tiên hơn `dkey`.
        let prefer_temp = detect_mobile_sync_intent(
            &json!({"need_sync_msg": 1, "dkey": "dkey-fallback"}),
            &json!({"tempKey": "explicit-tk"}),
        );
        assert_eq!(prefer_temp.enabled, Some(true));
        assert_eq!(prefer_temp.source_key.as_deref(), Some("need_sync_msg"));
        assert_eq!(prefer_temp.temp_key.as_deref(), Some("explicit-tk"));

        // `dkey` rỗng / chỉ có khoảng trắng không được nhận.
        let blank_dkey = detect_mobile_sync_intent(
            &json!({"needSyncMsg": true, "dkey": "   "}),
            &json!({}),
        );
        assert_eq!(blank_dkey.temp_key, None);
    }

    #[test]
    fn safe_poll_summary_redacts_keys_and_tokens() {
        let s = safe_poll_summary(&json!({
            "error_message": "",
            "data": {"is_pcweb": 1, "dkey": "SECRET_DKEY", "zpw_kt": "SECRET_KT", "is_sync": 1}
        }));
        assert!(!s.contains("SECRET_DKEY"));
        assert!(!s.contains("SECRET_KT"));
        assert!(s.contains("dkey:<redacted>"));
        assert!(s.contains("zpw_kt:<redacted>"));
        assert!(s.contains("is_sync=1"));
    }
}
