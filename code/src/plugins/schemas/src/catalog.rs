//! The catalog: reading it, and choosing from it. No Neovim here.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A schema, and the files it describes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schema {
    pub name: String,
    pub url: String,
    /// Globs; one starting with `!` leaves files out. Empty for a schema that
    /// is only used by files that name it (`"$schema"`).
    #[serde(rename = "fileMatch", default, skip_serializing_if = "Vec::is_empty")]
    pub file_match: Vec<String>,
}

/// SchemaStore's `catalog.json`, or what [`write`] made of it. `None` when it
/// isn't one; an entry that can't be read is left out.
pub fn read(json: &str) -> Option<Vec<Schema>> {
    let mut catalog: Value = serde_json::from_str(json).ok()?;
    let Value::Array(entries) = catalog.get_mut("schemas")?.take() else { return None };
    let schemas: Vec<Schema> = entries.into_iter().filter_map(|e| serde_json::from_value(e).ok()).collect();
    (!schemas.is_empty()).then_some(schemas)
}

/// The catalog with only what is used of it: less than half its size.
pub fn write(schemas: &[Schema]) -> String {
    serde_json::json!({ "schemas": schemas }).to_string()
}

/// What to take of the catalog, and to add to it.
#[derive(Clone, Copy)]
pub struct Choice<'a> {
    /// Names; empty: all.
    pub select: &'a [String],
    pub ignore: &'a [String],
    pub extra: &'a [Schema],
}

/// The schemas chosen, and the names that mean nothing here.
pub fn choose(mut schemas: Vec<Schema>, choice: Choice) -> (Vec<Schema>, Vec<String>) {
    let has = |schemas: &[Schema], name: &str| schemas.iter().any(|s| s.name == name);
    let mut unknown: Vec<String> =
        choice.select.iter().chain(choice.ignore).filter(|name| !has(&schemas, name)).cloned().collect();
    if !choice.select.is_empty() {
        schemas.retain(|s| choice.select.contains(&s.name) || has(choice.extra, &s.name));
    }
    schemas.retain(|s| !choice.ignore.contains(&s.name));
    for extra in choice.extra {
        match schemas.iter_mut().find(|s| s.name == extra.name) {
            // One of the catalog's: what is given goes over it.
            Some(schema) => {
                if !extra.url.is_empty() {
                    schema.url = extra.url.clone();
                }
                if !extra.file_match.is_empty() {
                    schema.file_match = extra.file_match.clone();
                }
            },
            None if extra.url.is_empty() => unknown.push(extra.name.clone()),
            None => schemas.push(extra.clone()),
        }
    }
    (schemas, unknown)
}

/// Each URL with all of its files: `yamlls` has them by URL, and several
/// schemas may share one.
pub fn by_url(schemas: Vec<Schema>) -> Vec<(String, Vec<String>)> {
    let mut index = std::collections::HashMap::new();
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for schema in schemas.into_iter().filter(|s| !s.file_match.is_empty()) {
        match index.get(&schema.url) {
            Some(&at) => {
                let (_, files): &mut (String, Vec<String>) = &mut out[at];
                files.extend(schema.file_match);
            },
            None => {
                index.insert(schema.url.clone(), out.len());
                out.push((schema.url, schema.file_match));
            },
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema(name: &str, url: &str, files: &[&str]) -> Schema {
        Schema { name: name.into(), url: url.into(), file_match: files.iter().map(|f| f.to_string()).collect() }
    }

    fn names(schemas: &[Schema]) -> Vec<&str> {
        schemas.iter().map(|s| s.name.as_str()).collect()
    }

    fn list(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn a_catalog_is_read_and_written() {
        let json = r#"{"$schema":"x","version":1,"schemas":[
            {"name":"a","description":"An a","url":"u/a","fileMatch":["a.json","!b/a.json"],"versions":{"1":"u/a1"}},
            {"name":"no url"}, 7,
            {"name":"b","url":"u/b"}]}"#;
        let schemas = read(json).unwrap();
        assert_eq!(schemas, [schema("a", "u/a", &["a.json", "!b/a.json"]), schema("b", "u/b", &[])]);
        assert_eq!(read(&write(&schemas)).unwrap(), schemas);
    }

    #[test]
    fn what_is_no_catalog_is_not_read() {
        for json in ["", "<html>", "[]", "{}", r#"{"schemas":[]}"#, r#"{"schemas":{}}"#, r#"{"schemas":[{"name":"a""#] {
            assert_eq!(read(json), None, "{json}");
        }
    }

    #[test]
    fn schemas_are_chosen_by_name() {
        let all = || vec![schema("a", "u/a", &["a"]), schema("b", "u/b", &["b"]), schema("c", "u/c", &["c"])];
        let choose = |select: &[&str], ignore: &[&str], extra: &[Schema]| {
            super::choose(all(), Choice { select: &list(select), ignore: &list(ignore), extra })
        };
        assert_eq!(choose(&[], &[], &[]), (all(), vec![]));
        assert_eq!(names(&choose(&["c", "a"], &["a"], &[]).0), ["c"]);
        assert_eq!(choose(&["a", "x"], &["y"], &[]).1, ["x", "y"]);
        // Added; chosen or not.
        let mine = [schema("mine", "file:///m", &["m"])];
        assert_eq!(names(&choose(&["a"], &[], &mine).0), ["a", "mine"]);
        // Over the catalog's own, which it keeps when others are selected.
        let (chosen, unknown) = choose(&["a"], &[], &[schema("b", "file:///b", &[]), schema("c", "", &["d"])]);
        assert_eq!(chosen[1..], [schema("b", "file:///b", &["b"]), schema("c", "u/c", &["d"])]);
        assert!(unknown.is_empty());
        assert_eq!(choose(&[], &[], &[schema("x", "", &["x"])]).1, ["x"]);
    }

    #[test]
    fn a_url_has_the_files_of_all_its_schemas() {
        let schemas = vec![schema("j", "u", &["p.json"]), schema("n", "v", &[]), schema("y", "u", &["p.yaml"])];
        assert_eq!(by_url(schemas), [("u".to_string(), list(&["p.json", "p.yaml"]))]);
    }

    #[test]
    fn the_built_in_one_is_a_catalog() {
        let schemas = read(crate::store::BUILT_IN).unwrap();
        assert!(schemas.len() > 1000);
        let package = schemas.iter().find(|s| s.name == "package.json").unwrap();
        assert_eq!(package.file_match, ["package.json"]);
    }
}
