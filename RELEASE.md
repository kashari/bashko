# Maintenance and releases

## Every month

1. `pnpm audit`. Update what it names, for example `pnpm update --latest vite`.
2. `cargo audit` (`cargo install cargo-audit --locked` once). Fix every vulnerability. "Unmaintained" and "unsound" notes
   need a look, not always a change.
3. Update what reads untrusted files or uses the network:
   `cargo update -p tauri -p tokio -p hyper -p http -p tar -p flate2 -p encoding_rs -p notify` and
   `pnpm update --latest dompurify marked`.
   - Tauri plugins need the same minor version in `package.json` and `Cargo.lock`.
   - Packages in `patches/` stay at their version unless the patch is redone.
   - The `gix` crates move together; a single newer one does not compile.
4. Read https://github.com/l0ng-ai/openidea/security/advisories. Copy the fixes that concern code Bashko still has and note
   them in `UPSTREAM.md`, together with the date you checked.
5. Run `cargo test --workspace` and `pnpm test`.

## Every release

1. `pnpm release:prepare 0.2.0` changes the version everywhere. Commit it on `main`.
2. Push `main` and wait until CI is green.
3. Tag and push the tag: `git tag v0.2.0 && git push origin v0.2.0`. GitHub builds and publishes the release.
4. Install it on each system you use. Windows is one `.exe` without a setup file.
5. Open a real repository. Look at the log and a diff, commit, push, and open Settings.
6. Add a row to `SIZE.md`.
