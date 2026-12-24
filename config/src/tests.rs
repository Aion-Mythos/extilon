// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use extilon_core::color::Rgb;

use super::*;

/// A configuration directory that is deleted at the end of the test.
struct Dir(PathBuf);

impl Dir {
    fn new(init: &str) -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("extilon-config-{}-{count}", std::process::id()));
        fs::create_dir_all(path.join("themes")).expect("a new directory");
        fs::write(path.join("init.lua"), init).expect("a new file");
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn load(init: &str) -> Result<Config, ConfigError> {
    Config::load(&Dir::new(init).0)
}

fn error(init: &str) -> String {
    load(init).expect_err("the configuration is wrong").to_string()
}

#[test]
fn the_example_configuration_has_the_defaults() {
    let dir = Dir::new("");
    let dir = dir.0.join("new");
    install_defaults(&dir).expect("writable");
    assert_eq!(Config::load(&dir), Ok(Config::default()));
    assert!(dir.join("types/extilon.lua").exists());
    // A second start must not bring back or overwrite anything.
    fs::write(dir.join("init.lua"), "return { padding = 1 }").expect("writable");
    fs::remove_file(dir.join("themes/nord.lua")).expect("it is there");
    install_defaults(&dir).expect("nothing to do");
    assert_eq!(Config::load(&dir).map(|config| config.padding), Ok(1.0));
    assert!(!dir.join("themes/nord.lua").exists());
}

#[test]
fn every_builtin_theme_loads() {
    for (name, _) in theme::BUILTIN {
        let config = load(&format!("return {{ theme = '{name}' }}")).expect("a good theme");
        assert_eq!(config.theme.name, name);
    }
    assert_eq!(Theme::default().palette.background, Rgb::hex(0x1e1e2e));
}

#[test]
fn every_setting_is_read() {
    let config = load(
        r##"return {
            font = { family = "Hack", size = 12.5 },
            theme = "nord",
            cursor = { shape = "bar", blink = false },
            scrollback = 5, padding = 0,
            guard = { "make" },
            panes = { dim = 0 },
            keys = { fetch = "F1", copy = false },
            fetch = {
                show = "never", logo = "pics/a.png",
                modules = { gpu = false, cpu = true },
                custom = { function() return "a", "b" end },
            },
        }"##,
    )
    .expect("a good configuration");
    assert_eq!(config.font, Font { family: "Hack".into(), size: 12.5 });
    assert_eq!(config.cursor, CursorStyle { shape: CursorShape::Bar, blink: false });
    assert_eq!((config.scrollback, config.padding, config.dim), (5, 0.0, 0.0));
    assert_eq!(config.guard, ["make"]);
    let key = |name| config.keys.iter().find(|(key, _)| *key == name).map(|(_, keys)| &**keys);
    assert_eq!((key("fetch"), key("copy")), (Some("F1"), Some("")));
    assert_eq!(key("paste"), Some("Ctrl+Shift+V"));
    assert_eq!(config.fetch.show, FetchShow::Never);
    assert!(matches!(&config.fetch.logo, FetchLogo::File(path) if path.ends_with("pics/a.png")));
    assert_eq!(config.fetch.hidden, ["gpu"]);
    assert!(config.fetch.has_custom);
}

#[test]
fn mistakes_are_explained_in_one_line() {
    assert_eq!(error("return { fnt = {} }"), "unknown setting fnt");
    assert_eq!(error("return { font = { sise = 1 } }"), "unknown setting font.sise");
    assert_eq!(
        error("return { font = { size = 'big' } }"),
        "font.size must be a number from 4 to 96, not \"big\""
    );
    assert_eq!(
        error("return { font = { size = 400 } }"),
        "font.size must be a number from 4 to 96, not 400"
    );
    assert_eq!(error("return 1"), "init.lua: must return a table, but returned integer");
    assert_eq!(error("return { theme = 'nope' }"), "there is no theme themes/nope.lua");
    assert!(error("return { theme = '../init' }").contains("not the name of a theme"));
    assert!(error("return {").starts_with("init.lua:1:"));
    assert!(error("local x = nil\nreturn x.y").starts_with("init.lua:2:"));
    assert!(error("return { fetch = { show = 'x' } }").contains("\"first-tab\" or"));
}

#[test]
fn an_endless_loop_is_stopped() {
    assert!(error("while true do end").contains("does not come to an end"));
}

#[test]
fn a_broken_theme_names_its_file() {
    let dir = Dir::new("return { theme = 'mine' }");
    fs::write(dir.0.join("themes/mine.lua"), "return { ansi = {} }").expect("writable");
    let error = Config::load(&dir.0).expect_err("no colours").to_string();
    assert_eq!(error, "themes/mine.lua: ansi must be a list of 16 colours");
}

#[test]
fn custom_lines_survive_a_failing_function() {
    let dir = Dir::new(
        "return { fetch = { custom = {
            function() return 'Mood', 'good' end,
            function() return 'only text' end,
            function() error('oops') end,
        } } }",
    );
    let lines = Config::custom_lines(&dir.0);
    assert_eq!(lines[0], ("Mood".into(), "good".into()));
    assert_eq!(lines[1], (String::new(), "only text".into()));
    assert!(lines[2].1.contains("oops"), "{lines:?}");
}

#[test]
fn changes_are_noticed_even_behind_a_link() {
    let (dir, elsewhere) = (Dir::new(""), Dir::new("return {}"));
    let init = dir.0.join("init.lua");
    fs::remove_file(&init).expect("it is there");
    std::os::unix::fs::symlink(elsewhere.0.join("init.lua"), &init).expect("a new link");

    let (sender, changes) = mpsc::channel();
    let notify = move || {
        let _ = sender.send(());
    };
    watch(dir.0.clone(), notify).expect("inotify works");
    let wait = Duration::from_secs(5);
    fs::write(elsewhere.0.join("init.lua"), "return { padding = 2 }").expect("writable");
    assert_eq!(changes.recv_timeout(wait), Ok(()));
    // The way most editors save: write a new file and move it into place.
    fs::write(dir.0.join("themes/new.tmp"), "").expect("writable");
    fs::rename(dir.0.join("themes/new.tmp"), dir.0.join("themes/new.lua")).expect("movable");
    assert_eq!(changes.recv_timeout(wait), Ok(()));
}
