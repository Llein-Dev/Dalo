//! Lightbox toàn màn hình xem ảnh/video — port từ
//! `Zalo Linux/src/lib/components/chat/Lightbox.svelte`: thanh công cụ
//! (thu/phóng, xoay có nhớ, lưu file), prev/next + filmstrip, zoom bằng cuộn
//! thường / Ctrl+cuộn / nút / dblclick, pan khi đã phóng, xem video trong
//! modal, phím tắt (Esc/←/→/+/−/0). Zoom/pan/xoay clamp tính trong
//! `ui::media` (pure, test được).

use dioxus::prelude::*;

use crate::api;
use crate::i18n::t;
use crate::ui::common::{Icon, Img};
use crate::ui::media as m;
use crate::Ui;

/// Bước zoom mỗi lần cuộn (như `zoomBy(1.15)` của bản Zalo).
const WHEEL_FACTOR: f64 = 1.15;
/// Bước zoom nút +/− và phím tắt (`zoomBy(1.25)`).
const BUTTON_FACTOR: f64 = 1.25;
/// Số lượng thumbnail tối đa hiển thị đồng thời trên filmstrip (cửa sổ trượt quanh `index`,
/// tránh render hàng trăm ảnh cùng lúc gây khựng khi chuyển hình).
const FILMSTRIP_WINDOW: usize = 15;

/// Tính lát cắt cửa sổ trượt `[start..end)` tối đa `window` mục căn giữa quanh `index`.
pub(crate) fn filmstrip_window(total: usize, index: usize, window: usize) -> (usize, usize) {
    if total == 0 || window == 0 {
        return (0, 0);
    }
    if total <= window {
        return (0, total);
    }
    let idx = index.min(total - 1);
    let half = window / 2;
    let mut start = idx.saturating_sub(half);
    let mut end = start + window;
    if end > total {
        end = total;
        start = total - window;
    }
    (start, end)
}

/// Xả ngay bộ đệm giải mã VA-API/GStreamer của thẻ `<video>` trong Lightbox
/// để `WebKitWebProcess` không giữ 120–180 MB RAM sau khi đóng hoặc chuyển slide.
fn release_lightbox_video() {
    let _ = document::eval(
        r#"(()=>{
            document.querySelectorAll('.lightbox video').forEach(v => {
                try { v.pause(); v.removeAttribute('src'); v.load(); } catch (_) {}
            });
        })()"#,
    );
}

#[component]
pub fn LightboxView(ui: Ui) -> Element {
    let mut zoom = use_signal(|| 1.0);
    let mut tx = use_signal(|| 0.0);
    let mut ty = use_signal(|| 0.0);
    // (start_x, start_y, tx0, ty0) khi đang pan.
    let mut panning = use_signal(|| Option::<(f64, f64, f64, f64)>::None);
    let mut saving = use_signal(|| false);

    // Đổi media (index/url mới) → reset zoom + vị trí và prefetch ngầm tối đa
    // 1 ảnh kế tiếp (`index + 1`) ở tối đa 1440px để tiết kiệm RAM WebKit decoded RGBA.
    // Khi đóng Lightbox (`None`, kể cả bằng Escape hoặc chuyển hội thoại) → xả `<video>` ngay.
    use_effect(move || {
        let Some(s) = ui.lightbox.read().clone() else {
            release_lightbox_video();
            return;
        };
        if *zoom.peek() != 1.0 {
            zoom.set(1.0);
        }
        if *tx.peek() != 0.0 {
            tx.set(0.0);
        }
        if *ty.peek() != 0.0 {
            ty.set(0.0);
        }
        let cur_i = s.index;
        let len = s.items.len();
        let mut full_targets: Vec<String> = Vec::new();
        let mut thumb_targets: Vec<String> = Vec::new();
        let ni = cur_i.saturating_add(1);
        if ni < len {
            let it = &s.items[ni];
            if !it.video && !it.url.is_empty() {
                full_targets.push(it.url.clone());
            } else if it.video && !it.thumb.is_empty() {
                thumb_targets.push(it.thumb.clone());
            }
        }
        let (ws, we) = filmstrip_window(len, cur_i, FILMSTRIP_WINDOW);
        for extra_i in [we, we.saturating_add(1), ws.saturating_sub(1)] {
            if extra_i < len && (extra_i < ws || extra_i >= we) {
                let it = &s.items[extra_i];
                let t = if !it.thumb.is_empty() { &it.thumb } else if !it.video { &it.url } else { "" };
                if !t.is_empty() {
                    thumb_targets.push(t.to_string());
                }
            }
        }
        if !full_targets.is_empty() || !thumb_targets.is_empty() {
            spawn(async move {
                for u in full_targets {
                    let _ = api::image_data_uri(&u, 1440).await;
                }
                for t in thumb_targets {
                    let _ = api::image_data_uri(&t, 160).await;
                }
            });
        }
    });

    let lang = ui.lang();
    let state = ui.lightbox.read().clone();
    let Some(state) = state else {
        return rsx! {};
    };
    let total = state.items.len();
    let Some(item) = state.current().cloned() else {
        // State rác (list rỗng) → tự đóng thay vì treo màn hình.
        let mut ui = ui;
        ui.lightbox.set(None);
        return rsx! {};
    };
    let url = item.url.clone();
    let is_video = item.video;
    let index = state.index;
    let multi = total > 1;
    let rot = m::rot_get(&ui.media_rot.read(), &url);

    let mut close = {
        let mut ui = ui;
        move |_: ()| {
            release_lightbox_video();
            ui.lightbox.set(None);
        }
    };

    let mut step = {
        let mut ui = ui;
        move |d: i64| {
            let mut s = ui.lightbox.read().clone().unwrap_or_default();
            if s.items.is_empty() {
                return;
            }
            let next = s.clamp_index((s.index as i64 + d).max(0) as usize);
            if next != s.index {
                if s.current().map(|it| it.video).unwrap_or(false) {
                    release_lightbox_video();
                }
                s.index = next;
                ui.lightbox.set(Some(s));
            }
        }
    };

    let rotate = {
        let url = url.clone();
        move |_: ()| {
            let cur = *ui.media_rot.read().get(&url).unwrap_or(&0);
            crate::media_rot_store(ui, &url, m::add_deg(cur, 1));
        }
    };

    let mut zoom_by = move |factor: f64| {
        let next = m::zoom_step(*zoom.peek(), factor);
        zoom.set(next);
        if m::pan_reset_at_neutral(next) {
            tx.set(0.0);
            ty.set(0.0);
        }
    };

    let mut save = {
        let url = url.clone();
        move |_: ()| {
            if *saving.peek() {
                return;
            }
            saving.set(true);
            let name = m::file_name_hint("", "", &url);
            let dl = url.clone();
            spawn(async move {
                let ok = api::save_media(&dl, &name).await;
                saving.set(false);
                match ok {
                    Ok(path) => crate::toast(ui, format!("{}: {path}", t(lang, "Đã lưu", "Saved")), false),
                    Err(e) => crate::toast(ui, e, true),
                }
            });
        }
    };

    let on_wheel = move |e: WheelEvent| {
        e.prevent_default();
        e.stop_propagation();
        let dy = e.delta().strip_units().y;
        if dy == 0.0 {
            return;
        }
        let factor = if dy < 0.0 { WHEEL_FACTOR } else { 1.0 / WHEEL_FACTOR };
        zoom_by(factor);
    };

    let on_pan_start = move |e: PointerEvent| {
        if *zoom.read() <= 1.0 || is_video {
            return;
        }
        e.stop_propagation();
        let p = e.client_coordinates();
        panning.set(Some((p.x, p.y, *tx.read(), *ty.read())));
    };
    let on_pan_move = move |e: PointerEvent| {
        let Some((sx, sy, tx0, ty0)) = *panning.read() else {
            return;
        };
        e.stop_propagation();
        let p = e.client_coordinates();
        tx.set(m::clamp_pan(tx0 + (p.x - sx)));
        ty.set(m::clamp_pan(ty0 + (p.y - sy)));
    };
    let mut on_pan_end = move |_: ()| {
        panning.set(None);
    };

    let on_key = move |e: KeyboardEvent| {
        match e.key() {
            Key::Escape => {
                e.stop_propagation();
                close(());
            }
            Key::ArrowLeft => step(-1),
            Key::ArrowRight => step(1),
            Key::Character(c) => match c.as_str() {
                "+" | "=" => zoom_by(BUTTON_FACTOR),
                "-" | "_" => zoom_by(1.0 / BUTTON_FACTOR),
                "0" => {
                    zoom.set(1.0);
                    tx.set(0.0);
                    ty.set(0.0);
                }
                _ => return,
            },
            _ => return,
        }
    };

    let pannable = *zoom.read() > 1.0 && !is_video;
    let panning_now = panning.read().is_some();
    let tf = format!("translate({tx}px, {ty}px) rotate({rot}deg) scale({zoom:.2})");

    rsx! {
        div {
            id: "lb-root",
            class: "lightbox on",
            tabindex: "0",
            role: "dialog",
            aria_label: t(lang, "Xem ảnh/video", "Media viewer"),
            onkeydown: on_key,
            onmounted: move |_| {
                let _ = document::eval("document.getElementById('lb-root')?.focus();");
            },
            // Bấm nền đen (ngoài mọi phần tử con) → đóng; con tự stop.
            onclick: move |_| close(()),

            // --- thanh công cụ trên ---
            div { class: "lb-bar", onclick: move |e| e.stop_propagation(),
                span { class: "lb-count",
                    if multi { "{index + 1} / {total}" }
                }
                span { class: "lb-tools",
                    if !is_video {
                        button {
                            r#type: "button",
                            class: "lb-btn",
                            title: t(lang, "Thu nhỏ (−)", "Zoom out (−)"),
                            aria_label: t(lang, "Thu nhỏ", "Zoom out"),
                            onclick: move |_| zoom_by(1.0 / BUTTON_FACTOR),
                            Icon { name: "minus".to_string(), size: 15 }
                        }
                        button {
                            r#type: "button",
                            class: "lb-btn",
                            title: t(lang, "Phóng to (+)", "Zoom in (+)"),
                            aria_label: t(lang, "Phóng to", "Zoom in"),
                            onclick: move |_| zoom_by(BUTTON_FACTOR),
                            Icon { name: "plus".to_string(), size: 15 }
                        }
                        button {
                            r#type: "button",
                            class: "lb-btn",
                            title: t(lang, "Xoay 90° (nhớ cho lần sau)", "Rotate 90° (remembered)"),
                            aria_label: t(lang, "Xoay 90 độ", "Rotate 90 degrees"),
                            onclick: move |_| rotate(()),
                            Icon { name: "refresh".to_string(), size: 15 }
                        }
                    }
                    button {
                        r#type: "button",
                        class: "lb-btn",
                        title: t(lang, "Lưu vào My Documents (Cloud)", "Save to My Documents (Cloud)"),
                        aria_label: t(lang, "Lưu vào My Documents", "Save to My Documents"),
                        onclick: {
                            let url = url.clone();
                            move |_| {
                                let name = m::file_name_hint("", "", &url);
                                crate::save_url_to_cloud_now(ui, url.clone(), name);
                            }
                        },
                        Icon { name: "cloud".to_string(), size: 15 }
                    }
                    button {
                        r#type: "button",
                        class: "lb-btn",
                        title: t(lang, "Lưu file", "Save file"),
                        aria_label: t(lang, "Lưu file", "Save file"),
                        disabled: *saving.read(),
                        onclick: move |_| save(()),
                        Icon { name: "download".to_string(), size: 15 }
                    }
                    button {
                        r#type: "button",
                        class: "lb-btn",
                        title: t(lang, "Mở ngoài", "Open externally"),
                        aria_label: t(lang, "Mở bằng trình duyệt", "Open in browser"),
                        onclick: move |_| crate::open_external(&url),
                        Icon { name: "link".to_string(), size: 15 }
                    }
                    button {
                        r#type: "button",
                        class: "lb-btn",
                        title: t(lang, "Đóng (Esc)", "Close (Esc)"),
                        aria_label: t(lang, "Đóng", "Close"),
                        onclick: move |_| close(()),
                        Icon { name: "close".to_string(), size: 15 }
                    }
                }
            }

            // --- prev / next ---
            if multi {
                button {
                    r#type: "button",
                    class: "lb-nav prev",
                    title: t(lang, "Trước", "Previous"),
                    aria_label: t(lang, "Ảnh trước", "Previous photo"),
                    disabled: index == 0,
                    onclick: move |e| {
                        e.stop_propagation();
                        step(-1);
                    },
                    Icon { name: "chevron-left".to_string(), size: 20 }
                }
                button {
                    r#type: "button",
                    class: "lb-nav next",
                    title: t(lang, "Sau", "Next"),
                    aria_label: t(lang, "Ảnh sau", "Next photo"),
                    disabled: index >= total - 1,
                    onclick: move |e| {
                        e.stop_propagation();
                        step(1);
                    },
                    Icon { name: "chevron-right".to_string(), size: 20 }
                }
            }

            // --- sân khấu chính ---
            div {
                class: if panning_now { "lb-stage panning" } else if pannable { "lb-stage pannable" } else { "lb-stage" },
                onclick: move |e| e.stop_propagation(),
                onwheel: on_wheel,
                ondoubleclick: move |e| {
                    e.stop_propagation();
                    if !is_video {
                        if *zoom.read() > 1.01 {
                            zoom.set(1.0);
                            tx.set(0.0);
                            ty.set(0.0);
                        } else {
                            zoom.set(2.0);
                        }
                    }
                },
                onpointerdown: on_pan_start,
                onpointermove: on_pan_move,
                onpointerup: move |_| on_pan_end(()),
                onpointercancel: move |_| on_pan_end(()),
                onmouseleave: move |_| on_pan_end(()),

                if is_video {
                    // Tránh giật ngược frame đầu trên WebKitGTK/GStreamer: dùng `preload="auto"`
                    // và chỉ gọi `play()` khi đã buffer đủ (`canplay` / readyState >= 3) thay vì
                    // `autoplay` thô chạy khi mới nhận được 1 frame đầu.
                    video {
                        key: "lb-vid-{url}",
                        id: "lb-active-video",
                        class: "lb-media-video",
                        src: "{url}",
                        controls: true,
                        playsinline: true,
                        preload: "auto",
                        onmounted: move |_| {
                            let _ = document::eval(
                                r#"(()=>{
                                    const v = document.getElementById('lb-active-video');
                                    if (!v || v.__zlxPlayInit) return;
                                    v.__zlxPlayInit = true;
                                    let started = false;
                                    const startPlay = () => {
                                        if (started || !v.isConnected) return;
                                        started = true;
                                        v.play().catch(() => {});
                                    };
                                    if (v.readyState >= 3) {
                                        startPlay();
                                    } else {
                                        v.addEventListener('canplay', startPlay, { once: true });
                                        setTimeout(startPlay, 450);
                                    }
                                })()"#,
                            );
                        },
                    }
                } else {
                    div {
                        class: "lb-media-wrap",
                        style: "transform:{tf}",
                        Img {
                            key: "lb-main-{url}",
                            src: url.clone(),
                            class: "lb-media-img".to_string(),
                            width: 2400,
                            fallback: t(lang, "Ảnh", "Photo").to_string(),
                        }
                    }
                }
            }

            // --- filmstrip cửa sổ trượt (tối đa 15 ô quanh `index`, hỗ trợ cả ảnh & video) ---
            if multi {
                {
                    let (win_start, win_end) = filmstrip_window(total, index, FILMSTRIP_WINDOW);
                    let hidden_left = win_start;
                    let hidden_right = total.saturating_sub(win_end);
                    rsx! {
                        div { class: "lb-strip", onclick: move |e| e.stop_propagation(),
                            if hidden_left > 0 {
                                button {
                                    r#type: "button",
                                    class: "lb-strip-more",
                                    title: t(lang, "Xem các mục trước", "Earlier items"),
                                    onclick: move |e| {
                                        e.stop_propagation();
                                        step(-(FILMSTRIP_WINDOW as i64 / 2).max(1));
                                    },
                                    "‹ +{hidden_left}"
                                }
                            }
                            for i in win_start..win_end {
                                {
                                    let it = &state.items[i];
                                    let thumb_rot = m::rot_get(&ui.media_rot.read(), &it.url);
                                    let thumb_tf = if thumb_rot != 0 {
                                        format!("transform:rotate({thumb_rot}deg)")
                                    } else {
                                        String::new()
                                    };
                                    let title = if it.video {
                                        format!("{} {}", t(lang, "Xem video", "View video"), i + 1)
                                    } else {
                                        format!("{} {}", t(lang, "Xem ảnh", "View photo"), i + 1)
                                    };
                                    let thumb_src = if !it.thumb.is_empty() {
                                        it.thumb.clone()
                                    } else if !it.video {
                                        it.url.clone()
                                    } else {
                                        String::new()
                                    };
                                    rsx! {
                                        button {
                                            key: "{i}-{it.url}",
                                            r#type: "button",
                                            class: if i == index { "lb-thumb active" } else { "lb-thumb" },
                                            title: "{title}",
                                            aria_label: "{title}",
                                            onclick: move |e| {
                                                e.stop_propagation();
                                                let mut s = ui.lightbox.read().clone().unwrap_or_default();
                                                if s.items.get(i).is_some() {
                                                    s.index = i;
                                                    ui.lightbox.set(Some(s));
                                                }
                                            },
                                            if it.video {
                                                if !thumb_src.is_empty() {
                                                    div { class: "lb-thumb-vid",
                                                        Img {
                                                            key: "lbt-v-{i}-{thumb_src}",
                                                            src: thumb_src,
                                                            class: "lb-thumb-img".to_string(),
                                                            width: 160,
                                                            fallback: String::new(),
                                                        }
                                                        span { class: "lb-thumb-vid-badge",
                                                            Icon { name: "play".to_string(), size: 13 }
                                                        }
                                                    }
                                                } else {
                                                    span { class: "lb-play",
                                                        Icon { name: "play".to_string(), size: 16 }
                                                    }
                                                }
                                            } else {
                                                div {
                                                    class: "lb-thumb-fit",
                                                    style: "{thumb_tf}",
                                                    Img {
                                                        key: "lbt-i-{i}-{thumb_src}",
                                                        src: thumb_src,
                                                        class: "lb-thumb-img".to_string(),
                                                        width: 160,
                                                        fallback: String::new(),
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            if hidden_right > 0 {
                                button {
                                    r#type: "button",
                                    class: "lb-strip-more",
                                    title: t(lang, "Xem các mục tiếp theo", "Next items"),
                                    onclick: move |e| {
                                        e.stop_propagation();
                                        step((FILMSTRIP_WINDOW as i64 / 2).max(1));
                                    },
                                    "+{hidden_right} ›"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::filmstrip_window;

    #[test]
    fn filmstrip_window_centers_and_clamps_smoothly() {
        assert_eq!(filmstrip_window(0, 0, 15), (0, 0));
        assert_eq!(filmstrip_window(10, 4, 15), (0, 10));
        assert_eq!(filmstrip_window(129, 0, 15), (0, 15));
        assert_eq!(filmstrip_window(129, 8, 15), (1, 16));
        assert_eq!(filmstrip_window(129, 60, 15), (53, 68));
        assert_eq!(filmstrip_window(129, 128, 15), (114, 129));
    }
}
