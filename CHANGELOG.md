# Changelog

## v1.0.1

- Version metadata raised to `1.0.1` in `console/package.json`, `console/package-lock.json`, `console/src-tauri/Cargo.toml`, `console/src-tauri/tauri.conf.json` and `console/src-tauri/Cargo.lock`.
- Privileged service actions now require a protected installation directory. The console refuses to elevate from a directory a normal user can write to, and `启动远程.bat` / `停止远程.bat` refuse to run there at all. Deploy to a protected `Program Files` subdirectory and register the four scheduled tasks instead.
- Relay UDP tuning no longer overwrites foreign configuration: it writes only when the target file is missing or carries this tool's ownership marker, and it saves and re-reads the baseline before writing. Reverting requires a valid baseline and refuses to delete files or write default buffer values when one is missing.
- `ssh.exe` is resolved only from `%SystemRoot%\System32\OpenSSH\ssh.exe`, with no `PATH` fallback, and SSH now defaults to `StrictHostKeyChecking=yes` so unknown host keys are refused instead of being trusted on first use.
- The `/healthz` probe is documented as a reachability check that skips certificate validation, and stopping `tailscaled` is documented as dropping every Tailscale connection on that host.
- Added `THIRD_PARTY_NOTICES.md` and included it in the portable ZIP, with a check that it is present and not empty.
- Release builds remap source paths (`--remap-path-prefix`) so the executable does not carry the build machine's user directory.
- Wording fixes in the UI and documentation: no more "零常驻" or "重启清缓存" claims, no more "绕开引号注入" phrasing, and an accurate description of what the masked diagnostic summary still contains.
- Windows CI runs the frontend tests and build plus `cargo test --locked` first, then builds the release executable, packs the portable ZIP and verifies its SHA-256 before a draft release is created.

## v1.0.0

- First open-source release for Windows x64, distributed as a portable ZIP with SHA-256 verification.
- On-demand Apollo or Osmium and Tailscale controls, peer route visibility, relay management over SSH, and streaming preflight checks.
- Per-user configuration and action logs, with migration from legacy configuration paths.
- One-time UAC for portable service actions. Optional on-demand tasks require a protected deployment and pass ownership, ACL and task-definition checks.
- Windows CI builds and tests the portable ZIP. Release tags on `main` create a draft for review.
