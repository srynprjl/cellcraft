//! Reading and writing Jupyter `.ipynb` notebooks.
//!
//! The codec converts between [`Notebook`] and raw `serde_json::Value`. Everything Jupyter may
//! store that CellCraft does not model itself — cell `extra` keys (such as `attachments`), unknown
//! output types, unknown mime bundles, notebook metadata, `kernelspec`, `language_info` — is kept
//! verbatim, so a save never silently drops information and the file still opens in JupyterLab.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::core::cell::{Cell, CellId, CellKind, MimeBundle, Output};
use crate::core::notebook::{Notebook, NBFORMAT, NBFORMAT_MINOR};

/// Errors produced while loading or saving a notebook. Every variant carries the file path so the
/// UI can show an actionable message instead of panicking on a malformed file.
#[derive(Debug, thiserror::Error)]
pub enum IpynbError {
    #[error("could not read {path}: {source}")]
    Read {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("could not write {path}: {source}")]
    Write {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{path} is not valid notebook JSON: {source}")]
    Json {
        path: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("{path} is not a notebook CellCraft can open: {reason}")]
    Invalid { path: String, reason: String },
    #[error("{path}: nbformat {version} is newer than the supported nbformat 4")]
    Unsupported { path: String, version: u32 },
}

impl IpynbError {
    fn invalid(path: &Path, reason: impl Into<String>) -> Self {
        Self::Invalid {
            path: path.display().to_string(),
            reason: reason.into(),
        }
    }
}

/// Serialise a notebook to indented JSON with a trailing newline.
pub fn to_bytes(notebook: &Notebook) -> Result<Vec<u8>, IpynbError> {
    let mut bytes = serde_json::to_vec_pretty(&to_value(notebook)).map_err(|source| {
        IpynbError::Json {
            path: notebook.display_path(),
            source,
        }
    })?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Convert the document model to the `.ipynb` JSON representation.
pub fn to_value(notebook: &Notebook) -> Value {
    // nbformat 4.5 introduced mandatory cell ids; earlier minors have no such field.
    let write_ids = notebook.nbformat_minor() >= 5;
    let cells = notebook
        .cells()
        .iter()
        .map(|cell| cell_to_value(cell, write_ids))
        .collect::<Vec<_>>();
    let mut root = Map::new();
    root.insert("cells".into(), Value::Array(cells));
    root.insert(
        "metadata".into(),
        Value::Object(notebook.metadata().clone()),
    );
    root.insert("nbformat".into(), Value::from(notebook.nbformat()));
    root.insert(
        "nbformat_minor".into(),
        Value::from(notebook.nbformat_minor()),
    );
    for (key, value) in notebook.extra() {
        if !matches!(
            key.as_str(),
            "cells" | "metadata" | "nbformat" | "nbformat_minor"
        ) {
            root.insert(key.clone(), value.clone());
        }
    }
    Value::Object(root)
}

fn cell_to_value(cell: &Cell, write_id: bool) -> Value {
    let mut map = Map::new();
    if write_id {
        map.insert("id".into(), Value::String(cell.ipynb_id.clone()));
    }
    map.insert(
        "cell_type".into(),
        Value::String(cell.kind.as_ipynb().to_owned()),
    );
    for (key, value) in &cell.extra {
        // Attachments hold mime bundles, which Jupyter writes with split text values.
        let value = if key == "attachments" {
            attachments_to_value(value)
        } else {
            value.clone()
        };
        map.entry(key.clone()).or_insert(value);
    }
    map.insert(
        "metadata".into(),
        Value::Object(cell.metadata.clone()),
    );
    map.insert("source".into(), source_to_json(&cell.source));
    if cell.is_code() {
        map.insert(
            "execution_count".into(),
            match cell.execution_count {
                Some(count) => Value::from(count),
                None => Value::Null,
            },
        );
        map.insert(
            "outputs".into(),
            Value::Array(cell.outputs.iter().map(output_to_value).collect()),
        );
    }
    Value::Object(map)
}

fn output_to_value(output: &Output) -> Value {
    let mut map = Map::new();
    match output {
        Output::Stream { name, text } => {
            map.insert("output_type".into(), Value::String("stream".into()));
            map.insert("name".into(), Value::String(name.clone()));
            map.insert("text".into(), source_to_json(text));
        }
        Output::DisplayData { data, metadata } => {
            map.insert("output_type".into(), Value::String("display_data".into()));
            map.insert("data".into(), Value::Object(split_text_mimes(data)));
            map.insert("metadata".into(), Value::Object(metadata.clone()));
        }
        Output::ExecuteResult {
            data,
            metadata,
            execution_count,
        } => {
            map.insert("output_type".into(), Value::String("execute_result".into()));
            map.insert("data".into(), Value::Object(split_text_mimes(data)));
            map.insert("metadata".into(), Value::Object(metadata.clone()));
            map.insert(
                "execution_count".into(),
                match execution_count {
                    Some(count) => Value::from(*count),
                    None => Value::Null,
                },
            );
        }
        Output::Error {
            ename,
            evalue,
            traceback,
        } => {
            map.insert("output_type".into(), Value::String("error".into()));
            map.insert("ename".into(), Value::String(ename.clone()));
            map.insert("evalue".into(), Value::String(evalue.clone()));
            map.insert(
                "traceback".into(),
                Value::Array(
                    traceback
                        .iter()
                        .map(|line| Value::String(line.clone()))
                        .collect(),
                ),
            );
        }
        Output::Unknown(value) => return value.clone(),
    }
    Value::Object(map)
}

/// Mime types Jupyter stores as an array of lines rather than one string.
fn is_split_mime(mime: &str) -> bool {
    mime.starts_with("text/")
        || mime == "application/javascript"
        || mime == "image/svg+xml"
}

/// Split text mime values the way nbformat's writer does. Non-string values (a JSON payload, or
/// an array the kernel already split) are left untouched.
fn split_text_mimes(bundle: &MimeBundle) -> MimeBundle {
    bundle
        .iter()
        .map(|(mime, value)| {
            let value = match value.as_str() {
                Some(text) if is_split_mime(mime) => source_to_json(text),
                _ => value.clone(),
            };
            (mime.clone(), value)
        })
        .collect()
}

fn attachments_to_value(value: &Value) -> Value {
    let Some(attachments) = value.as_object() else {
        return value.clone();
    };
    Value::Object(
        attachments
            .iter()
            .map(|(name, bundle)| {
                let bundle = match bundle.as_object() {
                    Some(bundle) => Value::Object(split_text_mimes(bundle)),
                    None => bundle.clone(),
                };
                (name.clone(), bundle)
            })
            .collect(),
    )
}

/// nbformat stores sources as an array of lines that keep their newlines, except the last.
fn source_to_json(source: &str) -> Value {
    if source.is_empty() {
        return Value::Array(Vec::new());
    }
    Value::Array(
        source
            .split_inclusive('\n')
            .map(|line| Value::String(line.to_owned()))
            .collect(),
    )
}

fn source_from_json(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(lines)) => lines
            .iter()
            .filter_map(Value::as_str)
            .collect::<String>(),
        _ => String::new(),
    }
}

/// Build a notebook from parsed JSON. `notebook_id` is the session-scoped id.
pub fn from_value(
    value: Value,
    notebook_id: u64,
    path: Option<PathBuf>,
) -> Result<Notebook, IpynbError> {
    let display = path
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "<memory>".to_owned());
    let path_ref = PathBuf::from(&display);
    let Value::Object(root) = value else {
        return Err(IpynbError::invalid(&path_ref, "the root value is not an object"));
    };

    let nbformat = root.get("nbformat").and_then(Value::as_u64).ok_or_else(|| {
        IpynbError::invalid(&path_ref, "missing the required `nbformat` field")
    })? as u32;
    let nbformat_minor = root
        .get("nbformat_minor")
        .and_then(Value::as_u64)
        .unwrap_or(if nbformat >= NBFORMAT { NBFORMAT_MINOR as u64 } else { 0 })
        as u32;

    if nbformat > NBFORMAT {
        return Err(IpynbError::Unsupported {
            path: display,
            version: nbformat,
        });
    }

    let metadata = root
        .get("metadata")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let extra = root
        .iter()
        .filter(|(key, _)| {
            !matches!(
                key.as_str(),
                "cells" | "metadata" | "nbformat" | "nbformat_minor" | "worksheets"
            )
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect::<Map<_, _>>();

    let mut next_id: CellId = 1;
    let cells = if nbformat >= NBFORMAT {
        let raw_cells = root
            .get("cells")
            .and_then(Value::as_array)
            .ok_or_else(|| IpynbError::invalid(&path_ref, "missing the `cells` array"))?;
        parse_cells(raw_cells, &mut next_id, &path_ref)?
    } else {
        parse_v3_cells(&root, &mut next_id, &path_ref)?
    };

    let mut notebook = Notebook::from_parts(
        notebook_id,
        cells,
        metadata,
        extra,
        nbformat,
        nbformat_minor,
        path,
    );
    if notebook.is_empty() {
        notebook.insert(CellKind::Code, 0);
    }
    notebook.mark_clean();
    Ok(notebook)
}

fn parse_cells(
    raw_cells: &[Value],
    next_id: &mut CellId,
    path: &Path,
) -> Result<Vec<Cell>, IpynbError> {
    raw_cells
        .iter()
        .map(|raw| parse_cell(raw, next_id, path))
        .collect()
}

fn parse_cell(raw: &Value, next_id: &mut CellId, path: &Path) -> Result<Cell, IpynbError> {
    let Value::Object(cell) = raw else {
        return Err(IpynbError::invalid(path, "a cell is not an object"));
    };
    let cell_type = cell
        .get("cell_type")
        .and_then(Value::as_str)
        .ok_or_else(|| IpynbError::invalid(path, "a cell has no `cell_type`"))?;
    let kind = CellKind::from_ipynb(cell_type).ok_or_else(|| {
        IpynbError::invalid(path, format!("unsupported cell type `{cell_type}`"))
    })?;

    let id = *next_id;
    *next_id += 1;

    let mut parsed = Cell::new(id, kind);
    if let Some(stored) = cell.get("id").and_then(Value::as_str) {
        if !stored.is_empty() {
            parsed.ipynb_id = stored.to_owned();
        }
    }
    parsed.source = source_from_json(cell.get("source"));
    parsed.metadata = cell
        .get("metadata")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    if kind == CellKind::Code {
        parsed.execution_count = cell
            .get("execution_count")
            .and_then(Value::as_u64)
            .map(|count| count as u32);
        if let Some(outputs) = cell.get("outputs").and_then(Value::as_array) {
            parsed.outputs = outputs.iter().map(parse_output).collect();
        }
    }

    for (key, value) in cell {
        if !matches!(
            key.as_str(),
            "cell_type" | "source" | "metadata" | "outputs" | "execution_count" | "id"
        ) {
            parsed.extra.insert(key.clone(), value.clone());
        }
    }
    Ok(parsed)
}

fn mime_bundle(value: Option<&Value>) -> MimeBundle {
    value.and_then(Value::as_object).cloned().unwrap_or_default()
}

fn string_field(map: &Map<String, Value>, key: &str, default: &str) -> String {
    map.get(key)
        .and_then(Value::as_str)
        .unwrap_or(default)
        .to_owned()
}

fn parse_output(raw: &Value) -> Output {
    let Some(output) = raw.as_object() else {
        return Output::Unknown(raw.clone());
    };
    let output_type = output
        .get("output_type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match output_type {
        "stream" => Output::Stream {
            name: string_field(output, "name", "stdout"),
            text: source_from_json(output.get("text")),
        },
        // nbformat 3 wrote `pyout`/`pyerr`; treat them as their v4 equivalents.
        "display_data" | "execute_result" | "pyout" => {
            let data = mime_bundle(output.get("data"));
            let metadata = mime_bundle(output.get("metadata"));
            if output_type == "display_data" {
                Output::DisplayData { data, metadata }
            } else {
                Output::ExecuteResult {
                    data,
                    metadata,
                    execution_count: output
                        .get("execution_count")
                        .and_then(Value::as_u64)
                        .map(|count| count as u32),
                }
            }
        }
        "error" | "pyerr" => {
            let traceback = match output.get("traceback") {
                Some(Value::Array(lines)) => lines
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
                Some(Value::String(text)) => text.lines().map(str::to_owned).collect(),
                _ => Vec::new(),
            };
            Output::Error {
                ename: string_field(output, "ename", "Error"),
                evalue: string_field(output, "evalue", ""),
                traceback,
            }
        }
        _ => Output::Unknown(raw.clone()),
    }
}

/// nbformat 3 notebooks keep cells inside `worksheets` and call code cells' source `input`.
fn parse_v3_cells(
    root: &Map<String, Value>,
    next_id: &mut CellId,
    path: &Path,
) -> Result<Vec<Cell>, IpynbError> {
    let worksheets = root
        .get("worksheets")
        .and_then(Value::as_array)
        .ok_or_else(|| IpynbError::invalid(path, "nbformat 3 notebook has no `worksheets`"))?;
    let mut cells = Vec::new();
    for worksheet in worksheets {
        let Some(worksheet_cells) = worksheet.get("cells").and_then(Value::as_array) else {
            continue;
        };
        for raw in worksheet_cells {
            let Some(cell) = raw.as_object() else {
                continue;
            };
            let cell_type = cell
                .get("cell_type")
                .and_then(Value::as_str)
                .unwrap_or("code");
            let id = *next_id;
            *next_id += 1;
            let mut parsed = match cell_type {
                "heading" => {
                    let level = cell.get("level").and_then(Value::as_u64).unwrap_or(1);
                    let text = source_from_json(cell.get("source").or_else(|| cell.get("text")));
                    let mut cell = Cell::new(id, CellKind::Markdown);
                    cell.source = format!("{} {}", "#".repeat(level as usize), text);
                    cell
                }
                "markdown" => {
                    let mut parsed_cell = Cell::new(id, CellKind::Markdown);
                    parsed_cell.source = source_from_json(cell.get("source"));
                    parsed_cell
                }
                "raw" => {
                    let mut parsed_cell = Cell::new(id, CellKind::Raw);
                    parsed_cell.source = source_from_json(cell.get("source"));
                    parsed_cell
                }
                _ => {
                    let mut parsed_cell = Cell::new(id, CellKind::Code);
                    parsed_cell.source = source_from_json(cell.get("input"));
                    parsed_cell.execution_count = cell_execution_count(raw);
                    if let Some(outputs) = cell.get("outputs").and_then(Value::as_array) {
                        parsed_cell.outputs = outputs.iter().map(parse_output).collect();
                    }
                    parsed_cell
                }
            };
            parsed.metadata = cell
                .get("metadata")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            cells.push(parsed);
        }
    }
    Ok(cells)
}

fn cell_execution_count(raw: &Value) -> Option<u32> {
    raw.get("prompt_number")
        .or_else(|| raw.get("execution_count"))
        .and_then(Value::as_u64)
        .map(|count| count as u32)
}

/// Load a notebook from disk.
pub fn load(path: &Path, notebook_id: u64) -> Result<Notebook, IpynbError> {
    let bytes = std::fs::read(path).map_err(|source| IpynbError::Read {
        path: path.display().to_string(),
        source,
    })?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|source| IpynbError::Json {
        path: path.display().to_string(),
        source,
    })?;
    from_value(value, notebook_id, Some(path.to_path_buf()))
}

/// Save a notebook atomically (temporary file + rename in the same directory).
pub fn save(path: &Path, notebook: &Notebook) -> Result<(), IpynbError> {
    let bytes = to_bytes(notebook)?;
    crate::storage::atomic_write(path, &bytes).map_err(|source| IpynbError::Write {
        path: path.display().to_string(),
        source,
    })
}

/// Save a pre-serialised snapshot, used by the background saver.
pub fn save_value(path: &Path, value: &Value) -> Result<(), IpynbError> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(|source| IpynbError::Json {
        path: path.display().to_string(),
        source,
    })?;
    bytes.push(b'\n');
    crate::storage::atomic_write(path, &bytes).map_err(|source| IpynbError::Write {
        path: path.display().to_string(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_notebook() -> Notebook {
        let mut notebook = Notebook::new(7);
        notebook.cells_mut().clear();
        let code = notebook.insert(CellKind::Code, 0);
        let cell = notebook.cell_by_id_mut(code).unwrap();
        cell.source = "import math\nmath.pi".into();
        cell.execution_count = Some(3);
        cell.metadata
            .insert("collapsed".into(), Value::Bool(false));
        cell.push_output(Output::stream("stdout", "hello\n"));
        cell.push_output(Output::ExecuteResult {
            data: Map::from_iter([(
                "text/plain".into(),
                Value::String("3.141592653589793".into()),
            )]),
            metadata: Map::from_iter([("needs_background".into(), Value::String("light".into()))]),
            execution_count: Some(3),
        });
        notebook.insert(CellKind::Markdown, 1);
        notebook.cell_mut(1).unwrap().source = "# Title\n\nSome *text*.".into();
        notebook.insert(CellKind::Raw, 2);
        notebook.cell_mut(2).unwrap().source = "<raw>".into();
        notebook.metadata_mut().insert(
            "custom".into(),
            Value::Object(Map::from_iter([("k".into(), Value::from(1))])),
        );
        notebook
    }

    #[test]
    fn round_trip_preserves_cells_metadata_and_outputs() {
        let notebook = sample_notebook();
        let value = to_value(&notebook);
        let restored = from_value(value, 7, None).expect("round trip");

        assert_eq!(restored.len(), 3);
        assert_eq!(restored.cells()[0].kind, CellKind::Code);
        assert_eq!(restored.cells()[0].source, "import math\nmath.pi");
        assert_eq!(restored.cells()[0].execution_count, Some(3));
        assert_eq!(restored.cells()[0].outputs.len(), 2);
        assert_eq!(
            restored.cells()[0].outputs[0],
            Output::stream("stdout", "hello\n")
        );
        assert_eq!(restored.cells()[1].kind, CellKind::Markdown);
        assert_eq!(restored.cells()[2].kind, CellKind::Raw);
        assert_eq!(restored.metadata().get("custom").unwrap()["k"], 1);
        assert_eq!(restored.nbformat(), NBFORMAT);
        assert!(!restored.is_dirty());
    }

    #[test]
    fn source_is_written_as_jupyter_line_array() {
        let value = source_to_json("a = 1\nb = 2");
        assert_eq!(
            value,
            Value::Array(vec![
                Value::String("a = 1\n".into()),
                Value::String("b = 2".into())
            ])
        );
        assert_eq!(source_from_json(Some(&value)), "a = 1\nb = 2");
        assert_eq!(source_to_json(""), Value::Array(Vec::new()));
    }

    #[test]
    fn accepts_string_sources_and_v3_notebooks() {
        let raw = serde_json::json!({
            "nbformat": 3,
            "nbformat_minor": 0,
            "metadata": {"name": "old"},
            "worksheets": [{"cells": [
                {"cell_type": "heading", "level": 2, "source": ["Overview"]},
                {"cell_type": "markdown", "source": "hello"},
                {"cell_type": "code", "input": "1 + 1", "prompt_number": 4,
                 "outputs": [{"output_type": "pyout", "text": "2", "prompt_number": 4}]}
            ]}]
        });
        let notebook = from_value(raw, 1, None).expect("v3 notebook");
        assert_eq!(notebook.len(), 3);
        assert_eq!(notebook.cells()[0].source, "## Overview");
        assert_eq!(notebook.cells()[0].kind, CellKind::Markdown);
        assert_eq!(notebook.cells()[2].source, "1 + 1");
        assert_eq!(notebook.cells()[2].execution_count, Some(4));
        assert_eq!(notebook.cells()[2].outputs.len(), 1);
    }

    #[test]
    fn unknown_output_types_and_cell_keys_survive_a_save() {
        let raw = serde_json::json!({
            "nbformat": 4,
            "nbformat_minor": 5,
            "metadata": {},
            "cells": [{
                "cell_type": "markdown",
                "source": ["![img](attachment:a.png)"],
                "metadata": {},
                "attachments": {"a.png": {"image/png": "AAAA"}},
                "outputs": [],
                "custom_future_key": true
            }, {
                "cell_type": "code",
                "source": ["x"],
                "metadata": {},
                "execution_count": 1,
                "outputs": [{"output_type": "hologram", "payload": 42}]
            }]
        });
        let notebook = from_value(raw, 1, None).expect("notebook");
        let saved = to_value(&notebook);
        let cells = saved["cells"].as_array().unwrap();
        assert_eq!(cells[0]["attachments"]["a.png"]["image/png"], "AAAA");
        assert_eq!(cells[0]["custom_future_key"], true);
        assert_eq!(cells[1]["outputs"][0]["output_type"], "hologram");
        assert_eq!(cells[1]["outputs"][0]["payload"], 42);
    }

    #[test]
    fn malformed_and_unsupported_files_report_clear_errors() {
        let missing_cells = serde_json::json!({"nbformat": 4, "metadata": {}});
        let error = from_value(missing_cells, 1, Some(PathBuf::from("a.ipynb")))
            .expect_err("missing cells must fail");
        assert!(error.to_string().contains("cells"), "{error}");

        let future = serde_json::json!({"nbformat": 5, "cells": [], "metadata": {}});
        let error =
            from_value(future, 1, Some(PathBuf::from("b.ipynb"))).expect_err("nbformat 5");
        assert!(error.to_string().contains("newer"), "{error}");

        let bad_type = serde_json::json!({
            "nbformat": 4, "metadata": {},
            "cells": [{"cell_type": "sql", "source": ""}]
        });
        let error = from_value(bad_type, 1, Some(PathBuf::from("c.ipynb")))
            .expect_err("unknown cell type");
        assert!(error.to_string().contains("sql"), "{error}");
    }

    #[test]
    fn invalid_json_is_reported_with_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broken.ipynb");
        std::fs::write(&path, b"{not json").unwrap();
        let error = load(&path, 1).expect_err("invalid json");
        let message = error.to_string();
        assert!(message.contains("broken.ipynb"), "{message}");
        assert!(message.contains("JSON"), "{message}");
    }

    #[test]
    fn cell_ids_are_stored_preserved_and_never_duplicated() {
        let mut notebook = sample_notebook();
        let original = notebook.cells()[0].ipynb_id.clone();

        let value = to_value(&notebook);
        assert_eq!(value["cells"][0]["id"], original.as_str());

        let restored = from_value(value, 2, None).expect("round trip");
        assert_eq!(restored.cells()[0].ipynb_id, original);

        let copy = notebook.duplicate(0).unwrap();
        assert_ne!(notebook.cells()[copy].ipynb_id, original);

        // nbformat 4.4 has no cell ids, so a 4.4 notebook must not gain one.
        notebook.set_format(4, 4);
        assert!(to_value(&notebook)["cells"][0].get("id").is_none());
    }

    #[test]
    fn outputs_use_the_line_arrays_jupyter_writes() {
        let mut notebook = Notebook::new(1);
        notebook.cells_mut().clear();
        let code = notebook.insert(CellKind::Code, 0);
        let cell = notebook.cell_by_id_mut(code).unwrap();
        cell.push_output(Output::stream("stdout", "first\nsecond\n"));
        cell.push_output(Output::ExecuteResult {
            data: Map::from_iter([(
                "text/plain".into(),
                Value::String("41\n42".into()),
            )]),
            metadata: Map::new(),
            execution_count: Some(1),
        });

        let value = to_value(&notebook);
        let outputs = value["cells"][0]["outputs"].as_array().unwrap();
        assert_eq!(
            outputs[0]["text"],
            serde_json::json!(["first\n", "second\n"])
        );
        assert_eq!(
            outputs[1]["data"]["text/plain"],
            serde_json::json!(["41\n", "42"])
        );

        // The loader puts the lines back together for the document model.
        let restored = from_value(value, 1, None).expect("round trip");
        assert_eq!(
            restored.cells()[0].outputs[0],
            Output::stream("stdout", "first\nsecond\n")
        );
    }

    #[test]
    fn unknown_top_level_keys_survive_a_save() {
        let raw = serde_json::json!({
            "nbformat": 4,
            "nbformat_minor": 5,
            "metadata": {"kernelspec": {"name": "python3"}},
            "cellcraft_root": {"kept": true},
            "cells": [{"cell_type": "code", "id": "abc123", "source": [], "metadata": {},
                       "execution_count": null, "outputs": []}]
        });
        let notebook = from_value(raw, 1, None).expect("notebook");
        let saved = to_value(&notebook);
        assert_eq!(saved["cellcraft_root"]["kept"], true);
        assert_eq!(saved["cells"][0]["id"], "abc123");
    }

    #[test]
    fn save_then_load_round_trips_through_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nb.ipynb");
        let mut notebook = sample_notebook();
        save(&path, &notebook).expect("save");
        let restored = load(&path, 9).expect("load");
        assert_eq!(restored.len(), notebook.len());
        assert_eq!(restored.cells()[0].source, notebook.cells()[0].source);
        assert_eq!(restored.path(), Some(path.as_path()));
        assert!(!restored.is_dirty());

        // Saving again must not leave temporary files behind.
        notebook.mark_dirty();
        save(&path, &notebook).expect("re-save");
        let leftovers = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp"))
            .count();
        assert_eq!(leftovers, 0);
    }
}
