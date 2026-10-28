//! Column statistics and histograms computed in SQL.

use super::catalog::{quote_ident, quote_literal};
use super::error::{EngineError, EngineResult, ErrorKind};
use super::view::{check_bounds, display_expr, find_column, projection, where_sql, ViewSpec};
use super::{ColumnInfo, ColumnKind, Engine};
use duckdb::Connection;
use serde::Serialize;
use std::collections::HashMap;

pub type ColumnStats = HashMap<String, serde_json::Value>;

#[derive(Debug, Serialize)]
pub struct HistogramData {
    pub bins: Vec<f64>,
    pub counts: Vec<u64>,
    pub min: f64,
    pub max: f64,
}

/// How often a display value occurs; `value` is `None` for NULL.
#[derive(Debug, Serialize, PartialEq)]
pub struct ValueCount {
    pub value: Option<String>,
    pub count: u64,
}

const VALUE_LIMIT: u32 = 100;

#[derive(Clone, Copy)]
enum Value {
    Count,
    Double,
}

struct Aggregate {
    column: usize,
    key: &'static str,
    expr: String,
    value: Value,
}

fn aggregates(index: usize, column: &ColumnInfo) -> Vec<Aggregate> {
    let c = quote_ident(&column.name);
    let agg = |key, expr: String, value| Aggregate { column: index, key, expr, value };
    let mut list = vec![agg("null_values", format!("count(*) - count({c})"), Value::Count)];
    match column.kind {
        ColumnKind::Integer | ColumnKind::Float => {
            // NaN and infinities are ignored, as in the histogram.
            let finite = |expr: String| format!("({expr} FILTER (WHERE isfinite({c}::DOUBLE)))::DOUBLE");
            list.push(agg("min", finite(format!("min({c})")), Value::Double));
            list.push(agg("max", finite(format!("max({c})")), Value::Double));
            list.push(agg("mean", finite(format!("avg({c})")), Value::Double));
            for (key, q) in [("median", 0.5), ("percentile_25", 0.25), ("percentile_75", 0.75)] {
                list.push(agg(key, finite(format!("quantile_cont({c}, {q})")), Value::Double));
            }
        }
        ColumnKind::Boolean => {
            list.push(agg("true_count", format!("count_if({c})"), Value::Count));
            list.push(agg("false_count", format!("count_if(NOT {c})"), Value::Count));
        }
        ColumnKind::Temporal => {}
        _ => list.push(agg("unique_values", format!("count(DISTINCT {c})"), Value::Count)),
    }
    list
}

/// Runs the aggregates in one query and stores the non-NULL results.
fn run_aggregates(
    conn: &Connection,
    source: &str,
    columns: &[ColumnInfo],
    aggs: &[Aggregate],
    stats: &mut HashMap<String, ColumnStats>,
) -> EngineResult<()> {
    let select: Vec<String> = aggs.iter().map(|a| a.expr.clone()).collect();
    let values = conn.query_row(
        &format!("SELECT {} FROM {source}", select.join(", ")),
        [],
        |row| {
            aggs.iter()
                .enumerate()
                .map(|(i, a)| match a.value {
                    Value::Count => row.get::<_, Option<i64>>(i).map(|v| v.map(serde_json::Value::from)),
                    Value::Double => row
                        .get::<_, Option<f64>>(i)
                        .map(|v| v.and_then(serde_json::Number::from_f64).map(serde_json::Value::Number)),
                })
                .collect::<Result<Vec<_>, _>>()
        },
    )?;
    for (a, v) in aggs.iter().zip(values) {
        if let Some(v) = v {
            stats
                .entry(columns[a.column].name.clone())
                .or_default()
                .insert(a.key.to_string(), v);
        }
    }
    Ok(())
}

impl Engine {
    /// Statistics of the visible columns over the view's rows.
    pub fn relation_stats(
        &self,
        id: &str,
        view: &ViewSpec,
    ) -> EngineResult<HashMap<String, ColumnStats>> {
        let rel = self.fresh_relation(id)?;
        let conn = self.conn()?;
        let all_columns = self.columns(&conn, &rel)?;
        let columns = projection(view, &all_columns)?;
        self.with_view_source(&rel, &all_columns, view, |source| {
            let mut stats: HashMap<String, ColumnStats> =
                columns.iter().map(|c| (c.name.clone(), ColumnStats::new())).collect();
            if columns.is_empty() {
                return Ok(stats);
            }

            let all: Vec<Aggregate> = columns.iter().enumerate().flat_map(|(i, c)| aggregates(i, c)).collect();
            if run_aggregates(&conn, source, &columns, &all, &mut stats).is_ok() {
                return Ok(stats);
            }
            // Some aggregate is not supported for some type: go column by column
            // and fall back to the NULL count for the columns that fail.
            for (i, column) in columns.iter().enumerate() {
                let aggs = aggregates(i, column);
                if run_aggregates(&conn, source, &columns, &aggs, &mut stats).is_err() {
                    run_aggregates(&conn, source, &columns, &aggs[..1], &mut stats)?;
                }
            }
            Ok(stats)
        })
    }

    pub fn column_histogram(
        &self,
        id: &str,
        column: &str,
        bins: Option<u32>,
        view: &ViewSpec,
    ) -> EngineResult<HistogramData> {
        let rel = self.fresh_relation(id)?;
        let conn = self.conn()?;
        let columns = self.columns(&conn, &rel)?;
        let info = find_column(&columns, column)?;
        if !matches!(info.kind, ColumnKind::Integer | ColumnKind::Float | ColumnKind::Decimal) {
            return Err(EngineError::new(
                ErrorKind::Unsupported,
                "Histogram requires a numeric column",
            ));
        }

        self.with_view_source(&rel, &columns, view, |source| {
            let values = format!(
                "(SELECT {}::DOUBLE AS v FROM {source}) WHERE isfinite(v)",
                quote_ident(column)
            );
            let (min, max, count): (Option<f64>, Option<f64>, i64) = conn.query_row(
                &format!("SELECT min(v), max(v), count(v) FROM {values}"),
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
            let (Some(min), Some(max)) = (min, max) else {
                return Err(EngineError::new(
                    ErrorKind::Unsupported,
                    "Column has no non-null values",
                ));
            };
            if (max - min).abs() < f64::EPSILON {
                return Ok(HistogramData { bins: vec![min, min], counts: vec![count as u64], min, max });
            }

            let n = bins.unwrap_or(20).max(1) as usize;
            let width = (max - min) / n as f64;
            let mut counts = vec![0u64; n];
            let mut stmt = conn.prepare(&format!(
                "SELECT least(floor((v - ?) / ?)::BIGINT, ?) AS b, count(*) FROM {values} GROUP BY b"
            ))?;
            let rows = stmt.query_map(duckdb::params![min, width, (n - 1) as i64], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
            })?;
            for row in rows {
                let (bucket, c) = row?;
                counts[bucket.clamp(0, n as i64 - 1) as usize] += c as u64;
            }
            let edges = (0..=n).map(|i| min + i as f64 * width).collect();
            Ok(HistogramData { bins: edges, counts, min, max })
        })
    }

    /// Most frequent display values of `column` for the filter popover,
    /// over the rows the view's search and other filters leave. `prefix`
    /// keeps values containing it (case-insensitive).
    pub fn column_values(
        &self,
        id: &str,
        column: &str,
        view: &ViewSpec,
        prefix: Option<&str>,
        limit: Option<u32>,
    ) -> EngineResult<Vec<ValueCount>> {
        let rel = self.fresh_relation(id)?;
        let conn = self.conn()?;
        let columns = self.columns(&conn, &rel)?;
        let display = display_expr(find_column(&columns, column)?);
        check_bounds(&conn, view, &columns)?;

        let mut conds: Vec<String> = where_sql(view, &columns, Some(column))?.into_iter().collect();
        if let Some(prefix) = prefix.filter(|p| !p.is_empty()) {
            conds.push(format!("contains(lower({display}), lower({}))", quote_literal(prefix)));
        }
        let mut sql = format!("SELECT {display} AS v, count(*) AS c FROM {}", rel.qualified());
        if !conds.is_empty() {
            sql.push_str(&format!(" WHERE {}", conds.join(" AND ")));
        }
        let limit = limit.unwrap_or(VALUE_LIMIT).max(1);
        sql.push_str(&format!(" GROUP BY v ORDER BY c DESC, v ASC NULLS LAST LIMIT {limit}"));

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], |row| {
            Ok(ValueCount { value: row.get(0)?, count: row.get::<_, i64>(1)? as u64 })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::super::error::ErrorKind;
    use super::super::test_support::write_fixture;
    use super::super::view::{Filter, FilterOp, ViewSpec};
    use super::super::Engine;
    use super::ValueCount;
    use serde_json::json;

    fn all() -> ViewSpec {
        ViewSpec::default()
    }

    fn between(column: &str, min: Option<&str>, max: Option<&str>) -> Filter {
        Filter {
            column: column.into(),
            op: FilterOp::Between { min: min.map(str::to_string), max: max.map(str::to_string) },
        }
    }

    fn one_of(column: &str, value: &str) -> Filter {
        Filter { column: column.into(), op: FilterOp::In { values: vec![Some(value.to_string())] } }
    }

    fn vc(value: Option<&str>, count: u64) -> ValueCount {
        ValueCount { value: value.map(str::to_string), count }
    }

    const MIXED: &str = "SELECT range AS i, range * 0.5 AS f, range % 2 = 0 AS b, \
        'v' || (range % 3) AS s, DATE '2024-01-01' + range::INTEGER AS d, \
        CASE WHEN range < 2 THEN NULL ELSE range END AS n, {'k': range} AS st, \
        MAP {'k': range} AS m, range AS \"select\" FROM range(10)";

    fn open(engine: &Engine, sql: &str) -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = write_fixture(dir.path(), "t.parquet", sql);
        let id = engine.open_file(&path.to_string_lossy()).unwrap().id;
        (dir, id)
    }

    #[test]
    fn stats_per_kind() {
        let engine = Engine::new(None).unwrap();
        let (_dir, id) = open(&engine, MIXED);
        let stats = engine.relation_stats(&id, &all()).unwrap();

        let i = &stats["i"];
        assert_eq!(i["null_values"], json!(0));
        assert_eq!(i["min"], json!(0.0));
        assert_eq!(i["max"], json!(9.0));
        assert_eq!(i["mean"], json!(4.5));
        assert_eq!(i["median"], json!(4.5));
        assert_eq!(i["percentile_25"], json!(2.25));
        assert_eq!(i["percentile_75"], json!(6.75));

        assert_eq!(stats["b"]["true_count"], json!(5));
        assert_eq!(stats["b"]["false_count"], json!(5));
        assert_eq!(stats["s"]["unique_values"], json!(3));
        assert_eq!(stats["d"].keys().collect::<Vec<_>>(), ["null_values"]);
        assert_eq!(stats["n"]["null_values"], json!(2));
        assert_eq!(stats["n"]["min"], json!(2.0));
        assert!(stats["m"].contains_key("null_values"));
        assert_eq!(stats["select"]["max"], json!(9.0));
    }

    #[test]
    fn float_special_values() {
        let engine = Engine::new(None).unwrap();
        let (_dir, id) = open(
            &engine,
            "SELECT unnest([1.0, 'nan'::DOUBLE, 'inf'::DOUBLE, 3.0]) AS x",
        );
        let stats = engine.relation_stats(&id, &all()).unwrap();
        serde_json::to_string(&stats).unwrap();
        // Non-finite values are ignored, like in the histogram.
        let x = &stats["x"];
        assert_eq!(x["min"], json!(1.0));
        assert_eq!(x["max"], json!(3.0));
        assert_eq!(x["mean"], json!(2.0));
        assert_eq!(x["median"], json!(2.0));

        let h = engine.column_histogram(&id, "x", None, &all()).unwrap();
        assert_eq!((h.min, h.max), (1.0, 3.0));
        assert_eq!(h.counts.iter().sum::<u64>(), 2);
        assert_eq!(h.counts.len(), 20);
    }

    #[test]
    fn histogram_basic() {
        let engine = Engine::new(None).unwrap();
        let (_dir, id) = open(&engine, MIXED);
        let h = engine.column_histogram(&id, "i", Some(3), &all()).unwrap();
        assert_eq!(h.bins, [0.0, 3.0, 6.0, 9.0]);
        assert_eq!(h.counts, [3, 3, 4]);
        let quoted = engine.column_histogram(&id, "select", Some(3), &all()).unwrap();
        assert_eq!(quoted.counts, [3, 3, 4]);
    }

    #[test]
    fn histogram_constant() {
        let engine = Engine::new(None).unwrap();
        let (_dir, id) = open(&engine, "SELECT 5 AS c FROM range(7)");
        let h = engine.column_histogram(&id, "c", None, &all()).unwrap();
        assert_eq!(h.bins, [5.0, 5.0]);
        assert_eq!(h.counts, [7]);
    }

    #[test]
    fn histogram_rejects_all_null_and_strings() {
        let engine = Engine::new(None).unwrap();
        let (_dir, id) = open(&engine, "SELECT NULL::INTEGER AS n, 'a' AS s FROM range(3)");
        let err = engine.column_histogram(&id, "n", None, &all()).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unsupported);
        let err = engine.column_histogram(&id, "s", None, &all()).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unsupported);
    }

    #[test]
    fn stats_over_filtered_view() {
        let engine = Engine::new(None).unwrap();
        let (_dir, id) = open(&engine, MIXED);
        let view = ViewSpec {
            filters: vec![between("i", Some("0"), Some("3"))],
            columns: Some(vec!["i".into(), "s".into()]),
            ..all()
        };
        let stats = engine.relation_stats(&id, &view).unwrap();
        let mut keys: Vec<_> = stats.keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["i", "s"]);
        assert_eq!(stats["i"]["max"], json!(3.0));
        assert_eq!(stats["i"]["mean"], json!(1.5));
    }

    #[test]
    fn histogram_over_filtered_view() {
        let engine = Engine::new(None).unwrap();
        let (_dir, id) = open(&engine, MIXED);
        let view = ViewSpec { filters: vec![one_of("s", "v0")], ..all() };
        let h = engine.column_histogram(&id, "i", Some(3), &view).unwrap();
        assert_eq!((h.min, h.max), (0.0, 9.0));
        assert_eq!(h.counts.iter().sum::<u64>(), 4);
    }

    #[test]
    fn stats_on_empty_view() {
        let engine = Engine::new(None).unwrap();
        let (_dir, id) = open(&engine, MIXED);
        let view = ViewSpec { filters: vec![between("i", Some("100"), None)], ..all() };
        let stats = engine.relation_stats(&id, &view).unwrap();
        assert_eq!(stats["i"]["null_values"], json!(0));
        assert!(!stats["i"].contains_key("min"));
        let err = engine.column_histogram(&id, "i", None, &view).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unsupported);
        assert_eq!(engine.count_rows(&id, &view).unwrap(), 0);
        assert!(engine.column_values(&id, "s", &view, None, None).unwrap().is_empty());
    }

    #[test]
    fn column_values_ignores_own_filter() {
        let engine = Engine::new(None).unwrap();
        let (_dir, id) = open(&engine, MIXED);
        let view = ViewSpec {
            filters: vec![one_of("s", "v0"), between("i", Some("0"), Some("5"))],
            ..all()
        };
        let values = engine.column_values(&id, "s", &view, None, None).unwrap();
        assert_eq!(values, [vc(Some("v0"), 2), vc(Some("v1"), 2), vc(Some("v2"), 2)]);
        // Counts first: over all rows v0 has 4.
        let values = engine.column_values(&id, "s", &all(), None, None).unwrap();
        assert_eq!(values[0], vc(Some("v0"), 4));
    }

    #[test]
    fn column_values_prefix_limit_null() {
        let engine = Engine::new(None).unwrap();
        let (_dir, id) = open(&engine, MIXED);
        let values = engine.column_values(&id, "s", &all(), Some("V1"), None).unwrap();
        assert_eq!(values, [vc(Some("v1"), 3)]);
        assert_eq!(engine.column_values(&id, "i", &all(), None, Some(2)).unwrap().len(), 2);
        let values = engine.column_values(&id, "n", &all(), None, None).unwrap();
        assert_eq!(values[0], vc(None, 2));
        assert_eq!(values.len(), 9);
        let err = engine.column_values(&id, "nope", &all(), None, None).unwrap_err();
        assert_eq!(err.kind, ErrorKind::NotFound);
    }

    #[test]
    fn column_values_respects_search() {
        let engine = Engine::new(None).unwrap();
        let (_dir, id) = open(&engine, MIXED);
        let view = ViewSpec { search: Some("v2".into()), ..all() };
        assert_eq!(engine.column_values(&id, "i", &view, None, None).unwrap().len(), 3);
    }
}
