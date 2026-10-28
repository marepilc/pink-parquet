//! What the table shows: sort, typed filters, search and visible columns,
//! turned into SQL. The frontend never sends SQL text; identifiers and
//! values are quoted here.

use super::catalog::{quote_ident, quote_literal, SortKey};
use super::error::{EngineError, EngineResult, ErrorKind};
use super::{ColumnInfo, ColumnKind};
use duckdb::Connection;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ViewSpec {
    #[serde(default)]
    pub sort: Vec<SortKey>,
    /// Combined with AND.
    #[serde(default)]
    pub filters: Vec<Filter>,
    /// Rows where any visible column contains the text; blank is ignored.
    #[serde(default)]
    pub search: Option<String>,
    /// Visible columns in display order; `None` shows all.
    #[serde(default)]
    pub columns: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Filter {
    pub column: String,
    #[serde(flatten)]
    pub op: FilterOp,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum FilterOp {
    /// Inclusive bounds, cast to the column type.
    Between {
        #[serde(default)]
        min: Option<String>,
        #[serde(default)]
        max: Option<String>,
    },
    /// Display values; `None` matches NULL.
    In { values: Vec<Option<String>> },
    /// Case-insensitive substring of the display value.
    Contains { text: String },
    IsNull,
    NotNull,
}

impl ViewSpec {
    #[cfg(test)]
    pub fn sorted(sort: &[SortKey]) -> Self {
        ViewSpec { sort: sort.to_vec(), ..Default::default() }
    }

    fn search_text(&self) -> Option<&str> {
        self.search.as_deref().map(str::trim).filter(|s| !s.is_empty())
    }

    /// The part of the view that decides which rows appear and in what
    /// order: the key of the view cache. Visible columns only matter
    /// through the search, which covers them.
    pub(crate) fn cache_key(&self) -> ViewSpec {
        let search = self.search_text().map(str::to_string);
        ViewSpec {
            sort: self.sort.clone(),
            filters: self.filters.clone(),
            // Order does not change which rows match, so pinning keeps the cache.
            columns: if search.is_some() {
                self.columns.clone().map(|mut c| {
                    c.sort();
                    c
                })
            } else {
                None
            },
            search,
        }
    }

    /// No sort, filter or search: rows come straight from the relation.
    pub(crate) fn is_plain(&self) -> bool {
        self.sort.is_empty() && self.filters.is_empty() && self.search_text().is_none()
    }
}

/// Text of a value as the table shows it.
pub(crate) fn display_expr(column: &ColumnInfo) -> String {
    let col = quote_ident(&column.name);
    if column.kind == ColumnKind::Binary {
        format!("'0x' || lower(hex({col}))")
    } else {
        format!("CAST({col} AS VARCHAR)")
    }
}

pub(crate) fn find_column<'a>(columns: &'a [ColumnInfo], name: &str) -> EngineResult<&'a ColumnInfo> {
    columns
        .iter()
        .find(|c| c.name == name)
        .ok_or_else(|| EngineError::new(ErrorKind::NotFound, format!("Column {name} not found")))
}

/// Visible columns in display order.
pub(crate) fn projection(view: &ViewSpec, columns: &[ColumnInfo]) -> EngineResult<Vec<ColumnInfo>> {
    match &view.columns {
        None => Ok(columns.to_vec()),
        Some(names) => names.iter().map(|n| find_column(columns, n).cloned()).collect(),
    }
}

fn is_range_kind(kind: ColumnKind) -> bool {
    matches!(
        kind,
        ColumnKind::Integer | ColumnKind::Float | ColumnKind::Decimal | ColumnKind::Temporal
    )
}

fn bounds(min: &Option<String>, max: &Option<String>) -> [(&'static str, Option<String>); 2] {
    let clean = |b: &Option<String>| b.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    [(">=", clean(min)), ("<=", clean(max))]
}

/// Type a range bound is cast to. A fractional bound on an integer column
/// (or one finer than a decimal's scale) is compared as DOUBLE, so "from 3.7"
/// means 4 and up instead of being rounded to 4 and including it twice.
fn bound_type(column: &ColumnInfo, bound: &str) -> String {
    let fits = match column.kind {
        ColumnKind::Integer => bound.parse::<i128>().is_ok(),
        ColumnKind::Decimal => {
            let scale = column
                .dtype
                .split(',')
                .nth(1)
                .and_then(|s| s.trim_end_matches(')').trim().parse::<usize>().ok())
                .unwrap_or(0);
            let digits = bound.split_once('.').map_or(0, |(_, f)| f.len());
            !bound.contains(['e', 'E']) && digits <= scale
        }
        _ => true,
    };
    if fits {
        column.dtype.clone()
    } else {
        "DOUBLE".to_string()
    }
}

fn contains_sql(display: &str, text: &str) -> String {
    format!("contains(lower({display}), lower({}))", quote_literal(text))
}

fn filter_sql(filter: &Filter, column: &ColumnInfo) -> EngineResult<String> {
    let col = quote_ident(&column.name);
    Ok(match &filter.op {
        FilterOp::Between { min, max } => {
            if !is_range_kind(column.kind) {
                return Err(EngineError::new(
                    ErrorKind::Unsupported,
                    format!(
                        "Range filters work on numeric and date columns; {} is {}",
                        column.name, column.dtype
                    ),
                ));
            }
            let parts: Vec<String> = bounds(min, max)
                .into_iter()
                .filter_map(|(op, b)| {
                    b.map(|b| format!("{col} {op} CAST({} AS {})", quote_literal(&b), bound_type(column, &b)))
                })
                .collect();
            if parts.is_empty() {
                return Ok("TRUE".to_string());
            }
            parts.join(" AND ")
        }
        FilterOp::In { values } => {
            let literals: Vec<String> = values.iter().flatten().map(|v| quote_literal(v)).collect();
            let mut parts = Vec::new();
            if !literals.is_empty() {
                parts.push(format!("{} IN ({})", display_expr(column), literals.join(", ")));
            }
            if values.iter().any(Option::is_none) {
                parts.push(format!("{col} IS NULL"));
            }
            if parts.is_empty() {
                return Ok("FALSE".to_string());
            }
            format!("({})", parts.join(" OR "))
        }
        FilterOp::Contains { text } => contains_sql(&display_expr(column), text),
        FilterOp::IsNull => format!("{col} IS NULL"),
        FilterOp::NotNull => format!("{col} IS NOT NULL"),
    })
}

/// WHERE condition for the view's filters (except the one on `skip_column`)
/// and search, or `None` when nothing narrows the rows.
pub(crate) fn where_sql(
    view: &ViewSpec,
    columns: &[ColumnInfo],
    skip_column: Option<&str>,
) -> EngineResult<Option<String>> {
    let mut parts = Vec::new();
    for filter in &view.filters {
        let column = find_column(columns, &filter.column)?;
        if Some(filter.column.as_str()) != skip_column {
            parts.push(format!("({})", filter_sql(filter, column)?));
        }
    }
    if let Some(text) = view.search_text() {
        let visible = projection(view, columns)?;
        let any: Vec<String> = visible.iter().map(|c| contains_sql(&display_expr(c), text)).collect();
        parts.push(if any.is_empty() { "FALSE".to_string() } else { format!("({})", any.join(" OR ")) });
    }
    Ok((!parts.is_empty()).then(|| parts.join(" AND ")))
}

/// Checks that every range bound casts to its column type, so a typo gets a
/// message naming the column and value instead of a conversion error.
pub(crate) fn check_bounds(conn: &Connection, view: &ViewSpec, columns: &[ColumnInfo]) -> EngineResult<()> {
    for filter in &view.filters {
        let FilterOp::Between { min, max } = &filter.op else { continue };
        let column = find_column(columns, &filter.column)?;
        if !is_range_kind(column.kind) {
            continue; // where_sql reports it
        }
        for (_, bound) in bounds(min, max) {
            let Some(bound) = bound else { continue };
            let ok: bool = conn.query_row(
                &format!(
                    "SELECT TRY_CAST({} AS {}) IS NOT NULL",
                    quote_literal(&bound),
                    bound_type(column, &bound)
                ),
                [],
                |r| r.get(0),
            )?;
            if !ok {
                return Err(EngineError::new(
                    ErrorKind::Unsupported,
                    format!("{}: \"{bound}\" is not a valid {}", column.name, column.dtype),
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::catalog::SortKey;
    use super::super::error::ErrorKind;
    use super::super::test_support::write_fixture;
    use super::super::Engine;
    use super::*;

    const FIXTURE: &str = r#"SELECT range AS i, range * 0.5 AS f, (range * 1.5)::DECIMAL(10,2) AS d,
        DATE '2024-01-01' + range::INTEGER AS day,
        TIMESTAMP '2024-01-01 00:00:00' + to_hours(range) AS ts,
        'v' || (range % 3) AS s, range % 2 = 0 AS b, [range, range + 1] AS l,
        CASE WHEN range % 4 = 0 THEN NULL ELSE range END AS n,
        encode('x' || range) AS bin, range AS "select", range AS "odd ""name"" x"
        FROM range(10)"#;

    fn open(engine: &Engine, dir: &std::path::Path, sql: &str) -> String {
        let path = write_fixture(dir, "t.parquet", sql);
        engine.open_file(&path.to_string_lossy()).unwrap().id
    }

    fn fixture() -> (tempfile::TempDir, Engine, String) {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(None).unwrap();
        let id = open(&engine, dir.path(), FIXTURE);
        (dir, engine, id)
    }

    fn filter(column: &str, op: FilterOp) -> Filter {
        Filter { column: column.to_string(), op }
    }

    fn between(min: Option<&str>, max: Option<&str>) -> FilterOp {
        FilterOp::Between { min: min.map(str::to_string), max: max.map(str::to_string) }
    }

    fn values(values: &[Option<&str>]) -> FilterOp {
        FilterOp::In { values: values.iter().map(|v| v.map(str::to_string)).collect() }
    }

    fn filtered(filters: Vec<Filter>) -> ViewSpec {
        ViewSpec { filters, ..Default::default() }
    }

    fn searched(text: &str) -> ViewSpec {
        ViewSpec { search: Some(text.to_string()), ..Default::default() }
    }

    /// Values of the first column for every row of the view.
    fn ids(engine: &Engine, id: &str, view: &ViewSpec) -> Vec<i64> {
        engine
            .fetch_rows(id, 0, 1000, view)
            .unwrap()
            .iter()
            .map(|r| r[0].as_deref().unwrap().parse().unwrap())
            .collect()
    }

    fn count(engine: &Engine, id: &str, view: &ViewSpec) -> u64 {
        engine.count_rows(id, view).unwrap()
    }

    #[test]
    fn between_numeric() {
        let (_dir, engine, id) = fixture();
        let one = |c: &str, min, max| ids(&engine, &id, &filtered(vec![filter(c, between(min, max))]));
        assert_eq!(one("i", Some("3"), Some("5")), [3, 4, 5]);
        assert_eq!(one("i", Some("8"), None), [8, 9]);
        assert_eq!(one("f", Some("1.0"), Some("2.0")), [2, 3, 4]);
        assert_eq!(one("d", Some("3"), Some("4.5")), [2, 3]);
    }

    #[test]
    fn between_temporal() {
        let (_dir, engine, id) = fixture();
        let one = |c: &str, min, max| ids(&engine, &id, &filtered(vec![filter(c, between(min, max))]));
        assert_eq!(one("day", Some("2024-01-03"), Some("2024-01-04")), [2, 3]);
        assert_eq!(one("ts", Some("2024-01-01 08:00:00"), None), [8, 9]);
    }

    #[test]
    fn between_rejects() {
        let (_dir, engine, id) = fixture();
        let err = engine
            .count_rows(&id, &filtered(vec![filter("s", between(Some("a"), Some("b")))]))
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unsupported);

        let err = engine
            .fetch_rows(&id, 0, 10, &filtered(vec![filter("i", between(Some("abc"), None))]))
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unsupported);
        assert!(err.message.contains('i') && err.message.contains("abc"), "{}", err.message);
    }

    #[test]
    fn in_values_and_null() {
        let (_dir, engine, id) = fixture();
        let one = |c: &str, v: &[Option<&str>]| filtered(vec![filter(c, values(v))]);
        assert_eq!(count(&engine, &id, &one("s", &[Some("v0"), Some("v2")])), 7);
        assert_eq!(count(&engine, &id, &one("b", &[Some("true")])), 5);
        assert_eq!(ids(&engine, &id, &one("l", &[Some("[2, 3]")])), [2]);
        assert_eq!(ids(&engine, &id, &one("n", &[None, Some("1")])), [0, 1, 4, 8]);
        assert_eq!(ids(&engine, &id, &one("n", &[None])), [0, 4, 8]);
        assert_eq!(count(&engine, &id, &one("s", &[])), 0);
    }

    #[test]
    fn contains_case_insensitive() {
        let (_dir, engine, id) = fixture();
        let view = filtered(vec![filter("s", FilterOp::Contains { text: "V1".into() })]);
        assert_eq!(ids(&engine, &id, &view), [1, 4, 7]);
    }

    #[test]
    fn null_ops() {
        let (_dir, engine, id) = fixture();
        assert_eq!(ids(&engine, &id, &filtered(vec![filter("n", FilterOp::IsNull)])), [0, 4, 8]);
        assert_eq!(count(&engine, &id, &filtered(vec![filter("n", FilterOp::NotNull)])), 7);
    }

    #[test]
    fn filters_are_anded() {
        let (_dir, engine, id) = fixture();
        let view = filtered(vec![
            filter("s", values(&[Some("v0")])),
            filter("i", between(Some("3"), None)),
        ]);
        assert_eq!(ids(&engine, &id, &view), [3, 6, 9]);
    }

    #[test]
    fn search_visible_columns() {
        let (_dir, engine, id) = fixture();
        assert_eq!(ids(&engine, &id, &searched("v2")), [2, 5, 8]);
        let hidden = ViewSpec {
            columns: Some(vec!["i".into(), "f".into()]),
            ..searched("v2")
        };
        assert_eq!(count(&engine, &id, &hidden), 0);
        assert_eq!(ids(&engine, &id, &searched("0x7835")), [5]);
        assert_eq!(count(&engine, &id, &searched("  ")), 10);
    }

    #[test]
    fn search_special_characters() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(None).unwrap();
        let id = open(
            &engine,
            dir.path(),
            r"SELECT * FROM (VALUES (0, 'plain'), (1, 'it''s 50% _off\'), (2, 'other 5')) t(i, s)",
        );
        for text in ["it's", "50%", "_off", "\\"] {
            assert_eq!(ids(&engine, &id, &searched(text)), [1], "search {text:?}");
        }
        assert_eq!(ids(&engine, &id, &searched("%")), [1]);
    }

    #[test]
    fn filter_on_hidden_column() {
        let (_dir, engine, id) = fixture();
        let view = ViewSpec {
            filters: vec![filter("s", values(&[Some("v0")]))],
            columns: Some(vec!["i".into()]),
            ..Default::default()
        };
        let rows = engine.fetch_rows(&id, 0, 100, &view).unwrap();
        assert_eq!(rows.len(), 4);
        assert!(rows.iter().all(|r| r.len() == 1));
    }

    #[test]
    fn projection_order_and_unknown() {
        let (_dir, engine, id) = fixture();
        let view = ViewSpec { columns: Some(vec!["s".into(), "i".into()]), ..Default::default() };
        let rows = engine.fetch_rows(&id, 1, 1, &view).unwrap();
        assert_eq!(rows, [[Some("v1".to_string()), Some("1".to_string())]]);

        let view = ViewSpec { columns: Some(vec!["nope".into()]), ..Default::default() };
        assert_eq!(engine.fetch_rows(&id, 0, 1, &view).unwrap_err().kind, ErrorKind::NotFound);
        let view = filtered(vec![filter("nope", FilterOp::IsNull)]);
        assert_eq!(engine.count_rows(&id, &view).unwrap_err().kind, ErrorKind::NotFound);
    }

    #[test]
    fn odd_names_in_filters() {
        let (_dir, engine, id) = fixture();
        let view = filtered(vec![filter("select", between(Some("2"), Some("3")))]);
        assert_eq!(ids(&engine, &id, &view), [2, 3]);
        let view = filtered(vec![filter("odd \"name\" x", values(&[Some("4")]))]);
        assert_eq!(ids(&engine, &id, &view), [4]);
        let view = filtered(vec![filter("odd \"name\" x", FilterOp::Contains { text: "7".into() })]);
        assert_eq!(ids(&engine, &id, &view), [7]);
        let view = ViewSpec {
            sort: vec![SortKey { column: "select".into(), ascending: false }],
            columns: Some(vec!["odd \"name\" x".into()]),
            ..searched("9")
        };
        assert_eq!(ids(&engine, &id, &view), [9]);
    }

    #[test]
    fn deserializes_filters() {
        let json = r#"{"sort": [], "filters": [
            {"column": "a", "op": "between", "min": "1"},
            {"column": "b", "op": "in", "values": ["x", null]},
            {"column": "c", "op": "contains", "text": "t"},
            {"column": "d", "op": "is_null"},
            {"column": "e", "op": "not_null"}], "search": null, "columns": null}"#;
        let view: ViewSpec = serde_json::from_str(json).unwrap();
        assert_eq!(view.filters[0].op, between(Some("1"), None));
        assert_eq!(view.filters[1].op, values(&[Some("x"), None]));
        assert_eq!(view.filters[4].op, FilterOp::NotNull);
    }

    #[test]
    fn between_fractional_bounds() {
        let (_dir, engine, id) = fixture();
        let one = |c: &str, min, max| ids(&engine, &id, &filtered(vec![filter(c, between(min, max))]));
        assert_eq!(one("i", Some("3.7"), None), [4, 5, 6, 7, 8, 9]);
        assert_eq!(one("i", None, Some("3.7")), [0, 1, 2, 3]);
        assert_eq!(one("i", Some("1e1"), None), Vec::<i64>::new());
        assert_eq!(one("d", Some("4.501"), None), [4, 5, 6, 7, 8, 9]);
        assert_eq!(one("d", None, Some("4.499")), [0, 1, 2]);
    }

    #[test]
    fn cache_key_ignores_column_order() {
        let view = |cols: &[&str]| ViewSpec {
            columns: Some(cols.iter().map(|c| c.to_string()).collect()),
            ..searched("x")
        };
        assert_eq!(view(&["a", "b"]).cache_key(), view(&["b", "a"]).cache_key());
        assert_ne!(view(&["a"]).cache_key(), view(&["a", "b"]).cache_key());
    }
}
