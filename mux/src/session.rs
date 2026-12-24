// SPDX-License-Identifier: GPL-3.0-or-later
//! Sessions with their tabs and panes, as plain data.
//!
//! These functions only decide what is where. Starting and ending the shells
//! is up to `server.rs`.

use extilon_layout::{Axis, Direction, Layout};
use extilon_proto::{PaneId, Session as State, Tab, TabId};

/// A session.
pub(crate) struct Session {
    /// What its windows see.
    pub state: State,
    /// The environment of new shells, from the window that created it.
    pub env: Vec<(String, String)>,
    /// Counts up when the last window leaves, to find the one left last.
    pub left: u64,
}

impl Session {
    pub(crate) fn new(name: String, env: Vec<(String, String)>, first: Tab) -> Self {
        let state = State { name, current: first.id, tabs: vec![first], paused: Vec::new() };
        Self { state, env, left: 0 }
    }

    pub(crate) fn panes(&self) -> Vec<PaneId> {
        self.state.tabs.iter().flat_map(|tab| tab.layout.panes()).copied().collect()
    }

    pub(crate) fn tab_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.state.tabs.iter_mut().find(|tab| tab.id == id)
    }

    /// The tab that contains a pane.
    pub(crate) fn tab_of(&mut self, pane: PaneId) -> Option<&mut Tab> {
        self.state.tabs.iter_mut().find(|tab| tab.layout.panes().contains(&&pane))
    }

    /// The tab in front.
    pub(crate) fn current_mut(&mut self) -> Option<&mut Tab> {
        self.tab_mut(self.state.current)
    }

    /// The pane that gets the keys.
    pub(crate) fn focus(&self) -> Option<PaneId> {
        let tab = self.state.tabs.iter().find(|tab| tab.id == self.state.current)?;
        Some(tab.focus)
    }

    /// Adds a tab at the end and shows it.
    pub(crate) fn add_tab(&mut self, tab: Tab) {
        self.state.current = tab.id;
        self.state.tabs.push(tab);
    }

    pub(crate) fn select(&mut self, tab: TabId) {
        if self.tab_mut(tab).is_some() {
            self.state.current = tab;
        }
    }

    /// Removes a pane, and its tab if that was the last one. Returns false if
    /// the session is empty now.
    pub(crate) fn remove(&mut self, pane: PaneId) -> bool {
        let Some(index) =
            self.state.tabs.iter().position(|tab| tab.layout.panes().contains(&&pane))
        else {
            return true;
        };
        let tab = &mut self.state.tabs[index];
        if let Some((layout, next)) = tab.layout.clone().remove(pane) {
            tab.layout = layout;
            if tab.focus == pane {
                (tab.focus, tab.zoomed) = (next, false);
            }
            return true;
        }
        let removed = self.state.tabs.remove(index).id;
        if removed == self.state.current {
            // The next tab takes its place, or the one before at the end.
            let next = self.state.tabs.get(index).or(self.state.tabs.last());
            let Some(next) = next else { return false };
            self.state.current = next.id;
        }
        true
    }
}

/// What the shortcuts for panes do to the tab in front.
pub(crate) trait TabExt {
    fn split(&mut self, pane: PaneId, axis: Axis, new: PaneId);
    fn focus_towards(&mut self, direction: Direction);
    fn toggle_zoom(&mut self);
}

impl TabExt for Tab {
    fn split(&mut self, pane: PaneId, axis: Axis, new: PaneId) {
        self.layout.split_pane(pane, axis, new);
        (self.focus, self.zoomed) = (new, false);
    }

    fn focus_towards(&mut self, direction: Direction) {
        if let Some(next) = self.layout.neighbour(self.focus, direction) {
            (self.focus, self.zoomed) = (next, false);
        }
    }

    fn toggle_zoom(&mut self) {
        // A single pane fills its tab anyway.
        self.zoomed = !self.zoomed && matches!(self.layout, Layout::Split(_));
    }
}

/// The first number that is not the name of a session yet.
pub(crate) fn free_name(sessions: &[Session]) -> String {
    let taken = |name: &String| sessions.iter().any(|session| session.state.name == *name);
    (1..).map(|number: u32| number.to_string()).find(|name| !taken(name)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(id: u32) -> Tab {
        let pane = PaneId(id * 10);
        Tab { id: TabId(id), layout: Layout::Pane(pane), focus: pane, zoomed: false }
    }

    fn session(tabs: u32) -> Session {
        let mut session = Session::new("test".into(), Vec::new(), tab(1));
        (2..=tabs).for_each(|id| session.add_tab(tab(id)));
        session
    }

    #[test]
    fn a_closed_tab_shows_the_one_beside_it() {
        let mut session = session(3);
        assert_eq!(session.state.current, TabId(3));
        assert!(session.remove(PaneId(30)));
        assert_eq!(session.state.current, TabId(2));
        session.select(TabId(1));
        assert!(session.remove(PaneId(10)));
        assert_eq!(session.state.current, TabId(2));
        assert!(!session.remove(PaneId(20)), "nothing is left");
    }

    #[test]
    fn closing_another_tab_changes_nothing_in_front() {
        let mut session = session(3);
        session.select(TabId(2));
        session.select(TabId(99));
        assert!(session.remove(PaneId(10)));
        assert_eq!((session.state.current, session.focus()), (TabId(2), Some(PaneId(20))));
    }

    #[test]
    fn zoom_ends_when_the_view_has_to_change() {
        let mut session = session(1);
        let tab = session.current_mut().expect("a tab");
        tab.toggle_zoom();
        assert!(!tab.zoomed, "a single pane");
        tab.split(PaneId(10), Axis::Right, PaneId(11));
        assert_eq!(tab.focus, PaneId(11));
        tab.toggle_zoom();
        tab.focus_towards(Direction::Right);
        assert!(tab.zoomed, "there is nothing to the right");
        tab.focus_towards(Direction::Left);
        assert_eq!((tab.focus, tab.zoomed), (PaneId(10), false));

        tab.toggle_zoom();
        assert!(session.remove(PaneId(11)));
        session.current_mut().expect("a tab").split(PaneId(10), Axis::Down, PaneId(12));
        session.current_mut().expect("a tab").toggle_zoom();
        assert!(session.remove(PaneId(12)));
        assert_eq!(session.focus(), Some(PaneId(10)));
        assert!(!session.state.tabs[0].zoomed);
    }

    #[test]
    fn new_sessions_are_numbered() {
        let named = |name: &str| Session::new(name.into(), Vec::new(), tab(1));
        assert_eq!(free_name(&[]), "1");
        assert_eq!(free_name(&[named("1"), named("work"), named("3")]), "2");
    }
}
