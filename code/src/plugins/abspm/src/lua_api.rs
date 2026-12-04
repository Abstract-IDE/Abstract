//! `require("abspm")`, for Lua: the runtime API of [`crate::api`].

use mlua::Table;

use crate::api::{is_loaded, load, plugins, stats};

/// `require("abspm")`: `load`, `loaded`, `stats`, `plugins`.
pub(crate) fn register() -> mlua::Result<()> {
    let lua = wl_nvim::lua::lua();
    let m = lua.create_table()?;
    m.set("load", lua.create_function(|_, name: String| load(&name).map_err(mlua::Error::runtime))?)?;
    m.set("loaded", lua.create_function(|_, name: String| Ok(is_loaded(&name)))?)?;
    m.set(
        "stats",
        lua.create_function(|lua, ()| {
            let st = stats();
            let t = lua.create_table()?;
            t.set("count", st.count)?;
            t.set("loaded", st.loaded)?;
            t.set("startuptime", st.startup.as_secs_f64() * 1000.0)?;
            Ok(t)
        })?,
    )?;
    m.set(
        "plugins",
        lua.create_function(|lua, ()| {
            let list = lua.create_table()?;
            for (i, p) in plugins().into_iter().enumerate() {
                let t = lua.create_table()?;
                t.set("name", p.name)?;
                t.set("dir", p.dir.display().to_string())?;
                t.set("lazy", p.lazy)?;
                t.set("installed", p.installed)?;
                t.set("loaded", p.loaded)?;
                t.set("reason", p.reason.map(|r| r.to_string()))?;
                t.set("time", p.time.as_secs_f64() * 1000.0)?;
                list.set(i + 1, t)?;
            }
            Ok(list)
        })?,
    )?;
    let package: Table = lua.globals().get("package")?;
    let loaded: Table = package.get("loaded")?;
    loaded.set("abspm", m)
}
