use wl_nvim::highlight::{self, Highlight};
use wl_nvim::{Namespace, vimscript};

#[nvim_oxi::test]
fn set_and_get_round_trip() {
    let hl = Highlight {
        fg: Some(0x178c94),
        bg: Some(0x1a1a1a),
        sp: Some(0xff0000),
        bold: true,
        italic: true,
        undercurl: true,
        ..Default::default()
    };
    highlight::set("NrsRound", &hl).unwrap();
    let got = highlight::get("NrsRound", true).unwrap();
    assert_eq!(got.fg, Some(0x178c94));
    assert_eq!(got.bg, Some(0x1a1a1a));
    assert_eq!(got.sp, Some(0xff0000));
    assert!(got.bold && got.italic && got.undercurl);
    assert!(!got.underline && !got.reverse);
    // Seen from Vim script too.
    let fg: String =
        vimscript::call("synIDattr", (vimscript::call::<i64>("hlID", ("NrsRound",)).unwrap(), "fg#", "gui")).unwrap();
    assert_eq!(fg, "#178c94");
}

#[nvim_oxi::test]
fn set_replaces_unless_update() {
    highlight::set("NrsRepl", &Highlight { fg: Some(0x111111), bold: true, ..Default::default() }).unwrap();
    highlight::set("NrsRepl", &Highlight::fg(0x222222)).unwrap();
    let got = highlight::get("NrsRepl", true).unwrap();
    assert_eq!(got.fg, Some(0x222222));
    assert!(!got.bold, "a plain set replaces the whole definition");

    highlight::set("NrsRepl", &Highlight { bg: Some(0x333333), update: true, ..Default::default() }).unwrap();
    let got = highlight::get("NrsRepl", true).unwrap();
    assert_eq!((got.fg, got.bg), (Some(0x222222), Some(0x333333)));
}

#[nvim_oxi::test]
fn link_and_resolve() {
    highlight::set("NrsTarget", &Highlight::fg(0xabcdef)).unwrap();
    highlight::link("NrsLinked", "NrsTarget").unwrap();
    let raw = highlight::get("NrsLinked", false).unwrap();
    assert_eq!(raw.link.as_deref(), Some("NrsTarget"));
    assert_eq!(raw.fg, None);
    let resolved = highlight::get("NrsLinked", true).unwrap();
    assert_eq!(resolved.fg, Some(0xabcdef));
    assert_eq!(resolved.link, None);
}

#[nvim_oxi::test]
fn default_keeps_an_existing_definition() {
    highlight::set("NrsDef", &Highlight::fg(0x010203)).unwrap();
    highlight::set("NrsDef", &Highlight { fg: Some(0x040506), default: true, ..Default::default() }).unwrap();
    assert_eq!(highlight::get("NrsDef", true).unwrap().fg, Some(0x010203));
}

#[nvim_oxi::test]
fn missing_group_is_empty_and_not_created() {
    let got = highlight::get("NrsNoSuchGroup", true).unwrap();
    assert_eq!(got, Highlight::default());
    assert_eq!(vimscript::call::<i64>("hlexists", ("NrsNoSuchGroup",)).unwrap(), 0);
}

#[nvim_oxi::test]
fn blend_and_namespaces() {
    highlight::set("NrsBlend", &Highlight { bg: Some(0x000000), blend: Some(30), ..Default::default() }).unwrap();
    assert_eq!(highlight::get("NrsBlend", true).unwrap().blend, Some(30));

    // A namespace's definition doesn't touch the global one.
    let ns = Namespace::create("nrs-hl");
    highlight::set_in(Some(ns), "NrsNs", &Highlight::fg(0x0000ff)).unwrap();
    assert_eq!(highlight::get("NrsNs", true).unwrap().fg, None);
}

#[nvim_oxi::test]
fn cterm_colours() {
    let hl = Highlight { fg: Some(0x767676), ctermfg: Some(243), ctermbg: Some(0), ..Default::default() };
    highlight::set("NrsCterm", &hl).unwrap();
    let got = highlight::get("NrsCterm", true).unwrap();
    assert_eq!((got.ctermfg, got.ctermbg), (Some(243), Some(0)));
    assert_eq!(got.fg, Some(0x767676));
}
