//! Column statistics and histograms computed in SQL.

use super::catalog::quote_ident;
use super::error::{EngineError, EngineResult, ErrorKind};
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
    pub fn relation_stats(&self, id: &str) -> EngineResult<HashMap<String, ColumnStats>> {
        let rel = self.fresh_relation(id)?;
        let conn = self.conn()?;
        let columns = self.columns(&conn, &rel)?;
        let source = rel.qualified();
        let mut stats: HashMap<String, ColumnStats> =
            columns.iter().map(|c| (c.name.clone(), ColumnStats::new())).collect();
        if columns.is_empty() {
            return Ok(stats);
        }

        let all: Vec<Aggregate> = columns.iter().enumerate().flat_map(|(i, c)| aggregates(i, c)).collect();
        if run_aggregates(&conn, &source, &columns, &all, &mut stats).is_ok() {
            return Ok(stats);
        }
        // Some aggregate is not supported for some type: go column by column
        // and fall back to the NULL count for the columns that fail.
        for (i, column) in columns.iter().enumerate() {
            let aggs = aggregates(i, column);
            if run_aggregates(&conn, &source, &columns, &aggs, &mut stats).is_err() {
                run_aggregates(&conn, &source, &columns, &aggs[..1], &mut stats)?;
            }
        }
        Ok(stats)
    }

    pub fn column_histogram(
        &self,
        id: &str,
        column: &str,
        bins: Option<u32>,
    ) -> EngineResult<HistogramData> {
        let rel = self.fresh_relation(id)?;
        let conn = self.conn()?;
        let info = self
            .columns(&conn, &rel)?
            .into_iter()
            .find(|c| c.name == column)
            .ok_or_else(|| EngineError::new(ErrorKind::NotFound, format!("Column not found: {column}")))?;
        if !matches!(info.kind, ColumnKind::Integer | ColumnKind::Float | ColumnKind::Decimal) {
            return Err(EngineError::new(
                ErrorKind::Unsupported,
                "Histogram requires a numeric column",
            ));
        }

        let values = format!(
            "(SELECT {}::DOUBLE AS v FROM {}) WHERE isfinite(v)",
            quote_ident(column),
            rel.qualified()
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
    }
}

#[cfg(test)]
mod tests {
    use super::super::error::ErrorKind;
    use super::super::test_support::write_fixture;
    use super::super::Engine;
    use serde_json::json;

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
        let stats = engine.relation_stats(&id).unwrap();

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
        let stats = engine.relation_stats(&id).unwrap();
        serde_json::to_string(&stats).unwrap();
        // Non-finite values are ignored, like in the histogram.
        let x = &stats["x"];
        assert_eq!(x["min"], json!(1.0));
        assert_eq!(x["max"], json!(3.0));
        assert_eq!(x["mean"], json!(2.0));
        assert_eq!(x["median"], json!(2.0));

        let h = engine.column_histogram(&id, "x", None).unwrap();
        assert_eq!((h.min, h.max), (1.0, 3.0));
        assert_eq!(h.counts.iter().sum::<u64>(), 2);
        assert_eq!(h.counts.len(), 20);
    }

    #[test]
    fn histogram_basic() {
        let engine = Engine::new(None).unwrap();
        let (_dir, id) = open(&engine, MIXED);
        let h = engine.column_histogram(&id, "i", Some(3)).unwrap();
        assert_eq!(h.bins, [0.0, 3.0, 6.0, 9.0]);
        assert_eq!(h.counts, [3, 3, 4]);
        let quoted = engine.column_histogram(&id, "select", Some(3)).unwrap();
        assert_eq!(quoted.counts, [3, 3, 4]);
    }

    #[test]
    fn histogram_constant() {
        let engine = Engine::new(None).unwrap();
        let (_dir, id) = open(&engine, "SELECT 5 AS c FROM range(7)");
        let h = engine.column_histogram(&id, "c", None).unwrap();
        assert_eq!(h.bins, [5.0, 5.0]);
        assert_eq!(h.counts, [7]);
    }

    #[test]
    fn histogram_rejects_all_null_and_strings() {
        let engine = Engine::new(None).unwrap();
        let (_dir, id) = open(&engine, "SELECT NULL::INTEGER AS n, 'a' AS s FROM range(3)");
        let err = engine.column_histogram(&id, "n", None).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unsupported);
        let err = engine.column_histogram(&id, "s", None).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unsupported);
    }
}
