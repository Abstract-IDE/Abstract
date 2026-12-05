//! Installing Conduit: highlights, `:DB`, `:Conduit`, the autocommands
//! that attach query buffers, and `require("conduit")` (plus
//! `require("conduit.blink")`, the blink.cmp source).

use mlua::Table;
use wl_nvim::Buffer;
use wp_ui::Result;
use wp_ui::nvim::{self, CommandOpts};

use crate::config::Config;
use crate::export::{self, Format};
use crate::state::{self, invalid, message, report};
use crate::{buffer, complete, connections, drivers, hl, query, results, sidebar};

/// Install Conduit with `config`. Called again, the new config applies (keys
/// once a window is made anew).
pub fn setup(config: Config) {
    report(try_setup(config));
}

/// The config in use.
pub fn config() -> Config {
    state::config()
}

fn try_setup(config: Config) -> Result<()> {
    state::set_config(config);
    hl::define()?;
    let group = nvim::augroup("Conduit")?;
    nvim::autocmd(&["ColorScheme"], None, Some(group), |_| report(hl::define()))?;
    // A buffer given a connection elsewhere (`let b:db = …`, a modeline, an
    // ftplugin): its keys and completion.
    nvim::autocmd(&["BufEnter"], None, Some(group), |args| {
        let buf = args.buf;
        if buf.var::<String>("db").is_ok() && !buf.var::<bool>("conduit_attached").unwrap_or(false) {
            report(buffer::attach(buf));
        }
    })?;

    nvim::user_command(
        "DB",
        &CommandOpts {
            nargs: Some("*"),
            bang: true,
            range: true,
            desc: Some("Conduit: [range]DB[!] [conn] [statements | < file] | DB b:db = conn".into()),
            complete: Some("customlist,v:lua.require'conduit'.complete_db".into()),
            ..Default::default()
        },
        |args| report(query::command(args)),
    )?;
    let choices: Vec<String> = [
        "toggle", "open", "close", "add", "delete", "connect", "results", "cancel", "rerun", "export", "refresh",
        "drivers", "help",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    nvim::user_command(
        "Conduit",
        &CommandOpts {
            nargs: Some("*"),
            desc: Some(
                "Conduit: [manager] | workspace [name] | sidebar | open | close | add [name url] | delete name | connect [name] | results \
                 | cancel | rerun | export csv|json | refresh | drivers | help [scheme]"
                    .into(),
            ),
            choices,
            ..Default::default()
        },
        |args| report(run(args.args.trim())),
    )?;
    export_api()?;
    sidebar::changed();
    Ok(())
}

/// `:Conduit <cmd> [args]`.
fn run(args: &str) -> Result<()> {
    let (cmd, rest) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
    let rest = rest.trim();
    match cmd {
        "" | "manager" => crate::manager::open(),
        "workspace" => crate::workspace::open_named((!rest.is_empty()).then_some(rest)),
        "sidebar" | "toggle" => sidebar::toggle(),
        "open" => sidebar::open(),
        "close" => {
            sidebar::close();
            Ok(())
        },
        "add" => match rest.split_once(char::is_whitespace) {
            Some((name, url)) => {
                connections::save(name, url.trim(), Default::default(), false)?;
                message(&format!("saved \"{name}\""), wp_ui::view::Level::Success);
                sidebar::changed();
                Ok(())
            },
            None if rest.is_empty() => crate::manager::add(None),
            None => Err(invalid("usage: :Conduit add [name url]")),
        },
        "delete" => {
            if !connections::delete(rest)? {
                return Err(invalid(format!("no saved connection \"{rest}\"")));
            }
            sidebar::changed();
            Ok(())
        },
        "connect" => sidebar::connect((!rest.is_empty()).then_some(rest)),
        "results" => results::toggle(),
        "cancel" => {
            results::stop();
            Ok(())
        },
        "rerun" => results::rerun(),
        "export" => export::open(Format::parse(rest).ok_or_else(|| invalid("usage: :Conduit export csv|json"))?),
        "refresh" => {
            complete::clear();
            sidebar::changed();
            Ok(())
        },
        "drivers" => sidebar::list_drivers(),
        "help" => {
            if rest.is_empty() {
                match connections::of_buffer(Buffer::current()) {
                    Some(c) => sidebar::driver_help(&c),
                    None => sidebar::list_drivers(),
                }
            } else {
                let info = drivers::for_scheme(&rest.to_ascii_lowercase())
                    .ok_or_else(|| invalid(format!("no driver for \"{rest}:\" URLs")))?;
                sidebar::show_driver(info)
            }
        },
        other => Err(invalid(format!("unknown command \"{other}\""))),
    }
}

/// `:DB <Tab>`: connection names, and `b:db =` / `g:db =`.
fn complete_db(arglead: &str, cmdline: &str) -> Vec<String> {
    // Only the first argument names a connection.
    let words = cmdline.split_whitespace().count();
    let first = words <= 1 || (words == 2 && !cmdline.ends_with(char::is_whitespace));
    if !first {
        return Vec::new();
    }
    let mut out: Vec<String> = connections::all().into_iter().map(|c| c.name).collect();
    out.extend(["b:db = ".to_owned(), "g:db = ".to_owned()]);
    out.retain(|c| c.starts_with(arglead));
    out
}

/// Make the plugin available as `require("conduit")`.
fn export_api() -> Result<()> {
    let l = wp_ui::lua::lua()?;
    let api = l.create_table()?;
    api.set(
        "setup",
        l.create_function(|_, opts: Option<Table>| {
            let mut config = config();
            if let Some(opts) = &opts {
                config.apply(opts);
            }
            setup(config);
            Ok(())
        })?,
    )?;
    for (name, f) in [
        ("manager", crate::manager::open as fn() -> Result<()>),
        ("toggle", sidebar::toggle),
        ("open", sidebar::open),
        ("results", results::toggle),
        ("rerun", results::rerun),
        ("run_cursor", buffer::run_cursor),
        ("run_selection", buffer::run_selection),
        ("run_all", buffer::run_all),
    ] {
        api.set(
            name,
            l.create_function(move |_, ()| {
                report(f());
                Ok(())
            })?,
        )?;
    }
    api.set(
        "close",
        l.create_function(|_, ()| {
            sidebar::close();
            Ok(())
        })?,
    )?;
    api.set(
        "cancel",
        l.create_function(|_, ()| {
            results::stop();
            Ok(())
        })?,
    )?;
    // run(statements, conn?): on `conn` (a name or URL), else the buffer's.
    api.set(
        "run",
        l.create_function(|_, (text, conn): (String, Option<String>)| {
            let conn = match conn {
                Some(spec) => connections::resolve(&spec),
                None => connections::of_buffer(Buffer::current()),
            };
            match conn {
                Some(c) => report(query::run_text(c, &text, false)),
                None => report(query::pick(move |c| report(query::run_text(c, &text, false)))),
            }
            Ok(())
        })?,
    )?;
    // workspace(name?): open a connection's workspace.
    api.set(
        "workspace",
        l.create_function(|_, name: Option<String>| {
            report(crate::workspace::open_named(name.as_deref()));
            Ok(())
        })?,
    )?;
    // connect(name?): open a connection's query buffer.
    api.set(
        "connect",
        l.create_function(|_, name: Option<String>| {
            report(sidebar::connect(name.as_deref()));
            Ok(())
        })?,
    )?;
    api.set(
        "add",
        l.create_function(|_, (name, url): (String, String)| {
            report(connections::save(&name, &url, Default::default(), false));
            sidebar::changed();
            Ok(())
        })?,
    )?;
    api.set(
        "delete",
        l.create_function(|_, name: String| {
            report(connections::delete(&name));
            sidebar::changed();
            Ok(())
        })?,
    )?;
    // connections(): { { name, url, driver, origin } } (URLs redacted).
    api.set(
        "connections",
        l.create_function(|lua, ()| {
            let out = lua.create_table()?;
            for c in connections::all() {
                let t = lua.create_table()?;
                t.set("name", c.name.as_str())?;
                t.set("url", c.display_url())?;
                t.set("driver", c.driver_name())?;
                t.set("origin", format!("{:?}", c.origin).to_lowercase())?;
                out.push(t)?;
            }
            Ok(out)
        })?,
    )?;
    api.set(
        "omnifunc",
        l.create_function(|lua, (findstart, base): (i64, String)| complete::omnifunc(lua, findstart, base))?,
    )?;
    api.set(
        "has_connection",
        l.create_function(|_, buf: Option<i64>| {
            let buf = buf.filter(|b| *b > 0).map_or_else(Buffer::current, Buffer::from_id);
            Ok(buf.var::<String>("db").is_ok())
        })?,
    )?;
    // completions(bufnr): { { label, kind, detail } } once fetched, else nil.
    api.set(
        "completions",
        l.create_function(|lua, buf: Option<i64>| {
            let buf = buf.filter(|b| *b > 0).map_or_else(Buffer::current, Buffer::from_id);
            let Some(items) = complete::items(buf) else { return Ok(mlua::Value::Nil) };
            let out = lua.create_table()?;
            for it in items.iter() {
                let t = lua.create_table()?;
                t.set("label", it.label.as_str())?;
                t.set("kind", complete::lsp_kind(it.kind))?;
                t.set("detail", it.detail.as_deref())?;
                out.push(t)?;
            }
            Ok(mlua::Value::Table(out))
        })?,
    )?;
    api.set(
        "complete_db",
        l.create_function(|_, (arglead, cmdline, _pos): (String, String, mlua::Value)| {
            Ok(complete_db(&arglead, &cmdline))
        })?,
    )?;
    api.set(
        "export",
        l.create_function(|_, format: String| {
            match Format::parse(&format) {
                Some(f) => report(export::open(f)),
                None => report::<()>(Err(invalid("export: \"csv\" or \"json\""))),
            }
            Ok(())
        })?,
    )?;

    let package: Table = l.globals().get("package")?;
    let loaded: Table = package.get("loaded")?;
    loaded.set("conduit", api)?;
    let preload: Table = package.get("preload")?;
    preload.set("conduit.blink", l.load(complete::BLINK_SOURCE).set_name("conduit.blink").into_function()?)?;
    Ok(())
}
