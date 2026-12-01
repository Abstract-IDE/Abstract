use std::cell::RefCell;
use std::rc::Rc;

use wl_nvim::{Buffer, Command, CommandArgs, Complete, Error, Nargs, command, vimscript};

type Seen = Rc<RefCell<Vec<CommandArgs>>>;

fn capture() -> (Seen, Seen) {
    let l = Rc::new(RefCell::new(Vec::new()));
    (l.clone(), l)
}

fn complete(line: &str) -> Vec<String> {
    vimscript::call::<Vec<String>>("getcompletion", (line, "cmdline")).unwrap()
}

#[nvim_oxi::test]
fn basic_command_with_args() {
    let (log, l) = capture();
    Command::new("MyCmd")
        .nargs(Nargs::Any)
        .desc("does things")
        .create(move |a| l.borrow_mut().push(a))
        .unwrap();
    vimscript::command("MyCmd one two  three").unwrap();
    let log = log.borrow();
    assert_eq!(log[0].args, "one two  three");
    assert_eq!(log[0].fargs, vec!["one", "two", "three"]);
    assert!(!log[0].bang);
    assert_eq!(log[0].range, 0);
}

#[nvim_oxi::test]
fn nargs_zero_rejects_args() {
    Command::new("Zero").create(|_| {}).unwrap();
    assert!(vimscript::command("Zero").is_ok());
    assert!(vimscript::command("Zero extra").is_err());
}

#[nvim_oxi::test]
fn nargs_variants() {
    // `-nargs=1` and `?` take the rest of the line as one argument.
    for (n, ok_none, ok_one, ok_two) in [
        (Nargs::One, false, true, true),
        (Nargs::Optional, true, true, true),
        (Nargs::Some, false, true, true),
        (Nargs::Any, true, true, true),
        (Nargs::Zero, true, false, false),
    ] {
        let name = format!(
            "Nargs{}",
            match n {
                Nargs::Zero => "Zero",
                Nargs::One => "One",
                Nargs::Optional => "Q",
                Nargs::Some => "P",
                Nargs::Any => "S",
            }
        );
        Command::new(&name).nargs(n).create(|_| {}).unwrap();
        assert_eq!(vimscript::command(&name).is_ok(), ok_none, "{name} none");
        assert_eq!(vimscript::command(&format!("{name} a")).is_ok(), ok_one, "{name} one");
        assert_eq!(vimscript::command(&format!("{name} a b")).is_ok(), ok_two, "{name} two");
    }
}

#[nvim_oxi::test]
fn nargs_from_str() {
    for (s, n) in [("0", Nargs::Zero), ("1", Nargs::One), ("?", Nargs::Optional), ("+", Nargs::Some), ("*", Nargs::Any)]
    {
        assert_eq!(s.parse::<Nargs>().unwrap(), n);
        assert_eq!(n.as_str(), s);
    }
    assert!("x".parse::<Nargs>().is_err());
}

#[nvim_oxi::test]
fn bang() {
    let (log, l) = capture();
    Command::new("Banger").bang().create(move |a| l.borrow_mut().push(a)).unwrap();
    vimscript::command("Banger").unwrap();
    vimscript::command("Banger!").unwrap();
    let log = log.borrow();
    assert!(!log[0].bang);
    assert!(log[1].bang);
}

#[nvim_oxi::test]
fn bang_not_accepted_without_flag() {
    Command::new("NoBang").create(|_| {}).unwrap();
    assert!(vimscript::command("NoBang!").is_err());
}

#[nvim_oxi::test]
fn range() {
    let b = Buffer::current();
    b.set_lines(.., ["1", "2", "3", "4", "5"]).unwrap();
    let (log, l) = capture();
    Command::new("Rng").range().create(move |a| l.borrow_mut().push(a)).unwrap();
    vimscript::command("2,4Rng").unwrap();
    vimscript::command("3Rng").unwrap();
    vimscript::command("Rng").unwrap();
    let log = log.borrow();
    assert_eq!((log[0].line1, log[0].line2, log[0].range), (2, 4, 2));
    assert_eq!((log[1].line1, log[1].line2, log[1].range), (3, 3, 1));
    assert_eq!(log[2].range, 0);
}

#[nvim_oxi::test]
fn bar_allows_chaining() {
    let (log, l) = capture();
    Command::new("Barred").bar().create(move |a| l.borrow_mut().push(a)).unwrap();
    vimscript::command("Barred | Barred").unwrap();
    assert_eq!(log.borrow().len(), 2);
}

#[nvim_oxi::test]
fn mods_are_reported() {
    let (log, l) = capture();
    Command::new("Modded").create(move |a| l.borrow_mut().push(a)).unwrap();
    vimscript::command("silent Modded").unwrap();
    assert!(log.borrow()[0].mods.contains("silent"));
}

#[nvim_oxi::test]
fn complete_words() {
    Command::new("Words")
        .complete(Complete::Words(vec!["alpha".into(), "alps".into(), "beta".into()]))
        .create(|_| {})
        .unwrap();
    assert_eq!(complete("Words al"), vec!["alpha", "alps"]);
    assert_eq!(complete("Words b"), vec!["beta"]);
    assert_eq!(complete("Words "), vec!["alpha", "alps", "beta"]);
}

#[nvim_oxi::test]
fn complete_fn_receives_lead_line_and_pos() {
    let seen = Rc::new(RefCell::new(Vec::<(String, String, usize)>::new()));
    let s = seen.clone();
    Command::new("Fn")
        .complete(Complete::Fn(Box::new(move |lead, line, pos| {
            s.borrow_mut().push((lead.into(), line.into(), pos));
            vec![format!("{lead}1"), format!("{lead}2")]
        })))
        .create(|_| {})
        .unwrap();
    assert_eq!(complete("Fn ab"), vec!["ab1", "ab2"]);
    let seen = seen.borrow();
    assert_eq!(seen[0], ("ab".into(), "Fn ab".into(), 5));
}

#[nvim_oxi::test]
fn complete_spec_builtin() {
    Command::new("OptC").complete(Complete::Spec("option".into())).create(|_| {}).unwrap();
    let got = complete("OptC tabsto");
    assert!(got.contains(&"tabstop".to_string()), "{got:?}");
    Command::new("FileC").complete(Complete::Spec("file".into())).create(|_| {}).unwrap();
    let got = complete("FileC /tm");
    assert!(got.contains(&"/tmp/".to_string()) || got.contains(&"/tmp".to_string()), "{got:?}");
}

#[nvim_oxi::test]
fn complete_spec_unsupported_is_error() {
    let r = Command::new("Bad").complete(Complete::Spec("nonsense".into())).create(|_| {});
    assert!(matches!(r, Err(Error::Invalid(_))));
}

#[nvim_oxi::test]
fn complete_spec_customlist_lua() {
    vimscript::exec("lua function NeovimRsComplete(lead, line, pos) return { lead .. 'x', lead .. 'y', 'zzz' } end")
        .unwrap();
    Command::new("CL")
        .complete(Complete::Spec("customlist,v:lua.NeovimRsComplete".into()))
        .create(|_| {})
        .unwrap();
    assert_eq!(complete("CL ab"), vec!["abx", "aby", "zzz"]);
}

#[nvim_oxi::test]
fn complete_spec_custom_vimfunc() {
    vimscript::exec("function! NeovimRsCustom(lead, line, pos)\n  return \"apple\\napricot\\nbanana\"\nendfunction")
        .unwrap();
    Command::new("CV").complete(Complete::Spec("custom,NeovimRsCustom".into())).create(|_| {}).unwrap();
    assert_eq!(complete("CV ap"), vec!["apple", "apricot"]);
}

#[nvim_oxi::test]
fn complete_spec_customlist_vimfunc() {
    vimscript::exec("function! NeovimRsList(lead, line, pos)\n  return [a:lead . '1', a:lead . '2']\nendfunction")
        .unwrap();
    Command::new("CVL")
        .complete(Complete::Spec("customlist,NeovimRsList".into()))
        .create(|_| {})
        .unwrap();
    assert_eq!(complete("CVL q"), vec!["q1", "q2"]);
}

#[nvim_oxi::test]
fn complete_implies_nargs_any() {
    let (log, l) = capture();
    Command::new("Impl")
        .complete(Complete::Words(vec!["a".into()]))
        .create(move |a| l.borrow_mut().push(a))
        .unwrap();
    vimscript::command("Impl a b c").unwrap();
    assert_eq!(log.borrow()[0].fargs.len(), 3);
}

#[nvim_oxi::test]
fn del_command() {
    Command::new("Gone").create(|_| {}).unwrap();
    assert!(vimscript::command("Gone").is_ok());
    command::del("Gone").unwrap();
    assert!(vimscript::command("Gone").is_err());
    assert!(command::del("Gone").is_err());
}

#[nvim_oxi::test]
fn list_includes_created() {
    Command::new("Listed").nargs(Nargs::Some).bang().desc("a described command").create(|_| {}).unwrap();
    Command::new("ListedZero").create(|_| {}).unwrap();
    let all = command::list().unwrap();
    let c = all.iter().find(|c| c.name == "Listed").expect("listed");
    assert_eq!(c.nargs, "+");
    assert!(c.bang);
    assert!(c.definition.contains("a described command"), "{c:?}");
    assert_eq!(all.iter().find(|c| c.name == "ListedZero").unwrap().nargs, "0");
    // built-ins are not listed
    assert!(all.iter().all(|c| c.name != "write"));
}

#[nvim_oxi::test]
fn buffer_local_command() {
    let a = Buffer::current();
    let other = Buffer::create(true, false).unwrap();
    let (log, l) = capture();
    Command::new("Local").buffer(a).create(move |x| l.borrow_mut().push(x)).unwrap();
    vimscript::command("Local").unwrap();
    assert_eq!(log.borrow().len(), 1);
    other.set_current().unwrap();
    assert!(vimscript::command("Local").is_err());
    a.set_current().unwrap();
    assert!(vimscript::command("Local").is_ok());
}

#[nvim_oxi::test]
fn recreate_replaces() {
    let (first, f) = capture();
    let (second, s) = capture();
    Command::new("Redo").create(move |a| f.borrow_mut().push(a)).unwrap();
    Command::new("Redo").create(move |a| s.borrow_mut().push(a)).unwrap();
    vimscript::command("Redo").unwrap();
    assert_eq!(first.borrow().len(), 0);
    assert_eq!(second.borrow().len(), 1);
}
