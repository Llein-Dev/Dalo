//! Màn đăng nhập QR.

use dioxus::prelude::*;

use crate::i18n::t;
use crate::ui::common::Logo;
use crate::Ui;

#[component]
pub fn Login(ui: Ui) -> Element {
    let lang = ui.lang();
    let img = ui.qr_image.read().clone();
    let has_qr = img.is_some();
    let busy = *ui.qr_busy.read();
    let scanned_name = ui.qr_name.read().clone();
    let scanned_avatar = ui.qr_avatar.read().clone();
    let msg = ui.qr_msg.read().clone();
    let error = *ui.qr_err.read();

    rsx! {
        div { class: "login",
            div { class: "login-card",
                div { class: "login-brand",
                    Logo { size: 34, class: "logo-img".to_string() }
                    div {
                        h1 { "Zalux" }
                        p { class: "muted small", {t(lang, "Zalo trên Linux · bản gọn nhẹ", "Zalo for Linux · lightweight client")} }
                    }
                }

                div { class: "login-body",
                div { class: "qr-box",
                    if let Some(img) = img {
                        img {
                            class: "qr",
                            src: "data:image/png;base64,{img}",
                            alt: t(lang, "Mã QR đăng nhập Zalo", "Zalo login QR code"),
                        }
                        if !scanned_avatar.is_empty() || !scanned_name.is_empty() {
                            div { class: "qr-scanned",
                                if !scanned_avatar.is_empty() {
                                    img { class: "qr-avatar", src: "{scanned_avatar}" }
                                }
                                span { "{scanned_name}" }
                            }
                        }
                    } else {
                        div { class: "qr-empty",
                            div { class: "qr-spinner" }
                            span {
                                if busy {
                                    {t(lang, "Đang tạo mã QR…", "Generating QR code…")}
                                } else {
                                    {t(lang, "Mã QR sẽ hiện ở đây", "QR code will appear here")}
                                }
                            }
                        }
                    }
                }

                p { class: if error { "login-status error" } else { "login-status" }, "{msg}" }

                div { class: "login-actions",
                    if has_qr {
                        button {
                            class: "btn ghost",
                            disabled: busy,
                            onclick: move |_| crate::cancel_qr(ui),
                            {t(lang, "Huỷ", "Cancel")}
                        }
                    }
                    button {
                        class: "btn primary",
                        disabled: busy,
                        onclick: move |_| crate::start_qr(ui),
                        if busy {
                            span { class: "spin-dot" }
                        }
                        if has_qr {
                            {t(lang, "Lấy mã mới", "New QR code")}
                        } else {
                            {t(lang, "Lấy mã QR", "Get QR code")}
                        }
                    }
                }
                }

                p { class: "login-hint",
                    {t(lang, "Mở Zalo trên điện thoại → biểu tượng quét QR → quét mã này. Nên dùng tài khoản phụ.", "Open Zalo on your phone → QR scanner icon → scan this code. Using a secondary account is recommended.")}
                }
            }
        }
    }
}
