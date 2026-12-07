//! Badge unread trên **icon dock/taskbar/app** qua DBus
//! `com.canonical.Unity.LauncherEntry` — đúng cơ chế `app.setBadgeCount` mà
//! Zalo Linux dùng (port `applyUnreadBadge` → `app.setBadgeCount` trong
//! plugins/zalux/main-enhancements.js:376-419, và Electron 44
//! `shell/browser/linux/launcher_entry.cc`).
//!
//! Dù tên có "Unity", signal này là **de facto protocol** cho badge count /
//! progress trên Linux: GNOME (Dash-to-Dock, Ubuntu Dock, Dash-to-Panel),
//! KDE Plasma (libtaskmanager `SmartLauncherBackend`), Plank, Latte, COSMIC
//! taskbar đều nghe — Telegram/KDE (SmartLauncherBackend) và Electron 44 dùng
//! đúng payload này. Chạy được trên cả X11 lẫn **Wayland** (thuần DBus session,
//! không đụng X properties).
//!
//! Wire format (khớp Electron/Telegram):
//!
//! ```text
//! signal com.canonical.Unity.LauncherEntry.Update(s app_uri, a{sv} props)
//!   app_uri = "application://zalux-r.desktop"
//!   props   = { "count": int64, "count-visible": bool }   (count != 0 → true)
//!   path    = /com/canonical/unity/launcherentry/<pid>    (AppArmor snap-safe)
//! ```
//!
//! Dash-to-Dock nghe mọi sender/path (`launcherAPI.js` subscribe với
//! sender/path null) rồi map `app_uri` → `app.id` của icon dock
//! (`appIconIndicators.js:756 lookupById(app.id)`); Plasma cũng match theo
//! desktop id. Vì thế **app phải có .desktop** (window-backed app của GNOME có
//! id `window:<n>`, không match được): `crate::system::appicon` cài
//! `zalux-r.desktop` + icon hicolor khi chạy, id trùng WM_CLASS/app_id
//! (`zalux-r`, tên binary) → shell gắn đúng icon.
//!
//! Độ bền:
//! - publisher poll `tray::unread_total()` (nguồn única, cùng static với bake
//!   tray/icon cửa sổ) mỗi `POLL` ms; chỉ emit khi count **đổi** so với lần
//!   emit trước (không spam bus, không stale).
//! - thread resync nghe `NameOwnerChanged` của `com.canonical.Unity` (tên mà
//!   Dash-to-Dock/Ubuntu Dock tự own): dock bật lại/restart → re-emit state
//!   hiện tại ngay, badge không mất cho tới lần thay đổi unread kế tiếp.
//! - DBus fail (không session bus, bus rớt) → thread im lặng rút lui: fallback
//!   tray bake + icon cửa sổ + title vẫn chạy (xem tray.rs).
//!
//! Không cài method `Query` (protocol gốc khuyến nghị nhưng Dash-to-Dock lẫn
//! Electron/Telegram đều không gọi; giữ parity với Electron).

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// Nhận diện app — phải trùng id `.desktop`, `StartupWMClass` và WM_CLASS/app_id
/// cửa sổ (binary name `zalux-r`). Sửa một chỗ nào đó phải sửa cả `appicon.rs`.
pub const DESKTOP_ID: &str = "zalux-r.desktop";
/// Tên bus mà dock (Dash-to-Dock/Ubuntu Dock) tự own khi sống; owner change
/// của nó = dock (re)start → re-emit.
pub const UNITY_NAME: &str = "com.canonical.Unity";
pub const IFACE: &str = "com.canonical.Unity.LauncherEntry";
/// Nhịp đọc static unread — cùng tần số với tick bake của tray.rs (400 ms).
pub const POLL: Duration = Duration::from_millis(400);

/// URI app cho app_uri — dash-to-dock bỏ scheme rồi key theo đuôi này.
pub fn app_uri() -> String {
    format!("application://{DESKTOP_ID}")
}

/// Object path phát signal: base + pid (chữ số thuần — pattern AppArmor của
/// snapd `unity7` là `/com/canonical/unity/launcherentry/[0-9]*`).
pub fn object_path() -> String {
    format!("/com/canonical/unity/launcherentry/{}", std::process::id())
}

/// State đếm cho properties: clamp ≥ 0, `count-visible` chỉ khi > 0
/// (count 0 = ẩn badge — đúng `SetBadgeCount(0)` của Electron).
pub fn badge_state(count: i64) -> (i64, bool) {
    let c = count.max(0);
    (c, c > 0)
}

/// Chỉ emit khi count đổi so với lần emit trước (`None` = chưa emit lần nào →
/// emit luôn ở tick đầu: dock học được state ngay khi app mở, kể cả 0).
pub fn should_emit(last: Option<i64>, count: i64) -> bool {
    last != Some(count)
}

/// Predicate resync: owner mới **không rỗng** = có dock vừa own tên
/// (old→""→new = restart dock; new→"" = dock tắt, không cần gì).
pub fn resync_needed(new_owner: &str) -> bool {
    !new_owner.is_empty()
}

/// Bật publisher (lazy, một lần/process). Gọi thoải mái từ `set_unread`:
/// gọi thứ hai là no-op. Thread chết khi DBus lỗi — fallback tray/title vẫn chạy.
pub fn ensure_publisher() {
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let started = std::thread::Builder::new()
        .name("dock-badge".into())
        .spawn(publisher_loop);
    if started.is_err() {
        STARTED.store(false, Ordering::SeqCst);
    }
}

/// Publisher: một connection session dài hạn, mỗi `POLL` đọc static unread và
/// emit khi đổi. `zbus::block_on` theo operation (pattern notify-rust);
/// socket reader của connection chạy trên task riêng nên vẫn sống giữa các
/// block_on. Blocking sleep nằm NGOÀI future — không nghẽn reader.
#[cfg(target_os = "linux")]
fn publisher_loop() {
    use zbus::Connection;

    use crate::system::tray;

    let Ok(conn) = zbus::block_on(Connection::session()) else {
        dioxus::logger::tracing::debug!("[shell] không có session bus — dock badge tắt");
        return;
    };
    spawn_resync_watcher();

    let mut last: Option<i64> = None;
    loop {
        let count = tray::unread_total();
        if should_emit(last, count) {
            if zbus::block_on(emit_update(&conn, count)).is_err() {
                // Bus rớt/conn chết → degrade: tray + icon cửa sổ + title còn.
                dioxus::logger::tracing::debug!("[shell] dock badge: bus mất — ngừng publisher");
                return;
            }
            last = Some(count);
        }
        std::thread::sleep(POLL);
    }
}

#[cfg(not(target_os = "linux"))]
fn publisher_loop() {}

/// Watcher resync: nghe dock bật lại (`com.canonical.Unity` có owner mới) và
/// re-emit state hiện tại — badge sống qua restart dock/re-login mà không cần
/// đợi lần đổi unread kế tiếp. Connection riêng + block_on một future dài hạn
/// (stream phải được poll liên tục — không dùng `Connection::spawn`: API
/// doc(hidden) của zbus, không phụ thuộc).
#[cfg(target_os = "linux")]
fn spawn_resync_watcher() {
    use futures_lite::stream::StreamExt;
    use zbus::{Connection, Proxy};

    use crate::system::tray;

    let started = std::thread::Builder::new()
        .name("dock-badge-resync".into())
        .spawn(|| {
            zbus::block_on(async {
                let Ok(conn) = Connection::session().await else {
                    return;
                };
                let Ok(proxy) = Proxy::new(
                    &conn,
                    "org.freedesktop.DBus",
                    "/org/freedesktop/DBus",
                    "org.freedesktop.DBus",
                )
                .await
                else {
                    return;
                };
                let Ok(mut stream) = proxy
                    .receive_signal_with_args("NameOwnerChanged", &[(0, UNITY_NAME)])
                    .await
                else {
                    return;
                };
                while let Some(msg) = stream.next().await {
                    // Signature NameOwnerChanged = (sss): name, old, new (rỗng = none).
                    let gained = msg
                        .body()
                        .deserialize::<(String, String, String)>()
                        .ok()
                        .map(|(_, _old, new)| resync_needed(&new))
                        .unwrap_or(false);
                    if gained {
                        let count = tray::unread_total();
                        if emit_update(&conn, count).await.is_err() {
                            return; // bus rớt — publisher tự degrade.
                        }
                    }
                }
            });
        });
    if started.is_err() {
        // Không tài nguyên thread → chấp nhận: badge chỉ mất khi dock restart.
    }
}

#[cfg(not(target_os = "linux"))]
fn spawn_resync_watcher() {}

/// Phát `Update` với properties `{count, count-visible}` — payload giống hệt
/// Telegram (KDE `SmartLauncherBackend`) và Electron 44 `launcher_entry.cc`.
#[cfg(target_os = "linux")]
async fn emit_update(conn: &zbus::Connection, count: i64) -> zbus::Result<()> {
    use zbus::Variant;

    let (count, visible) = badge_state(count);
    let mut props: HashMap<&str, Variant> = HashMap::new();
    props.insert("count", Variant::new(count));
    props.insert("count-visible", Variant::new(visible));
    conn.emit_signal(
        None::<()>,
        object_path(),
        IFACE,
        "Update",
        &(app_uri(), props),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_uri_matches_desktop_id() {
        assert_eq!(app_uri(), "application://zalux-r.desktop");
        // Dash-to-dock strip scheme: `appUri.replace(/(^\w+:|^)\/\//, '')`
        // → key = "zalux-r.desktop" — phải khớp DESKTOP_ID.
        let key = app_uri().replace("application://", "");
        assert_eq!(key, DESKTOP_ID);
    }

    #[test]
    fn object_path_is_apparmor_safe() {
        // Pattern snapd unity7: path suffix chỉ được là chữ số.
        let path = object_path();
        let base = "/com/canonical/unity/launcherentry/";
        assert!(path.starts_with(base));
        let suffix = &path[base.len()..];
        assert!(!suffix.is_empty());
        assert!(suffix.chars().all(|c| c.is_ascii_digit()), "{path}");
    }

    /// Unread total / reset setting: âm và 0 → badge ẩn; dương → hiện.
    #[test]
    fn badge_state_clamps_and_hides_zero() {
        assert_eq!(badge_state(0), (0, false));
        assert_eq!(badge_state(-5), (0, false)); // negative → 0 + ẩn
        assert_eq!(badge_state(1), (1, true));
        assert_eq!(badge_state(42), (42, true));
        assert_eq!(badge_state(i64::MAX), (i64::MAX, true));
    }

    /// No stale count: cùng giá trị → không emit lại; đổi → emit; None (chưa
    /// emit) → luôn emit để dock học state thật ngay cả khi đó là 0.
    #[test]
    fn should_emit_dedupes_and_syncs_initial() {
        assert!(should_emit(None, 0));
        assert!(should_emit(None, 3));
        assert!(should_emit(Some(0), 1));
        assert!(!should_emit(Some(3), 3));
        assert!(!should_emit(Some(0), 0)); // reset về 0 lặp lại → im
        assert!(should_emit(Some(3), 0)); // reset setting/logout → emit clear
    }

    #[test]
    fn resync_only_when_owner_gained() {
        assert!(resync_needed(":1.42"));
        assert!(!resync_needed("")); // owner biến mất = dock tắt
    }

    /// Sống: emit thật qua session bus và nghe lại từ connection khác — chứng
    /// wire format đúng `(sa{sv})` với đúng app_uri/keys mà dock đọc. Rule
    /// chỉ lọc interface+member (mọi sender/path) — đúng cách dash-to-dock
    /// subscribe; Proxy-based receive không dùng được vì match rule kèm
    /// `sender=` destination mà signal không mang destination.
    /// Chạy tay (cần session DBus):
    /// `cargo test dock_badge::emit_update_live -- --ignored --nocapture`
    #[test]
    #[ignore = "cần session DBus thật: cargo test emit_update_live -- --ignored --nocapture"]
    fn emit_update_live_signal_roundtrip() {
        use futures_lite::stream::StreamExt;
        use std::time::Duration;

        // Receiver trước (match rule kịp đăng ký trước khi emit).
        let rx = std::thread::spawn(|| {
            zbus::block_on(async {
                let conn = zbus::Connection::session().await?;
                let rule = zbus::match_rule::MatchRule::builder()
                    .msg_type(zbus::message::Type::Signal)
                    .interface(IFACE)
                    .member("Update")
                    .build()?;
                let mut stream = zbus::MessageStream::for_match_rule(rule, &conn, None).await?;
                let Some(Ok(msg)) = stream.next().await else {
                    return Err(zbus::Error::InputOutput(
                        std::io::Error::other("stream đóng giữa chừng").into(),
                    ));
                };
                let body = msg.body();
                let (uri, props): (String, HashMap<String, zbus::Variant>) = body.deserialize()?;
                let count: i64 = props["count"].downcast_ref::<i64>()?;
                let visible: bool = props["count-visible"].downcast_ref::<bool>()?;
                Ok::<_, zbus::Error>((uri, count, visible))
            })
        });

        std::thread::sleep(Duration::from_millis(300)); // cho match rule vào
        let conn = zbus::block_on(zbus::Connection::session()).expect("session bus");
        zbus::block_on(emit_update(&conn, 7)).expect("emit");

        let (uri, count, visible) = rx.join().expect("receiver sống").expect("nhận được signal");
        assert_eq!(uri, app_uri());
        assert_eq!((count, visible), badge_state(7));
    }
}
