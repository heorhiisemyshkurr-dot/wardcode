use wardcode_cli::screen::{rows_above_last, visible_cols};

#[test]
fn color_codes_take_no_columns() {
    assert_eq!(visible_cols("\x1b[38;2;1;2;3mhello\x1b[0m"), 5);
    assert_eq!(visible_cols("╭─ message ─╮"), 13);
}

#[test]
fn the_redraw_goes_up_over_wrapped_rows() {
    // Three lines, each fits: two rows above the last.
    assert_eq!(rows_above_last(&[10, 10, 10], 80), 2);
    // After the window shrinks to 30 columns, 70-column lines take 3 rows each.
    assert_eq!(rows_above_last(&[70, 70, 70], 30), 3 + 3 + 2);
    // Empty lines still take a row; a line exactly as wide as the window takes one.
    assert_eq!(rows_above_last(&[0, 30, 5], 30), 2);
    assert_eq!(rows_above_last(&[], 30), 0);
    assert_eq!(rows_above_last(&[5], 30), 0);
}

#[test]
fn the_banner_is_redrawn_over_the_rows_lines_really_take() {
    use wardcode_cli::screen::block_rows;
    assert_eq!(block_rows(&[], 80), 0);
    // An empty line still takes a row; a long one wraps onto more.
    assert_eq!(block_rows(&[0, 10, 80, 81, 200], 80), 1 + 1 + 1 + 2 + 3);
}
