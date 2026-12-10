//! Giao diện Account Switcher Popover & Modal Thêm tài khoản (QR) cho Dalo.
//!
//! Thiết kế phẳng chuẩn Linear / Apple HIG: hairline border 1px, không gradient/glow thừa.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    div, img, px, AnyElement, App, AsyncApp, ElementId, Entity, FontWeight, ImageSource,
    MouseButton, ObjectFit, RenderImage, SharedString,
};

use crate::api;
use crate::app::{accounts, media_cache, social_actions, AppEvent, AppStore};
use crate::i18n::t;
use crate::ui::common::{action_btn, modal_backdrop, modal_header, render_avatar};
use crate::ui::icons::{icon, IconKind};
use crate::ui::theme::palette;

const MAX_ACCOUNTS_UI: usize = 5;

fn decode_qr(store: &Entity<AppStore>, raw: &str, cx: &mut App) -> Option<Arc<RenderImage>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let src = if trimmed.starts_with("data:image/") {
        trimmed.to_string()
    } else {
        format!("data:image/png;base64,{trimmed}")
    };
    let (tx, rx) = tokio::sync::oneshot::channel::<String>();
    if let Some(hit) = media_cache::request_image(src, 0, 0, move |key| {
        let _ = tx.send(key);
    }) {
        return Some(hit);
    }
    let weak = store.downgrade();
    cx.spawn(async move |cx: &mut AsyncApp| {
        if let Ok(key) = rx.await {
            let _ = weak.update(cx, |s, cx| {
                s.media_cache_rev = s.media_cache_rev.wrapping_add(1);
                cx.emit(AppEvent::MediaCacheUpdated(key));
                cx.notify();
            });
        }
    })
    .detach();
    None
}

/// Popover chuyển nhanh nhiều tài khoản thả ngay cạnh Avatar ở góc trên-trái thanh Rail.
pub fn render_account_switcher_overlay(
    store: &Entity<AppStore>,
    cx: &mut App,
) -> Option<AnyElement> {
    let (open, lang, theme_name, my_uid, me_name, me_avatar, saved, switching) = {
        let s = store.read(cx);
        if !s.account_menu_open {
            return None;
        }
        (
            s.account_menu_open,
            s.lang(),
            s.shell_settings.theme.clone(),
            s.my_uid.clone(),
            s.me.name.clone(),
            s.me.avatar.clone(),
            s.saved_accounts.clone(),
            s.switching_account,
        )
    };
    if !open {
        return None;
    }

    let pal = palette(&theme_name);
    let display_me = if me_name.trim().is_empty() {
        if my_uid.is_empty() {
            "Dalo".to_string()
        } else {
            format!("uid {my_uid}")
        }
    } else {
        me_name.clone()
    };

    let st_profile = store.clone();
    let uid_p = my_uid.clone();
    let name_p = display_me.clone();
    let av_p = me_avatar.clone();

    let current_row = div()
        .w_full()
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(9.0))
        .bg(pal.accent_soft)
        .border_1()
        .border_color(pal.mine_border)
        .flex()
        .items_center()
        .gap(px(9.0))
        .child(render_avatar(
            store,
            &me_avatar,
            &display_me,
            32.0,
            false,
            pal,
            cx,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(pal.text)
                        .truncate()
                        .child(display_me),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(pal.accent_fg)
                        .child(t(lang, "Đang sử dụng", "Active account")),
                ),
        )
        .child(
            div()
                .id("acct-open-profile")
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(6.0))
                .bg(pal.surface)
                .border_1()
                .border_color(pal.border)
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(pal.text2)
                .cursor_pointer()
                .hover(move |s| s.bg(pal.surface2))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    st_profile.update(cx, |s, cx| {
                        s.account_menu_open = false;
                        cx.notify();
                    });
                    social_actions::open_person_card(
                        st_profile.clone(),
                        api::GroupMember {
                            uid: uid_p.clone(),
                            name: name_p.clone(),
                            avatar: av_p.clone(),
                            ..Default::default()
                        },
                        cx,
                    );
                })
                .child(t(lang, "Hồ sơ", "Profile")),
        );

    let others: Vec<api::SavedAccount> = saved
        .into_iter()
        .filter(|a| !a.uid.is_empty() && a.uid != my_uid)
        .collect();
    let total_count = 1 + others.len();

    let mut panel = div()
        .id("acct-switcher-panel")
        .absolute()
        .left(px(60.0))
        .top(px(40.0))
        .w(px(276.0))
        .p(px(10.0))
        .rounded(px(12.0))
        .bg(pal.surface)
        .border_1()
        .border_color(pal.border_strong)
        .shadow_lg()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .px(px(4.0))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(pal.muted)
                        .child(t(lang, "Tài khoản", "Accounts")),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(pal.faint)
                        .child(format!("{total_count}/{MAX_ACCOUNTS_UI}")),
                ),
        )
        .child(current_row);

    if !others.is_empty() {
        let mut list = div().flex().flex_col().gap(px(3.0));
        for acct in others {
            let label = if acct.name.trim().is_empty() {
                format!("uid {}", acct.uid)
            } else {
                acct.name.clone()
            };
            let st_sw = store.clone();
            let uid_sw = acct.uid.clone();
            list = list.child(
                div()
                    .id(ElementId::Name(SharedString::from(format!(
                        "acct-switch-{}",
                        acct.uid
                    ))))
                    .w_full()
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(pal.hover_subtle))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        if !switching {
                            accounts::switch_to_account(st_sw.clone(), uid_sw.clone(), cx);
                        }
                    })
                    .child(render_avatar(
                        store,
                        &acct.avatar,
                        &label,
                        28.0,
                        false,
                        pal,
                        cx,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(pal.text)
                            .truncate()
                            .child(label),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(pal.muted)
                            .child(t(lang, "Chuyển", "Switch")),
                    ),
            );
        }
        panel = panel.child(list);
    }

    // Divider
    panel = panel.child(div().w_full().h(px(1.0)).my(px(2.0)).bg(pal.line_soft));

    // Nút + Thêm tài khoản
    if total_count < MAX_ACCOUNTS_UI {
        let st_add = store.clone();
        panel = panel.child(
            div()
                .id("acct-add-btn")
                .w_full()
                .px(px(9.0))
                .py(px(7.0))
                .rounded(px(8.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .cursor_pointer()
                .hover(move |s| s.bg(pal.hover_subtle))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    accounts::open_add_account(st_add.clone(), cx);
                })
                .child(icon(IconKind::UserPlus, 15.0, pal.accent_fg))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(pal.text)
                        .child(t(lang, "Thêm tài khoản", "Add account")),
                ),
        );
    }

    // Nút Đăng xuất tài khoản hiện tại
    let st_out = store.clone();
    panel = panel.child(
        div()
            .id("acct-logout-btn")
            .w_full()
            .px(px(9.0))
            .py(px(7.0))
            .rounded(px(8.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .cursor_pointer()
            .hover(move |s| s.bg(pal.hover_subtle))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                st_out.update(cx, |s, cx| {
                    s.account_menu_open = false;
                    s.logout_confirm = true;
                    cx.notify();
                });
            })
            .child(icon(IconKind::Logout, 15.0, pal.danger))
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(pal.danger)
                    .child(t(lang, "Đăng xuất tài khoản này", "Sign out this account")),
            ),
    );

    let st_bg = store.clone();
    Some(
        div()
            .id("acct-switcher-scrim")
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .right_0()
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                cx.stop_propagation();
                st_bg.update(cx, |s, cx| {
                    s.account_menu_open = false;
                    cx.notify();
                });
            })
            .child(panel)
            .into_any_element(),
    )
}

/// Modal quét QR để thêm tài khoản mới mà không làm rớt phiên đang hoạt động.
pub fn render_add_account_modal(store: &Entity<AppStore>, cx: &mut App) -> Option<AnyElement> {
    let (open, lang, theme_name, qr_raw, qr_busy, qr_name, qr_avatar, qr_msg, qr_err) = {
        let s = store.read(cx);
        if !s.add_account_open {
            return None;
        }
        (
            s.add_account_open,
            s.lang(),
            s.shell_settings.theme.clone(),
            s.qr_image.clone(),
            s.qr_busy,
            s.qr_name.clone(),
            s.qr_avatar.clone(),
            s.qr_msg.clone(),
            s.qr_err,
        )
    };
    if !open {
        return None;
    }

    let pal = palette(&theme_name);
    let qr_img = qr_raw.as_deref().and_then(|r| decode_qr(store, r, cx));

    let st_close = store.clone();
    let st_cancel = store.clone();
    let st_retry = store.clone();

    let qr_box: AnyElement = if !qr_name.is_empty() {
        div()
            .w_full()
            .py(px(18.0))
            .rounded(px(12.0))
            .bg(pal.surface2)
            .border_1()
            .border_color(pal.border)
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.0))
            .child(render_avatar(store, &qr_avatar, &qr_name, 56.0, false, pal, cx))
            .child(
                div()
                    .text_size(px(14.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(pal.text)
                    .child(qr_name),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(pal.muted)
                    .child(t(
                        lang,
                        "Vui lòng bấm Xác nhận đăng nhập trên điện thoại",
                        "Please confirm sign-in on your phone",
                    )),
            )
            .into_any_element()
    } else if let Some(img_arc) = qr_img {
        div()
            .p(px(12.0))
            .rounded(px(12.0))
            .bg(crate::ui::theme::hex(0xffffff))
            .border_1()
            .border_color(pal.border)
            .child(
                img(ImageSource::Render(img_arc))
                    .size(px(210.0))
                    .object_fit(ObjectFit::Contain),
            )
            .into_any_element()
    } else {
        div()
            .size(px(234.0))
            .rounded(px(12.0))
            .bg(pal.surface2)
            .border_1()
            .border_color(pal.border)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(12.5))
            .text_color(pal.muted)
            .child(if qr_busy {
                t(lang, "Đang tạo mã QR…", "Generating QR…")
            } else {
                t(lang, "Chưa có mã QR", "No QR code")
            })
            .into_any_element()
    };

    let card = div()
        .id("add-account-modal-card")
        .w(px(360.0))
        .rounded(px(14.0))
        .bg(pal.surface)
        .border_1()
        .border_color(pal.border_strong)
        .shadow_lg()
        .overflow_hidden()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .flex()
        .flex_col()
        .child(modal_header(
            t(lang, "Thêm tài khoản mới", "Add another account"),
            pal,
            move |_, cx| accounts::cancel_add_account(st_close.clone(), cx),
        ))
        .child(
            div()
                .p(px(18.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(12.0))
                .child(qr_box)
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_center()
                        .text_color(if qr_err { pal.danger } else { pal.muted })
                        .child(qr_msg),
                )
                .child(
                    div()
                        .w_full()
                        .mt(px(4.0))
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(8.0))
                        .child(action_btn(
                            "add-acct-retry",
                            t(lang, "Lấy mã mới", "Refresh QR"),
                            false,
                            false,
                            pal,
                            move |_, cx| accounts::open_add_account(st_retry.clone(), cx),
                        ))
                        .child(action_btn(
                            "add-acct-cancel",
                            t(lang, "Hủy", "Cancel"),
                            false,
                            false,
                            pal,
                            move |_, cx| accounts::cancel_add_account(st_cancel.clone(), cx),
                        )),
                ),
        );

    let st_back = store.clone();
    Some(
        modal_backdrop(
            "add-account-backdrop",
            pal,
            move |_, cx| accounts::cancel_add_account(st_back.clone(), cx),
            card,
        )
        .into_any_element(),
    )
}
