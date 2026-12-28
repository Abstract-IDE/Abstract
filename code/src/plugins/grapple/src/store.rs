//! The tags, in Abstract's shared SQLite database. Read again for every
//! change: another Neovim may have made one.

use std::sync::OnceLock;

use wl_db::{Connection, Db, params};

use crate::scope::Place;
use crate::tags::Tag;

/// Append only: see [`Db::migrate`].
const MIGRATIONS: &[&str] = &["
    CREATE TABLE grapple_tags (
        root     TEXT NOT NULL,
        branch   TEXT NOT NULL,
        position INTEGER NOT NULL,
        path     TEXT NOT NULL,
        row      INTEGER NOT NULL,
        col      INTEGER NOT NULL,
        PRIMARY KEY (root, branch, path)
    ) STRICT, WITHOUT ROWID;
"];

fn db() -> wl_db::Result<&'static Db> {
    static READY: OnceLock<()> = OnceLock::new();
    let db = wl_db::global()?;
    if READY.get().is_none() {
        db.migrate("grapple", MIGRATIONS)?;
        let _ = READY.set(());
    }
    Ok(db)
}

fn read(c: &Connection, place: &Place) -> wl_db::rusqlite::Result<Vec<Tag>> {
    c.prepare_cached("SELECT path, row, col FROM grapple_tags WHERE root = ?1 AND branch = ?2 ORDER BY position")?
        .query_map([&place.root, &place.branch], |r| {
            Ok(Tag { path: r.get(0)?, cursor: (r.get::<_, i64>(1)? as usize, r.get::<_, i64>(2)? as usize) })
        })?
        .collect()
}

pub fn load(place: &Place) -> wl_db::Result<Vec<Tag>> {
    db()?.with(|c| read(c, place))
}

/// Change the tags of `place`; what `f` returns, and the tags after it.
pub fn update<T>(place: &Place, f: impl FnOnce(&mut Vec<Tag>) -> T) -> wl_db::Result<(T, Vec<Tag>)> {
    update_in(db()?, place, f)
}

fn update_in<T>(db: &Db, place: &Place, f: impl FnOnce(&mut Vec<Tag>) -> T) -> wl_db::Result<(T, Vec<Tag>)> {
    db.transaction(|tx| {
        let before = read(tx, place)?;
        let mut tags = before.clone();
        let out = f(&mut tags);
        if tags != before {
            tx.execute("DELETE FROM grapple_tags WHERE root = ?1 AND branch = ?2", [&place.root, &place.branch])?;
            let mut insert = tx.prepare_cached("INSERT INTO grapple_tags VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?;
            for (i, t) in tags.iter().enumerate() {
                let (row, col) = (t.cursor.0 as i64, t.cursor.1 as i64);
                insert.execute(params![place.root, place.branch, i as i64, t.path, row, col])?;
            }
        }
        Ok::<_, wl_db::rusqlite::Error>((out, tags))
    })
}

/// Everywhere there are tags, and how many.
pub fn places() -> wl_db::Result<Vec<(Place, usize)>> {
    db()?.with(places_in)
}

fn places_in(c: &Connection) -> wl_db::rusqlite::Result<Vec<(Place, usize)>> {
    c.prepare("SELECT root, branch, count(*) FROM grapple_tags GROUP BY root, branch ORDER BY root, branch")?
        .query_map([], |r| Ok((Place { root: r.get(0)?, branch: r.get(1)? }, r.get::<_, i64>(2)? as usize)))?
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tags::toggle;

    #[test]
    fn each_place_has_its_own_in_order() {
        let db = Db::open_in_memory().unwrap();
        db.migrate("grapple", MIGRATIONS).unwrap();
        let main = Place { root: "/r".into(), branch: String::new() };
        let dev = Place { branch: "dev".into(), ..main.clone() };
        for path in ["b", "a", "c"] {
            assert!(update_in(&db, &main, |t| toggle(t, path, (3, 1))).unwrap().0);
        }
        update_in(&db, &dev, |t| toggle(t, "a", (1, 0))).unwrap();
        update_in(&db, &main, |t| t.swap(0, 1)).unwrap();
        let tags = db.with(|c| read(c, &main)).unwrap();
        assert_eq!(tags.iter().map(|t| t.path.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
        assert_eq!(tags[0].cursor, (3, 1));
        assert_eq!(db.with(places_in).unwrap(), [(main.clone(), 3), (dev, 1)]);
        update_in(&db, &main, Vec::clear).unwrap();
        assert_eq!(db.with(places_in).unwrap().len(), 1);
    }
}
