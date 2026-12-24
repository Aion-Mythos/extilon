// SPDX-License-Identifier: GPL-3.0-or-later
//! The few things from Qt that cxx-qt-lib does not offer yet.

#[cxx::bridge]
mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;

        include!("cxx-qt-lib/qguiapplication.h");
        type QGuiApplication = cxx_qt_lib::QGuiApplication;

        include!("desktop.h");
        fn has_vulkan() -> bool;
        fn warm_up_graphics();
        fn new_application() -> UniquePtr<QGuiApplication>;
        fn share_graphics();
        fn set_clipboard(text: &QString, primary: bool);
        fn clipboard(primary: bool) -> QString;
        fn open_url(url: &QString);
    }
}

pub(crate) use ffi::{
    clipboard, has_vulkan, new_application, open_url, set_clipboard, share_graphics,
    warm_up_graphics,
};
