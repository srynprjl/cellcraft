# Windows

Requires the Rust MSVC toolchain (`rustup default stable-msvc`) and Visual Studio Build Tools
with the C++ workload, because egui/eframe link against the MSVC runtime.

```powershell
# ZIP
powershell -ExecutionPolicy Bypass -File packaging\windows\build.ps1

# ZIP plus an installer (Inno Setup 6 must be installed, iscc on PATH)
powershell -ExecutionPolicy Bypass -File packaging\windows\build.ps1 -Installer
```

Output lands in `packaging\windows\dist\`: a `CellCraft` folder with `cellcraft.exe`, `LICENSE` and
`README.md`, a versioned ZIP of it, and optionally `CellCraft-0.1.0-windows-x64-setup.exe`.

Notes:

- The script is not code-signed. SmartScreen will warn until you sign the executable and installer
  with an Authenticode certificate.
- MSI packaging is possible with `cargo-wix`, which needs WiX 3; the Inno Setup script is kept
  because it produces a working installer without extra Rust tooling.
- `Redirect` the build to another target with `cargo build --release --target x86_64-pc-windows-msvc`
  if you package from a cross-compilation setup; the script assumes a native build.
