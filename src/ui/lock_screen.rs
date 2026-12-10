//! Màn hình Khóa ứng dụng có mật khẩu (`Ctrl+L`) & Hộp thoại thiết lập mật khẩu khóa.
//!
//! Xác thực mật khẩu bằng Argon2id hoàn toàn trên luồng nền (`spawn_bg`) để không chặn UI GPUI.

use gpui::prelude::*;
use gpui::{
    div, img, px, AnyElement, AsyncApp, Context, Entity, FontWeight, ImageSource, MouseButton,
    ObjectFit, Render, Subscription, Window,
};
use gpui_component::input::{Input, InputEvent, InputState};

use crate::api;
use crate::app::{media_cache, spawn_bg, AppStore};
use crate::i18n::t;
use crate::ui::common::{action_btn, modal_backdrop, modal_header};
use crate::ui::icons::{icon, IconKind};
use crate::ui::theme::palette;

pub struct AppLockView {
    store: Entity<AppStore>,
    pass_input: Entity<InputState>,
    busy: bool,
    error_msg: String,
    _subs: Vec<Subscription>,
}

impl AppLockView {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let pass_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Nhập mật khẩu khóa…")
                .masked(true)
        });
        let s1 = cx.subscribe_in(&pass_input, window, |this, _, ev: &InputEvent, window, cx| {
            match ev {
                InputEvent::PressEnter { .. } => this.submit(window, cx),
                InputEvent::Change => {
                    if !this.error_msg.is_empty() {
                        this.error_msg.clear();
                        cx.notify();
                    }
                }
                _ => {}
            }
        });
        let s2 = cx.observe(&store, |this, _, cx| {
            let locked = this.store.read(cx).app_locked;
            let setup = this.store.read(cx).app_lock_setup_open;
            if !locked && !setup && !this.error_msg.is_empty() {
                this.error_msg.clear();
            }
            cx.notify();
        });
        Self {
            store,
            pass_input,
            busy: false,
            error_msg: String::new(),
            _subs: vec![s1, s2],
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let (locked, setup, lang) = {
            let s = self.store.read(cx);
            (s.app_locked, s.app_lock_setup_open, s.lang())
        };
        let password = self.pass_input.read(cx).value().to_string();
        if password.trim().is_empty() {
            self.error_msg = t(lang, "Vui lòng nhập mật khẩu", "Please enter a password").into();
            cx.notify();
            return;
        }

        self.busy = true;
        self.error_msg.clear();
        cx.notify();

        let store = self.store.clone();
        let pass_input = self.pass_input.clone();

        if locked {
            cx.spawn_in(window, async move |this, cx| {
                let ok = spawn_bg(api::verify_app_lock_password(password))
                    .await
                    .unwrap_or(false);
                let _ = this.update_in(cx, |this, window, cx| {
                    this.busy = false;
                    if ok {
                        this.error_msg.clear();
                        pass_input.update(cx, |inp, cx| inp.set_value("", window, cx));
                        store.update(cx, |s, cx| {
                            s.app_locked = false;
                            cx.notify();
                        });
                    } else {
                        this.error_msg =
                            t(lang, "Mật khẩu không đúng", "Incorrect password").into();
                        pass_input.update(cx, |inp, cx| inp.set_value("", window, cx));
                        cx.notify();
                    }
                });
            })
            .detach();
        } else if setup {
            cx.spawn_in(window, async move |this, cx| {
                let res = spawn_bg(api::set_app_lock_password(password))
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r);
                let _ = this.update_in(cx, |this, window, cx| {
                    this.busy = false;
                    match res {
                        Ok(()) => {
                            this.error_msg.clear();
                            pass_input.update(cx, |inp, cx| inp.set_value("", window, cx));
                            store.update(cx, |s, cx| {
                                s.app_lock_setup_open = false;
                                s.app_locked = true;
                                s.show_toast(
                                    t(lang, "Đã đặt mật khẩu và khóa màn hình", "Lock password set"),
                                    false,
                                    cx,
                                );
                            });
                        }
                        Err(err) => {
                            this.error_msg = err;
                            cx.notify();
                        }
                    }
                });
            })
            .detach();
        }
    }
}

impl Render for AppLockView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (locked, setup, lang, theme_name, me_name) = {
            let s = self.store.read(cx);
            (
                s.app_locked,
                s.app_lock_setup_open,
                s.lang(),
                s.shell_settings.theme.clone(),
                s.me.name.trim().to_string(),
            )
        };
        if !locked && !setup {
            return div().into_any_element();
        }

        let pal = palette(&theme_name);
        let logo_el: AnyElement = if let Some(logo) = media_cache::zalux_logo() {
            div()
                .size(px(48.0))
                .rounded(px(12.0))
                .overflow_hidden()
                .border_1()
                .border_color(pal.border)
                .child(
                    img(ImageSource::Render(logo))
                        .size(px(48.0))
                        .rounded(px(12.0))
                        .object_fit(ObjectFit::Cover),
                )
                .into_any_element()
        } else {
            div()
                .size(px(48.0))
                .rounded(px(12.0))
                .bg(pal.accent)
                .flex()
                .items_center()
                .justify_center()
                .child(icon(IconKind::Lock, 22.0, pal.accent_ink))
                .into_any_element()
        };

        if locked {
            let card = div()
                .id("app-lock-card")
                .w(px(340.0))
                .p(px(24.0))
                .rounded(px(14.0))
                .bg(pal.surface)
                .border_1()
                .border_color(pal.border_strong)
                .flex()
                .flex_col()
                .items_center()
                .gap(px(12.0))
                .child(logo_el)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(3.0))
                        .child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(pal.text)
                                .child(t(lang, "Dalo đang khóa", "Dalo is locked")),
                        )
                        .when(!me_name.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(pal.muted)
                                    .child(me_name),
                            )
                        }),
                )
                .child(div().w_full().mt(px(4.0)).child(Input::new(&self.pass_input)))
                .when(!self.error_msg.is_empty(), |d| {
                    d.child(
                        div()
                            .w_full()
                            .text_size(px(12.0))
                            .text_color(pal.danger)
                            .child(self.error_msg.clone()),
                    )
                })
                .child(
                    div()
                        .id("app-lock-unlock-btn")
                        .w_full()
                        .py(px(9.0))
                        .rounded(px(9.0))
                        .bg(pal.accent)
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(6.0))
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(pal.accent_ink)
                        .cursor_pointer()
                        .hover(move |s| s.bg(pal.accent2))
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.submit(window, cx);
                        }))
                        .child(icon(IconKind::Unlock, 14.0, pal.accent_ink))
                        .child(if self.busy {
                            t(lang, "Đang kiểm tra…", "Verifying…")
                        } else {
                            t(lang, "Mở khóa", "Unlock")
                        }),
                );

            return div()
                .id("app-lock-overlay")
                .absolute()
                .top(px(34.0))
                .bottom_0()
                .left_0()
                .right_0()
                .bg(pal.bg)
                .occlude()
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .flex()
                .items_center()
                .justify_center()
                .child(card)
                .into_any_element();
        }

        // Chế độ thiết lập mật khẩu khóa (`app_lock_setup_open == true`)
        let has_existing = api::has_app_lock_password();
        let st_close = self.store.clone();
        let st_cancel = self.store.clone();
        let st_clear = self.store.clone();
        let st_back = self.store.clone();

        let card = div()
            .id("app-lock-setup-card")
            .w(px(370.0))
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
                t(lang, "Mật khẩu khóa màn hình (Ctrl+L)", "Screen lock password (Ctrl+L)"),
                pal,
                move |_, cx| {
                    st_close.update(cx, |s, cx| {
                        s.app_lock_setup_open = false;
                        cx.notify();
                    });
                },
            ))
            .child(
                div()
                    .p(px(18.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(pal.muted)
                            .child(t(
                                lang,
                                "Đặt mật khẩu (tối thiểu 4 ký tự). Mật khẩu được băm Argon2id và lưu cục bộ trong SQLCipher.",
                                "Set a password (min 4 characters). Hashed with Argon2id and stored locally.",
                            )),
                    )
                    .child(Input::new(&self.pass_input))
                    .when(!self.error_msg.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(12.0))
                                .text_color(pal.danger)
                                .child(self.error_msg.clone()),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .mt(px(4.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(if has_existing {
                                action_btn(
                                    "app-lock-clear",
                                    t(lang, "Tắt khóa", "Remove lock"),
                                    false,
                                    true,
                                    pal,
                                    move |_, cx| {
                                        api::clear_app_lock_password();
                                        st_clear.update(cx, |s, cx| {
                                            s.app_lock_setup_open = false;
                                            s.show_toast(
                                                t(lang, "Đã tắt mật khẩu khóa", "Lock password removed"),
                                                false,
                                                cx,
                                            );
                                        });
                                    },
                                )
                            } else {
                                div().into_any_element()
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(action_btn(
                                        "app-lock-cancel",
                                        t(lang, "Hủy", "Cancel"),
                                        false,
                                        false,
                                        pal,
                                        move |_, cx| {
                                            st_cancel.update(cx, |s, cx| {
                                                s.app_lock_setup_open = false;
                                                cx.notify();
                                            });
                                        },
                                    ))
                                    .child(
                                        div()
                                            .id("app-lock-save-btn")
                                            .px(px(12.0))
                                            .py(px(6.0))
                                            .rounded(px(8.0))
                                            .bg(pal.accent)
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(pal.accent_ink)
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(pal.accent2))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.submit(window, cx);
                                            }))
                                            .child(t(lang, "Lưu & Khóa ngay", "Save & Lock")),
                                    ),
                            ),
                    ),
            );

        modal_backdrop(
            "app-lock-setup-backdrop",
            pal,
            move |_, cx| {
                st_back.update(cx, |s, cx| {
                    s.app_lock_setup_open = false;
                    cx.notify();
                });
            },
            card,
        )
    }
}

/// Kích hoạt `Ctrl+L`: nếu đã có mật khẩu thì khóa ngay; nếu chưa thì mở hộp thoại đặt mật khẩu.
pub fn trigger_app_lock(store: Entity<AppStore>, cx: &mut gpui::App) {
    let logged_in = store.read(cx).logged_in;
    if !logged_in {
        return;
    }
    cx.spawn(async move |cx: &mut AsyncApp| {
        let has_pw = spawn_bg(async {
            tokio::task::spawn_blocking(api::has_app_lock_password)
                .await
                .unwrap_or(false)
        })
        .await
        .unwrap_or(false);

        cx.update(|cx| {
            store.update(cx, |s, cx| {
                if has_pw {
                    s.app_locked = true;
                    s.app_lock_setup_open = false;
                    s.account_menu_open = false;
                } else {
                    s.app_lock_setup_open = true;
                }
                cx.notify();
            });
        });
    })
    .detach();
}
