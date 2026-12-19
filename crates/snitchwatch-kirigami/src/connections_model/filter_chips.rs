//! Filter chips: the model side of `ConnectionsFilterChips.qml`. The chips are
//! a view of the search text (`connections/filter/chips.rs`); both mutators
//! write the text back through [`set_filter_query`], so `filterText`, the
//! search field and the visible rows follow with no separate state.
use super::*;
use crate::connections::filter::chips;

impl qobject::ConnectionsModel {
    pub(super) fn filter_chips_json(&self, query: &QString) -> QString {
        QString::from(chips::chips_json(
            &query.to_string(),
            self.store.filter().geo_database_installed(),
        ))
    }

    pub(super) fn remove_filter_chip(self: Pin<&mut Self>, index: i32) {
        let Ok(index) = usize::try_from(index) else {
            return;
        };
        let Some(query) = chips::remove_chip(self.store.filter().query(), index) else {
            return;
        };
        self.set_filter_query(&QString::from(query));
    }

    pub(super) fn add_filter_chip(
        self: Pin<&mut Self>,
        kind: &QString,
        value: &QString,
    ) -> QString {
        match chips::add_chip(
            self.store.filter().query(),
            &kind.to_string(),
            &value.to_string(),
        ) {
            Ok(query) => {
                self.set_filter_query(&QString::from(query));
                QString::default()
            }
            Err(why) => QString::from(why),
        }
    }
}
