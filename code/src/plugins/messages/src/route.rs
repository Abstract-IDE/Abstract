//! Where a message goes, and which are shown together (no Neovim).

/// Messages shown together: those of one tick that are alike.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Class {
    Info,
    Warning,
    Error,
    /// `:!cmd`: the command, what it prints, and how it ended.
    Shell,
    /// One that is shown again with news (`:h progress-message`), by its id.
    Progress(String),
}

/// What to do with a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    Notify(Class),
    /// Beside the match.
    SearchCount,
    /// Neovim's own message UI shows it: it belongs to a prompt, or to the
    /// command line.
    Neovim,
    Drop,
}

/// `kind`: `:h ui-messages`. `at_prompt`: Neovim is asking something.
pub fn route(kind: &str, id: Option<&str>, at_prompt: bool, skip: &[String]) -> Route {
    if skip.iter().any(|s| s == kind) {
        return Route::Drop;
    }
    match kind {
        "search_count" => Route::SearchCount,
        "confirm" | "wildlist" | "search_cmd" | "empty" => Route::Neovim,
        _ if at_prompt => Route::Neovim,
        "emsg" | "echoerr" | "lua_error" | "rpc_error" => Route::Notify(Class::Error),
        "wmsg" => Route::Notify(Class::Warning),
        "shell_cmd" | "shell_out" | "shell_err" | "shell_ret" => Route::Notify(Class::Shell),
        _ => Route::Notify(match id {
            Some(id) => Class::Progress(id.to_string()),
            None => Class::Info,
        }),
    }
}

/// A message's text, and how it goes with the one before it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Text {
    pub text: String,
    /// On the same line (`:echon`).
    pub append: bool,
    /// In its place.
    pub replace: bool,
}

/// The messages as one text.
pub fn join<'a>(messages: impl IntoIterator<Item = &'a Text>) -> String {
    let mut all = String::new();
    let mut last = 0;
    for m in messages {
        if m.replace {
            all.truncate(last);
        }
        if m.append {
            all.push_str(&m.text);
        } else {
            if !all.is_empty() && !all.ends_with('\n') {
                all.push('\n');
            }
            last = all.len();
            all.push_str(&m.text);
        }
    }
    clean(&all)
}

/// The text as a terminal shows it: after a carriage return, a line is
/// written again. No blank lines around it.
fn clean(text: &str) -> String {
    let lines: Vec<&str> = text
        .split('\n')
        .map(|line| line.trim_end_matches('\r').rsplit('\r').next().unwrap_or_default().trim_end())
        .collect();
    let blank = |l: &&&str| l.is_empty();
    let start = lines.iter().take_while(blank).count();
    let end = lines.iter().rev().take_while(blank).count();
    lines.get(start..lines.len() - end).unwrap_or_default().join("\n")
}

/// What the command line is used for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prompt {
    Command,
    Lua,
    Shell,
    Help,
    SearchDown,
    SearchUp,
    Expression,
}

/// What is typed after `first` (`:`, `/`, …), and how much of it only says
/// what it is for (bytes).
pub fn prompt(first: &str, typed: &str) -> Option<(Prompt, usize)> {
    Some(match first {
        ":" => {
            let blank = typed.len() - typed.trim_start().len();
            let command = &typed[blank..];
            let word =
                |w: &str| command.strip_prefix(w).is_some_and(|r| r.starts_with(' ')).then_some(blank + w.len() + 1);
            if let Some(len) = word("lua").or_else(|| word("lua=")) {
                (Prompt::Lua, len)
            } else if command.starts_with('=') {
                (Prompt::Lua, blank + 1)
            } else if command.starts_with('!') {
                (Prompt::Shell, blank + 1)
            } else if let Some(len) = word("h").or_else(|| word("help")) {
                (Prompt::Help, len)
            } else {
                (Prompt::Command, 0)
            }
        },
        "/" => (Prompt::SearchDown, 0),
        "?" => (Prompt::SearchUp, 0),
        "=" => (Prompt::Expression, 0),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Text {
        Text { text: text.into(), ..Default::default() }
    }

    #[test]
    fn kinds_have_their_place() {
        let to = |kind: &str| route(kind, None, false, &["completion".into()]);
        assert_eq!(to("emsg"), Route::Notify(Class::Error));
        assert_eq!(to("wmsg"), Route::Notify(Class::Warning));
        assert_eq!(to("shell_ret"), Route::Notify(Class::Shell));
        assert_eq!(to("confirm"), Route::Neovim);
        assert_eq!(to("search_count"), Route::SearchCount);
        assert_eq!(to("completion"), Route::Drop);
        // One Neovim adds later is like any other.
        assert_eq!(to("new_kind"), Route::Notify(Class::Info));
        assert_eq!(route("progress", Some("x"), false, &[]), Route::Notify(Class::Progress("x".into())));
    }

    #[test]
    fn a_prompt_keeps_what_belongs_to_it() {
        assert_eq!(route("emsg", None, true, &[]), Route::Neovim);
        assert_eq!(route("search_count", None, true, &[]), Route::SearchCount);
    }

    #[test]
    fn messages_join() {
        let append = Text { append: true, ..text("b") };
        let replace = Text { replace: true, ..text("d") };
        assert_eq!(join([&text("a"), &append, &text("c"), &replace]), "ab\nd");
        assert_eq!(join([&text("\na\n"), &text("b\n")]), "a\nb");
        assert_eq!(join([]), "");
    }

    #[test]
    fn news_take_the_place_of_the_old() {
        let news = |t: &str| Text { replace: true, ..text(t) };
        assert_eq!(join([&news("\"f\" "), &news("\"f\" 2L, 4B written")]), "\"f\" 2L, 4B written");
    }

    #[test]
    fn carriage_returns() {
        assert_eq!(join([&text("10%\r20%\r30%\r\ndone  ")]), "30%\ndone");
    }

    #[test]
    fn prompts() {
        assert_eq!(prompt(":", "lua x"), Some((Prompt::Lua, 4)));
        assert_eq!(prompt(":", "lua"), Some((Prompt::Command, 0)));
        assert_eq!(prompt(":", "= x"), Some((Prompt::Lua, 1)));
        assert_eq!(prompt(":", " !ls"), Some((Prompt::Shell, 2)));
        assert_eq!(prompt(":", "help x"), Some((Prompt::Help, 5)));
        assert_eq!(prompt(":", "helptags x"), Some((Prompt::Command, 0)));
        assert_eq!(prompt("?", "x"), Some((Prompt::SearchUp, 0)));
        assert_eq!(prompt("@", "x"), None);
    }
}
