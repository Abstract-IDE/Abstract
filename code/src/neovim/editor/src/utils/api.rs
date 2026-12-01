use wl_nvim::{IntoValue, option};

/// Set an option value
pub fn set_opt(name: &str, value: impl IntoValue) -> wl_nvim::Result<()> {
    option::set(name, value)
}

/// Build a `listchars` option value
pub fn listchars(pairs: &[(&str, &str)]) -> String {
    pairs.iter().map(|(k, v)| format!("{k}:{v}")).collect::<Vec<_>>().join(",")
}

/// Append to a comma-separated string option
pub fn append_opt(name: &str, suffix: &str) -> wl_nvim::Result<()> {
    let current: String = option::get(name)?;
    let new = if current.is_empty() { suffix.to_string() } else { format!("{current},{suffix}") };
    option::set(name, new)
}
