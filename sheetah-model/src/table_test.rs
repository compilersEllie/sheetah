#[cfg(test)]
mod tests {
    use crate::editor::Index;
    use crate::error::{Result, SheetahError};
    use crate::shape::{Dimension, Shape};
    use crate::table::*;
    use proptest::prelude::*;

    #[test]
    fn test_table_name() {
        let name = TableName {
            name: Some("test_table".to_string()),
            clash: 0,
        };
        let table = Table::named(name.clone());
        assert_eq!(table.name(), &Some(name));
    }

    #[test]
    fn test_table_unnamed() {
        let table = Table::unnamed();
        assert_eq!(table.name(), &None);
    }

    #[test]
    fn test_table_id() {
        let table = Table::unnamed();
        let id1 = table.id();
        let id2 = table.id();
        assert_eq!(id1, id2);
    }

    #[test]
    fn test_table_dims() {
        let mut shape = Shape::default();
        shape.columns = Dimension::default();
        shape.rows = Dimension::default();
        // Add some columns and rows to shape
        for i in 0..3 {
            shape.columns.add(None, i).unwrap();
        }
        for i in 0..2 {
            shape.rows.add(None, i).unwrap();
        }

        let table = Table {
            name: None,
            dependencies: Default::default(),
            derivation: vec![],
            shape,
        };

        assert_eq!(table.dims().column, Index::new(3));
        assert_eq!(table.dims().row, Index::new(2));
    }

    #[test]
    fn table_name_validate_rejects_blank_names() {
        assert!(TableName::validate("Budget").is_ok());
        assert!(matches!(
            TableName::validate(""),
            Err(SheetahError::InvalidTableName(_))
        ));
        assert!(matches!(
            TableName::validate("   "),
            Err(SheetahError::InvalidTableName(_))
        ));
    }

    #[test]
    fn table_display_name_falls_back_to_untitled() {
        let unnamed = Table::unnamed();
        assert_eq!(unnamed.display_name(), "Untitled");

        let blank = Table::named(TableName {
            name: Some("   ".to_string()),
            clash: 0,
        });
        assert_eq!(blank.display_name(), "   ");
    }

    #[test]
    fn table_id_raw_roundtrip() {
        let id = TableId::new(42);
        assert_eq!(id.raw(), 42);
        assert_eq!(TableId::new(id.raw()), id);
    }

    #[test]
    fn table_id_is_content_derived_and_changes_on_rename() {
        let mut table = Table::named(TableName {
            name: Some("Sheet1".to_string()),
            clash: 0,
        });
        let original = table.id();

        table.name = Some(TableName {
            name: Some("Budget".to_string()),
            clash: 0,
        });

        assert_ne!(table.id(), original);
    }

    #[test]
    fn table_id_changes_when_shape_changes() -> Result<()> {
        let mut table = Table::unnamed();
        let original = table.id();
        table.shape.columns.add(None, 1)?;
        assert_ne!(table.id(), original);
        Ok(())
    }

    #[test]
    fn table_id_is_stable_for_identical_content() {
        let a = Table::named(TableName {
            name: Some("A".to_string()),
            clash: 0,
        });
        let b = a.clone();
        assert_eq!(a.id(), b.id());
    }

    #[test]
    fn unnamed_table_has_no_name() {
        let table = Table::unnamed();
        assert_eq!(table.name(), &None);
        assert_eq!(table.display_name(), "Untitled");
        assert_eq!(table.dims(), crate::editor::Pos::default());
    }

    proptest! {
        #[test]
        fn table_name_validate_rejects_blank_strings(s in "\\s*") {
            prop_assert!(TableName::validate(&s).is_err());
        }

        #[test]
        fn table_name_validate_accepts_names_with_visible_chars(
            prefix in "\\s{0,3}",
            mid in "[A-Za-z0-9_-][A-Za-z0-9 _-]{0,19}",
            suffix in "\\s{0,3}",
        ) {
            let name = format!("{prefix}{mid}{suffix}");
            prop_assert!(TableName::validate(&name).is_ok());
        }
    }
}
