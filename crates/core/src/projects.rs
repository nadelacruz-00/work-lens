//! Projects: the names reports and rules attribute work to.
//!
//! [`create`] is the one way to add a project (the Privacy view's rules
//! editor and the Report Studio both go through it); [`list`] is what a
//! picker offers (archived projects left out, by name) and [`all`] what a
//! report needs to name every project an item may point at (archived
//! included, by id).

use crate::eod::model::Project;
use crate::store::{Store, StoreError};

/// The longest project name, in characters.
pub const MAX_NAME_CHARS: usize = 80;

#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    /// The name is empty or too long; the message is the inline copy.
    #[error("{0}")]
    Invalid(&'static str),
    /// A project of that name (ignoring case) exists; its id.
    #[error("a project of that name exists")]
    Duplicate(i64),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<rusqlite::Error> for ProjectError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Store(e.into())
    }
}

fn read(store: &Store, sql: &str) -> Result<Vec<Project>, StoreError> {
    let mut stmt = store.conn().prepare(sql)?;
    let rows = stmt.query_map([], |r| {
        Ok(Project {
            id: r.get(0)?,
            name: r.get(1)?,
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// The projects a picker offers: not archived, by name (ignoring case),
/// then id.
pub fn list(store: &Store) -> Result<Vec<Project>, StoreError> {
    let mut out = read(
        store,
        "SELECT id, name FROM projects WHERE archived = 0 ORDER BY id",
    )?;
    out.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.id.cmp(&b.id))
    });
    Ok(out)
}

/// Every project, archived ones included, by id (a report names every
/// project an item points at).
pub fn all(store: &Store) -> Result<Vec<Project>, StoreError> {
    read(store, "SELECT id, name FROM projects ORDER BY id")
}

/// Stores a project named `name` (trimmed, 1..=80 characters) and returns
/// its id. A project of the same name in any case, archived or not, is
/// [`ProjectError::Duplicate`] with its id.
pub fn create(store: &Store, name: &str) -> Result<i64, ProjectError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(ProjectError::Invalid("Name the project"));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(ProjectError::Invalid("80 characters at most"));
    }
    let wanted = name.to_lowercase();
    if let Some(p) = all(store)?
        .into_iter()
        .find(|p| p.name.to_lowercase() == wanted)
    {
        return Err(ProjectError::Duplicate(p.id));
    }
    store
        .conn()
        .execute("INSERT INTO projects(name) VALUES (?1)", [name])?;
    Ok(store.conn().last_insert_rowid())
}

/// Makes project `id` selectable again; whether it was archived.
pub fn unarchive(store: &Store, id: i64) -> Result<bool, StoreError> {
    Ok(store.conn().execute(
        "UPDATE projects SET archived = 0 WHERE id = ?1 AND archived = 1",
        [id],
    )? > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: Vec<Project>) -> Vec<(i64, String)> {
        v.into_iter().map(|p| (p.id, p.name)).collect()
    }

    #[test]
    fn projects_create_validates_and_reports_duplicates() {
        let s = Store::open_in_memory().unwrap();
        assert!(list(&s).unwrap().is_empty());
        let b = create(&s, "  Project B ").unwrap();
        let a = create(&s, "Client A").unwrap();
        assert!(matches!(
            create(&s, "   "),
            Err(ProjectError::Invalid("Name the project"))
        ));
        assert!(matches!(
            create(&s, &"é".repeat(81)),
            Err(ProjectError::Invalid("80 characters at most"))
        ));
        assert!(
            create(&s, &"é".repeat(80)).is_ok(),
            "80 characters, 160 bytes"
        );
        assert!(matches!(create(&s, "client a"), Err(ProjectError::Duplicate(id)) if id == a));
        assert!(matches!(create(&s, "PROJECT B"), Err(ProjectError::Duplicate(id)) if id == b));
        let listed = names(list(&s).unwrap());
        assert_eq!(
            listed[..2],
            [(a, "Client A".to_string()), (b, "Project B".to_string())],
            "trimmed, by name"
        );
    }

    #[test]
    fn list_leaves_archived_out_and_all_keeps_them_by_id() {
        let s = Store::open_in_memory().unwrap();
        let b = create(&s, "Project B").unwrap();
        let a = create(&s, "Client A").unwrap();
        s.conn()
            .execute("UPDATE projects SET archived = 1 WHERE id = ?1", [b])
            .unwrap();
        assert_eq!(names(list(&s).unwrap()), vec![(a, "Client A".into())]);
        assert_eq!(
            names(all(&s).unwrap()),
            vec![(b, "Project B".into()), (a, "Client A".into())]
        );
        assert!(
            matches!(create(&s, "project b"), Err(ProjectError::Duplicate(id)) if id == b),
            "an archived name is still taken"
        );
    }
}
