# stream-relay-console

[![CI](https://github.com/Selenyc/stream-relay-console/actions/workflows/ci.yml/badge.svg)](https://github.com/Selenyc/stream-relay-console/actions/workflows/ci.yml) [![Release](https://github.com/Selenyc/stream-relay-console/actions/workflows/release.yml/badge.svg)](https://github.com/Selenyc/stream-relay-console/releases)

[English](README.md) | [简体中文](README.zh-CN.md)

一个 Windows 桌面控制台，用来按需启停家里的串流环境。它把串流引擎和 Tailscale 一起拉起来、一起停掉，显示每台设备当前走的是哪条链路，并且能通过 SSH 管理自己搭的 Tailscale Peer Relay。

控制台按需启动和停止串流服务，保留各服务现有的启动类型，从不修改启动类型。

## 从 Releases 下载便携版

1. 在 [GitHub Releases](https://github.com/Selenyc/stream-relay-console/releases) 下载 `stream-relay-console-v1.0.1-windows-x64-portable.zip`，对照 `SHA256SUMS.txt` 核验 SHA-256。
2. 解压整个 ZIP，打开 `remote-stream-console.exe`。需要 Windows 10/11 x64 和 Microsoft Edge WebView2 运行时。Tailscale 和你使用的串流引擎（Apollo 或 Osmium）需单独安装。通过 SSH 管理中继时还需要 Windows OpenSSH 客户端；本程序只使用 `%SystemRoot%\System32\OpenSSH\ssh.exe`，不会到 `PATH` 里去找。
3. 首次启动后编辑 `%APPDATA%\stream-relay-console\config.json`，或提前将压缩包内的 `console\config.example.json` 复制到该路径并改名为 `config.json`。修改后重启控制台。可将 `STREAM_RELAY_CONFIG_DIR` 设为绝对目录来覆盖配置位置。
4. 首次连接中继前，请先手动执行一次 `ssh user@host`，与中继管理员核对指纹后再接受。本程序使用 `StrictHostKeyChecking=yes`，未知或已变化的主机密钥一律拒绝，不会静默信任。
5. 诊断导出会保留内网 IP、已配置的中继 IP、设备简称、客户端名称和部分日志字段，粘贴到别处之前请先通读一遍。

在完成受保护目录部署并注册计划任务之前，所有服务启停动作都会被拒绝。日志和动作回执保存在执行动作的账户的 `%LOCALAPPDATA%\stream-relay-console` 目录。

## 部署方式（执行服务动作的前提）

普通解压目录对运行它的人可写。如果管理员在这个目录里点了 UAC，等于用管理员权限执行了别人可以随意改写的脚本。因此控制台拒绝从普通用户可写目录提权或执行动作脚本。受支持的做法是：

1. 由管理员把完整 ZIP 解压到固定本地磁盘上受保护的 `Program Files` 子目录。
2. 控制台由同一个管理员账户运行——即本地 Administrators 组里的普通账户，用自己的凭据确认 UAC，而不是内置 Administrator。
3. 在「日志与诊断」页注册一次 4 个计划任务，之后启停不再弹 UAC。

任务注册之前，每次服务动作都会报错，并提示先部署到受保护目录。`启动远程.bat` 和 `停止远程.bat` 同样适用这条规则，在普通用户可写目录里会直接拒绝执行。

## 它能做什么

- **双引擎互斥。** Osmium 和 Apollo 可以都装，但同一时刻只跑一个。启动其中一个会先停掉另一个，并清理它安装目录下的残留进程。切回去只要点一下。
- **按需启停。** 服务动作通过 4 个已注册的按需计划任务执行。没有受保护部署和已注册任务时，动作会被拒绝，而不是弹 UAC 提权。
- **看真实状态，不看退出码。** 每个动作结束后会重新查一遍服务的实际状态。脚本报成功但服务没到位，界面上按失败处理。
- **链路看得见。** 解析 `tailscale status --json`，逐台设备告诉你是内网直连、公网直连、走自己的中继、走官方 DERP，还是压根没连上。识别不出的传输方式一律标成"未知"，不会算作直连。
- **SSH 管理中继。** 对中继主机只有 6 个固定操作：只读采集、启动、停止、重启、应用 UDP 缓冲优化、恢复。没有自由输入命令的地方。
- **出门前一键自检。** 依次检查服务、端口、Tailscale 登录、目标设备是否在线，并真跑一次 `tailscale ping`，最后告诉你第一个出问题的地方。
- **日志与脱敏诊断摘要。** Apollo 和 Osmium 的日志都是只读解析。诊断摘要会先去掉私钥块、节点密钥、邮箱、常见凭据字段和 Windows 用户名，并缩短公网 IP 后写进剪贴板；内网与中继 IP、设备简称、客户端名称和部分日志字段会保留在文本里。

## 构建环境

| 组件 | 版本 |
| --- | --- |
| Windows | 10（1809 及以上）或 11，x64 |
| Node.js | 22.12+（CI 使用 Node 22） |
| Rust | stable，MSVC x64 工具链 |
| PowerShell | 5.1（系统自带） |
| WebView2 | Tauri v2 需要 |

另外还要装三样第三方软件：**Osmium**、**Apollo**、**Tailscale**。本仓库不附带任何安装包，请各自去官方发布页下载安装。ZIP 内实际打包的组件与许可见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。

中继那边需要一台已经跑着 Tailscale 的 Linux 主机、一个 SSH 账号和一把能配合 `ssh.exe` 使用的私钥。远端脚本通过 `sudo -n` 调用 `systemctl`、`tailscale` 和 `sysctl`，所以那个账号需要相应的 sudo 规则。

## 从源码构建

```powershell
git clone https://github.com/Selenyc/stream-relay-console.git stream-relay-console
cd stream-relay-console\console
npm ci
```

控制台将新配置写到用户目录。用户配置尚未创建时，会尝试迁移有效的旧配置，依次查找 EXE 同级的 `config.json`、解压目录内的 `console\config.json`，以及 EXE 目录上一级的 `console\config.json`。旧文件会保留。

常用配置字段如下。

| 字段 | 含义 |
| --- | --- |
| `aliyunHost` | 中继主机的域名或 IP，默认是占位值 `relay.example.com` |
| `aliyunUser` | 中继主机上的 SSH 用户，默认 `ubuntu` |
| `sshKeyPath` | 私钥路径。留空的话所有 SSH 调用都会直接报错，并提示你去填 |
| `relayPort` | 中继监听的 UDP 端口，默认 `40000` |
| `activeEngine` | `osmium` 或 `apollo` |
| `relayNodeName` | Tailnet 里当中继用的节点短名。留空则不给任何节点打中继标记 |
| `knownPeers` | 需要固定展示的节点名，离线也显示。留空则只展示实际发现的节点 |
| `domesticEndpointPrefixes` | 本机公网端点命中这些前缀就算运营商直连，默认为空 |
| `tailscaleCli` / `apolloLogPath` / `osmiumInstallDir` / `osmiumServiceLogDir` | 指向已安装软件的路径 |

其余字段都有能用的默认值。

开发模式运行：

```powershell
npm run tauri dev
```

构建便携版：

```powershell
.\build.ps1
```

脚本会构建前端和 release EXE，再将 ZIP 和 `SHA256SUMS.txt` 写到仓库根目录的 `dist\release`。Rust 构建会做路径重映射，避免 EXE 里残留构建机的用户目录。

## 计划任务

先把完整解压目录部署到受保护的 `Program Files` 子目录。脚本和各级父目录必须通过所有者与 ACL 检查。随后可从「日志与诊断」页注册，也可以在解压目录运行：

```powershell
.\console\scripts\install-tasks.ps1
```

任务以注册它的管理员账户运行，且只在该账户登录时按需触发。

| 任务 | 动作 |
| --- | --- |
| `RemoteStream-StartOsmium` | `start-osmium` |
| `RemoteStream-StartApollo` | `start-apollo` |
| `RemoteStream-Stop` | `stop` |
| `RemoteStream-RestartTailscale` | `restart-tailscale` |

`remote-action.ps1` 接受 5 个动作字符串：`start-osmium`、`start-apollo`、`start`（`start-apollo` 的别名）、`stop`、`restart-tailscale`，其他一律拒绝。运行 `.\console\scripts\install-tasks.ps1 -Uninstall` 可卸载任务。已注册过旧版任务时，先卸载，再从受保护目录重新注册。

解压目录根部的 `启动远程.bat` 和 `停止远程.bat` 是控制台本身起不来时的应急脚本，它们调用的也是同一个动作脚本，并遵守同一条受保护目录规则。

## 安全边界

- 前端没有 shell、文件系统或 HTTP 权限。Tauri 能力文件只给了核心窗口控制。所有系统操作都要经过 Rust 命令，而命令只接受白名单枚举。
- 提权脚本只在受保护的安装目录下执行。在普通用户可写目录里，控制台拒绝提权，两个 `.bat` 直接拒绝运行。
- `sshKeyPath` 只作为路径交给 `ssh.exe -i`。程序只检查文件存不存在，不读取、不打印、不返回私钥内容。
- `ssh.exe` 只取 `%SystemRoot%\System32\OpenSSH\ssh.exe`，没有 `PATH` 回退，不会用到搜索路径上被提前放好的 `ssh.exe`。
- SSH 使用 `StrictHostKeyChecking=yes`：未知主机密钥直接拒绝，必须先自行核对并记录；指纹变化同样拒绝。
- 远端脚本是编译期常量，只有主机和端口两个占位符，且都经过校验。脚本以 base64 传输、在远端解码，因此路径或占位符里的引号不会破坏命令行。脚本只涉及 systemd、tailscale 和 sysctl，单元测试会扫描全部脚本来确认这一点。
- 应用 UDP 缓冲优化时，只有目标文件不存在、或首行带有本工具归属标记时才会写入；遇到他人的配置文件直接报错拒绝覆盖。写入前会先保存原值基线并回读校验。
- 恢复缓冲必须存在有效基线。缺少基线时脚本拒绝删除文件、也拒绝写任何缓冲值，不会靠猜默认值毁掉已有配置。
- `/healthz` 探测跳过证书校验，只说明该地址能连上并返回了健康内容，不能证明对端身份或证书有效。停止中继主机上的 `tailscaled` 会断开该主机承载的所有 Tailscale 连接，包括你自己正在用的会话。
- `config.json` 只存路径和连接参数，不存密码或密钥内容，并且被 git 排除。

漏洞上报流程见 [SECURITY.md](SECURITY.md)，完整设计见 [docs/architecture.md](https://github.com/Selenyc/stream-relay-console/blob/main/docs/architecture.md)。

## 开发

```powershell
cd console
npm run typecheck     # tsc --noEmit
npm test              # node --test tests/logic.test.mjs
npm run build         # 类型检查 + vite build
```

```powershell
cd console\src-tauri
cargo test
```

`cargo test` 要从源码编译 Tauri，第一次跑会花几分钟。

## 目录结构

```text
console/src/              React 19 + TypeScript 前端（Vite 8、Tailwind 4）
console/src-tauri/src/    Rust 后端：配置、本机服务、Tailscale、SSH、日志、自检
console/scripts/          PowerShell 5.1 计划任务脚本
console/tools/            图标生成、ps1 编码规范化
console/tests/            前端逻辑单测
docs/architecture.md      架构说明
THIRD_PARTY_NOTICES.md    ZIP 内打包组件的第三方许可声明
```

## 许可证

MIT，见 [LICENSE](LICENSE)。
