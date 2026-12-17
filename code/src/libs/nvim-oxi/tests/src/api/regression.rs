//! Regression tests guarding against field/mask misalignments between the
//! option structs and the layout expected by Neovim.

use std::cell::RefCell;
use std::rc::Rc;

use nvim_oxi::api::{self, Buffer, opts::*, types::*};

fn counter() -> (Rc<RefCell<u32>>, Rc<RefCell<u32>>) {
    let c = Rc::new(RefCell::new(0));
    (Rc::clone(&c), c)
}

// 1.
#[nvim_oxi::test]
fn autocmd_buffer_local_fires_only_for_its_buffer() {
    let buf_a = api::create_buf(true, false).unwrap();
    let buf_b = api::create_buf(true, false).unwrap();

    let (inner, outer) = counter();
    let opts = CreateAutocmdOpts::builder()
        .buffer(buf_a.clone())
        .callback(move |_args| {
            *inner.borrow_mut() += 1;
            Ok::<_, nvim_oxi::Error>(false)
        })
        .build();
    api::create_autocmd(["User"], &opts).unwrap();

    let exec_b = ExecAutocmdsOpts::builder().buffer(buf_b).build();
    api::exec_autocmds(["User"], &exec_b).unwrap();
    assert_eq!(0, *outer.borrow(), "must not fire for another buffer");

    let exec_a = ExecAutocmdsOpts::builder().buffer(buf_a).build();
    api::exec_autocmds(["User"], &exec_a).unwrap();
    assert_eq!(1, *outer.borrow(), "must fire for its own buffer");
}

// 2.
#[nvim_oxi::test]
fn autocmd_all_opts_read_back() {
    let group = api::create_augroup("RegrGroup", &Default::default()).unwrap();

    let opts = CreateAutocmdOpts::builder()
        .once(true)
        .desc("regression desc")
        .group("RegrGroup")
        .patterns(["*.regr"])
        .nested(true)
        .command("echo 'x'")
        .build();
    let id = api::create_autocmd(["BufNew"], &opts).unwrap();

    let get = GetAutocmdsOpts::builder().group("RegrGroup").build();
    let infos = api::get_autocmds(&get).unwrap().collect::<Vec<_>>();
    assert_eq!(1, infos.len(), "{infos:?}");
    let info = &infos[0];
    assert_eq!(Some(id), info.id);
    assert!(info.once);
    assert_eq!(Some("regression desc"), info.desc.as_deref());
    assert_eq!(Some(group), info.group);
    assert_eq!(Some("RegrGroup"), info.group_name.as_deref());
    assert_eq!("*.regr", info.pattern);
    assert_eq!("BufNew", info.event);
    assert_eq!("echo 'x'", info.command);
    assert!(!info.buflocal);
}

// 3.
#[nvim_oxi::test]
fn get_autocmds_by_buffer_and_id() {
    let buf_a = api::create_buf(true, false).unwrap();
    let buf_b = api::create_buf(true, false).unwrap();

    let mk = |buf: &Buffer, cmd: &str| {
        let opts = CreateAutocmdOpts::builder()
            .buffer(buf.clone())
            .command(cmd)
            .build();
        api::create_autocmd(["User"], &opts).unwrap()
    };
    let id_a = mk(&buf_a, "echo 'a'");
    let id_b = mk(&buf_b, "echo 'b'");

    let get = GetAutocmdsOpts::builder().buffer(buf_a.clone()).build();
    let infos = api::get_autocmds(&get).unwrap().collect::<Vec<_>>();
    assert_eq!(1, infos.len(), "{infos:?}");
    assert_eq!(Some(id_a), infos[0].id);
    assert_eq!(Some(buf_a.clone()), infos[0].buffer);

    let get = GetAutocmdsOpts::builder().id(id_b).build();
    let infos = api::get_autocmds(&get).unwrap().collect::<Vec<_>>();
    assert_eq!(1, infos.len(), "{infos:?}");
    assert_eq!(Some(id_b), infos[0].id);
    assert_eq!("echo 'b'", infos[0].command);
}

// 4.
#[nvim_oxi::test]
fn clear_autocmds_by_buffer() {
    let buf_a = api::create_buf(true, false).unwrap();
    let buf_b = api::create_buf(true, false).unwrap();

    for buf in [&buf_a, &buf_b] {
        let opts = CreateAutocmdOpts::builder()
            .buffer(buf.clone())
            .command("echo 'x'")
            .build();
        api::create_autocmd(["User"], &opts).unwrap();
    }

    let clear = ClearAutocmdsOpts::builder().buffer(buf_a.clone()).build();
    api::clear_autocmds(&clear).unwrap();

    let n = |buf: &Buffer| {
        let get = GetAutocmdsOpts::builder().buffer(buf.clone()).build();
        api::get_autocmds(&get).unwrap().count()
    };
    assert_eq!(0, n(&buf_a));
    assert_eq!(1, n(&buf_b));
}

// 5.
#[nvim_oxi::test]
fn set_get_hl_many_attributes() {
    let opts = SetHighlightOpts::builder()
        .bold(true)
        .italic(true)
        .underline(true)
        .strikethrough(true)
        .reverse(true)
        .foreground("#ff0000")
        .background("#00ff00")
        .build();
    api::set_hl(0, "RegrHl", &opts).unwrap();

    let get = GetHighlightOpts::builder().name("RegrHl").build();
    let GetHlInfos::Single(hl) = api::get_hl(0, &get).unwrap() else {
        panic!("expected a single highlight");
    };
    assert_eq!(Some(true), hl.bold);
    assert_eq!(Some(true), hl.italic);
    assert_eq!(Some(true), hl.underline);
    assert_eq!(Some(true), hl.strikethrough);
    assert_eq!(Some(true), hl.reverse);
    assert_eq!(Some(0xff0000), hl.foreground);
    assert_eq!(Some(0x00ff00), hl.background);
    assert_ne!(Some(true), hl.undercurl);
    assert_ne!(Some(true), hl.standout);
    assert_ne!(Some(true), hl.nocombine);
}

#[nvim_oxi::test]
fn set_get_hl_link() {
    let opts = SetHighlightOpts::builder().link("Comment").build();
    api::set_hl(0, "RegrLink", &opts).unwrap();

    let get = GetHighlightOpts::builder().name("RegrLink").build();
    let GetHlInfos::Single(hl) = api::get_hl(0, &get).unwrap() else {
        panic!("expected a single highlight");
    };
    assert_eq!(Some("Comment"), hl.link.as_deref());
}

#[nvim_oxi::test]
#[cfg(feature = "neovim-0-12")]
fn set_hl_update_merges() {
    api::set_hl(
        0,
        "RegrUpdate",
        &SetHighlightOpts::builder().bold(true).build(),
    )
    .unwrap();
    let opts = SetHighlightOpts::builder().italic(true).update(true).build();
    api::set_hl(0, "RegrUpdate", &opts).unwrap();

    let get = GetHighlightOpts::builder().name("RegrUpdate").build();
    let GetHlInfos::Single(hl) = api::get_hl(0, &get).unwrap() else {
        panic!("expected a single highlight");
    };
    assert_eq!(Some(true), hl.bold);
    assert_eq!(Some(true), hl.italic);
}

// 6.
#[nvim_oxi::test]
fn get_extmarks_filter_by_type() {
    let mut buf = Buffer::current();
    buf.set_lines(.., true, ["hello world"]).unwrap();
    let ns = api::create_namespace("RegrExtmarkType");

    let hl = SetExtmarkOpts::builder().end_col(3).hl_group("Comment").build();
    let hl_id = buf.set_extmark(ns, 0, 0, &hl).unwrap();

    let vt = SetExtmarkOpts::builder().virt_text([("vt", "Comment")]).build();
    let vt_id = buf.set_extmark(ns, 0, 5, &vt).unwrap();

    let ids = |ty: &str| {
        let opts = GetExtmarksOpts::builder().ty(ty).build();
        buf.get_extmarks(
            ns,
            ExtmarkPosition::ByTuple((0, 0)),
            ExtmarkPosition::ByTuple((usize::MAX, 0)),
            &opts,
        )
        .unwrap()
        .map(|(id, ..)| id)
        .collect::<Vec<_>>()
    };

    assert_eq!(vec![hl_id], ids("highlight"));
    assert_eq!(vec![vt_id], ids("virt_text"));
}

// 7.
#[nvim_oxi::test]
fn list_tabpages_and_chans() {
    assert_eq!(1, api::list_tabpages().count());
    api::command("tabnew").unwrap();
    assert_eq!(2, api::list_tabpages().count());

    let chans = api::list_chans().collect::<Vec<_>>();
    if let Some(first) = chans.first() {
        let infos = api::get_chan_info(first.id);
        assert!(infos.is_ok(), "{infos:?}");
        assert_eq!(first.id, infos.unwrap().id);
    }
}

// 8.
#[nvim_oxi::test]
fn put_inserts_lines() {
    let buf = Buffer::current();
    api::put(
        ["first", "second"].into_iter(),
        RegisterType::Linewise,
        true,
        false,
    )
    .unwrap();
    let lines = buf
        .get_lines(.., true)
        .unwrap()
        .map(|l| l.to_string())
        .collect::<Vec<_>>();
    assert!(lines.contains(&"first".to_owned()), "{lines:?}");
    assert!(lines.contains(&"second".to_owned()), "{lines:?}");
}

#[nvim_oxi::test]
fn paste_single_call_inserts_text() {
    let buf = Buffer::current();
    let ok = api::paste("pasted text", false, PastePhase::SingleCall).unwrap();
    assert!(ok);
    let lines = buf
        .get_lines(.., true)
        .unwrap()
        .map(|l| l.to_string())
        .collect::<Vec<_>>();
    assert!(lines.iter().any(|l| l.contains("pasted text")), "{lines:?}");
}

// 9.
#[nvim_oxi::test]
fn open_term_force_crlf() {
    let buf = api::create_buf(false, true).unwrap();
    let opts = OpenTermOpts::builder().force_crlf(true).build();
    let chan = api::open_term(&buf, &opts).unwrap();
    assert_ne!(0, chan);
}

#[nvim_oxi::test]
fn open_term_on_input() {
    let buf = api::create_buf(false, true).unwrap();
    let opts = OpenTermOpts::builder()
        .on_input(|_args| Ok::<_, nvim_oxi::Error>(()))
        .build();
    let chan = api::open_term(&buf, &opts).unwrap();
    assert_ne!(0, chan);
}

// 10.
#[nvim_oxi::test]
fn user_command_opts_read_back() {
    let opts = CreateCommandOpts::builder()
        .register(true)
        .bang(true)
        .bar(true)
        .nargs(CommandNArgs::Any)
        .desc("regression command")
        .build();
    api::create_user_command("RegrCmd", ":", &opts).unwrap();

    let opts = CreateCommandOpts::builder().nargs(CommandNArgs::One).build();
    api::create_user_command("RegrPlain", ":", &opts).unwrap();

    let cmds =
        api::get_commands(&Default::default()).unwrap().collect::<Vec<_>>();
    let cmd = cmds.iter().find(|c| c.name == "RegrCmd").unwrap();
    assert!(cmd.register);
    assert!(cmd.bang);
    assert!(cmd.bar);
    assert_eq!(CommandNArgs::Any, cmd.nargs);

    let plain = cmds.iter().find(|c| c.name == "RegrPlain").unwrap();
    assert!(!plain.register);
    assert!(!plain.bang);
    assert!(!plain.bar);
    assert_eq!(CommandNArgs::One, plain.nargs);
}

#[nvim_oxi::test]
fn get_commands_with_lua_complete() {
    api::command(
        "lua vim.api.nvim_create_user_command('LuaCompl', function() end, \
         { nargs = '*', complete = function() return {} end })",
    )
    .unwrap();

    let opts = CreateCommandOpts::builder()
        .nargs(CommandNArgs::Any)
        .complete(CommandComplete::File)
        .build();
    api::create_user_command("NamedCompl", ":", &opts).unwrap();

    let cmds = api::get_commands(&Default::default())
        .expect("get_commands must succeed")
        .collect::<Vec<_>>();

    let lua = cmds.iter().find(|c| c.name == "LuaCompl").unwrap();
    assert_eq!(None, lua.complete);

    let named = cmds.iter().find(|c| c.name == "NamedCompl").unwrap();
    assert_eq!(Some("file"), named.complete.as_deref());
}

// 11.
#[nvim_oxi::test]
#[cfg(feature = "neovim-0-12")]
fn echo_opts_variants() {
    let none = None::<&str>;
    api::echo([("hello", none)], true, &EchoOpts::builder().build()).unwrap();
    api::echo(
        [("hello", none)],
        true,
        &EchoOpts::builder().verbose(false).err(false).build(),
    )
    .unwrap();

    api::echo(
        [("regr-err-message", none)],
        true,
        &EchoOpts::builder().err(true).build(),
    )
    .unwrap();
    let out =
        api::exec2(":messages", &ExecOpts::builder().output(true).build())
            .unwrap()
            .map(|s| s.to_string())
            .unwrap_or_default();
    assert!(out.contains("regr-err-message"), "{out:?}");
}

// Neovim 0.13 changed the signature of every function called below, and the
// layout of some of their options.

#[nvim_oxi::test]
fn set_option_value_every_type_and_scope() {
    let opts = OptionOpts::default();
    let get = |name: &str| api::get_option_value::<nvim_oxi::String>(name, &opts);

    api::set_option_value("number", true, &opts).unwrap();
    assert!(api::get_option_value::<bool>("number", &opts).unwrap());
    api::set_option_value("scrolloff", 7, &opts).unwrap();
    assert_eq!(api::get_option_value::<i64>("scrolloff", &opts).unwrap(), 7);
    // A string, a comma list, a flag list and a key:value list.
    for (name, value) in [
        ("makeprg", "make -j4"),
        ("wildignore", "*.o,*.a"),
        ("shortmess", "filnxtToOFc"),
        ("listchars", "tab:> ,trail:-"),
    ] {
        api::set_option_value(name, value, &opts).unwrap();
        assert_eq!(get(name).unwrap(), value, "{name}");
    }

    let buf = api::create_buf(false, true).unwrap();
    let in_buf = OptionOpts::builder().buf(buf).build();
    api::set_option_value("shiftwidth", 3, &in_buf).unwrap();
    assert_eq!(api::get_option_value::<i64>("shiftwidth", &in_buf), Ok(3));
    assert_ne!(api::get_option_value::<i64>("shiftwidth", &opts), Ok(3));

    assert!(api::set_option_value("no_such_option", 1, &opts).is_err());
}

#[nvim_oxi::test]
fn buf_and_win_call_return_values_and_errors() {
    let buf = api::create_buf(false, true).unwrap();
    let expected = buf.clone();
    let name: i32 = buf.call(|()| api::get_current_buf().handle()).unwrap();
    assert_eq!(name, expected.handle());
    buf.call(|()| ()).unwrap();

    let win = api::get_current_win();
    let handle: i32 =
        win.call(|()| api::get_current_win().handle()).unwrap();
    assert_eq!(handle, win.handle());

    // Many calls must not grow the Lua stack.
    for i in 0..10_000 {
        assert_eq!(win.call(move |()| i).unwrap(), i);
    }
}

#[cfg(feature = "neovim-0-13")]
#[nvim_oxi::test]
fn buf_call_reports_callback_error() {
    let buf = api::get_current_buf();
    let ret: Result<(), _> =
        buf.call(|()| Err::<(), _>(std::io::Error::other("boom")));
    assert!(ret.unwrap_err().to_string().contains("boom"));
}

#[nvim_oxi::test]
fn call_function_and_dict_function() {
    let n: i64 = api::call_function("strlen", ("hello",)).unwrap();
    assert_eq!(n, 5);
    api::exec2(
        "let g:d = {}\nfunction g:d.add(a, b) dict\nreturn a:a + a:b\n\
         endfunction",
        &Default::default(),
    )
    .unwrap();
    let n: i64 = api::call_dict_function("g:d", "add", (2, 3)).unwrap();
    assert_eq!(n, 5);
}

#[nvim_oxi::test]
fn del_keymap_global_and_buffer() {
    let opts = SetKeymapOpts::default();
    let mut buf = api::get_current_buf();
    api::set_keymap(Mode::Normal, "gzz", "ix", &opts).unwrap();
    buf.set_keymap(Mode::Normal, "gzy", "ix", &opts).unwrap();
    api::del_keymap(Mode::Normal, "gzz").unwrap();
    buf.del_keymap(Mode::Normal, "gzy").unwrap();
    assert!(api::del_keymap(Mode::Normal, "gzz").is_err());
    assert!(buf.del_keymap(Mode::Normal, "gzy").is_err());
}

#[nvim_oxi::test]
fn extmark_conceal_and_hl_id() {
    let id = api::get_hl_id_by_name("Comment").unwrap();
    assert!(id > 0);

    let mut buf = api::get_current_buf();
    buf.set_lines(.., true, ["hello"]).unwrap();
    let ns = api::create_namespace("conceal_test");
    let opts = SetExtmarkOpts::builder()
        .end_col(3)
        .conceal(Some('*'))
        .url("https://example.com")
        .build();
    buf.set_extmark(ns, 0, 0, &opts).unwrap();
    let conceal: nvim_oxi::String = api::exec2(
        "echo luaeval('vim.api.nvim_buf_get_extmarks(0, _A, 0, -1, \
         {details = true})[1][4].conceal', nvim_create_namespace('conceal_test'))",
        &ExecOpts::builder().output(true).build(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(conceal, "*");
}

#[cfg(feature = "neovim-0-13")]
#[nvim_oxi::test]
fn get_commands_desc_and_nargs_with_spaces() {
    let opts = CreateCommandOpts::builder()
        .desc("what it does")
        .nargs(CommandNArgs::OneWithSpaces)
        .build();
    api::create_user_command("DescCmd", |_| {}, &opts).unwrap();
    let opts = GetCommandsOpts::builder().builtin(false).build();
    let cmd = api::get_commands(&opts)
        .unwrap()
        .find(|c| c.name == "DescCmd")
        .unwrap();
    assert_eq!(cmd.desc.as_deref(), Some("what it does"));
    assert_eq!(cmd.nargs, CommandNArgs::OneWithSpaces);
}

/// An empty string must be null-terminated: these failed at random with
/// `E474`, depending on what was in the memory it got.
#[nvim_oxi::test]
fn empty_strings_are_null_terminated() {
    for _ in 0..1000 {
        // Leave garbage in the allocator's smallest free chunks.
        let garbage = (0..8).map(|_| vec![b'x'; 16]).collect::<Vec<_>>();
        drop(garbage);
        let s = nvim_oxi::String::new();
        assert_eq!(unsafe { *s.as_ptr() }, 0);
        let opts = OptionOpts::builder()
            .scope(api::opts::OptionScope::Local)
            .win(api::get_current_win())
            .build();
        for name in ["statuscolumn", "colorcolumn", "winbar"] {
            api::set_option_value(name, "", &opts).unwrap();
        }
    }
}

#[cfg(feature = "neovim-0-13")]
#[nvim_oxi::test]
fn win_resize_dimensions_anchor_and_error() {
    api::command("vsplit | split").unwrap();
    let mut win = api::get_current_win();
    let opts = WinResizeOpts::default();
    win.resize(Some(20), Some(5), &opts).unwrap();
    assert_eq!((win.get_width(), win.get_height()), (Ok(20), Ok(5)));
    win.resize(None, Some(7), &opts).unwrap();
    assert_eq!((win.get_width(), win.get_height()), (Ok(20), Ok(7)));
    let right =
        WinResizeOpts::builder().anchor(WinResizeAnchor::Right).build();
    win.resize(Some(25), None, &right).unwrap();
    assert_eq!(win.get_width(), Ok(25));
    let mut gone = api::Window::from(987_654);
    assert!(gone.resize(Some(1), None, &opts).is_err());
}

#[cfg(feature = "neovim-0-12")]
#[nvim_oxi::test]
fn decoration_provider_on_range_return_value() {
    let mut buf = api::get_current_buf();
    buf.set_lines(.., true, ["one", "two", "three"]).unwrap();
    for (keep_going, expected) in [(true, vec![0, 1, 2]), (false, vec![0])] {
        let rows = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&rows);
        let opts = DecorationProviderOpts::builder()
            .on_win(|_| true)
            .on_range(move |(_, _, _, row, ..): OnRangeArgs| {
                seen.borrow_mut().push(row);
                keep_going
            })
            .build();
        let ns = api::create_namespace("on_range_test");
        api::set_decoration_provider(ns, &opts).unwrap();
        api::command("redraw!").unwrap();
        assert_eq!(*rows.borrow(), expected, "returning {keep_going}");
    }
}
