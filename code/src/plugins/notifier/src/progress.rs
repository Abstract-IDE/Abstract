//! What the language servers are busy with (indexing, checking), one
//! notification per server for as long as it takes, plain text in the
//! bottom-right corner.

use std::cell::{Cell, RefCell};
use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};

use wl_nvim::lua::{Timer, vim_fn};
use wl_nvim::{Augroup, Autocmd, Value, editor};
use wp_ui::text::{Line, truncate_line};

use crate::history::Key;
use crate::level::Level;
use crate::notifier::{self, Notification, with_state};

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const DONE: &str = "✓";
/// How often the notifications are drawn, however much the servers say.
const TICK_MS: u64 = 100;
/// How long "done" stays.
const DONE_MS: u64 = 1500;
/// Cells of a line at most: the notification keeps still.
const WIDTH: u16 = 60;

/// Something a server is doing.
#[derive(Clone, Debug)]
struct Task {
    client: i64,
    token: String,
    title: String,
    message: String,
    percent: Option<i64>,
    since: Instant,
    done: bool,
    /// It ran long enough to be worth a notification.
    shown: bool,
}

impl Task {
    fn line(&self) -> String {
        let mut line = self.title.clone();
        let mut add = |text: &str| {
            if !text.is_empty() {
                line.push(' ');
                line.push_str(text);
            }
        };
        match self.percent {
            _ if self.done => add(DONE),
            Some(percent) => add(&format!("{percent}%")),
            None => {},
        }
        add(&self.message);
        truncate_line(&Line::raw(line.trim()), WIDTH).text()
    }
}

/// What the servers said.
#[derive(Default)]
struct Tasks(Vec<Task>);

/// What a client's notification says.
#[derive(Debug, PartialEq, Eq)]
struct Shown {
    client: i64,
    lines: Vec<String>,
    /// Nothing is running any more.
    done: bool,
}

/// A progress message's `value`.
#[derive(Clone, Debug, Default)]
struct News {
    kind: String,
    title: String,
    message: Option<String>,
    percent: Option<i64>,
}

impl Tasks {
    fn on_news(&mut self, client: i64, token: String, news: News, now: Instant) {
        let at = self.0.iter().position(|t| t.client == client && t.token == token);
        let one_line = |text: String| text.replace(['\r', '\n'], " ");
        match (news.kind.as_str(), at) {
            // A token used again is a new task.
            ("begin", at) => {
                if let Some(at) = at {
                    self.0.remove(at);
                }
                let (title, message) = (one_line(news.title), one_line(news.message.unwrap_or_default()));
                self.0.push(Task {
                    client,
                    token,
                    title,
                    message,
                    percent: news.percent,
                    since: now,
                    done: false,
                    shown: false,
                });
            },
            ("report", Some(at)) => {
                let task = &mut self.0[at];
                // What isn't said stays.
                task.percent = news.percent.or(task.percent);
                if let Some(message) = news.message {
                    task.message = one_line(message);
                }
            },
            ("end", Some(at)) => {
                self.0[at].done = true;
                self.0[at].message = one_line(news.message.unwrap_or_default());
            },
            _ => {},
        }
    }

    /// What to show of each client: the tasks that ran for `delay`, those
    /// that ended too until none runs. Then they are forgotten.
    fn show(&mut self, now: Instant, delay: Duration) -> Vec<Shown> {
        for task in &mut self.0 {
            task.shown |= !task.done && now.duration_since(task.since) >= delay;
        }
        self.0.retain(|t| t.shown || !t.done);
        let mut clients: Vec<i64> = self.0.iter().map(|t| t.client).collect();
        clients.sort_unstable();
        clients.dedup();
        let mut shown = Vec::new();
        for client in clients {
            let of = || self.0.iter().filter(|t| t.client == client);
            let done = of().all(|t| t.done);
            let lines: Vec<String> = of().filter(|t| t.shown).map(Task::line).collect();
            if !lines.is_empty() {
                shown.push(Shown { client, lines, done });
            }
            if done {
                self.0.retain(|t| t.client != client);
            }
        }
        shown
    }

    /// Clients that are gone finish nothing.
    fn end_gone(&mut self, alive: impl Fn(i64) -> bool) {
        for task in self.0.iter_mut().filter(|t| !t.done && !alive(t.client)) {
            task.done = true;
        }
    }
}

thread_local! {
    static TASKS: RefCell<Tasks> = RefCell::default();
    /// Runs while there are tasks. `ManuallyDrop`: Lua is gone at thread
    /// exit.
    static TIMER: ManuallyDrop<RefCell<Option<Timer>>> = const { ManuallyDrop::new(RefCell::new(None)) };
    static FRAME: Cell<usize> = const { Cell::new(0) };
    /// The clients whose notification is up: dismissed, it stays away until
    /// they are done.
    static UP: RefCell<Vec<i64>> = const { RefCell::new(Vec::new()) };
}

/// Listen to the language servers (again: with the config there is now).
pub(crate) fn setup() -> wp_ui::Result<()> {
    let group = Augroup::create("AbstractNotifierProgress", true)?;
    if with_state(|s| s.config.lsp_progress).unwrap_or(false) {
        Autocmd::new(["LspProgress"]).group(group).create(|args| on_event(&args.data))?;
    }
    Ok(())
}

/// `data`: `{ client_id, params = { token, value } }`.
fn on_event(data: &Value) {
    let Some(data) = data.as_dict() else { return };
    let (Some(client), Some(params)) = (data.get_as::<i64>("client_id"), data.get("params").and_then(Value::as_dict))
    else {
        return;
    };
    // Other values are results sent in parts.
    let Some(value) = params.get("value").and_then(Value::as_dict) else { return };
    let token = match params.get("token") {
        Some(Value::String(s)) => s.clone(),
        Some(token) => token.as_int().map(|n| format!("#{n}")).unwrap_or_default(),
        None => return,
    };
    let text = |key: &str| value.get(key).and_then(Value::as_str).map(String::from);
    let percent = value
        .get("percentage")
        .and_then(|v| v.as_int().or_else(|| Some(v.clone().into::<f64>().ok()? as i64)));
    let news = News {
        kind: text("kind").unwrap_or_default(),
        title: text("title").unwrap_or_default(),
        message: text("message"),
        percent,
    };
    TASKS.with_borrow_mut(|t| t.on_news(client, token, news, Instant::now()));
    // Drawn by the timer: servers say more than can be read.
    let idle = TIMER.with(|t| t.borrow().is_none());
    if idle && !TASKS.with_borrow(|t| t.0.is_empty()) {
        let timer = Timer::interval(TICK_MS, tick).ok();
        TIMER.with(|t| *t.borrow_mut() = timer);
    }
}

/// A client's name; `None` when it is gone.
fn client_name(id: i64) -> Option<String> {
    let client: Option<mlua::Table> = vim_fn("lsp.get_client_by_id").ok()?.call(id).ok()?;
    client?.get("name").ok()
}

fn tick() {
    if editor::exiting() {
        return stop();
    }
    let delay = with_state(|s| s.config.lsp_progress_delay_ms).unwrap_or(0);
    let shown = TASKS.with_borrow_mut(|t| {
        t.end_gone(|client| client_name(client).is_some());
        t.show(Instant::now(), Duration::from_millis(delay))
    });
    let frame = FRAME.with(|f| f.replace(f.get() + 1));
    for server in shown {
        // A failure to draw (a text lock) is made good by the next tick.
        let _ = draw(server, SPINNER[frame % SPINNER.len()]);
    }
    if TASKS.with_borrow(|t| t.0.is_empty()) {
        stop();
    }
}

fn stop() {
    let timer = TIMER.with(|t| t.borrow_mut().take());
    drop(timer);
}

fn draw(server: Shown, spinner: &str) -> wp_ui::Result<()> {
    let client = server.client;
    let key = Key::Str(format!("lsp progress: {client}"));
    let was_up = UP.with_borrow(|up| up.contains(&client));
    if server.done {
        UP.with_borrow_mut(|up| up.retain(|c| *c != client));
    }
    if was_up && !notifier::is_showing(&key) {
        return Ok(());
    }
    let name = client_name(client).unwrap_or_else(|| "Language server".into());
    let icon = if server.done { DONE } else { spinner };
    notifier::notify(Notification {
        msg: format!("{}\n{icon} {name}", server.lines.join("\n")),
        level: Level::Info,
        plain: true,
        sticky: !server.done,
        timeout_ms: Some(DONE_MS),
        id: Some(key),
        no_history: true,
        ..Default::default()
    })?;
    if !server.done && !was_up {
        UP.with_borrow_mut(|up| up.push(client));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DELAY: Duration = Duration::from_millis(300);

    fn news(kind: &str, title: &str, message: Option<&str>, percent: Option<i64>) -> News {
        News { kind: kind.into(), title: title.into(), message: message.map(Into::into), percent }
    }

    fn lines(shown: &[Shown]) -> Vec<(i64, String, bool)> {
        shown.iter().map(|s| (s.client, s.lines.join("|"), s.done)).collect()
    }

    #[test]
    fn a_task_is_shown_while_it_runs_and_when_it_ends() {
        let mut tasks = Tasks::default();
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        tasks.on_news(1, "a".into(), news("begin", "Indexing", None, Some(0)), at(0));
        assert_eq!(tasks.show(at(100), DELAY), []);
        tasks.on_news(1, "a".into(), news("report", "Indexing", Some("3/10\n(core)"), Some(30)), at(200));
        assert_eq!(lines(&tasks.show(at(300), DELAY)), [(1, "Indexing 30% 3/10 (core)".into(), false)]);
        // A report without them keeps the percentage and the message.
        tasks.on_news(1, "a".into(), news("report", "Indexing", None, None), at(310));
        tasks.on_news(1, "b".into(), news("begin", "Checking", None, None), at(310));
        tasks.on_news(1, "a".into(), news("end", "Indexing", None, None), at(400));
        assert_eq!(lines(&tasks.show(at(450), DELAY)), [(1, "Indexing ✓".into(), false)]);
        assert_eq!(lines(&tasks.show(at(700), DELAY)), [(1, "Indexing ✓|Checking".into(), false)]);
        tasks.on_news(1, "b".into(), news("end", "Checking", Some("2 errors"), None), at(800));
        assert_eq!(lines(&tasks.show(at(800), DELAY)), [(1, "Indexing ✓|Checking ✓ 2 errors".into(), true)]);
        assert!(tasks.0.is_empty());
    }

    #[test]
    fn what_ends_at_once_is_not_shown() {
        let mut tasks = Tasks::default();
        let now = Instant::now();
        tasks.on_news(1, "a".into(), news("begin", "Diagnosing", None, None), now);
        tasks.on_news(1, "a".into(), news("end", "Diagnosing", None, None), now);
        // Late to be drawn, but it wasn't long.
        assert_eq!(tasks.show(now + DELAY * 2, DELAY), []);
        assert!(tasks.0.is_empty());
    }

    #[test]
    fn servers_have_their_own_and_gone_ones_end() {
        let mut tasks = Tasks::default();
        let now = Instant::now();
        for client in [2, 1] {
            tasks.on_news(client, "a".into(), news("begin", "Load", None, None), now);
        }
        // Not begun: not known.
        tasks.on_news(3, "x".into(), news("report", "", None, None), now);
        let later = now + DELAY;
        assert_eq!(lines(&tasks.show(later, DELAY)), [(1, "Load".into(), false), (2, "Load".into(), false)]);
        tasks.end_gone(|client| client == 2);
        assert_eq!(lines(&tasks.show(later, DELAY)), [(1, "Load ✓".into(), true), (2, "Load".into(), false)]);
    }

    #[test]
    fn a_line_is_cut() {
        let mut tasks = Tasks::default();
        let now = Instant::now();
        tasks.on_news(1, "a".into(), news("begin", "Load", Some(&"x".repeat(200)), None), now);
        assert!(wp_ui::text::display_width(&tasks.show(now, Duration::ZERO)[0].lines[0]) <= WIDTH);
    }
}
