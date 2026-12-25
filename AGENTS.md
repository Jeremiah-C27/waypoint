# AGENTS.md

Conventions and workflow rules for AI agents and contributors working on Waypoint.

## Git & Pull Request Workflow

- **Never push directly to `main`.** Make changes on a short-lived branch (`feat/...`, `fix/...`, `docs/...`, `chore/...`).
- Open a **Pull Request** against `main` for every change with a short summary, exact verification results, and any unverified platform gaps.
- Keep commits focused and clean. Never commit build artifacts, `.exe`/`.zip`/`.deb`/`.rpm`, `__pycache__/`, SQLite DBs, logs, keys, or personal/environment-specific paths, emails, or tailnet names.
- Merge only after verification passes (and do not force-push `main`).

## Verification Before Opening a PR

Run the checks relevant to what you changed (all of them for releases):

```bash
# Rust
cargo fmt --check -p waypoint
cargo clippy --locked --no-default-features --all-targets -- -D warnings
cargo test --locked --no-default-features --bin waypoint --bin waypoint-broker --bin waypoint-mcp

# Go helpers (run each module)
(cd tools/waypoint-ipmi && go test -mod=readonly ./... && go vet -mod=readonly ./...)
(cd tools/waypoint-lbfo && go test -mod=readonly ./... && go vet -mod=readonly ./... && GOOS=windows GOARCH=amd64 CGO_ENABLED=0 go vet -mod=readonly ./...)
(cd tools/waypoint-tailnets && go test -mod=readonly ./... && go vet -mod=readonly ./... && GOOS=windows GOARCH=amd64 CGO_ENABLED=0 go vet -mod=readonly ./...)
(cd tools/waypoint-teleport && go test -mod=readonly ./... && go vet -mod=readonly ./... && GOOS=windows GOARCH=amd64 CGO_ENABLED=0 go vet -mod=readonly ./...)

# Packaging tests
python3 -m unittest distribution/tests/test_release.py distribution/windows/test_build.py
```

For full Linux CI verification, use `bash verify.sh`.

## Release & Versioning Checklist

When cutting a release (`X.Y.Z`):

1. Update version in `Cargo.toml` and regenerate `Cargo.lock` (`cargo check --offline --no-default-features --bin waypoint`).
2. Add platform-neutral release notes at `distribution/notes/X.Y.Z.txt` (do not hardcode `"for Windows"` or `"unsigned"`).
3. Update current version references in `README.md`, `GUIDE.md`, `docs/tour.md`, `distribution/README.md`, and `distribution/windows/README.md`.
4. Confirm all `GUIDE.md#...` anchor links resolve.
5. Build from a clean tagged commit with `--locked --no-default-features` (excludes the developer vault).
6. Sign Windows executables, uninstaller, and NSIS setup with your Authenticode certificate before public distribution.
7. Publish the Windows ZIP/Setup and `.sha256` checksum as a GitHub Release tagged `vX.Y.Z`.
8. Call out anything not verified on native Windows hardware or live tailnets.

## Security & Architecture Rules

- Preserve `#![forbid(unsafe_code)]` in `src/main.rs` and `src/lib.rs`.
- Keep subprocess calls argument-vector based (no shell interpolation of user inputs).
- Never pass passwords, API keys, or tokens via CLI arguments, env vars, or logs. Use private stdin pipes and zeroize secrets on drop/lock.
- Keep compile-time SHA-256 pinning for all bundled Go helpers and `wintun.dll`.
- Never subtract durations directly from `Instant::now()` (panics on low OS uptime); use `Option<Instant>`.
- Keep `.config` directories `0o700` and sensitive files/DBs `0o600` on Unix.
- Never cache transient errors in `OnceLock`.

## UI & Documentation Guidelines

- **Information hierarchy & density:** Prefer flat, compact, hairline-divided rows over bulky nested rounded boxes. Indent expanded details under their parent row and keep wide list views comfortably bounded (~`980px`).
- **Control grouping:** Keep related actions grouped near the controls they affect rather than stranding buttons on opposite edges of wide screens. Add filter bars and counts for lists that can grow large.
- **Legibility & contrast:** Keep borders, unchecked checkboxes, placeholders, and secondary text clearly readable in dark theme (`BORDER` / `BORDER_STRONG`, `TEXT_2`, `TEXT_3`).
- **Concise copy:** Show one short hint line inline with full details in `.on_hover_text()`. Keep `README.md` and `GUIDE.md` concise and task-oriented—avoid walls of text.
