use wl_nvim::Hunk;
use wl_nvim::diff::hunks;

fn diff(old: &str, new: &str) -> Vec<Hunk> {
    hunks(old.as_bytes(), new.as_bytes()).unwrap()
}

#[nvim_oxi::test]
fn hunks_are_ranges_of_lines() {
    assert!(diff("a\n", "a\n").is_empty());
    assert_eq!(diff("a\nb\nc\n", "a\nx\ny\nc\n"), [Hunk { old: 1..2, new: 1..3 }]);
    // Put in and taken out: at the start, in the middle, at the end.
    assert_eq!(
        diff("a\nb\n", "n\na\nm\nb\ne\n"),
        [Hunk { old: 0..0, new: 0..1 }, Hunk { old: 1..1, new: 2..3 }, Hunk { old: 2..2, new: 4..5 },]
    );
    assert_eq!(diff("n\na\nm\nb\n", "a\nb\n"), [Hunk { old: 0..1, new: 0..0 }, Hunk { old: 2..3, new: 1..1 }]);
    assert_eq!(diff("", "a\n"), [Hunk { old: 0..0, new: 0..1 }]);
    assert_eq!(diff("a\n", ""), [Hunk { old: 0..1, new: 0..0 }]);
    assert_eq!(diff("a\nb", "a\nb\n"), [Hunk { old: 1..2, new: 1..2 }]);
}
