# Dalo (`dalo`)

> **Ứng dụng nhắn tin & gọi điện máy tính viết thuần Rust trên GPUI — phiên bản cộng đồng phát triển từ Zalux.**  
> Không Electron · Không WebView · Một tệp thực thi gọn nhẹ cho **Windows · macOS · Linux**.

*Ghi nhận đóng góp: **Dalo** được phát triển và tùy biến bởi bạn cùng cộng đồng mã nguồn mở (dựa trên nền tảng mã nguồn mở [Zalux](https://github.com/todo-laterx/zalux-r), giấy phép GNU GPL v3.0).*

[**Trang giới thiệu**](https://todo-laterx.github.io/zalux-r/) · [**Tải về bản mới nhất**](https://github.com/todo-laterx/zalux-r/releases/latest) · [**Ghi chú phát hành**](https://github.com/todo-laterx/zalux-r/releases)

Zalux được xây dựng từ gốc bằng **Rust** và **GPUI** (engine dựng giao diện GPU của Zed), biên dịch thẳng xuống API đồ họa gốc của từng hệ điều hành (**DirectX** trên Windows, **Metal** trên macOS, **Vulkan** trên Linux) để giữ giao diện mượt mà, đầy đủ tính năng làm việc hằng ngày mà không gánh thêm lớp trình duyệt nhúng cồng kềnh.

---

## Điểm nổi bật

- **Nhẹ gánh tài nguyên, không đánh đổi trải nghiệm:** Khoảng **~270 MB RAM** ngay cả với kho lịch sử & media lớn (nhẹ hơn ~6× so với mức 1.5–1.8 GB ở app gốc hay wrapper Electron), giao diện chỉn chu cả theme **Sáng**, **Tối** và **Theo hệ thống**.
- **Nghe gọi đầy đủ 1:1 & họp nhóm:** Engine gọi thoại/video viết thuần Rust (Opus, H.264, SRTP/Zavi SFU) hỗ trợ gọi 1:1, họp nhóm, **chia sẻ màn hình**, âm thanh trực tiếp qua hệ thống (PipeWire / WASAPI / CoreAudio) và khung trả lời nhanh ngay khi từ chối cuộc gọi.
- **Nhắn tin & làm việc trọn vẹn:** Định dạng văn bản phong phú (`Aa` / ZStyle, dán HTML/Markdown giữ định dạng), gom cụm ảnh/video + **Lightbox** toàn màn hình (thu phóng, xoay, dải thumbnail), gửi/tải tệp dung lượng lớn, sticker động, bộ emoji đầy đủ, **bình chọn nhóm (Poll)** hỗ trợ nhân bản nhanh bình chọn lặp lại, nhắc hẹn, thẻ OA/VietQR.
- **Quyền riêng tư & dữ liệu tại chỗ:**
  - Chặn gửi trạng thái *Đang soạn tin*, *Đã nhận*, *Đã xem*.
  - Lưu lại **tin nhắn đã thu hồi** và thùng rác ngay trên thanh điều hướng.
  - Ẩn hội thoại bảo vệ bằng **mã PIN 4 số (Argon2id)**, mở khóa trực tiếp từ ô tìm kiếm.
  - Mã hóa cục bộ bằng **SQLCipher AES-256** kết hợp khóa chủ lưu trong **OS Keyring** (Secret Service / Windows Credential Manager / Apple Keychain), tìm kiếm ngoại tuyến **FTS5 tiếng Việt không dấu < 50 ms**.
- **Bộ tiện ích thực tế & tự cập nhật:**
  - **Quản lý dữ liệu & dung lượng:** Phân tách rõ tệp hội thoại, cache ảnh xem trước và cơ sở dữ liệu tin nhắn; dọn sạch bộ đệm không mất lịch sử.
  - **Quản lý bạn bè & tương tác:** Lọc bạn bè 0 tin nhắn / ít tương tác / theo nhãn để dọn gọn danh bạ.
  - **Đồng bộ lịch sử từ điện thoại:** Quy trình 3 bước rõ ràng, đồng bộ hàng trăm hội thoại trong một phiên.
  - **Tự động cập nhật:** Kiểm tra bản mới từ GitHub Releases ngay trong mục *Hệ thống*, xác thực **SHA-256 + Ed25519** trước khi cài.

---

## Tải về đa nền tảng

Tải trực tiếp tại trang [**GitHub Releases**](https://github.com/todo-laterx/zalux-r/releases/latest) hoặc trên [**trang chủ Zalux**](https://todo-laterx.github.io/zalux-r/#download):

| Hệ điều hành | Đồ họa GPU | Gói cài đặt | Tự động cập nhật |
|---|---|---|---|
| **Windows** (10 / 11 x64) | DirectX GPUI | `Zalux-Setup-x64.exe` (Cài đặt) · `zalux-r-windows-x64.zip` (Portable) | Hỗ trợ trực tiếp |
| **macOS** (Apple Silicon & Intel) | Metal GPUI | `Zalux-macos-arm64.dmg` · `Zalux-macos-x64.dmg` · `.app.tar.gz` | Hỗ trợ trực tiếp |
| **Linux** (x86_64 · Wayland & X11) | Vulkan GPUI | `Zalux-*-x86_64.AppImage` · `.deb` (Ubuntu/Debian) · `.rpm` (Fedora) | Hỗ trợ trực tiếp trên `.AppImage` |

---

## Cấu trúc dự án

```text
src/                       Giao diện GPUI, AppStore, tích hợp hệ thống & auto-updater
  src/main.rs              Khởi chạy GPUI + Tokio, quản lý cửa sổ chính & cửa sổ gọi
  src/app/                 AppStore, event pump realtime, actions (chat/social/media/call/updater)
  src/ui/                  Thành phần giao diện thuần GPUI (rail, sidebar, chat, composer, settings…)
  src/system/              System tray, dock badge, thông báo, âm thanh, window_state, updater
crates/
  crates/zalo-core/        Giao thức lõi: login QR, mã hóa, HTTP envelope, WS, sync-v2, call
  crates/zalo-app/         AppCore, SQLCipher + FTS5, realtime, sync, call 1:1 & nhóm, media
  crates/zalo-media/       Codec & thiết bị âm thanh/hình ảnh (Opus, H.264, PipeWire/cpal)
scripts/                   Đóng gói Linux (.AppImage/.deb/.rpm) & sinh latest.json có ký Ed25519
docs/                      Tài liệu đóng gói (PACKAGING.md) & trang giới thiệu (site/)
```

Tất cả crate nằm trọn trong workspace này, không phụ thuộc kho mã ngoài.

---

## Tự biên dịch & kiểm thử

```bash
# Chạy chế độ phát triển
cargo run

# Kiểm tra biên dịch, clippy và toàn bộ unit test
cargo check
cargo test
cargo test -p zalo-app
cargo clippy --bin zalux-r -- -D clippy::correctness -D clippy::let_underscore_future
```

Xem chi tiết thư viện hệ thống và cách đóng gói từng nền tảng tại [docs/PACKAGING.md](docs/PACKAGING.md).

---

## Phát hành & Tự cập nhật (Auto-Update)

Khi push tag `v*` (ví dụ `v1.0.0`), workflow [.github/workflows/release.yml](.github/workflows/release.yml) tự động biên dịch cho Linux, Windows và macOS, sinh `latest.json` + `SHA256SUMS.txt` qua [scripts/generate-latest-json.py](scripts/generate-latest-json.py) và xuất bản GitHub Release.

Để bật xác thực chữ ký số **Ed25519**, cấu hình 2 GitHub Secrets trong repo:
- `UPDATER_SIGNING_KEY`: khóa bí mật Ed25519 (seed 32 byte Base64 hoặc PEM) dùng để ký mã SHA-256 trong `latest.json`.
- `UPDATER_PUBLIC_KEY`: khóa công khai Ed25519 (32 byte Base64) được nhúng vào binary qua biến môi trường biên dịch `ZALUX_UPDATER_PUBKEY`.

---

## Giấy phép, Nhãn hiệu & Đóng góp

- **Mã nguồn mở:** Phát hành theo giấy phép **GNU GPL v3.0 (`GPL-3.0-only`)** — xem [LICENSE](LICENSE). Bạn có thể tự do xem mã nguồn, tự biên dịch, kiểm chứng bảo mật và đóng góp; mọi bản phân phối lại có sửa đổi đều phải giữ mở mã nguồn theo cùng giấy phép.
- **Nhãn hiệu:** Tên gọi **"Zalux"** và biểu trưng chính thức được bảo vệ theo [TRADEMARK.md](TRADEMARK.md). Các bản fork công khai có thay đổi hành vi cần đổi tên và icon riêng để tránh gây nhầm lẫn.
- **Đóng góp & Bảo mật:** Xem [CONTRIBUTING.md](CONTRIBUTING.md) và [SECURITY.md](SECURITY.md). Dự án phục vụ nhu cầu nhắn tin cá nhân hằng ngày, không tiếp nhận tính năng spam hay tự động hóa nuôi tài khoản.

## Miễn trừ trách nhiệm

Zalux là dự án mã nguồn mở độc lập phục vụ cộng đồng, **không thuộc hay liên kết với VNG / Zalo**. Mọi dữ liệu phiên đăng nhập và lịch sử tin nhắn được lưu cục bộ và mã hóa ngay trên máy người dùng.
