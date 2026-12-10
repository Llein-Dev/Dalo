//! Điều phối kiểm tra, tải và áp dụng bản cập nhật (đã khóa cập nhật từ repo Zalux gốc trong Dalo).

use gpui::{App, Entity};

use crate::app::AppStore;
use crate::i18n::t;
use crate::system::updater::{self, UpdatePhase};

/// Đã vô hiệu hóa kiểm tra cập nhật nền từ repo Zalux gốc (`todo-laterx/zalux-r`).
#[allow(dead_code)]
pub fn start_background_update_check(_store: Entity<AppStore>, _cx: &mut App) {}

/// Kiểm tra bản cập nhật mới — đã khóa tự động tải/ghi đè từ repo Zalux gốc trong bản Dalo.
pub fn check_for_updates_now(store: Entity<AppStore>, manual: bool, cx: &mut App) {
    if !manual {
        return;
    }
    store.update(cx, |s, cx| {
        let lang = s.lang();
        s.update_state.last_checked_hm = Some(updater::now_hhmm());
        s.update_state.phase = UpdatePhase::UpToDate;
        s.show_toast(
            t(
                lang,
                "Dalo đã khóa tự cập nhật từ repo Zalux gốc để bảo vệ bản cài đặt của bạn.",
                "Dalo disabled upstream Zalux auto-updates to protect your installation.",
            ),
            false,
            cx,
        );
        cx.notify();
    });
}

/// Đã khóa tải nhị phân từ repo Zalux gốc trong bản Dalo.
pub fn start_download_update(store: Entity<AppStore>, cx: &mut App) {
    store.update(cx, |s, cx| {
        let lang = s.lang();
        s.update_state.phase = UpdatePhase::UpToDate;
        s.show_toast(
            t(
                lang,
                "Đã chặn tải nhị phân từ repo Zalux gốc.",
                "Blocked binary download from upstream Zalux repo.",
            ),
            true,
            cx,
        );
        cx.notify();
    });
}

/// Đã khóa tự ghi đè tệp thực thi từ repo Zalux gốc trong bản Dalo.
pub fn apply_staged_update_and_restart(store: Entity<AppStore>, cx: &mut App) {
    store.update(cx, |s, cx| {
        let lang = s.lang();
        s.update_state.phase = UpdatePhase::UpToDate;
        s.show_toast(
            t(
                lang,
                "Đã chặn ghi đè ứng dụng từ repo Zalux gốc.",
                "Blocked binary overwrite from upstream Zalux repo.",
            ),
            true,
            cx,
        );
        cx.notify();
    });
}
