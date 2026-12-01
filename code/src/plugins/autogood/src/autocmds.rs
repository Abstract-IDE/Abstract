use wl_nvim::{Augroup, Autocmd, Result};

use wl_utils::neovim::types::events::Events;

pub struct AutoCmds {}

impl AutoCmds {
    pub fn new(name: &str) -> Result<Self> {
        let group_id = Augroup::create(name, true)?;

        Self::highlight_on_yank(group_id, Some(150))?;
        Self::open_file_last_position(group_id)?;
        Self::remove_whitespace_on_save(group_id)?;
        Self::clear_last_used_search(group_id)?;
        Self::dont_suspend_with_cz(group_id)?;

        Ok(Self {})
    }

    // WARN: it was supposed to called by callback not the command. this function can be improved
    fn highlight_on_yank(group_id: Augroup, timeout_ms: Option<u16>) -> Result<()> {
        let timeout = timeout_ms.unwrap_or(150);
        let cmd = format!("lua vim.hl.on_yank({{higroup = 'Search', timeout = {}, on_visual = true}})", timeout);

        Self::run([Events::TextYankPost], group_id, "highlight text on yank", cmd)
    }

    fn open_file_last_position(group_id: Augroup) -> Result<()> {
        // Files only (`buftype` empty): terminals and other special buffers have no
        // position worth restoring, and `:normal` fails while in terminal mode.
        Self::run(
            [Events::BufWinEnter],
            group_id,
            "jump to the last position when reopening a file",
            r#"if &buftype ==# '' && line("'\"") > 0 && line("'\"") <= line("$") | exe "normal! g`\"" | endif"#
                .to_string(),
        )
    }

    fn remove_whitespace_on_save(group_id: Augroup) -> Result<()> {
        Self::run([Events::BufWritePre], group_id, "remove whitespaces on save", "%s/\\s\\+$//e".to_string())
    }

    fn _no_autocomment_newline(group_id: Augroup) -> Result<()> {
        Self::run(
            [Events::BufEnter, Events::FileType],
            group_id,
            "don't auto comment new line",
            "setlocal formatoptions-=c formatoptions-=r formatoptions-=o".to_string(),
        )
    }

    fn clear_last_used_search(group_id: Augroup) -> Result<()> {
        Self::run([Events::BufWinEnter], group_id, "clear the last used search pattern", "let @/ = ''".to_string())
    }

    fn dont_suspend_with_cz(group_id: Augroup) -> Result<()> {
        Self::run(
            [Events::BufEnter],
            group_id,
            "map ctrl+z to nothing so that it doesn't suspend terminal",
            "nnoremap <c-z> <nop>".to_string(),
        )
    }

    /// An autocommand on every pattern that runs the Ex command `cmd`.
    fn run<const N: usize>(events: [Events; N], group_id: Augroup, desc: &str, cmd: String) -> Result<()> {
        Autocmd::new(events.iter().map(|e| e.as_ref()))
            .pattern("*")
            .group(group_id)
            .desc(desc)
            .command(&cmd)?;
        Ok(())
    }
}
