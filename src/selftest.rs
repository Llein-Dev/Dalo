//! Bộ tự kiểm thử trực tiếp trên WebKitGTK (`ZALUX_SELF_TEST=1` / `--self-test`)
//! và công cụ đo FPS cuộn + sức khoẻ API/DOM ngay trong ứng dụng.
//!
//! Mục tiêu:
//! 1. Kiểm chứng thực tế dữ liệu `threads()` từ Zalo API + SQLite: không còn
//!    `globalId` 32 ký tự bị lộn thành `"Người dùng …"` hay `"Nhóm VT5F…"`,
//!    các kênh OA (`Báo Mới`, `Nạp Điện Thoại`, `Zalo`) và Cloud (`My Documents`)
//!    lên đúng tên + cờ + avatar.
//! 2. Kiểm chứng giao thức `/zasset/...` nạp thành công ảnh thật vào WebKitGTK
//!    (`img.complete && img.naturalWidth > 0`), không còn nhồi hàng chục MB
//!    `data:image/png;base64,...` vào DOM/CSS.
//! 3. Bơm bài test tải nặng (≥ 160 tin nhắn hỗn hợp: text gom nhóm, thẻ OA Rich,
//!    ảnh media, cảm xúc) vào `#msgs` rồi đo tốc độ cuộn thực tế qua 90 khung hình
//!    `requestAnimationFrame` (`fps`, `avg_frame_ms`, `p95_frame_ms`, `max_gap_ms`).

use std::time::Duration;

use dioxus::prelude::*;
use serde_json::{json, Value};

use crate::{api, system, Ui};

/// Bật chế độ tự kiểm thử tự động từ biến môi trường hoặc tham số dòng lệnh.
pub fn is_cli_self_test() -> bool {
    std::env::var("ZALUX_SELF_TEST")
        .map(|v| matches!(v.trim(), "1" | "true" | "yes"))
        .unwrap_or(false)
        || std::env::args().any(|a| a == "--self-test")
}

/// Chế độ self-test không hiện cửa sổ (`ZALUX_HEADLESS=1` / `--headless`) để chạy
/// kiểm chứng WebKitGTK DOM/CSS/API kể cả khi màn hình đang khoá (Wayland tạm dừng rAF).
pub fn is_headless_self_test() -> bool {
    is_cli_self_test()
        && (std::env::var("ZALUX_HEADLESS")
            .map(|v| matches!(v.trim(), "1" | "true" | "yes"))
            .unwrap_or(false)
            || std::env::args().any(|a| a == "--headless"))
}

/// Phát hiện chế độ kiểm tra API headless:
/// - `Some(0)` = chạy 1 lần (`--api-check` / `ZALUX_API_CHECK=1`)
/// - `Some(n)` = chạy lặp liên tục mỗi `n` giây (`--api-watch [n]` / `ZALUX_API_WATCH=n`)
pub fn cli_api_check_mode() -> Option<u64> {
    if let Ok(v) = std::env::var("ZALUX_API_WATCH") {
        let secs = v.trim().parse::<u64>().unwrap_or(60).max(5);
        return Some(secs);
    }
    if std::env::var("ZALUX_API_CHECK")
        .map(|v| matches!(v.trim(), "1" | "true" | "yes"))
        .unwrap_or(false)
    {
        return Some(0);
    }
    let args: Vec<String> = std::env::args().collect();
    for (i, a) in args.iter().enumerate() {
        if a == "--api-watch" {
            let secs = args
                .get(i + 1)
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(60)
                .max(5);
            return Some(secs);
        }
        if a == "--api-check" {
            return Some(0);
        }
    }
    None
}

/// Chạy kiểm tra toàn bộ API đọc (1 lần hoặc định kỳ liên tục) mà không cần mở cửa sổ GUI.
pub fn run_headless_api_check(watch_secs: u64) -> i32 {
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[api-check] tokio init failed: {e}");
            return 1;
        }
    };
    rt.block_on(async move {
        let mut round = 0u64;
        loop {
            round += 1;
            let report = api::probe_all_apis().await;
            println!("=== Zalux Live API Health Check (round #{round}) ===");
            for c in report["checks"].as_array().into_iter().flatten() {
                let ok = c["ok"].as_bool() == Some(true);
                let tag = if ok { "OK  " } else { "FAIL" };
                println!(
                    "  [{tag}] {:26} {:>4}ms  {}",
                    c["name"].as_str().unwrap_or(""),
                    c["ms"].as_u64().unwrap_or(0),
                    c["detail"].as_str().unwrap_or(""),
                );
            }
            let ok = report["ok"].as_bool() == Some(true);
            println!(
                "SUMMARY: {}/{} passed (failed={})",
                report["passed"], report["total"], report["failed"]
            );
            println!("[API_CHECK_RESULT] {report}");
            if watch_secs == 0 {
                return if ok { 0 } else { 1 };
            }
            println!("--- chờ {watch_secs}s cho lượt kiểm tra tiếp theo (Ctrl+C để dừng) ---");
            tokio::time::sleep(Duration::from_secs(watch_secs)).await;
        }
    })
}

/// Tạo danh sách tin nhắn hỗn hợp (160 tin) trong bộ nhớ để stress-test cuộn `#msgs`
/// mà không ghi bẩn vào SQLite của người dùng.
fn synthetic_stress_messages(base: &[api::Message], sample_thumb: &str) -> Vec<api::Message> {
    let mut out = base.to_vec();
    let start_ts = 1_764_000_000_000i64;
    let target_len = 160usize;
    let mut i = 0usize;
    while out.len() < target_len {
        let ts = start_ts + (i as i64) * 15_000;
        let mine = i % 3 == 0;
        let m = match i % 8 {
            0 if !sample_thumb.is_empty() => api::Message {
                id: format!("st_img_{i}"),
                cli_id: format!("st_cli_{i}"),
                mine,
                sender: if mine { String::new() } else { "Minh Anh".into() },
                text: "[Ảnh]".into(),
                ts,
                kind: "chat.photo".into(),
                attachment: Some(api::Attachment {
                    kind: "image".into(),
                    url: sample_thumb.to_string(),
                    thumb: sample_thumb.to_string(),
                    href: sample_thumb.to_string(),
                    ..Default::default()
                }),
                delivered: true,
                seen: mine,
                ..Default::default()
            },
            3 => api::Message {
                id: format!("st_oa_{i}"),
                cli_id: format!("st_cli_{i}"),
                mine: false,
                sender: "Báo Mới".into(),
                text: String::new(),
                ts,
                kind: "chat.webcontent.v2".into(),
                rich: Some(zalo_app::rich::RichMessage {
                    title: format!("Bản tin công nghệ #{i}: Tối ưu giao diện 60fps trên Linux"),
                    subtitle: "Báo Mới · Tin nhanh".into(),
                    blocks: vec![
                        zalo_app::rich::RichBlock::Paragraph(
                            zalo_app::rich::RichInline::from_text(
                                "Kiến trúc asset streaming không dùng Base64 kết hợp passive scroll listener giúp triệt tiêu hoàn toàn hiện tượng nghẽn IPC.",
                            ),
                        ),
                        zalo_app::rich::RichBlock::Button {
                            label: "Xem chi tiết".into(),
                            url: "https://baomoi.com".into(),
                            action: "open".into(),
                        },
                    ],
                    ..Default::default()
                }),
                ..Default::default()
            },
            5 => api::Message {
                id: format!("st_emo_{i}"),
                cli_id: format!("st_cli_{i}"),
                mine,
                sender: if mine { String::new() } else { "Minh Anh".into() },
                text: format!("Kiểm tra tốc độ cuộn mượt mà tin số #{i} /-strong /-heart :>"),
                ts,
                kind: "webchat".into(),
                reactions: vec![
                    api::Reaction {
                        icon: "/-heart".into(),
                        emoji: "❤️".into(),
                        count: 2,
                        users: "Bạn, Minh Anh".into(),
                        uids: vec!["me".into(), "u2".into()],
                    },
                    api::Reaction {
                        icon: "/-strong".into(),
                        emoji: "👍".into(),
                        count: 1,
                        users: "Minh Anh".into(),
                        uids: vec!["u2".into()],
                    },
                ],
                delivered: true,
                seen: mine,
                ..Default::default()
            },
            _ => api::Message {
                id: format!("st_txt_{i}"),
                cli_id: format!("st_cli_{i}"),
                mine,
                sender: if mine { String::new() } else { "Minh Anh".into() },
                text: format!(
                    "Tin nhắn thử nghiệm #{i}: Kiểm tra gom nhóm bong bóng chat, đổ bóng nhẹ, chữ phát sáng tinh tế theo style Zalux × ytm-rs."
                ),
                ts,
                kind: "webchat".into(),
                delivered: true,
                seen: mine,
                ..Default::default()
            },
        };
        out.push(m);
        i += 1;
    }
    out
}

/// Đo trực tiếp trên WebKitGTK: kiểm tra `/zasset/...` + chạy 90 frame `requestAnimationFrame`
/// cuộn dọc từ đỉnh xuống đáy rồi ngược lên đỉnh trên `#msgs`.
pub async fn run_scroll_and_dom_benchmark() -> Result<Value, String> {
    let js = r#"
        return await (async () => {
            const el = document.getElementById('msgs');
            if (!el) {
                return { error: 'missing #msgs element' };
            }
            // Chờ ảnh zasset://localhost/... pre-decode bất đồng bộ hoàn tất trước khi đo cuộn.
            await new Promise((r) => setTimeout(r, 600));

            const imgs = Array.from(document.querySelectorAll('img'));
            const zassetImgs = imgs.filter((i) => {
                const s = i.getAttribute('src') || '';
                return s.startsWith('zasset://') || s.startsWith('/zasset/');
            });
            const zassetLoaded = zassetImgs.filter((i) => i.complete && i.naturalWidth > 0).length;
            const remoteDataUriImgs = imgs.filter((i) => {
                const s = i.getAttribute('src') || '';
                const cls = i.className || '';
                // Logo tĩnh (ph-logo / logo-img / avatar-logo) là icon 4KB nhúng sẵn, bỏ qua.
                if (cls.includes('logo')) return false;
                return s.startsWith('data:');
            }).length;

            const rootStyle = getComputedStyle(document.documentElement)
                .getPropertyValue('--emoji-sprite')
                .trim();

            const emojiCellLoaded = imgs.filter((i) => {
                const s = i.getAttribute('src') || '';
                return s.includes('/ecell/') && i.complete && i.naturalWidth > 0;
            }).length;

            const maxScroll = Math.max(0, el.scrollHeight - el.clientHeight);

            // Kiểm tra GPU / WebGL renderer thực tế của WebKitGTK (đa nền tảng, không hard-code vendor).
            let webgl = { available: false, vendor: '', renderer: '', unmasked_vendor: '', unmasked_renderer: '' };
            try {
                const canvas = document.createElement('canvas');
                const gl = canvas.getContext('webgl2') || canvas.getContext('webgl') || canvas.getContext('experimental-webgl');
                if (gl) {
                    webgl.available = true;
                    webgl.vendor = String(gl.getParameter(gl.VENDOR) || '');
                    webgl.renderer = String(gl.getParameter(gl.RENDERER) || '');
                    const dbg = gl.getExtension('WEBGL_debug_renderer_info');
                    if (dbg) {
                        webgl.unmasked_vendor = String(gl.getParameter(dbg.UNMASKED_VENDOR_WEBGL) || '');
                        webgl.unmasked_renderer = String(gl.getParameter(dbg.UNMASKED_RENDERER_WEBGL) || '');
                    }
                }
            } catch (e) {
                webgl.error = String(e);
            }

            const isColRev = getComputedStyle(el).flexDirection === 'column-reverse';
            const initialGapFromBottom = isColRev
                ? Math.abs(el.scrollTop)
                : Math.max(0, el.scrollHeight - el.scrollTop - el.clientHeight);
            const bottomAnchored = initialGapFromBottom <= 8;

            // Kiểm tra rAF có đang chạy đúng nhịp compositor không (cửa sổ ẩn/màn hình khoá bị hạ về 0-1Hz).
            const rafLive = await new Promise((resolve) => {
                if (document.hidden) { resolve(false); return; }
                let done = false;
                let hits = 0;
                const t = setTimeout(() => { if (!done) { done = true; resolve(false); } }, 320);
                function probe() {
                    if (done) return;
                    if (++hits >= 3) { done = true; clearTimeout(t); resolve(true); }
                    else requestAnimationFrame(probe);
                }
                requestAnimationFrame(probe);
            });
            const nextFrame = (cb) => {
                if (rafLive) {
                    requestAnimationFrame(cb);
                } else {
                    const mc = new MessageChannel();
                    mc.port1.onmessage = () => cb(performance.now());
                    mc.port2.postMessage(0);
                }
            };

            async function measureScroll(stepPx, totalFrames) {
                const deltas = [];
                let offset = 0; // khoảng cách từ đáy (0 .. maxScroll)
                let dir = 1;    // +1: cuộn lên, -1: cuộn về đáy
                el.scrollTop = isColRev ? 0 : maxScroll;
                await new Promise((r) => nextFrame(() => nextFrame(r)));

                await new Promise((resolve) => {
                    let frame = 0;
                    let prev = performance.now();
                    function step(now) {
                        if (frame > 0) {
                            deltas.push(Math.round((now - prev) * 10) / 10);
                        }
                        prev = now;
                        if (offset >= maxScroll) dir = -1;
                        else if (offset <= 0) dir = 1;
                        else if (frame === Math.floor(totalFrames / 2) && stepPx <= 60) dir = -1;
                        offset = Math.max(0, Math.min(maxScroll, offset + dir * stepPx));
                        el.scrollTop = isColRev ? -offset : (maxScroll - offset);
                        frame += 1;
                        if (frame <= totalFrames) {
                            nextFrame(step);
                        } else {
                            resolve();
                        }
                    }
                    nextFrame(step);
                });

                const sorted = [...deltas].sort((a, b) => a - b);
                const sum = deltas.reduce((acc, v) => acc + v, 0);
                const avgMs = deltas.length ? sum / deltas.length : 0;
                const p95Ms = sorted.length ? sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * 0.95))] : 0;
                const maxMs = sorted.length ? sorted[sorted.length - 1] : 0;
                const jankOver33Ms = deltas.filter((d) => d > 33.4).length;
                const fps = avgMs > 0 ? (1000 / avgMs) : 0;
                return {
                    frames: deltas.length,
                    fps: Math.round(fps * 10) / 10,
                    avg_frame_ms: Math.round(avgMs * 100) / 100,
                    p95_frame_ms: Math.round(p95Ms * 100) / 100,
                    max_gap_ms: Math.round(maxMs * 100) / 100,
                    jank_frames_over_33ms: jankOver33Ms,
                    sample_deltas_ms: deltas.slice(0, 20),
                };
            }

            // 0) Đo nhịp display rAF gốc (kiểm chứng 120Hz/144Hz trên màn tần số quét cao)
            const rafDeltas = [];
            if (rafLive) {
                await new Promise((resolve) => {
                    let f = 0;
                    let prev = performance.now();
                    function step(now) {
                        if (f > 0) rafDeltas.push(Math.round((now - prev) * 10) / 10);
                        prev = now;
                        if (++f <= 60) requestAnimationFrame(step);
                        else resolve();
                    }
                    requestAnimationFrame(step);
                });
            }
            const rafAvg = rafDeltas.length ? rafDeltas.reduce((a, b) => a + b, 0) / rafDeltas.length : 0;
            const displayRafFps = rafAvg > 0 ? Math.round((1000 / rafAvg) * 10) / 10 : 0;

            // 1) Cuộn bánh xe chuột ổn định (42px/frame)
            const steady = await measureScroll(42, rafLive ? 120 : 40);
            // 2) Cuộn nhanh / flick mạnh quét toàn bộ lịch sử 170+ tin nhắn (220px/frame)
            const fast = await measureScroll(220, rafLive ? 120 : 40);
            el.scrollTop = isColRev ? 0 : maxScroll;

            return {
                dpr: window.devicePixelRatio || 1,
                raf_live: rafLive,
                display_raf_fps: displayRafFps,
                bottom_anchored_native: bottomAnchored,
                webgl,
                msg_dom_nodes: el.querySelectorAll('*').length,
                msg_rows: el.querySelectorAll('.msg, .sys-note, .day-sep').length,
                scroll_height: el.scrollHeight,
                client_height: el.clientHeight,
                max_scroll: maxScroll,
                zasset_imgs_total: zassetImgs.length,
                zasset_imgs_loaded: zassetLoaded,
                emoji_cells_loaded: emojiCellLoaded,
                remote_data_uri_imgs: remoteDataUriImgs,
                emoji_sprite_css: rootStyle.slice(0, 80),
                emoji_sprite_css_len: rootStyle.length,
                frames: steady.frames,
                fps: steady.fps,
                avg_frame_ms: steady.avg_frame_ms,
                p95_frame_ms: steady.p95_frame_ms,
                max_gap_ms: steady.max_gap_ms,
                jank_frames_over_33ms: steady.jank_frames_over_33ms,
                sample_deltas_ms: steady.sample_deltas_ms,
                fast_scroll: fast,
            };
        })()
    "#;

    dioxus::document::eval(js)
        .join::<Value>()
        .await
        .map_err(|e| format!("eval benchmark lỗi: {e}"))
}

/// Kịch bản tự kiểm thử đầu-cuối (`ZALUX_SELF_TEST=1`): nạp phiên thật, kiểm tra
/// toàn bộ hội thoại OA/Cloud/Group/Avatar, bơm 160 tin stress-test vào `#msgs`,
/// đo FPS cuộn thực tế trên WebKitGTK, in JSON kết quả và thoát `0` / `1`.
pub async fn run_cli_self_test(mut ui: Ui, desktop: dioxus::desktop::DesktopContext) {
    eprintln!("[self-test] 1/5 waiting for session, threads & emoji...");
    // 1) Chờ phiên đăng nhập + danh sách hội thoại + gói emoji sẵn sàng (tối đa 20s).
    let mut waited_ms = 0u64;
    while waited_ms < 20_000 {
        let logged = *ui.logged_in.peek();
        let has_threads = !ui.threads.peek().is_empty() && !*ui.loading_threads.peek();
        let has_emoji = !ui.emoji_css.peek().is_empty();
        if logged && has_threads && has_emoji {
            break;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
        waited_ms += 150;
    }

    let logged = *ui.logged_in.peek();
    if !logged {
        let report = json!({
            "ok": false,
            "reason": "not_logged_in",
        });
        println!("[SELF_TEST_RESULT] {report}");
        system::mark_quitting();
        desktop.close();
        std::process::exit(1);
    }

    let threads = ui.threads.peek().clone();
    let mut oa_names = Vec::new();
    let mut cloud_names = Vec::new();
    let mut group_names = Vec::new();
    let mut unresolved = Vec::new();
    let mut sample_avatar = String::new();

    for t in &threads {
        if sample_avatar.is_empty() && !t.avatar.is_empty() {
            sample_avatar = t.avatar.clone();
        }
        if t.oa {
            oa_names.push(t.name.clone());
        }
        if t.cloud {
            cloud_names.push(t.name.clone());
        }
        if t.group {
            group_names.push(t.name.clone());
        }
        let looks_gid = t.id.len() == 32
            && t.id
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
        if looks_gid
            || t.name.starts_with("Người dùng ")
            || (t.group && t.name.starts_with("Nhóm ") && t.name.len() > 20)
        {
            unresolved.push(format!("{}:{}", t.id, t.name));
        }
    }

    eprintln!("[self-test] 2/5 session ready (threads={}), running live API probe...", threads.len());
    // 2) Kiểm chứng bộ API đọc live + tab Bạn bè (không lỗi API / không loop) + tab Thông báo thật + thẻ Kết bạn mới (ecard).
    let api_health = api::probe_all_apis().await;
    let api_all_ok = api_health["ok"].as_bool() == Some(true);
    eprintln!("[self-test] 2a/5 API probe done: {}/{} ok; testing Friends tab...", api_health["passed"], api_health["total"]);

    // 2a) Chuyển sang tab Bạn bè (`rail_tab = 1`), chờ nạp xong, kiểm tra không có lỗi toast và không loop.
    ui.toast.set(String::new());
    ui.toast_error.set(false);
    ui.rail_tab.set(1);
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_millis(120)).await;
        if !*ui.friends_loading.peek() && !ui.friends.peek().is_empty() {
            break;
        }
    }
    tokio::time::sleep(Duration::from_millis(350)).await;
    let friends_count = ui.friends.peek().len();
    let friends_still_loading = *ui.friends_loading.peek();
    let friends_err_toast = if *ui.toast_error.peek() {
        ui.toast.peek().clone()
    } else {
        String::new()
    };

    eprintln!("[self-test] 2b/5 Friends tab: count={friends_count} loading={friends_still_loading} err={friends_err_toast:?}; testing Notifications tab...");
    // 2b) Chuyển sang tab Thông báo (`rail_tab = 2`), xác nhận có sự kiện thật.
    ui.rail_tab.set(2);
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_millis(120)).await;
        if !*ui.notifs_loading.peek() && !ui.notifications.peek().is_empty() {
            break;
        }
    }
    let notifs_count = ui.notifications.peek().len();

    eprintln!("[self-test] 2c/5 Notifications tab: count={notifs_count}; testing GreetingEcard DOM...");
    // 2c) Quay lại tab Tin nhắn, tìm hội thoại có thẻ chào kết bạn (`templateId=16321`) để kiểm tra DOM thực tế.
    ui.rail_tab.set(0);
    let mut ecard_check = json!({ "tested": false });
    for t in threads.iter().filter(|t| !t.group && !t.oa && !t.cloud) {
        if let Ok(msgs) = api::history_instant(&t.id) {
            if msgs.iter().any(|m| m.rich.as_ref().is_some_and(|r| r.greeting.is_some())) {
                crate::select_thread(ui, t.id.clone());
                tokio::time::sleep(Duration::from_millis(900)).await;
                let js_ecard = r#"
                    return await (async () => {
                        await new Promise((r) => setTimeout(r, 400));
                        const card = document.querySelector('.ecard-welcome');
                        if (!card) return { tested: true, found: false };
                        const wrappedInOa = !!card.closest('.card-shell');
                        const cardRect = card.getBoundingClientRect();
                        const rings = [...card.querySelectorAll('.ecard-av-ring')];
                        const clipped = rings.some(r => r.getBoundingClientRect().top < cardRect.top - 1);
                        const txt = card.innerText || '';
                        const brokenDot = txt.includes('Bạn và .');
                        const stks = [...card.querySelectorAll('.ecard-stk-img')];
                        const brokenStks = stks.filter(i => !i.complete || i.naturalWidth === 0).length;
                        return {
                            tested: true,
                            found: true,
                            wrapped_in_oa: wrappedInOa,
                            avatar_count: rings.length,
                            avatar_clipped: clipped,
                            broken_dot_text: brokenDot,
                            stickers_total: stks.length,
                            stickers_broken: brokenStks,
                            names_pills: card.querySelectorAll('.ecard-name-pill').length,
                        };
                    })()
                "#;
                if let Ok(Ok(v)) = tokio::time::timeout(
                    Duration::from_secs(6),
                    dioxus::document::eval(js_ecard).join::<Value>(),
                )
                .await
                {
                    ecard_check = v;
                }
                break;
            }
        }
    }

    // 2d) Kiểm tra trực tiếp chiều cao popup thống nhất & motion tokens trên DOM WebKitGTK.
    ui.settings_open.set(true);
    tokio::time::sleep(Duration::from_millis(250)).await;
    let js_ui_polish = r#"
        return (() => {
            const root = getComputedStyle(document.documentElement);
            const easeOut = root.getPropertyValue('--ease-out').trim();
            const easeSpring = root.getPropertyValue('--ease-spring').trim();
            const easeDrawer = root.getPropertyValue('--ease-drawer').trim();
            const modalHMd = root.getPropertyValue('--modal-h-md').trim();
            const modalHLg = root.getPropertyValue('--modal-h-lg').trim();
            const sm = document.querySelector('.settings-modal');
            const sr = sm ? sm.getBoundingClientRect() : null;
            return {
                ease_out: easeOut,
                ease_spring: easeSpring,
                ease_drawer: easeDrawer,
                no_bouncy_overshoot: !easeSpring.includes('1.56'),
                modal_h_md: modalHMd,
                modal_h_lg: modalHLg,
                settings_modal_found: !!sm,
                settings_w: sr ? Math.round(sr.width) : 0,
                settings_h: sr ? Math.round(sr.height) : 0,
            };
        })()
    "#;
    let ui_polish = tokio::time::timeout(
        Duration::from_secs(4),
        dioxus::document::eval(js_ui_polish).join::<Value>(),
    )
    .await
    .ok()
    .and_then(|r| r.ok())
    .unwrap_or_else(|| json!({ "error": "eval_failed" }));
    ui.settings_open.set(false);
    tokio::time::sleep(Duration::from_millis(120)).await;

    eprintln!("[self-test] 3/5 GreetingEcard check: {ecard_check}; UI polish: {ui_polish}; testing thread switching...");
    // 3) Đo tốc độ chuyển hội thoại tức thì (SQLite cold + RAM warm + select_thread UI)
    //    trên các hội thoại thật trước khi bơm dữ liệu stress-test.
    let mut switch_samples = Vec::new();
    let mut max_cold_sql_ms = 0.0f64;
    let mut max_warm_ram_ms = 0.0f64;
    let mut max_select_ms = 0.0f64;
    let mut spinner_with_local = 0usize;
    ui.rail_tab.set(0);
    for t in threads.iter().take(5) {
        api::invalidate_thread_msg_cache(&t.id);
        let t0 = std::time::Instant::now();
        let cold_cnt = api::history_instant(&t.id).map(|v| v.len()).unwrap_or(0);
        let cold_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let t1 = std::time::Instant::now();
        let _ = api::history_instant(&t.id);
        let warm_ms = t1.elapsed().as_secs_f64() * 1000.0;

        let t2 = std::time::Instant::now();
        crate::select_thread(ui, t.id.clone());
        let select_ms = t2.elapsed().as_secs_f64() * 1000.0;
        let spinning = *ui.loading_chat.peek();
        if cold_cnt > 0 && spinning {
            spinner_with_local += 1;
        }
        max_cold_sql_ms = max_cold_sql_ms.max(cold_ms);
        max_warm_ram_ms = max_warm_ram_ms.max(warm_ms);
        max_select_ms = max_select_ms.max(select_ms);
        switch_samples.push(json!({
            "id": t.id,
            "name": t.name,
            "local_msgs": cold_cnt,
            "cold_sql_ms": (cold_ms * 100.0).round() / 100.0,
            "warm_ram_ms": (warm_ms * 100.0).round() / 100.0,
            "select_ms": (select_ms * 100.0).round() / 100.0,
            "spinner": spinning,
        }));
    }

    // 3) Mở hội thoại đầu tiên, chờ `load_chat` hoàn tất rồi bơm 160 tin hỗn hợp
    //    (text gom nhóm, thẻ OA Rich, media ảnh, cảm xúc) để stress-test cuộn GPU.
    if let Some(first_id) = threads.first().map(|t| t.id.clone()) {
        crate::select_thread(ui, first_id.clone());
        crate::load_chat(ui, first_id).await;
        tokio::time::sleep(Duration::from_millis(250)).await;
        let base = ui.messages.peek().clone();
        let stressed = synthetic_stress_messages(&base, &sample_avatar);
        // Tăng chat_seq để task đồng bộ nền của load_chat không ghi đè danh sách stress-test.
        let next_seq = *ui.chat_seq.peek() + 1;
        ui.chat_seq.set(next_seq);
        ui.messages.set(stressed);
        tokio::time::sleep(Duration::from_millis(700)).await;
    }

    eprintln!("[self-test] 4/5 Running GPU scroll benchmark (timeout 15s)...");
    // 4) Chạy benchmark cuộn steady + fast flick + kiểm tra GPU/WebGL & /zasset/... trên WebKitGTK.
    let bench = match tokio::time::timeout(Duration::from_secs(15), run_scroll_and_dom_benchmark()).await {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => json!({ "error": e }),
        Err(_) => json!({ "error": "benchmark_timeout_window_occluded" }),
    };
    eprintln!("[self-test] 5/5 Done!");

    let fps = bench.get("fps").and_then(Value::as_f64).unwrap_or(0.0);
    let fast_fps = bench
        .pointer("/fast_scroll/fps")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let remote_data_uris = bench
        .get("remote_data_uri_imgs")
        .and_then(Value::as_u64)
        .unwrap_or(999);
    let zasset_loaded = bench
        .get("zasset_imgs_loaded")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let emoji_css_len = bench
        .get("emoji_sprite_css_len")
        .and_then(Value::as_u64)
        .unwrap_or(999_999);
    let max_scroll = bench.get("max_scroll").and_then(Value::as_i64).unwrap_or(0);

    let disp = crate::display_info();
    let gpu_env = json!({
        "gdk_backend": std::env::var("GDK_BACKEND").ok(),
        "webkit_disable_dmabuf": std::env::var("WEBKIT_DISABLE_DMABUF_RENDERER").ok(),
        "xdg_session_type": std::env::var("XDG_SESSION_TYPE").ok(),
        "wayland_display": std::env::var("WAYLAND_DISPLAY").ok(),
        "display_hz": disp.hz,
        "display_model": disp.model,
        "display_scale": disp.scale,
        "full_hz_unlocked": disp.full_hz_unlocked,
    });

    let ecard_ok = if ecard_check["tested"].as_bool() == Some(true) {
        ecard_check["found"].as_bool() == Some(true)
            && ecard_check["wrapped_in_oa"].as_bool() == Some(false)
            && ecard_check["avatar_count"].as_u64().unwrap_or(0) == 2
            && ecard_check["avatar_clipped"].as_bool() == Some(false)
            && ecard_check["broken_dot_text"].as_bool() == Some(false)
            && ecard_check["stickers_broken"].as_u64().unwrap_or(1) == 0
    } else {
        true
    };

    let ok = unresolved.is_empty()
        && api_all_ok
        && friends_count > 0
        && !friends_still_loading
        && friends_err_toast.is_empty()
        && notifs_count > 0
        && crate::ui::rail::RAIL_TABS.len() == 4
        && ecard_ok
        && remote_data_uris == 0
        && zasset_loaded > 0
        && emoji_css_len < 128
        && max_scroll > 1000
        && spinner_with_local == 0
        && fps >= 30.0
        && fast_fps >= 30.0;

    let report = json!({
        "ok": ok,
        "rail_tabs_count": crate::ui::rail::RAIL_TABS.len(),
        "api_health": {
            "ok": api_all_ok,
            "passed": api_health["passed"],
            "failed": api_health["failed"],
            "total": api_health["total"],
        },
        "friends_tab": {
            "count": friends_count,
            "still_loading": friends_still_loading,
            "error_toast": friends_err_toast,
        },
        "notifications_tab": {
            "count": notifs_count,
        },
        "greeting_ecard": ecard_check,
        "ui_polish": ui_polish,
        "threads_total": threads.len(),
        "oa_threads": oa_names,
        "cloud_threads": cloud_names,
        "group_threads": group_names,
        "unresolved_fallbacks": unresolved,
        "gpu_env": gpu_env,
        "thread_switch": {
            "max_cold_sql_ms": (max_cold_sql_ms * 100.0).round() / 100.0,
            "max_warm_ram_ms": (max_warm_ram_ms * 100.0).round() / 100.0,
            "max_select_ms": (max_select_ms * 100.0).round() / 100.0,
            "spinner_with_local": spinner_with_local,
            "samples": switch_samples,
        },
        "benchmark": bench,
    });
    println!("[SELF_TEST_RESULT] {report}");

    system::mark_quitting();
    desktop.close();
    std::process::exit(if ok { 0 } else { 1 });
}
