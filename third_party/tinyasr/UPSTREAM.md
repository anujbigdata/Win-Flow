# Upstream Provenance: `dkaraush/tinyasr`

- **Repository:** https://github.com/dkaraush/tinyasr
- **License:** Apache-2.0 (see `LICENSE`)
- **Pinned Commit:** `1aeee83863b9fd795a8b994965d379735dfdab67` (v0.2.0 / `tinyasr_version = 11`, includes `17d480f` `en.tzf.gz` + `tpnc.rs`)
- **Why vendored source-only:** Upstream commits ~1.4 GiB of all 40 language model binaries in `models/` inside the same Git repository. Using a sparse source-only copy (`src/`, `include/`, `Cargo.toml`, `LICENSE`, `README.md`, ~788 KiB) prevents Cargo from downloading all 40 languages during `cargo build`, while `scripts/fetch-models.ps1` downloads strictly the 5 files needed for English, Hindi, and Hinglish.

To bump upstream later:
```powershell
git clone --filter=blob:none --no-checkout --depth=1 https://github.com/dkaraush/tinyasr.git _tmp
git -C _tmp sparse-checkout init --cone
git -C _tmp sparse-checkout set src include
git -C _tmp checkout <new-commit-sha>
```
