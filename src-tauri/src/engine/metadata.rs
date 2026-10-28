use serde::Serialize;

/// File-level metadata shown in the status bar. Filled in by `file_meta`.
#[derive(Debug, Clone, Serialize)]
pub struct FileMeta {}
