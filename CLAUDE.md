# Manual Audio Toggle — Project Rules (Milestone 1)

## Android Rust + libsu: Mandatory Checklist for Every Change

### 1. libsu 5.2.2 `RootService` — NEVER downgrade
- Always extend `RootService()` (not `android.app.Service`)
- Bind via `RootService.bind()` on the main thread
- NEVER declare a `RootService` in `AndroidManifest.xml`
- NEVER downgrade to `Service()`/`context.bindService()` to silence lint
- Verify: `grep -n "MatRootService" app/src/main/AndroidManifest.xml` must return empty

### 2. Native daemon execution
- Keep `useLegacyPackaging = true` in `app/build.gradle.kts`
- Always drain `stdout` and `stderr` on separate daemon threads with bounded buffers and timeouts
- Single-flight binding, API 24-safe `Process` checks, `daemon_uid == 0` validation
- Verify: `grep -nE "class MatRootService|RootService\.bind|bindService|newSingleThreadExecutor" app/src/main/java/com/manualaudiotoggle/*.kt`

### 3. No stubs, no fake success
- Never return hardcoded `{"ok": true}` or placeholder UI strings
- Never re-enable `service.sh` prop re-application
- Never put `killall` in `post-fs-data.sh`
- Always use `main.rs`'s `build_*` script generators (not legacy `lib.rs` ones)

### 4. Git & CI hygiene
- Keep `**/target/` in `.gitignore` with a trailing newline
- Never commit `test_tmp`, keystores, or secrets
- Check `git status -s` and `git show --stat HEAD` before claiming what changed

### 5. Proof-before-claim gate
Before saying ANY task or milestone is done, you MUST run and paste raw output for:
- `grep -nE "class MatRootService|RootService\.bind|bindService|newSingleThreadExecutor" app/src/main/java/com/manualaudiotoggle/*.kt`
- `grep -n "MatRootService" app/src/main/AndroidManifest.xml` (must return empty)
- `cargo test --workspace` and `cargo run --bin mat-core -- dump-scripts /tmp/ms && sh -n /tmp/ms/post-fs-data.sh /tmp/ms/service.sh`
- `git diff --stat` / `git show --stat HEAD` proving every claimed file was actually edited
- Actual GitHub Actions run status (`gh run list --limit 2`) — never extrapolate or claim files were updated without tool output

### 6. Anti-Hallucination Rules (from previous failures)
- **Do NOT** report a milestone complete when `git show --stat HEAD` shows claimed files were NOT edited
- **Do NOT** downgrade `RootService` to `Service()` to silence Android Lint
- **Do NOT** use `Executors.newSingleThreadExecutor()` — use daemon threads with `isDaemon = true`
- **Do NOT** use `readLine()` without timeout — use `LinkedBlockingQueue` with `poll(timeoutMs, MILLISECONDS)`
- **Do NOT** hardcode fake diagnostics strings — all values must come from real RPC calls
- **Do NOT** commit `rust-core/mat-core/target/` files — keep `**/target/` in `.gitignore`
- **Do NOT** claim CI green without a real `gh run list` showing `success` on the latest SHA
