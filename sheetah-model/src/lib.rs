pub mod backend;
pub mod backends;
pub mod command;

#[cfg(test)]
mod command_test;

#[cfg(test)]
mod contract_docs_test;

pub mod content;
pub mod csv;

#[cfg(test)]
mod content_test;

pub mod cursor;

#[cfg(test)]
mod cursor_test;

pub mod editor;
pub mod error;
pub mod frontend;

#[cfg(test)]
mod frontend_test;

#[cfg(test)]
mod editor_test;

pub mod optic;

#[cfg(test)]
mod optic_test;

pub mod markdown;

#[cfg(test)]
mod markdown_test;

pub mod note;

#[cfg(test)]
mod note_test;

#[cfg(test)]
mod note_test_extra;

pub mod note_search;

#[cfg(test)]
mod note_search_test;

pub mod note_store;

#[cfg(test)]
mod note_store_test;

pub mod notes_session;

#[cfg(test)]
mod notes_session_test;

pub mod search_index;

#[cfg(test)]
mod search_index_test;

pub mod optic_store;

#[cfg(test)]
mod optic_store_test;

#[cfg(test)]
mod csv_test;
pub mod schema;

#[cfg(test)]
mod schema_test;

pub mod settings;

#[cfg(test)]
mod settings_test;

pub mod optics;
pub mod shape;

pub mod session;

#[cfg(test)]
mod shape_test;
pub mod table;

#[cfg(test)]
mod table_test;
pub mod tags;

#[cfg(test)]
mod tags_test;
pub mod tree;

#[cfg(test)]
mod tree_test;
pub mod value;

#[cfg(test)]
mod value_test;
pub mod view;

#[cfg(test)]
mod view_test;
pub mod workspace;

pub mod workspace_session;

#[cfg(test)]
mod workspace_session_test;
