//! Tauri commands for the data engine. Each one runs the engine call on a
//! blocking thread so long queries never stall the UI.

use crate::engine::error::{EngineError, EngineResult, ErrorKind};
use crate::engine::export::ExportFormat;
use crate::engine::inspect::RowDetail;
use crate::engine::parquet_details::ParquetDetails;
use crate::engine::query::QueryTarget;
use crate::engine::stats::{ColumnStats, HistogramData, ValueCount};
use crate::engine::view::ViewSpec;
use crate::engine::{Engine, RelationInfo};
use std::collections::HashMap;
use std::sync::Arc;
use tauri::State;

type EngineState<'a> = State<'a, Arc<Engine>>;

async fn blocking<T, F>(engine: &EngineState<'_>, f: F) -> EngineResult<T>
where
    T: Send + 'static,
    F: FnOnce(&Engine) -> EngineResult<T> + Send + 'static,
{
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || f(&engine))
        .await
        .map_err(|e| EngineError::new(ErrorKind::Io, e.to_string()))?
}

#[tauri::command]
pub async fn open_file(engine: EngineState<'_>, path: String) -> EngineResult<RelationInfo> {
    blocking(&engine, move |e| e.open_file(&path)).await
}

#[tauri::command]
pub async fn run_query(
    engine: EngineState<'_>,
    sql: String,
    run_id: String,
    target: Option<QueryTarget>,
) -> EngineResult<RelationInfo> {
    blocking(&engine, move |e| e.run_query(&sql, &run_id, target)).await
}

#[tauri::command]
pub async fn cancel_query(engine: EngineState<'_>, run_id: String) -> EngineResult<()> {
    blocking(&engine, move |e| e.cancel_query(&run_id)).await
}

#[tauri::command]
pub async fn describe_relation(engine: EngineState<'_>, id: String) -> EngineResult<RelationInfo> {
    blocking(&engine, move |e| e.describe_relation(&id)).await
}

#[tauri::command]
pub async fn rename_relation(
    engine: EngineState<'_>,
    id: String,
    name: String,
) -> EngineResult<RelationInfo> {
    blocking(&engine, move |e| e.rename_relation(&id, &name)).await
}

#[tauri::command]
pub async fn close_relation(engine: EngineState<'_>, id: String) -> EngineResult<()> {
    blocking(&engine, move |e| e.close_relation(&id)).await
}

#[tauri::command]
pub async fn fetch_rows(
    engine: EngineState<'_>,
    id: String,
    offset: u64,
    limit: u64,
    view: ViewSpec,
) -> EngineResult<Vec<Vec<Option<String>>>> {
    blocking(&engine, move |e| e.fetch_rows(&id, offset, limit, &view)).await
}

#[tauri::command]
pub async fn count_rows(engine: EngineState<'_>, id: String, view: ViewSpec) -> EngineResult<u64> {
    blocking(&engine, move |e| e.count_rows(&id, &view)).await
}

#[tauri::command]
pub async fn relation_stats(
    engine: EngineState<'_>,
    id: String,
    view: ViewSpec,
) -> EngineResult<HashMap<String, ColumnStats>> {
    blocking(&engine, move |e| e.relation_stats(&id, &view)).await
}

#[tauri::command]
pub async fn column_histogram(
    engine: EngineState<'_>,
    id: String,
    column: String,
    bins: Option<u32>,
    view: ViewSpec,
) -> EngineResult<HistogramData> {
    blocking(&engine, move |e| e.column_histogram(&id, &column, bins, &view)).await
}

#[tauri::command]
pub async fn column_values(
    engine: EngineState<'_>,
    id: String,
    column: String,
    view: ViewSpec,
    prefix: Option<String>,
    limit: Option<u32>,
) -> EngineResult<Vec<ValueCount>> {
    blocking(&engine, move |e| e.column_values(&id, &column, &view, prefix.as_deref(), limit)).await
}

#[tauri::command]
pub async fn row_detail(
    engine: EngineState<'_>,
    id: String,
    view: ViewSpec,
    index: u64,
) -> EngineResult<RowDetail> {
    blocking(&engine, move |e| e.row_detail(&id, &view, index)).await
}

#[tauri::command]
pub async fn parquet_details(engine: EngineState<'_>, id: String) -> EngineResult<ParquetDetails> {
    blocking(&engine, move |e| e.parquet_details(&id)).await
}

#[tauri::command]
pub async fn export_relation(
    engine: EngineState<'_>,
    id: String,
    path: String,
    format: Option<ExportFormat>,
    view: ViewSpec,
) -> EngineResult<()> {
    let format = format.or_else(|| ExportFormat::from_path(&path)).ok_or_else(|| {
        EngineError::new(
            ErrorKind::Unsupported,
            "Choose a file name ending in .parquet, .csv, .tsv or .json",
        )
    })?;
    blocking(&engine, move |e| e.export_relation(&id, &path, format, &view)).await
}

#[tauri::command]
pub async fn copy_relation_tsv(
    engine: EngineState<'_>,
    id: String,
    view: ViewSpec,
) -> EngineResult<String> {
    blocking(&engine, move |e| e.copy_relation_tsv(&id, &view)).await
}

#[tauri::command]
pub async fn reset_engine(engine: EngineState<'_>) -> EngineResult<()> {
    blocking(&engine, |e| e.reset()).await
}
