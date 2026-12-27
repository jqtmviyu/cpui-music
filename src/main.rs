//! Cpui Music 入口：组装真实端口、注册原生 macOS 菜单并启动窗口。

use cpui_music::app::{MusicApp, app_options};
use cpui_music::audio::RodioAudio;
use cpui_music::runtime::{RealCovers, RealLibrary};

fn main() -> Result<(), cpui::Error> {
    cpui_music::app_icon::install_dock_icon();
    let data_dir = cpui_music::runtime::data_dir();
    let audio = RodioAudio::start(None);
    let library = RealLibrary::new(data_dir.join("library.db"), data_dir.join("covers"));
    let covers = RealCovers::new(data_dir.join("covers"));
    let (menu_tx, menu_rx) = std::sync::mpsc::channel();
    let mut app = MusicApp::new(audio, library, covers);
    app.attach_native_menu(menu_tx, menu_rx);
    cpui::run(app_options(), app)
}
