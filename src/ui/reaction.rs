//! Lớp UI cảm xúc port từ Zalo Linux (`MessageItem.svelte:276-428,765-803`,
//! `ReactionPicker.svelte`, `ReactionModal.svelte`):
//!
//! - `LikeButton`     — nút like **luôn hiện** trên bubble; click trái = toggle
//!   tim nhanh (contextmenu = mở picker đầy đủ).
//! - `ReactionPicker` — popover nổi neo theo nút, clamp mép viewport, lật lên
//!   khi thiếu chỗ dưới (không còn inline picker chèn trong bong bóng).
//! - `ReactionPill`   — pill tổng hợp bấm-được, mở `ReactionViewer`; có pop
//!   220ms khi số người thả đổi (echo WS reducer).
//! - `ReactionViewer` — modal liệt kê người thả theo từng icon, "(Bạn)" cho
//!   chính mình, fallback uid rút gọn.
//! - `RemoveReactionButton` — ✕ chỉ hiển thị khi mình đã thả (caller gate).
//!
//! Hoạt ảnh: pill pop / like pulse 220ms, picker vào 140ms — class CSS
//! (`rx-*`), tôn trọng `prefers-reduced-motion` qua media query trong
//! `assets/app.css` (xem INTEGRATION-REACTION.md). Module thuần props/event,
//! không đòi hỏi thêm signal trên `Ui` → slice compile độc lập.
// allow(dead_code): component/hằng số sẽ được src/ui/chat.rs + Shell nối
// trong bước integration (INTEGRATION-REACTION.md).
#![allow(dead_code)]

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{OnceLock, RwLock};
use std::time::Duration;

use dioxus::prelude::*;

use crate::api;
use crate::reaction::{
    norm_icon, reaction_groups, reaction_people, reaction_preview, reaction_total,
};
use crate::ui::common::{Icon, Modal};

// ---------------------------------------------------------------------------
// Hằng số thời lượng & kích thước (một nguồn duy nhất cho Rust + CSS)
// ---------------------------------------------------------------------------

/// Pill pop khi số người thả đổi (`.reactions.pop .reaction-pill`).
pub const PILL_POP_MS: u64 = 220;
/// Like pulse khi click toggle (`.like.pulse .like-ic`).
pub const LIKE_PULSE_MS: u64 = 220;
/// Picker trỗi vào (`rp-in`) — chỉ CSS dùng; khai báo để Rust/CSS cùng nguồn.
pub const PICKER_ANIM_MS: u64 = 140;

/// Kích thước popover picker để neo/clamp/lật — ReactionPicker.svelte
/// (PW 250, PH 46, lề 8, khe hở 8).
pub const PICKER_W: f64 = 250.0;
pub const PICKER_H: f64 = 46.0;
pub const PICKER_EDGE: f64 = 8.0;
pub const PICKER_GAP: f64 = 8.0;

/// 6 cảm xúc nhanh của Zalo: mã thô gửi backend + nhãn tiếng Việt (a11y).
/// Mã đã chuẩn hoá, không space đuôi (`norm_icon` vẫn chặn biến thể server).
pub const QUICK_REACTIONS: &[(&str, &str)] = &[
    ("/-heart", "Thả tim"),
    ("/-strong", "Thả like"),
    (":>", "Haha"),
    (":o", "Wow"),
    (":-(( ", "Buồn"),
    (":-h", "Phẫn nộ"),
];

/// Vị trí cứng của 6 icon trong sprite Zalo Web (`emoji-md.png` 1366×1098,
/// 51 cột → `background-size: 5100% auto`) — cùng bảng với `ZaloEmoji.svelte`.
/// `ui/assets/emoji-map.json` gốc cũng chứa đúng các mã này; hằng số chỉ là
/// fallback khi map nạp từ backend thiếu khoá.
pub const REACTION_SPRITE_POS: &[(&str, &str)] = &[
    ("/-heart", "84% 72.5%"),
    ("/-strong", "84% 82.5%"),
    (":>", "82% 7.5%"),
    (":o", "84% 20%"),
    (":-(( ", "84% 2.5%"),
    (":-h", "84% 5%"),
];

fn pos_registry() -> &'static RwLock<HashMap<String, String>> {
    static REGISTRY: OnceLock<RwLock<HashMap<String, String>>> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut map = HashMap::new();
        for (code, pos) in REACTION_SPRITE_POS {
            map.insert(norm_icon(code).to_string(), (*pos).to_string());
        }
        RwLock::new(map)
    })
}

/// Nạp (các) mã cảm xúc từ emoji map runtime — `ui.emoji_entries` sau
/// `api::emoji_pack()`. Vị trí trong map chuẩn Zalo mới nhất được ưu tiên hơn
/// hằng số fallback. Chỉ nhận đúng 6 mã reaction; key lưu đã `norm_icon`.
pub fn prime_reaction_positions(entries: &[api::EmojiEntry]) {
    let Ok(mut map) = pos_registry().write() else {
        return;
    };
    for e in entries {
        let c = norm_icon(&e.code);
        if c.is_empty()
            || e.pos.is_empty()
            || !QUICK_REACTIONS.iter().any(|(q, _)| norm_icon(q) == c)
        {
            continue;
        }
        map.insert(c.to_string(), e.pos.trim().to_string());
    }
}

/// Vị trí sprite hiện hành cho mã cảm xúc (`None` → component dùng emoji).
pub fn reaction_sprite_pos(code: &str) -> Option<String> {
    let c = norm_icon(code);
    if c.is_empty() {
        return None;
    }
    pos_registry().read().ok()?.get(c).cloned()
}

// ---------------------------------------------------------------------------
// Glyph
// ---------------------------------------------------------------------------

/// Một icon cảm xúc vẽ bằng sprite (`emoji-img` đã khai báo
/// `background-image: var(--emoji-sprite); background-size: 5100% auto` trong
/// app.css) — không phải emoji hệ điều hành. Không có vị trí → fallback unicode.
#[component]
pub fn ReactionGlyph(code: String, #[props(default = 20u32)] size: u32) -> Element {
    let pos = reaction_sprite_pos(&code);
    let uni = api::reaction_emoji(norm_icon(&code)).to_string();
    rsx! {
        match pos {
            Some(pos) => {
                if let Some(cell_src) = api::emoji_cell_url(&pos) {
                    rsx! {
                        img {
                            class: "emoji-cell-img rx-glyph",
                            src: "{cell_src}",
                            style: "width:{size}px;height:{size}px",
                            alt: "",
                            decoding: "async",
                            draggable: "false",
                            aria_hidden: "true",
                        }
                    }
                } else {
                    rsx! {
                        span {
                            class: "emoji-img rx-glyph",
                            style: "width:{size}px;height:{size}px;background-position:{pos}",
                            aria_hidden: "true",
                        }
                    }
                }
            }
            None => rsx! { span { class: "rx-glyph-fb", "{uni}" } },
        }
    }
}

// ---------------------------------------------------------------------------
// Placement thuần (neo + clamp + lật) — testable, không DOM
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub x: f64,
    pub y: f64,
    /// true = popover lật lên trên anchor (không đủ chỗ dưới).
    pub flipped_up: bool,
}

/// Neo popover vào anchor (viewport coords: `left, top, width, height`):
/// tin mình canh lề phải (`anchor.right - w`), tin đến canh trái; clamp
/// `[EDGE, vw - w - EDGE]`; ưu tiên mở dưới, thiếu chỗ thì lật lên, vẫn thiếu
/// thì kẹp vào vùng khả dụng (`showQuick`/`openReactionPicker` của Zalo Linux).
pub fn picker_placement(anchor: (f64, f64, f64, f64), vw: f64, vh: f64, mine: bool) -> Placement {
    let (ax, ay, aw, ah) = anchor;
    let w = PICKER_W.min((vw - 2.0 * PICKER_EDGE).max(1.0));
    let raw_x = if mine { ax + aw - w } else { ax };
    let x = raw_x.clamp(PICKER_EDGE, (vw - w - PICKER_EDGE).max(PICKER_EDGE));
    let below = ay + ah + PICKER_GAP;
    let fits_below = below + PICKER_H <= vh - PICKER_EDGE;
    let (y, flipped_up) = if fits_below {
        (below, false)
    } else {
        let above = ay - PICKER_H - PICKER_GAP;
        (
            above.clamp(PICKER_EDGE, (vh - PICKER_H - PICKER_EDGE).max(PICKER_EDGE)),
            true,
        )
    };
    Placement { x, y, flipped_up }
}

// ---------------------------------------------------------------------------
// Like button — luôn hiện, toggle tim nhanh
// ---------------------------------------------------------------------------

/// Nút like kiểu Zalo PC: luôn hiển thị ở góc bubble. Click trái = toggle tim
/// (`on_quick`), chuột phải = mở picker (`on_open` nhận MountedData của nút để
/// neo popover). Giữ mounted ref nội bộ, không cần signal mới trên `Ui`.
#[component]
pub fn LikeButton(
    on_quick: EventHandler<()>,
    on_open: EventHandler<PickerAnchor>,
) -> Element {
    let mut anchor = use_signal(|| None::<PickerAnchor>);
    let mut pulse = use_signal(|| false);
    rsx! {
        button {
            class: if *pulse.read() { "rx-like pulse" } else { "rx-like" },
            title: "Thả cảm xúc nhanh (chuột phải để chọn cảm xúc)",
            aria_label: "Thả cảm xúc nhanh",
            aria_haspopup: "menu",
            onclick: move |_| {
                // Pulse 220ms; CSS reduced-motion media query tắt animation
                // nên signal chỉ vô hại khi user tắt hiệu ứng.
                pulse.set(false);
                pulse.set(true);
                let mut p = pulse;
                spawn(async move {
                    tokio::time::sleep(Duration::from_millis(LIKE_PULSE_MS)).await;
                    p.set(false);
                });
                on_quick.call(());
            },
            oncontextmenu: move |e| {
                e.stop_propagation();
                if let Some(a) = anchor.read().clone() {
                    on_open.call(a);
                }
            },
            onmounted: move |e| anchor.set(Some(PickerAnchor::new(e.data()))),
            span { class: "rx-like-ic", ReactionGlyph { code: "/-strong".to_string(), size: 20u32 } }
        }
    }
}

// ---------------------------------------------------------------------------
// Floating picker
// ---------------------------------------------------------------------------

/// Wrapper `Rc<MountedData>` — `#[component]` props cần `PartialEq`, nhưng
/// `MountedData` không implement nó (crate ngoài) so sánh qua `Rc::ptr_eq`.
#[derive(Clone)]
pub struct PickerAnchor(Rc<MountedData>);

impl PartialEq for PickerAnchor {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl PickerAnchor {
    pub fn new(data: Rc<MountedData>) -> Self {
        Self(data)
    }
    pub fn mounted(&self) -> &MountedData {
        &self.0
    }
}

/// Popover 6 cảm xúc, `position: fixed` tự neo theo `anchor` (MountedData của
/// nút like): đo rect anchor + viewport qua probe `fixed inset:0`, tính
/// placement thuần (`picker_placement`), render khi đủ số đo. Backdrop trong
/// suốt bắt click ngoài để đóng.
#[component]
pub fn ReactionPicker(
    anchor: PickerAnchor,
    #[props(default = false)] mine: bool,
    on_pick: EventHandler<String>,
    on_close: EventHandler<()>,
) -> Element {
    let mut probe = use_signal(|| None::<PickerAnchor>);
    let mut pos = use_signal(|| None::<Placement>);
    let anchor_for_effect = anchor.clone();
    use_effect(move || {
        let Some(p) = probe.read().clone() else {
            return;
        };
        let a = anchor_for_effect.clone();
        spawn(async move {
            let (Ok(rect), Ok(vp)) = (
                a.mounted().get_client_rect().await,
                p.mounted().get_client_rect().await,
            ) else {
                return;
            };
            pos.set(Some(picker_placement(
                (rect.origin.x, rect.origin.y, rect.size.width, rect.size.height),
                vp.size.width,
                vp.size.height,
                mine,
            )));
        });
    });
    let style = match *pos.read() {
        Some(p) => format!("left:{}px;top:{}px", p.x.round(), p.y.round()),
        None => "left:-9999px;top:-9999px".to_string(),
    };
    let flipped = match *pos.read() {
        Some(p) => p.flipped_up,
        None => false,
    };
    let cls = if flipped {
        "rx-picker up"
    } else {
        "rx-picker"
    };
    rsx! {
        div {
            // Probe viewport: fixed toàn màn hình, pointer-events none trong
            // CSS; get_client_rect() của nó chính là inner size của webview.
            class: "rx-probe",
            aria_hidden: "true",
            onmounted: move |e| probe.set(Some(PickerAnchor(e.data()))),
        }
        div {
            class: "rx-backdrop",
            aria_hidden: "true",
            onclick: move |_| on_close.call(()),
        }
        div { class: "{cls}", style: "{style}", role: "menu", aria_label: "Chọn cảm xúc",
            for (code, label) in QUICK_REACTIONS {
                button {
                    key: "{code}",
                    class: "rx-btn",
                    role: "menuitem",
                    title: "{label}",
                    aria_label: "{label}",
                    onclick: move |_| on_pick.call((*code).to_string()),
                    ReactionGlyph { code: (*code).to_string(), size: 30u32 }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Pill tổng hợp (bấm được → viewer)
// ---------------------------------------------------------------------------

fn initials_of(name: &str) -> String {
    name.trim()
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_else(|| "?".to_string())
}

/// Pill `👍❤️ 4`: tối đa 3 icon (count desc) + tổng **số người**. Bấm mở
/// ReactionViewer. Pop 220ms mỗi lần total đổi (reducer echo WS) — so sánh tại
/// render-time vì msg là prop clone, không phải signal.
#[component]
pub fn ReactionPill(msg: api::Message, on_view: EventHandler<()>) -> Element {
    let total = reaction_total(&msg);
    let mut prev = use_signal(|| 0usize);
    let mut pop = use_signal(|| false);
    if *prev.peek() != total {
        let first_paint = *prev.peek() == 0;
        prev.set(total);
        // Không pop khi pill mới xuất hiện (lần load history) — chỉ pop khi
        // số người đổi trên pill đang hiện.
        if !first_paint && total > 0 {
            pop.set(true);
            let mut p = pop;
            spawn(async move {
                tokio::time::sleep(Duration::from_millis(PILL_POP_MS)).await;
                p.set(false);
            });
        }
    }
    if total == 0 {
        return rsx! {};
    }
    let top = reaction_preview(&msg, 3);
    let cls = if *pop.read() { "rx-pill pop" } else { "rx-pill" };
    let label = format!("{total} người đã thả cảm xúc · bấm để xem");
    rsx! {
        div { class: "rx-pill-wrap",
            button {
                class: "{cls}",
                title: "{label.clone()}",
                aria_label: "{label}",
                onclick: move |_| on_view.call(()),
                span { class: "rx-pill-icons",
                    for icon in top {
                        ReactionGlyph { key: "{icon}", code: icon, size: 16u32 }
                    }
                }
                span { class: "rx-pill-count", "{total}" }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Viewer modal & nút gỡ
// ---------------------------------------------------------------------------

/// Modal "Biểu cảm": cột trái liệt kê icon + count, cột phải liệt kê người
/// (khởi avatar, tên localized với "(Bạn)", các mã họ đã thả). Data thuần từ
/// `crate::reaction` — không fetch thêm, không reload.
#[component]
pub fn ReactionViewer(
    msg: api::Message,
    self_uid: String,
    peer_name: String,
    group: bool,
    on_close: EventHandler<()>,
) -> Element {
    let groups = reaction_groups(&msg);
    let people = reaction_people(&msg, &self_uid, &peer_name, group);
    let total = reaction_total(&msg);
    rsx! {
        Modal { title: "Biểu cảm".to_string(), on_close,
            div { class: "rx-view",
                aside { class: "rx-view-left", aria_label: "Loại cảm xúc",
                    div { class: "rx-view-row on",
                        span { class: "rx-view-label", "Tất cả" }
                        span { class: "rx-view-count", "{total}" }
                    }
                    for g in groups {
                        div { key: "{g.icon}", class: "rx-view-row",
                            span { class: "rx-view-icon",
                                ReactionGlyph { code: g.icon.clone(), size: 20u32 }
                            }
                            span { class: "rx-view-count", "{g.count}" }
                        }
                    }
                }
                section { class: "rx-view-right", aria_label: "Người đã thả cảm xúc",
                    if people.is_empty() {
                        div { class: "rx-view-empty", "Chưa có ai thả cảm xúc" }
                    }
                    for p in people {
                        div { key: "{p.uid}", class: "rx-person",
                            span { class: "rx-person-av", aria_hidden: "true", "{initials_of(&p.name)}" }
                            span { class: "rx-person-name", title: "{p.name.clone()}", "{p.name}" }
                            span { class: "rx-person-icons",
                                for c in p.codes {
                                    ReactionGlyph { key: "{c}", code: c, size: 18u32 }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// ✕ gỡ cảm xúc — caller **chỉ render khi** `my_reaction(...).is_some()`
/// (Zalo Linux: nút ✕ chỉ hiện khi mình đã thả; gửi mã rỗng để gỡ).
#[component]
pub fn RemoveReactionButton(on_remove: EventHandler<()>) -> Element {
    rsx! {
        button {
            class: "rx-remove",
            title: "Gỡ cảm xúc",
            aria_label: "Gỡ cảm xúc",
            onclick: move |_| on_remove.call(()),
            Icon { name: "close".to_string(), size: 13 }
        }
    }
}

// ---------------------------------------------------------------------------
// Tests (placement thuần + registry)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mo_duoi_can_trai_cho_tin_den() {
        let p = picker_placement((100.0, 300.0, 120.0, 40.0), 1200.0, 800.0, false);
        assert_eq!((p.x, p.y.round() as i32), (100.0, 348));
        assert!(!p.flipped_up);
    }

    #[test]
    fn tin_minh_can_phai_popover() {
        // Anchor lề phải: x = right - W.
        let p = picker_placement((1000.0, 300.0, 120.0, 40.0), 1200.0, 800.0, true);
        assert_eq!(p.x, 1000.0 + 120.0 - PICKER_W);
        assert!(!p.flipped_up);
    }

    #[test]
    fn clamp_le_trai_va_phai() {
        // Tin đến sát mép trái → x tối thiểu EDGE.
        let p = picker_placement((-40.0, 300.0, 60.0, 40.0), 1200.0, 800.0, false);
        assert_eq!(p.x, PICKER_EDGE);
        // Tin mình sát mép phải → không vượt vw - W - EDGE.
        let p = picker_placement((1180.0, 300.0, 40.0, 40.0), 1200.0, 800.0, true);
        assert_eq!(p.x, (1200.0 - PICKER_W - PICKER_EDGE).max(PICKER_EDGE));
        // Cửa sổ hẹp hơn picker → width kẹp về ≥1, x vẫn ≥ EDGE.
        let p = picker_placement((0.0, 0.0, 10.0, 10.0), 200.0, 800.0, false);
        assert!(p.x >= PICKER_EDGE);
    }

    #[test]
    fn flip_len_tren_khi_thieu_cho_duoi() {
        // Anchor sát đáy viewport → lật lên: y = top - H - GAP.
        let p = picker_placement((100.0, 770.0, 120.0, 40.0), 1200.0, 800.0, false);
        assert!(p.flipped_up);
        assert_eq!(p.y.round() as i32, (770.0 - PICKER_H - PICKER_GAP).round() as i32);
        // Quá sát đáy để lật cũng không đủ → kẹp vào vùng khả dụng.
        let p = picker_placement((100.0, 20.0, 120.0, 600.0), 1200.0, 120.0, false);
        assert!(p.flipped_up);
        assert!(p.y >= PICKER_EDGE && p.y <= (120.0 - PICKER_H - PICKER_EDGE).max(PICKER_EDGE));
    }

    #[test]
    fn registry_luu_vit_tri_chuan_hoa_va_loc_ma() {
        // prime chỉ nhận 6 mã reaction, key đã trim; ưu tiên hơn hằng số.
        let e = |code: &str, pos: &str| api::EmojiEntry {
            code: code.to_string(),
            pos: pos.to_string(),
            index: 0,
        };
        prime_reaction_positions(&[
            e(" :-(( ", "10% 20%"),
            e("/-heart", "30% 40%"),
            e(":party:", "99% 99%"), // không phải reaction
            e(":o", ""),             // pos rỗng → bỏ
        ]);
        assert_eq!(reaction_sprite_pos(":-((").as_deref(), Some("10% 20%"));
        assert_eq!(reaction_sprite_pos("/-heart").as_deref(), Some("30% 40%"));
        assert_eq!(reaction_sprite_pos(":o").as_deref(), Some("84% 20%"), "giữ fallback hằng số");
        assert_eq!(reaction_sprite_pos(":party:"), None);
        assert_eq!(reaction_sprite_pos(""), None);
    }

    #[test]
    fn quick_codes_khop_gia_voi_vi_tri_cung() {
        for (code, _) in QUICK_REACTIONS {
            assert!(
                reaction_sprite_pos(norm_icon(code)).is_some(),
                "thiếu vị trí sprite cho {code:?}"
            );
        }
    }

    #[test]
    fn initials_cua_ten() {
        assert_eq!(initials_of("huỳnh tấn"), "H");
        assert_eq!(initials_of("  Lan "), "L");
        assert_eq!(initials_of(""), "?");
        assert_eq!(initials_of("---"), "?");
    }
}
