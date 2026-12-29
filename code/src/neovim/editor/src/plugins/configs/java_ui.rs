//! What nvim-java's windows need of nui.nvim (`java_ui.lua`), for its
//! `require("nui.popup")` and such. Read when it first asks.

use mlua::{Table, Value};

const LUA: &str = include_str!("java_ui.lua");
const MODULES: [&str; 4] = ["nui.popup", "nui.menu", "nui.layout", "nui.utils.autocmd"];

pub fn setup() -> mlua::Result<()> {
    let l = wl_nvim::lua::lua();
    let preload: Table = l.globals().get::<Table>("package")?.get("preload")?;
    for module in MODULES {
        preload.set(
            module,
            l.create_function(move |l, ()| {
                let modules: Table = l.load(LUA).set_name("=abstract/java_ui.lua").eval()?;
                let loaded: Table = l.globals().get::<Table>("package")?.get("loaded")?;
                for other in MODULES {
                    loaded.set(other, modules.get::<Value>(other)?)?;
                }
                modules.get::<Value>(module)
            })?,
        )?;
    }
    Ok(())
}
