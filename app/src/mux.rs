// SPDX-License-Identifier: GPL-3.0-or-later
//! `Mux`, the object through which QML sees the session: its tabs, where each
//! pane goes, and what can be done with them.

use std::pin::Pin;
use std::thread;

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QList, QMap, QMapPair_QString_QVariant, QRectF, QString, QVariant};
use extilon_config::load_layout;
use extilon_layout::{Axis, Direction, Layout, Rect};
use extilon_proto::{Named, PaneId, Session, SessionInfo, Start, Tab, Target, ToDaemon};

use crate::client::{Event, Place, TabSummary, client};
use crate::view::{addresses, describe};
use crate::{desktop, settings};

#[cxx_qt::bridge]
mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;

        include!("cxx-qt-lib/qrectf.h");
        type QRectF = cxx_qt_lib::QRectF;

        include!("cxx-qt-lib/qlist.h");
        #[rust_name = "QListQVariant"]
        type QList_QVariant = cxx_qt_lib::QList<cxx_qt_lib::QVariant>;
    }

    #[auto_cxx_name]
    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        #[qproperty(QString, name)]
        #[qproperty(QListQVariant, tabs)]
        #[qproperty(i32, current)]
        #[qproperty(QListQVariant, panes)]
        #[qproperty(i32, focus)]
        #[qproperty(bool, several)]
        #[qproperty(bool, zoomed)]
        #[qproperty(i32, revision)]
        #[qproperty(QString, error)]
        #[qproperty(bool, kept)]
        #[qproperty(QListQVariant, saved)]
        type Mux = super::MuxRust;

        /// Fills in the properties and follows the session from now on.
        #[qinvokable]
        fn start(self: Pin<&mut Self>);

        /// The session has ended.
        #[qsignal]
        fn ended(self: Pin<&mut Self>);

        /// Something was not closed, because that would interrupt `reason`.
        #[qsignal]
        fn risky(self: Pin<&mut Self>, reason: QString);

        /// Something the user should know, in one line.
        #[qsignal]
        fn notice(self: Pin<&mut Self>, text: QString);

        /// Tells the daemon about changed settings.
        #[qinvokable]
        fn apply_settings(self: &Self);

        /// Moves the session to the daemon, so that it runs on after the
        /// window closes.
        #[qinvokable]
        fn keep(self: &Self);

        /// Looks up the kept and saved sessions again, for `saved`.
        #[qinvokable]
        fn look_for_saved(self: &Self);

        /// Shows a kept or saved session.
        #[qinvokable]
        fn open_saved(self: &Self, name: &QString);

        /// Forgets a session that was saved before the daemon ended.
        #[qinvokable]
        fn forget(self: &Self, name: &QString);

        #[qinvokable]
        fn open_tab(self: &Self);

        /// Opens a tab with the panes that a layout file describes.
        #[qinvokable]
        fn open_layout(self: Pin<&mut Self>, name: &QString);

        #[qinvokable]
        fn select_tab(self: &Self, index: i32);

        #[qinvokable]
        fn close_tab(self: &Self, index: i32);

        #[qinvokable]
        fn close_pane(self: &Self, pane: i32);

        /// Ends the session, unless that would interrupt a program on the
        /// guard list. Then `risky` asks first.
        #[qinvokable]
        fn close_session(self: &Self);

        /// Closes what the last `risky` was about.
        #[qinvokable]
        fn close_anyway(self: &Self);

        /// Divides a pane. The new one is on its `right`, or else below it.
        #[qinvokable]
        fn split(self: &Self, pane: i32, right: bool);

        #[qinvokable]
        fn focus_pane(self: &Self, pane: i32);

        /// Moves the focus `left`, `right`, `up` or `down`.
        #[qinvokable]
        fn focus_towards(self: &Self, direction: &QString);

        /// Moves the divider beside the focus `left`, `right`, `up` or `down`.
        #[qinvokable]
        fn grow(self: &Self, direction: &QString);

        /// Lets a pane fill its tab and shows it, or ends that.
        #[qinvokable]
        fn zoom_pane(self: &Self, pane: i32);

        /// Puts a divider of the current tab at a share of what it divides.
        #[qinvokable]
        fn set_ratio(self: &Self, divider: i32, ratio: f64);

        /// Measures the processes in the current tab, and in another pane
        /// unless that is 0.
        #[qinvokable]
        fn measure(self: &Self, other: i32);

        // `revision` only tells QML to ask again after a change.

        /// Whether a pane can be seen.
        #[qinvokable]
        fn is_shown(self: &Self, pane: i32, revision: i32) -> bool;

        /// Whether a pane shares its tab with others.
        #[qinvokable]
        fn has_neighbours(self: &Self, pane: i32, revision: i32) -> bool;

        /// Where a pane goes in an area of this size. A physical pixel is
        /// `pixel` wide.
        #[qinvokable]
        fn place(
            self: &Self,
            pane: i32,
            width: f64,
            height: f64,
            pixel: f64,
            revision: i32,
        ) -> QRectF;

        /// The dividers of the current tab, each with its `index`, `vertical`,
        /// `line`, the `whole` that it divides, and the part of the line to
        /// `mark` because it touches the pane in focus.
        #[qinvokable]
        fn dividers(
            self: &Self,
            width: f64,
            height: f64,
            pixel: f64,
            revision: i32,
        ) -> QListQVariant;
    }

    impl cxx_qt::Threading for Mux {}
}

/// State of a [`ffi::Mux`].
#[derive(Default)]
pub struct MuxRust {
    /// Name of the session.
    name: QString,
    /// What to show on each tab, see [`tab_for_qml`].
    tabs: QList<QVariant>,
    /// Index of the tab in front.
    current: i32,
    /// The IDs of all panes in all tabs.
    panes: QList<QVariant>,
    /// The ID of the pane that gets the keys.
    focus: i32,
    /// Whether the tab in front has more than one pane.
    several: bool,
    /// Whether the one in focus covers the others.
    zoomed: bool,
    /// Counts the changes of the session, so that QML can react to them.
    revision: i32,
    /// Why there is no connection, or nothing.
    error: QString,
    /// Whether the shells run in the daemon, and outlive the window.
    kept: bool,
    /// The other sessions of the daemon, for the start page.
    saved: QList<QVariant>,
    session: Option<Session>,
    risky: Option<Target>,
}

impl ffi::Mux {
    fn start(self: Pin<&mut Self>) {
        let thread = self.qt_thread();
        client().set_waker(move || {
            // Fails only while the window is closing.
            let _ = thread.queue(Self::update);
        });
    }

    /// Runs on the GUI thread after something changed.
    fn update(mut self: Pin<&mut Self>) {
        for event in client().answer() {
            match event {
                Event::Copy(text) => desktop::set_clipboard(&QString::from(&text), false),
                Event::Risky { target, reason } => {
                    self.as_mut().rust_mut().risky = Some(target);
                    self.as_mut().risky(QString::from(&reason));
                }
                Event::Failed(text) => self.as_mut().notice(QString::from(&text)),
                Event::Lost(text) => self.as_mut().set_error(QString::from(&text)),
                Event::Ended => self.as_mut().ended(),
                Event::Saved(sessions) => {
                    let mut list = QList::default();
                    sessions.iter().for_each(|info| list.append(saved_for_qml(info)));
                    self.as_mut().set_saved(list);
                }
            }
        }
        let kept = client().is_kept();
        if kept != self.kept {
            self.as_mut().set_kept(kept);
        }
        let session = client().session();
        if session != self.session {
            self.as_mut().show_session(session);
        }
        let mut tabs = QList::default();
        client().tabs().iter().for_each(|tab| tabs.append(tab_for_qml(tab)));
        self.set_tabs(tabs);
    }

    fn show_session(mut self: Pin<&mut Self>, session: Option<Session>) {
        self.as_mut().rust_mut().session = session;
        let Some(session) = &self.session else { return };
        let mut panes = QList::default();
        for pane in session.tabs.iter().flat_map(|tab| tab.layout.panes()) {
            panes.append(QVariant::from(&to_qml(*pane)));
        }
        let current = session.tabs.iter().position(|tab| tab.id == session.current).unwrap_or(0);
        let front = session.tabs.get(current);
        let focus = front.map_or(0, |tab| to_qml(tab.focus));
        let several = front.is_some_and(|tab| matches!(tab.layout, Layout::Split(_)));
        let zoomed = front.is_some_and(|tab| tab.zoomed);
        let name = QString::from(&session.name);
        let revision = self.revision + 1;
        // First the panes, so that the one in focus exists.
        self.as_mut().set_panes(panes);
        self.as_mut().set_name(name);
        self.as_mut().set_current(current as i32);
        self.as_mut().set_focus(focus);
        self.as_mut().set_several(several);
        self.as_mut().set_zoomed(zoomed);
        self.set_revision(revision);
    }

    fn apply_settings(&self) {
        client().configure(&settings::current());
    }

    fn keep(&self) {
        client().keep();
    }

    fn look_for_saved(&self) {
        client().look_for_saved();
    }

    fn open_saved(&self, name: &QString) {
        client().open_saved(&name.to_string());
    }

    fn forget(&self, name: &QString) {
        client().forget(name.to_string());
    }

    // --- Tabs and panes -------------------------------------------------------

    /// The tab in front.
    fn front(&self) -> Option<&Tab> {
        self.session.as_ref()?.tabs.get(usize::try_from(self.current).ok()?)
    }

    fn tab_of(&self, pane: i32) -> Option<&Tab> {
        let tabs = &self.session.as_ref()?.tabs;
        tabs.iter().find(|tab| tab.layout.panes().contains(&&from_qml(pane)))
    }

    fn open_tab(&self) {
        let layout = Layout::Pane(Start::default());
        client().send(&ToDaemon::NewTab { session: None, layout });
    }

    fn open_layout(self: Pin<&mut Self>, name: &QString) {
        match load_layout(&extilon_config::directory(), &name.to_string()) {
            Ok(layout) => client().send(&ToDaemon::NewTab { session: None, layout }),
            Err(error) => self.notice(QString::from(&error.to_string())),
        }
    }

    fn select_tab(&self, index: i32) {
        if let Some(tab) = self.tab_at(index) {
            client().send(&ToDaemon::SelectTab(tab.id));
        }
    }

    fn tab_at(&self, index: i32) -> Option<&Tab> {
        self.session.as_ref()?.tabs.get(usize::try_from(index).ok()?)
    }

    fn close_tab(&self, index: i32) {
        if let Some(tab) = self.tab_at(index) {
            client().send(&ToDaemon::Close { target: Target::Tab(tab.id), anyway: false });
        }
    }

    fn close_pane(&self, pane: i32) {
        let target = Target::Pane(from_qml(pane));
        client().send(&ToDaemon::Close { target, anyway: false });
    }

    fn close_session(&self) {
        let Some(name) = self.session.as_ref().map(|session| session.name.clone()) else { return };
        client().send(&ToDaemon::Close { target: Target::Session(name), anyway: false });
    }

    fn close_anyway(&self) {
        if let Some(target) = self.risky.clone() {
            client().send(&ToDaemon::Close { target, anyway: true });
        }
    }

    fn split(&self, pane: i32, right: bool) {
        let axis = if right { Axis::Right } else { Axis::Down };
        client().send(&ToDaemon::Split { pane: from_qml(pane), axis });
    }

    fn focus_pane(&self, pane: i32) {
        if pane != self.focus {
            client().send(&ToDaemon::Focus(from_qml(pane)));
        }
    }

    fn focus_towards(&self, direction: &QString) {
        if let Some(direction) = parse_direction(direction) {
            client().send(&ToDaemon::FocusTowards(direction));
        }
    }

    fn grow(&self, direction: &QString) {
        if let Some(direction) = parse_direction(direction) {
            client().send(&ToDaemon::Grow(direction));
        }
    }

    fn zoom_pane(&self, pane: i32) {
        // Zooming is about the pane in focus of the tab in front. The menu of
        // another tab makes it that first.
        if let Some(tab) = self.tab_of(pane) {
            client().send(&ToDaemon::SelectTab(tab.id));
            client().send(&ToDaemon::Focus(from_qml(pane)));
            client().send(&ToDaemon::ToggleZoom);
        }
    }

    fn set_ratio(&self, divider: i32, ratio: f64) {
        if let (Some(tab), Ok(divider)) = (self.front(), usize::try_from(divider)) {
            client().send(&ToDaemon::SetRatio { tab: tab.id, divider, ratio: ratio as f32 });
        }
    }

    fn measure(&self, other: i32) {
        let front = self.front().into_iter().flat_map(|tab| tab.layout.panes());
        let mut panes: Vec<PaneId> = front.copied().collect();
        if other != 0 && !panes.contains(&from_qml(other)) {
            panes.push(from_qml(other));
        }
        client().send(&ToDaemon::Measure(panes));
    }

    // --- Geometry -------------------------------------------------------------

    fn is_shown(&self, pane: i32, _revision: i32) -> bool {
        let pane = from_qml(pane);
        self.front().is_some_and(|tab| {
            tab.layout.panes().contains(&&pane) && (!tab.zoomed || tab.focus == pane)
        })
    }

    fn has_neighbours(&self, pane: i32, _revision: i32) -> bool {
        self.tab_of(pane).is_some_and(|tab| matches!(tab.layout, Layout::Split(_)))
    }

    fn place(&self, pane: i32, width: f64, height: f64, pixel: f64, _revision: i32) -> QRectF {
        let area = Rect { x: 0.0, y: 0.0, width, height };
        let tab = self.tab_of(pane);
        tab.and_then(|tab| place(tab, from_qml(pane), area, pixel)).map(rect).unwrap_or_default()
    }

    fn dividers(&self, width: f64, height: f64, pixel: f64, _revision: i32) -> QList<QVariant> {
        let mut list = QList::default();
        let Some(tab) = self.front().filter(|tab| !tab.zoomed) else { return list };
        let area = Rect { x: 0.0, y: 0.0, width, height };
        let focus = place(tab, tab.focus, area, pixel).unwrap_or_default();
        for divider in tab.layout.arrange(area, pixel).dividers {
            let mark = touching(divider.axis, divider.line, focus).unwrap_or_default();
            list.append(object(&[
                ("index", QVariant::from(&(divider.index as i32))),
                ("vertical", QVariant::from(&(divider.axis == Axis::Right))),
                ("line", QVariant::from(&rect(divider.line))),
                ("whole", QVariant::from(&rect(divider.whole))),
                ("mark", QVariant::from(&rect(mark))),
            ]));
        }
        list
    }
}

/// Attaches to a session on a thread of its own, so that the shell and Qt
/// start at the same time.
pub(crate) fn attach(place: Place, session: Named, start: Layout<Start>) {
    thread::spawn(move || client().run(place, session, start));
}

/// Where a pane goes. A zoomed one fills the area, the others keep their place
/// behind it, so that their programs do not notice.
fn place(tab: &Tab, pane: PaneId, area: Rect, pixel: f64) -> Option<Rect> {
    if tab.zoomed && pane == tab.focus {
        return Some(area);
    }
    let panes = tab.layout.arrange(area, pixel).panes;
    panes.into_iter().find(|(id, _)| *id == pane).map(|(_, rect)| rect)
}

/// The part of a line that runs along the edge of a pane, if any.
fn touching(axis: Axis, line: Rect, pane: Rect) -> Option<Rect> {
    let same = |a: f64, b: f64| (a - b).abs() < 0.01;
    let overlap = |a: f64, a_size: f64, b: f64, b_size: f64| {
        let (start, end) = (a.max(b), (a + a_size).min(b + b_size));
        (end > start).then_some((start, end - start))
    };
    match axis {
        Axis::Right => {
            let beside = same(line.x + line.width, pane.x) || same(pane.x + pane.width, line.x);
            let (y, height) = overlap(line.y, line.height, pane.y, pane.height)?;
            beside.then_some(Rect { y, height, ..line })
        }
        Axis::Down => {
            let beside = same(line.y + line.height, pane.y) || same(pane.y + pane.height, line.y);
            let (x, width) = overlap(line.x, line.width, pane.x, pane.width)?;
            beside.then_some(Rect { x, width, ..line })
        }
    }
}

// --- Conversions for QML ------------------------------------------------------

/// QML has no unsigned integers. The IDs count up from 1, so that 0 can stand
/// for no pane.
fn to_qml(pane: PaneId) -> i32 {
    pane.0.cast_signed()
}

pub(crate) fn from_qml(pane: i32) -> PaneId {
    PaneId(pane.cast_unsigned())
}

fn rect(rect: Rect) -> QRectF {
    QRectF::new(rect.x, rect.y, rect.width, rect.height)
}

fn parse_direction(text: &QString) -> Option<Direction> {
    match text.to_string().as_str() {
        "left" => Some(Direction::Left),
        "right" => Some(Direction::Right),
        "up" => Some(Direction::Up),
        "down" => Some(Direction::Down),
        _ => None,
    }
}

/// An object with these properties.
pub(crate) fn object(properties: &[(&str, QVariant)]) -> QVariant {
    let mut map = QMap::<QMapPair_QString_QVariant>::default();
    for (name, value) in properties {
        map.insert(QString::from(*name), value.clone());
    }
    QVariant::from(&map)
}

fn saved_for_qml(info: &SessionInfo) -> QVariant {
    let count = |number: usize, what: &str| {
        format!("{number} {what}{}", if number == 1 { "" } else { "s" })
    };
    let size = format!("{}, {}", count(info.tabs, "tab"), count(info.panes, "pane"));
    object(&[
        ("name", QVariant::from(&QString::from(&info.name))),
        ("size", QVariant::from(&QString::from(&size))),
        ("running", QVariant::from(&info.running)),
        ("windows", QVariant::from(&(info.windows as i32))),
    ])
}

fn tab_for_qml(tab: &TabSummary) -> QVariant {
    let meter = tab.usage.map(describe).unwrap_or_default();
    object(&[
        ("title", QVariant::from(&QString::from(&tab.title))),
        ("meter", QVariant::from(&QString::from(&meter))),
        ("ports", QVariant::from(&addresses(&tab.listeners))),
        ("root", QVariant::from(&tab.root)),
        ("paused", QVariant::from(&tab.paused)),
        ("focus", QVariant::from(&to_qml(tab.focus))),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use extilon_proto::TabId;

    const AREA: Rect = Rect { x: 0.0, y: 0.0, width: 201.0, height: 101.0 };

    /// Pane 1 on the left, 2 above 3 on the right.
    fn tab(focus: u32) -> Tab {
        let mut layout = Layout::Pane(PaneId(1));
        layout.split_pane(PaneId(1), Axis::Right, PaneId(2));
        layout.split_pane(PaneId(2), Axis::Down, PaneId(3));
        Tab { id: TabId(1), layout, focus: PaneId(focus), zoomed: false }
    }

    #[test]
    fn a_zoomed_pane_covers_the_others() {
        let mut tab = tab(2);
        let behind = place(&tab, PaneId(1), AREA, 1.0);
        assert_eq!(behind, Some(Rect { x: 0.0, y: 0.0, width: 100.0, height: 101.0 }));
        tab.zoomed = true;
        assert_eq!(place(&tab, PaneId(2), AREA, 1.0), Some(AREA));
        assert_eq!(place(&tab, PaneId(1), AREA, 1.0), behind);
        assert_eq!(place(&tab, PaneId(9), AREA, 1.0), None);
    }

    #[test]
    fn only_the_edges_of_the_focus_are_marked() {
        let marks = |focus| {
            let tab = tab(focus);
            let pane = place(&tab, tab.focus, AREA, 1.0).expect("exists");
            let dividers = tab.layout.arrange(AREA, 1.0).dividers;
            dividers.iter().map(|d| touching(d.axis, d.line, pane)).collect::<Vec<_>>()
        };
        let (left, right) = (marks(1), marks(3));
        // The left pane touches the whole vertical line and not the other one.
        assert_eq!(left, [Some(Rect { x: 100.0, y: 0.0, width: 1.0, height: 101.0 }), None]);
        // The one at the bottom right touches both, but only half of the first.
        assert_eq!(right[0], Some(Rect { x: 100.0, y: 51.0, width: 1.0, height: 50.0 }));
        assert_eq!(right[1], Some(Rect { x: 101.0, y: 50.0, width: 100.0, height: 1.0 }));
    }
}
