//! Cpui Music：本地音乐播放器核心库。

/// 界面展示名：窗口标题、欢迎语、关于面板都用这个名称；crate 名用 `cpui_music`，数据目录仍为 `Cpui Music`。
pub const APP_NAME: &str = "Cpui Music";

pub mod app;
pub mod app_icon;
pub mod audio;
pub mod files;
pub mod i18n;
pub mod library;
pub mod macos_menu;
pub mod media;
pub mod ports;
pub mod runtime;
pub mod session;
pub mod theme;
