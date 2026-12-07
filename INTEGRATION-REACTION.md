# INTEGRATION — Reaction realtime (slice `feat-reaction-realtime`)

Slice cung cấp sẵn **reducer thuần + component Dioxus + 28 unit test** cho cảm
xúc Zalo, port từ Zalo Linux (`messages.svelte.ts:468-488`,
`MessageItem.svelte:276-428,765-803`, `ReactionPicker.svelte`,
`ReactionModal.svelte`, `ZaloEmoji.svelte`). **Không đụng protocol**: event
`chat-event {type:"reaction", thread_id, msg_id, icon, uid, removed}` và
`send_reaction` giữ nguyên.

## 0. Đã có trong slice (không cần patch thêm)

| File | Nội dung |
| --- | --- |
| `src/reaction.rs` | `apply_reaction_event`, `apply_reaction_active` (cổng thread), `ReactionEvent::from_value`, `toggle_heart`, `has_icon`, `my_reaction`, `can_send_reaction`, `reaction_groups/_total/_preview/_people/_name`, `short_uid`, `norm_icon`, `HEART`. 21 test. |
| `src/ui/reaction.rs` | `LikeButton` (luôn hiện, click = toggle tim, chuột phải = picker), `ReactionPicker` (popover fixed neo anchor + clamp + lật, thuần fn `picker_placement`), `ReactionPill` (bấm mở viewer, pop 220ms khi total đổi), `ReactionViewer` (modal người/icon, "(Bạn)", fallback uid), `RemoveReactionButton`, `ReactionGlyph` + registry sprite (`REACTION_SPRITE_POS`, `prime_reaction_positions`), `QUICK_REACTIONS`, hằng số 220/140ms. 7 test. |
| `src/api.rs` *(edit nhỏ đã áp — bắt buộc cho dữ liệu mức uid)* | `Reaction.uids: Vec<String>` (khử trùng khi parse) + `Message.reaction_users: HashMap<String,String>` (map `reaction_users` gốc từ backend). Không đổi shape JSON, không đổi protocol. |
| `src/main.rs` / `src/ui/mod.rs` *(2 dòng nối module)* | `mod reaction;` và `pub mod reaction;`. |

Chạy test: `cargo test` → 34 passed (28 mới + 6 cũ), `cargo clippy` sạch trên
module mới.

## 1. `src/main.rs` — patch integration

### 1.1 Signal mới trên `Ui`

```rust
// struct Ui (cạnh react_for:96)
react_anchor: Signal<Option<crate::ui::reaction::PickerAnchor>>,
reaction_view_for: Signal<Option<usize>>,
my_uid: Signal<String>,
```

```rust
// App::init (cạnh react_for:215)
react_anchor: use_signal(|| None),
reaction_view_for: use_signal(|| None),
my_uid: use_signal(String::new),
```

```rust
// Escape handler (~326): thêm 2 dòng
ui.react_anchor.set(None);
ui.reaction_view_for.set(None);
```

```rust
// restore (~269) và qr-done (~413): ngay sau ui.account.set(...)
ui.my_uid.set(uid.clone());
```

```rust
// reset_session (~768 khu vực xoá state): 
ui.my_uid.set(String::new());
ui.reaction_view_for.set(None);
ui.react_anchor.set(None);
```

### 1.2 `load_emoji` (~794): nạp vị trí sprite reaction

```rust
let pack = api::emoji_pack().await;
if !pack.sprite.is_empty() {
    ui.emoji_css.set(api::emoji_css(&pack.sprite));
}
crate::ui::reaction::prime_reaction_positions(&pack.entries); // <- THÊM
ui.emoji_entries.set(pack.entries);
```

### 1.3 `handle_chat_event` (~703) — bỏ reload, dùng reducer

Thay nhánh `"reaction" | "delete"` hiện tại (reload toàn bộ history mỗi event):

```rust
"reaction" => {
    let Some(ev) = reaction::ReactionEvent::from_value(&payload) else {
        return;
    };
    if !active {
        return; // thread khác: DB backend đã lưu — history lần mở sau đúng
    }
    let mut list = ui.messages.read().clone();
    let hit = reaction::apply_reaction_active(ui.active.read().as_deref(), &mut list, &ev);
    if hit {
        // Reconcile echo: chỉ set signal khi thực sự đổi → pill pop đúng 1 lần.
        if list != *ui.messages.read() {
            ui.messages.set(list);
        }
    } else {
        // Reducer hụt (tin ngoài cửa sổ RAM/older trang) → fallback reload MỘT lần.
        let tid2 = tid.clone();
        spawn(async move { reload_chat(ui, tid2).await });
    }
}
"delete" => {
    if active {
        let tid2 = tid.clone();
        spawn(async move { reload_chat(ui, tid2).await });
    }
}
```

### 1.4 `react_to` (~1159) — guard AND đúng + không reload + timeout fallback

```rust
pub(crate) fn react_to(ui: Ui, idx: usize, code: &str) {
    let Some(m) = msg_at(&ui, idx) else { return };
    let Some(tid) = ui.active.read().clone() else { return };
    // zalo-app send_reaction CẦN CẢ msgId + cliMsgId (crates/zalo-app/src/chat.rs:664-672).
    // Bug cũ dùng `&&` nên tin thiếu một trong hai lọt xuống API rồi lỗi mạng.
    if !reaction::can_send_reaction(&m) {
        toast(ui, "Tin nhắn thiếu id để thả cảm xúc", true);
        return;
    }
    let code = code.to_string();
    let before = m.clone();
    spawn(async move {
        match api::react(&tid, &m.id, &m.cli_id, &code).await {
            Ok(()) => {
                // KHÔNG reload: chờ chat-event echo → reducer (§1.3) áp vào RAM.
                // Fallback: 5s sau vẫn chưa có biến đổi → reload đúng 1 lần.
                tokio::time::sleep(Duration::from_secs(5)).await;
                let same = ui
                    .messages
                    .read()
                    .iter()
                    .find(|x| x.id == before.id || (!before.cli_id.is_empty() && x.cli_id == before.cli_id))
                    .map(|x| x.reactions == before.reactions)
                    .unwrap_or(false);
                if same && ui.active.read().as_deref() == Some(tid.as_str()) {
                    reload_chat(ui, tid).await;
                }
            }
            Err(e) => toast(ui, e, true),
        }
    });
}

/// Nút like luôn hiện: uid đã thả tim → gửi mã rỗng; chưa → gửi "/-heart".
pub(crate) fn heart_toggle(mut ui: Ui, idx: usize) {
    let uid = ui.my_uid.read().clone();
    let remove = reaction::toggle_heart(&ui.messages.read(), idx, &uid);
    react_to(ui, idx, if remove { "" } else { reaction::HEART });
}
```

Gỡ dòng `ui.react_for.set(None);` ở §1.2 app init cũ (~325) nếu chuyển hẳn sang
`react_anchor`; `react_for: Option<usize>` vẫn dùng làm "picker đang mở ở tin nào".

## 2. `src/ui/chat.rs` — thay inline picker + tooltip bằng component

1. Xoá `pub const QUICK_REACTIONS` (dòng 15-22) — dùng bản trong `ui/reaction.rs`
   (mã đã chuẩn hoá + nhãn tiếng Việt).
2. Trong `MessageRow`: giữ nút `smile` ("Cảm xúc") nhưng đổi onclick để MỞ PICKER
   NỔI theo anchor của chính nó, hoặc đơn giản hơn: xoá nút smile (nút like luôn
   hiện + chuột phải đã đủ flow Zalo PC).
3. Thay khối `if !msg.reactions.is_empty() { ... }` (485-497) và
   `if react_open { ... inline picker ... }` (499-525) bằng (component tự ẩn khi
   `total == 0`, nên không cần guard `reactions.is_empty()`):

```rust
// ... trong MessageRow, sau msg-meta (thay cho 2 khối cũ):
crate::ui::reaction::ReactionPill {
    msg: msg.clone(),
    on_view: move |_| {
        let mut ui = ui;
        ui.reaction_view_for.set(Some(idx));
    },
}
crate::ui::reaction::LikeButton {
    on_quick: move |_| crate::heart_toggle(ui, idx),
    on_open: move |anchor| {
        let mut ui = ui;
        ui.react_anchor.set(Some(anchor));
        ui.react_for.set(Some(idx));
    },
}
// ✕ chỉ hiện khi chính mình đã thả bất kỳ icon nào:
if crate::reaction::my_reaction(&ui.messages.read(), idx, &ui.my_uid.read()).is_some() {
    crate::ui::reaction::RemoveReactionButton {
        on_remove: move |_| crate::react_to(ui, idx, ""),
    };
}
```

(Xoá biến `let react_open = ...` dòng 383 nếu không còn dùng.)

**Lưu ý index**: reducer mutate in-place cùng độ dài list → `idx` mở picker/pill
vẫn đúng khi echo về. Fallback reload có thể đổi list → §3 sẽ đóng overlay khi
messages set lại (thêm vào `load_chat` sau `ui.messages.set(list)`:
`ui.react_for.set(None); ui.reaction_view_for.set(None);`).

## 3. `src/ui/mod.rs` (`Shell`) — render overlay global

```rust
use crate::ui::reaction::{ReactionPicker, ReactionViewer};

// trong rsx! của Shell, cạnh ForwardDialog:
if let (Some(idx), Some(anchor)) = (*ui.react_for.read(), ui.react_anchor.read().clone()) {
    let mine = ui.messages.read().get(idx).map(|m| m.mine).unwrap_or(false);
    ReactionPicker {
        anchor,
        mine,
        on_pick: move |code| {
            let mut ui = ui;
            ui.react_for.set(None);
            crate::react_to(ui, idx, &code);
        },
        on_close: move |_| {
            let mut ui = ui;
            ui.react_for.set(None);
        },
    }
}
if let Some(idx) = *ui.reaction_view_for.read() {
    if let Some(m) = ui.messages.read().get(idx).cloned() {
        let tid = ui.active.read().clone().unwrap_or_default();
        let (peer, group) = ui
            .threads
            .read()
            .iter()
            .find(|t| t.id == tid)
            .map(|t| (t.name.clone(), t.group))
            .unwrap_or_default();
        ReactionViewer {
            msg: m,
            self_uid: ui.my_uid.read().clone(),
            peer_name: peer,
            group,
            on_close: move |_| {
                let mut ui = ui;
                ui.reaction_view_for.set(None);
            },
        }
    }
}
```

## 4. `assets/app.css` — block appended (cuối file)

Dùng biến theme sẵn có (`--surface-*`, `--line`, `--accent`, `--ease-out`,
`--fast`). Sprite glyph复用 class `.emoji-img` đã có.

```css
/* ===== Reaction realtime (port Zalo Linux) ===== */
.rx-like {
  position: absolute; bottom: -10px; right: -6px; z-index: 6;
  width: 26px; height: 26px; border-radius: 50%;
  display: flex; align-items: center; justify-content: center; padding: 0;
  background: var(--surface-3); border: 1px solid var(--line);
  box-shadow: 0 3px 10px rgba(0, 0, 0, 0.4); opacity: 0.55;
  transition: opacity var(--fast) var(--ease-out), transform var(--fast) var(--ease-out), background var(--fast) var(--ease-out);
}
.bubble-row:hover .rx-like, .msg:focus-within .rx-like, .rx-like:hover { opacity: 1; }
.rx-like:hover { background: var(--surface-3); filter: brightness(1.15); }
.rx-like:active { transform: scale(0.9); }
.rx-like-ic { display: flex; }
@keyframes rx-like-pop {
  0% { transform: scale(1); opacity: 1; }
  45% { transform: scale(1.25); opacity: 0.7; }
  100% { transform: scale(1); opacity: 1; }
}
.rx-like.pulse .rx-like-ic { animation: rx-like-pop 220ms var(--ease-out) both; }

.rx-probe { position: fixed; inset: 0; z-index: -1; pointer-events: none; }
.rx-backdrop { position: fixed; inset: 0; z-index: 97; background: transparent; cursor: default; }
.rx-picker {
  position: fixed; z-index: 100;
  display: flex; align-items: center; gap: 2px; padding: 5px 7px;
  background: var(--surface-3); border: 1px solid var(--line);
  border-radius: 999px; box-shadow: 0 10px 28px rgba(0, 0, 0, 0.55);
  transform-origin: top left;
  animation: rx-picker-in 140ms var(--ease-out) both;
}
.rx-picker.up { transform-origin: bottom left; }
@keyframes rx-picker-in {
  from { opacity: 0; transform: translateY(4px) scale(0.92); }
  to { opacity: 1; transform: none; }
}
.rx-btn {
  width: 34px; height: 34px; border: 0; border-radius: 50%; padding: 0;
  background: transparent; display: flex; align-items: center; justify-content: center;
  cursor: pointer;
  transition: transform var(--fast) var(--ease-out), background var(--fast) var(--ease-out);
}
.rx-btn:hover { transform: scale(1.16); background: var(--surface-2); }
.rx-btn:active { transform: scale(0.92); }
.rx-btn:focus-visible { outline: 2px solid var(--accent); outline-offset: 1px; }

.rx-pill-wrap { display: flex; align-items: center; gap: 4px; margin-top: 4px; }
.rx-pill {
  display: inline-flex; align-items: center; gap: 4px;
  min-height: 24px; padding: 1px 8px 1px 5px;
  background: var(--surface-2); border: 1px solid var(--line);
  border-radius: 999px; color: var(--text); font-size: 12px; line-height: 1;
  cursor: pointer; box-shadow: 0 1px 4px rgba(0, 0, 0, 0.28);
  transition: background var(--fast) var(--ease-out), border-color var(--fast) var(--ease-out);
}
.rx-pill:hover { background: var(--surface-3); border-color: var(--mine-line); }
.rx-pill:active { transform: scale(0.96); }
.rx-pill-icons { display: inline-flex; align-items: center; gap: 1px; }
.rx-pill-count { font-size: 11px; color: var(--muted); font-variant-numeric: tabular-nums; }
@keyframes rx-pill-eat {
  0% { transform: scale(0.96); box-shadow: 0 0 0 0 rgba(107, 155, 255, 0.55); }
  55% { transform: scale(1.05); }
  100% { transform: scale(1); box-shadow: 0 0 0 8px rgba(107, 155, 255, 0); }
}
.rx-pill.pop { animation: rx-pill-eat 220ms var(--ease-out) both; }

.rx-remove {
  width: 24px; height: 24px; border-radius: 50%; padding: 0;
  display: inline-flex; align-items: center; justify-content: center;
  color: var(--muted); background: transparent; border: 0;
  transition: color var(--fast) var(--ease-out), background var(--fast) var(--ease-out);
}
.rx-remove:hover { color: var(--danger); background: rgba(229, 100, 100, 0.12); }

.rx-glyph-fb { font-size: 12px; opacity: 0.8; }

.rx-view { display: grid; grid-template-columns: 140px minmax(0, 1fr); min-height: 140px; }
.rx-view-left {
  display: flex; flex-direction: column; gap: 2px;
  padding: 6px; border-right: 1px solid var(--line); overflow-y: auto;
}
.rx-view-row {
  display: flex; align-items: center; gap: 8px; min-height: 32px; padding: 4px 8px;
  border-radius: var(--r-xs); color: var(--muted); font-size: 12.5px;
}
.rx-view-row.on { background: var(--surface-2); color: var(--text); }
.rx-view-label { flex: 1; min-width: 0; }
.rx-view-icon { display: inline-flex; align-items: center; justify-content: center; width: 22px; flex: 0 0 auto; }
.rx-view-count { margin-left: auto; font-size: 11.5px; color: var(--faint); font-variant-numeric: tabular-nums; }
.rx-view-right { display: flex; flex-direction: column; gap: 2px; padding: 6px; overflow-y: auto; min-height: 0; max-height: 56vh; }
.rx-person { display: flex; align-items: center; gap: 10px; padding: 5px 8px; border-radius: var(--r-xs); }
.rx-person:hover { background: var(--surface-2); }
.rx-person-av {
  display: flex; align-items: center; justify-content: center;
  width: 30px; height: 30px; flex: 0 0 auto; border-radius: 50%;
  background: var(--accent-soft); color: var(--accent-2); font-size: 12px; font-weight: 700;
}
.rx-person-name { flex: 1; min-width: 0; font-size: 12.5px; color: var(--text); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.rx-person-icons { display: inline-flex; align-items: center; gap: 3px; flex: 0 0 auto; }
.rx-view-empty { padding: 18px 10px; color: var(--muted); font-size: 12px; text-align: center; }
@media (max-width: 420px) { .rx-view { grid-template-columns: 112px minmax(0, 1fr); } }

@media (prefers-reduced-motion: reduce) {
  .rx-picker, .rx-pill.pop, .rx-like.pulse .rx-like-ic, .rx-btn, .rx-like, .rx-pill {
    animation: none !important;
    transition: none !important;
  }
}
```

## 5. `src/api.rs` — đã sửa trong slice (ghi chú cho người review)

- `Reaction.uids: Vec<String>` + `Message.reaction_users: HashMap<String,String>`:
  dữ liệu mức uid để reducer thay thế/gỡ đúng người và modal liệt kê đúng tên.
- Parse `reaction_users` thành map (trim, bỏ rỗng) và `uids` đã khử trùng;
  `count` = số người. Hành vi hiển thị cũ (`users`, sort count desc) giữ.
- Gợi ý nhỏ khi nối (không bắt buộc): đổi `reactions.sort_by(count desc)` ở
  `api.rs:533` thành count desc + icon asc để identical với thứ tự reducer tạo ra
  (`rebuild`), tránh diff giả khi reconcile echo.

## 6. Backend (`crates/zalo-app`) — KHÔNG sửa

Protocol/event giữ nguyên. Bug **"double old-reaction requests"** thực chất là
hệ quả phía UI: `AppCore::history()` gọi `request_old_reactions()`
(`crates/zalo-app/src/chat.rs:372`) mỗi lần load, còn `main.rs` cũ reload history
cả khi **gửi reaction** lẫn khi **WS reaction về** ⇒ 2–3 lệnh 610/611 cho một lần
thả cảm xúc. Sau §1.3/§1.4, reaction không còn reload → request quay về 1 lần
mỗi lần mở thread. Nếu vẫn muốn throttle phòng hờ ở backend, **one-line patch**
(chèn đầu body `request_old_reactions`, `crates/zalo-app/src/core.rs:205`,
trước `let cmd = ...`) — KHÔNG áp trong slice này:

```rust
static LAST: std::sync::Mutex<std::collections::BTreeMap<String, std::time::Instant>> = std::sync::Mutex::new(std::collections::BTreeMap::new()); if let Ok(mut g) = LAST.lock() { if g.get(thread_id).is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(30)) { return Ok(serde_json::json!({"sent": false, "throttled": true})); } g.insert(thread_id.to_string(), std::time::Instant::now()); }
```

## 7. Hành vi đã port — checklist đối chiếu

- [x] Một người đúng một cảm xúc; thay thếข้าม icon, không cộng dồn (`apply_reaction_event`).
- [x] Icon rỗng / `removed` = gỡ.
- [x] Toggle tim nhanh: đã `/-heart` → gửi rỗng, chưa → gửi `/-heart` (`toggle_heart` + §1.4 `heart_toggle`).
- [x] Không reload history khi có reaction (§1.3; fallback reload chỉ khi reducer hụt / timeout).
- [x] Reconcile WS echo (idempotent, test `echo_trung_lap_idempotent`).
- [x] Modal người theo icon + "(Bạn)" + fallback uid (`reaction_people`, `ReactionViewer`).
- [x] Sprite position Zalo (6 mã) thay Unicode thường (`REACTION_SPRITE_POS`, `ReactionGlyph`复用 `.emoji-img`).
- [x] Pill pop/pulse 220ms, picker vào 140ms, tôn trọng reduced-motion (§4 + `PILL_POP_MS`/`LIKE_PULSE_MS`/`PICKER_ANIM_MS`).
- [x] Guard **cả** `msg_id` và `cli_msg_id` trước API call (`can_send_reaction`, §1.4 — sửa bug `&&`).
- [x] Thread không active → no-op (`apply_reaction_active`).
- [x] Picker popover clamp + lật (`picker_placement`, có test).
