---
name: android-rust-libsu
description: Mandatory checklist for Android apps using libsu RootService + a Rust native daemon (mat-core). Use before editing MatRootService/MatRepository/MainActivity or the Rust CLI/RPC, and before claiming any milestone is complete.
---

# Android + Rust (libsu) Integration Rules

These rules exist because of real failures in Milestone 1 of `manual-audio-toggle`:
root was silently downgraded to app UID, RPCs returned fake success, and "done" was
claimed without the files actually being edited.

## 1. libsu 5.2.2 `RootService`

- **Always extend `RootService()`** — `class MatRootService : RootService()`.
- **Bind via `RootService.bind(intent, connection)`** posted to the main thread
  (`Handler(Looper.getMainLooper()).post { ... }`).
- **NEVER declare a `RootService` in `AndroidManifest.xml`.** libsu's `RootService`
  extends `ContextWrapper` and runs as a root `app_process`; a manifest entry makes
  Android Lint demand `android.app.Service`, which led to the broken downgrade.
- **NEVER downgrade to `android.app.Service` + `context.bindService()`** to silence
  lint. That runs as the app UID (not 0) and breaks root.
- Verify: `grep -n "MatRootService" app/src/main/AndroidManifest.xml` → must be empty.

## 2. Native daemon (`libmat_core.so daemon`)

- Keep `packaging { jniLibs { useLegacyPackaging = true } }` in `app/build.gradle.kts`
  so the binary extracts as executable on Android 16.
- Spawn `applicationInfo.nativeLibraryDir + "/libmat_core.so"` with arg `daemon`.
- Drain **stdout** and **stderr** on **separate daemon threads** (`isDaemon = true`).
- Read stdout via a `LinkedBlockingQueue<String>` with **bounded timeouts**
  (`poll(timeoutMs, MILLISECONDS)` — 25s for restart/recover, 10s otherwise).
  Never block a binder thread on an unbounded `readLine()`.
- stderr goes to a small (20-line) ring buffer (`ArrayDeque`), surfaced in errors.
- **Single-flight binding** with `CountDownLatch`; `@Volatile rootInterface`.
- **API 24-safe** process checks: use `exitValue()` / `waitForExit()` — NOT
  `isAlive` / `waitFor(long, TimeUnit)` (those are Java 8 / API 26).
- Validate **`daemon_uid == 0`**; if not, show an explicit non-root banner instead of
  pretending root works.

## 3. No stubs, no fake success

- Never return hardcoded `{"ok": true}` from `install_boot_hook` /
  `verify_boot_hook` / `remove_boot_hook`; implement real file IO + verification.
- Never hardcode UI diagnostic strings — every value comes from a real RPC.
- Never re-enable prop re-application in `service.sh` (it undoes crash-loop auto-revert).
- Never put `killall` in `post-fs-data.sh`.
- Always use `main.rs`'s `build_post_fs_data_sh()` / `build_service_sh()` generators —
  do NOT revert to the legacy generators in `lib.rs`.

## 4. Boot-hook scripts (`post-fs-data.sh` / `service.sh`)

- `post-fs-data.sh`: `mkdir -p` the state dir; read `boot_state` flat file
  (`true`/`false`/`unset`); **increment `boot_fails` BEFORE applying**; at
  `boot_fails >= 2` auto-revert: write `unset`, create `recovery_flag`, reset
  `boot_fails=0`, delete the prop, log with `log -p w -t ManualAudioToggle`.
- `service.sh`: bounded wait for `sys.boot_completed=1`; verify `audioserver`
  alive via two checks (`pidof` with `/proc/[0-9]*/comm` fallback); ONLY then
  reset `boot_fails=0`; never re-apply `boot_state` if `recovery_flag` exists.

## 5. Git & CI hygiene

- `.gitignore` must contain `**/target/` (with trailing newline).
- Never commit `target/test_tmp`, keystores, or secrets.
- `ciBuild` guard in `build.gradle.kts` must accept BOTH
  `System.getenv("ciBuild") == "true"` and `project.hasProperty("ciBuild")`.

## 6. Proof-before-claim gate (MANDATORY)

Before saying ANY task or milestone is done, run and paste raw output for:

```bash
grep -nE "class MatRootService|RootService\.bind|bindService|newSingleThreadExecutor" \
  app/src/main/java/com/manualaudiotoggle/*.kt
grep -n "MatRootService" app/src/main/AndroidManifest.xml      # must be empty
cd rust-core && cargo test --workspace
cargo run --bin mat-core -- dump-scripts /tmp/ms && sh -n /tmp/ms/post-fs-data.sh /tmp/ms/service.sh
git show --stat HEAD        # proves every claimed file was actually edited
gh run list --limit 2       # real CI status on latest SHA
```

Never extrapolate, never claim a file changed you did not edit, and never call a
milestone green without a real `gh run list` showing `success` on the latest SHA.

## Signing fingerprint (must not change)

`A9:BE:D8:F8:FA:44:FA:BD:A8:F3:DF:ED:D5:AC:69:A9:A3:C4:F7:A5:83:91:AF:61:18:BA:6A:B3:AE:F4:B3:BD`
