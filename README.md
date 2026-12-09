# Zalux (`zalux-r`)

> **Zalo cho máy tính — nhanh, nhẹ, native 100% bằng Rust & GPUI.**  
> Không Electron · Không WebView · Không GTK/WebKitGTK · 1 tiến trình duy nhất · Hỗ trợ 120Hz.

Zalux là ứng dụng Zalo desktop mã nguồn mở viết thuần Rust bằng **GPUI** (engine render GPU của Zed), hướng tới trải nghiệm nhắn tin, gọi điện và tìm kiếm tức thì trên **Linux** (Wayland/X11 + Vulkan) và đang mở rộng sang **Windows** (DirectX) cùng **macOS** (Metal).

---

## Điểm nổi bật

- **Siêu nhẹ & mượt 120Hz:** Render trực tiếp bằng GPU trong 1 tiến trình duy nhất (~60–120 MB RAM bản release, nhẹ hơn 5–10× so với Electron), hỗ trợ đầy đủ tiếng Việt (`fcitx5` Wayland/X11) và giao diện **Tối (Obsidian) / Sáng / Theo hệ thống**.
- **Nhắn tin trọn vẹn:** Văn bản định dạng phong phú (`Aa` / ZStyle, dán HTML/Markdown giữ định dạng), cụm ảnh/video + Lightbox HD, gửi/tải tệp không giới hạn 32 MB, sticker động & gợi ý sticker theo ngữ cảnh, emoji Zalo native, GIF, bình chọn nhóm (Poll), nhắc hẹn, thẻ danh thiếp/link/VietQR.
- **Gọi thoại, gọi video & chia sẻ màn hình:** Gọi 1-1 và gọi nhóm (Opus + H.264 + SRTP/Zavi SFU) trên cửa sổ GPUI 120Hz độc lập, hỗ trợ **chia sẻ màn hình** (PipeWire / xdg-desktop-portal + fallback X11) và trả lời nhanh khi từ chối cuộc gọi.
- **Đồng bộ & tìm kiếm cực nhanh:** Đồng bộ lịch sử từ điện thoại (`transfer-sync-v2`), lưu cục bộ bằng **SQLCipher AES-256** kết hợp **FTS5 tiếng Việt không dấu** (thực chiến mượt trên kho 740k+ tin nhắn, nhảy lịch sử $O(\log N)$).
- **Quyền riêng tư & bảo mật tại chỗ:**
  - **Anti-Recall:** Lưu và xem lại tin nhắn đã thu hồi / thùng rác ngay trên thanh điều hướng.
  - Chặn gửi trạng thái *Đang nhập*, *Đã nhận*, *Đã xem*.
  - Ẩn hội thoại bảo vệ bằng **mã PIN 4 số (Argon2id)**, mở khoá trực tiếp từ ô tìm kiếm.
  - **Envelope Encryption:** 1 khoá chủ lưu trong OS Keyring (Secret Service / Windows Credential Manager / Apple Keychain) → HKDF-SHA256 → AES-256-GCM bảo vệ session & DB, cách ly đa tài khoản.
- **Tích hợp desktop & tự cập nhật:** System tray DBus thuần (`ksni`), dock badge (Unity `LauncherEntry`), thông báo hệ thống, tự kiểm tra & cập nhật nguyên khối qua GitHub Releases (`latest.json` + SHA-256 + Ed25519).

---

## Cấu trúc dự án

```text
src/                       Frontend GPUI, AppStore, desktop shell & auto-updater
  src/main.rs              Khởi chạy GPUI + Tokio, quản lý cửa sổ chính & cửa sổ gọi
  src/app/                 AppStore, event pump realtime, actions (chat/social/media/call/updater)
  src/ui/                  Giao diện thuần GPUI (rail, sidebar, chat, bubbles, composer, settings…)
  src/system/              Tray (ksni), dock badge, notification, sound, window_state, updater
crates/
  crates/zalo-core/        Giao thức lõi: login QR, crypto, HTTP envelope, WS, sync-v2, call
  crates/zalo-app/         AppCore, SQLCipher + FTS5, realtime, sync, call 1-1/nhóm, media
  crates/zalo-media/       Codec âm thanh/hình ảnh (Opus, H.264, capture thiết bị)
scripts/                   Đóng gói Linux (.deb/.rpm/.AppImage) & sinh latest.json
docs/                      Tài liệu đóng gói (PACKAGING.md) & trang giới thiệu (site/)
```

Tất cả crate nằm nội bộ trong workspace này, không phụ thuộc repo ngoài.

---

## Xây dựng & chạy thử

```bash
# Chạy chế độ phát triển
cargo run

# Kiểm tra biên dịch, clippy và toàn bộ unit test
cargo check
cargo test
cargo test -p zalo-app
cargo clippy --bin zalux-r -- -D clippy::correctness -D clippy::let_underscore_future
```

Xem chi tiết cài đặt thư viện hệ thống và đóng gói `.AppImage` / `.deb` / `.rpm` / Windows / macOS tại [docs/PACKAGING.md](docs/PACKAGING.md).

---

## Phát hành & Tự cập nhật (Auto-Update)

Khi push tag `v*` (ví dụ `v2.0.0`), workflow [.github/workflows/release.yml](.github/workflows/release.yml) tự động biên dịch cho Linux, Windows, macOS, sinh `latest.json` + `SHA256SUMS.txt` qua [scripts/generate-latest-json.py](scripts/generate-latest-json.py) và tạo GitHub Release.

Để bật xác thực chữ ký số **Ed25519** cho bản phát hành, cấu hình 2 GitHub Secrets trong repo:
- `UPDATER_SIGNING_KEY`: khoá bí mật Ed25519 (seed 32 byte mã hoá Base64 hoặc PEM) dùng để ký mã SHA-256 trong `latest.json`.
- `UPDATER_PUBLIC_KEY`: khoá công khai Ed25519 (32 byte mã hoá Base64) được nhúng vào binary qua biến môi trường biên dịch `ZALUX_UPDATER_PUBKEY`.

---

## Giấy phép, Nhãn hiệu & Đóng góp

- **Mã nguồn mở:** Toàn bộ dự án được phát hành theo giấy phép **GNU GPL v3.0 (`GPL-3.0-only`)** — xem [LICENSE](LICENSE). Bạn có thể tự do xem mã nguồn, tự biên dịch, kiểm chứng bảo mật và đóng góp cải tiến; mọi bản phân phối lại có sửa đổi đều phải giữ mở mã nguồn theo cùng giấy phép.
- **Nhãn hiệu:** Tên gọi **"Zalux"** và biểu trưng chính thức được bảo vệ theo [TRADEMARK.md](TRADEMARK.md). Các bản fork công khai có thay đổi hành vi cần đổi tên và icon riêng để tránh gây nhầm lẫn cho người dùng.
- **Đóng góp & Bảo mật:** Xem hướng dẫn tại [CONTRIBUTING.md](CONTRIBUTING.md) và chính sách báo lỗi bảo mật tại [SECURITY.md](SECURITY.md). Dự án chỉ phục vụ nhu cầu nhắn tin cá nhân hằng ngày, không hỗ trợ hay tiếp nhận tính năng spam/tự động hoá nuôi tài khoản.

## Miễn trừ trách nhiệm

Zalux là dự án mã nguồn mở độc lập phục vụ cộng đồng, **không thuộc hay liên kết với VNG / Zalo**. Mọi dữ liệu phiên đăng nhập và lịch sử tin nhắn được lưu cục bộ và mã hoá ngay trên máy người dùng.
