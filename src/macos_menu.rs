//! macOS 原生菜单栏集成：在系统应用菜单中提供「设置 ⌘,」，并向「播放」菜单暴露常用播放命令。

use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};

use cpui::Waker;

use crate::i18n::Language;

/// 原生菜单点击后要发给主窗口的事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeMenuEvent {
    OpenSettings,
    TogglePlay,
    NextTrack,
    PrevTrack,
    TogglePlayMode,
    Rescan,
    FocusSearch,
}

struct MenuBridge {
    tx: Mutex<Sender<NativeMenuEvent>>,
    waker: Mutex<Option<Waker>>,
}

static BRIDGE: OnceLock<MenuBridge> = OnceLock::new();

/// 当前原生菜单所用的语言，语言切换时重建菜单。
static MENU_LANGUAGE: std::sync::Mutex<Option<Language>> = std::sync::Mutex::new(None);

fn emit(ev: NativeMenuEvent) {
    if let Some(b) = BRIDGE.get() {
        if let Ok(tx) = b.tx.lock() {
            let _ = tx.send(ev);
        }
        if let Ok(w) = b.waker.lock() {
            if let Some(w) = w.as_ref() {
                w.wake();
            }
        }
    }
}

pub fn update_waker(w: Waker) {
    if let Some(b) = BRIDGE.get() {
        if let Ok(mut slot) = b.waker.lock() {
            *slot = Some(w);
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::CString;

    use objc2::ffi;
    use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
    use objc2::{class, msg_send, sel};

    use super::{emit, NativeMenuEvent, BRIDGE, MENU_LANGUAGE, MenuBridge};
    use crate::i18n::{self, Key, Language};
    use std::sync::Mutex;
    use std::sync::mpsc::Sender;

    extern "C-unwind" fn on_open_settings(_this: *mut AnyObject, _cmd: Sel, _sender: *mut AnyObject) {
        emit(NativeMenuEvent::OpenSettings);
    }
    extern "C-unwind" fn on_toggle_play(_this: *mut AnyObject, _cmd: Sel, _sender: *mut AnyObject) {
        emit(NativeMenuEvent::TogglePlay);
    }
    extern "C-unwind" fn on_next_track(_this: *mut AnyObject, _cmd: Sel, _sender: *mut AnyObject) {
        emit(NativeMenuEvent::NextTrack);
    }
    extern "C-unwind" fn on_prev_track(_this: *mut AnyObject, _cmd: Sel, _sender: *mut AnyObject) {
        emit(NativeMenuEvent::PrevTrack);
    }
    extern "C-unwind" fn on_toggle_mode(_this: *mut AnyObject, _cmd: Sel, _sender: *mut AnyObject) {
        emit(NativeMenuEvent::TogglePlayMode);
    }
    extern "C-unwind" fn on_rescan(_this: *mut AnyObject, _cmd: Sel, _sender: *mut AnyObject) {
        emit(NativeMenuEvent::Rescan);
    }
    extern "C-unwind" fn on_focus_search(_this: *mut AnyObject, _cmd: Sel, _sender: *mut AnyObject) {
        emit(NativeMenuEvent::FocusSearch);
    }

    unsafe fn ns_string(s: &str) -> *mut AnyObject {
        let c = CString::new(s).unwrap_or_default();
        unsafe { msg_send![class!(NSString), stringWithUTF8String: c.as_ptr()] }
    }

    unsafe fn add_action_method(cls: *mut AnyClass, sel_name: objc2::runtime::Sel, func: extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject)) {
        let types = b"v@:@\0";
        let imp: Imp = unsafe { std::mem::transmute::<extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject), Imp>(func) };
        unsafe { ffi::class_addMethod(cls, sel_name, imp, types.as_ptr() as *const std::ffi::c_char) };
    }

    unsafe fn make_item(title: &str, action_sel: objc2::runtime::Sel, key_equiv: &str, target: *mut AnyObject) -> *mut AnyObject {
        unsafe {
            let title_ns = ns_string(title);
            let key_ns = ns_string(key_equiv);
            let alloc: *mut AnyObject = msg_send![class!(NSMenuItem), alloc];
            let item: *mut AnyObject = msg_send![alloc, initWithTitle: title_ns, action: action_sel, keyEquivalent: key_ns];
            let _: () = msg_send![item, setTarget: target];
            item
        }
    }

    unsafe fn make_separator() -> *mut AnyObject {
        unsafe { msg_send![class!(NSMenuItem), separatorItem] }
    }

    /// 创建菜单与回调桥接（必须在主线程调用；返回 true 表示已装好，false 表示系统菜单尚未就绪）。
    pub fn install(tx: Sender<NativeMenuEvent>) -> bool {
        if BRIDGE.get().is_some() {
            return true;
        }
        unsafe {
            // 动态注册 NSObject 子类作为菜单 target，避免依赖 winit 私有 delegate 类名
            let super_cls = class!(NSObject) as *const AnyClass as *mut AnyClass;
            let cls_name = CString::new("CpuiMusicMenuTarget").unwrap();
            let cls = ffi::objc_allocateClassPair(super_cls, cls_name.as_ptr(), 0);
            if cls.is_null() {
                return false;
            }
            add_action_method(cls, sel!(cpuiMusicOpenSettings:), on_open_settings);
            add_action_method(cls, sel!(cpuiMusicTogglePlay:), on_toggle_play);
            add_action_method(cls, sel!(cpuiMusicNextTrack:), on_next_track);
            add_action_method(cls, sel!(cpuiMusicPrevTrack:), on_prev_track);
            add_action_method(cls, sel!(cpuiMusicToggleMode:), on_toggle_mode);
            add_action_method(cls, sel!(cpuiMusicRescan:), on_rescan);
            add_action_method(cls, sel!(cpuiMusicFocusSearch:), on_focus_search);
            ffi::objc_registerClassPair(cls);

            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let main_menu: *mut AnyObject = msg_send![app, mainMenu];
            // winit 在 didFinishLaunching 里才 setMainMenu，事件循环起来之前 mainMenu 还是 nil
            if main_menu.is_null() {
                return false;
            }
            let target: *mut AnyObject = msg_send![cls, new];
            if target.is_null() {
                return false;
            }

            // 1. App 菜单（下标 0 的子菜单）插入「设置 ⌘,」
            let lang = i18n::current();
            let app_item: *mut AnyObject = msg_send![main_menu, itemAtIndex: 0isize];
            if !app_item.is_null() {
                let app_menu: *mut AnyObject = msg_send![app_item, submenu];
                if !app_menu.is_null() {
                    let count: isize = msg_send![app_menu, numberOfItems];
                    let settings_title = i18n::text(lang, Key::MenuSettings);
                    let settings_item = make_item(settings_title, sel!(cpuiMusicOpenSettings:), ",", target);
                    let sep = make_separator();
                    // 插在「关于 Cpui Music」之后（通常在索引 2），并补一条分隔线
                    let idx = count.min(2);
                    let _: () = msg_send![app_menu, insertItem: settings_item, atIndex: idx];
                    let _: () = msg_send![app_menu, insertItem: sep, atIndex: idx + 1];
                }
            }

            // 2. 新建顶层「播放」菜单（标题同时作为语言重建时的查找键）
            let play_menu_alloc: *mut AnyObject = msg_send![class!(NSMenu), alloc];
            let play_title = ns_string(i18n::text(lang, Key::MenuPlayback));
            let play_menu: *mut AnyObject = msg_send![play_menu_alloc, initWithTitle: play_title];
            let _: () = msg_send![play_menu, addItem: make_item(i18n::text(lang, Key::MenuTogglePlay), sel!(cpuiMusicTogglePlay:), "p", target)];
            let _: () = msg_send![play_menu, addItem: make_item(i18n::text(lang, Key::MenuPrevious), sel!(cpuiMusicPrevTrack:), "[", target)];
            let _: () = msg_send![play_menu, addItem: make_item(i18n::text(lang, Key::MenuNext), sel!(cpuiMusicNextTrack:), "]", target)];
            let _: () = msg_send![play_menu, addItem: make_separator()];
            let _: () = msg_send![play_menu, addItem: make_item(i18n::text(lang, Key::MenuToggleMode), sel!(cpuiMusicToggleMode:), "", target)];
            let _: () = msg_send![play_menu, addItem: make_item(i18n::text(lang, Key::MenuRescan), sel!(cpuiMusicRescan:), "r", target)];
            let _: () = msg_send![play_menu, addItem: make_separator()];
            let _: () = msg_send![play_menu, addItem: make_item(i18n::text(lang, Key::MenuSearch), sel!(cpuiMusicFocusSearch:), "f", target)];

            let wrapper: *mut AnyObject = msg_send![class!(NSMenuItem), alloc];
            // action 参数必须是 SEL（编码 ':'）而非对象指针（编码 '@'），debug 下 objc2 会强校验编码；顶层菜单项点击只展开子菜单
            let wrapper: *mut AnyObject = msg_send![wrapper, initWithTitle: play_title, action: sel!(noop:), keyEquivalent: ns_string("")];
            let _: () = msg_send![wrapper, setSubmenu: play_menu];
            // 插在 Window/帮助菜单之前（倒数第二位之后或末尾，macOS 允许末尾追加）
            let _: () = msg_send![main_menu, addItem: wrapper];
            if BRIDGE.get().is_none() {
                let _ = BRIDGE.set(MenuBridge { tx: Mutex::new(tx), waker: Mutex::new(None) });
            }
            if let Ok(mut cur) = MENU_LANGUAGE.lock() {
                *cur = Some(lang);
            }
            eprintln!("[menu] native macOS menu installed (Settings ⌘, + Playback menu)");
            true
        }
    }

    /// 切换语言后原地更新已安装的原生菜单标题（App 的「设置」与顶层「播放」菜单及其子项）。
    pub fn set_language(lang: Language) -> bool {
        let main_menu: *mut AnyObject = unsafe { msg_send![class!(NSApplication), sharedApplication] };
        let main_menu: *mut AnyObject = unsafe { msg_send![main_menu, mainMenu] };
        if main_menu.is_null() {
            return false;
        }
        unsafe {
            let app_item: *mut AnyObject = msg_send![main_menu, itemAtIndex: 0isize];
            if !app_item.is_null() {
                let app_menu: *mut AnyObject = msg_send![app_item, submenu];
                if !app_menu.is_null() {
                    let count: isize = msg_send![app_menu, numberOfItems];
                    for i in 0..count {
                        let item: *mut AnyObject = msg_send![app_menu, itemAtIndex: i];
                        if item.is_null() {
                            continue;
                        }
                        let action: Sel = msg_send![item, action];
                        if action == sel!(cpuiMusicOpenSettings:) {
                            let _: () = msg_send![item, setTitle: ns_string(i18n::text(lang, Key::MenuSettings))];
                        }
                    }
                }
            }
            // 顶层菜单里找到带「播放」子菜单的那一项
            let count: isize = msg_send![main_menu, numberOfItems];
            for i in 0..count {
                let item: *mut AnyObject = msg_send![main_menu, itemAtIndex: i];
                if item.is_null() {
                    continue;
                }
                let submenu: *mut AnyObject = msg_send![item, submenu];
                if submenu.is_null() {
                    continue;
                }
                let sub_count: isize = msg_send![submenu, numberOfItems];
                let mut has_play_action = false;
                for j in 0..sub_count {
                    let sub_item: *mut AnyObject = msg_send![submenu, itemAtIndex: j];
                    if sub_item.is_null() {
                        continue;
                    }
                    let action: Sel = msg_send![sub_item, action];
                    if action == sel!(cpuiMusicTogglePlay:) {
                        has_play_action = true;
                        break;
                    }
                }
                if !has_play_action {
                    continue;
                }
                let _: () = msg_send![item, setTitle: ns_string(i18n::text(lang, Key::MenuPlayback))];
                for j in 0..sub_count {
                    let sub_item: *mut AnyObject = msg_send![submenu, itemAtIndex: j];
                    if sub_item.is_null() {
                        continue;
                    }
                    let action: Sel = msg_send![sub_item, action];
                    let title = if action == sel!(cpuiMusicTogglePlay:) {
                        i18n::text(lang, Key::MenuTogglePlay)
                    } else if action == sel!(cpuiMusicPrevTrack:) {
                        i18n::text(lang, Key::MenuPrevious)
                    } else if action == sel!(cpuiMusicNextTrack:) {
                        i18n::text(lang, Key::MenuNext)
                    } else if action == sel!(cpuiMusicToggleMode:) {
                        i18n::text(lang, Key::MenuToggleMode)
                    } else if action == sel!(cpuiMusicRescan:) {
                        i18n::text(lang, Key::MenuRescan)
                    } else if action == sel!(cpuiMusicFocusSearch:) {
                        i18n::text(lang, Key::MenuSearch)
                    } else {
                        continue;
                    };
                    let _: () = msg_send![sub_item, setTitle: ns_string(title)];
                }
            }
        }
        if let Ok(mut cur) = MENU_LANGUAGE.lock() {
            *cur = Some(lang);
        }
        true
    }
}

#[cfg(target_os = "macos")]
pub fn install_native_menu(tx: Sender<NativeMenuEvent>) -> bool {
    imp::install(tx)
}

#[cfg(not(target_os = "macos"))]
pub fn install_native_menu(_tx: Sender<NativeMenuEvent>) -> bool {
    true
}

/// 语言切换后更新已装好的原生菜单标题（未安装时无操作）。
pub fn update_menu_language(lang: Language) {
    #[cfg(target_os = "macos")]
    {
        let installed = MENU_LANGUAGE.lock().map(|cur| cur.is_some()).unwrap_or(false);
        if installed {
            imp::set_language(lang);
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = lang;
    }
}
