//! Dashboard navigation belongs to this machine, outside user settings.
use super::{
    app::{Action, App, Page},
    pages::analytics::Tab,
};
use crate::{fsx, paths};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Location {
    page: Page,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tab: Option<Tab>,
}

impl Location {
    pub(super) fn open(app: &mut App, page: Option<Page>, resume: bool) {
        let saved = resume
            .then(|| fsx::read_json::<Self>(&paths::last_page()).ok().flatten())
            .flatten();
        if let Some(page) = page.or(saved.map(|s| s.page)) {
            app.dispatch(Action::Go(page));
            if let Some(tab) = saved
                .and_then(|s| s.tab)
                .filter(|_| page == Page::Analytics)
            {
                app.dispatch(Action::AnalyticsTab(tab.index()));
            }
        }
    }

    pub(super) fn remember(app: &mut App, previous: &mut Option<Self>) {
        let here = Self {
            page: app.page,
            tab: (app.page == Page::Analytics).then_some(app.analytics.tab),
        };
        // Another dashboard may have saved its page since our last event.
        // The quit event always saves the page we actually left.
        if !app.quit && *previous == Some(here) {
            return;
        }
        *previous = Some(here);
        if let Err(error) = fsx::with_lock(&paths::root(), || {
            fsx::write_json(&paths::last_page(), &here)
        }) {
            app.fail(error.context("Could not remember the dashboard page"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_last_dashboard_to_quit_reclaims_its_page_and_tab() {
        let _sb = crate::testutil::Sandbox::new();
        let (mut first, _) = crate::tui::tests::app();
        let mut previous = None;
        first.dispatch(Action::Go(Page::Analytics));
        first.dispatch(Action::AnalyticsTab(Tab::Usage.index()));
        Location::remember(&mut first, &mut previous);
        let (mut second, _) = crate::tui::tests::app();
        second.dispatch(Action::Back);
        assert!(second.quit);
        Location::remember(&mut second, &mut None);
        first.dispatch(Action::Back);
        first.dispatch(Action::Back);
        assert!(first.quit);
        Location::remember(&mut first, &mut previous);
        let (mut next, _) = crate::tui::tests::app();
        Location::open(&mut next, None, true);
        assert_eq!(
            (next.page, next.analytics.tab),
            (Page::Analytics, Tab::Usage)
        );
    }

    #[test]
    fn last_page_and_tab_survive_navigation_without_an_exit() {
        let _sb = crate::testutil::Sandbox::new();
        let fresh = |resume| {
            let (mut app, _) = crate::tui::tests::app();
            Location::open(&mut app, None, resume);
            app
        };
        let mut app = fresh(true);
        assert_eq!(app.page, Page::Overview);
        let mut previous = None;
        app.dispatch(Action::Go(Page::Usage));
        Location::remember(&mut app, &mut previous);
        assert_eq!(fresh(true).page, Page::Usage);
        app.dispatch(Action::Go(Page::Analytics));
        Location::remember(&mut app, &mut previous);
        app.dispatch(Action::AnalyticsTab(Tab::Tokens.index()));
        Location::remember(&mut app, &mut previous);
        let restored = fresh(true);
        assert_eq!(
            (restored.page, restored.analytics.tab),
            (Page::Analytics, Tab::Tokens)
        );
        app.dispatch(Action::AnalyticsTab(Tab::GlobalResets.index()));
        Location::remember(&mut app, &mut previous);
        assert_eq!(fresh(true).analytics.tab, Tab::GlobalResets);
        assert_eq!(fresh(false).page, Page::Overview);
        for bad in [
            r#"{"page":"future"}"#,
            r#"{"page":"analytics","tab":"future"}"#,
            "{",
        ] {
            std::fs::write(paths::last_page(), bad).unwrap();
            assert_eq!(fresh(true).page, Page::Overview);
        }
    }
}
