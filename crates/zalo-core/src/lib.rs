//! zalo-core — unofficial Zalo Web protocol (interop research, test accounts only).
//! Port of `zca-js/src/utils.ts`, `context.ts`, `apis/login.ts`.

pub mod api;
pub mod call;
pub mod context;
pub mod crypto;
pub mod error;
pub mod login;
pub mod qr;
pub mod sync;
pub mod utils;
pub mod webqr;
pub mod ws;

pub use context::{create_context, Context};
pub use error::{Result, ZaloApiError};
