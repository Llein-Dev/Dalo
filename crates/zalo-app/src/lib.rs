//! `zalo-app` — core headless dùng chung cho sidecar Electron và vỏ Tauri.
//!
//! Không phụ thuộc Tauri/Electron/GUI. Mọi method giữ **cùng shape JSON** với command Tauri
//! trong `src-tauri/src/commands.rs` để UI/docs không lệch.

pub mod call;
pub mod call_debug;
pub mod call_engine;
pub mod call_video;
pub mod chat;
pub mod core;
pub mod db;
pub mod group_call;
pub mod group_engine;
pub mod group_media;
pub mod live;
pub mod media;
pub mod rich;
pub mod rtf;
pub mod screen_portal;
pub mod session;
pub mod stickers;
pub mod sync;
pub mod vault;
pub mod video_decode;

pub use core::{default_data_dir, data_dir_from, AppCore, EventTx};

/// Thông báo chung cho các module chưa port ở G0.
pub const NOT_SUPPORTED_G0: &str = "chưa hỗ trợ G0";

#[allow(dead_code)]
pub(crate) fn not_supported() -> String {
    NOT_SUPPORTED_G0.to_string()
}
