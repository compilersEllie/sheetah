//! SVG icon pack embedded in the binary.
//!
//! The icons are 24x24 stroke glyphs in the Lucide style (ISC license). They are embedded via
//! [`AssetSource`] and rendered with [`gpui::svg`], which tints them with the surrounding text
//! color, so every icon follows the active theme automatically.

use gpui::{img, prelude::*, px, svg, AssetSource, Hsla, SharedString};
use std::borrow::Cow;

/// Every icon shipped with the app.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IconName {
    /// A spreadsheet table file.
    Table,
    /// A Markdown note file.
    Note,
    /// The tag search box.
    Search,
    /// An outgoing internal link.
    Link,
    /// A backlink to another note.
    Backlink,
    /// Create actions.
    Plus,
    /// Save actions.
    Save,
    /// Edit actions.
    Pencil,
    /// Delete actions.
    Trash,
    /// The app icon: rising bars (also the packaging/launcher icon).
    RisingBars,
    /// New-note actions (a document with a plus).
    FilePlus,
    /// The Settings tab and drawer button (a gear).
    Gear,
    /// Import actions (a down arrow into a tray).
    Download,
    /// Export actions (an up arrow out of a tray).
    Upload,
    /// Add-row actions (a table with a plus in its second row).
    RowPlus,
    /// Add-column actions (a table with a plus in its second column).
    ColumnPlus,
    /// Insert-row actions (a table with a plus in its first row).
    RowInsert,
    /// Insert-column actions (a table with a plus in its first column).
    ColumnInsert,
    /// Delete-row actions (a table with a minus in its first row).
    RowDelete,
    /// Delete-column actions (a table with a minus in its first column).
    ColumnDelete,
    /// Move-column-left actions (a left arrow in the second column).
    MoveColumnLeft,
    /// Move-column-right actions (a right arrow in the second column).
    MoveColumnRight,
    /// Random-note command (a die).
    Dice,
    /// Bookmark toggle.
    Bookmark,
    /// Pin toggle.
    Pin,
}

impl IconName {
    /// Every variant, in tree order. Tests use this to keep the pack honest.
    pub const ALL: [IconName; 25] = [
        IconName::Table,
        IconName::Note,
        IconName::Search,
        IconName::Link,
        IconName::Backlink,
        IconName::Plus,
        IconName::Save,
        IconName::Pencil,
        IconName::Trash,
        IconName::RisingBars,
        IconName::FilePlus,
        IconName::Gear,
        IconName::Download,
        IconName::Upload,
        IconName::RowPlus,
        IconName::ColumnPlus,
        IconName::RowInsert,
        IconName::ColumnInsert,
        IconName::RowDelete,
        IconName::ColumnDelete,
        IconName::MoveColumnLeft,
        IconName::MoveColumnRight,
        IconName::Dice,
        IconName::Bookmark,
        IconName::Pin,
    ];

    /// Asset path resolved through the application's [`AssetSource`].
    pub fn path(self) -> &'static str {
        match self {
            IconName::Table => "icons/table.svg",
            IconName::Note => "icons/note.svg",
            IconName::Search => "icons/search.svg",
            IconName::Link => "icons/link.svg",
            IconName::Backlink => "icons/backlink.svg",
            IconName::Plus => "icons/plus.svg",
            IconName::Save => "icons/save.svg",
            IconName::Pencil => "icons/pencil.svg",
            IconName::Trash => "icons/trash.svg",
            IconName::RisingBars => "icons/rising-bars.svg",
            IconName::FilePlus => "icons/file-plus.svg",
            IconName::Gear => "icons/settings.svg",
            IconName::Download => "icons/download.svg",
            IconName::Upload => "icons/upload.svg",
            IconName::RowPlus => "icons/row-plus.svg",
            IconName::ColumnPlus => "icons/column-plus.svg",
            IconName::RowInsert => "icons/row-insert.svg",
            IconName::ColumnInsert => "icons/column-insert.svg",
            IconName::RowDelete => "icons/row-delete.svg",
            IconName::ColumnDelete => "icons/column-delete.svg",
            IconName::MoveColumnLeft => "icons/move-column-left.svg",
            IconName::MoveColumnRight => "icons/move-column-right.svg",
            IconName::Dice => "icons/dice.svg",
            IconName::Bookmark => "icons/bookmark.svg",
            IconName::Pin => "icons/pin.svg",
        }
    }
}

/// One tinted icon, sized for the surrounding text. The SVG renderer applies the given color
/// over the glyph, so icons follow the active theme.
pub fn icon(name: IconName, color: Hsla, size: f32) -> impl IntoElement {
    let square = px(size);
    svg()
        .path(name.path())
        .size(square)
        .text_color(color)
        .into_any_element()
}

/// The app icon (Rising Bars) at `size`, in its own settled colours. The SVG
/// renderer here is monochrome (it tints every path with the text colour), so
/// the full-colour logo goes through the raster asset instead.
pub fn app_icon(size: f32) -> impl IntoElement {
    img("icons/sheetah-app.png")
        .w(px(size))
        .h(px(size))
        .into_any_element()
}

/// Application assets: the embedded icon pack. `list` reports every icon so tests and future
/// pickers can enumerate the pack without touching the filesystem.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let bytes = match path {
            "icons/table.svg" => &include_bytes!("../assets/icons/table.svg")[..],
            "icons/note.svg" => &include_bytes!("../assets/icons/note.svg")[..],
            "icons/search.svg" => &include_bytes!("../assets/icons/search.svg")[..],
            "icons/link.svg" => &include_bytes!("../assets/icons/link.svg")[..],
            "icons/backlink.svg" => &include_bytes!("../assets/icons/backlink.svg")[..],
            "icons/plus.svg" => &include_bytes!("../assets/icons/plus.svg")[..],
            "icons/save.svg" => &include_bytes!("../assets/icons/save.svg")[..],
            "icons/pencil.svg" => &include_bytes!("../assets/icons/pencil.svg")[..],
            "icons/trash.svg" => &include_bytes!("../assets/icons/trash.svg")[..],
            "icons/rising-bars.svg" => &include_bytes!("../assets/icons/rising-bars.svg")[..],
            "icons/file-plus.svg" => &include_bytes!("../assets/icons/file-plus.svg")[..],
            "icons/settings.svg" => &include_bytes!("../assets/icons/settings.svg")[..],
            "icons/download.svg" => &include_bytes!("../assets/icons/download.svg")[..],
            "icons/upload.svg" => &include_bytes!("../assets/icons/upload.svg")[..],
            "icons/row-plus.svg" => &include_bytes!("../assets/icons/row-plus.svg")[..],
            "icons/column-plus.svg" => &include_bytes!("../assets/icons/column-plus.svg")[..],
            "icons/row-insert.svg" => &include_bytes!("../assets/icons/row-insert.svg")[..],
            "icons/column-insert.svg" => &include_bytes!("../assets/icons/column-insert.svg")[..],
            "icons/row-delete.svg" => &include_bytes!("../assets/icons/row-delete.svg")[..],
            "icons/column-delete.svg" => &include_bytes!("../assets/icons/column-delete.svg")[..],
            "icons/move-column-left.svg" => {
                &include_bytes!("../assets/icons/move-column-left.svg")[..]
            }
            "icons/move-column-right.svg" => {
                &include_bytes!("../assets/icons/move-column-right.svg")[..]
            }
            "icons/dice.svg" => &include_bytes!("../assets/icons/dice.svg")[..],
            "icons/bookmark.svg" => &include_bytes!("../assets/icons/bookmark.svg")[..],
            "icons/pin.svg" => &include_bytes!("../assets/icons/pin.svg")[..],
            "icons/sheetah-app.png" => &include_bytes!("../assets/icons/sheetah-app.png")[..],
            _ => return Ok(None),
        };
        Ok(Some(Cow::Borrowed(bytes)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        let names = if path == "icons" || path == "icons/" {
            IconName::ALL
                .iter()
                .map(|name| name.path().into())
                .collect()
        } else {
            Vec::new()
        };
        Ok(names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_loads_a_valid_svg() {
        let assets = Assets;
        for name in IconName::ALL {
            let loaded = assets.load(name.path()).expect("icon path should resolve");
            let bytes = loaded.expect("icon should exist");
            assert!(bytes.starts_with(b"<svg"), "{} is not an SVG", name.path());
            assert!(bytes.len() > 100, "{} looks truncated", name.path());
        }
    }

    #[test]
    fn unknown_assets_are_reported_as_missing() {
        let assets = Assets;
        assert!(assets.load("icons/missing.svg").unwrap().is_none());
        assert!(assets.load("fonts/whatever.ttf").unwrap().is_none());
    }

    #[test]
    fn listing_the_pack_reports_every_icon() {
        let listed = Assets.list("icons").unwrap();
        assert_eq!(listed.len(), IconName::ALL.len());
        for name in IconName::ALL {
            assert!(listed.iter().any(|path| path.as_ref() == name.path()));
        }
    }

    #[test]
    fn icon_elements_construct_without_a_window() {
        let _ = icon(IconName::Table, gpui::black(), 16.0);
    }
}
