# Security Policy (Chính sách bảo mật)

## Phiên bản được hỗ trợ

Các bản vá bảo mật luôn được ưu tiên cho phiên bản phát hành mới nhất trên [GitHub Releases](https://github.com/todo-laterx/zalux-r/releases).

## Nguyên tắc bảo vệ dữ liệu của Zalux

- **Không gửi dữ liệu về máy chủ bên thứ ba:** Zalux chỉ kết nối trực tiếp tới hạ tầng Zalo của người dùng và GitHub Releases (khi kiểm tra/tải bản cập nhật).
- **Mã hoá tại chỗ:** Khoá phiên đăng nhập và cookie được bảo vệ bằng Envelope Encryption (khoá chủ lưu trong OS Keyring → HKDF-SHA256 → AES-256-GCM); cơ sở dữ liệu tin nhắn cục bộ được mã hoá bằng SQLCipher AES-256.
- **Xác thực cập nhật:** Trình tự cập nhật chỉ chấp nhận tải qua HTTPS từ `github.com/todo-laterx/zalux-r/releases/` (và host release-asset chính thức của GitHub), kiểm tra mã băm SHA-256 và chữ ký số Ed25519 khi khoá công khai được nhúng trong bản phát hành.

## Báo cáo lỗ hổng bảo mật

Nếu bạn phát hiện lỗ hổng liên quan tới rò rỉ phiên đăng nhập, mã hoá cục bộ, hoặc cơ chế cập nhật, **vui lòng không mở issue công khai trước khi có bản vá**.

Hãy báo riêng qua một trong hai cách:
1. Mở **Private Vulnerability Report** ngay trong tab **Security → Advisories** trên GitHub của repo này.
2. Mô tả rõ phiên bản Zalux, hệ điều hành, các bước tái hiện và tác động dự kiến.

Mọi báo cáo hợp lệ sẽ được phản hồi và ưu tiên khắc phục sớm nhất có thể.
