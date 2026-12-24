// SPDX-License-Identifier: GPL-3.0-or-later
//! The few things from Qt that cxx-qt-lib does not offer yet.

#[cxx::bridge]
mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;

        include!("desktop.h");
        fn use_full_colors();
        fn set_clipboard(text: &QString, primary: bool);
        fn clipboard(primary: bool) -> QString;
        fn open_url(url: &QString);
    }
}

pub(crate) use ffi::{clipboard, open_url, set_clipboard, use_full_colors};
