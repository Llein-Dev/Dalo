# Cross-Platform Build & Packaging Guide (Zalux Rush — GPUI)

Zalux Rush (`zalux-r`) uses **GPUI** (`gpui-pre` + `gpui-component`) with pure Rust native rendering across **Linux** (Wayland/X11 + Vulkan), **Windows** (DirectX), and **macOS** (Metal), sharing `crates/zalo-core`, `crates/zalo-app`, and `crates/zalo-media` with zero WebView or GTK dependencies.

## Platform Architecture Summary

| Subsystem | Linux | Windows | macOS |
| :--- | :--- | :--- | :--- |
| UI Engine | GPUI (Wayland / X11 + Vulkan Blade) | GPUI (Win32 + DirectX) | GPUI (AppKit + Metal) |
| System Tray | `ksni` (pure DBus StatusNotifierItem) | Native tray | Native tray |
| Dock Badge | `com.canonical.Unity.LauncherEntry` (`zbus`) | Taskbar badge | Dock badge |
| Keyring | `sync-secret-service` (D-Bus) | `windows-native` (Credential Manager) | `apple-native` (Keychain) |
| Data Dir | `$XDG_DATA_HOME/me.zalo.lite.unofficial` | `%APPDATA%\me.zalo.lite.unofficial` | `~/Library/Application Support/me.zalo.lite.unofficial` |
| Images / Stickers | `image` (PNG/JPEG/WebP/GIF) → `gpui::RenderImage` | `image` → `gpui::RenderImage` | `image` → `gpui::RenderImage` |
| Incoming & Active Call Windows | Secondary GPUI native windows (120Hz `RenderImage` GPU video) | Secondary GPUI native windows | Secondary GPUI native windows |
| Video Decode | `libavcodec.so` FFI (0-frame) → `ffmpeg` fallback | `ffmpeg.exe` pipe fallback | `libavcodec.dylib` FFI → `ffmpeg` fallback |
| Sound Playback | `gst-play-1.0` / `pw-play` / `paplay` / `aplay` | `ffplay` | `afplay` |
| Open URL / File | `open` (`xdg-open`) | `open` (`cmd /C start`) | `open` |

## Linux (`.rpm`, `.deb`, `.AppImage`)

### Fedora / RHEL (`.rpm`)
```bash
sudo dnf install -y vulkan-loader-devel wayland-devel libxkbcommon-devel \
  libxkbcommon-x11-devel libxcb-devel fontconfig-devel alsa-lib-devel opus-devel rpm-build
./scripts/package-linux.sh rpm
```
Note: `build.rs` automatically resolves `/usr/lib64/libxkbcommon-x11.so.0` into `OUT_DIR` if `libxkbcommon-x11-devel` is not installed.

### Debian / Ubuntu (`.deb`)
```bash
sudo apt install -y libvulkan-dev libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libxcb1-dev libfontconfig1-dev libasound2-dev libopus-dev pkg-config dpkg-dev
./scripts/package-linux.sh deb
```

### Universal Linux (`.AppImage`)
```bash
./scripts/package-linux.sh appimage
```

## Windows (`x86_64-pc-windows-msvc`)
1. Install Visual Studio Build Tools (C++ workload) and CMake (for `opus-sys`).
2. Build: `cargo build --release --bin zalux-r`.

## macOS (`aarch64-apple-darwin` / `x86_64-apple-darwin`)
1. Install Xcode Command Line Tools and `brew install opus pkg-config`.
2. Build: `cargo build --release --bin zalux-r`.
