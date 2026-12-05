//! Fields inferred from sampled documents (the sidebar's Fields folder,
//! `sampleFields()` and completion).

use mongodb::bson::{Bson, Document};

use crate::drivers::mongodb::convert::type_name;

/// How deep nested documents are followed (`a.b.c`).
const MAX_DEPTH: usize = 3;
/// The most fields one inference keeps.
pub(crate) const MAX_FIELDS: usize = 500;

/// One field seen in the sample.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Field {
    /// Dotted path (`address.city`).
    pub path: String,
    /// The `$type` names seen, in first-seen order.
    pub types: Vec<&'static str>,
    /// In how many sampled documents it appeared.
    pub count: usize,
}

/// The fields of `docs`, in first-seen order (`_id` first), nested
/// documents (and documents in arrays) as dotted paths.
pub(crate) fn infer(docs: &[Document]) -> Vec<Field> {
    let mut fields: Vec<Field> = Vec::new();
    for d in docs {
        let mut seen: Vec<String> = Vec::new();
        walk(d, "", 1, &mut fields, &mut seen);
    }
    if let Some(i) = fields.iter().position(|f| f.path == "_id") {
        let id = fields.remove(i);
        fields.insert(0, id);
    }
    fields
}

fn walk(d: &Document, prefix: &str, depth: usize, fields: &mut Vec<Field>, seen: &mut Vec<String>) {
    for (k, v) in d {
        let path = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
        note(&path, type_name(v), fields, seen);
        if depth >= MAX_DEPTH {
            continue;
        }
        match v {
            Bson::Document(sub) => walk(sub, &path, depth + 1, fields, seen),
            Bson::Array(items) => {
                for item in items {
                    if let Bson::Document(sub) = item {
                        walk(sub, &path, depth + 1, fields, seen);
                    }
                }
            },
            _ => {},
        }
    }
}

fn note(path: &str, ty: &'static str, fields: &mut Vec<Field>, seen: &mut Vec<String>) {
    let first_in_doc = !seen.iter().any(|s| s == path);
    if first_in_doc {
        seen.push(path.to_owned());
    }
    let len = fields.len();
    match fields.iter_mut().find(|f| f.path == path) {
        Some(f) => {
            if !f.types.contains(&ty) {
                f.types.push(ty);
            }
            if first_in_doc {
                f.count += 1;
            }
        },
        None if len < MAX_FIELDS => {
            fields.push(Field { path: path.to_owned(), types: vec![ty], count: 1 });
        },
        None => {},
    }
}

#[cfg(test)]
mod tests {
    use mongodb::bson::doc;

    use super::*;

    #[test]
    fn nested_and_mixed() {
        let docs = [
            doc! {"name": "a", "_id": 1, "addr": {"city": "x"}, "tags": [{"k": 1}, {"k": "v"}]},
            doc! {"_id": 2, "name": 3},
        ];
        let f = infer(&docs);
        let paths: Vec<_> = f.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["_id", "name", "addr", "addr.city", "tags", "tags.k"]);
        assert_eq!(f[1].types, ["string", "int"]);
        assert_eq!(f[1].count, 2);
        assert_eq!(f[5].types, ["int", "string"]);
        assert_eq!(f[5].count, 1);
    }
}
