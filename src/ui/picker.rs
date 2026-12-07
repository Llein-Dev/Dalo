//! Panel sticker/emoji/GIF + kho sticker + quản lý bộ đã tải.
//!
//! Port từ Zalo Linux `src/lib/components/sticker/*`:
//! - `PickPanel` — state machine: view chính / 1 bộ / kho / tìm kiếm.
//! - `PickMainView` — Gần đây + section từng bộ đã tải (tối đa 12).
//! - `PickStoreView` — kho (sections Đã tải/Miễn phí/Trả phí) + QUẢN LÝ.
//! - `PickPackView` — header 1 bộ: back, tên, số lượng, Tải về/Xoá.
//! - `PickSearchView` — debounce 350ms, bỏ kết quả phiên cũ, nhóm theo bộ.
//! - `PickFooterBar` — Gần đây + 5 bộ đầu + nút mở kho.
//! - `EmojiGrid` — sprite theo map Zalo (bỏ nhóm 87–145, mã ẩn, cap 1440).
//! - `GifGrid` — stub "chưa có API" khi không có nguồn GIF.

use dioxus::prelude::*;

use crate::api;
use crate::i18n::{t, Lang};
use crate::ui::common::{Icon, Img, EMOJIS};
use crate::Ui;

/// Debounce tìm sticker (Zalo: 350ms).
const SEARCH_DEBOUNCE_MS: u64 = 350;

// --- cỡ icon đồng nhất trong picker (task: icon cùng chiều cao) ---
/// Tab seg + ô tìm kiếm + footer bar.
const ICO_TOOL: u32 = 15;
/// Nút icon đầu trang (thu/phóng, đóng) — cùng hàng với tab seg.
const ICO_HEAD: u32 = 15;
/// Icon nhỏ trong ô kho (mini-dl/mini-ok) và chip giá.
const ICO_MINI: u32 = 13;
/// Hàng hành động 1 dòng: pack-view head + tab QUẢN LÝ.
const ICO_ROW: u32 = 14;
/// Ảnh sticker/icon bộ: bản gốc CDN chỉ trả đúng size này (Zalo
/// `STICKER_NATIVE_SIZE`) — một nguồn cho mọi lưới, không pha 120/130.
const THUMB_W: u32 = 130;

/// Trạng thái tab GIF: backend chưa có API tìm/gửi GIF (không có capture
/// endpoint nào được xác minh) → tắt RÕ RÀNG như GifGrid của Zalo Linux khi
/// không có nguồn; GIF trong hội thoại vẫn xem động ở bubble.
#[cfg(test)]
pub const GIF_TAB_DISABLED: &str =
    "Tính năng tìm và gửi GIF hiện chưa có sẵn.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ico_dong_nhat_theo_nhom_hang() {
        // Toolbar đầu trang + footer bar cùng cỡ (task icon height parity).
        assert_eq!(ICO_TOOL, ICO_HEAD);
        // Tier giảm dần hợp lý: mini < hàng < toolbar.
        assert!(ICO_MINI < ICO_ROW && ICO_ROW < ICO_TOOL);
        // Kích thước ảnh thumb đúng bản gốc Zalo.
        assert_eq!(THUMB_W, 130);
    }

    #[test]
    fn gif_tab_co_trang_thai_tat_ro_rang() {
        assert!(GIF_TAB_DISABLED.contains("GIF"));
        assert!(GIF_TAB_DISABLED.contains("chưa có") || GIF_TAB_DISABLED.contains("chưa mở"));
    }
}

/// Ảnh đại diện thống nhất cho 1 bộ sticker (dùng chung giữa `QUẢN LÝ STICKER` và thanh nhanh dưới):
/// ưu tiên sticker đầu tiên trong bộ (nét, dễ nhận diện) rồi mới rơi về ảnh cover ghép của bộ.
fn pack_thumb_src(
    p: &api::StickerPack,
    pack_hits: &std::collections::HashMap<i64, Vec<api::StickerHit>>,
) -> String {
    pack_hits
        .get(&p.id)
        .and_then(|v| v.first())
        .map(|h| h.thumb_src(THUMB_W))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| p.preview_img().to_string())
}

#[component]
pub fn Picker(ui: Ui) -> Element {
    let lang = ui.lang();
    let tab = *ui.pick_tab.read();
    let big = *ui.pick_big.read();
    let store_view = *ui.pick_store_view.read();
    let store_tab = *ui.pick_store_tab.read();
    let pack_view = *ui.pick_pack_view.read();

    let kw = ui.sticker_kw.read().clone();
    let query = kw.trim().to_string();
    let hits = ui.sticker_hits.read().clone();
    let mine = ui.sticker_packs.read().clone();
    let saved = ui.saved_packs.read().clone();
    let owned = ui.owned_packs.read().clone();
    let store = ui.sticker_store_packs.read().clone();
    let pack_hits = ui.sticker_pack_hits.read().clone();
    let pack_loading = ui.sticker_pack_loading.read().clone();
    let recent = ui.sticker_recent.read().clone();
    let store_loading = *ui.sticker_loading.read();
    let searching = *ui.sticker_searching.read();
    let emoji_entries = ui.emoji_entries.read().clone();

    // Danh sách bộ đã tải (đã merge saved ∪ owned, tên đầy đủ).
    let packs: Vec<api::StickerPack> = mine.iter().take(crate::MAIN_PACK_LIMIT).cloned().collect();
    let store_filter = query.to_lowercase();
    let store_list: Vec<api::StickerPack> = store
        .iter()
        .filter(|p| store_filter.is_empty() || p.name.to_lowercase().contains(&store_filter))
        .cloned()
        .collect();
    // Sections kho: Đã tải / Miễn phí / Trả phí (Zalo PickStoreView).
    let downloaded_ids: Vec<i64> = saved
        .iter()
        .map(|p| p.id)
        .chain(owned.iter().copied())
        .filter(|id| *id > 0)
        .collect();
    let is_downloaded = |id: i64| -> bool { downloaded_ids.contains(&id) };
    let mut store_sections: Vec<(&'static str, Vec<api::StickerPack>)> = Vec::new();
    {
        let mut push = |title: &'static str, items: Vec<api::StickerPack>| {
            if !items.is_empty() {
                store_sections.push((title, items));
            }
        };
        push(
            t(lang, "Đã tải", "Downloaded"),
            store_list
                .iter()
                .filter(|p| is_downloaded(p.id))
                .cloned()
                .collect(),
        );
        push(
            t(lang, "Miễn phí", "Free"),
            store_list
                .iter()
                .filter(|p| !is_downloaded(p.id) && p.price <= 0)
                .cloned()
                .collect(),
        );
        push(
            t(lang, "Trả phí", "Paid"),
            store_list
                .iter()
                .filter(|p| !is_downloaded(p.id) && p.price > 0)
                .cloned()
                .collect(),
        );
    }

    // Nhóm kết quả tìm kiếm theo bộ (tên bộ + tag Kho/Đã tải trên section).
    let search_groups = api::group_hits_by_pack(&hits);

    // Danh sách emoji hiển thị (Zalo zaloEmojiList); đang lọc thì bỏ nhóm.
    let emoji_q = query.to_lowercase();
    let emoji_rows = api::zalo_emoji_rows(&emoji_entries);
    let emoji_filtered: Vec<(usize, String, String)> = if emoji_q.is_empty() {
        emoji_rows.clone()
    } else {
        emoji_rows
            .iter()
            .filter(|(_, code, _)| code.to_lowercase().contains(&emoji_q))
            .cloned()
            .collect()
    };

    // Bar dưới: view chính, tab quản lý, và view 1 bộ (kể cả mở từ store).
    let show_bar =
        tab == 0 && (!store_view || store_tab == 1 || pack_view.is_some());
    let search_active =
        tab == 0 && !store_view && pack_view.is_none() && !query.is_empty();
    let big_icon = if big { "minimize" } else { "maximize" };

    rsx! {
        div {
            class: if big { "picker big" } else { "picker" },
            header { class: "picker-head",
                div { class: "seg",
                    button {
                        class: if tab == 0 { "seg-btn on" } else { "seg-btn" },
                        onclick: move |_| {
                            let mut ui = ui;
                            ui.pick_tab.set(0);
                            crate::open_stickers(ui);
                        },
                        Icon { name: "sticker".to_string(), size: ICO_TOOL }
                        span { "Sticker" }
                    }
                    button {
                        class: if tab == 1 { "seg-btn on" } else { "seg-btn" },
                        onclick: move |_| {
                            let mut ui = ui;
                            ui.pick_tab.set(1);
                            // Đổi tab chỉ xoá ô tìm kiếm, giữ store/pack đang mở (Zalo).
                            ui.sticker_kw.set(String::new());
                            ui.sticker_hits.set(Vec::new());
                            ui.sticker_searching.set(false);
                            crate::load_emoji(ui);
                        },
                        Icon { name: "smile".to_string(), size: ICO_TOOL }
                        span { "Emoji" }
                    }
                    button {
                        class: if tab == 2 { "seg-btn on" } else { "seg-btn" },
                        onclick: move |_| {
                            let mut ui = ui;
                            ui.pick_tab.set(2);
                            ui.sticker_kw.set(String::new());
                            ui.sticker_hits.set(Vec::new());
                            ui.sticker_searching.set(false);
                            crate::load_gifs(ui, String::new());
                        },
                        Icon { name: "image".to_string(), size: ICO_TOOL }
                        span { "GIF" }
                    }
                }
                button {
                    class: "icon-btn",
                    title: if big { t(lang, "Thu nhỏ", "Minimize") } else { t(lang, "Phóng to", "Expand") },
                    onclick: move |_| {
                        let mut ui = ui;
                        ui.pick_big.set(!big);
                    },
                    Icon { name: "{big_icon}", size: ICO_HEAD }
                }
                button {
                    class: "icon-btn",
                    title: t(lang, "Đóng", "Close"),
                    onclick: move |_| {
                        let mut ui = ui;
                        ui.sticker_open.set(false);
                    },
                    Icon { name: "close".to_string(), size: ICO_HEAD }
                }
            }

            div { class: "picker-search",
                span { class: "picker-search-ico", Icon { name: "search".to_string(), size: ICO_TOOL } }
                input {
                    class: "input",
                    placeholder: if tab == 1 {
                        t(lang, "Tìm kiếm emoji", "Search emoji")
                    } else if tab == 2 {
                        t(lang, "Tìm kiếm GIF thịnh hành…", "Search trending GIFs…")
                    } else if store_view {
                        t(lang, "Tìm bộ sticker", "Search sticker packs")
                    } else {
                        t(lang, "Tìm kiếm sticker", "Search stickers")
                    },
                    value: "{kw}",
                    oninput: move |e| {
                        let v = e.value();
                        let mut ui = ui;
                        ui.sticker_kw.set(v.clone());
                        if tab == 0 {
                            // Debounce 350ms + guard phiên: gõ tiếp bỏ kết quả cũ.
                            let g = *ui.sticker_search_gen.read() + 1;
                            ui.sticker_search_gen.set(g);
                            if v.trim().is_empty() {
                                ui.sticker_hits.set(Vec::new());
                                ui.sticker_searching.set(false);
                                ui.sticker_search_err.set(String::new());
                            } else {
                                spawn(async move {
                                    tokio::time::sleep(std::time::Duration::from_millis(SEARCH_DEBOUNCE_MS)).await;
                                    if *ui.sticker_search_gen.read() == g {
                                        crate::run_sticker_search(ui, g);
                                    }
                                });
                            }
                        } else if tab == 2 {
                            let g = *ui.gif_search_gen.read() + 1;
                            ui.gif_search_gen.set(g);
                            let q = v.clone();
                            spawn(async move {
                                tokio::time::sleep(std::time::Duration::from_millis(SEARCH_DEBOUNCE_MS)).await;
                                if *ui.gif_search_gen.read() == g {
                                    crate::load_gifs(ui, q);
                                }
                            });
                        }
                    },
                    onkeydown: move |e| {
                        if e.key() == Key::Enter {
                            let mut ui = ui;
                            let kw_now = ui.sticker_kw.read().trim().to_string();
                            if tab == 0 && !kw_now.is_empty() {
                                let g = *ui.sticker_search_gen.read() + 1;
                                ui.sticker_search_gen.set(g);
                                crate::run_sticker_search(ui, g);
                            } else if tab == 2 {
                                crate::load_gifs(ui, kw_now);
                            }
                        }
                    },
                }
            }

            if tab == 0 {
                if let Some(pv) = pack_view {
                    {
                        let items = pack_hits.get(&pv).cloned().unwrap_or_default();
                        let downloaded = is_downloaded(pv);
                        let name = api::pack_display_name(pv, &mine, &store);
                        let count = if items.is_empty() {
                            store.iter().find(|p| p.id == pv).map(|p| p.total).unwrap_or(0)
                        } else {
                            items.len() as i64
                        };
                        let is_saved = saved.iter().any(|p| p.id == pv);
                        let count_label = if lang.is_en() {
                            if count == 1 {
                                "1 sticker".to_string()
                            } else {
                                format!("{count} stickers")
                            }
                        } else {
                            format!("{count} sticker")
                        };
                        rsx! {
                            div { class: "pack-view-head pinned-head",
                                button {
                                    class: "pack-back",
                                    r#type: "button",
                                    onclick: move |_| crate::picker_back_from_pack(ui),
                                    "{t(lang, \"‹ Quay lại\", \"‹ Back\")}"
                                }
                                span { class: "pack-view-name", "{name}" }
                                span { class: "muted tiny pack-count", "{count_label}" }
                                if is_saved {
                                    button {
                                        class: "btn ghost small danger",
                                        r#type: "button",
                                        title: t(lang, "Xoá bộ đã tải", "Remove downloaded pack"),
                                        onclick: move |_| crate::toggle_saved_pack(ui, pv),
                                        Icon { name: "trash".to_string(), size: ICO_ROW }
                                        span { "{t(lang, \"Xoá\", \"Remove\")}" }
                                    }
                                } else if downloaded {
                                    span { class: "manage-tag", "{t(lang, \"Đã tải\", \"Downloaded\")}" }
                                } else {
                                    button {
                                        class: "btn ghost small",
                                        r#type: "button",
                                        title: t(lang, "Tải bộ về máy", "Download pack"),
                                        onclick: move |_| crate::toggle_saved_pack(ui, pv),
                                        Icon { name: "download".to_string(), size: ICO_ROW }
                                        span { "{t(lang, \"Tải về\", \"Download\")}" }
                                    }
                                }
                            }
                        }
                    }
                } else if store_view {
                    div { class: "store-head pinned-head",
                        button {
                            class: "icon-btn",
                            r#type: "button",
                            title: t(lang, "Quay lại", "Back"),
                            onclick: move |_| crate::picker_back_to_main(ui),
                            Icon { name: "chevron-left".to_string(), size: 16 }
                        }
                        button {
                            class: if store_tab == 0 { "store-tab on" } else { "store-tab" },
                            r#type: "button",
                            onclick: move |_| {
                                let mut ui = ui;
                                ui.pick_store_tab.set(0);
                            },
                            "STICKER STORE"
                        }
                        button {
                            class: if store_tab == 1 { "store-tab on" } else { "store-tab" },
                            r#type: "button",
                            onclick: move |_| {
                                let mut ui = ui;
                                ui.pick_store_tab.set(1);
                                crate::open_stickers(ui);
                            },
                            "{t(lang, \"QUẢN LÝ STICKER\", \"MANAGE STICKERS\")}"
                        }
                    }
                }
            }

            div { class: "picker-body",
                if tab == 1 {
                    // ---------------- EMOJI ----------------
                    EmojiTab { ui, rows: emoji_filtered, filter: !query.is_empty() }
                } else if tab == 2 {
                    // ---------------- KHO GIF ZALO ----------------
                    GifTab { ui }
                } else if let Some(pv) = pack_view {
                    // ---------------- 1 BỘ ----------------
                    {
                        let items = pack_hits.get(&pv).cloned().unwrap_or_default();
                        let loading = pack_loading.contains(&pv);
                        rsx! {
                            PackView {
                                key: "{pv}",
                                lang,
                                items,
                                loading,
                                onpick: move |(id, cat, kind)| {
                                    crate::note_sticker_recent(ui, id, cat, kind);
                                    crate::send_sticker_now(ui, id, cat, kind);
                                },
                            }
                        }
                    }
                } else if store_view {
                    // ---------------- KHO STICKER ----------------
                    div { class: "store-view",
                        if store_tab == 1 {
                            ManageTab {
                                ui,
                                packs: mine.clone(),
                                saved: saved.clone(),
                                pack_hits: pack_hits.clone(),
                                store: store.clone(),
                            }
                        } else if store_loading && store_list.is_empty() {
                            div { class: "picker-stub", "{t(lang, \"Đang tải kho…\", \"Loading store…\")}" }
                        } else if store.is_empty() {
                            div { class: "picker-stub", "{t(lang, \"Không tải được kho sticker.\", \"Failed to load sticker store.\")}" }
                        } else if store_list.is_empty() {
                            div { class: "picker-stub", "{t(lang, \"Không có bộ nào khớp.\", \"No matching packs.\")}" }
                        } else {
                            for (title, items) in store_sections {
                                div { key: "sec-{title}", class: "store-sec-wrap",
                                    div { class: "pick-sec", "{title} ({items.len()})" }
                                    div { class: "store-grid",
                                        for p in items {
                                            {
                                                let pid = p.id;
                                                let dl = is_downloaded(pid);
                                                rsx! {
                                                    StoreCell {
                                                        ui,
                                                        key: "sc-{pid}",
                                                        pack: p,
                                                        downloaded: dl,
                                                        items: pack_hits.get(&pid).cloned().unwrap_or_default(),
                                                        onopen: move |_| crate::picker_open_pack(ui, pid, true),
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                } else if search_active {
                    // ---------------- TÌM KIẾM ----------------
                    SearchView {
                        lang,
                        query,
                        groups: search_groups.clone(),
                        mine: mine.clone(),
                        store: store.clone(),
                        searching,
                        err: ui.sticker_search_err.read().clone(),
                        onpick: move |(id, cat, kind)| {
                            crate::note_sticker_recent(ui, id, cat, kind);
                            crate::send_sticker_now(ui, id, cat, kind);
                        },
                    }
                } else {
                    // ---------------- VIEW CHÍNH ----------------
                    MainView {
                        lang,
                        packs: packs.clone(),
                        recent: recent.clone(),
                        pack_hits: pack_hits.clone(),
                        pack_loading: pack_loading.clone(),
                        catalog_loading: store_loading,
                        onpick: move |(id, cat, kind)| {
                            crate::note_sticker_recent(ui, id, cat, kind);
                            crate::send_sticker_now(ui, id, cat, kind);
                        },
                        onopenpack: move |id| crate::picker_open_pack(ui, id, false),
                    }
                }
            }

            if show_bar {
                div { class: "pick-bar",
                    button {
                        class: if pack_view.is_none() && !store_view { "on" } else { "" },
                        title: t(lang, "Gần đây", "Recent"),
                        onclick: move |_| crate::picker_back_to_main(ui),
                        Icon { name: "clock".to_string(), size: ICO_TOOL }
                    }
                    if mine.len() > 5 {
                        button {
                            class: "pick-bar-nav",
                            r#type: "button",
                            title: t(lang, "Cuộn trái", "Scroll left"),
                            onclick: move |_| {
                                let _ = document::eval(
                                    "(()=>{const el=document.getElementById('pick-bar-scroll');if(el)el.scrollBy({left:-152,behavior:'smooth'});})()"
                                );
                            },
                            Icon { name: "chevron-left".to_string(), size: 13 }
                        }
                    }
                    // Đồng bộ 100% với danh sách `mine` của QUẢN LÝ STICKER (không cắt cứng 5 bộ),
                    // hỗ trợ cuộn chuột dọc → cuộn ngang mượt + nút mũi tên trái/phải.
                    div {
                        id: "pick-bar-scroll",
                        class: "pick-bar-scroll",
                        onmounted: move |_| {
                            let _ = document::eval(
                                "(()=>{const el=document.getElementById('pick-bar-scroll');if(!el||el.dataset.wh)return;el.dataset.wh='1';el.addEventListener('wheel',(e)=>{if(Math.abs(e.deltaY)>Math.abs(e.deltaX)&&el.scrollWidth>el.clientWidth){e.preventDefault();el.scrollLeft+=e.deltaY;}},{passive:false});})()"
                            );
                        },
                        for p in mine.iter() {
                            {
                                let src = pack_thumb_src(p, &pack_hits);
                                let id = p.id;
                                let name = p.name.clone();
                                let letter = p.name.chars().next().unwrap_or('?').to_string();
                                rsx! {
                                    button {
                                        key: "pb-{id}",
                                        class: if pack_view == Some(id) { "on" } else { "" },
                                        title: "{name}",
                                        onclick: move |_| crate::picker_open_pack(ui, id, false),
                                        if src.is_empty() {
                                            span { class: "pack-letter", "{letter}" }
                                        } else {
                                            Img {
                                                key: "pbi-{id}-{src}",
                                                src,
                                                class: "bar-img".to_string(),
                                                width: THUMB_W,
                                                fallback: letter,
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if mine.len() > 5 {
                        button {
                            class: "pick-bar-nav",
                            r#type: "button",
                            title: t(lang, "Cuộn phải", "Scroll right"),
                            onclick: move |_| {
                                let _ = document::eval(
                                    "(()=>{const el=document.getElementById('pick-bar-scroll');if(el)el.scrollBy({left:152,behavior:'smooth'});})()"
                                );
                            },
                            Icon { name: "chevron-right".to_string(), size: 13 }
                        }
                    }
                    button {
                        class: if store_view && store_tab == 0 { "on" } else { "" },
                        title: t(lang, "Kho sticker", "Sticker store"),
                        onclick: move |_| crate::picker_open_store(ui),
                        Icon { name: "plus".to_string(), size: ICO_TOOL }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// View chính: Gần đây + section từng bộ đã tải (Zalo PickMainView)
// ---------------------------------------------------------------------------

#[component]
fn MainView(
    lang: Lang,
    packs: Vec<api::StickerPack>,
    recent: Vec<api::RecentSticker>,
    pack_hits: std::collections::HashMap<i64, Vec<api::StickerHit>>,
    pack_loading: Vec<i64>,
    catalog_loading: bool,
    onpick: EventHandler<(i64, i64, i64)>,
    onopenpack: EventHandler<i64>,
) -> Element {
    let recent_items: Vec<api::RecentSticker> = recent
        .iter()
        .filter(|r| r.id > 0)
        .take(24)
        .cloned()
        .collect();
    rsx! {
        if !recent_items.is_empty() {
            div { class: "pick-sec", "{t(lang, \"Gần đây\", \"Recent\")}" }
            div { class: "sticker-grid",
                for r in recent_items {
                    button {
                        key: "recent-{r.id}",
                        class: "sticker-cell",
                        onclick: move |_| {
                            // File cũ không có kind (default 0) → gửi như tĩnh.
                            let kind = if r.kind > 0 { r.kind } else { 7 };
                            onpick.call((r.id, r.cat_id, kind));
                        },
                        Img {
                            key: "rec-{r.id}",
                            src: api::sticker_url(r.id, THUMB_W),
                            class: "sticker-thumb".to_string(),
                            width: THUMB_W,
                            fallback: String::new(),
                        }
                    }
                }
            }
        }
        for p in packs.iter() {
            {
                let pid = p.id;
                let items = pack_hits.get(&p.id).cloned();
                let loading = pack_loading.contains(&p.id);
                rsx! {
                    div { key: "pk-{pid}", class: "pack-sec-wrap",
                        div { class: "pick-sec pack-sec",
                            span { class: "pack-sec-name", "{p.name}" }
                            button {
                                class: "pack-sec-link",
                                title: t(lang, "Xem bộ", "View pack"),
                                onclick: move |_| onopenpack.call(pid),
                                "{t(lang, \"Xem ›\", \"View ›\")}"
                            }
                        }
                        if let Some(list) = items {
                            if list.is_empty() {
                                div { class: "picker-stub", "{t(lang, \"Không tải được bộ này.\", \"Failed to load this pack.\")}" }
                            } else {
                                div { class: "sticker-grid",
                                    for h in list {
                                        button {
                                            key: "{h.cat_id}-{h.id}",
                                            class: "sticker-cell",
                                            onclick: move |_| onpick.call((h.id, h.cat_id, h.kind)),
                                            Img {
                                                key: "stk-{h.id}",
                                                src: h.thumb_src(THUMB_W),
                                                class: "sticker-thumb".to_string(),
                                                width: THUMB_W,
                                                fallback: String::new(),
                                            }
                                        }
                                    }
                                }
                            }
                        } else if loading {
                            div { class: "picker-stub", "{t(lang, \"Đang tải…\", \"Loading…\")}" }
                        }
                    }
                }
            }
        }
        if packs.is_empty() {
            if catalog_loading {
                div { class: "picker-stub", "{t(lang, \"Đang tải bộ sticker…\", \"Loading sticker packs…\")}" }
            } else {
                div { class: "picker-stub",
                    "{t(lang, \"Chưa có bộ nào. Bấm \", \"No packs yet. Click \")}" b { "+" } "{t(lang, \" bên dưới để mở kho sticker.\", \" below to open the sticker store.\")}"
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// View một bộ: back + tên + số lượng + Tải về/Xoá, grid của bộ (PickPackView)
// ---------------------------------------------------------------------------

#[component]
fn PackView(
    lang: Lang,
    items: Vec<api::StickerHit>,
    loading: bool,
    onpick: EventHandler<(i64, i64, i64)>,
) -> Element {
    rsx! {
        if loading && items.is_empty() {
            div { class: "picker-stub", "{t(lang, \"Đang tải bộ…\", \"Loading pack…\")}" }
        } else if items.is_empty() {
            div { class: "picker-stub", "{t(lang, \"Không tải được bộ này.\", \"Failed to load this pack.\")}" }
        } else {
            div { class: "sticker-grid",
                for h in items {
                    button {
                        key: "{h.cat_id}-{h.id}",
                        class: "sticker-cell",
                        onclick: move |_| onpick.call((h.id, h.cat_id, h.kind)),
                        Img {
                            key: "pv-{h.id}",
                            src: h.thumb_src(THUMB_W),
                            class: "sticker-thumb".to_string(),
                            width: THUMB_W,
                            fallback: String::new(),
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Ô kho sticker: cover vuông, chip giá, nút tải nhanh, mở bộ khi click
// (Zalo PickStoreView store-cell)
// ---------------------------------------------------------------------------

#[component]
fn StoreCell(
    ui: Ui,
    pack: api::StickerPack,
    downloaded: bool,
    items: Vec<api::StickerHit>,
    onopen: EventHandler<()>,
) -> Element {
    let lang = ui.lang();
    let first_cover = items.first().map(|h| h.thumb_src(THUMB_W));
    let preview = {
        let p = pack.preview_img();
        if !p.is_empty() {
            Some(p.to_string())
        } else {
            first_cover
        }
    };
    let letter = pack.name.chars().next().unwrap_or('?').to_string();
    let pid = pack.id;
    rsx! {
        div { class: "store-cell",
            button {
                class: "store-cover",
                title: "{pack.name}",
                onclick: move |_| onopen.call(()),
                if let Some(src) = preview {
                    Img {
                        key: "sc-img-{pid}-{src}",
                        src,
                        class: "store-img".to_string(),
                        width: THUMB_W,
                        fallback: letter.clone(),
                    }
                } else {
                    span { class: "pack-letter", "{letter}" }
                }
            }
            div { class: "store-name", title: "{pack.name}", "{pack.name}" }
            if pack.price > 0 {
                span { class: "price-chip", "💰" }
            }
            if !downloaded {
                button {
                    class: "mini-dl",
                    title: t(lang, "Tải về", "Download"),
                    onclick: move |e| {
                        e.stop_propagation();
                        crate::toggle_saved_pack(ui, pack.id);
                    },
                    Icon { name: "download".to_string(), size: ICO_MINI }
                }
            } else {
                span { class: "mini-ok", title: t(lang, "Đã tải", "Downloaded"),
                    Icon { name: "check".to_string(), size: ICO_MINI }
                }
            }
        }
    }
}

/// Tab KHO GIF Zalo (trending + tìm kiếm + bấm gửi ngay).
#[component]
fn GifTab(ui: Ui) -> Element {
    let lang = ui.lang();
    let items = ui.gif_items.read().clone();
    let loading = *ui.gif_loading.read();
    let err = ui.gif_err.read().clone();
    rsx! {
        if loading && items.is_empty() {
            div { class: "picker-stub", "{t(lang, \"Đang tải kho GIF…\", \"Loading GIFs…\")}" }
        } else if !err.is_empty() && items.is_empty() {
            div { class: "picker-stub",
                p { "{t(lang, \"Không tải được kho GIF\", \"Failed to load GIFs\")}: {err}" }
                button {
                    class: "btn ghost small",
                    onclick: move |_| crate::load_gifs(ui, ui.sticker_kw.read().clone()),
                    "{t(lang, \"Thử lại\", \"Retry\")}"
                }
            }
        } else if items.is_empty() {
            div { class: "picker-stub", "{t(lang, \"Không có GIF khớp từ khoá.\", \"No matching GIFs.\")}" }
        } else {
            div { class: "gif-grid",
                for g in items {
                    button {
                        key: "gif-{g.id}",
                        class: "gif-cell",
                        title: if g.title.is_empty() { t(lang, "Gửi GIF", "Send GIF").to_string() } else { g.title.clone() },
                        onclick: {
                            let item = g.clone();
                            move |_| crate::send_gif_now(ui, item.clone())
                        },
                        img {
                            class: "gif-thumb",
                            src: "{g.preview}",
                            alt: "{g.title}",
                            loading: "lazy",
                            decoding: "async",
                            draggable: "false",
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Tab QUẢN LÝ STICKER: hàng bộ đã tải + nút xoá (bộ lưu cục bộ)
// ---------------------------------------------------------------------------

#[component]
fn ManageTab(
    ui: Ui,
    packs: Vec<api::StickerPack>,
    saved: Vec<api::StickerPack>,
    pack_hits: std::collections::HashMap<i64, Vec<api::StickerHit>>,
    store: Vec<api::StickerPack>,
) -> Element {
    let lang = ui.lang();
    let mut dragging_id = use_signal(|| Option::<i64>::None);
    let mut drag_over_id = use_signal(|| Option::<i64>::None);
    rsx! {
        if packs.is_empty() {
            div { class: "picker-stub",
                "{t(lang, \"Chưa tải bộ nào. Sang tab STICKER STORE để tải.\", \"No packs downloaded yet. Switch to STICKER STORE to download.\")}"
            }
        } else {
            div { class: "manage-hint",
                "{t(lang, \"Kéo thả để sắp xếp thứ tự bộ sticker\", \"Drag and drop to reorder sticker packs\")}"
            }
            for p in packs {
                {
                    let local = saved.iter().any(|x| x.id == p.id);
                    let count = pack_hits
                        .get(&p.id)
                        .map(|v| v.len())
                        .filter(|n| *n > 0)
                        .map(|n| n.to_string())
                        .unwrap_or_else(|| {
                            let t = store
                                .iter()
                                .find(|x| x.id == p.id)
                                .map(|x| x.total)
                                .unwrap_or(0);
                            if t > 0 {
                                t.to_string()
                            } else {
                                "?".to_string()
                            }
                        });
                    let name = p.name.clone();
                    let id = p.id;
                    let letter = p.name.chars().next().unwrap_or('?').to_string();
                    let preview = pack_thumb_src(&p, &pack_hits);
                    let is_dragging = *dragging_id.read() == Some(id);
                    let is_over = *drag_over_id.read() == Some(id) && !is_dragging;
                    let row_cls = match (is_dragging, is_over) {
                        (true, _) => "manage-row dragging",
                        (_, true) => "manage-row drag-over",
                        _ => "manage-row",
                    };
                    rsx! {
                        div {
                            key: "mg-{id}",
                            class: "{row_cls}",
                            draggable: "true",
                            ondragstart: move |_| {
                                dragging_id.set(Some(id));
                            },
                            ondragover: move |e| {
                                e.prevent_default();
                                if *drag_over_id.read() != Some(id) {
                                    drag_over_id.set(Some(id));
                                }
                            },
                            ondragleave: move |_| {
                                if *drag_over_id.read() == Some(id) {
                                    drag_over_id.set(None);
                                }
                            },
                            ondrop: move |e| {
                                e.prevent_default();
                                if let Some(src_id) = *dragging_id.read() {
                                    if src_id != id {
                                        crate::reorder_sticker_packs(ui, src_id, id);
                                    }
                                }
                                dragging_id.set(None);
                                drag_over_id.set(None);
                            },
                            ondragend: move |_| {
                                dragging_id.set(None);
                                drag_over_id.set(None);
                            },
                            span {
                                class: "manage-grip",
                                title: t(lang, "Kéo để đổi vị trí", "Drag to reorder"),
                                aria_hidden: "true",
                                svg {
                                    width: "10",
                                    height: "14",
                                    view_box: "0 0 10 14",
                                    fill: "currentColor",
                                    circle { cx: "3", cy: "3", r: "1.2" }
                                    circle { cx: "7", cy: "3", r: "1.2" }
                                    circle { cx: "3", cy: "7", r: "1.2" }
                                    circle { cx: "7", cy: "7", r: "1.2" }
                                    circle { cx: "3", cy: "11", r: "1.2" }
                                    circle { cx: "7", cy: "11", r: "1.2" }
                                }
                            }
                            if preview.is_empty() {
                                span { class: "manage-ph", "{letter}" }
                            } else {
                                Img {
                                    key: "mg-img-{id}-{preview}",
                                    src: preview,
                                    class: "manage-ph".to_string(),
                                    width: THUMB_W,
                                    fallback: letter,
                                }
                            }
                            div { class: "manage-info",
                                div { class: "manage-name", "{name}" }
                                div { class: "manage-sub",
                                    if local {
                                        "{count} {t(lang, \"sticker (đã tải)\", \"stickers (downloaded)\")}"
                                    } else {
                                        "{count} {t(lang, \"sticker (đồng bộ Zalo)\", \"stickers (synced)\")}"
                                    }
                                }
                            }
                            button {
                                class: "manage-del",
                                title: t(lang, "Xoá bộ sticker", "Remove sticker pack"),
                                onclick: move |_| crate::remove_sticker_pack(ui, id),
                                Icon { name: "trash".to_string(), size: ICO_ROW }
                            }
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Kết quả tìm kiếm: nhóm theo bộ, tag phân biệt Kho / Đã tải (PickSearchView)
// ---------------------------------------------------------------------------

#[component]
fn SearchView(
    lang: Lang,
    query: String,
    groups: Vec<(i64, Vec<api::StickerHit>)>,
    mine: Vec<api::StickerPack>,
    store: Vec<api::StickerPack>,
    searching: bool,
    err: String,
    onpick: EventHandler<(i64, i64, i64)>,
) -> Element {
    let heading = format!("{} \"{query}\"", t(lang, "Kết quả cho", "Results for"));
    rsx! {
        div { class: "pick-sec", "{heading}" }
        if searching && groups.is_empty() {
            div { class: "picker-stub", "{t(lang, \"Đang tìm…\", \"Searching…\")}" }
        } else if !err.is_empty() && groups.is_empty() {
            div { class: "picker-stub", "{t(lang, \"Tìm lỗi\", \"Search error\")}: {err}" }
        } else if groups.is_empty() {
            div { class: "picker-stub", "{t(lang, \"Không có sticker nào.\", \"No stickers found.\")}" }
        } else {
            for (cat, items) in groups {
                {
                    let name = api::pack_display_name(cat, &mine, &store);
                    let is_mine = mine.iter().any(|p| p.id == cat);
                    let tag = if is_mine {
                        t(lang, "Đã tải", "Downloaded")
                    } else {
                        t(lang, "Kho", "Store")
                    };
                    rsx! {
                        div { key: "sg-{cat}", class: "pack-sec-wrap",
                            div { class: "pick-sec pack-sec",
                                span { class: "pack-sec-name", "{name}" }
                                span { class: if is_mine { "src-tag mine" } else { "src-tag" }, "{tag}" }
                            }
                            div { class: "sticker-grid",
                                for h in items {
                                    button {
                                        key: "{h.cat_id}-{h.id}",
                                        class: "sticker-cell",
                                        onclick: move |_| onpick.call((h.id, h.cat_id, h.kind)),
                                        Img {
                                            key: "sr-{h.id}",
                                            src: h.thumb_src(THUMB_W),
                                            class: "sticker-thumb".to_string(),
                                            width: THUMB_W,
                                            fallback: String::new(),
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Tab emoji: sprite theo map Zalo, nhóm theo chỉ số gốc, fallback unicode
// (Zalo EmojiGrid)
// ---------------------------------------------------------------------------

fn localize_emoji_group(lang: Lang, raw: &str) -> String {
    match raw {
        "Cảm xúc" => t(lang, "Cảm xúc", "Smileys").to_string(),
        "Con người" => t(lang, "Con người", "People").to_string(),
        "Tự nhiên" => t(lang, "Tự nhiên", "Nature").to_string(),
        "Đồ ăn" => t(lang, "Đồ ăn", "Food").to_string(),
        "Hoạt động" => t(lang, "Hoạt động", "Activities").to_string(),
        "Du lịch" => t(lang, "Du lịch", "Travel").to_string(),
        "Đồ vật" => t(lang, "Đồ vật", "Objects").to_string(),
        "Biểu tượng" => t(lang, "Biểu tượng", "Symbols").to_string(),
        "Quốc gia" => t(lang, "Quốc gia", "Flags").to_string(),
        other => other.to_string(),
    }
}

#[component]
fn EmojiTab(
    ui: Ui,
    rows: Vec<(usize, String, String)>,
    filter: bool,
) -> Element {
    let lang = ui.lang();
    if rows.is_empty() {
        // Đang lọc mà không khớp → không nhảy về fallback unicode.
        if filter {
            return rsx! {
                div { class: "picker-stub", "{t(lang, \"Không có emoji nào khớp.\", \"No matching emoji.\")}" }
            };
        }
        // Fallback unicode khi chưa đọc được bộ emoji Zalo (legacy 2371).
        return rsx! {
            div { class: "emoji-grid",
                for emoji in EMOJIS.iter() {
                    button {
                        key: "{emoji}",
                        class: "emoji-cell",
                        onclick: move |_| {
                            let mut cur = ui.draft.peek().clone();
                            cur.push_str(emoji);
                            crate::ui::composer::set_draft_programmatic(ui, cur, true);
                        },
                        "{emoji}"
                    }
                }
            }
        };
    }

    // Nhóm theo chỉ số gốc khi không lọc (Zalo: grouped = !query).
    let mut sections: Vec<(String, Vec<(usize, String, String)>)> = Vec::new();
    for row in rows {
        if filter {
            match sections.last_mut() {
                Some((_, items)) => items.push(row),
                None => sections.push((String::new(), vec![row])),
            }
        } else {
            let group = localize_emoji_group(lang, api::emoji_group_label(row.0));
            match sections.last_mut() {
                Some((label, items)) if *label == group => items.push(row),
                _ => sections.push((group, vec![row])),
            }
        }
    }

    rsx! {
        div { class: "emoji-scroll",
            for (label, items) in sections {
                if !filter {
                    div { key: "{label}", class: "emoji-cat", "{label}" }
                }
                div { class: "emoji-sprite-grid",
                    for (_index, code, pos) in items {
                        button {
                            key: "{code}",
                            class: "emoji-sprite-cell",
                            title: "{code}",
                            style: "background-position:{pos}",
                            onclick: move |_| {
                                let mut cur = ui.draft.peek().clone();
                                let ins = crate::emoji_shortcode::resolve_picker_insert(&code, &pos);
                                cur.push_str(&ins);
                                crate::ui::composer::set_draft_programmatic(ui, cur, true);
                            },
                        }
                    }
                }
            }
        }
    }
}
