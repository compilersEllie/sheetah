#[cfg(test)]
mod tests {
    use crate::editor::Index;
    use crate::error::Result;
    use crate::schema::{ColumnKind, ColumnSchema};
    use crate::shape::*;
    use crate::value::ValueInfo;
    use proptest::prelude::*;
    use stable_hash::crypto::CryptoStableHasher;
    use stable_hash::{FieldAddress, StableHash, StableHasher};

    #[test]
    fn test_dimension_add() -> Result<()> {
        let mut dim = Dimension::default();
        assert!(dim.is_empty());
        assert_eq!(dim.len(), Index::new(0));

        dim.add(None, 1)?;
        assert_eq!(dim.len(), Index::new(1));
        assert!(!dim.is_empty());

        dim.add(Some(0), 2)?;
        // [2, 1]
        assert_eq!(dim.order(), &[2, 1]);
        assert_eq!(dim.len(), Index::new(2));

        Ok(())
    }

    #[test]
    fn test_dimension_sort() {
        let mut dim = Dimension::default();
        dim.add_sort(1, SortOrder::Ascending);
        assert_eq!(dim.sort().len(), 1);
        assert!(matches!(dim.sort()[0].1, SortOrder::Ascending));

        dim.add_sort(1, SortOrder::Descending);
        assert_eq!(dim.sort().len(), 1);
        assert!(matches!(dim.sort()[0].1, SortOrder::Descending));

        dim.add_sort(2, SortOrder::Ascending);
        assert_eq!(dim.sort().len(), 2);

        dim.reset_sort();
        assert!(dim.sort().is_empty());
    }

    #[test]
    fn test_field_info() -> Result<()> {
        let mut info = FieldInfo::new(0, None, ValueInfo::default());

        assert_eq!(info.name(), "unnamed");
        assert_eq!(*info.id(), 0);

        info.set_id(1)?;
        assert_eq!(*info.id(), 1);

        assert!(info.set_id(2).is_err());

        info.set_name("test_field".to_string())?;
        assert_eq!(info.name(), "test_field");

        info.set_kind(ValueInfo::default());
        assert_eq!(info.kind().format(), &None);

        Ok(())
    }

    #[test]
    fn field_name_validation_returns_the_canonical_trimmed_name() {
        assert_eq!(
            FieldInfo::validate_name("  Amount  ").expect("valid name"),
            "Amount"
        );
        for invalid in ["", "   ", "bad\nname", "bad\tname"] {
            assert!(matches!(
                FieldInfo::validate_name(invalid),
                Err(crate::error::SheetahError::InvalidColumnName(_))
            ));
        }
    }

    #[test]
    fn field_names_are_trimmed_and_must_not_be_blank() {
        let mut info = FieldInfo::new(1, None, ValueInfo::default());
        info.set_name("  Amount  ".to_string()).expect("valid name");
        assert_eq!(info.stored_name(), Some("Amount"));

        let error = info
            .set_name("   ".to_string())
            .expect_err("blank column name");
        assert!(matches!(
            error,
            crate::error::SheetahError::InvalidColumnName(_)
        ));
        assert_eq!(info.stored_name(), Some("Amount"));
    }

    #[test]
    fn upsert_field_replaces_existing_and_appends_unknown() -> Result<()> {
        let mut shape = Shape::default();
        shape.add_field(FieldInfo::new(
            1,
            Some("old".to_string()),
            ValueInfo::default(),
        ))?;
        shape.add_field(FieldInfo::new(
            2,
            Some("keep".to_string()),
            ValueInfo::default(),
        ))?;

        let mut replacement = FieldInfo::new(1, Some("new".to_string()), ValueInfo::default());
        replacement.set_schema(ColumnSchema::manual(ColumnKind::Text));
        shape.upsert_field(replacement);

        assert_eq!(shape.fields().len(), 2);
        assert_eq!(shape.field(1).map(FieldInfo::name), Some("new"));
        assert_eq!(
            shape.field(1).map(FieldInfo::schema),
            Some(ColumnSchema::manual(ColumnKind::Text))
        );
        assert_eq!(shape.field(2).map(FieldInfo::name), Some("keep"));

        let mut appended = FieldInfo::new(3, Some("third".to_string()), ValueInfo::default());
        appended.set_schema(ColumnSchema::manual(ColumnKind::Bool));
        shape.upsert_field(appended);

        assert_eq!(shape.fields().len(), 3);
        assert_eq!(
            shape.field(3).map(FieldInfo::schema),
            Some(ColumnSchema::manual(ColumnKind::Bool))
        );
        Ok(())
    }

    #[test]
    fn test_sort_order_stable_hash() {
        let mut ascending = CryptoStableHasher::new();
        SortOrder::Ascending.stable_hash(FieldAddress::root(), &mut ascending);
        let _ = ascending.finish();

        let mut descending = CryptoStableHasher::new();
        SortOrder::Descending.stable_hash(FieldAddress::root(), &mut descending);
        let _ = descending.finish();
    }

    #[test]
    fn test_field_info_kind_mut() {
        let mut info = FieldInfo::new(1, None, ValueInfo::default());
        info.kind_mut().set_format(crate::optic::OpticId::new(7));

        assert_eq!(info.kind().format(), &Some(crate::optic::OpticId::new(7)));
    }

    #[test]
    fn test_shape() -> Result<()> {
        let mut shape = Shape::default();
        assert_eq!(shape.dims().column, Index::new(0));
        assert_eq!(shape.dims().row, Index::new(0));

        let info = FieldInfo::new(1, Some("f1".to_string()), ValueInfo::default());
        shape.add_field(info)?;
        assert_eq!(shape.fields().len(), 1);

        Ok(())
    }

    #[test]
    fn dimension_remove_drops_the_order_entry_and_its_sorts() {
        let mut dim = Dimension::default();
        dim.add(None, 1).expect("add 1");
        dim.add(None, 2).expect("add 2");
        dim.add(None, 3).expect("add 3");
        dim.add_sort(1, SortOrder::Ascending);
        dim.add_sort(3, SortOrder::Descending);

        assert!(dim.remove(2));
        assert_eq!(dim.order(), &[1, 3]);
        assert_eq!(dim.sort().len(), 2);

        assert!(dim.remove(1));
        assert_eq!(dim.order(), &[3]);
        assert_eq!(dim.sort(), &[(3, SortOrder::Descending)]);

        assert!(!dim.remove(99));
        assert_eq!(dim.order(), &[3]);
    }

    #[test]
    fn dimension_move_field_reorders_the_order_in_place() -> Result<()> {
        let mut dim = Dimension::default();
        for id in 1..=3 {
            dim.add(None, id)?;
        }

        dim.move_field(0, 2)?;
        assert_eq!(dim.order(), &[2, 3, 1]);

        dim.move_field(2, 0)?;
        assert_eq!(dim.order(), &[1, 2, 3]);

        dim.move_field(1, 1)?;
        assert_eq!(dim.order(), &[1, 2, 3]);

        assert!(dim.move_field(0, 3).is_err());
        assert!(dim.move_field(3, 0).is_err());
        Ok(())
    }

    #[test]
    fn shape_remove_field_drops_only_the_requested_field() -> Result<()> {
        let mut shape = Shape::default();
        shape.add_field(FieldInfo::new(
            1,
            Some("a".to_string()),
            ValueInfo::default(),
        ))?;
        shape.add_field(FieldInfo::new(
            2,
            Some("b".to_string()),
            ValueInfo::default(),
        ))?;
        shape.columns.add(None, 1)?;
        shape.columns.add(None, 2)?;

        assert!(shape.remove_field(1));
        assert_eq!(shape.fields().len(), 1);
        assert!(shape.field(1).is_none());
        assert!(shape.field(2).is_some());
        // Dimensions are untouched: removing a column's metadata is separate from
        // removing it from the column order.
        assert_eq!(shape.columns.order(), &[1, 2]);

        assert!(!shape.remove_field(99));
        assert_eq!(shape.fields().len(), 1);
        Ok(())
    }

    #[test]
    fn field_info_set_id_rejects_second_set() -> Result<()> {
        let mut field = FieldInfo::new(0, None, ValueInfo::default());
        field.set_id(7)?;
        assert_eq!(*field.id(), 7);
        assert!(field.set_id(8).is_err());
        Ok(())
    }

    #[test]
    fn dimension_move_field_rejects_out_of_range() {
        let mut dim = Dimension::default();
        dim.add(None, 1).unwrap();
        assert!(dim.move_field(0, 2).is_err());
        assert!(dim.move_field(2, 0).is_err());
    }

    #[test]
    fn dimension_add_inserts_at_index_and_appends_out_of_bounds() -> Result<()> {
        let mut dim = Dimension::default();
        dim.add(None, 1)?;
        dim.add(None, 3)?;
        dim.add(Some(1), 2)?;
        assert_eq!(dim.order(), &[1, 2, 3]);
        dim.add(Some(99), 4)?;
        assert_eq!(dim.order(), &[1, 2, 3, 4]);
        Ok(())
    }

    #[test]
    fn remove_clears_sort_entries_for_field() -> Result<()> {
        let mut dim = Dimension::default();
        dim.add(None, 1)?;
        dim.add(None, 2)?;
        dim.add_sort(1, SortOrder::Ascending);
        dim.add_sort(2, SortOrder::Descending);
        assert!(dim.remove(1));
        assert_eq!(dim.order(), &[2]);
        assert_eq!(dim.sort(), &[(2, SortOrder::Descending)]);
        Ok(())
    }

    #[test]
    fn field_name_validate_rejects_control_chars() {
        assert!(FieldInfo::validate_name("bad\nname").is_err());
        assert!(FieldInfo::validate_name("bad\tname").is_err());
    }

    proptest! {
        #[test]
        fn move_field_preserves_multiset(ids in prop::collection::vec(0u32..50, 1..20), from in 0usize..20, to in 0usize..20) {
            let mut dim = Dimension::default();
            for id in &ids { dim.add(None, *id).unwrap(); }
            let mut expected = ids.clone();
            let len = expected.len();
            let from = from % len;
            let to = to % len;
            dim.move_field(from, to).unwrap();
            let item = expected.remove(from);
            expected.insert(to, item);
            prop_assert_eq!(dim.order(), expected.as_slice());
            prop_assert_eq!(dim.len(), Index::new(expected.len() as u32));
        }

        #[test]
        fn remove_field_removes_all_order_and_sort_occurrences(
            ids in prop::collection::vec(0u32..8, 0..20),
            target in 0u32..8,
        ) {
            let mut dim = Dimension::default();
            for id in &ids { dim.add(None, *id).unwrap(); }
            dim.add_sort(target, SortOrder::Ascending);
            let existed = ids.contains(&target);
            prop_assert_eq!(dim.remove(target), existed);
            prop_assert!(dim.order().iter().all(|id| *id != target));
            prop_assert!(dim.sort().iter().all(|(id, _)| *id != target));
            let expected: Vec<u32> = ids.into_iter().filter(|id| *id != target).collect();
            prop_assert_eq!(dim.order(), expected.as_slice());
            prop_assert!(!dim.remove(target));
        }
    }
}
