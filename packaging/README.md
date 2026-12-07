# Packaging

Recipes for building CellCraft installers/packages from source. Every target builds the same
`cargo build --release --locked` binary and adds the platform's metadata around it.

| Target | Directory | Produces | Needs |
| --- | --- | --- | --- |
| Arch Linux | `arch/` | `makepkg` package | `base-devel`, `rust`, `cargo` |
| Fedora | `fedora/` | RPM via `rpmbuild`/`fedora-review` | `rust-packaging`, vendor tarball |
| Debian/Ubuntu | `debian/` | `.deb` via `dpkg-buildpackage` | `debhelper`, `cargo`, `rustc` |
| Windows | `windows/` | ZIP or Inno Setup installer | MSVC build tools, Rust, (Inno Setup) |
| macOS | `macos/` | `.app` bundle | Xcode command line tools, Rust |
| Android | `android/` | *(blocked — see its README)* | Android SDK/NDK, `cargo-apk` |

Provisional app icon: `assets/icons/code.svg`, installed as `cellcraft.svg`. Replace it with a
real application icon before distributing.

**None of these have been run on a real build host.** They follow the conventional layout for each
target and were checked for shell syntax only, so treat the first run of each as a work item: paths,
dependency names and version pins may need adjusting for the distribution or toolchain in use.
Android cannot be packaged yet — the crate has no Android entry point; `android/README.md` lists
exactly what is missing.

## Building a target

Each directory has its own README with the details; the short form:

```bash
# Arch
cd packaging/arch && makepkg -si          # after creating the tarball below

# Fedora (copy the tarballs into ~/rpmbuild/SOURCES first)
rpmbuild -ba packaging/fedora/cellcraft.spec

# Debian / Ubuntu
ln -s packaging/debian debian && dpkg-buildpackage -us -uc -b

# Windows (PowerShell); add -Installer for the Inno Setup installer
powershell -ExecutionPolicy Bypass -File packaging\windows\build.ps1

# macOS
packaging/macos/build.sh
```

All of them build with `cargo build --release --locked`, so the packaged binary is the same one
`cargo run --release` produces.

## Common prerequisites

- Rust 1.95+ (`rustup` recommended; distribution rustc packages may be older).
- A release build produces `target/release/cellcraft`.
- The app needs a display server and a Jupyter kernel at runtime; neither is a packaging concern.

## Source tarball

The Arch and Fedora recipes take a source tarball so they work without a git checkout:

```bash
git archive --prefix=cellcraft-0.1.0/ -o packaging/cellcraft-0.1.0.tar.gz HEAD
```

Regenerate it whenever the version changes, and update the checksum in the recipe (`SKIP` is used
for local builds). The Fedora spec additionally wants a vendor tarball, since distro builds have no
network access:

```bash
cargo vendor vendor > vendor-config.toml
tar czf packaging/cellcraft-0.1.0-vendor.tar.gz vendor vendor-config.toml
```
