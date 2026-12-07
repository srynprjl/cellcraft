# Android

**Not packaged yet, and not buildable as it stands.** eframe 0.36 can run on Android, but that needs
changes in the crate itself, not only packaging files. What is missing:

1. **A library target.** Android apps load a shared object, so `Cargo.toml` needs
   `[lib] crate-type = ["lib", "cdylib"]`. Today `src/lib.rs` exists only so tests can import the
   modules.
2. **An Android entry point.** eframe requires

   ```rust
   #[cfg(target_os = "android")]
   #[no_mangle]
   fn android_main(app: winit::platform::android::activity::AndroidApp) {
       // build the same window as src/main.rs, then run the event loop
   }
   ```

   enabled by the `android-game-activity` feature of `eframe`/`egui-winit`. Without it `cargo apk`
   produces a library with no entry point.
3. **APK metadata.** A `[package.metadata.android]` section (package name, `min_sdk_version`,
   target SDK, assets) that `cargo-apk` reads.

Once those exist, the build is conventional:

```bash
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cargo install cargo-apk
ANDROID_NDK_HOME=/path/to/ndk cargo apk build --release
```

## Bigger problem than packaging

Even with an APK, **CellCraft cannot execute cells on Android**: kernel discovery looks for Jupyter
kernelspecs and a Python interpreter on the local machine, and Android ships neither, nor can the
managed virtualenv be created. An Android build would be a notebook editor that opens and saves
`.ipynb` files but cannot run code — unless the app gained a remote-kernel mode, which it does not
have.

That is why no `build.sh` is included here: a script that cannot produce a working app would be
worse than the honest statement that Android is out of scope for now.
