//! Quản lý chuyển đổi nhiều tài khoản mượt mà (Multi-Account Switcher).
//!
//! Toàn bộ I/O giải mã phiên và chuyển đổi 3 kết nối SQLCipher chạy nền trên Tokio (`spawn_bg`).
//! Luồng UI chỉ dọn cache tĩnh, reset state tài khoản cũ, và hydrate tức thì lịch sử từ DB mới.

use gpui::{App, AsyncApp, Entity};

use crate::api;
use crate::app::chat_actions::{load_me, load_threads_async};
use crate::app::events::clear_all_static_ui_caches;
use crate::app::{spawn_bg, AppStore};
use crate::i18n::{t, Lang};
use crate::system;

/// Làm mới danh sách tài khoản đã lưu từ `accounts.json` vào `AppStore`.
pub fn refresh_saved_accounts(store: &Entity<AppStore>, cx: &mut App) {
    let accounts = api::list_accounts();
    store.update(cx, |s, cx| {
        s.saved_accounts = accounts;
        cx.notify();
    });
}

/// Chuyển tức thì sang một tài khoản đã đăng nhập mà không cần quét QR lại.
pub fn switch_to_account(store: Entity<AppStore>, target_uid: String, cx: &mut App) {
    let (lang, cur_uid, in_call, busy) = {
        let s = store.read(cx);
        (
            s.lang(),
            s.my_uid.clone(),
            s.call_state.is_some() || s.group_call.is_some(),
            s.switching_account,
        )
    };
    if busy || target_uid.trim().is_empty() {
        return;
    }
    if target_uid == cur_uid {
        store.update(cx, |s, cx| {
            s.account_menu_open = false;
            cx.notify();
        });
        return;
    }
    if in_call {
        store.update(cx, |s, cx| {
            s.account_menu_open = false;
            s.show_toast(
                t(
                    lang,
                    "Vui lòng kết thúc cuộc gọi trước khi chuyển tài khoản",
                    "Please end the current call before switching accounts",
                ),
                true,
                cx,
            );
        });
        return;
    }

    let target_name = store
        .read(cx)
        .saved_accounts
        .iter()
        .find(|a| a.uid == target_uid)
        .map(|a| a.name.clone())
        .unwrap_or_default();
    let target_avatar = store
        .read(cx)
        .saved_accounts
        .iter()
        .find(|a| a.uid == target_uid)
        .map(|a| a.avatar.clone())
        .unwrap_or_default();

    store.update(cx, |s, cx| {
        s.account_menu_open = false;
        s.add_account_open = false;
        s.switching_account = true;
        s.show_toast(
            t(lang, "Đang chuyển tài khoản…", "Switching account…"),
            false,
            cx,
        );
    });

    let uid_bg = target_uid.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let res = spawn_bg(async move { api::switch_account(&uid_bg).await })
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r);

        match res {
            Ok(_) => {
                // Hydrate tức thì danh sách hội thoại từ SQLCipher mới ngay trên blocking pool.
                let cached_threads = spawn_bg(api::threads_local_instant_async())
                    .await
                    .unwrap_or_default();

                let saved_packs = api::saved_packs();
                let sticker_recent = api::recent_stickers();
                let saved_accounts = api::list_accounts();
                let new_gen = api::current_session_gen();

                cx.update(|cx| {
                    system::sound::stop_ringtone_loop();
                    system::notification::close_incoming_call_notification();
                    clear_all_static_ui_caches();

                    store.update(cx, |s, cx| {
                        s.reset_account_session_state();
                        s.session_gen = new_gen;
                        s.logged_in = true;
                        s.my_uid = target_uid.clone();
                        s.account = format!("uid {target_uid}");
                        s.me = api::MeProfile {
                            uid: target_uid.clone(),
                            name: target_name.clone(),
                            avatar: target_avatar.clone(),
                            ..Default::default()
                        };
                        s.saved_packs = saved_packs;
                        s.sticker_recent = sticker_recent;
                        s.saved_accounts = saved_accounts;
                        s.threads = cached_threads;
                        s.rail_tab = 0;
                        s.side_tab = 0;
                        s.switching_account = false;
                        s.account_menu_open = false;
                        s.add_account_open = false;
                        let msg = if lang == Lang::Vi {
                            if target_name.is_empty() {
                                "Đã chuyển tài khoản".to_string()
                            } else {
                                format!("Đã chuyển sang {target_name}")
                            }
                        } else if target_name.is_empty() {
                            "Account switched".to_string()
                        } else {
                            format!("Switched to {target_name}")
                        };
                        s.show_toast(msg, false, cx);
                    });

                    load_me(store.clone(), cx);
                });

                load_threads_async(store.clone(), cx).await;
            }
            Err(err) => {
                cx.update(|cx| {
                    store.update(cx, |s, cx| {
                        s.switching_account = false;
                        s.show_toast(
                            format!(
                                "{}: {err}",
                                t(lang, "Chuyển tài khoản thất bại", "Switch account failed")
                            ),
                            true,
                            cx,
                        );
                    });
                });
            }
        }
    })
    .detach();
}

/// Mở modal quét QR thêm tài khoản mới (không làm rớt phiên đang dùng).
pub fn open_add_account(store: Entity<AppStore>, cx: &mut App) {
    let lang = store.read(cx).lang();
    store.update(cx, |s, cx| {
        s.account_menu_open = false;
        s.add_account_open = true;
        s.qr_image = None;
        s.qr_name.clear();
        s.qr_avatar.clear();
        s.qr_err = false;
        s.qr_busy = true;
        s.qr_msg = t(lang, "Đang tạo mã QR…", "Generating QR code…").to_string();
        cx.notify();
    });

    cx.spawn(async move |cx: &mut AsyncApp| {
        let res = spawn_bg(api::start_add_account_qr())
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r);

        cx.update(|cx| {
            store.update(cx, |s, cx| {
                s.qr_busy = false;
                if !s.add_account_open {
                    return;
                }
                match res {
                    Ok(v) => {
                        if let Some(img) = v
                            .get("qr_image")
                            .or_else(|| v.get("image"))
                            .and_then(|x| x.as_str())
                        {
                            s.qr_image = Some(img.to_string());
                        }
                        s.qr_msg = t(
                            lang,
                            "Mở Zalo trên điện thoại và quét mã QR để thêm tài khoản",
                            "Open Zalo on your phone and scan the QR code to add account",
                        )
                        .to_string();
                        s.qr_err = false;
                    }
                    Err(err) => {
                        s.qr_msg = err;
                        s.qr_err = true;
                    }
                }
                cx.notify();
            });
        });
    })
    .detach();
}

/// Đóng modal thêm tài khoản và hủy vòng poll QR (phiên hiện tại vẫn giữ nguyên).
pub fn cancel_add_account(store: Entity<AppStore>, cx: &mut App) {
    store.update(cx, |s, cx| {
        s.add_account_open = false;
        s.qr_image = None;
        s.qr_busy = false;
        s.qr_msg.clear();
        s.qr_err = false;
        s.qr_name.clear();
        s.qr_avatar.clear();
        cx.notify();
    });
    spawn_bg(async {
        let _ = api::qr_cancel().await;
    });
}
