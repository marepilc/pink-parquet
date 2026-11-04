//! One row of a view, for the row inspector.

use super::catalog::quote_ident;
use super::error::{EngineError, EngineResult, ErrorKind};
use super::view::{display_expr, projection, ViewSpec};
use super::{ColumnInfo, ColumnKind, Engine};
use serde::Serialize;

#[derive(Debug, Serialize, PartialEq)]
pub struct FieldDetail {
    pub name: String,
    pub dtype: String,
    pub kind: ColumnKind,
    /// As the table shows it; `None` is NULL.
    pub text: Option<String>,
    /// `to_json` text of a nested value.
    pub json: Option<String>,
    pub hidden: bool,
}

#[derive(Debug, Serialize)]
pub struct RowDetail {
    pub index: u64,
    pub fields: Vec<FieldDetail>,
}

/// The value's expressions in the row's `SELECT`, in read order.
fn field_exprs(column: &ColumnInfo) -> Vec<String> {
    let mut exprs = vec![display_expr(column)];
    if column.kind == ColumnKind::Nested {
        exprs.push(format!("CAST(to_json({}) AS VARCHAR)", quote_ident(&column.name)));
    }
    exprs
}

impl Engine {
    /// The row at `index` of the view: its visible columns in display order,
    /// then the hidden ones.
    pub fn row_detail(&self, id: &str, view: &ViewSpec, index: u64) -> EngineResult<RowDetail> {
        let rel = self.fresh_relation(id)?;
        let conn = self.conn()?;
        let columns = self.columns(&conn, &rel)?;
        let visible = projection(view, &columns)?;
        let visible_count = visible.len();
        let mut ordered = visible;
        let rest: Vec<ColumnInfo> = columns
            .iter()
            .filter(|c| !ordered.iter().any(|v| v.name == c.name))
            .cloned()
            .collect();
        ordered.extend(rest);
        let select = ordered.iter().flat_map(field_exprs).collect::<Vec<_>>().join(", ");

        let fields = self.with_view_source(&rel, &columns, view, |source| {
            let mut stmt =
                conn.prepare(&format!("SELECT {select} FROM {source} LIMIT 1 OFFSET {index}"))?;
            let mut rows = stmt.query([])?;
            let row = rows.next()?.ok_or_else(|| {
                EngineError::new(ErrorKind::NotFound, format!("Row {index} is outside the view"))
            })?;
            let mut at = 0;
            let mut fields = Vec::with_capacity(ordered.len());
            for (i, column) in ordered.iter().enumerate() {
                let text: Option<String> = row.get(at)?;
                at += 1;
                let json: Option<String> = if column.kind == ColumnKind::Nested {
                    at += 1;
                    row.get(at - 1)?
                } else {
                    None
                };
                fields.push(FieldDetail {
                    name: column.name.clone(),
                    dtype: column.dtype.clone(),
                    kind: column.kind,
                    text,
                    json,
                    hidden: i >= visible_count,
                });
            }
            Ok(fields)
        })?;
        Ok(RowDetail { index, fields })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::catalog::SortKey;
    use crate::engine::error::ErrorKind;
    use crate::engine::test_support::write_fixture;
    use crate::engine::view::{Filter, FilterOp, ViewSpec};
    use crate::engine::Engine;

    const FIXTURE: &str = r#"SELECT range AS i, 'v' || (range % 3) AS s,
        {'a': range, 'b': [range, NULL]} AS st, [range, range + 1] AS l,
        MAP {'k': range} AS m,
        CASE WHEN range % 2 = 0 THEN NULL ELSE {'x': 1} END AS maybe,
        encode('x') AS bin, 9007199254740993::BIGINT + range AS big,
        range AS "odd ""name""" FROM range(10)"#;

    fn open(engine: &Engine, dir: &std::path::Path) -> (String, String) {
        let path = write_fixture(dir, "t.parquet", FIXTURE);
        let path = path.to_string_lossy().to_string();
        (engine.open_file(&path).unwrap().id, path)
    }

    fn field<'a>(row: &'a RowDetail, name: &str) -> &'a FieldDetail {
        row.fields.iter().find(|f| f.name == name).unwrap()
    }

    #[test]
    fn row_detail_follows_view() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(None).unwrap();
        let (id, _) = open(&engine, dir.path());
        let view = ViewSpec {
            sort: vec![SortKey { column: "i".into(), ascending: false }],
            filters: vec![Filter {
                column: "s".into(),
                op: FilterOp::In { values: vec![Some("v1".into())] },
            }],
            ..Default::default()
        };
        let first = engine.row_detail(&id, &view, 0).unwrap();
        assert_eq!(first.index, 0);
        assert_eq!(field(&first, "i").text.as_deref(), Some("7"));
        let last = engine.row_detail(&id, &view, 2).unwrap();
        assert_eq!(field(&last, "i").text.as_deref(), Some("1"));
        let past = engine.row_detail(&id, &view, 3).unwrap_err();
        assert_eq!(past.kind, ErrorKind::NotFound);
    }

    #[test]
    fn row_detail_order_and_hidden() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(None).unwrap();
        let (id, _) = open(&engine, dir.path());
        let view = ViewSpec { columns: Some(vec!["s".into(), "i".into()]), ..Default::default() };
        let row = engine.row_detail(&id, &view, 0).unwrap();
        let names: Vec<&str> = row.fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["s", "i", "st", "l", "m", "maybe", "bin", "big", "odd \"name\""]);
        let hidden: Vec<bool> = row.fields.iter().map(|f| f.hidden).collect();
        assert_eq!(hidden, [false, false, true, true, true, true, true, true, true]);

        let all = engine.row_detail(&id, &ViewSpec::default(), 0).unwrap();
        assert!(all.fields.iter().all(|f| !f.hidden));
    }

    #[test]
    fn row_detail_json() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(None).unwrap();
        let (id, _) = open(&engine, dir.path());
        let row = engine.row_detail(&id, &ViewSpec::default(), 1).unwrap();
        assert_eq!(field(&row, "st").json.as_deref(), Some(r#"{"a":1,"b":[1,null]}"#));
        assert_eq!(field(&row, "l").json.as_deref(), Some("[1,2]"));
        assert_eq!(field(&row, "m").json.as_deref(), Some(r#"{"k":1}"#));
        assert_eq!(field(&row, "maybe").json.as_deref(), Some(r#"{"x":1}"#));
        assert_eq!(field(&row, "i").json, None);
        assert_eq!(field(&row, "bin").text.as_deref(), Some("0x78"));
        assert_eq!(field(&row, "big").text.as_deref(), Some("9007199254740994"));

        let first = engine.row_detail(&id, &ViewSpec::default(), 0).unwrap();
        assert_eq!(field(&first, "maybe").text, None);
        assert_eq!(field(&first, "maybe").json, None);
    }

    #[test]
    fn row_detail_after_file_change() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(None).unwrap();
        let (id, path) = open(&engine, dir.path());
        assert_eq!(field(&engine.row_detail(&id, &ViewSpec::default(), 3).unwrap(), "i").text.as_deref(), Some("3"));
        write_fixture(dir.path(), "t.parquet", "SELECT 42 AS i");
        engine.invalidate_path(&path);
        let row = engine.row_detail(&id, &ViewSpec::default(), 0).unwrap();
        assert_eq!(field(&row, "i").text.as_deref(), Some("42"));
    }
}
