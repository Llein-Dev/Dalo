//! Productivity Hub (Productivity Layer for Zalo) trên GPUI:
//! - Tab 0: Clipboard History (lưu lịch sử copy, ghim mẫu hay dùng, chèn nhanh vào chat)
//! - Tab 1: Smart Reminders (nhắc việc cục bộ gắn hội thoại, hẹn nhanh +15p/+1h/+3h/8h sáng mai)
//! - Tab 2: Global File Explorer (duyệt & lọc toàn bộ tệp/ảnh/tài liệu đã tải từ mọi hội thoại)

use gpui::prelude::*;
use gpui::{
    div, px, AnyElement, Context, ElementId, Entity, FontWeight, Render, SharedString,
    Subscription, Window,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::Sizable as _;

use crate::app::{chat_actions, productivity, AppStore};
use crate::i18n::{t, Lang};
use crate::ui::icons::{icon, IconKind};
use crate::ui::theme::{palette, Palette};

pub struct ProductivityView {
    store: Entity<AppStore>,
    search_input: Entity<InputState>,
    draft_input: Entity<InputState>,
    _subs: Vec<Subscription>,
}

impl ProductivityView {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Tìm trong tiện ích…")
        });
        let draft_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Nhập nội dung nhắc việc hoặc mẫu câu…")
        });
        let s1 = cx.subscribe(&search_input, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        let s2 = cx.subscribe(&draft_input, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        let s3 = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            search_input,
            draft_input,
            _subs: vec![s1, s2, s3],
        }
    }
}

fn tab_pill(
    id: &'static str,
    kind: IconKind,
    label: &'static str,
    count: usize,
    active: bool,
    pal: Palette,
    on_click: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(8.0))
        .bg(if active { pal.accent_soft } else { pal.surface })
        .border_1()
        .border_color(if active { pal.mine_border } else { pal.border })
        .flex()
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .hover(move |s| s.bg(if active { pal.accent_soft } else { pal.surface2 }))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_click(window, cx);
        })
        .child(icon(
            kind,
            14.0,
            if active { pal.accent_fg } else { pal.muted },
        ))
        .child(
            div()
                .text_size(px(12.5))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if active { pal.text } else { pal.text2 })
                .child(label),
        )
        .when(count > 0, |d| {
            d.child(
                div()
                    .px(px(5.0))
                    .py(px(1.0))
                    .rounded(px(999.0))
                    .bg(pal.surface2)
                    .text_size(px(10.5))
                    .text_color(pal.muted)
                    .child(count.to_string()),
            )
        })
        .into_any_element()
}

fn quick_chip(
    id: &'static str,
    label: &'static str,
    active: bool,
    pal: Palette,
    on_click: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .px(px(10.0))
        .py(px(4.5))
        .rounded(px(7.0))
        .bg(if active { pal.accent_soft } else { pal.surface })
        .border_1()
        .border_color(if active { pal.mine_border } else { pal.border })
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if active { pal.accent_fg } else { pal.text2 })
        .cursor_pointer()
        .hover(move |s| s.bg(pal.surface2))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_click(window, cx);
        })
        .child(label)
        .into_any_element()
}

impl Render for ProductivityView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (
            lang,
            theme_name,
            prod_tab,
            clips,
            rems,
            files,
            file_filter,
            rem_thread,
            has_active_chat,
            loaded_gen,
            sess_gen,
        ) = {
            let s = self.store.read(cx);
            (
                s.lang(),
                s.shell_settings.theme.clone(),
                s.prod_tab,
                s.clipboard_items.clone(),
                s.local_reminders.clone(),
                s.explorer_files.clone(),
                s.prod_file_filter,
                s.prod_reminder_thread.clone(),
                s.active.is_some(),
                s.prod_loaded_gen,
                s.session_gen,
            )
        };

        if loaded_gen != sess_gen {
            productivity::refresh_all(self.store.clone(), cx);
        }

        let pal = palette(&theme_name);
        let q = self.search_input.read(cx).value().trim().to_lowercase();
        let pending_rems = rems.iter().filter(|r| !r.done).count();

        let st_t0 = self.store.clone();
        let st_t1 = self.store.clone();
        let st_t2 = self.store.clone();
        let st_ref = self.store.clone();

        // Header cố định gọn sạch
        let header = div()
            .w_full()
            .px(px(20.0))
            .py(px(14.0))
            .bg(pal.bg2)
            .border_b_1()
            .border_color(pal.line_soft)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(icon(IconKind::CheckSquare, 18.0, pal.accent_fg))
                            .child(
                                div()
                                    .text_size(px(16.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(pal.text)
                                    .child(t(lang, "Tiện ích làm việc", "Productivity Hub")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .w(px(240.0))
                                    .child(Input::new(&self.search_input).small()),
                            )
                            .child(quick_chip(
                                "prod-refresh",
                                t(lang, "Làm mới", "Refresh"),
                                false,
                                pal,
                                move |_, cx| productivity::refresh_all(st_ref.clone(), cx),
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(tab_pill(
                        "prod-tab-clip",
                        IconKind::Copy,
                        "Clipboard",
                        clips.len(),
                        prod_tab == 0,
                        pal,
                        move |_, cx| {
                            st_t0.update(cx, |s, cx| {
                                s.prod_tab = 0;
                                cx.notify();
                            });
                        },
                    ))
                    .child(tab_pill(
                        "prod-tab-rem",
                        IconKind::Clock,
                        t(lang, "Nhắc việc", "Reminders"),
                        pending_rems,
                        prod_tab == 1,
                        pal,
                        move |_, cx| {
                            st_t1.update(cx, |s, cx| {
                                s.prod_tab = 1;
                                cx.notify();
                            });
                        },
                    ))
                    .child(tab_pill(
                        "prod-tab-files",
                        IconKind::Folder,
                        t(lang, "Tệp tin", "File Explorer"),
                        files.len(),
                        prod_tab == 2,
                        pal,
                        move |_, cx| {
                            st_t2.update(cx, |s, cx| {
                                s.prod_tab = 2;
                                cx.notify();
                            });
                        },
                    )),
            );

        let body: AnyElement = match prod_tab {
            0 => self.render_clipboard_tab(&clips, &q, has_active_chat, lang, pal),
            1 => self.render_reminders_tab(&rems, &q, rem_thread, lang, pal),
            _ => self.render_files_tab(&files, &q, file_filter, lang, pal),
        };

        div()
            .id("productivity-hub-root")
            .size_full()
            .bg(pal.chat_bg)
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(header)
            .child(
                div()
                    .id("productivity-hub-scroll")
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .overflow_y_scroll()
                    .p(px(20.0))
                    .child(body),
            )
    }
}

impl ProductivityView {
    fn render_clipboard_tab(
        &self,
        clips: &[productivity::ClipboardItem],
        q: &str,
        has_active_chat: bool,
        lang: Lang,
        pal: Palette,
    ) -> AnyElement {
        let st_grab = self.store.clone();
        let st_add = self.store.clone();
        let draft_entity = self.draft_input.clone();

        let toolbar = div()
            .w_full()
            .p(px(12.0))
            .rounded(px(10.0))
            .bg(pal.surface)
            .border_1()
            .border_color(pal.border)
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(div().flex_1().child(Input::new(&self.draft_input).small()))
            .child(quick_chip(
                "clip-save-draft",
                t(lang, "Lưu mẫu", "Save snippet"),
                true,
                pal,
                move |window, cx| {
                    let text = draft_entity.read(cx).value().to_string();
                    if !text.trim().is_empty() {
                        productivity::add_clipboard_manual(&st_add, text, cx);
                        draft_entity.update(cx, |inp, cx| inp.set_value("", window, cx));
                    }
                },
            ))
            .child(quick_chip(
                "clip-grab-os",
                t(lang, "Lấy từ OS Clipboard", "Import OS clipboard"),
                false,
                pal,
                move |_, cx| {
                    if let Ok(mut cb) = arboard::Clipboard::new() {
                        if let Ok(txt) = cb.get_text() {
                            productivity::add_clipboard_manual(&st_grab, txt, cx);
                            st_grab.update(cx, |s, cx| {
                                s.show_toast(
                                    t(lang, "Đã lưu từ clipboard hệ thống", "Imported from clipboard"),
                                    false,
                                    cx,
                                );
                            });
                        }
                    }
                },
            ));

        let filtered: Vec<&productivity::ClipboardItem> = clips
            .iter()
            .filter(|c| q.is_empty() || c.text.to_lowercase().contains(q))
            .collect();

        let mut list = div().w_full().flex().flex_col().gap(px(8.0));
        if filtered.is_empty() {
            list = list.child(
                div()
                    .w_full()
                    .py(px(32.0))
                    .text_center()
                    .text_size(px(13.0))
                    .text_color(pal.muted)
                    .child(t(
                        lang,
                        "Chưa có mục nào. Mọi văn bản bạn sao chép trong Dalo sẽ tự lưu tại đây.",
                        "No items yet. Text copied inside Dalo will automatically appear here.",
                    )),
            );
        } else {
            for it in filtered {
                let id = it.id;
                let text_copy = it.text.clone();
                let text_insert = it.text.clone();
                let st_cp = self.store.clone();
                let st_ins = self.store.clone();
                let st_pin = self.store.clone();
                let st_del = self.store.clone();
                let pinned = it.pinned;

                list = list.child(
                    div()
                        .id(ElementId::Name(SharedString::from(format!("clip-row-{id}"))))
                        .w_full()
                        .p(px(12.0))
                        .rounded(px(10.0))
                        .bg(pal.surface)
                        .border_1()
                        .border_color(if pinned { pal.mine_border } else { pal.border })
                        .flex()
                        .items_start()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(13.0))
                                .text_color(pal.text)
                                .child(it.text.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .id(ElementId::Name(SharedString::from(format!("clip-cp-{id}"))))
                                        .px(px(8.0))
                                        .py(px(4.0))
                                        .rounded(px(6.0))
                                        .bg(pal.surface2)
                                        .text_size(px(11.5))
                                        .text_color(pal.text2)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(pal.surface3))
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            crate::app::copy_to_clipboard(&text_copy);
                                            st_cp.update(cx, |s, cx| {
                                                s.show_toast(
                                                    t(lang, "Đã sao chép", "Copied"),
                                                    false,
                                                    cx,
                                                );
                                            });
                                        })
                                        .child("Copy"),
                                )
                                .when(has_active_chat, |d| {
                                    d.child(
                                        div()
                                            .id(ElementId::Name(SharedString::from(format!("clip-ins-{id}"))))
                                            .px(px(8.0))
                                            .py(px(4.0))
                                            .rounded(px(6.0))
                                            .bg(pal.accent_soft)
                                            .text_size(px(11.5))
                                            .text_color(pal.accent_fg)
                                            .cursor_pointer()
                                            .on_click(move |_, _, cx| {
                                                cx.stop_propagation();
                                                st_ins.update(cx, |s, cx| {
                                                    if !s.draft.is_empty() && !s.draft.ends_with(' ') {
                                                        s.draft.push(' ');
                                                    }
                                                    s.draft.push_str(&text_insert);
                                                    s.rail_tab = 0;
                                                    s.show_toast(
                                                        t(lang, "Đã chèn vào ô nhập chat", "Inserted into chat draft"),
                                                        false,
                                                        cx,
                                                    );
                                                });
                                            })
                                            .child(t(lang, "Dán vào chat", "Insert")),
                                    )
                                })
                                .child(
                                    div()
                                        .id(ElementId::Name(SharedString::from(format!("clip-pin-{id}"))))
                                        .p(px(5.0))
                                        .rounded(px(6.0))
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(pal.hover_subtle))
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            productivity::toggle_pin_clipboard(&st_pin, id, cx);
                                        })
                                        .child(icon(
                                            if pinned { IconKind::PinOff } else { IconKind::Pin },
                                            13.0,
                                            if pinned { pal.accent_fg } else { pal.muted },
                                        )),
                                )
                                .child(
                                    div()
                                        .id(ElementId::Name(SharedString::from(format!("clip-del-{id}"))))
                                        .p(px(5.0))
                                        .rounded(px(6.0))
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(pal.hover_subtle))
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            productivity::delete_clipboard(&st_del, id, cx);
                                        })
                                        .child(icon(IconKind::Trash, 13.0, pal.muted)),
                                ),
                        ),
                );
            }
        }

        div()
            .w_full()
            .max_w(px(920.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(toolbar)
            .child(list)
            .into_any_element()
    }

    fn render_reminders_tab(
        &self,
        rems: &[productivity::LocalReminder],
        q: &str,
        rem_thread: Option<(String, String)>,
        lang: Lang,
        pal: Palette,
    ) -> AnyElement {
        let make_add = |id: &'static str, label: &'static str, due_fn: fn() -> i64| {
            let st = self.store.clone();
            let inp = self.draft_input.clone();
            let th = rem_thread.clone();
            quick_chip(id, label, false, pal, move |window, cx| {
                let title = inp.read(cx).value().to_string();
                if title.trim().is_empty() {
                    st.update(cx, |s, cx| {
                        s.show_toast(
                            t(lang, "Nhập nội dung nhắc việc trước", "Enter a reminder title first"),
                            true,
                            cx,
                        );
                    });
                    return;
                }
                productivity::add_reminder(&st, title, due_fn(), th.clone(), cx);
                inp.update(cx, |i, cx| i.set_value("", window, cx));
            })
        };

        let st_clear_th = self.store.clone();
        let composer = div()
            .w_full()
            .p(px(12.0))
            .rounded(px(10.0))
            .bg(pal.surface)
            .border_1()
            .border_color(pal.border)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .when_some(rem_thread.clone(), |d, (_, tname)| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .bg(pal.accent_soft)
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(pal.accent_fg)
                                .child(format!(
                                    "{}: {tname}",
                                    t(lang, "Gắn với hội thoại", "Linked conversation")
                                )),
                        )
                        .child(
                            div()
                                .id("rem-unlink-thread")
                                .text_size(px(11.0))
                                .text_color(pal.muted)
                                .cursor_pointer()
                                .on_click(move |_, _, cx| {
                                    st_clear_th.update(cx, |s, cx| {
                                        s.prod_reminder_thread = None;
                                        cx.notify();
                                    });
                                })
                                .child("×"),
                        ),
                )
            })
            .child(Input::new(&self.draft_input).small())
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(pal.muted)
                            .child(t(lang, "Hẹn nhanh:", "Quick schedule:")),
                    )
                    .child(make_add("rem-15m", "+15 phút", || {
                        productivity::now_ms() + 15 * 60 * 1000
                    }))
                    .child(make_add("rem-1h", "+1 giờ", || {
                        productivity::now_ms() + 60 * 60 * 1000
                    }))
                    .child(make_add("rem-3h", "+3 giờ", || {
                        productivity::now_ms() + 3 * 60 * 60 * 1000
                    }))
                    .child(make_add("rem-tmr", "8h sáng mai", productivity::tomorrow_8am_ms)),
            );

        let filtered: Vec<&productivity::LocalReminder> = rems
            .iter()
            .filter(|r| {
                q.is_empty()
                    || r.title.to_lowercase().contains(q)
                    || r.thread_name.to_lowercase().contains(q)
            })
            .collect();

        let now = productivity::now_ms();
        let mut list = div().w_full().flex().flex_col().gap(px(8.0));
        if filtered.is_empty() {
            list = list.child(
                div()
                    .w_full()
                    .py(px(32.0))
                    .text_center()
                    .text_size(px(13.0))
                    .text_color(pal.muted)
                    .child(t(
                        lang,
                        "Chưa có nhắc việc nào. Bạn có thể tạo tại đây hoặc chuột phải vào hội thoại → Tạo nhắc việc.",
                        "No reminders yet. Create one here or right-click any conversation.",
                    )),
            );
        } else {
            for r in filtered {
                let id = r.id;
                let done = r.done;
                let overdue = !done && r.due_at_ms > 0 && r.due_at_ms < now;
                let st_tog = self.store.clone();
                let st_del = self.store.clone();
                let st_open = self.store.clone();
                let tid_open = r.thread_id.clone();

                list = list.child(
                    div()
                        .id(ElementId::Name(SharedString::from(format!("rem-row-{id}"))))
                        .w_full()
                        .p(px(12.0))
                        .rounded(px(10.0))
                        .bg(pal.surface)
                        .border_1()
                        .border_color(if overdue { pal.danger } else { pal.border })
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .id(ElementId::Name(SharedString::from(format!("rem-chk-{id}"))))
                                        .size(px(20.0))
                                        .rounded(px(6.0))
                                        .bg(if done { pal.accent } else { pal.surface2 })
                                        .border_1()
                                        .border_color(if done { pal.accent } else { pal.border_strong })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .flex_shrink_0()
                                        .cursor_pointer()
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            productivity::toggle_reminder_done(&st_tog, id, cx);
                                        })
                                        .when(done, |d| d.child(icon(IconKind::Check, 12.0, pal.accent_ink))),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .text_size(px(13.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(if done { pal.muted } else { pal.text })
                                                .child(r.title.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .text_size(px(11.5))
                                                .text_color(if overdue { pal.danger } else { pal.muted })
                                                .child(productivity::fmt_due_time(r.due_at_ms, lang))
                                                .when(!r.thread_name.is_empty(), |d| {
                                                    d.child(format!("· {}", r.thread_name))
                                                }),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .flex_shrink_0()
                                .when(!tid_open.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .id(ElementId::Name(SharedString::from(format!("rem-go-{id}"))))
                                            .px(px(8.0))
                                            .py(px(4.0))
                                            .rounded(px(6.0))
                                            .bg(pal.surface2)
                                            .text_size(px(11.5))
                                            .text_color(pal.text2)
                                            .cursor_pointer()
                                            .on_click(move |_, _, cx| {
                                                cx.stop_propagation();
                                                st_open.update(cx, |s, _| s.rail_tab = 0);
                                                chat_actions::select_thread(
                                                    st_open.clone(),
                                                    tid_open.clone(),
                                                    cx,
                                                );
                                            })
                                            .child(t(lang, "Mở chat", "Open chat")),
                                    )
                                })
                                .child(
                                    div()
                                        .id(ElementId::Name(SharedString::from(format!("rem-del-{id}"))))
                                        .p(px(5.0))
                                        .rounded(px(6.0))
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(pal.hover_subtle))
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            productivity::delete_reminder(&st_del, id, cx);
                                        })
                                        .child(icon(IconKind::Trash, 13.0, pal.muted)),
                                ),
                        ),
                );
            }
        }

        div()
            .w_full()
            .max_w(px(920.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(composer)
            .child(list)
            .into_any_element()
    }

    fn render_files_tab(
        &self,
        files: &[productivity::ExplorerFileItem],
        q: &str,
        file_filter: usize,
        lang: Lang,
        pal: Palette,
    ) -> AnyElement {
        let make_filter = |idx: usize, id: &'static str, label: &'static str| {
            let st = self.store.clone();
            quick_chip(id, label, file_filter == idx, pal, move |_, cx| {
                st.update(cx, |s, cx| {
                    s.prod_file_filter = idx;
                    cx.notify();
                });
            })
        };

        let filtered: Vec<&productivity::ExplorerFileItem> = files
            .iter()
            .filter(|f| {
                let ok_cat = match file_filter {
                    1 => f.category == "image",
                    2 => f.category == "video",
                    3 => f.category == "doc",
                    4 => f.category == "other",
                    _ => true,
                };
                let ok_q = q.is_empty()
                    || f.file_name.to_lowercase().contains(q)
                    || f.thread_name.to_lowercase().contains(q);
                ok_cat && ok_q
            })
            .collect();

        let total_bytes: u64 = filtered.iter().map(|f| f.size_bytes).sum();

        let filters_bar = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(6.0))
                    .child(make_filter(0, "fe-all", t(lang, "Tất cả", "All")))
                    .child(make_filter(1, "fe-img", t(lang, "Ảnh", "Images")))
                    .child(make_filter(2, "fe-vid", "Video"))
                    .child(make_filter(3, "fe-doc", t(lang, "Tài liệu", "Documents")))
                    .child(make_filter(4, "fe-oth", t(lang, "Khác", "Other"))),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(pal.muted)
                    .child(format!(
                        "{} {} · {}",
                        filtered.len(),
                        t(lang, "tệp", "files"),
                        productivity::fmt_bytes(total_bytes)
                    )),
            );

        let mut list = div().w_full().flex().flex_col().gap(px(6.0));
        if filtered.is_empty() {
            list = list.child(
                div()
                    .w_full()
                    .py(px(32.0))
                    .text_center()
                    .text_size(px(13.0))
                    .text_color(pal.muted)
                    .child(t(
                        lang,
                        "Không tìm thấy tệp cục bộ nào khớp bộ lọc.",
                        "No local files match this filter.",
                    )),
            );
        } else {
            for (idx, f) in filtered.iter().take(200).enumerate() {
                let path_open = f.local_path.clone();
                let path_dir = f.local_path.clone();
                list = list.child(
                    div()
                        .id(ElementId::Name(SharedString::from(format!("fe-row-{idx}"))))
                        .w_full()
                        .px(px(12.0))
                        .py(px(9.0))
                        .rounded(px(9.0))
                        .bg(pal.surface)
                        .border_1()
                        .border_color(pal.border)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .flex_1()
                                .min_w_0()
                                .child(icon(IconKind::File, 16.0, pal.accent_fg))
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
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(pal.text)
                                                .truncate()
                                                .child(f.file_name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(pal.muted)
                                                .truncate()
                                                .child(format!(
                                                    "{} · {}",
                                                    f.thread_name,
                                                    productivity::fmt_bytes(f.size_bytes)
                                                )),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .id(ElementId::Name(SharedString::from(format!("fe-open-{idx}"))))
                                        .px(px(8.0))
                                        .py(px(4.0))
                                        .rounded(px(6.0))
                                        .bg(pal.surface2)
                                        .text_size(px(11.5))
                                        .text_color(pal.text2)
                                        .cursor_pointer()
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            crate::app::open_local(&path_open);
                                        })
                                        .child(t(lang, "Mở tệp", "Open")),
                                )
                                .child(
                                    div()
                                        .id(ElementId::Name(SharedString::from(format!("fe-dir-{idx}"))))
                                        .p(px(5.0))
                                        .rounded(px(6.0))
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(pal.hover_subtle))
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            productivity::open_containing_folder(&path_dir);
                                        })
                                        .child(icon(IconKind::Folder, 14.0, pal.muted)),
                                ),
                        ),
                );
            }
        }

        div()
            .w_full()
            .max_w(px(960.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(filters_bar)
            .child(list)
            .into_any_element()
    }
}
