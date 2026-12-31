# RELEASE.md — Win-Flow Automatic Release Rule

> **Mandatory AI Agent Rule:** Whenever code changes are pushed to GitHub (`origin/main`), automatically build the next release version (installer `.exe` + portable `.zip` + `SHA256SUMS.txt` + Ed25519-signed `latest.json`), create the next Git tag, push to GitHub, and upload all release artifacts to **GitHub Releases** (unless the user explicitly asks to skip releasing).

---

## 1. Determine Next Version & Sequence

1. Read the current version from `Cargo.toml` (`[workspace.package] version = "X.Y.Z"`) and check the latest tag/release (`git tag --sort=-v:refname | Select-Object -First 1`).
2. Bump the patch version to `X.Y.(Z+1)` (or minor/major if the user requested it), e.g. `0.1.7` → `0.1.8`.
3. Compute the strictly monotonic `--sequence` number:
   ```
   sequence = (MAJOR * 10000) + (MINOR * 100) + PATCH + 900
   ```
   Examples: `v0.1.7` → `1007`, `v0.1.8` → `1008`, `v0.2.0` → `1100`.

---

## 2. Update Required Files

Before building, update:
1. `Cargo.toml` — set `version = "<next>"` under `[workspace.package]`.
2. `README.md` — update the download table (`Win-Flow-v<next>-windows-x86_64-setup.exe`, `Win-Flow-v<next>-windows-x86_64.zip`) and `winflow-pack.exe --sequence <seq>`.
3. `PROGRESS.md` — append a concise summary of changes, observed test results, and the `v<next>` release note.

---

## 3. Verify, Build & Package (Windows PowerShell)

```powershell
# 1. Lint & test workspace (updates Cargo.lock for the new version cleanly offline)
cargo clippy --offline --no-deps -p winflow-core -p winflow-win32 -p winflow-audio -p winflow-asr -p winflow-app --all-targets -- -D warnings
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

cargo test --offline --workspace
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# 2. Build release binaries
cargo build --release --offline -p winflow-app --bin winflow-app --bin winflow-pack
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# 3. Package installer, portable ZIP, checksums, and Ed25519-signed latest.json
.\target\release\winflow-pack.exe --sequence <seq> --key-file "$env:LOCALAPPDATA\WinFlow\signing\release-ed25519.key"
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
```

*(Never commit `%LOCALAPPDATA%\WinFlow\signing\release-ed25519.key` or print its contents.)*

---

## 4. Commit, Tag, Push & Publish GitHub Release

```powershell
# 1. Commit version bump & release docs
git add Cargo.lock Cargo.toml README.md PROGRESS.md
git commit -m "chore(release): bump version to v<next>"

# 2. Create annotated tag & push main + tag
git tag -a v<next> -m "Win-Flow v<next>"
git push origin main v<next>

# 3. Publish to GitHub Releases (using the github plugin gh.cmd launcher)
& "C:\Users\Anuj Singh\.gemini\config\plugins\github\skills\github\scripts\gh.cmd" release create v<next> `
  "target\bundle\Win-Flow-v<next>-windows-x86_64-setup.exe" `
  "target\bundle\Win-Flow-v<next>-windows-x86_64.zip" `
  "target\bundle\SHA256SUMS.txt" `
  "target\bundle\latest.json" `
  --title "Win-Flow v<next>" `
  --notes "<concise changelog for v<next>>"
```

*(Pushing `v<next>` also triggers `.github/workflows/release.yml`, which uses `secrets.WINFLOW_UPDATE_SIGNING_KEY` to build and attach the same `v<next>` assets on CI.)*
