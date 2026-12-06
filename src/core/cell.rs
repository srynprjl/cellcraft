use serde_json::{Map, Value};

/// Stable identity of a cell inside one notebook.
///
/// Outputs, kernel messages and UI focus are keyed by this id, so ids survive reordering,
/// duplication and undo. Ids are allocated by [`crate::core::notebook::Notebook`].
pub type CellId = u64;

/// A Jupyter cell type. The `.ipynb` names are `code`, `markdown` and `raw`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CellKind {
    Code,
    Markdown,
    Raw,
}

impl CellKind {
    pub const ALL: [Self; 3] = [Self::Code, Self::Markdown, Self::Raw];

    pub fn as_ipynb(self) -> &'static str {
        match self {
            Self::Code => "code",
            Self::Markdown => "markdown",
            Self::Raw => "raw",
        }
    }

    pub fn from_ipynb(value: &str) -> Option<Self> {
        match value {
            "code" => Some(Self::Code),
            "markdown" => Some(Self::Markdown),
            "raw" => Some(Self::Raw),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Code => "Code",
            Self::Markdown => "Markdown",
            Self::Raw => "Raw",
        }
    }

    /// Language id passed to the syntax highlighter.
    pub fn syntax_language(self) -> &'static str {
        match self {
            Self::Code => "py",
            Self::Markdown => "markdown",
            Self::Raw => "txt",
        }
    }
}

/// A Jupyter mime bundle: mime type → payload. `serde_json` keeps the file's key order.
pub type MimeBundle = Map<String, Value>;

/// One captured output of a code cell.
#[derive(Debug, Clone, PartialEq)]
pub enum Output {
    /// `stream` output: stdout (`name == "stdout"`) or stderr.
    Stream { name: String, text: String },
    /// `display_data`: a rich bundle with no execution count.
    DisplayData {
        data: MimeBundle,
        metadata: Map<String, Value>,
    },
    /// `execute_result`: the cell expression's value.
    ExecuteResult {
        data: MimeBundle,
        metadata: Map<String, Value>,
        execution_count: Option<u32>,
    },
    /// `error`: ename/evalue/traceback exactly as the kernel sent them.
    Error {
        ename: String,
        evalue: String,
        traceback: Vec<String>,
    },
    /// An output type CellCraft does not model yet, kept verbatim so saving keeps it.
    Unknown(Value),
}

impl Output {
    pub fn stream(name: impl Into<String>, text: impl Into<String>) -> Self {
        Self::Stream {
            name: name.into(),
            text: text.into(),
        }
    }

    pub fn is_stream_named(&self, stream: &str) -> bool {
        matches!(self, Self::Stream { name, .. } if name == stream)
    }

    pub fn data(&self) -> Option<&MimeBundle> {
        match self {
            Self::DisplayData { data, .. } | Self::ExecuteResult { data, .. } => Some(data),
            _ => None,
        }
    }

    pub fn execution_count(&self) -> Option<u32> {
        match self {
            Self::ExecuteResult { execution_count, .. } => *execution_count,
            _ => None,
        }
    }

    /// Traceback lines joined for display/copying.
    pub fn traceback_text(&self) -> String {
        match self {
            Self::Error {
                ename,
                evalue,
                traceback,
            } => {
                if traceback.is_empty() {
                    format!("{ename}: {evalue}")
                } else {
                    traceback.join("\n")
                }
            }
            _ => String::new(),
        }
    }

    /// A single-line description, used by collapsed-output summaries.
    pub fn summary(&self) -> String {
        match self {
            Self::Stream { text, .. } => crate::utils::truncate(text.trim(), 80),
            Self::DisplayData { data, .. } | Self::ExecuteResult { data, .. } => {
                let first = data.keys().next().cloned().unwrap_or_default();
                format!("{first} output")
            }
            Self::Error { ename, evalue, .. } => {
                format!("{ename}: {}", crate::utils::truncate(evalue, 60))
            }
            Self::Unknown(value) => {
                let kind = value
                    .get("output_type")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                format!("{kind} output")
            }
        }
    }
}

/// One notebook cell.
#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    /// Session-scoped identity used by the UI and the kernel event map.
    pub id: CellId,
    /// The `id` nbformat 4.5 stores in the file. Unlike [`Self::id`] this survives save and
    /// reload, so Jupyter does not have to invent a new one on every open.
    pub ipynb_id: String,
    pub kind: CellKind,
    pub source: String,
    /// Cell metadata preserved verbatim across load/save.
    pub metadata: Map<String, Value>,
    pub outputs: Vec<Output>,
    pub execution_count: Option<u32>,
    /// Keys CellCraft does not model (e.g. `attachments`), kept so saving round-trips them.
    pub extra: Map<String, Value>,
}

impl Cell {
    pub fn new(id: CellId, kind: CellKind) -> Self {
        Self {
            id,
            ipynb_id: uuid::Uuid::new_v4().to_string(),
            kind,
            source: String::new(),
            metadata: Map::new(),
            outputs: Vec::new(),
            execution_count: None,
            extra: Map::new(),
        }
    }

    pub fn with_source(id: CellId, kind: CellKind, source: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            ..Self::new(id, kind)
        }
    }

    pub fn is_code(&self) -> bool {
        self.kind == CellKind::Code
    }

    pub fn is_blank(&self) -> bool {
        self.source.trim().is_empty()
    }

    /// First non-empty line, for the collapsed preview.
    pub fn first_line(&self) -> &str {
        self.source
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("")
    }

    pub fn snippet(&self, max_chars: usize) -> String {
        crate::utils::truncate(self.first_line(), max_chars)
    }

    pub fn clear_outputs(&mut self) {
        self.outputs.clear();
        self.execution_count = None;
    }

    /// Append kernel output, merging adjacent same-stream chunks the way Jupyter does.
    pub fn push_output(&mut self, output: Output) {
        if let Output::Stream { name, text } = &output {
            if let Some(Output::Stream {
                name: last_name,
                text: last_text,
            }) = self.outputs.last_mut()
            {
                if last_name == name {
                    last_text.push_str(text);
                    return;
                }
            }
        }
        self.outputs.push(output);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipynb_kind_names_round_trip() {
        for kind in CellKind::ALL {
            assert_eq!(CellKind::from_ipynb(kind.as_ipynb()), Some(kind));
        }
        assert_eq!(CellKind::from_ipynb("sql"), None);
    }

    #[test]
    fn adjacent_stream_chunks_merge_but_other_streams_do_not() {
        let mut cell = Cell::new(1, CellKind::Code);
        cell.push_output(Output::stream("stdout", "hello "));
        cell.push_output(Output::stream("stdout", "world"));
        cell.push_output(Output::stream("stderr", "warn"));
        assert_eq!(cell.outputs.len(), 2);
        assert_eq!(
            cell.outputs[0],
            Output::stream("stdout", "hello world"),
        );
        assert!(cell.outputs[1].is_stream_named("stderr"));
    }

    #[test]
    fn clearing_outputs_resets_execution_count() {
        let mut cell = Cell::new(1, CellKind::Code);
        cell.execution_count = Some(4);
        cell.push_output(Output::stream("stdout", "x"));
        cell.clear_outputs();
        assert!(cell.outputs.is_empty());
        assert_eq!(cell.execution_count, None);
    }

    #[test]
    fn snippet_skips_leading_blank_lines() {
        let cell = Cell::with_source(1, CellKind::Code, "\n\n  import numpy as np\nx = 1");
        assert_eq!(cell.snippet(40), "import numpy as np");
        assert_eq!(cell.snippet(6), "import…");
    }
}
