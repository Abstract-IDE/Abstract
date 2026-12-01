use wl_nvim::{Dict, Error, Value, editor, vimscript};

#[nvim_oxi::test]
fn command_runs_ex() {
    vimscript::command("let g:from_cmd = 7").unwrap();
    assert_eq!(editor::var::<i64>("from_cmd").unwrap(), 7);
    assert!(matches!(vimscript::command("NotACommandXyz"), Err(Error::Api(_))));
}

#[nvim_oxi::test]
fn exec_multiline() {
    vimscript::exec("let g:a = 1\nlet g:b = g:a + 1\nfunction! Twice(x)\n  return a:x * 2\nendfunction").unwrap();
    assert_eq!(editor::var::<i64>("b").unwrap(), 2);
    assert_eq!(vimscript::call::<i64>("Twice", (21,)).unwrap(), 42);
}

#[nvim_oxi::test]
fn exec_error() {
    assert!(vimscript::exec("let g:ok = 1\nthrow 'boom'").is_err());
}

#[nvim_oxi::test]
fn exec_output_captures_echo() {
    let out = vimscript::exec_output("echo 'hello'").unwrap();
    assert_eq!(out.trim(), "hello");
    let out = vimscript::exec_output("echo 1 + 2\necho 'x'").unwrap();
    assert!(out.contains('3') && out.contains('x'));
    assert_eq!(vimscript::exec_output("let g:q = 1").unwrap(), "");
}

#[nvim_oxi::test]
fn call_with_tuple_args() {
    assert_eq!(vimscript::call::<String>("toupper", ("abc",)).unwrap(), "ABC");
    assert_eq!(vimscript::call::<i64>("max", (vec![1, 5, 3],)).unwrap(), 5);
    assert_eq!(vimscript::call::<String>("repeat", ("ab", 3)).unwrap(), "ababab");
    assert_eq!(vimscript::call::<i64>("strlen", ("héllo",)).unwrap(), 6);
    assert_eq!(vimscript::call::<String>("printf", ("%s-%d-%s", "a", 4, "z")).unwrap(), "a-4-z");
}

#[nvim_oxi::test]
fn call_no_args_and_array_args() {
    let cwd: String = vimscript::call("getcwd", ()).unwrap();
    assert!(!cwd.is_empty());
    assert_eq!(vimscript::call::<i64>("max", [Value::Array(vec![Value::Int(2), Value::Int(9)])]).unwrap(), 9);
    assert_eq!(vimscript::call::<String>("tolower", ["ABC"]).unwrap(), "abc");
}

#[nvim_oxi::test]
fn call_errors() {
    assert!(vimscript::call::<i64>("NoSuchFunctionXyz", ()).is_err());
    assert!(matches!(vimscript::call::<i64>("toupper", ("a",)), Err(Error::Type { .. })));
}

#[nvim_oxi::test]
fn call_returns_unit_and_list_and_dict() {
    vimscript::call::<()>("setreg", ("a", "text")).unwrap();
    assert_eq!(vimscript::call::<String>("getreg", ("a",)).unwrap(), "text");
    let l: Vec<i64> = vimscript::call("range", (1, 4)).unwrap();
    assert_eq!(l, vec![1, 2, 3, 4]);
    let d: Dict = vimscript::call("extend", (Dict::from_iter([("a", 1)]), Dict::from_iter([("b", 2)]))).unwrap();
    assert_eq!(d.get_as::<i64>("a"), Some(1));
    assert_eq!(d.get_as::<i64>("b"), Some(2));
}

#[nvim_oxi::test]
fn eval_expressions() {
    assert_eq!(vimscript::eval::<i64>("1 + 2").unwrap(), 3);
    assert_eq!(vimscript::eval::<String>("'a' . 'b'").unwrap(), "ab");
    assert_eq!(vimscript::eval::<Vec<i64>>("[1, 2, 3]").unwrap(), vec![1, 2, 3]);
    assert_eq!(vimscript::eval::<f64>("1.5 * 2").unwrap(), 3.0);
    assert!(vimscript::eval::<bool>("v:true").unwrap());
    let d: Dict = vimscript::eval("{'k': [1, 2]}").unwrap();
    assert_eq!(d.get_as::<Vec<i64>>("k"), Some(vec![1, 2]));
    assert!(vimscript::eval::<i64>("1 +").is_err());
}
