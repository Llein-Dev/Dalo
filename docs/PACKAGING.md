# Cross-Platform Build & Packaging Guide (Zalux Rush)

Zalux Rush (`zalux-r`) uses clean `#[cfg(target_os = ...)]` platform splits across `Cargo.toml`, `crates/zalo-app`, and `crates/zalo-media` so the same repository builds natively on **Linux**, **Windows**, and **macOS**.

## Platform Architecture Summary

| Subsystem | Linux | Windows | macOS |
| :--- | :--- | :--- | :--- |
| WebView / UI | WebKitGTK 4.1 + GTK3 | WebView2 (Win32) | WKWebView (AppKit) |
| Keyring | `sync-secret-service` (D-Bus) | `windows-native` (Credential Manager) | `apple-native` (Keychain) |
| Data Dir | `$XDG_DATA_HOME/me.zalo.lite.unofficial` | `%APPDATA%\me.zalo.lite.unofficial` | `~/Library/Application Support/me.zalo.lite.unofficial` |
| Image Thumbs / JPEG | `gdk-pixbuf` (zero-copy) | `image` (pure Rust) | `image` (pure Rust) |
| Incoming Call Popup | Secondary window + `gtk-layer-shell` Overlay (Wayland) / X11 Dialog + Critical DBus notification | Always-on-top secondary window + Toast | Always-on-top secondary window + NSUserNotification |
| Video Decode | `libavcodec.so` FFI (0-frame) → `ffmpeg` fallback | `ffmpeg.exe` pipe fallback | `libavcodec.dylib` FFI → `ffmpeg` fallback |
| Sound Playback | `gst-play-1.0` / `pw-play` / `paplay` / `aplay` | `ffplay` | `afplay` |
| Open URL / File | `xdg-open` | `cmd /C start` | `open` |

## Linux (`.rpm`, `.deb`, `.AppImage`)

### Fedora / RHEL (`.rpm`)
```bash
sudo dnf install -y gtk3-devel webkit2gtk4.1-devel alsa-lib-devel opus-devel \
  libayatana-appindicator-gtk3-devel gtk-layer-shell rpm-build
./scripts/package-linux.sh rpm
```
Or via Cargo plugin: `cargo install cargo-generate-rpm && cargo build --release && cargo generate-rpm`

### Debian / Ubuntu (`.deb`)
```bash
sudo apt install -y libgtk-3-dev libwebkit2gtk-4.1-dev libayatana-appindicator3-dev \
  libasound2-dev libopus-dev pkg-config dpkg-dev
./scripts/package-linux.sh deb
```
Or via Cargo plugin: `cargo install cargo-deb && cargo deb`

### Universal Linux (`.AppImage`)
```bash
./scripts/package-linux.sh appimage
```
Requires `appimagetool` in `PATH` (otherwise `dist/Zalux.AppDir` is staged ready to bundle).

## Windows (`x86_64-pc-windows-msvc`)
1. Install Visual Studio Build Tools (C++ workload), WebView2 Runtime (preinstalled on Windows 11), and CMake (for `opus-sys`).
2. Build:
```powershell
cargo build --release --bin zalux-r
```
Output: `target\release\zalux-r.exe`.

## macOS (`aarch64-apple-darwin` / `x86_64-apple-darwin`)
1. Install Xcode Command Line Tools and `brew install opus pkg-config`.
2. Build:
```bash
cargo build --release --bin zalux-r
```
See `.github/workflows/release.yml` for the automated `.app` + `.dmg` assembly pipeline.
