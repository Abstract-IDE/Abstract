//! The connection settings, DBeaver-style: a name and type, the driver, and
//! either the server's fields (host, port, database — a file path for file
//! databases —, user, password, driver properties) or a URL; Test, Save,
//! Cancel. Adds a connection, edits a saved one, or saves a copy of one
//! from the config.

use std::cell::RefCell;
use std::mem::ManuallyDrop;
use std::rc::Rc;

use wp_ui::prelude::*;
use wp_ui::theme::groups;

use crate::config::ConnType;
use crate::connections::{self, Connection, Origin};
use crate::core::{ConnUrl, DriverInfo};
use crate::probe::{self, Outcome};
use crate::settings::{self, Fields, Template};
use crate::{drivers, grid};

/// What the form does with what it is given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Save a new connection.
    New,
    /// Change the saved connection of this name (renaming it if the name
    /// changes).
    Edit(String),
}

thread_local! {
    // The open form (one at a time); its window owns the UI.
    static FORM: ManuallyDrop<RefCell<Option<Surface>>> = const { ManuallyDrop::new(RefCell::new(None)) };
}

/// A status line: its text and highlight group.
type Status = (String, &'static str);

/// "Connect by" a URL (else, 0: the server's fields).
const BY_URL: usize = 1;

/// The form's state, kept across rebuilds.
#[derive(Clone)]
struct State {
    drivers: Rc<Vec<DriverInfo>>,
    name: FieldState,
    driver: SelectState,
    by: SelectState,
    host: FieldState,
    port: FieldState,
    database: FieldState,
    path: FieldState,
    user: FieldState,
    password: FieldState,
    save_password: Signal<bool>,
    properties: FieldState,
    url: FieldState,
    kind: SelectState,
    status: Signal<Status>,
}

impl State {
    fn template(&self) -> Option<Template> {
        self.drivers.get(self.driver.selected.get_untracked()).map(settings::template)
    }

    fn fields(&self) -> Fields {
        let v = |f: &FieldState| f.value.get_untracked();
        Fields {
            host: v(&self.host),
            port: v(&self.port),
            database: v(&self.database),
            path: v(&self.path),
            user: v(&self.user),
            password: v(&self.password),
            properties: v(&self.properties),
        }
    }

    /// Fill the server's fields from `f`.
    fn set_fields(&self, f: &Fields) {
        for (state, value) in [
            (&self.host, &f.host),
            (&self.port, &f.port),
            (&self.database, &f.database),
            (&self.path, &f.path),
            (&self.user, &f.user),
            (&self.password, &f.password),
            (&self.properties, &f.properties),
        ] {
            set(state, value);
        }
    }

    /// The URL, with the password when `with_password` (else without it,
    /// even when typed into a URL).
    fn url(&self, with_password: bool) -> String {
        if self.by.selected.get_untracked() == BY_URL {
            let url = self.url.value.get_untracked().trim().to_owned();
            if with_password { url } else { strip_password(&url) }
        } else {
            self.template().map(|t| settings::build(&t, &self.fields(), with_password)).unwrap_or_default()
        }
    }

    /// What would be saved (to tell whether anything changed).
    fn snapshot(&self) -> (String, String, usize, bool) {
        (
            self.name.value.get_untracked(),
            self.url(true),
            self.kind.selected.get_untracked(),
            self.save_password.get_untracked(),
        )
    }

    /// The password typed (in its field, or in the URL).
    fn password(&self) -> String {
        if self.by.selected.get_untracked() == BY_URL {
            ConnUrl::parse(&self.url.value.get_untracked()).ok().and_then(|u| u.password).unwrap_or_default()
        } else {
            self.password.value.get_untracked()
        }
    }
}

/// Set a field's text, the cursor at its end.
fn set(state: &FieldState, value: &str) {
    state.cursor.set_silent(value.chars().count());
    state.scroll.set_silent(0);
    state.value.set(value.to_owned());
}

/// `url` without a password.
fn strip_password(url: &str) -> String {
    match (url.find("://"), url.rfind('@')) {
        (Some(i), Some(at)) if at > i => {
            let user = url[i + 3..at].split(':').next().unwrap_or("");
            let at_part = if user.is_empty() { "" } else { "@" };
            format!("{}{user}{at_part}{}", &url[..i + 3], &url[at + 1..])
        },
        _ => url.to_owned(),
    }
}

/// Open the form: for `conn` (its settings filled in), else empty with the
/// driver at `driver` chosen; `on_saved` gets the name saved.
pub fn open(
    mode: Mode,
    conn: Option<&Connection>,
    driver: Option<usize>,
    on_saved: impl Fn(String) + 'static,
) -> Result<()> {
    FORM.with(|f| {
        if let Some(old) = f.borrow_mut().take() {
            old.close();
        }
    });
    let drivers = Rc::new(drivers::all());
    let url = conn.map(|c| c.url.clone()).unwrap_or_default();
    let st = State {
        drivers: drivers.clone(),
        name: FieldState::new(match (&mode, conn) {
            (Mode::New, Some(c)) => format!("{} copy", c.name),
            (_, Some(c)) => c.name.clone(),
            _ => String::new(),
        }),
        driver: SelectState::new(),
        by: SelectState::new(),
        host: FieldState::new("localhost"),
        port: FieldState::new(""),
        database: FieldState::new(""),
        path: FieldState::new(""),
        user: FieldState::new(""),
        password: FieldState::new(""),
        save_password: Signal::new(!conn.is_some_and(|c| c.ask_password)),
        properties: FieldState::new(""),
        url: FieldState::new(url.clone()),
        kind: SelectState::new(),
        status: Signal::new((String::new(), groups::MUTED)),
    };
    let index = drivers::for_url(&connections::expand_env(&url))
        .and_then(|(_, info)| drivers.iter().position(|d| d.name == info.name))
        .or(driver)
        .unwrap_or(0);
    st.driver.selected.set_silent(index);
    st.kind
        .selected
        .set_silent(ConnType::ALL.iter().position(|k| Some(*k) == conn.map(|c| c.kind)).unwrap_or(0));
    // A URL with `$VAR`s stays a URL (the fields would bake their values in).
    match settings::split(&url).filter(|_| !url.contains('$')) {
        Some(f) if !url.is_empty() => st.set_fields(&f),
        _ if !url.is_empty() => st.by.selected.set_silent(BY_URL),
        _ => {
            if let Some(t) = st.template() {
                set(&st.port, &t.port.map(|p| p.to_string()).unwrap_or_default());
            }
        },
    }
    let title = match &mode {
        Mode::New if conn.is_some() => " Save a copy ".to_owned(),
        Mode::New => " New connection ".to_owned(),
        Mode::Edit(old) => format!(" Connection settings: {old} "),
    };
    let surface = Surface::float(PopupOptions {
        title: Some(title.into()),
        size: Size::cells(92, 25),
        // Above the manager: its backdrop fades the manager too.
        zindex: 60,
        ..Default::default()
    })?
    .modal(true);
    let surface = match crate::state::with_config(|c| c.backdrop) {
        Some(b) => surface.backdrop(b),
        None => surface,
    };
    let close: Rc<dyn Fn()> = Rc::new(surface.closer());
    // Cancel and <Esc> ask before throwing edits away.
    let cancel: Rc<dyn Fn()> = {
        let (st, close) = (st.clone(), close.clone());
        let initial = st.snapshot();
        Rc::new(move || {
            if st.snapshot() == initial {
                close();
                return;
            }
            let close = close.clone();
            crate::state::report(crate::prompt::confirm_with(
                "Discard the changes to this connection?",
                "Discard",
                "Keep editing",
                move || close(),
            ));
        })
    };
    let surface = surface.on_esc({
        let cancel = cancel.clone();
        move || cancel()
    });
    let save = save_action(&st, mode, close.clone(), Rc::new(on_saved));
    let test = test_action(&st);

    let surface = surface.show(move || build(&st, &save, &test, &cancel))?;
    FORM.with(|f| *f.borrow_mut() = Some(surface));
    Ok(())
}

fn save_action(st: &State, mode: Mode, close: Rc<dyn Fn()>, on_saved: Rc<dyn Fn(String)>) -> Rc<dyn Fn()> {
    let st = st.clone();
    Rc::new(move || {
        let name = st.name.value.get_untracked().trim().to_owned();
        let ask = !st.save_password.get_untracked();
        let url = st.url(!ask);
        let kind = ConnType::ALL[st.kind.selected.get_untracked().min(3)];
        match save(&mode, &name, &url, kind, ask) {
            Ok(()) => {
                let password = st.password();
                if ask && !password.is_empty() {
                    connections::remember_password(&name, &password);
                }
                close();
                on_saved(name);
            },
            Err(e) => st.status.set((e, groups::ERROR)),
        }
    })
}

fn test_action(st: &State) -> Rc<dyn Fn()> {
    let st = st.clone();
    Rc::new(move || {
        let url = connections::expand_env(&st.url(true));
        if drivers::for_url(&url).is_none() {
            st.status.set(("fix the settings first".into(), groups::ERROR));
            return;
        }
        st.status.set(("testing…".into(), groups::ACCENT));
        let status = st.status.clone();
        probe::test(url, move |outcome| {
            status.set(match outcome {
                Outcome::Ok { elapsed, roots } => (
                    format!("✓ connected in {} ({roots} at the top of its tree)", grid::format_duration(elapsed)),
                    groups::SUCCESS,
                ),
                Outcome::Failed(e) => (format!("✗ {}", e.lines().next().unwrap_or_default()), groups::ERROR),
            });
        });
    })
}

/// A field in a rounded box, its label on the top border; the border lights
/// up while the field has focus.
fn boxed(title: &str, child: impl Widget + 'static) -> Container {
    Container::new(child)
        .title(title)
        .title_pos(EdgeAlign::Left)
        .title_hl(groups::MUTED)
        .padding_only(1, 0, 1, 0)
        .focus_hl(groups::ACCENT)
}

/// A one-row widget taking the whole width (so its box fills its share of
/// the row).
fn wide(child: impl Widget + 'static) -> SizedBox {
    SizedBox::new(u16::MAX, 1).child(child)
}

fn build(st: &State, save: &Rc<dyn Fn()>, test: &Rc<dyn Fn()>, close: &Rc<dyn Fn()>) -> Column {
    let submit = {
        let save = save.clone();
        move |_: &str| save()
    };
    let field = |state: &FieldState, placeholder: &str| {
        TextField::new(state).placeholder(placeholder.to_owned()).paste(true).on_submit(submit.clone())
    };
    let template = st.drivers.get(st.driver.selected.get()).map(settings::template);
    let by_url = st.by.selected.get() == BY_URL;
    let file = template.as_ref().is_some_and(|t| t.file);
    let options: Vec<String> = st.drivers.iter().map(|d| d.name.to_owned()).collect();
    let types: Vec<String> = ConnType::ALL.iter().map(|k| k.label().to_owned()).collect();

    let mut rows: Vec<Element> = vec![
        Box::new(row![
            Expanded::new(boxed("Name", field(&st.name, "prod"))),
            Expanded::new(boxed("Type", wide(Select::new(types, &st.kind).bordered(true)))),
        ]),
        Box::new(row![
            Expanded::new(boxed(
                "Driver (type to search)",
                wide(Select::new(options, &st.driver).bordered(true).searchable(true).on_change(on_driver(st))),
            )),
            Expanded::new(boxed(
                "Connect by",
                wide(
                    Select::new(vec!["Host and port".into(), "URL".into()], &st.by).bordered(true).on_change(on_by(st))
                ),
            )),
        ]),
    ];
    let save_password = || {
        // Beside the password, on its box's middle row.
        col![Text::new(""), Checkbox::new("Save password", st.save_password.clone())]
    };
    if by_url {
        let example = st.drivers.get(st.driver.selected.get()).map_or("", |d| d.example);
        rows.push(Box::new(boxed("URL", field(&st.url, example))));
        rows.push(Box::new(row![
            Text::new(" "),
            Checkbox::new("Save password (else asked once per session)", st.save_password.clone()),
        ]));
    } else if file {
        let placeholder = template.as_ref().map_or("app.db", |t| t.database.as_str()).to_owned();
        rows.push(Box::new(boxed("Database file", field(&st.path, &placeholder))));
        rows.push(Box::new(boxed("Driver properties", field(&st.properties, "mode=rwc"))));
    } else {
        let port = template.as_ref().and_then(|t| t.port).map(|p| p.to_string()).unwrap_or_default();
        let db = template.as_ref().map_or("", |t| t.database.as_str()).to_owned();
        rows.push(Box::new(row![
            Expanded::new(boxed("Host", field(&st.host, "localhost (or h1:7000,h2:7001 for a cluster)"))),
            SizedBox::new(14, 3).child(boxed("Port", field(&st.port, &port))),
        ]));
        rows.push(Box::new(boxed("Database", field(&st.database, &db))));
        rows.push(Box::new(row![
            Expanded::new(boxed("User", field(&st.user, ""))),
            Expanded::new(boxed(
                "Password",
                TextField::new(&st.password).mask('•').paste(true).on_submit(submit.clone()),
            )),
            Text::new(" "),
            save_password(),
        ]));
        rows.push(Box::new(boxed(
            "Driver properties",
            field(&st.properties, "key=value&key=value (e.g. sslmode=require)"),
        )));
    }
    // What will be saved, and which driver takes it.
    st.url.value.get();
    for f in [&st.host, &st.port, &st.database, &st.path, &st.user, &st.password, &st.properties] {
        f.value.get();
    }
    st.save_password.get();
    let (check, check_hl) = check(&st.url(true), !st.save_password.get_untracked());
    let (msg, msg_hl) = st.status.get();
    rows.push(Box::new(row![
        Text::new(" URL  ").fg(groups::MUTED),
        Expanded::new(Text::new(check).fg(check_hl).ellipsis()),
    ]));
    rows.push(Box::new(row![Text::new("      "), Expanded::new(Text::new(msg).fg(msg_hl).ellipsis())]));
    rows.push(Box::new(row![
        Text::new(" "),
        Button::new(" Test connection ").on_press({
            let test = test.clone();
            move || test()
        }),
        Text::new("  "),
        Button::new(" Save ").fg(groups::SUCCESS).on_press({
            let save = save.clone();
            move || save()
        }),
        Text::new("  "),
        Button::new(" Cancel ").on_press({
            let close = close.clone();
            move || close()
        }),
    ]));
    rows.push(Box::new(
        Text::new(" <Tab> next · <C-v> pastes · <CR> in a field saves · <Esc> cancels · $VAR in a URL is read from the environment")
            .fg(groups::MUTED)
            .ellipsis(),
    ));
    Column::new(rows)
}

/// Choosing a driver: its default port (when the port was another driver's
/// default or empty); in URL mode, its example URL (unless the URL is for
/// it already).
fn on_driver(st: &State) -> impl Fn(usize) + 'static {
    let st = st.clone();
    move |i: usize| {
        let Some(d) = st.drivers.get(i) else { return };
        let t = settings::template(d);
        let port = st.port.value.get_untracked();
        let a_default = port.is_empty()
            || st.drivers.iter().any(|o| settings::template(o).port.map(|p| p.to_string()) == Some(port.clone()));
        if a_default {
            set(&st.port, &t.port.map(|p| p.to_string()).unwrap_or_default());
        }
        let url = st.url.value.get_untracked();
        let same = drivers::for_url(&connections::expand_env(&url)).is_some_and(|(_, info)| info.name == d.name);
        if st.by.selected.get_untracked() == BY_URL && !same {
            set(&st.url, d.example);
        }
    }
}

/// Switching between the fields and the URL carries the settings over.
fn on_by(st: &State) -> impl Fn(usize) + 'static {
    let st = st.clone();
    move |by: usize| {
        if by == BY_URL {
            let url = st.template().map(|t| settings::build(&t, &st.fields(), true)).unwrap_or_default();
            set(&st.url, &url);
        } else if let Some(f) = settings::split(st.url.value.get_untracked().trim()) {
            st.set_fields(&f);
        }
    }
}

/// The URL that will be saved (password hidden, and left out when it isn't
/// saved), and which driver takes it — or what is wrong with it.
fn check(url: &str, ask_password: bool) -> Status {
    let url = url.trim();
    if url.is_empty() {
        return ("fill in the settings, or type a URL".into(), groups::MUTED);
    }
    let expanded = connections::expand_env(url);
    match ConnUrl::parse(&expanded) {
        Err(e) => (e.to_string(), groups::ERROR),
        Ok(u) => match drivers::for_scheme(&u.scheme) {
            Some(d) => {
                let shown = if ask_password { strip_password(&u.redacted()) } else { u.redacted() };
                let note = if ask_password && u.password.is_some() { " (password asked, not saved)" } else { "" };
                (format!("{shown}  → {}{note}", d.name), groups::SUCCESS)
            },
            None => (format!("no driver takes \"{}:\" URLs", u.scheme), groups::ERROR),
        },
    }
}

/// Save `url` as `name` the way `mode` says.
fn save(mode: &Mode, name: &str, url: &str, kind: ConnType, ask_password: bool) -> std::result::Result<(), String> {
    if name.is_empty() {
        return Err("a connection needs a name".into());
    }
    // A name the config or g:dbs already uses would hide the saved one.
    if let Some(c) = connections::find(name)
        && c.origin != Origin::Saved
    {
        return Err(format!("\"{name}\" is taken by a connection from {}", origin_name(c.origin)));
    }
    let renaming = matches!(mode, Mode::Edit(old) if old != name);
    if (matches!(mode, Mode::New) || renaming) && connections::find(name).is_some() {
        return Err(format!("there is a saved connection named \"{name}\" already"));
    }
    connections::save(name, url, kind, ask_password).map_err(|e| e.to_string())?;
    if let Mode::Edit(old) = mode
        && renaming
    {
        connections::delete(old).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Where a connection comes from, in words.
pub fn origin_name(origin: Origin) -> &'static str {
    match origin {
        Origin::Config => "the config",
        Origin::Global => "g:dbs",
        Origin::Saved => "saved",
        Origin::Env => "$DATABASE_URL",
        Origin::Url => "a URL",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_come_out() {
        assert_eq!(strip_password("pg://al:pw@h/db"), "pg://al@h/db");
        assert_eq!(strip_password("redis://:pw@h:6379"), "redis://h:6379");
        assert_eq!(strip_password("pg://h/db"), "pg://h/db");
    }
}
