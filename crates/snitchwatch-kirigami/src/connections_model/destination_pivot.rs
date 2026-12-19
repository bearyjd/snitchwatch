//! The reverse pivot (destination to apps): set or clear the filter's
//! [`DestinationScope`] and show the result grouped, so the level-0 headers
//! are the apps that connected. Session-only, like the geo scope.
use super::*;
use crate::connections::filter::DestinationScope;

impl qobject::ConnectionsModel {
    pub(super) fn set_destination_pivot(
        mut self: Pin<&mut Self>,
        kind: &QString,
        key: &QString,
    ) -> bool {
        let (kind, key) = (kind.to_string(), key.to_string());
        let scope = if kind.is_empty() && key.is_empty() {
            None
        } else {
            let Some(scope) = DestinationScope::parse(&kind, &key) else {
                return false;
            };
            Some(scope)
        };
        let pivoting = scope.is_some();
        // The apps are the grouped view's headers: switch first (a no-op when
        // already grouped), so the filter below is applied once to that view.
        if pivoting {
            self.as_mut().set_grouped_mode(true);
        }
        let mut filter = self.store.filter().clone();
        filter.set_destination_scope(scope);
        // Flush/rebuild keeps every other search and filter option.
        self.apply_filter(filter);
        true
    }
}
