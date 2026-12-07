# Debian / Ubuntu

Debian tooling expects `debian/` at the source root, so link or copy it before building:

```bash
ln -s packaging/debian debian          # or: cp -r packaging/debian .
dpkg-buildpackage -us -uc -b           # binary package only
sudo apt install ../cellcraft_0.1.0-1_amd64.deb
```

Notes:

- `debian/rules` builds with `cargo build --release --locked` and prefers the crate's own test run
  over a packaging test suite.
- The build needs `rustc` 1.95 or newer. Distribution packages (for example Debian 13's `rustc`)
  are older; use `rustup` in the build environment or build on a newer release.
- `debhelper-compat (= 13)` and `cargo` are the only build dependencies beyond the C toolchain.
- The package installs the binary, a desktop entry, the provisional icon and the licence; no
  systemd unit, no man page yet.
