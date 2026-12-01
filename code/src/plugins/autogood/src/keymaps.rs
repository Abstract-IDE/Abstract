use wl_nvim::{KeymapOpts, Mode, Result, keymap, vimscript};

use wl_utils::panic::safe_wrap;

pub struct Mapping;

impl Mapping {
    pub fn init() -> Result<()> {
        Self::smart_dd()?;
        Self::visually_codeblock_shift()?;
        Self::move_selected_upndown()?;
        Self::go_back_normal_in_terminal()?;
        Self::ctrl_backspace_delete()?;
        Self::smart_visual_paste()?;
        Self::smart_save_in_insert_mode()?;
        Self::scroll_from_center()?;
        Self::search_within_visual()?;

        Ok(())
    }

    pub fn smart_dd() -> Result<()> {
        let callback = safe_wrap(|()| {
            let _ = smart_dd_run();
        });
        keymap::set_fn(Mode::Normal, "dd", &default_key_opts(), move || callback(()))
    }

    // easier moving of code blocks
    fn visually_codeblock_shift() -> Result<()> {
        keymap::set(Mode::Visual, "<", "<gv", &default_key_opts())?;
        keymap::set(Mode::Visual, ">", ">gv", &default_key_opts())?;
        Ok(())
    }

    // move selected line(s) up/down
    fn move_selected_upndown() -> Result<()> {
        keymap::set(Mode::Visual, "J", ":m '>+1<CR>gv=gv", &default_key_opts())?;
        keymap::set(Mode::Visual, "K", ":m '<-2<CR>gv=gv", &default_key_opts())?;
        Ok(())
    }

    // escape terminal to normal mode
    fn go_back_normal_in_terminal() -> Result<()> {
        keymap::set(Mode::Terminal, "<Esc>", "<c-\\><c-n>", &default_key_opts())?;
        Ok(())
    }

    // Ctrl+Backspace delete (insert + cmdline)
    fn ctrl_backspace_delete() -> Result<()> {
        let map_opts = KeymapOpts::default();
        keymap::set(Mode::CmdLine, "<C-BS>", "<C-w>", &map_opts)?;
        keymap::set(Mode::Insert, "<C-BS>", "<C-w>", &map_opts)?;
        Ok(())
    }

    // paste without overwriting yank
    fn smart_visual_paste() -> Result<()> {
        keymap::set(Mode::Visual, "p", r#"<Cmd>silent! normal! "_dP<CR>"#, &default_key_opts())?;
        Ok(())
    }

    // smart save (insert + normal)
    fn smart_save_in_insert_mode() -> Result<()> {
        let rhs = "<ESC>ma<ESC>:update <CR>`a";
        keymap::set(Mode::Insert, "<C-s>", rhs, &default_key_opts())?;
        keymap::set(Mode::Normal, "<C-s>", rhs, &default_key_opts())?;
        Ok(())
    }

    // scroll from center
    fn scroll_from_center() -> Result<()> {
        keymap::set(Mode::Normal, "<C-d>", "<C-d>zz", &default_key_opts())?;
        keymap::set(Mode::Normal, "<C-u>", "<C-u>zz", &default_key_opts())?;
        Ok(())
    }

    // search within visual selection
    fn search_within_visual() -> Result<()> {
        let opts = KeymapOpts::default();
        keymap::set(Mode::Visual, "/", "<Esc>/\\%V", &opts)?;
        Ok(())
    }
}

fn default_key_opts() -> KeymapOpts {
    KeymapOpts { silent: true, ..KeymapOpts::default() }
}

fn smart_dd_run() -> Result<()> {
    let line: String = vimscript::call("getline", (".",))?;

    if line.trim().is_empty() {
        vimscript::command("normal! \"_dd")?;
    } else {
        vimscript::command("normal! dd")?;
    }

    Ok(())
}
