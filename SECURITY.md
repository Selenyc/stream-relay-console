# Security Policy

## Supported versions

Security fixes are maintained on `main` and shipped in the latest release, starting with v1.0.1.

## Reporting a vulnerability

Please do not open a public issue for security problems.

Report privately through GitHub's **Report a vulnerability** button on the Security tab of this repository, or by opening a private security advisory. Include:

- what the problem is and where it lives (file and function if you know them),
- how to reproduce it,
- what an attacker gains.

Reports are handled on a best-effort basis: the maintainer reads them when they can, confirms what is reproducible, and replies with a fix, a mitigation or a reason for declining. There is no guaranteed response time, so please do not rely on a fixed deadline.

## What this project does with your machine

The console is a local desktop application. It touches your system in the following ways:

- **Local services.** It starts and stops the Osmium, Apollo and Tailscale Windows services through four scheduled tasks registered with `RunLevel = Highest`. It never changes a service's start type.
- **Protected deployment only.** Privileged scripts are executed only from a protected installation directory such as a `Program Files` subdirectory on a fixed local disk. From a directory that a normal user can write to, the console refuses to elevate and the two emergency `.bat` files refuse to run at all, because a script in such a folder can be replaced before an administrator approves the UAC prompt.
- **Scheduled tasks.** `console/scripts/install-tasks.ps1` registers tasks only from a protected Program Files deployment after checking script and parent ACLs. Task actions are checked again before launch. Run the same script with `-Uninstall` to remove old entries.
- **SSH to your relay host.** The relay page opens an SSH connection to the host in `aliyunHost` using `sshKeyPath`. Only six fixed operations exist; the frontend cannot pass an arbitrary command. Remote scripts are compile-time constants, sent as base64, and touch only systemd, tailscale and sysctl. `ssh.exe` is taken from `%SystemRoot%\System32\OpenSSH\ssh.exe` and is never searched on `PATH`.
- **Private key handling.** `sshKeyPath` is passed to `ssh.exe -i` as a path. The program checks whether the file exists and never reads, prints or returns its contents.
- **Remote configuration files.** UDP buffer tuning writes `/etc/sysctl.d/99-tailscale-relay-udp.conf` only when that file is missing or its first line carries this tool's ownership marker, and it saves and re-reads the previous values as a baseline first. Reverting requires a valid baseline; without one it refuses to delete the file or write any value.
- **Clipboard.** The diagnostic summary is written to the system clipboard by the backend. The text is masked first: private key blocks, node keys, e-mail addresses, credential fields and Windows user directory names are removed, and public IPv4/IPv6 addresses keep only their first two groups.

## Things to know before you run it

- **Host keys must be verified first.** SSH uses `StrictHostKeyChecking=yes`. An unknown host key is refused, so connect once by hand, compare the fingerprint with your relay administrator and accept it before using the relay page. A later fingerprint change is refused as well.
- **`/healthz` is a reachability probe only.** The check skips certificate validation, so a green result shows that the address answers with healthy content. It does not prove the peer's identity or that its certificate is valid.
- **Stopping `tailscaled` drops connections.** The Stop Relay operation stops `tailscaled` on the relay host, which disconnects every Tailscale connection that host carries, including sessions you may be using yourself.
- **No shell permission in the web view.** The Tauri capability file grants core window control only. There is no shell, filesystem or HTTP permission for the frontend.
- **Configuration stays local.** `%APPDATA%\stream-relay-console\config.json` holds paths and connection parameters. Keep your local configuration private.
- **Third-party software is not bundled.** Apollo, Osmium and Tailscale installers are not part of this repository. Download them from their official sources. What does ship inside the ZIP is listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

## Hardening tips

- Use a dedicated SSH key for the relay host, and restrict what that account may do with `sudo` rules.
- Keep `relayPort` behind your provider's firewall rules and open only the UDP port you need.
- Review logs in `%LOCALAPPDATA%\stream-relay-console` and all diagnostic exports before sharing. Exports retain private-network and configured relay IPs, device short names, client names and some log fields.
