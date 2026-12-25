use domain::Value;

use super::*;
use crate::presenter::hex_dump;

fn set(p: &mut Presenter, row: usize, col: usize, value: Value) {
    if let TabState::Done(r) = &mut p.tabs[0].state {
        r.rows[row][col] = value;
    }
}

#[test]
fn a_cell_is_shown_whole_with_its_type_and_size() {
    let (mut p, tab) = grid_ready();
    set(&mut p, 0, 1, Value::Text("é".repeat(5000)));
    p.view_cell(tab, 0, 1);
    let view = p.viewer.clone().expect("shown");
    assert_eq!(
        (view.column.as_str(), view.size.as_str()),
        ("name", "5000 characters")
    );
    assert_eq!(view.text.chars().count(), 5000);
    assert!(!view.null && !view.binary);
    // A new result does not change what is being read.
    p.tabs[0].state = TabState::Idle;
    assert_eq!(p.viewer, Some(view));
    p.close_viewer();
    assert!(p.viewer.is_none());
}

#[test]
fn null_and_binary_values_are_told_apart_from_text() {
    let (mut p, tab) = grid_ready();
    p.view_cell(tab, 1, 2);
    let view = p.viewer.clone().expect("shown");
    assert!(view.null && view.text.is_empty());
    assert_eq!(view.size, "no value");
    set(&mut p, 0, 1, Value::Bytes(b"AB\x00".to_vec()));
    p.view_cell(tab, 0, 1);
    let view = p.viewer.clone().expect("shown");
    assert!(view.binary);
    assert_eq!(view.size, "3 bytes");
    assert!(view.text.starts_with("00000000  41 42 00"), "{}", view.text);
    assert!(view.text.ends_with("AB."), "{}", view.text);
}

#[test]
fn a_long_dump_is_cut_and_says_so() {
    let dump = hex_dump(&vec![7u8; 5000]);
    assert_eq!(dump.lines().count(), 257);
    assert!(dump.ends_with("... 904 more bytes"), "{dump}");
}

#[test]
fn copying_a_cell_gives_what_it_shows_and_nothing_for_null() {
    let (p, tab) = grid_ready();
    assert_eq!(p.cell_copy_text(tab, 0, 1).as_deref(), Some("Olivia"));
    assert_eq!(p.cell_copy_text(tab, 1, 2).as_deref(), Some(""));
    assert_eq!(p.cell_copy_text(tab, 9, 0), None);
}

#[test]
fn opening_a_cell_edits_where_that_is_possible_and_shows_it_otherwise() {
    let (mut p, tab) = grid_ready();
    p.open_cell(tab, 0, 1);
    assert_eq!(p.tabs[0].grid.editing, Some((0, 1)));
    p.cancel_cell_edit(tab);
    // The key column is only looked at.
    p.open_cell(tab, 0, 0);
    assert!(p.viewer.take().is_some());
    assert_eq!(p.tabs[0].grid.editing, None);
    // Binary is looked at, though "Edit cell" still replaces it.
    set(&mut p, 0, 2, Value::Bytes(vec![1]));
    p.open_cell(tab, 0, 2);
    assert!(p.viewer.take().is_some());
    assert!(p.cell_is_editable(tab, 0, 2));
    // A row marked for deletion is kept again.
    p.toggle_row_selected(tab, 1);
    p.stage_delete_selected(tab);
    assert!(!p.cell_is_editable(tab, 1, 1));
    p.open_cell(tab, 1, 1);
    assert!(p.tabs[0].grid.deleted.is_empty());
}

#[test]
fn a_read_only_result_is_only_looked_at() {
    let (mut p, tab) = grid_ready_with("SELECT * FROM public.customers", true);
    p.open_cell(tab, 0, 1);
    assert!(p.viewer.is_some());
    assert_eq!(p.tabs[0].grid.editing, None);
}
