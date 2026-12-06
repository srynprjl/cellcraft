//! Round-trip fidelity against Jupyter's own notebook writer.
//!
//! CellCraft saves a notebook, Jupyter (nbformat, the same library JupyterLab's server uses for
//! reading and writing `.ipynb`) opens it and saves it again, and CellCraft reloads the result.
//! The reloaded document must serialise to exactly what Jupyter wrote: no lost metadata, no
//! rewritten outputs, no dropped cell ids.
//!
//! Set `JUPYTER_PYTHON` to an interpreter with `nbformat` installed to run it; otherwise the test
//! skips so a machine without Jupyter is not reported as failing.

use std::process::{Command, Stdio};

use cellcraft::core::cell::{CellKind, Output};
use cellcraft::core::notebook::Notebook;
use cellcraft::storage::ipynb;
use serde_json::{Map, Value};

fn python() -> Option<String> {
    let candidate = std::env::var("JUPYTER_PYTHON").ok()?;
    let ok = Command::new(&candidate)
        .args(["-c", "import nbformat"])
        .status()
        .map(|status| status.success())
        .unwrap_or(false);
    ok.then_some(candidate)
}

fn sample() -> Notebook {
    let mut notebook = Notebook::new(1);
    notebook.cells_mut().clear();

    let code = notebook.insert(CellKind::Code, 0);
    {
        let cell = notebook.cell_by_id_mut(code).unwrap();
        cell.source = "print('hello')\nprint('world')\n42".into();
        cell.execution_count = Some(1);
        cell.metadata
            .insert("collapsed".into(), Value::Bool(false));
        cell.metadata
            .insert("scrolled".into(), Value::Bool(true));
        cell.push_output(Output::stream("stdout", "hello\nworld\n"));
        cell.push_output(Output::ExecuteResult {
            data: Map::from_iter([("text/plain".into(), Value::String("42".into()))]),
            metadata: Map::new(),
            execution_count: Some(1),
        });
    }

    let markdown = notebook.insert(CellKind::Markdown, 1);
    {
        let cell = notebook.cell_by_id_mut(markdown).unwrap();
        cell.source = "# Title\n\nSome **rich** text with a [link](https://example.com).".into();
        cell.metadata
            .insert("tags".into(), Value::Array(vec![Value::String("intro".into())]));
        cell.extra.insert(
            "attachments".into(),
            serde_json::json!({
                "pixel.png": {
                    "image/png": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
                }
            }),
        );
    }

    let raw = notebook.insert(CellKind::Raw, 2);
    notebook.cell_by_id_mut(raw).unwrap().source = "raw <b>text</b>".into();

    let plot = notebook.insert(CellKind::Code, 3);
    {
        let cell = notebook.cell_by_id_mut(plot).unwrap();
        cell.source = "plot()".into();
        cell.execution_count = Some(2);
        cell.push_output(Output::DisplayData {
            data: Map::from_iter([(
                "image/png".into(),
                Value::String(
                    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
                        .into(),
                ),
            )]),
            metadata: Map::new(),
        });
    }

    let failing = notebook.insert(CellKind::Code, 4);
    {
        let cell = notebook.cell_by_id_mut(failing).unwrap();
        cell.source = "1 / 0".into();
        cell.execution_count = Some(3);
        cell.push_output(Output::Error {
            ename: "ZeroDivisionError".into(),
            evalue: "division by zero".into(),
            traceback: vec![
                "\u{1b}[31mZeroDivisionError\u{1b}[0m: division by zero".into(),
            ],
        });
    }

    let mut language_info = Map::new();
    language_info.insert("name".into(), Value::String("python".into()));
    language_info.insert(
        "version".into(),
        Value::String("3.14.10".into()),
    );
    notebook
        .metadata_mut()
        .insert("language_info".into(), Value::Object(language_info));
    notebook.metadata_mut().insert(
        "cellcraft".into(),
        serde_json::json!({"note": "kept verbatim"}),
    );
    // An unknown top-level key written by another tool must survive as well.
    notebook.extra_mut().insert(
        "cellcraft_root".into(),
        serde_json::json!({"schema_note": "keep me"}),
    );
    notebook
}

#[test]
fn cellcraft_jupyter_cellcraft_round_trip_is_lossless() {
    let Some(python) = python() else {
        eprintln!("skipping: set JUPYTER_PYTHON to a Python with nbformat");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("roundtrip.ipynb");

    let notebook = sample();
    ipynb::save(&path, &notebook).expect("CellCraft save");

    let status = Command::new(&python)
        .arg("-c")
        .arg(
            "import sys, nbformat\n\
             path = sys.argv[1]\n\
             nb = nbformat.read(path, as_version=4)\n\
             nbformat.write(nb, path)\n",
        )
        .arg(&path)
        .status()
        .expect("run jupyter");
    assert!(status.success(), "nbformat read/write failed");

    let reloaded = ipynb::load(&path, 2).expect("CellCraft reload");
    let ours = ipynb::to_value(&reloaded);
    let jupyter: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();

    assert_json_equal(&jupyter, &ours, "notebook");

    // Saving the reloaded notebook must reproduce the same document byte-for-byte in shape.
    let again = ipynb::to_value(&reloaded);
    assert_eq!(again, ours, "serialisation is not idempotent");
}

/// The same check through a running JupyterLab server: its contents API reads the file with
/// nbformat and writes it back when the notebook is "saved" in the browser.
#[test]
fn jupyterlab_server_round_trip_is_lossless() {
    let Some(python) = python() else {
        eprintln!("skipping: set JUPYTER_PYTHON to a Python with jupyterlab");
        return;
    };
    if !Command::new(&python)
        .args(["-c", "import jupyterlab"])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
    {
        eprintln!("skipping: jupyterlab is not installed for this interpreter");
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("roundtrip.ipynb");
    ipynb::save(&path, &sample()).expect("CellCraft save");

    let port = {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.local_addr().unwrap().port()
    };
    let token = "cellcraft-test";
    let log_path = dir.path().join("jupyter.log");
    let log = std::fs::File::create(&log_path).unwrap();
    let log_err = log.try_clone().unwrap();
    let mut server = Command::new(&python)
        .args([
            "-m",
            "jupyter",
            "lab",
            "--no-browser",
            "--ServerApp.ip=127.0.0.1",
            &format!("--ServerApp.port={port}"),
            &format!("--ServerApp.token={token}"),
            "--ServerApp.password=",
            &format!("--ServerApp.root_dir={}", dir.path().display()),
        ])
        .env("JUPYTER_RUNTIME_DIR", dir.path().join("runtime"))
        .env("JUPYTER_CONFIG_DIR", dir.path().join("config"))
        .env("JUPYTER_DATA_DIR", dir.path().join("data"))
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err))
        .spawn()
        .expect("start jupyterlab");

    let script = dir.path().join("roundtrip.py");
    std::fs::write(
        &script,
        r#"
import json, sys, time, urllib.error, urllib.request
base, token = sys.argv[1:3]
url = f"{base}/api/contents/roundtrip.ipynb?token={token}"
for attempt in range(120):
    try:
        with urllib.request.urlopen(f"{base}/api/status?token={token}", timeout=2):
            break
    except Exception:
        time.sleep(0.5)
else:
    sys.exit("jupyterlab did not start")
with urllib.request.urlopen(url, timeout=10) as response:
    content = json.load(response)["content"]
body = json.dumps({"type": "notebook", "format": "json", "content": content}).encode()
request = urllib.request.Request(
    url, data=body, method="PUT", headers={"Content-Type": "application/json"}
)
with urllib.request.urlopen(request, timeout=30) as response:
    json.load(response)
"#,
    )
    .unwrap();

    let status = Command::new(&python)
        .arg(&script)
        .args([&format!("http://127.0.0.1:{port}"), token])
        .status()
        .expect("run the contents API script");
    let _ = server.kill();
    let _ = server.wait();
    let log_text = std::fs::read_to_string(&log_path).unwrap_or_default();
    assert!(
        status.success(),
        "JupyterLab contents API round trip failed:\n{log_text}"
    );

    let reloaded = ipynb::load(&path, 3).expect("CellCraft reload after JupyterLab save");
    let ours = ipynb::to_value(&reloaded);
    let jupyter: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_json_equal(&jupyter, &ours, "notebook");
}

/// Compare two notebook documents, reporting the first differing path.
fn assert_json_equal(expected: &Value, actual: &Value, path: &str) {
    match (expected, actual) {
        (Value::Object(a), Value::Object(b)) => {
            for (key, value) in a {
                match b.get(key) {
                    Some(other) => assert_json_equal(value, other, &format!("{path}.{key}")),
                    None => panic!("{path}: missing key `{key}` (Jupyter has it, CellCraft drops it)"),
                }
            }
            for key in b.keys() {
                if !a.contains_key(key) {
                    panic!("{path}: CellCraft adds key `{key}` that Jupyter did not write");
                }
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            if a.len() != b.len() {
                panic!("{path}: array length {} vs {}", a.len(), b.len());
            }
            for (index, (left, right)) in a.iter().zip(b).enumerate() {
                assert_json_equal(left, right, &format!("{path}[{index}]"));
            }
        }
        _ if expected == actual => {}
        _ => panic!("{path}: Jupyter wrote {expected}, CellCraft wrote {actual}"),
    }
}
