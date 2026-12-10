# stream-relay-console

[![CI](https://github.com/Selenyc/stream-relay-console/actions/workflows/ci.yml/badge.svg)](https://github.com/Selenyc/stream-relay-console/actions/workflows/ci.yml) [![Release](https://github.com/Selenyc/stream-relay-console/actions/workflows/release.yml/badge.svg)](https://github.com/Selenyc/stream-relay-console/releases)

[English](README.md) | [简体中文](README.zh-CN.md)

A Windows desktop console for running a home streaming setup on demand. It starts and stops the streaming engine and Tailscale together, shows what path each device is currently taking, and controls a self-hosted Tailscale Peer Relay over SSH.

The console starts and stops streaming services on demand and leaves each service's existing start type unchanged. It never changes a start type.

## Download the portable release

1. On [GitHub Releases](https://github.com/Selenyc/stream-relay-console/releases), download `stream-relay-console-v1.0.1-windows-x64-portable.zip`. Compare its SHA-256 with `SHA256SUMS.txt`.
2. Extract the whole ZIP and open `remote-stream-console.exe`. You need Windows 10/11 x64 and the Microsoft Edge WebView2 Runtime. Install Tailscale and your streaming engine (Apollo or Osmium) separately. Enable the Windows OpenSSH Client if you manage a relay through SSH; the console only uses `%SystemRoot%\System32\OpenSSH\ssh.exe` and never searches `PATH` for it.
3. Edit `%APPDATA%\stream-relay-console\config.json` after the first run, or copy the packaged `console\config.example.json` there before launching. Restart the console after editing. Set `STREAM_RELAY_CONFIG_DIR` to an absolute directory to store `config.json` elsewhere.
4. Before the first relay connection, connect once by hand with `ssh user@host`, compare the fingerprint with your relay administrator, and accept it. The console uses `StrictHostKeyChecking=yes`, so an unknown or changed host key is refused instead of being trusted silently.
5. Diagnostic exports keep private-network and configured relay IP addresses, device short names, client names and some log fields. Read the text before you paste it anywhere.

Service actions are refused until the console runs from a protected installation directory with the scheduled tasks registered. Logs and action receipts live in `%LOCALAPPDATA%\stream-relay-console` under the account that runs the action.

## Deployment model (required for service actions)

A portable extraction folder can be written by whoever runs it. If an administrator then approves a UAC prompt, an attacker-controlled script would run with administrator rights. The console therefore refuses to elevate or run the action script from a user-writable directory. The supported setup is:

1. An administrator extracts the whole ZIP into a protected `Program Files` subdirectory on a fixed local disk.
2. The console runs under that same administrator account — a normal account in the local Administrators group that approves UAC with its own credentials, not the built-in Administrator.
3. From **Logs and Diagnostics**, register the four scheduled tasks once. After that, start and stop run without UAC.

Until the tasks are registered, every service action fails with a message telling you to deploy to a protected directory first. `启动远程.bat` and `停止远程.bat` apply the same rule and refuse to run from a user-writable directory.

## What it does

- **Two engines, one at a time.** Osmium and Apollo are both installed, but only one runs. Starting one stops the other and cleans up the processes it owns. Switching back is one click.
- **On-demand start and stop.** Service actions run through four registered on-demand tasks. Without a protected deployment and registered tasks, the action is refused instead of being elevated.
- **Real results, not just exit codes.** After each action the console re-reads the actual service state. A script that reports success while the service is not where it should be is treated as a failure.
- **Path visibility.** It parses `tailscale status --json` and tells you whether each peer is on a LAN direct path, a public direct path, your own relay, the official DERP, or nothing at all. Unrecognised transports are reported as unknown, never as direct.
- **Relay control over SSH.** Six fixed operations against your relay host: read-only inspection, start, stop, restart, apply UDP buffer tuning, revert it. There is no free-form command input.
- **Preflight check.** One button walks through services, ports, Tailscale login, target reachability and a real `tailscale ping`, then tells you the first thing that is wrong.
- **Logs and a masked diagnostic summary.** Apollo and Osmium logs are parsed read-only. The diagnostic summary strips private keys, node keys, e-mail addresses, credential fields and Windows user names, and shortens public IP addresses except the configured relay address before it goes to the clipboard. Private-network and relay IPs, device short names, client names and some log fields stay in the text.

## Build requirements

| Component | Version |
| --- | --- |
| Windows | 10 (1809 or newer) or 11, x64 |
| Node.js | 22.12+ (CI uses Node 22) |
| Rust | Stable, MSVC x64 toolchain |
| PowerShell | 5.1 (ships with Windows) |
| WebView2 | required by Tauri v2 |

You also need the third-party software itself: **Osmium**, **Apollo** and **Tailscale**. None of it is bundled here. Download each from its own official release page and install it normally. The licences of everything that does ship inside the ZIP are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

For the relay you need a Linux host that already runs Tailscale, an SSH account, and a key you can use with `ssh.exe`. The remote scripts call `systemctl`, `tailscale` and `sysctl` through `sudo -n`, so that account needs matching sudo rules.

## Build from source

```powershell
git clone https://github.com/Selenyc/stream-relay-console.git stream-relay-console
cd stream-relay-console\console
npm ci
```

The console writes new settings to the user directory. If no user config exists, it tries to migrate a valid legacy config from next to the executable, `console\config.json` in the extracted folder, or the `console` folder beside the executable directory. The original file is kept.

Common configuration fields:

| Field | Meaning |
| --- | --- |
| `aliyunHost` | Relay host name or IP. Defaults to the placeholder `relay.example.com`. |
| `aliyunUser` | SSH user on the relay host. Defaults to `ubuntu`. |
| `sshKeyPath` | Path to your private key. Leave it empty and every SSH call fails with a message asking you to set it. |
| `relayPort` | UDP port the relay listens on. Defaults to `40000`. |
| `activeEngine` | `osmium` or `apollo`. |
| `relayNodeName` | Short name of the Tailnet node that acts as the relay. Empty means no node gets the relay badge. |
| `knownPeers` | Node names to pin in the device list, even when offline. Empty means only discovered peers are shown. |
| `domesticEndpointPrefixes` | Prefixes of your own public endpoint that should count as a direct carrier path. Empty by default. |
| `tailscaleCli` / `apolloLogPath` / `osmiumInstallDir` / `osmiumServiceLogDir` | Paths to the installed software. |

Everything else has a working default.

Run it in development:

```powershell
npm run tauri dev
```

Build the portable ZIP:

```powershell
.\build.ps1
```

The script builds the frontend and the release executable, then writes the ZIP and `SHA256SUMS.txt` to `dist\release` at the repository root. The Rust build remaps source paths so the executable does not carry the build machine's user directory.

## Scheduled tasks

Deploy the whole extracted folder under a protected `Program Files` subdirectory first. The scripts and parent directories must pass ownership and ACL checks. Then use Logs and Diagnostics, or run this from the extracted folder:

```powershell
.\console\scripts\install-tasks.ps1
```

The administrator account registers these tasks for its own interactive session:

| Task | Action |
| --- | --- |
| `RemoteStream-StartOsmium` | `start-osmium` |
| `RemoteStream-StartApollo` | `start-apollo` |
| `RemoteStream-Stop` | `stop` |
| `RemoteStream-RestartTailscale` | `restart-tailscale` |

`remote-action.ps1` accepts five action strings: `start-osmium`, `start-apollo`, `start` (an alias of `start-apollo`), `stop` and `restart-tailscale`. Anything else is rejected. Run `.\console\scripts\install-tasks.ps1 -Uninstall` to remove the tasks. If you registered tasks from an earlier checkout, uninstall them before registering from the protected location.

`启动远程.bat` and `停止远程.bat` at the extracted folder root are emergency scripts for when the console itself will not start. They call the same action script and apply the same protected-directory rule.

## Security boundaries

- The frontend has no shell, filesystem or HTTP permission. The Tauri capability file grants core window control only. Every system action goes through a Rust command that accepts a whitelist enum.
- Privileged scripts are only executed from a protected installation directory. From a user-writable directory the console refuses to elevate, and the two `.bat` files refuse to run at all.
- `sshKeyPath` is handed to `ssh.exe -i` as a path. The program checks that the file exists and never reads, prints or returns its contents.
- `ssh.exe` is taken from `%SystemRoot%\System32\OpenSSH\ssh.exe` only. There is no `PATH` fallback, so a `ssh.exe` planted earlier on the search path is never used.
- SSH runs with `StrictHostKeyChecking=yes`. An unknown host key is refused; you must verify and record it yourself first. A changed fingerprint is refused as well.
- Remote scripts are compile-time constants with two validated placeholders (host and port). They are sent as base64 and decoded on the other side, so quotes in a path or placeholder cannot break the command line. They touch systemd, tailscale and sysctl only. A unit test scans every script to confirm it.
- UDP buffer tuning writes `/etc/sysctl.d/99-tailscale-relay-udp.conf` only when that file is missing or its first line carries this tool's ownership marker. A foreign file makes the operation fail instead of being overwritten. The previous values are saved as a baseline and read back before anything is written.
- Reverting the tuning needs a valid baseline. Without one, the script refuses to delete the file or write any buffer value, so an existing configuration is never destroyed by a guess.
- The `/healthz` probe skips certificate validation, so it only shows that the address answers with healthy content. It is not proof of identity or of a valid certificate. Stopping `tailscaled` on the relay drops every Tailscale connection that host carries, including sessions you may be using yourself.
- `config.json` holds paths and connection parameters, never passwords or key material, and it is excluded from git.

See [SECURITY.md](SECURITY.md) for the reporting process and [docs/architecture.md](https://github.com/Selenyc/stream-relay-console/blob/main/docs/architecture.md) for the full design.

## Development

```powershell
cd console
npm run typecheck     # tsc --noEmit
npm test              # node --test tests/logic.test.mjs
npm run build         # typecheck + vite build
```

```powershell
cd console\src-tauri
cargo test
```

`cargo test` builds Tauri from source, so the first run takes a few minutes.

## Project layout

```text
console/src/              React 19 + TypeScript frontend (Vite 8, Tailwind 4)
console/src-tauri/src/    Rust backend: config, services, Tailscale, SSH, logs, preflight
console/scripts/          PowerShell 5.1 scripts for the scheduled tasks
console/tools/            icon generation, ps1 encoding normalisation
console/tests/            frontend logic tests
docs/architecture.md      design notes
THIRD_PARTY_NOTICES.md    licences of everything shipped in the ZIP
```

## License

MIT. See [LICENSE](LICENSE).
