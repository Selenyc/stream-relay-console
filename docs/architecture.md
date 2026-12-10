# 架构说明

本文描述 `stream-relay-console` 的运行时结构、权限模型与安全边界。所有地址、主机名与路径在仓库中均为占位值，实际取值来自本机 `%APPDATA%\stream-relay-console\config.json`（可用绝对路径 `STREAM_RELAY_CONFIG_DIR` 指定配置目录）。

## 1. 组件划分

```text
console/
├── src/                 React 19 + TypeScript 前端（Vite 8 + Tailwind 4）
├── src-tauri/           Tauri v2 + Rust 后端
│   └── src/
│       ├── config_store.rs      配置定位、校验与回写
│       ├── local_services.rs    本机服务查询与白名单动作
│       ├── tailscale_monitor.rs Tailnet 状态、路径分类与 ping
│       ├── aliyun_ssh.rs        中继主机白名单 SSH 操作
│       ├── apollo_log.rs        Apollo 日志只读解析
│       ├── osmium_log.rs        Osmium 日志只读解析
│       ├── preflight.rs         出门前一键链路自检
│       ├── diagnostics.rs       诊断摘要脱敏
│       ├── proc_util.rs         子进程执行与超时控制
│       ├── clipboard.rs         Win32 剪贴板写入
│       ├── tray.rs / wallpaper.rs / lib.rs / main.rs
├── scripts/             PowerShell 5.1 提权脚本
├── tools/               图标生成与 ps1 编码规范化
└── tests/               前端纯逻辑单测（node --test）
```

前端不直接接触系统能力。所有系统操作都经由 Tauri 自定义命令进入 Rust 后端，前端只能传入白名单枚举名。

## 2. 双引擎互斥

控制台同时管理两个串流引擎，同一时刻只允许一个运行：

| 引擎 | Windows 服务 | 说明 |
| --- | --- | --- |
| Osmium | `OsmiumSvc` | 无界面服务模式，需要 `HKLM\SOFTWARE\Osmium\ServiceAutoStart = 1` 且 ServiceProfile 凭据齐全 |
| Apollo | `ApolloService` | 需要 4 个串流端口监听与虚拟显示器驱动 |

互斥规则：

- `start-osmium` 先停 Apollo 并清理归属其安装目录的残留进程，再启动 Tailscale 与 Osmium。
- `start-apollo` 先停 Osmium 并等待其服务宿主退出，再启动 Tailscale 与 Apollo。
- 任何动作结束后都会重新查询服务真实状态，脚本报告成功但服务状态与预期不符时，界面按失败处理。
- 所有动作只启动和停止服务，保留各服务现有的启动类型；控制台不创建开机或登录触发器，也不修改启动类型。

## 3. 四个免 UAC 计划任务

`console/scripts/install-tasks.ps1` 注册以下任务（`RunLevel = Highest`，无触发器，仅按需触发）：

| 任务名 | 动作 |
| --- | --- |
| `RemoteStream-StartOsmium` | `remote-action.ps1 -Action start-osmium` |
| `RemoteStream-StartApollo` | `remote-action.ps1 -Action start-apollo` |
| `RemoteStream-Stop` | `remote-action.ps1 -Action stop` |
| `RemoteStream-RestartTailscale` | `remote-action.ps1 -Action restart-tailscale` |

`remote-action.ps1` 接受的动作字符串共 5 个：`start-osmium`、`start-apollo`、`start`（`start-apollo` 的别名）、`stop`、`restart-tailscale`。其余字符串一律拒绝。

动作执行链路：

1. 后端先用 `schtasks /Query` 确认任务已注册，再通过 `install-tasks.ps1 -RunAction` 校验任务定义、执行账户和脚本路径权限。通过校验后才触发任务。
2. 任务未注册或校验失败时，后端会先确认动作脚本位于受保护安装目录（`Program Files` 子目录、固定磁盘）内；不在受保护目录时直接拒绝，不发起 UAC 提权。只有在受保护目录内才会请求单次 UAC。
3. `remote-action.ps1` 把结果原子写入 `%LOCALAPPDATA%\stream-relay-console\last-action.json`，后端轮询该回执，最长 30 秒。
4. 回执到达后再查一次服务真实状态，两者一致才算成功。

注册前会检查固定磁盘的 `Program Files` 子目录、脚本及各级父目录的所有者与 ACL，并拒绝重解析点。注册和卸载需要管理员权限。配置文件不会参与提权脚本定位。
根目录的 `启动远程.bat` / `停止远程.bat` 遵守同一条规则：在普通用户可写目录中直接拒绝执行或提权。

## 4. 六个中继 SSH 白名单操作

`aliyun_ssh.rs` 中的 `AliyunOp` 枚举固定 6 个操作，前端只能传枚举名：

| 操作 | 作用 | 是否变更 |
| --- | --- | --- |
| `Inspect` | 只读采集服务状态、UDP 监听、网卡吞吐、内核缓冲与丢包计数 | 否 |
| `StartRelay` | 启动 `tailscaled` 并确认中继端口与静态端点 | 是 |
| `StopRelay` | 清除中继配置并停止 `tailscaled`（会断开该主机承载的所有 Tailscale 连接） | 是 |
| `RestartRelay` | 重启 `tailscaled` 并重新确认配置 | 是 |
| `ApplyUdpTuning` | 目标文件不存在或首行带本工具归属标记时，先保存并回读校验原值基线，再写入 `/etc/sysctl.d/99-tailscale-relay-udp.conf` 并立即生效；遇到他人配置直接报错 | 是 |
| `RevertUdpTuning` | 仅在存在有效基线时删除调优文件并按基线还原；缺少基线或文件不带归属标记时报错，不删除文件、不写任何缓冲值 | 是 |

远端脚本是编译期常量，只替换已校验的 `{HOST}` 与 `{PORT}` 占位符。脚本以 base64 传输，远端解码后交给 `bash -c` 执行，路径或占位符里的引号不会破坏命令行。

## 5. Tailscale 状态与路径识别

`tailscale_monitor.rs` 解析 `tailscale status --json`：

- 本机公网端点取第一个类别为 `public` 的地址；命中 `domesticEndpointPrefixes` 时标记为运营商直连。
- 每个节点的路径分为 `direct`（内网 / 公网直连）、`peer_relay`（经自建中继）、`derp`（官方中继）、`idle`、`offline`、`unknown`。
- 无法识别的传输方式一律归为 `unknown`，不当作直连。
- 中继节点只按配置中的 `relayNodeName` 匹配，未配置时不标记任何节点。
- 实时速率由两次累计字节数计算，计数回退时记为 0。

## 6. 诊断摘要脱敏

`diagnostics.rs` 在生成诊断摘要时依次处理：

- 私钥 PEM 块、节点密钥、邮箱、`Authorization` / `Cookie`、常见凭据键值、Windows 用户目录名。
- 公网 IPv4 与 IPv6 只保留前两段；内网、CGNAT 与中继端点保留。
- Osmium 日志中的设备号与会话号替换为 `***`。

摘要文本由后端直接写入系统剪贴板，不经过 WebView 剪贴板权限。脱敏后仍会保留内网与中继 IP、设备简称、客户端名称和部分日志字段，分享前需要自行复查。

## 7. 安全边界

- **命令白名单**：本机动作与中继操作都是枚举，前端无法透传任意命令字符串。
- **受保护目录才提权**：动作脚本只有在受保护安装目录（`Program Files` 子目录、固定磁盘）内才允许执行或提权；普通用户可写目录一律拒绝，两个应急 `.bat` 同样拒绝执行。
- **私钥只传路径**：`sshKeyPath` 仅作为 `ssh.exe -i` 的参数出现，程序只检查文件是否存在，不读取、打印或返回其内容。留空时所有 SSH 调用直接报错并提示填写。
- **SSH 客户端固定路径**：只使用 `%SystemRoot%\System32\OpenSSH\ssh.exe`，不回退 `PATH` 搜索。
- **无 shell 执行权限**：Tauri 能力文件只授予核心窗口控制，没有任何 shell 或文件系统权限；管理页 URL 只允许 `localhost` / `127.0.0.1`。
- **主机密钥必须先核对**：SSH 使用 `StrictHostKeyChecking=yes`，未知或已变化的主机密钥一律拒绝，需要先手动连接一次并核对指纹。
- **远端脚本范围**：只涉及 systemd、tailscale 与 sysctl，不触碰 Web 服务、数据库、防火墙与 DNS。单元测试会扫描全部脚本确认这一点。
- **不覆盖他人配置**：UDP 调优只在目标文件缺失或带本工具归属标记时写入；恢复必须有有效基线，缺基线时不删文件、不写默认值。
- **`/healthz` 边界**：探测跳过证书校验，只作可达性参考，不证明对端身份或证书有效；停止 `tailscaled` 会断开该主机承载的所有 Tailscale 连接。
- **超时与窗口**：SSH 单次执行硬超时 15 秒，`ConnectTimeout=6`；子进程以 `CREATE_NO_WINDOW` 启动。
- **配置不含机密**：`config.json` 只保存路径与连接参数，不保存密码或私钥内容；该文件被 `.gitignore` 排除。
