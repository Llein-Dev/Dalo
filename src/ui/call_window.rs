//! Cửa sổ nổi tách riêng cho cuộc gọi đến (1-1 & nhóm) khi cửa sổ chat chính đang ở nền /
//! phía sau ứng dụng khác — ưu tiên hiện đè lên trên mà KHÔNG kéo toàn bộ khung chat chính lên.
//!
//! Kiến trúc đa nền tảng:
//! - **Linux (Wayland KDE/Sway/Hyprland & X11/XWayland)**: dựng **cửa sổ GTK3 native** trực tiếp
//!   (không dùng WebKitGTK phụ để tránh lỗi DMA-BUF chỉ vẽ nền xanh trống trên Wayland layer-shell).
//!   Tự động `dlopen("libgtk-layer-shell.so.0")` đặt lớp `OVERLAY` neo góc trên-phải trên Wayland,
//!   fallback `set_keep_above(true)` + `stick()` góc trên-phải trên X11/XWayland.
//! - **Windows / macOS**: cửa sổ Dioxus độc lập `with_always_on_top(true)` + `with_decorations(false)`.

#[cfg(not(target_os = "linux"))]
use std::sync::{Mutex, OnceLock};

#[cfg(not(target_os = "linux"))]
use dioxus::desktop::tao::window::WindowId;
#[cfg(not(target_os = "linux"))]
use dioxus::prelude::*;
use serde_json::json;
#[cfg(not(target_os = "linux"))]
use tokio::sync::watch;

#[cfg(not(target_os = "linux"))]
use crate::ui::common::{Avatar, Icon};

#[derive(Clone, Debug, PartialEq)]
pub struct IncomingPopupState {
    pub call_id: String,
    pub peer_uid: String,
    pub name: String,
    pub avatar: String,
    pub video: bool,
    pub is_group: bool,
    pub quick_replies: Vec<String>,
}

fn dispatch_action(payload: serde_json::Value) {
    let _ = crate::api::events_tx().send(("system-event".to_string(), payload));
}

// ===========================================================================
// LINUX: Native GTK3 floating card (Wayland gtk-layer-shell + X11 fallback)
// ===========================================================================

#[cfg(target_os = "linux")]
mod linux_native {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::Once;

    use gtk::gdk_pixbuf::prelude::PixbufLoaderExt;
    use gtk::prelude::*;

    use crate::i18n::tr;

    thread_local! {
        static GTK_WIN: RefCell<Option<(String, gtk::Window)>> = const { RefCell::new(None) };
    }

    static CSS_INSTALLED: Once = Once::new();

    const GTK_CALL_CSS: &str = r#"
window.zalux-call-win,
window.zalux-call-win.background {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
    color: #f4f8ff;
}
.zalux-call-card {
    background-image: linear-gradient(162deg, #142648 0%, #0c162b 58%, #080f1d 100%);
    border: 1px solid rgba(118, 184, 255, 0.36);
    border-radius: 20px;
    box-shadow: none;
    margin: 0;
    padding: 16px 20px 18px 20px;
}
.zalux-call-badge {
    background-color: rgba(255, 255, 255, 0.08);
    border: 1px solid rgba(255, 255, 255, 0.12);
    border-radius: 999px;
    padding: 4px 11px;
    font-size: 11px;
    font-weight: 600;
    color: #cfe4ff;
}
button.zalux-call-close {
    background-image: none;
    background-color: rgba(255, 255, 255, 0.07);
    color: #cfe0f5;
    border: 1px solid rgba(255, 255, 255, 0.10);
    box-shadow: none;
    border-radius: 999px;
    min-width: 28px;
    min-height: 28px;
    padding: 0;
}
button.zalux-call-close:hover {
    background-color: rgba(255, 255, 255, 0.18);
    color: #ffffff;
}
.zalux-call-name {
    color: #ffffff;
    font-size: 17px;
    font-weight: 700;
}
.zalux-call-sub {
    color: #8eb7eb;
    font-size: 12.5px;
}
button.zalux-circle-accept {
    background-image: linear-gradient(180deg, #2ee070 0%, #15a34a 100%);
    color: #ffffff;
    border: none;
    box-shadow: 0 6px 18px rgba(22, 163, 74, 0.42);
    border-radius: 999px;
    min-width: 54px;
    min-height: 54px;
    padding: 0;
}
button.zalux-circle-accept:hover {
    background-image: linear-gradient(180deg, #3df080 0%, #19b854 100%);
}
button.zalux-circle-decline {
    background-image: linear-gradient(180deg, #ff5663 0%, #d92234 100%);
    color: #ffffff;
    border: none;
    box-shadow: 0 6px 18px rgba(217, 34, 52, 0.40);
    border-radius: 999px;
    min-width: 54px;
    min-height: 54px;
    padding: 0;
}
button.zalux-circle-decline:hover {
    background-image: linear-gradient(180deg, #ff6e7a 0%, #eb3042 100%);
}
button.zalux-circle-soft {
    background-image: none;
    background-color: rgba(255, 255, 255, 0.11);
    color: #eef5ff;
    border: 1px solid rgba(255, 255, 255, 0.16);
    box-shadow: none;
    border-radius: 999px;
    min-width: 50px;
    min-height: 50px;
    padding: 0;
}
button.zalux-circle-soft:hover {
    background-color: rgba(255, 255, 255, 0.22);
}
.zalux-ctrl-lbl {
    color: #b7d2f2;
    font-size: 11px;
    font-weight: 500;
}
.zalux-qr-popover,
popover.zalux-qr-popover {
    background-color: #0e192f;
    background-image: none;
    border: 1px solid rgba(118, 184, 255, 0.30);
    border-radius: 14px;
    padding: 8px;
}
.zalux-qr-box {
    background-color: transparent;
    border: none;
    padding: 2px;
}
.zalux-qr-hint {
    color: #8eb7eb;
    font-size: 10.5px;
    font-weight: 600;
    padding: 0 4px 2px 4px;
}
button.zalux-qr-btn {
    background-image: none;
    background-color: rgba(255, 255, 255, 0.05);
    color: #e6f0ff;
    border: 1px solid rgba(255, 255, 255, 0.08);
    box-shadow: none;
    border-radius: 10px;
    padding: 7px 11px;
    font-size: 12px;
}
button.zalux-qr-btn:hover {
    background-color: rgba(58, 146, 255, 0.24);
    border-color: rgba(96, 175, 255, 0.45);
    color: #ffffff;
}
"#;

    fn ensure_css() {
        CSS_INSTALLED.call_once(|| {
            if let Some(screen) = gtk::gdk::Screen::default() {
                let provider = gtk::CssProvider::new();
                if provider.load_from_data(GTK_CALL_CSS.as_bytes()).is_ok() {
                    gtk::StyleContext::add_provider_for_screen(
                        &screen,
                        &provider,
                        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                    );
                }
            }
        });
    }

    fn initials_of(name: &str) -> String {
        let mut chars = String::new();
        for w in name.split_whitespace().take(2) {
            if let Some(ch) = w.chars().next() {
                chars.extend(ch.to_uppercase());
            }
        }
        if chars.is_empty() {
            "Z".to_string()
        } else {
            chars
        }
    }

    /// Tạo `gtk::Image` từ đúng SVG path đồng bộ với bộ `Icon` nội bộ của Zalux-r (`src/ui/common.rs`).
    fn svg_icon_widget(kind: &str, size: i32, color: &str) -> Option<gtk::Image> {
        let svg = match kind {
            "phone" => format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 24 24" fill="none" stroke="{color}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M22 16.92v3a2 2 0 0 1-2.18 2 19.79 19.79 0 0 1-8.63-3.07 19.5 19.5 0 0 1-6-6A19.79 19.79 0 0 1 2.08 4.18 2 2 0 0 1 4.06 2h3a2 2 0 0 1 2 1.72c.13.96.36 1.9.7 2.81a2 2 0 0 1-.45 2.11L8 10a16 16 0 0 0 6 6l1.36-1.31a2 2 0 0 1 2.11-.45c.91.34 1.85.57 2.81.7A2 2 0 0 1 22 16.92z"/></svg>"#
            ),
            "video" => format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 24 24" fill="none" stroke="{color}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="6" width="14" height="12" rx="2"/><path d="M22 8l-6 4 6 4V8z"/></svg>"#
            ),
            "video-off" => format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 24 24" fill="none" stroke="{color}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10.66 6H14a2 2 0 0 1 2 2v2.34l1 1L22 8v8"/><path d="M16 16a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h2"/><line x1="2" y1="2" x2="22" y2="22"/></svg>"#
            ),
            "phone-off" => format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 24 24" fill="{color}"><path d="M12 9c-3.9 0-7.43 1.44-10.14 3.81-.38.33-.42.9-.08 1.28l2.14 2.4c.31.35.84.4 1.21.12.88-.67 1.86-1.2 2.91-1.57.42-.15.7-.54.7-.99V11.6c1.05-.35 2.17-.54 3.26-.54s2.21.19 3.26.54v2.45c0 .45.28.84.7.99 1.05.37 2.03.9 2.91 1.57.37.28.9.23 1.21-.12l2.14-2.4c.34-.38.3-.95-.08-1.28C19.43 10.44 15.9 9 12 9z"/></svg>"#
            ),
            "close" => format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 24 24" fill="none" stroke="{color}" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/></svg>"#
            ),
            _ => return None,
        };
        let loader = gtk::gdk_pixbuf::PixbufLoader::with_type("svg").ok()?;
        loader.set_size(size, size);
        loader.write(svg.as_bytes()).ok()?;
        loader.close().ok()?;
        let pb = loader.pixbuf()?;
        let img = gtk::Image::from_pixbuf(Some(&pb));
        img.set_halign(gtk::Align::Center);
        img.set_valign(gtk::Align::Center);
        Some(img)
    }

    fn icon_button(kind: &str, size: i32, color: &str, fallback_lbl: &str) -> gtk::Button {
        let btn = gtk::Button::new();
        if let Some(img) = svg_icon_widget(kind, size, color) {
            btn.set_image(Some(&img));
            btn.set_always_show_image(true);
        } else {
            btn.set_label(fallback_lbl);
        }
        btn
    }

    pub fn is_open() -> bool {
        GTK_WIN.with(|cell| cell.borrow().is_some())
    }

    pub fn close() {
        GTK_WIN.with(|cell| {
            if let Some((_, win)) = cell.borrow_mut().take() {
                win.close();
            }
        });
    }

    pub fn show(info: IncomingPopupState) {
        ensure_css();

        // Nếu cùng `call_id` đang mở thì chỉ đưa lên trước, không tạo trùng cửa sổ.
        let already_same = GTK_WIN.with(|cell| {
            if let Some((cid, win)) = cell.borrow().as_ref() {
                if cid == &info.call_id {
                    let now_ts = gtk::gdk::ffi::GDK_CURRENT_TIME as u32;
                    win.deiconify();
                    win.set_keep_above(true);
                    win.stick();
                    win.present_with_time(now_ts);
                    win.present();
                    return true;
                }
            }
            false
        });
        if already_same {
            return;
        }
        close();

        let win = gtk::Window::new(gtk::WindowType::Toplevel);
        win.set_title(tr("Zalux — Cuộc gọi đến", "Zalux — Incoming call"));
        win.set_decorated(false);
        win.set_resizable(false);
        win.set_keep_above(true);
        win.stick();
        win.set_urgency_hint(true);
        win.set_type_hint(gtk::gdk::WindowTypeHint::Dialog);
        win.set_default_size(348, -1);
        win.style_context().add_class("zalux-call-win");

        // Bật kênh alpha RGBA cho cửa sổ GTK3 để 4 góc bo tròn hoàn toàn trong suốt (0 viền vuông trắng).
        win.set_app_paintable(true);
        if let Some(screen) = gtk::prelude::GtkWindowExt::screen(&win).or_else(gtk::gdk::Screen::default) {
            if let Some(visual) = screen.rgba_visual() {
                win.set_visual(Some(&visual));
            }
        }
        win.connect_draw(|_, cr| {
            cr.set_operator(gtk::cairo::Operator::Source);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
            let _ = cr.paint();
            cr.set_operator(gtk::cairo::Operator::Over);
            gtk::glib::Propagation::Proceed
        });

        let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some()
            && std::env::var("GDK_BACKEND").ok().as_deref() != Some("x11");
        let layer_ok = if is_wayland {
            unsafe { try_enable_gtk_layer_shell(&win) }
        } else {
            false
        };
        if layer_ok {
            dioxus::logger::tracing::info!(
                "[call-win] mở thẻ cuộc gọi GTK3 native trên gtk-layer-shell OVERLAY"
            );
        }

        let card = gtk::Box::new(gtk::Orientation::Vertical, 14);
        card.style_context().add_class("zalux-call-card");
        card.set_size_request(320, -1);

        // --- Header: badge loại cuộc gọi + nút đóng nhanh ---
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let badge_text = if info.is_group {
            if info.video {
                tr("Cuộc gọi video nhóm", "Group video call")
            } else {
                tr("Cuộc gọi nhóm đến", "Incoming group call")
            }
        } else if info.video {
            tr("Cuộc gọi video đến", "Incoming video call")
        } else {
            tr("Cuộc gọi thoại đến", "Incoming voice call")
        };
        let badge = gtk::Label::new(Some(badge_text));
        badge.style_context().add_class("zalux-call-badge");
        badge.set_halign(gtk::Align::Start);
        top.pack_start(&badge, false, false, 0);

        let close_btn = icon_button("close", 13, "#cfe0f5", "✕");
        close_btn.style_context().add_class("zalux-call-close");
        close_btn.set_tooltip_text(Some(tr("Từ chối cuộc gọi", "Decline call")));
        {
            let cid = info.call_id.clone();
            let is_group = info.is_group;
            close_btn.connect_clicked(move |_| {
                close();
                dispatch_action(json!({
                    "action": if is_group { "group-call-decline" } else { "call-decline" },
                    "call_id": cid,
                }));
            });
        }
        top.pack_end(&close_btn, false, false, 0);
        card.pack_start(&top, false, false, 0);

        // --- Thân thẻ căn giữa với avatar tròn toán học vẽ bằng Cairo (ảnh thật + halo mềm, không lẹm vuông) ---
        let center_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
        center_box.set_halign(gtk::Align::Center);
        center_box.set_margin_top(2);
        center_box.set_margin_bottom(2);

        let av_pixbuf: Rc<RefCell<Option<gtk::gdk_pixbuf::Pixbuf>>> = Rc::new(RefCell::new(None));
        let av_area = gtk::DrawingArea::new();
        av_area.set_size_request(96, 96);
        av_area.set_halign(gtk::Align::Center);
        av_area.set_valign(gtk::Align::Center);
        {
            let pb_ref = av_pixbuf.clone();
            let initials = initials_of(&info.name);
            av_area.connect_draw(move |area, cr| {
                let alloc = area.allocation();
                let w = alloc.width() as f64;
                let h = alloc.height() as f64;
                let cx = w / 2.0;
                let cy = h / 2.0;
                let r = 38.0;
                let tau = 2.0 * std::f64::consts::PI;

                // Vòng halo dịu quanh avatar
                cr.arc(cx, cy, r + 8.0, 0.0, tau);
                cr.set_source_rgba(0.18, 0.56, 1.0, 0.14);
                let _ = cr.fill();

                cr.arc(cx, cy, r + 4.0, 0.0, tau);
                cr.set_source_rgba(0.24, 0.62, 1.0, 0.24);
                let _ = cr.fill();

                // Cắt hình tròn chuẩn toán học rồi vẽ ảnh thật (cover) hoặc gradient + chữ cái đầu
                let _ = cr.save();
                cr.arc(cx, cy, r, 0.0, tau);
                cr.clip();

                if let Some(pb) = pb_ref.borrow().as_ref() {
                    let iw = pb.width() as f64;
                    let ih = pb.height() as f64;
                    if iw > 0.0 && ih > 0.0 {
                        let d = r * 2.0;
                        let scale = (d / iw).max(d / ih);
                        let dw = iw * scale;
                        let dh = ih * scale;
                        let dx = cx - dw / 2.0;
                        let dy = cy - dh / 2.0;
                        cr.translate(dx, dy);
                        cr.scale(scale, scale);
                        gtk::prelude::GdkContextExt::set_source_pixbuf(cr, pb, 0.0, 0.0);
                        let _ = cr.paint();
                    }
                } else {
                    let grad = gtk::cairo::LinearGradient::new(cx - r, cy - r, cx + r, cy + r);
                    grad.add_color_stop_rgb(0.0, 0.22, 0.57, 1.0);
                    grad.add_color_stop_rgb(1.0, 0.09, 0.34, 0.80);
                    let _ = cr.set_source(&grad);
                    cr.rectangle(cx - r, cy - r, r * 2.0, r * 2.0);
                    let _ = cr.fill();

                    cr.select_font_face("Sans", gtk::cairo::FontSlant::Normal, gtk::cairo::FontWeight::Bold);
                    cr.set_font_size(26.0);
                    if let Ok(ext) = cr.text_extents(&initials) {
                        cr.set_source_rgba(1.0, 1.0, 1.0, 0.96);
                        cr.move_to(
                            cx - ext.width() / 2.0 - ext.x_bearing(),
                            cy - ext.height() / 2.0 - ext.y_bearing(),
                        );
                        let _ = cr.show_text(&initials);
                    }
                }
                let _ = cr.restore();

                // Viền sáng mảnh sắc nét
                cr.arc(cx, cy, r, 0.0, tau);
                cr.set_source_rgba(0.55, 0.80, 1.0, 0.55);
                cr.set_line_width(2.0);
                let _ = cr.stroke();

                gtk::glib::Propagation::Proceed
            });
        }
        // Tải bất đồng bộ ảnh avatar thật của người gọi từ cache đĩa/Zalo CDN rồi vẽ lại vòng tròn.
        if !info.avatar.trim().is_empty() {
            let av_url = info.avatar.clone();
            let av_pb_slot = av_pixbuf.clone();
            let av_area_ref = av_area.clone();
            let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
            tokio::spawn(async move {
                if let Some(bytes) = crate::api::photo_thumb_bytes(&av_url, 160).await {
                    let _ = tx.send(bytes);
                }
            });
            gtk::glib::timeout_add_local(std::time::Duration::from_millis(60), move || {
                match rx.try_recv() {
                    Ok(bytes) => {
                        let loader = gtk::gdk_pixbuf::PixbufLoader::new();
                        if loader.write(&bytes).is_ok() && loader.close().is_ok() {
                            if let Some(pb) = loader.pixbuf() {
                                *av_pb_slot.borrow_mut() = Some(pb);
                                av_area_ref.queue_draw();
                            }
                        }
                        gtk::glib::ControlFlow::Break
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => gtk::glib::ControlFlow::Break,
                    Err(std::sync::mpsc::TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
                }
            });
        }
        center_box.pack_start(&av_area, false, false, 0);

        let name_lbl = gtk::Label::new(Some(&info.name));
        name_lbl.style_context().add_class("zalux-call-name");
        name_lbl.set_halign(gtk::Align::Center);
        name_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
        name_lbl.set_max_width_chars(24);
        name_lbl.set_margin_top(2);
        let sub_lbl = gtk::Label::new(Some(tr("Đang đổ chuông…", "Ringing…")));
        sub_lbl.style_context().add_class("zalux-call-sub");
        sub_lbl.set_halign(gtk::Align::Center);
        center_box.pack_start(&name_lbl, false, false, 0);
        center_box.pack_start(&sub_lbl, false, false, 0);
        card.pack_start(&center_box, false, false, 0);

        // --- Cụm nút tròn đồng bộ ngôn ngữ thiết kế với CallOverlay nội bộ ---
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 24);
        actions.set_halign(gtk::Align::Center);
        actions.set_margin_top(4);
        actions.set_margin_bottom(2);

        let make_ctrl = |btn: &gtk::Button, caption: &str| {
            let col = gtk::Box::new(gtk::Orientation::Vertical, 6);
            col.set_halign(gtk::Align::Center);
            btn.set_halign(gtk::Align::Center);
            let lbl = gtk::Label::new(Some(caption));
            lbl.style_context().add_class("zalux-ctrl-lbl");
            lbl.set_halign(gtk::Align::Center);
            col.pack_start(btn, false, false, 0);
            col.pack_start(&lbl, false, false, 0);
            col
        };

        let decline_btn = icon_button("phone-off", 22, "#ffffff", "✕");
        decline_btn.style_context().add_class("zalux-circle-decline");
        decline_btn.set_tooltip_text(Some(tr(
            "Từ chối cuộc gọi (rê chuột để chọn tin nhắn trả lời nhanh)",
            "Decline call (hover for quick replies)",
        )));
        {
            let cid = info.call_id.clone();
            let is_group = info.is_group;
            decline_btn.connect_clicked(move |_| {
                close();
                dispatch_action(json!({
                    "action": if is_group { "group-call-decline" } else { "call-decline" },
                    "call_id": cid,
                }));
            });
        }
        let decline_col = make_ctrl(&decline_btn, tr("Từ chối", "Decline"));
        let decline_ev = gtk::EventBox::new();
        decline_ev.set_visible_window(false);
        decline_ev.add_events(
            gtk::gdk::EventMask::ENTER_NOTIFY_MASK | gtk::gdk::EventMask::LEAVE_NOTIFY_MASK,
        );
        decline_ev.add(&decline_col);
        actions.pack_start(&decline_ev, false, false, 0);

        if info.video && !info.is_group {
            let nocam_btn = icon_button("video-off", 20, "#eef5ff", "⊘");
            nocam_btn.style_context().add_class("zalux-circle-soft");
            nocam_btn.set_tooltip_text(Some(tr(
                "Nghe máy không mở camera",
                "Answer without camera",
            )));
            let cid = info.call_id.clone();
            nocam_btn.connect_clicked(move |_| {
                close();
                dispatch_action(json!({
                    "action": "call-accept-no-cam",
                    "call_id": cid,
                }));
            });
            actions.pack_start(
                &make_ctrl(&nocam_btn, tr("Tắt cam", "No cam")),
                false,
                false,
                0,
            );
        }

        let accept_icon = if info.video { "video" } else { "phone" };
        let accept_btn = icon_button(accept_icon, 22, "#ffffff", "✓");
        accept_btn.style_context().add_class("zalux-circle-accept");
        accept_btn.set_tooltip_text(Some(tr(
            "Nghe máy và mở màn hình cuộc gọi",
            "Answer and open call window",
        )));
        {
            let cid = info.call_id.clone();
            let is_group = info.is_group;
            accept_btn.connect_clicked(move |_| {
                close();
                dispatch_action(json!({
                    "action": if is_group { "group-call-accept" } else { "call-accept" },
                    "call_id": cid,
                }));
            });
        }
        actions.pack_start(
            &make_ctrl(&accept_btn, tr("Nghe máy", "Answer")),
            false,
            false,
            0,
        );
        card.pack_start(&actions, false, false, 0);

        // --- Hover vào nút Từ chối bật Popover danh sách phản hồi nhanh riêng (KHÔNG làm nở rộng thẻ gọi) ---
        if !info.is_group && !info.quick_replies.is_empty() {
            let qr_pop = gtk::Popover::new(Some(&decline_btn));
            qr_pop.style_context().add_class("zalux-qr-popover");
            qr_pop.set_modal(false);
            qr_pop.set_position(gtk::PositionType::Bottom);
            qr_pop.add_events(
                gtk::gdk::EventMask::ENTER_NOTIFY_MASK | gtk::gdk::EventMask::LEAVE_NOTIFY_MASK,
            );

            let qr_box = gtk::Box::new(gtk::Orientation::Vertical, 5);
            qr_box.style_context().add_class("zalux-qr-box");
            qr_box.set_size_request(252, -1);
            let hint = gtk::Label::new(Some(tr("Từ chối & gửi nhanh:", "Decline & quick reply:")));
            hint.style_context().add_class("zalux-qr-hint");
            hint.set_halign(gtk::Align::Start);
            qr_box.pack_start(&hint, false, false, 0);

            let hover_decline = Rc::new(Cell::new(false));
            let hover_list = Rc::new(Cell::new(false));
            let hide_gen = Rc::new(Cell::new(0u64));

            let show_pop = {
                let gen = hide_gen.clone();
                let pop_ref = qr_pop.clone();
                move || {
                    gen.set(gen.get().wrapping_add(1));
                    pop_ref.popup();
                }
            };
            let schedule_hide = {
                let hd = hover_decline.clone();
                let hl = hover_list.clone();
                let gen = hide_gen.clone();
                let pop_ref = qr_pop.clone();
                move || {
                    let my_gen = gen.get().wrapping_add(1);
                    gen.set(my_gen);
                    let hd2 = hd.clone();
                    let hl2 = hl.clone();
                    let gen2 = gen.clone();
                    let pop2 = pop_ref.clone();
                    gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(520), move || {
                        if gen2.get() == my_gen && !hd2.get() && !hl2.get() {
                            pop2.popdown();
                        }
                    });
                }
            };

            for reply in info.quick_replies.iter().take(4) {
                let btn = gtk::Button::with_label(reply);
                btn.style_context().add_class("zalux-qr-btn");
                btn.add_events(
                    gtk::gdk::EventMask::ENTER_NOTIFY_MASK | gtk::gdk::EventMask::LEAVE_NOTIFY_MASK,
                );
                if let Some(child) = btn.child() {
                    if let Ok(lbl) = child.downcast::<gtk::Label>() {
                        lbl.set_halign(gtk::Align::Start);
                        lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
                    }
                }
                {
                    let hl = hover_list.clone();
                    let show = show_pop.clone();
                    btn.connect_enter_notify_event(move |_, _| {
                        hl.set(true);
                        show();
                        gtk::glib::Propagation::Proceed
                    });
                }
                {
                    let hl = hover_list.clone();
                    let sched = schedule_hide.clone();
                    btn.connect_leave_notify_event(move |_, ev| {
                        if ev.detail() != gtk::gdk::NotifyType::Inferior {
                            hl.set(false);
                            sched();
                        }
                        gtk::glib::Propagation::Proceed
                    });
                }
                let cid = info.call_id.clone();
                let msg = reply.clone();
                btn.connect_clicked(move |_| {
                    close();
                    dispatch_action(json!({
                        "action": "call-decline-reply",
                        "call_id": cid,
                        "message": msg,
                    }));
                });
                qr_box.pack_start(&btn, false, false, 0);
            }

            let qr_ev = gtk::EventBox::new();
            qr_ev.set_visible_window(false);
            qr_ev.add_events(
                gtk::gdk::EventMask::ENTER_NOTIFY_MASK | gtk::gdk::EventMask::LEAVE_NOTIFY_MASK,
            );
            qr_ev.add(&qr_box);
            qr_ev.show_all();
            qr_pop.add(&qr_ev);

            decline_btn.add_events(
                gtk::gdk::EventMask::ENTER_NOTIFY_MASK | gtk::gdk::EventMask::LEAVE_NOTIFY_MASK,
            );
            {
                let hd = hover_decline.clone();
                let show = show_pop.clone();
                decline_btn.connect_enter_notify_event(move |_, _| {
                    hd.set(true);
                    show();
                    gtk::glib::Propagation::Proceed
                });
            }
            {
                let hd = hover_decline.clone();
                let sched = schedule_hide.clone();
                decline_btn.connect_leave_notify_event(move |_, ev| {
                    if ev.detail() != gtk::gdk::NotifyType::Inferior {
                        hd.set(false);
                        sched();
                    }
                    gtk::glib::Propagation::Proceed
                });
            }
            {
                let hd = hover_decline.clone();
                let show = show_pop.clone();
                decline_ev.connect_enter_notify_event(move |_, _| {
                    hd.set(true);
                    show();
                    gtk::glib::Propagation::Proceed
                });
            }
            {
                let hd = hover_decline.clone();
                let sched = schedule_hide.clone();
                decline_ev.connect_leave_notify_event(move |_, ev| {
                    if ev.detail() != gtk::gdk::NotifyType::Inferior {
                        hd.set(false);
                        sched();
                    }
                    gtk::glib::Propagation::Proceed
                });
            }
            {
                let hl = hover_list.clone();
                let show = show_pop.clone();
                qr_pop.connect_enter_notify_event(move |_, _| {
                    hl.set(true);
                    show();
                    gtk::glib::Propagation::Proceed
                });
            }
            {
                let hl = hover_list.clone();
                let sched = schedule_hide.clone();
                qr_pop.connect_leave_notify_event(move |_, ev| {
                    if ev.detail() != gtk::gdk::NotifyType::Inferior {
                        hl.set(false);
                        sched();
                    }
                    gtk::glib::Propagation::Proceed
                });
            }
            {
                let hl = hover_list.clone();
                let show = show_pop.clone();
                qr_ev.connect_enter_notify_event(move |_, _| {
                    hl.set(true);
                    show();
                    gtk::glib::Propagation::Proceed
                });
            }
            {
                let hl = hover_list.clone();
                let sched = schedule_hide.clone();
                qr_ev.connect_leave_notify_event(move |_, ev| {
                    if ev.detail() != gtk::gdk::NotifyType::Inferior {
                        hl.set(false);
                        sched();
                    }
                    gtk::glib::Propagation::Proceed
                });
            }
        }

        win.add(&card);
        win.connect_delete_event(|_, _| {
            GTK_WIN.with(|cell| {
                *cell.borrow_mut() = None;
            });
            gtk::glib::Propagation::Proceed
        });

        if !layer_ok {
            if let Some(display) = gtk::gdk::Display::default() {
                if let Some(mon) = display.primary_monitor().or_else(|| display.monitor(0)) {
                    let wa = mon.workarea();
                    let x = (wa.x() + wa.width() - 368 - 22).max(wa.x() + 12);
                    let y = wa.y() + 24;
                    win.move_(x, y);
                }
            }
        }

        win.show_all();
        let now_ts = gtk::gdk::ffi::GDK_CURRENT_TIME as u32;
        win.deiconify();
        win.set_keep_above(true);
        win.stick();
        win.present_with_time(now_ts);
        win.present();
        {
            let win_retry = win.clone();
            gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(80), move || {
                win_retry.set_keep_above(true);
                win_retry.stick();
                win_retry.present_with_time(gtk::gdk::ffi::GDK_CURRENT_TIME as u32);
            });
        }

        GTK_WIN.with(|cell| {
            *cell.borrow_mut() = Some((info.call_id, win));
        });
    }

    /// Nạp động `libgtk-layer-shell.so.0` tại runtime (không bắt buộc lúc biên dịch / đóng gói).
    unsafe fn try_enable_gtk_layer_shell(gtk_win: &gtk::Window) -> bool {
        use gtk::glib::object::ObjectType;
        use std::ffi::{c_char, c_int, c_void};

        extern "C" {
            fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
            fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        }

        const RTLD_LAZY: c_int = 1;
        const RTLD_LOCAL: c_int = 0;
        const LAYER_OVERLAY: c_int = 3;
        const EDGE_RIGHT: c_int = 1;
        const EDGE_TOP: c_int = 2;
        const KB_ON_DEMAND: c_int = 2;

        let handle = dlopen(
            b"libgtk-layer-shell.so.0\0".as_ptr() as *const c_char,
            RTLD_LAZY | RTLD_LOCAL,
        );
        if handle.is_null() {
            return false;
        }
        let sym = |name: &[u8]| dlsym(handle, name.as_ptr() as *const c_char);
        let p_sup = sym(b"gtk_layer_is_supported\0");
        let p_init = sym(b"gtk_layer_init_for_window\0");
        let p_layer = sym(b"gtk_layer_set_layer\0");
        let p_anchor = sym(b"gtk_layer_set_anchor\0");
        let p_margin = sym(b"gtk_layer_set_margin\0");
        let p_kb = sym(b"gtk_layer_set_keyboard_mode\0");
        let p_ns = sym(b"gtk_layer_set_namespace\0");
        if p_sup.is_null()
            || p_init.is_null()
            || p_layer.is_null()
            || p_anchor.is_null()
            || p_margin.is_null()
        {
            return false;
        }

        let is_supported: unsafe extern "C" fn() -> c_int = std::mem::transmute(p_sup);
        if is_supported() == 0 {
            return false;
        }
        let init_win: unsafe extern "C" fn(*mut c_void) = std::mem::transmute(p_init);
        let set_layer: unsafe extern "C" fn(*mut c_void, c_int) = std::mem::transmute(p_layer);
        let set_anchor: unsafe extern "C" fn(*mut c_void, c_int, c_int) =
            std::mem::transmute(p_anchor);
        let set_margin: unsafe extern "C" fn(*mut c_void, c_int, c_int) =
            std::mem::transmute(p_margin);

        let raw = gtk_win.as_ptr() as *mut c_void;
        init_win(raw);
        if !p_ns.is_null() {
            let set_ns: unsafe extern "C" fn(*mut c_void, *const c_char) =
                std::mem::transmute(p_ns);
            set_ns(raw, b"zalux-incoming-call\0".as_ptr() as *const c_char);
        }
        set_layer(raw, LAYER_OVERLAY);
        set_anchor(raw, EDGE_TOP, 1);
        set_anchor(raw, EDGE_RIGHT, 1);
        set_margin(raw, EDGE_TOP, 20);
        set_margin(raw, EDGE_RIGHT, 20);
        if !p_kb.is_null() {
            let set_kb: unsafe extern "C" fn(*mut c_void, c_int) = std::mem::transmute(p_kb);
            set_kb(raw, KB_ON_DEMAND);
        }
        true
    }
}

#[cfg(target_os = "linux")]
pub fn is_open() -> bool {
    linux_native::is_open()
}

#[cfg(target_os = "linux")]
pub fn show_incoming(_desktop: &dioxus::desktop::DesktopContext, info: IncomingPopupState) {
    linux_native::show(info);
}

#[cfg(target_os = "linux")]
pub fn close_incoming(_desktop: &dioxus::desktop::DesktopContext) {
    linux_native::close();
}

// ===========================================================================
// WINDOWS / MACOS: Cửa sổ Dioxus độc lập với CSS nạp sẵn qua `with_custom_head`
// ===========================================================================

#[cfg(not(target_os = "linux"))]
const POPUP_CSS: &str = r#"
* { box-sizing: border-box; }
html, body, #main {
  margin: 0; padding: 0; width: 100%; height: 100%;
  background: #0a1b38; color: #f5f9ff;
  font-family: "Inter", "Noto Sans", system-ui, -apple-system, sans-serif;
  overflow: hidden; user-select: none;
}
.pop-card {
  position: relative; width: 100%; height: 100%;
  display: flex; flex-direction: column; justify-content: space-between;
  padding: 16px 18px 18px;
  background: radial-gradient(circle at 50% 10%, rgba(45, 148, 255, 0.36), rgba(9, 25, 54, 0.98) 70%);
  border: 1px solid rgba(124, 185, 255, 0.28);
}
.pop-top { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
.pop-badge {
  display: inline-flex; align-items: center; gap: 6px;
  padding: 4px 10px; border-radius: 999px;
  background: rgba(255, 255, 255, 0.12);
  border: 1px solid rgba(255, 255, 255, 0.16);
  font-size: 11.5px; font-weight: 600; color: #e8f2ff;
}
.pop-close {
  width: 28px; height: 28px; border-radius: 50%; border: 0;
  background: rgba(255, 255, 255, 0.10); color: #dce9ff;
  display: grid; place-items: center; cursor: pointer;
}
.pop-close:hover { background: rgba(255, 255, 255, 0.22); }
.pop-caller {
  display: flex; flex-direction: column; align-items: center; text-align: center;
  gap: 8px; margin: 4px 0;
  transition: filter 180ms ease, opacity 180ms ease;
}
.pop-card.qr-open .pop-caller { filter: blur(4px); opacity: 0.35; }
.pop-halo {
  padding: 4px; border-radius: 50%;
  background: rgba(96, 179, 255, 0.24);
  box-shadow: 0 0 0 8px rgba(96, 179, 255, 0.10);
}
.pop-name { font-size: 18px; font-weight: 700; color: #fff; max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.pop-sub { font-size: 12.5px; color: #b7d2f5; }
.pop-actions { display: flex; align-items: flex-start; justify-content: center; gap: 22px; position: relative; z-index: 4; }
.pop-col { display: flex; flex-direction: column; align-items: center; gap: 6px; position: relative; }
.pop-circle {
  width: 54px; height: 54px; border-radius: 50%; border: 0;
  display: grid; place-items: center; cursor: pointer; color: #fff;
  transition: transform 150ms cubic-bezier(0.34, 1.56, 0.64, 1), filter 130ms;
}
.pop-circle:hover { transform: translateY(-2px) scale(1.06); filter: brightness(1.08); }
.pop-circle:active { transform: scale(0.95); }
.pop-circle.accept { background: linear-gradient(180deg, #2bd96c, #18a94e); box-shadow: 0 8px 22px rgba(34, 197, 94, 0.42); }
.pop-circle.decline { background: linear-gradient(180deg, #ff5663, #d92638); box-shadow: 0 8px 22px rgba(239, 68, 68, 0.42); }
.pop-circle.soft { background: rgba(255, 255, 255, 0.16); border: 1px solid rgba(255, 255, 255, 0.2); }
.pop-lbl { font-size: 11px; color: #d6e6ff; font-weight: 500; text-align: center; }
.pop-qr {
  position: absolute; bottom: calc(100% + 12px); right: -8px;
  width: 268px; padding: 8px; border-radius: 14px;
  background: rgba(11, 20, 38, 0.98);
  border: 1px solid rgba(124, 185, 255, 0.30);
  box-shadow: 0 18px 40px rgba(0, 0, 0, 0.56);
  display: flex; flex-direction: column; gap: 4px;
  z-index: 10;
}
.pop-qr::after { content: ""; position: absolute; left: 0; right: 0; top: 100%; height: 16px; }
.pop-qr-head { font-size: 11px; font-weight: 600; color: #8db9f0; padding: 2px 6px 4px; border-bottom: 1px solid rgba(255, 255, 255, 0.08); }
.pop-qr-item { border: 0; background: transparent; color: #eef5ff; text-align: left; padding: 7px 8px; border-radius: 8px; font-size: 12px; cursor: pointer; }
.pop-qr-item:hover { background: rgba(63, 155, 255, 0.22); }
.av { border-radius: 50%; overflow: hidden; display: grid; place-items: center; background: #1d3969; color: #fff; font-weight: 700; }
.av img { width: 100%; height: 100%; object-fit: cover; display: block; }
"#;

#[cfg(not(target_os = "linux"))]
static STATE_TX: OnceLock<watch::Sender<Option<IncomingPopupState>>> = OnceLock::new();
#[cfg(not(target_os = "linux"))]
static POPUP_WIN_ID: OnceLock<Mutex<Option<WindowId>>> = OnceLock::new();

#[cfg(not(target_os = "linux"))]
fn state_tx() -> &'static watch::Sender<Option<IncomingPopupState>> {
    STATE_TX.get_or_init(|| {
        let (tx, _) = watch::channel(None);
        tx
    })
}

#[cfg(not(target_os = "linux"))]
fn popup_win_slot() -> &'static Mutex<Option<WindowId>> {
    POPUP_WIN_ID.get_or_init(|| Mutex::new(None))
}

#[cfg(not(target_os = "linux"))]
pub fn is_open() -> bool {
    popup_win_slot()
        .lock()
        .map(|g| g.is_some())
        .unwrap_or(false)
}

#[cfg(not(target_os = "linux"))]
pub fn show_incoming(desktop: &dioxus::desktop::DesktopContext, info: IncomingPopupState) {
    let _ = state_tx().send(Some(info.clone()));
    if is_open() {
        return;
    }

    let icon = dioxus::desktop::icon_from_memory(include_bytes!("../../assets/zalux.png")).ok();
    let cfg = dioxus::desktop::Config::new()
        .with_disable_context_menu(true)
        .with_custom_head(format!("<style>{POPUP_CSS}</style>"))
        .with_background_color((10, 27, 56, 255))
        .with_custom_protocol("zasset", |_id, req| crate::handle_zasset_request(&req))
        .with_window(
            dioxus::desktop::WindowBuilder::new()
                .with_title(crate::i18n::tr("Zalux — Cuộc gọi đến", "Zalux — Incoming call"))
                .with_window_icon(icon)
                .with_inner_size(dioxus::desktop::LogicalSize::new(372.0, 326.0))
                .with_resizable(false)
                .with_decorations(false)
                .with_always_on_top(true)
                .with_visible_on_all_workspaces(true)
                .with_focused(true),
        )
        .with_menu(None::<dioxus::desktop::muda::Menu>);

    let pending = desktop.new_window(VirtualDom::new(IncomingCallWindowApp), cfg);
    spawn(async move {
        let ctx = pending.await;
        if let Ok(mut g) = popup_win_slot().lock() {
            *g = Some(ctx.id());
        }
    });
}

#[cfg(not(target_os = "linux"))]
pub fn close_incoming(desktop: &dioxus::desktop::DesktopContext) {
    let _ = state_tx().send(None);
    let id = popup_win_slot().lock().ok().and_then(|mut g| g.take());
    if let Some(wid) = id {
        desktop.close_window(wid);
    }
}

#[cfg(not(target_os = "linux"))]
#[component]
fn IncomingCallWindowApp() -> Element {
    let mut info = use_signal(|| state_tx().borrow().clone());
    let mut show_qr = use_signal(|| false);

    use_future(move || async move {
        let mut rx = state_tx().subscribe();
        while rx.changed().await.is_ok() {
            info.set(rx.borrow().clone());
        }
    });

    let Some(call) = info.read().clone() else {
        return rsx! { style { "{POPUP_CSS}" } };
    };
    let qr_open = *show_qr.read() && !call.is_group && !call.quick_replies.is_empty();
    let tr = crate::i18n::tr;
    let badge_text = if call.is_group {
        if call.video {
            tr("Cuộc gọi video nhóm", "Group video call")
        } else {
            tr("Cuộc gọi nhóm đến", "Incoming group call")
        }
    } else if call.video {
        tr("Cuộc gọi video đến", "Incoming video call")
    } else {
        tr("Cuộc gọi thoại đến", "Incoming voice call")
    };
    let cid_accept = call.call_id.clone();
    let cid_nocam = call.call_id.clone();
    let cid_decline = call.call_id.clone();
    let cid_close = call.call_id.clone();
    let is_group = call.is_group;

    rsx! {
        div { class: if qr_open { "pop-card qr-open" } else { "pop-card" },
            div { class: "pop-top",
                span { class: "pop-badge",
                    Icon { name: if call.video { "video".to_string() } else { "phone".to_string() }, size: 13 }
                    span { "{badge_text}" }
                }
                button {
                    class: "pop-close",
                    title: tr("Từ chối", "Decline"),
                    onclick: move |_| {
                        dispatch_action(json!({
                            "action": if is_group { "group-call-decline" } else { "call-decline" },
                            "call_id": cid_close,
                        }));
                    },
                    Icon { name: "close".to_string(), size: 14 }
                }
            }

            div { class: "pop-caller",
                div { class: "pop-halo",
                    Avatar { src: call.avatar.clone(), name: call.name.clone(), size: 80, group: call.is_group }
                }
                div { class: "pop-name", "{call.name}" }
                div { class: "pop-sub", {tr("Đang đổ chuông…", "Ringing…")} }
            }

            div { class: "pop-actions",
                if call.video && !call.is_group {
                    div { class: "pop-col",
                        button {
                            class: "pop-circle soft",
                            title: tr("Nhận cuộc gọi không bật camera", "Answer without camera"),
                            onclick: move |_| {
                                dispatch_action(json!({
                                    "action": "call-accept-no-cam",
                                    "call_id": cid_nocam,
                                }));
                            },
                            Icon { name: "video-off".to_string(), size: 20 }
                        }
                        span { class: "pop-lbl", {tr("Tắt cam", "No cam")} }
                    }
                }
                div { class: "pop-col",
                    button {
                        class: "pop-circle accept",
                        title: if call.video { tr("Trả lời video", "Answer video") } else { tr("Nghe máy", "Answer") },
                        onclick: move |_| {
                            dispatch_action(json!({
                                "action": if is_group { "group-call-accept" } else { "call-accept" },
                                "call_id": cid_accept,
                            }));
                        },
                        Icon { name: if call.video { "video".to_string() } else { "phone".to_string() }, size: 22 }
                    }
                    span { class: "pop-lbl", {if call.video { tr("Trả lời video", "Answer video") } else { tr("Trả lời", "Answer") }} }
                }
                div {
                    class: "pop-col",
                    onmouseenter: move |_| {
                        if !is_group && !call.quick_replies.is_empty() {
                            show_qr.set(true);
                        }
                    },
                    onmouseleave: move |_| show_qr.set(false),
                    if qr_open {
                        div { class: "pop-qr",
                            div { class: "pop-qr-head", {tr("Từ chối & gửi tin nhắn nhanh", "Decline & send quick reply")} }
                            for reply in call.quick_replies.iter().cloned() {
                                {
                                    let cid_r = call.call_id.clone();
                                    let msg = reply.clone();
                                    rsx! {
                                        button {
                                            key: "{reply}",
                                            class: "pop-qr-item",
                                            onclick: move |_| {
                                                show_qr.set(false);
                                                dispatch_action(json!({
                                                    "action": "call-decline-reply",
                                                    "call_id": cid_r,
                                                    "message": msg,
                                                }));
                                            },
                                            "{reply}"
                                        }
                                    }
                                }
                            }
                        }
                    }
                    button {
                        class: "pop-circle decline",
                        title: tr("Từ chối cuộc gọi", "Decline call"),
                        onclick: move |_| {
                            show_qr.set(false);
                            dispatch_action(json!({
                                "action": if is_group { "group-call-decline" } else { "call-decline" },
                                "call_id": cid_decline,
                            }));
                        },
                        Icon { name: "phone-off".to_string(), size: 22 }
                    }
                    span { class: "pop-lbl", {tr("Từ chối", "Decline")} }
                }
            }
        }
    }
}
