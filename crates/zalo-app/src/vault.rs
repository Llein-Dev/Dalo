//! Kho khoá bảo mật đa nền tảng (Envelope Encryption — Linux / macOS / Windows).
//!
//! - Chỉ lưu **duy nhất 1 `master_key` 32 byte (64 ký tự hex)** trong OS Keyring
//!   (`GNOME Keyring`/`KWallet` trên Linux, `Apple Keychain` trên macOS,
//!   `Credential Manager` trên Windows — an toàn tuyệt đối dưới hạn mức 2560B của Windows).
//! - Từ `master_key`, dùng `HKDF-SHA256` dẫn xuất:
//!   - `session_key` (`info = "session-v1"`) để mã hoá `{secret_key, cookies}` bằng **AES-256-GCM**
//!     (AAD = `uid`) ngay trong `session.json`.
//!   - `db_key(uid)` (`info = "db-v1:<uid>"`) làm khoá raw 256-bit cho **SQLCipher**
//!     (`accounts/<uid>/zalo-lite.db`).
//! - Băm mật mã ẩn hội thoại bằng **Argon2id** (tương thích ngược xác thực & tự nâng cấp MD5 cũ).
//! - Siết chặt quyền thư mục (`0700`) / tệp nhạy cảm & log (`0600`) trên Unix và dọn tệp WebKit cũ.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine as _;
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

const KEYRING_SERVICE: &str = "me.zalo.lite.unofficial";
const MASTER_KEY_USER: &str = "master_key_v1";
const HKDF_SALT: &[u8] = b"zalux-r-vault-v1";
const ARGON2_PREFIX: &str = "argon2id$";

static WARNED_VAULT: AtomicBool = AtomicBool::new(false);
static MASTER_KEY_CACHE: OnceLock<Mutex<Option<[u8; 32]>>> = OnceLock::new();

#[derive(Debug, Serialize, Deserialize)]
struct SessionSecretsPayload {
    secret_key: String,
    cookies: String,
}

fn cache_lock() -> &'static Mutex<Option<[u8; 32]>> {
    MASTER_KEY_CACHE.get_or_init(|| Mutex::new(None))
}

fn warn_vault_once(err: &str) {
    if !WARNED_VAULT.swap(true, Ordering::Relaxed) {
        eprintln!(
            "[vault] OS Keyring không khả dụng ({err}); tạm fallback chế độ không mã hoá \
             tại chỗ. Cài/khởi động gnome-keyring hoặc KWallet (Linux) để bật bảo vệ toàn diện."
        );
    }
}

pub fn random_bytes<const N: usize>() -> Result<[u8; N], String> {
    let mut buf = [0u8; N];
    getrandom::fill(&mut buf).map_err(|e| format!("CSPRNG lỗi: {e}"))?;
    Ok(buf)
}

pub fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    let s = hex.trim();
    if s.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    let bytes = s.as_bytes();
    for pair in bytes.chunks_exact(2) {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Đọc hoặc khởi tạo `master_key` 256-bit duy nhất trong OS Keyring (cache trong RAM suốt phiên chạy).
/// Trong `#[cfg(test)]` không bao giờ chạm OS Keyring thật để tránh làm bẩn keyring máy dev.
pub fn load_or_create_master_key() -> Option<[u8; 32]> {
    #[cfg(test)]
    {
        return None;
    }

    #[cfg(not(test))]
    {
        if let Ok(g) = cache_lock().lock() {
            if let Some(k) = *g {
                return Some(k);
            }
        }
        let entry = match keyring::Entry::new(KEYRING_SERVICE, MASTER_KEY_USER) {
            Ok(e) => e,
            Err(e) => {
                warn_vault_once(&e.to_string());
                return None;
            }
        };
        let key = match entry.get_password() {
            Ok(hex) => match decode_hex(&hex).and_then(|v| <[u8; 32]>::try_from(v).ok()) {
                Some(k) => k,
                None => {
                    // Entry hỏng định dạng -> tạo mới khoá hợp lệ để không kẹt mãi.
                    let fresh = random_bytes::<32>().ok()?;
                    let hex_fresh = encode_hex(&fresh);
                    if let Err(e) = entry.set_password(&hex_fresh) {
                        warn_vault_once(&e.to_string());
                        return None;
                    }
                    fresh
                }
            },
            Err(keyring::Error::NoEntry) => {
                let fresh = random_bytes::<32>().ok()?;
                let hex_fresh = encode_hex(&fresh);
                if let Err(e) = entry.set_password(&hex_fresh) {
                    warn_vault_once(&e.to_string());
                    return None;
                }
                fresh
            }
            Err(e) => {
                warn_vault_once(&e.to_string());
                return None;
            }
        };
        if let Ok(mut g) = cache_lock().lock() {
            *g = Some(key);
        }
        Some(key)
    }
}

/// Dẫn xuất khoá 256-bit từ `master_key` theo ngữ cảnh `info` bằng HKDF-SHA256.
pub fn derive_subkey(master: &[u8; 32], info: &[u8]) -> [u8; 32] {
    let hk = Hkdf::<Sha256>::new(Some(HKDF_SALT), master);
    let mut okm = [0u8; 32];
    // HKDF-SHA256 luôn chấp nhận độ dài output 32 byte (<< 255 * 32).
    hk.expand(info, &mut okm)
        .expect("HKDF-SHA256 32-byte expand cannot fail");
    okm
}

/// Dẫn xuất khoá raw 256-bit dạng 64 ký tự hex cho SQLCipher của tài khoản `uid`.
pub fn derive_db_key_hex(master: &[u8; 32], uid: &str) -> String {
    let info = format!("db-v1:{}", uid.trim());
    let sub = derive_subkey(master, info.as_bytes());
    encode_hex(&sub)
}

/// Lấy khoá SQLCipher 64-hex hiện hành cho tài khoản `uid` từ OS Keyring (nếu khả dụng).
pub fn current_db_key_hex(uid: &str) -> Option<String> {
    let uid = uid.trim();
    if uid.is_empty() {
        return None;
    }
    let master = load_or_create_master_key()?;
    Some(derive_db_key_hex(&master, uid))
}

/// Mã hoá `{secret_key, cookies}` bằng AES-256-GCM (AAD = `uid`), trả về chuỗi base64 (`nonce || ct`).
pub fn encrypt_session_secrets(
    master: &[u8; 32],
    uid: &str,
    secret_key: &str,
    cookies: &str,
) -> Result<String, String> {
    let key_bytes = derive_subkey(master, b"session-v1");
    let cipher =
        Aes256Gcm::new_from_slice(&key_bytes).map_err(|e| format!("khởi tạo AES-GCM: {e}"))?;
    let nonce_bytes = random_bytes::<12>()?;
    let nonce = Nonce::from_slice(&nonce_bytes);
    let plain = serde_json::to_vec(&SessionSecretsPayload {
        secret_key: secret_key.to_string(),
        cookies: cookies.to_string(),
    })
    .map_err(|e| format!("mã hoá JSON phiên: {e}"))?;
    let ct = cipher
        .encrypt(
            nonce,
            Payload {
                msg: &plain,
                aad: uid.trim().as_bytes(),
            },
        )
        .map_err(|e| format!("mã hoá AES-GCM phiên: {e}"))?;
    let mut combined = Vec::with_capacity(12 + ct.len());
    combined.extend_from_slice(&nonce_bytes);
    combined.extend_from_slice(&ct);
    Ok(base64::engine::general_purpose::STANDARD.encode(combined))
}

/// Giải mã `encrypted_secrets` từ `session.json`, trả về `(secret_key, cookies)`.
pub fn decrypt_session_secrets(
    master: &[u8; 32],
    uid: &str,
    encoded: &str,
) -> Result<(String, String), String> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .map_err(|e| format!("giải mã base64 phiên: {e}"))?;
    if raw.len() <= 12 {
        return Err("dữ liệu phiên mã hoá quá ngắn".to_string());
    }
    let (nonce_bytes, ct) = raw.split_at(12);
    let key_bytes = derive_subkey(master, b"session-v1");
    let cipher =
        Aes256Gcm::new_from_slice(&key_bytes).map_err(|e| format!("khởi tạo AES-GCM: {e}"))?;
    let plain = cipher
        .decrypt(
            Nonce::from_slice(nonce_bytes),
            Payload {
                msg: ct,
                aad: uid.trim().as_bytes(),
            },
        )
        .map_err(|_| "không giải mã được phiên (khoá Keyring không khớp hoặc tệp bị sửa)".to_string())?;
    let parsed: SessionSecretsPayload =
        serde_json::from_slice(&plain).map_err(|e| format!("JSON phiên giải mã lỗi: {e}"))?;
    Ok((parsed.secret_key, parsed.cookies))
}

fn argon2id_engine() -> Argon2<'static> {
    // Thông số chuẩn OWASP: Argon2id v1.3, m = 19 MiB, t = 2, p = 1, output = 32 bytes.
    let params = Params::new(19_456, 2, 1, Some(32)).expect("Argon2id params hợp lệ");
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

/// Băm mật mã ẩn hội thoại bằng Argon2id + salt CSPRNG 16 byte. Trả `(salt_hex, "argon2id$<hash_hex>")`.
pub fn hash_pin_argon2id(pin: &str) -> Result<(String, String), String> {
    let salt_bytes = random_bytes::<16>()?;
    let salt_hex = encode_hex(&salt_bytes);
    let mut out = [0u8; 32];
    argon2id_engine()
        .hash_password_into(pin.trim().as_bytes(), &salt_bytes, &mut out)
        .map_err(|e| format!("Argon2id hash lỗi: {e}"))?;
    Ok((salt_hex, format!("{ARGON2_PREFIX}{}", encode_hex(&out))))
}

/// Xác thực mật mã ẩn hội thoại. Trả `(matched, needs_upgrade_from_legacy_md5)`.
pub fn verify_pin_hash(salt: &str, stored_hash: &str, pin: &str) -> (bool, bool) {
    let pin = pin.trim();
    if let Some(expected_hex) = stored_hash.strip_prefix(ARGON2_PREFIX) {
        let Some(salt_bytes) = decode_hex(salt) else {
            return (false, false);
        };
        let Some(expected) = decode_hex(expected_hex) else {
            return (false, false);
        };
        if expected.len() != 32 {
            return (false, false);
        }
        let mut out = [0u8; 32];
        if argon2id_engine()
            .hash_password_into(pin.as_bytes(), &salt_bytes, &mut out)
            .is_err()
        {
            return (false, false);
        }
        (ct_eq(&out, &expected), false)
    } else {
        // Tương thích ngược PIN băm MD5 ở phiên bản cũ; nếu khớp báo caller tự nâng cấp lên Argon2id.
        let given = format!("{:x}", md5::compute(format!("{salt}{pin}").as_bytes()));
        let matched = ct_eq(given.as_bytes(), stored_hash.as_bytes());
        (matched, matched)
    }
}

/// Siết quyền tệp đơn lẻ về `0600` trên Unix (không tác dụng trên Windows vì đã có NTFS ACL theo user).
pub fn set_file_mode_0600(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(md) = std::fs::metadata(path) {
            if md.is_file() {
                let mut p = md.permissions();
                if p.mode() & 0o777 != 0o600 {
                    p.set_mode(0o600);
                    let _ = std::fs::set_permissions(path, p);
                }
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Siết quyền thư mục về `0700` trên Unix.
pub fn set_dir_mode_0700(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(md) = std::fs::metadata(path) {
            if md.is_dir() {
                let mut p = md.permissions();
                if p.mode() & 0o777 != 0o700 {
                    p.set_mode(0o700);
                    let _ = std::fs::set_permissions(path, p);
                }
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Siết quyền thư mục dữ liệu gốc, thư mục con, file log và dọn tệp WebKit cũ (`webview-session-cookies.txt`).
pub fn harden_data_dir(data_dir: &Path) {
    set_dir_mode_0700(data_dir);
    for sub in ["accounts", "thumbs", "rich-cache", "downloads"] {
        set_dir_mode_0700(&data_dir.join(sub));
    }
    for fname in [
        "session.json",
        "app.log",
        "app.log.old",
        "call.log",
        "call.log.1",
        "group.log",
        "sync.log",
        "zalo-lite.db",
        "zalo-lite.db-wal",
        "zalo-lite.db-shm",
    ] {
        set_file_mode_0600(&data_dir.join(fname));
    }
    // Dọn tệp cookie di sản của bản WebKitGTK cũ (pure-GPUI không còn dùng).
    let legacy_cookies = data_dir.join("webview-session-cookies.txt");
    if legacy_cookies.exists() {
        let _ = std::fs::remove_file(&legacy_cookies);
    }
    // Siết quyền từng thư mục tài khoản `accounts/<uid>` + `sync.log` + `zalo-lite.db*`.
    if let Ok(entries) = std::fs::read_dir(data_dir.join("accounts")) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                set_dir_mode_0700(&p);
                for sub in ["files", "thumbs"] {
                    set_dir_mode_0700(&p.join(sub));
                }
                for f in ["sync.log", "zalo-lite.db", "zalo-lite.db-wal", "zalo-lite.db-shm"] {
                    set_file_mode_0600(&p.join(f));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hkdf_derives_distinct_keys_per_uid_and_purpose() {
        let mk = [0x42u8; 32];
        let k_sess = encode_hex(&derive_subkey(&mk, b"session-v1"));
        let k_db1 = derive_db_key_hex(&mk, "1638179590741156401");
        let k_db2 = derive_db_key_hex(&mk, "636073905705159727");
        assert_eq!(k_db1.len(), 64);
        assert_eq!(k_db2.len(), 64);
        assert_ne!(k_sess, k_db1);
        assert_ne!(k_db1, k_db2);
        // Deterministic cho cùng master + uid.
        assert_eq!(k_db1, derive_db_key_hex(&mk, "1638179590741156401"));
    }

    #[test]
    fn session_secrets_aes_gcm_roundtrip_and_aad_tamper_rejected() {
        let mk = [0x99u8; 32];
        let uid = "1638179590741156401";
        let enc = encrypt_session_secrets(&mk, uid, "zpw-secret-xyz", "zpw_sek=abc; zpw_type=30")
            .expect("encrypt ok");
        assert!(!enc.contains("zpw-secret-xyz"));
        assert!(!enc.contains("zpw_sek"));
        let (sk, ck) = decrypt_session_secrets(&mk, uid, &enc).expect("decrypt ok");
        assert_eq!(sk, "zpw-secret-xyz");
        assert_eq!(ck, "zpw_sek=abc; zpw_type=30");
        // Đổi uid (AAD sai) -> phải từ chối giải mã.
        assert!(decrypt_session_secrets(&mk, "999999999", &enc).is_err());
        // Đổi master key -> phải từ chối giải mã.
        assert!(decrypt_session_secrets(&[0x11u8; 32], uid, &enc).is_err());
    }

    #[test]
    fn pin_argon2id_roundtrip_and_legacy_md5_upgrade_detected() {
        let (salt, hash) = hash_pin_argon2id("2468").expect("argon2id ok");
        assert!(hash.starts_with(ARGON2_PREFIX));
        assert_eq!(verify_pin_hash(&salt, &hash, "2468"), (true, false));
        assert_eq!(verify_pin_hash(&salt, &hash, "1234"), (false, false));

        // Kiểm tra tương thích ngược MD5 cũ + cờ tự nâng cấp.
        let old_salt = "deadbeef";
        let old_hash = format!("{:x}", md5::compute(format!("{old_salt}9876").as_bytes()));
        assert_eq!(verify_pin_hash(old_salt, &old_hash, "9876"), (true, true));
        assert_eq!(verify_pin_hash(old_salt, &old_hash, "0000"), (false, false));
    }
}
