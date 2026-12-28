use wl_nvim::{Buffer, MotionKind, operator};

use crate::{log, type_keys};

#[nvim_oxi::test]
fn called_with_the_motion_and_again_by_dot() {
    let b = Buffer::current();
    b.set_lines(.., ["one two", "three"]).unwrap();
    let seen = log();
    let s = seen.clone();
    operator::set(move |kind| {
        let b = Buffer::current();
        s.borrow_mut().push((kind, b.mark('[').unwrap(), b.mark(']').unwrap()));
    })
    .unwrap();
    type_keys("g@iw");
    type_keys("w.");
    type_keys("g@_");
    type_keys("gg0<C-v>jlg@");
    assert_eq!(
        *seen.borrow(),
        [
            (MotionKind::Char, (1, 0), (1, 2)),
            (MotionKind::Char, (1, 4), (1, 6)),
            (MotionKind::Line, (1, 0), (1, 4)),
            (MotionKind::Block, (1, 0), (2, 1)),
        ]
    );
}

#[nvim_oxi::test]
fn the_last_one_set_is_used() {
    let seen = log();
    for n in [1, 2] {
        let s = seen.clone();
        operator::set(move |_| s.borrow_mut().push(n)).unwrap();
    }
    type_keys("g@_");
    assert_eq!(*seen.borrow(), [2]);
}
