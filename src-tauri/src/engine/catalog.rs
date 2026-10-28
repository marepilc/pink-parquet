//! Relation catalog: ids, SQL names and identifier quoting.

use super::view::ViewSpec;
use super::ColumnInfo;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Quotes a SQL identifier.
pub fn quote_ident(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// Quotes a SQL string literal.
pub fn quote_literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Turns arbitrary text into a SQL name that works unquoted.
pub fn sanitize_name(raw: &str) -> String {
    let mut s = String::with_capacity(raw.len() + 1);
    for (i, ch) in raw.chars().enumerate() {
        if i == 0 && ch.is_ascii_digit() {
            s.push('_');
        }
        if ch.is_ascii_alphanumeric() || ch == '_' {
            s.push(ch);
        } else {
            s.push('_');
        }
    }
    if s.is_empty() {
        s.push_str("table");
    }
    s
}

/// Returns `base`, or `base_2`, `base_3`, ... if it is taken. DuckDB
/// identifiers are case-insensitive, so the comparison is too.
pub fn unique_name(base: &str, taken: &[String]) -> String {
    let is_taken = |name: &str| taken.iter().any(|t| t.eq_ignore_ascii_case(name));
    if !is_taken(base) {
        return base.to_string();
    }
    (2..)
        .map(|n| format!("{base}_{n}"))
        .find(|name| !is_taken(name))
        .unwrap()
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationKind {
    File,
    Query,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SortKey {
    pub column: String,
    pub ascending: bool,
}

#[derive(Debug, Clone)]
pub struct Relation {
    pub id: String,
    pub name: String,
    pub kind: RelationKind,
    pub path: Option<String>,
    /// View the cache table was built for (its `cache_key`), and the cache
    /// table's name.
    pub view_cache: Option<(ViewSpec, String)>,
    /// Columns as last described; `None` until described or after the data
    /// changed.
    pub columns: Option<Vec<ColumnInfo>>,
    /// Bumped whenever the underlying data changes, so work started on an
    /// older snapshot can tell it is stale.
    pub generation: u64,
    /// A file loaded into a table (CSV/JSON) rather than read through a view
    /// (Parquet), so paging does not re-parse the text file.
    pub materialized: bool,
    /// The file changed since it was loaded; reload before the next read.
    pub stale: bool,
}

impl Relation {
    /// Schema-qualified, quoted name of the relation's data.
    /// `VIEW` or `TABLE`: the kind of object behind `main."name"` for files.
    pub fn file_object(&self) -> &'static str {
        if self.materialized {
            "TABLE"
        } else {
            "VIEW"
        }
    }

    pub fn qualified(&self) -> String {
        let schema = match self.kind {
            RelationKind::File => "main",
            RelationKind::Query => "results",
        };
        format!("{schema}.{}", quote_ident(&self.name))
    }
}

#[derive(Default)]
pub struct Catalog {
    relations: HashMap<String, Relation>,
    /// Names held by a rename in progress.
    reserved: Vec<String>,
    next_file: u32,
    next_query: u32,
}

impl Catalog {
    pub fn alloc_id(&mut self, kind: RelationKind) -> String {
        match kind {
            RelationKind::File => {
                self.next_file += 1;
                format!("f{}", self.next_file)
            }
            RelationKind::Query => {
                self.next_query += 1;
                format!("q{}", self.next_query)
            }
        }
    }

    pub fn names(&self) -> Vec<String> {
        self.relations
            .values()
            .map(|r| r.name.clone())
            .chain(self.reserved.iter().cloned())
            .collect()
    }

    pub fn reserve(&mut self, name: &str) {
        self.reserved.push(name.to_string());
    }

    pub fn release(&mut self, name: &str) {
        self.reserved.retain(|n| n != name);
    }

    pub fn get(&self, id: &str) -> Option<&Relation> {
        self.relations.get(id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Relation> {
        self.relations.get_mut(id)
    }

    pub fn insert(&mut self, relation: Relation) {
        self.relations.insert(relation.id.clone(), relation);
    }

    pub fn remove(&mut self, id: &str) -> Option<Relation> {
        self.relations.remove(id)
    }

    pub fn find_by_path(&self, path: &str) -> Option<&Relation> {
        self.relations
            .values()
            .find(|r| r.path.as_deref() == Some(path))
    }

    pub fn relations_mut(&mut self) -> impl Iterator<Item = &mut Relation> {
        self.relations.values_mut()
    }

    pub fn ids(&self) -> Vec<String> {
        self.relations.keys().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_names() {
        assert_eq!(sanitize_name("2024 sales-Q1"), "_2024_sales_Q1");
        assert_eq!(sanitize_name(""), "table");
    }

    #[test]
    fn makes_names_unique_case_insensitively() {
        let taken = vec!["sales".to_string(), "sales_2".to_string()];
        assert_eq!(unique_name("Sales", &taken), "Sales_3");
        assert_eq!(unique_name("other", &taken), "other");
    }

    #[test]
    fn quotes_identifiers_and_literals() {
        assert_eq!(quote_ident("a\"b"), "\"a\"\"b\"");
        assert_eq!(quote_literal("it's"), "'it''s'");
    }

    #[test]
    fn allocates_ids_per_kind() {
        let mut catalog = Catalog::default();
        assert_eq!(catalog.alloc_id(RelationKind::File), "f1");
        assert_eq!(catalog.alloc_id(RelationKind::File), "f2");
        assert_eq!(catalog.alloc_id(RelationKind::Query), "q1");
    }
}
