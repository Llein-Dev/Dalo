# zalux-r

Zalo desktop client cho Linux (và đa nền tảng), viết 100% bằng **GPUI (Rust GPU UI)** — không WebView, không GTK/WebKitGTK.
Backend `zalo-core` + `zalo-media` + `zalo-app` được vendor sẵn trong `crates/`,
không cần repo Zalo Linux để build hoặc chạy.

Giao diện tối, gọn, title bar native của OS, 3 pane: hội thoại, chat, thông tin.

## Chạy

```bash
cargo run
```

Cửa sổ GPU native (Wayland/X11 + Vulkan, 120Hz, 1 tiến trình duy nhất ~60–80 MB PSS, hỗ trợ bộ gõ tiếng Việt `fcitx5` Wayland). App dùng thanh tiêu đề native của OS (`WindowDecorations::Server`), tự ăn theo theme KWin/GNOME.

Cửa sổ đăng nhập là dạng dọc 400x640 (QR full-bleed, không card bao ngoài).
Sau khi đăng nhập, cửa sổ tự mở rộng 1180x780. Khi hẹp, panel thông tin tự ẩn;
dưới 760px sidebar thu gọn. Chiều cao thấp (<620px) giảm padding và ẩn hint.

## Cấu trúc

```
src/                  UI GPUI (main.rs, api.rs, app/*, ui/*, system/*)
crates/zalo-core/     protocol: login, crypto, HTTP envelope, WS, sync-v2, call
crates/zalo-media/    Opus, H.264 (ffmpeg/v4l2), thiết bị âm thanh
crates/zalo-app/      AppCore, WS realtime, sync, call 1-1, video, gọi nhóm
```

Tất cả crate đều là path dependency trong repo này. Sửa backend thì sửa trực tiếp
trong `crates/`; không còn phụ thuộc đường dẫn ra ngoài.

## Badge unread (dock / tray / icon cửa sổ)

Cổng giống bản Electron của Zalo (`applyUnreadBadge` — plugins/zalux/main-enhancements.js:376-419
+ `app.setBadgeCount`), ba mặt cùng **một** nguồn đếm (`src/main.rs` tổng unread
từ sidebar → `SystemManager::set_unread`):

| Mặt | Cơ chế | Nơi hiện |
| --- | --- | --- |
| Icon dock/taskbar/app | `com.canonical.Unity.LauncherEntry.Update` trên session DBus (`src/system/dock_badge.rs`) — payload `{count: int64, count-visible: bool}` từ `application://zalux-r.desktop`, path `/com/canonical/unity/launcherentry/<pid>` | GNOME (Dash-to-Dock, Ubuntu Dock, Dash-to-Panel), KDE Plasma taskbar, Plank, Latte, COSMIC — **X11 lẫn Wayland** |
| Tray | bake pixel badge 32 px vào StatusNotifierItem DBus thuần (`ksni`, không GTK — `src/system/tray.rs`) | GNOME + extension appindicator, KDE, Xfce… |
| Icon cửa sổ | bake pixel badge 64 px (`win.setIcon` của Electron) | taskbar/alt-tab X11; trên Wayland shell lấy icon từ desktop entry nên mặt này vô hình |

Realtime: `RootShell` quan sát `Entity<AppStore>` gọi `SystemManager::set_unread` mỗi khi danh
sách hội thoại đổi; publisher dock badge đọc static chung mỗi 400 ms và chỉ
emit khi số đổi (không stale). Dock (Dash-to-Dock/Ubuntu Dock) restart → thread
resync nghe `NameOwnerChanged` của `com.canonical.Unity` và re-emit ngay.

Để dock gắn badge đúng icon app, app phải có identity: `src/system/appicon.rs`
cài user-scope `$XDG_DATA_HOME/applications/zalux-r.desktop` (id + `StartupWMClass=zalux-r`
trùng app_id Wayland/WM_CLASS "zalux-r" của cửa sổ GPUI) + icon hicolor 256 px, idempotent,
không đè file người khác. Tắt: `ZALUX_NO_DESKTOP_INSTALL=1`. Không có identity
thì GNOME coi cửa sổ là app `window:<n>` và không match được badge.

Hạn chế đã biết (giống/tham chiếu):

- GNOME overview (app grid) không vẽ badge — chỉ dock/taskbar vẽ (shell-drawn).
- GNOME thuần không Dash-to-Dock: badge dock không có; fallback tray + icon
  cửa sổ (X11) + title `(3) Zalux` vẫn chạy, không phụ thuộc title.
- Dash-to-Panel cộng thêm số từ notification vào badge LauncherEntry → có thể
  đếm đôi với app vừa notify vừa setBadgeCount (dash-to-dock/Plasma không).
- `Query` của protocol Unity không cài — Dash-to-Dock, Electron, Telegram đều
  không gọi.

## Kiểm tra

```bash
cargo check
cargo test
cargo test -p zalo-app
```

## Tính năng

- Đăng nhập QR, tự lấy mã, tự refresh khi hết hạn; khôi phục phiên; đăng xuất (có tuỳ chọn xoá dữ liệu).
- Danh sách hội thoại: avatar, preview, thời gian, chưa đọc, ghim, tắt thông báo, tìm kiếm.
- Chat realtime: text, ảnh/GIF/video thumb, file, sticker, voice, vị trí, link, card cuộc gọi; ngày; đang nhập.
- Gửi text (Enter/Shift+Enter), file qua hộp thoại native, sticker; **trả lời kèm trích dẫn** (fallback text nếu backend từ chối).
- Thao tác tin: trả lời, copy, cảm xúc (kể cả gỡ), nhắc hẹn +10 phút, ghim, đánh dấu, chuyển tiếp, thu hồi, xoá phía mình.
- Picker hợp nhất: **Sticker / Emoji / GIF**, tìm sticker, duyệt bộ, **lưu bộ** (cache thumbnail).
- Panel thông tin: ảnh/tệp, tin ghim (có chuyển trước/sau), nhắc hẹn, ghim/tắt thông báo/ẩn hội thoại, biệt danh.
- Menu hội thoại ở header: ghim, tắt thông báo, ẩn (kèm tuỳ chọn mật mã 4 chữ số), tạo bình chọn (nhóm), biệt danh (1-1).
- **Cài đặt**: tải lại hội thoại, đồng bộ, phiên bản, trạng thái tính năng, đăng xuất.
- **Đồng bộ tin nhắn**: transfer-sync-v2 qua WS, tiến trình realtime, huỷ giữa chừng, tự dừng khi đăng xuất.
- **Cuộc gọi 1-1**: thoại (Opus) và video (H.264 camera qua ffmpeg/v4l2, giải mã H.264 → JPEG cho UI), overlay gọi/đến/kết nối/kết thúc, mute, card cuộc gọi trong chat. Đổi camera bằng `ZALUX_CAMERA=/dev/videoN`.
- **Gọi nhóm**: đổ chuông, tham gia, roster, mute/camera, lưới thành viên, video đa-SSRC (Zavi SFU). Chia sẻ màn hình chưa có.
- **Nhóm**: danh sách thành viên (quản trị viên trước), tổng số thành viên, đổi tên nhóm.
  Nhận diện nhóm + tên/avatar/sĩ số được persist (`getlg/v3` phân trang + registry
  cộng dồn từ preload `isGroup`, sync `conv_type=2`, WS msgKey `group/`; tên thiếu
  được backfill bằng `getmg-v2` gộp) — sidebar hiện đúng cả nhóm id toàn chữ số.
- Logo Zalux cho brand, empty state, placeholder ảnh/avatar trống.
- Lightbox ảnh/video, toast, modal chuyển tiếp/đăng xuất; animation ngắn, tôn trọng `prefers-reduced-motion`.

## Đối chiếu backend (quan trọng)

`zalo-app` đã có sync + call thật; các mảng còn lại:

- Đã port sang `zalo-app`: chat, file, sticker, reaction, ghim, star, recall/delete,
  nhắc hẹn, alias, pin/mute/hide, **đồng bộ lịch sử**, **gọi 1-1**, **thông tin/thành viên nhóm**.
- Chưa có: share screen, ghi âm & gửi voice (thiếu capture/upload).

| Nhóm | Trạng thái |
| --- | --- |
| Chat, file, sticker, reaction, ghim, star, recall/delete, nhắc hẹn, alias, pin/mute/hide | Hoạt động |
| Trả lời/quote | Đã nối `send_text_with`; backend ghi chú format quote chưa verify, có fallback text |
| Đồng bộ tin nhắn | Hoạt động (`zalo-app::sync`, transfer-sync-v2) |
| Cuộc gọi thoại/video 1-1 | Hoạt động (`zalo-app::call_engine` + `call_video`, ZRTC + SRTP + Opus/H.264). Video cần `ffmpeg` + camera |
| Gọi nhóm thoại/video | Đã port (`zalo-app::group_engine` + `group_media`, Zavi SFU đa-SSRC); chưa test live 2 tài khoản |
| Chia sẻ màn hình | Chưa hỗ trợ (chưa có luồng capture desktop; nút đã bỏ khỏi UI) |
| Ghi âm & gửi voice | **Stub G0** (`send_voice` trả TODO upload); nhận + phát lại voice hoạt động |
| GIF | Đã port (GIPHY trending/tìm + gửi, `zalo-app::stickers`) |
| Thành viên nhóm, đổi tên nhóm | Hoạt động (`group/getmg-v2`, `group/updateinfo`) |
| Bình chọn nhóm | Hoạt động (`group_poll` 12080..12089: tạo/vote/chi tiết/thêm lựa chọn/khoá) |
| Ghi chú nhóm | Chưa có API |
| Thông báo desktop / tray / badge dock | Hoạt động (`src/system/`: notification DBus + ksni DBus SNI tray bake + Unity LauncherEntry dock badge) |
| Ẩn hội thoại + mật mã 4 chữ số | Ẩn server (`hiddenconvers`) + mật mã cục bộ (salt+hash SQLite); hội thoại ẩn có mật mã tìm được qua search |
| Multi-select | Bản gốc cũng chưa có API (đã bỏ khỏi menu) |

`call_engine`/`sync` trong `zalo-app` không phụ thuộc Tauri: trạng thái và event đi qua
`AppCore` (`emit("call-state")`, `emit("sync-progress")`), nên dùng chung cho GPUI lẫn sidecar.

## Ghi chú

- Lịch sử 1-1 đọc từ SQLite cục bộ; server chỉ đẩy bản mới nhất khi nạp hội thoại. Nhóm có API history.
- `photo_thumb` chỉ tải ảnh từ CDN Zalo (`*.zdn.vn`, `*.zadn.vn`); avatar/ảnh host khác fallback logo/chữ cái.
- Không còn mock fallback: lỗi backend hiện toast, không giả lập dữ liệu.
