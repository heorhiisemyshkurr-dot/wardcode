use wardcode_core::apply_edit;

#[test]
fn one_exact_piece_is_replaced() {
    let text = "fn a() {\n    1\n}\nfn b() {\n    2\n}\n";
    assert_eq!(apply_edit(text, "    2\n", "    3\n", false).unwrap(), "fn a() {\n    1\n}\nfn b() {\n    3\n}\n");
}

#[test]
fn a_missing_piece_is_refused_with_a_way_out() {
    let err = apply_edit("hello\n", "hallo", "hi", false).unwrap_err();
    assert!(err.contains("not found") && err.contains("read_file"), "{err}");
    assert!(apply_edit("hello", "", "x", false).unwrap_err().contains("empty"));
    assert!(apply_edit("hello", "hello", "hello", false).unwrap_err().contains("same"));
}

#[test]
fn a_piece_found_twice_needs_more_lines_or_replace_all() {
    let text = "x = 1\ny = 1\n";
    let err = apply_edit(text, "1", "2", false).unwrap_err();
    assert!(err.contains("2 times") && err.contains("replace_all"), "{err}");
    assert_eq!(apply_edit(text, "1", "2", true).unwrap(), "x = 2\ny = 2\n");
    assert_eq!(apply_edit(text, "y = 1", "y = 5", false).unwrap(), "x = 1\ny = 5\n");
}

#[test]
fn a_file_with_windows_line_breaks_takes_plain_ones() {
    let text = "a\r\nb\r\nc\r\n";
    assert_eq!(apply_edit(text, "a\nb", "a\nB", false).unwrap(), "a\r\nB\r\nc\r\n");
}
