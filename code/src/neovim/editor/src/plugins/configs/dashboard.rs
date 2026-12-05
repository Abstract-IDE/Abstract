//! Abstract's start screen (src/plugins/dashboard): what its menu offers and
//! the startup stats under it.

use std::rc::Rc;

use wp_dashboard::{Action, Config, Item, footer};
use wp_seek::Mode as Seek;

fn seek(mode: Seek) -> Action {
    Action::run(move || wp_seek::open(Some(mode), None, None))
}

pub fn setup() {
    wp_dashboard::setup(Config {
        items: vec![
            Item::new("\u{f0f6}", "New File", "n", Action::command("ene | startinsert")),
            Item::new("\u{f0c5}", "Recent Files", "r", seek(Seek::Recent)),
            Item::new("\u{e348}", "Sessions", "s", Action::command("SessionManager load_session")),
            Item::new("\u{f002}", "Find File", "f", seek(Seek::Files)),
            Item::new("\u{f022}", "Find Text", "g", seek(Seek::Grep)),
            Item::new("\u{f04b2}", "Plugins", "L", Action::command("Abspm")),
            Item::new("\u{f426}", "Quit", "q", Action::command("qa")),
        ],
        // Read when the dashboard draws: abspm's startup time is final by then.
        footer: Rc::new(|| {
            let stats = wp_abspm::stats();
            vec![footer::startup(stats.loaded, stats.count, stats.startup), footer::info()]
        }),
        ..Default::default()
    });
}
