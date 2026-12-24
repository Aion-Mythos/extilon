// SPDX-License-Identifier: GPL-3.0-or-later
//! Asks fontconfig which font file to use.

use std::ffi::{CStr, CString, c_char, c_int};
use std::path::PathBuf;
use std::ptr;

use fontconfig_sys::{
    FcChar8, FcCharSetAddChar, FcCharSetCreate, FcCharSetDestroy, FcConfigSubstitute,
    FcDefaultSubstitute, FcFontMatch, FcMatchPattern, FcPattern, FcPatternAddCharSet,
    FcPatternAddInteger, FcPatternAddString, FcPatternCreate, FcPatternDestroy,
    FcPatternGetInteger, FcPatternGetString, FcResultMatch,
};

const FAMILY: &CStr = c"family";
const FILE: &CStr = c"file";
const INDEX: &CStr = c"index";
const WEIGHT: &CStr = c"weight";
const SLANT: &CStr = c"slant";
const CHARSET: &CStr = c"charset";
const WEIGHT_REGULAR: c_int = 80;
const WEIGHT_BOLD: c_int = 200;
const SLANT_ITALIC: c_int = 100;

/// A font file, and which of the fonts inside it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct FontFile {
    pub(crate) path: PathBuf,
    pub(crate) index: isize,
}

/// A font to look for.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Query<'a> {
    pub(crate) family: &'a str,
    pub(crate) bold: bool,
    pub(crate) italic: bool,
}

/// An owned `FcPattern`, which is fontconfig's list of properties.
struct Pattern(*mut FcPattern);

impl Drop for Pattern {
    fn drop(&mut self) {
        // SAFETY: `Pattern` is only made from non-null patterns that we own.
        unsafe { FcPatternDestroy(self.0) };
    }
}

impl Pattern {
    fn new(query: Query, containing: Option<char>) -> Option<Self> {
        let family = CString::new(query.family).ok()?;
        // SAFETY: every call gets the pattern that was just created and
        // NUL-terminated strings, which fontconfig copies. The character set
        // is copied by the pattern as well, so our reference is released.
        unsafe {
            let raw = FcPatternCreate();
            if raw.is_null() {
                return None;
            }
            let pattern = Self(raw);
            FcPatternAddString(raw, FAMILY.as_ptr(), family.as_ptr().cast::<FcChar8>());
            let weight = if query.bold { WEIGHT_BOLD } else { WEIGHT_REGULAR };
            FcPatternAddInteger(raw, WEIGHT.as_ptr(), weight);
            FcPatternAddInteger(raw, SLANT.as_ptr(), if query.italic { SLANT_ITALIC } else { 0 });
            if let Some(ch) = containing {
                let set = FcCharSetCreate();
                FcCharSetAddChar(set, ch.into());
                FcPatternAddCharSet(raw, CHARSET.as_ptr(), set);
                FcCharSetDestroy(set);
            }
            Some(pattern)
        }
    }

    /// The font that fontconfig considers closest. There nearly always is one.
    fn best_match(self) -> Option<Self> {
        let mut result = FcResultMatch;
        // SAFETY: a null config means the default one, which these functions
        // load on first use. The returned pattern is ours to destroy.
        let found = unsafe {
            FcConfigSubstitute(ptr::null_mut(), self.0, FcMatchPattern);
            FcDefaultSubstitute(self.0);
            FcFontMatch(ptr::null_mut(), self.0, &raw mut result)
        };
        (!found.is_null()).then_some(Self(found))
    }

    fn string(&self, name: &CStr, index: c_int) -> Option<String> {
        let mut value = ptr::null_mut();
        // SAFETY: `value` is only read after a successful call, and points to a
        // string that lives as long as the pattern. It is copied right away.
        unsafe {
            (FcPatternGetString(self.0, name.as_ptr(), index, &raw mut value) == FcResultMatch)
                .then(|| CStr::from_ptr(value.cast::<c_char>()).to_string_lossy().into_owned())
        }
    }

    fn file(&self) -> Option<FontFile> {
        let mut index = 0;
        // SAFETY: `index` stays 0 if the pattern has no such property.
        unsafe { FcPatternGetInteger(self.0, INDEX.as_ptr(), 0, &raw mut index) };
        Some(FontFile { path: self.string(FILE, 0)?.into(), index: index as isize })
    }

    fn has_family(&self, family: &str) -> bool {
        // A font can have several names, for example one per language.
        (0..).map_while(|i| self.string(FAMILY, i)).any(|name| name.eq_ignore_ascii_case(family))
    }
}

/// The installed name of a font family.
///
/// Many people only have the Nerd Font build of a font, which has a different
/// name: "JetBrains Mono NL" is installed as "JetBrainsMonoNL Nerd Font Mono".
/// Those are tried as well before giving up.
pub(crate) fn resolve_family(family: &str) -> Option<String> {
    let short: String = family.split_whitespace().collect();
    [family.to_owned(), format!("{short} Nerd Font Mono"), format!("{short} Nerd Font")]
        .into_iter()
        .find(|name| {
            let query = Query { family: name, bold: false, italic: false };
            let found = Pattern::new(query, None).and_then(Pattern::best_match);
            found.is_some_and(|font| font.has_family(name))
        })
}

/// Reads the configuration and the cache of fontconfig, which every later
/// call, and Qt as well, then finds in memory.
pub(crate) fn warm_up() {
    resolve_family("monospace");
}

/// The file for a family and style.
pub(crate) fn find(query: Query) -> Option<FontFile> {
    Pattern::new(query, None)?.best_match()?.file()
}

/// A font that has `ch`, for characters that the main font lacks.
pub(crate) fn find_containing(query: Query, ch: char) -> Option<FontFile> {
    Pattern::new(query, Some(ch))?.best_match()?.file()
}
