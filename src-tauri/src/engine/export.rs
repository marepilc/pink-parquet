//! Writing relations to files and to the clipboard.

use super::catalog::{quote_ident, quote_literal};
use super::error::{EngineError, EngineResult, ErrorKind};
use super::fetch::select_list;
use super::view::{projection, ViewSpec};
use super::Engine;
use serde::Deserialize;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

pub const TSV_ROW_LIMIT: u64 = 200_000;

static NEXT_TMP: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    Parquet,
    Csv,
    Tsv,
    Json,
}

impl ExportFormat {
    /// The format a file name asks for, by extension.
    pub fn from_path(path: &str) -> Option<Self> {
        let ext = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "parquet" => Self::Parquet,
            "csv" => Self::Csv,
            "tsv" => Self::Tsv,
            "json" => Self::Json,
            _ => return None,
        })
    }

    fn copy_options(self) -> &'static str {
        match self {
            Self::Parquet => "(FORMAT parquet)",
            Self::Csv => "(FORMAT csv, HEADER true)",
            Self::Tsv => "(FORMAT csv, HEADER true, DELIMITER '\t')",
            Self::Json => "(FORMAT json, ARRAY true)",
        }
    }
}

/// A TSV field as spreadsheets expect it: quoted when it contains a tab,
/// line break or quote, with inner quotes doubled.
fn tsv_field(value: &str) -> String {
    if value.contains(['\t', '\n', '\r', '"']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

impl Engine {
    /// Writes the relation to `path`. The data goes to a temporary file next
    /// to it first, so overwriting a file that is open as a source is safe.
    pub fn export_relation(
        &self,
        id: &str,
        path: &str,
        format: ExportFormat,
        view: &ViewSpec,
    ) -> EngineResult<()> {
        let rel = self.fresh_relation(id)?;
        if let Some(parent) = Path::new(path).parent() {
            std::fs::create_dir_all(parent)?;
        }
        let columns = self.columns(&self.conn()?, &rel)?;
        let visible: Vec<String> =
            projection(view, &columns)?.iter().map(|c| quote_ident(&c.name)).collect();
        let tmp = format!(
            "{path}.tmp-{}-{}",
            std::process::id(),
            NEXT_TMP.fetch_add(1, Ordering::Relaxed)
        );
        let options = format.copy_options();
        let conn = self.conn()?;
        let written = self.with_view_source(&rel, &columns, view, |source| {
            Ok(conn.execute_batch(&format!(
                "COPY (SELECT {} FROM {source}) TO {} {options}",
                visible.join(", "),
                quote_literal(&tmp)
            ))?)
        });
        // The source's cache is released before invalidating, which may drop
        // it when the target is the source file itself.
        if let Err(err) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }
        if let Err(err) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err.into());
        }
        self.invalidate_path(path);
        Ok(())
    }

    /// The view's rows and visible columns as tab-separated text with a
    /// header row; NULL becomes an empty field.
    pub fn copy_relation_tsv(&self, id: &str, view: &ViewSpec) -> EngineResult<String> {
        let row_count = self.count_rows(id, view)?;
        if row_count > TSV_ROW_LIMIT {
            return Err(EngineError::new(
                ErrorKind::Unsupported,
                format!(
                    "{row_count} rows to copy; copying is limited to 200,000 rows. Use Save instead."
                ),
            ));
        }

        let rel = self.fresh_relation(id)?;
        let conn = self.conn()?;
        let all_columns = self.columns(&conn, &rel)?;
        let columns = projection(view, &all_columns)?;
        self.with_view_source(&rel, &all_columns, view, |source| {
            let mut stmt = conn.prepare(&format!("SELECT {} FROM {source}", select_list(&columns)))?;
            let width = columns.len();
            let mut lines = vec![columns.iter().map(|c| tsv_field(&c.name)).collect::<Vec<_>>().join("\t")];
            let rows = stmt.query_map([], |row| {
                (0..width)
                    .map(|i| row.get::<_, Option<String>>(i).map(|v| tsv_field(&v.unwrap_or_default())))
                    .collect::<Result<Vec<_>, _>>()
            })?;
            for row in rows {
                lines.push(row?.join("\t"));
            }
            Ok(lines.join("\n"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::catalog::SortKey;
    use super::super::error::ErrorKind;
    use super::super::test_support::write_fixture;
    use super::super::view::{Filter, FilterOp};
    use super::super::Engine;
    use super::*;

    fn desc() -> Vec<SortKey> {
        vec![SortKey { column: "i".into(), ascending: false }]
    }

    #[test]
    fn export_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(None).unwrap();
        let q = engine.run_query("SELECT range AS i FROM range(10)", "r", None).unwrap();
        for (file, format) in [("out.parquet", ExportFormat::Parquet), ("out.csv", ExportFormat::Csv)] {
            let path = dir.path().join("sub").join(file);
            let path = path.to_string_lossy().to_string();
            engine.export_relation(&q.id, &path, format, &ViewSpec::sorted(&desc())).unwrap();
            let info = engine.open_file(&path).unwrap();
            assert_eq!(info.row_count, 10, "{file}");
            assert_eq!(engine.fetch_rows(&info.id, 0, 1, &ViewSpec::default()).unwrap()[0][0].as_deref(), Some("9"));
        }
    }

    #[test]
    fn export_over_open_source() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_fixture(dir.path(), "t.parquet", "SELECT range AS i FROM range(10)");
        let path = path.to_string_lossy().to_string();
        let engine = Engine::new(None).unwrap();
        let info = engine.open_file(&path).unwrap();
        engine.export_relation(&info.id, &path, ExportFormat::Parquet, &ViewSpec::sorted(&desc())).unwrap();

        assert_eq!(engine.describe_relation(&info.id).unwrap().row_count, 10);
        assert_eq!(engine.fetch_rows(&info.id, 0, 1, &ViewSpec::default()).unwrap()[0][0].as_deref(), Some("9"));
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .filter(|n| n.contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn tsv_copy() {
        let engine = Engine::new(None).unwrap();
        let q = engine
            .run_query(
                "SELECT range AS i, CASE WHEN range = 1 THEN NULL ELSE 'x' || range END AS s FROM range(3)",
                "r",
                None,
            )
            .unwrap();
        let tsv = engine.copy_relation_tsv(&q.id, &ViewSpec::default()).unwrap();
        assert_eq!(tsv, "i\ts\n0\tx0\n1\t\n2\tx2");
    }

    #[test]
    fn export_text_formats_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(None).unwrap();
        let q = engine.run_query("SELECT range AS i, 'a\tb' AS s FROM range(3)", "r", None).unwrap();
        for (file, format) in [("o.tsv", ExportFormat::Tsv), ("o.json", ExportFormat::Json)] {
            let path = dir.path().join(file).to_string_lossy().to_string();
            engine.export_relation(&q.id, &path, format, &ViewSpec::sorted(&desc())).unwrap();
            let info = engine.open_file(&path).unwrap();
            assert_eq!(info.row_count, 3, "{file}");
            let rows = engine.fetch_rows(&info.id, 0, 1, &ViewSpec::default()).unwrap();
            assert_eq!(rows[0], [Some("2".to_string()), Some("a\tb".to_string())], "{file}");
        }
    }

    #[test]
    fn format_from_path() {
        assert!(matches!(ExportFormat::from_path("a.PARQUET"), Some(ExportFormat::Parquet)));
        assert!(matches!(ExportFormat::from_path("a.csv"), Some(ExportFormat::Csv)));
        assert!(matches!(ExportFormat::from_path("a.tsv"), Some(ExportFormat::Tsv)));
        assert!(matches!(ExportFormat::from_path("a.json"), Some(ExportFormat::Json)));
        assert!(ExportFormat::from_path("a.xlsx").is_none());
    }

    #[test]
    fn tsv_copy_quotes_special_values() {
        let engine = Engine::new(None).unwrap();
        let q = engine
            .run_query("SELECT 'a\tb' AS x, 'line1\nline2' AS y, 'say \"hi\"' AS z", "r", None)
            .unwrap();
        let tsv = engine.copy_relation_tsv(&q.id, &ViewSpec::default()).unwrap();
        assert_eq!(tsv, "x\ty\tz\n\"a\tb\"\t\"line1\nline2\"\t\"say \"\"hi\"\"\"");
    }

    #[test]
    fn tsv_limit() {
        let engine = Engine::new(None).unwrap();
        let q = engine.run_query("SELECT range AS i FROM range(200001)", "r", None).unwrap();
        let err = engine.copy_relation_tsv(&q.id, &ViewSpec::default()).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unsupported);
        assert!(err.message.contains("200,000"), "{}", err.message);
    }

    /// `s in ["v1"]`, columns `[s, i]`, sorted by `i` descending.
    fn v1_view() -> ViewSpec {
        ViewSpec {
            sort: desc(),
            filters: vec![Filter { column: "s".into(), op: FilterOp::In { values: vec![Some("v1".into())] } }],
            search: None,
            columns: Some(vec!["s".into(), "i".into()]),
        }
    }

    fn v_fixture(engine: &Engine) -> String {
        let sql = "SELECT range AS i, 'v' || (range % 3) AS s, range * 2 AS other FROM range(10)";
        engine.run_query(sql, "r", None).unwrap().id
    }

    #[test]
    fn export_filtered_projected() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(None).unwrap();
        let id = v_fixture(&engine);
        for (file, format) in [("o.parquet", ExportFormat::Parquet), ("o.csv", ExportFormat::Csv)] {
            let path = dir.path().join(file).to_string_lossy().to_string();
            engine.export_relation(&id, &path, format, &v1_view()).unwrap();
            let info = engine.open_file(&path).unwrap();
            let names: Vec<_> = info.columns.iter().map(|c| c.name.as_str()).collect();
            assert_eq!(names, ["s", "i"], "{file}");
            assert_eq!(info.row_count, 3, "{file}");
            let rows = engine.fetch_rows(&info.id, 0, 1, &ViewSpec::default()).unwrap();
            assert_eq!(rows[0], [Some("v1".to_string()), Some("7".to_string())], "{file}");
        }
    }

    #[test]
    fn tsv_filtered_projected() {
        let engine = Engine::new(None).unwrap();
        let id = v_fixture(&engine);
        let tsv = engine.copy_relation_tsv(&id, &v1_view()).unwrap();
        assert_eq!(tsv, "s\ti\nv1\t7\nv1\t4\nv1\t1");
    }

    #[test]
    fn tsv_limit_counts_filtered_rows() {
        let engine = Engine::new(None).unwrap();
        let q = engine.run_query("SELECT range AS i FROM range(300000)", "r", None).unwrap();
        let view = ViewSpec {
            filters: vec![Filter {
                column: "i".into(),
                op: FilterOp::Between { min: None, max: Some("9".into()) },
            }],
            ..Default::default()
        };
        let tsv = engine.copy_relation_tsv(&q.id, &view).unwrap();
        assert_eq!(tsv.lines().count(), 11);
    }
}
