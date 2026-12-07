# macOS

```bash
packaging/macos/build.sh
open packaging/macos/dist/CellCraft.app
```

The script runs `cargo build --release --locked`, assembles `CellCraft.app` (binary in
`Contents/MacOS`, `Info.plist` with the version substituted, optional `CellCraft.icns`) and applies
an ad-hoc signature.

Notes:

- The ad-hoc signature is only good for running the bundle on the machine that built it. For
  distribution you need a Developer ID certificate, `codesign --options runtime`, and notarisation
  with `notarytool`; the script leaves that to your release pipeline.
- Drop a 1024×1024 `assets/AppIcon.png` in the repo and the script converts it to an `.icns`
  automatically; without it the bundle has the generic application icon.
- App Transport Security is irrelevant here: the app only talks to local kernels over loopback.
- `cargo-bundle` can produce a `.app` and `.dmg` too, but it needs its own metadata in
  `Cargo.toml`; the shell script keeps the packaging out of the manifest.
