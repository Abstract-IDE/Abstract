use wl_nvim::{Buffer, Error, Scope, Window, option};

#[nvim_oxi::test]
fn get_set_global() {
    option::set("ignorecase", true).unwrap();
    assert!(option::get::<bool>("ignorecase").unwrap());
    option::set("ignorecase", false).unwrap();
    assert!(!option::get::<bool>("ignorecase").unwrap());
    option::set("scrolloff", 7).unwrap();
    assert_eq!(option::get::<i64>("scrolloff").unwrap(), 7);
    option::set("wildchar", 9).unwrap();
    option::set("matchpairs", "(:)").unwrap();
    assert_eq!(option::get::<String>("matchpairs").unwrap(), "(:)");
}

#[nvim_oxi::test]
fn buffer_scope() {
    let b = Buffer::scratch().unwrap();
    option::set_in("shiftwidth", 5, Scope::Buffer(b)).unwrap();
    assert_eq!(option::get_in::<i64>("shiftwidth", Scope::Buffer(b)).unwrap(), 5);
    let other = Buffer::scratch().unwrap();
    assert_ne!(option::get_in::<i64>("shiftwidth", Scope::Buffer(other)).unwrap(), 5);
}

#[nvim_oxi::test]
fn window_scope() {
    let w = Window::current();
    option::set_in("number", true, Scope::Window(w)).unwrap();
    assert!(option::get_in::<bool>("number", Scope::Window(w)).unwrap());
    option::set_in("wrap", false, Scope::Window(w)).unwrap();
    assert!(!w.option::<bool>("wrap").unwrap());
}

#[nvim_oxi::test]
fn type_errors() {
    assert!(matches!(option::get::<i64>("matchpairs"), Err(Error::Type { .. })));
    assert!(matches!(option::get::<String>("scrolloff"), Err(Error::Type { .. })));
    assert!(matches!(option::get::<Vec<String>>("scrolloff"), Err(Error::Type { .. })));
}

#[nvim_oxi::test]
fn unknown_option_and_bad_value() {
    assert!(matches!(option::get::<i64>("definitely_not_an_option"), Err(Error::Api(_))));
    assert!(option::set("scrolloff", "text").is_err());
    assert!(option::set("ignorecase", 12345).is_err());
}

#[nvim_oxi::test]
fn handle_scope_equality() {
    let b = Buffer::current();
    assert_eq!(Scope::Buffer(b), Scope::Buffer(b));
    assert_ne!(Scope::Global, Scope::Buffer(b));
}
