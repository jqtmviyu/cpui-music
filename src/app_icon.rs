//! 应用图标：内嵌 PNG 供非 macOS 平台使用；macOS 打包版由 bundle 的 AppIcon.icns 提供 Dock 图标。
//! 运行时再用 1254×1254 PNG 调 setApplicationIconImage 会让 AppKit 常驻 24MB CG image，
//! 所以打包版直接跳过，裸二进制开发运行才用 icns 兜底。

/// 带透明圆角的 RGBA PNG，源文件在 `assets/AppIcon.png`。
#[cfg(not(target_os = "macos"))]
const ICON_PNG: &[u8] = include_bytes!("../assets/AppIcon.png");

/// macOS 裸二进制运行时的 Dock 图标兜底；icns 比原始 PNG 光栅化省约 20MB。
#[cfg(target_os = "macos")]
const ICON_ICNS: &[u8] = include_bytes!("../assets/AppIcon.icns");

/// 解码内嵌图标，供窗口 `Options::icon` 使用（Windows/Linux 任务栏图标）。
#[cfg(not(target_os = "macos"))]
pub fn bitmap() -> Option<cpui::Bitmap> {
    cpui::Bitmap::from_png(ICON_PNG).ok()
}

/// 设置 macOS 的 Dock 图标与标准「关于」面板图标；由主线程在启动时调用。
#[cfg(target_os = "macos")]
pub fn install_dock_icon() {
    use std::ffi::c_void;

    use objc2::rc::autoreleasepool;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};

    // .app bundle 已有 CFBundleIconFile，Dock 与「关于」面板会直接读 AppIcon.icns；
    // 再设置一次既多余，又会让 AppKit 常驻一份 24MB 的 @2x CG image。
    autoreleasepool(|_| unsafe {
        let bundle: *mut AnyObject = msg_send![class!(NSBundle), mainBundle];
        if bundle.is_null() {
            return;
        }
        let info: *mut AnyObject = msg_send![bundle, infoDictionary];
        if info.is_null() {
            return;
        }
        let key: *mut AnyObject = msg_send![class!(NSString), stringWithUTF8String: c"CFBundleIconFile".as_ptr()];
        let icon_file: *mut AnyObject = msg_send![info, objectForKey: key];
        if !icon_file.is_null() {
            return;
        }
    });

    // SAFETY: 主线程调用公开的 Foundation/AppKit 方法；NSData 与 NSImage 在 autoreleasepool 内有效，
    // setApplicationIconImage 会保留传入的图像。
    autoreleasepool(|_| unsafe {
        let data: *mut AnyObject = msg_send![
            class!(NSData),
            dataWithBytes: ICON_ICNS.as_ptr().cast::<c_void>(),
            length: ICON_ICNS.len()
        ];
        if data.is_null() {
            return;
        }
        let alloc: *mut AnyObject = msg_send![class!(NSImage), alloc];
        let image: *mut AnyObject = msg_send![alloc, initWithData: data];
        if image.is_null() {
            return;
        }
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![app, setApplicationIconImage: image];
    });
}

#[cfg(not(target_os = "macos"))]
pub fn install_dock_icon() {}
