mod window;
pub use window::*;

#[cfg(target_os = "windows")]
pub mod single_instance;
