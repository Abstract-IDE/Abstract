use std::collections::HashMap;

use wl_nvim::{Buffer, Dict, Error, FromValue, IntoValue, TabPage, Value, Window, editor, vimscript};

fn roundtrip(v: Value) -> Value {
    editor::set_var("rt", v).unwrap();
    editor::var("rt").unwrap()
}

#[nvim_oxi::test]
fn scalar_kinds_round_trip() {
    assert_eq!(roundtrip(Value::Int(-5)), Value::Int(-5));
    assert_eq!(roundtrip(Value::Int(i64::MAX)), Value::Int(i64::MAX));
    assert_eq!(roundtrip(Value::Float(2.5)), Value::Float(2.5));
    assert_eq!(roundtrip(Value::String("héllo".into())), Value::String("héllo".into()));
    assert_eq!(roundtrip(Value::String(String::new())), Value::String(String::new()));
    assert_eq!(roundtrip(Value::Bool(true)), Value::Bool(true));
    assert_eq!(roundtrip(Value::Bool(false)), Value::Bool(false));
}

#[nvim_oxi::test]
fn array_and_nested_round_trip() {
    let v = Value::Array(vec![Value::Int(1), Value::String("a".into()), Value::Array(vec![Value::Bool(true)])]);
    assert_eq!(roundtrip(v.clone()), v);
    let mut d = Dict::new();
    d.insert("k", vec![1, 2]);
    d.insert("s", "v");
    let got = roundtrip(Value::Dict(d.clone()));
    let got = got.as_dict().unwrap();
    assert_eq!(got.get_as::<Vec<i64>>("k"), Some(vec![1, 2]));
    assert_eq!(got.get_as::<String>("s").as_deref(), Some("v"));
}

#[nvim_oxi::test]
fn nil_round_trip() {
    let got = roundtrip(Value::Nil);
    assert!(got.is_nil(), "{got:?}");
}

#[nvim_oxi::test]
fn empty_array_round_trip() {
    let got = roundtrip(Value::Array(vec![]));
    assert_eq!(got.kind(), "array");
}

#[nvim_oxi::test]
fn dict_insert_get_order_remove() {
    let mut d = Dict::new();
    assert!(d.is_empty());
    d.insert("b", 2);
    d.insert("a", 1);
    d.insert("c", "x");
    assert_eq!(d.len(), 3);
    assert_eq!(d.iter().map(|(k, _)| k).collect::<Vec<_>>(), vec!["b", "a", "c"]);
    // overwrite keeps one entry
    d.insert("a", 10);
    assert_eq!(d.len(), 3);
    assert_eq!(d.get_as::<i64>("a"), Some(10));
    assert_eq!(d.get("c"), Some(&Value::String("x".into())));
    assert_eq!(d.get("zzz"), None);
    assert_eq!(d.get_as::<i64>("c"), None);
    assert_eq!(d.remove("b"), Some(Value::Int(2)));
    assert_eq!(d.remove("b"), None);
    assert_eq!(d.len(), 2);
}

#[nvim_oxi::test]
fn dict_from_iter_and_into_iter() {
    let d: Dict = [("x", 1), ("y", 2)].into_iter().collect();
    let pairs: Vec<(String, Value)> = d.into_iter().collect();
    assert_eq!(pairs, vec![("x".to_string(), Value::Int(1)), ("y".to_string(), Value::Int(2))]);
}

#[nvim_oxi::test]
fn tuples_from_call_lists() {
    let (a, b): (i64, String) = vimscript::eval("[1, 'two']").unwrap();
    assert_eq!((a, b.as_str()), (1, "two"));
    let (a, b, c): (i64, i64, i64) = vimscript::eval("[1, 2, 3]").unwrap();
    assert_eq!((a, b, c), (1, 2, 3));
    let (a, b, c, d): (i64, i64, i64, i64) = vimscript::call("getpos", (".",)).unwrap();
    assert_eq!((a, b, c, d), (0, 1, 1, 0));
}

#[nvim_oxi::test]
fn conversions_and_type_errors() {
    assert_eq!(i64::from_value(Value::Int(3)).unwrap(), 3);
    assert_eq!(u8::from_value(Value::Int(255)).unwrap(), 255);
    assert!(u8::from_value(Value::Int(256)).is_err());
    assert!(u32::from_value(Value::Int(-1)).is_err());
    assert_eq!(f64::from_value(Value::Int(2)).unwrap(), 2.0);
    assert_eq!(f64::from_value(Value::Float(2.5)).unwrap(), 2.5);
    assert_eq!(String::from_value(Value::String("s".into())).unwrap(), "s");
    assert!(matches!(String::from_value(Value::Int(1)), Err(Error::Type { .. })));
    assert!(matches!(i64::from_value(Value::String("1".into())), Err(Error::Type { .. })));
    assert!(matches!(Vec::<i64>::from_value(Value::Int(1)), Err(Error::Type { .. })));
    assert!(matches!(Dict::from_value(Value::Int(1)), Err(Error::Type { .. })));
    assert!(bool::from_value(Value::Bool(true)).unwrap());
    assert_eq!(Option::<i64>::from_value(Value::Nil).unwrap(), None);
    assert_eq!(Option::<i64>::from_value(Value::Int(4)).unwrap(), Some(4));
    assert_eq!(Value::Int(7).into::<i64>().unwrap(), 7);
}

#[nvim_oxi::test]
fn into_value_conversions() {
    assert_eq!(5u8.into_value(), Value::Int(5));
    assert_eq!(true.into_value(), Value::Bool(true));
    assert_eq!("s".into_value(), Value::String("s".into()));
    assert_eq!('c'.into_value(), Value::String("c".into()));
    assert_eq!(1.5f32.into_value(), Value::Float(1.5));
    assert_eq!(vec![1, 2].into_value(), Value::Array(vec![Value::Int(1), Value::Int(2)]));
    assert_eq!([1, 2].into_value(), Value::Array(vec![Value::Int(1), Value::Int(2)]));
    assert_eq!(Some(3).into_value(), Value::Int(3));
    assert_eq!(None::<i64>.into_value(), Value::Nil);
    assert_eq!(().into_value(), Value::Nil);
}

#[nvim_oxi::test]
fn accessors_and_kind() {
    assert_eq!(Value::Nil.kind(), "nil");
    assert_eq!(Value::Int(1).as_int(), Some(1));
    assert_eq!(Value::Int(1).as_str(), None);
    assert_eq!(Value::String("a".into()).as_str(), Some("a"));
    assert_eq!(Value::Bool(true).as_bool(), Some(true));
    assert!(Value::Dict(Dict::new()).as_dict().is_some());
    assert!(Value::Nil.is_nil());
}

#[nvim_oxi::test]
fn hashmap_round_trip() {
    let mut m = HashMap::new();
    m.insert("a".to_string(), 1i64);
    m.insert("b".to_string(), 2i64);
    editor::set_var("hm", m.clone()).unwrap();
    assert_eq!(editor::var::<HashMap<String, i64>>("hm").unwrap(), m);
}

#[nvim_oxi::test]
fn handles_as_values() {
    let b = Buffer::current();
    let w = Window::current();
    let t = TabPage::current();
    editor::set_var("hb", b).unwrap();
    editor::set_var("hw", w).unwrap();
    editor::set_var("ht", t).unwrap();
    assert_eq!(editor::var::<Buffer>("hb").unwrap(), b);
    assert_eq!(editor::var::<Window>("hw").unwrap(), w);
    assert_eq!(editor::var::<TabPage>("ht").unwrap(), t);
}

#[nvim_oxi::test]
fn bool_from_vimscript_numbers() {
    assert!(vimscript::eval::<bool>("1").unwrap());
    assert!(!vimscript::eval::<bool>("0").unwrap());
    assert_eq!(vimscript::eval::<i64>("v:true").unwrap(), 1);
}

#[nvim_oxi::test]
fn value_from_call_any() {
    let v: Value = vimscript::eval("{'a': [1, {'b': 'c'}]}").unwrap();
    let d = v.as_dict().unwrap();
    let Some(Value::Array(a)) = d.get("a") else { panic!() };
    assert_eq!(a[0], Value::Int(1));
    assert_eq!(a[1].as_dict().unwrap().get_as::<String>("b").as_deref(), Some("c"));
}
