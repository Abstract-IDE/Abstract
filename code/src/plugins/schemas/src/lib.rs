//! Which schema describes which JSON or YAML file (`package.json`,
//! `tsconfig.json`, GitHub's workflows…), for the language servers: the
//! catalog of <https://www.schemastore.org>. A copy is built in; a newer one
//! is downloaded now and then.
//!
//! - `:AbstractSchemas [info | update]`
//! - `require("schemas")`: `.json()` and `.yaml()`, for the settings of
//!   `jsonls` and `yamlls`; `.update()`, `.setup({ .. })`
//! - [`setup`] with a [`Config`], [`schemas`], [`update`]

mod catalog;
mod config;
mod setup;
mod store;

pub use catalog::Schema;
pub use config::Config;
pub use setup::{config, setup};
pub use store::{schemas, update};
