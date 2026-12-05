//! Conduit (src/plugins/conduit): databases, key-value stores and message
//! brokers, in place of vim-dadbod, vim-dadbod-ui and vim-dadbod-completion.
//! Its defaults are Abstract's; connections come from `g:dbs`, `:Conduit
//! add` and `$DATABASE_URL`.

pub fn setup() {
    wp_conduit::setup(wp_conduit::Config {
        // How much of the editor shows through behind the manager (percent),
        // as behind Seek and the terminal.
        backdrop: Some(wp_ui::widget::Backdrop { blend: 25 }),
        ..Default::default()
    });
}
