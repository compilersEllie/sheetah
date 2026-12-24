//! Sheetah's shared domain and session model.
//!
//! `sheetah-model` owns the data model, commands, persistence backends, and the session/front-end
//! contract used by the desktop (GPUI), terminal (TUI), Android (Parallax), and CLI shells.

pub mod frontend;
pub mod notes_command;

mod backend;
mod backends;
mod command;
#[cfg(all(test, feature = "backend-memory"))]
mod command_context_test;
#[cfg(test)]
mod command_test;

pub use command::{AppCommand, PaletteView, ShortcutRef, shortcut_reference};
pub use note_search::{GlobalHitSource, GlobalSearchHit, SearchHit};
pub use settings::{
    BindingId, BindingRow, GridBindingId, Keybindings, NotesBindingId, Settings, SettingsAction,
    SettingsCommand, SettingsScope, SettingsUndoHistory,
};
mod content;
#[cfg(test)]
mod content_test;
#[cfg(test)]
mod contract_docs_test;
mod csv;
#[cfg(test)]
mod csv_test;
mod cursor;
#[cfg(test)]
mod cursor_test;
mod editor;
#[cfg(test)]
mod editor_test;
pub mod error;
mod executor;
#[cfg(test)]
mod executor_test;
mod formula;
#[cfg(test)]
mod formula_test;
pub mod i18n;
#[cfg(test)]
mod i18n_test;
mod markdown;
#[cfg(test)]
mod markdown_test;
mod note;
mod note_search;
#[cfg(test)]
mod note_search_test;
mod note_store;
#[cfg(test)]
mod note_store_test;
#[cfg(test)]
mod note_test;
#[cfg(all(test, feature = "backend-memory"))]
mod notes_command_context_test;
mod notes_session;
#[cfg(test)]
mod notes_session_test;
mod optic;
mod optic_store;
#[cfg(test)]
mod optic_store_test;
#[cfg(test)]
mod optic_test;
mod optics;
mod presentation;
#[cfg(test)]
mod presentation_test;
mod reference;
#[cfg(test)]
mod reference_test;
pub mod saf_note_store;
mod schema;
#[cfg(test)]
mod schema_test;
mod search_index;
#[cfg(test)]
mod search_index_test;
mod session;
pub mod settings;
#[cfg(test)]
mod settings_test;

mod theme;

#[cfg(test)]
mod theme_test;

pub mod cached_remote;
#[cfg(test)]
mod cached_remote_test;
mod shape;
#[cfg(test)]
mod shape_test;
pub mod sync;
mod table;
#[cfg(test)]
mod table_test;
mod tags;
#[cfg(test)]
mod tags_test;
mod tree;
#[cfg(test)]
mod tree_test;
mod value;
#[cfg(test)]
mod value_test;
mod view;
#[cfg(test)]
mod view_test;
mod workspace;
#[cfg(all(test, feature = "backend-memory"))]
mod workspace_command_context_test;
mod workspace_session;
#[cfg(test)]
mod workspace_session_test;

/// Internal modules re-exported for `sheetah-conformance` and other test crates when the
/// `test-support` feature is enabled. Not part of the frontend contract.
#[cfg(feature = "test-support")]
pub mod test_support {
    pub mod backend {
        pub use crate::backend::*;
    }
    pub mod backends {
        pub use crate::backends::*;
    }
    pub mod editor {
        pub use crate::editor::*;
    }
    pub mod error {
        pub use crate::error::*;
    }
    pub mod formula {
        pub use crate::formula::*;
    }
    pub mod note_search {
        pub use crate::note_search::*;
    }
    pub mod schema {
        pub use crate::schema::*;
    }
    pub mod shape {
        pub use crate::shape::*;
    }
    pub mod sync {
        pub use crate::sync::*;
    }
    pub mod table {
        pub use crate::table::*;
    }
    pub mod tags {
        pub use crate::tags::*;
    }
    pub mod value {
        pub use crate::value::*;
    }
    pub mod view {
        pub use crate::view::*;
    }
}
