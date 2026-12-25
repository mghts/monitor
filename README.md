# monitor

上游文档：[monitor-document.pages.dev](https://monitor-document.pages.dev)，可查配置、反向代理与主题开发。本仓库的镜像及迁移步骤见下文。

主题站：[monitor-themes.pages.dev](https://monitor-themes.pages.dev)，在线预览各个公开页主题，复制地址即可在面板安装。

## 特性

- 实时监控：秒级实时数据展示
- 轻量高效：Rust 语言构建，低资源占用，极简高效
- 自托管：完全掌控数据隐私，部署简单
- 通知：节点掉线、流量、到期、登录和解锁变化，推送到 Telegram 或自定义 Webhook
- [网络检测](NETWORK_CHECKS.md) 支持按节点检测 22 项平台与服务、8 个 IPv4 黑名单、5 家邮件服务商的 TCP 25 出站连接，支持批量设置、按主题配置首页与详情。新节点默认加入流媒体和 IP 质量检测，不自动公开或通知。

## 组成

| 仓库 | 说明 |
|---|---|
| [monitor](https://github.com/mghts/monitor) | hub：后台、API、公开页宿主 |
| [agent](https://github.com/mghts/agent) | Linux、macOS、Windows 节点 Agent |
| [monitor-theme-default](web-theme.tar.gz) | 内置默认主题的静态安装包，校验值见 [web-theme.pin](web-theme.pin) |
| [themes](https://github.com/monitor-probe/themes) | 主题站：收录第三方主题，提供在线预览 |

```
agent  ──WebSocket / JSON-RPC 2.0──▶  hub (axum + SQLite)  ──▶  后台 + 状态页
```

## 在 macOS 和 Windows 上安装 Hub

从 [Hub Releases](https://github.com/mghts/monitor/releases) 下载 v1.7.0 或更新版本的二进制和同一版本的 `sha256sums.txt`。

| 系统 | 文件 |
|---|---|
| macOS Apple Silicon | `monitor-hub-aarch64-apple-darwin` |
| macOS Intel | `monitor-hub-x86_64-apple-darwin` |
| Windows x64 | `monitor-hub-x86_64-pc-windows-msvc.exe` |
| Windows ARM64 | `monitor-hub-aarch64-pc-windows-msvc.exe` |

把文件移到当前用户的专用目录，在该目录校验 SHA-256，确认与清单中的同名条目一致，然后启动。以下以 Apple Silicon 与 Windows x64 为例。

```bash
shasum -a 256 monitor-hub-aarch64-apple-darwin
chmod +x monitor-hub-aarch64-apple-darwin
./monitor-hub-aarch64-apple-darwin --listen 127.0.0.1:28080 --db monitor.db
```

```powershell
Get-FileHash .\monitor-hub-x86_64-pc-windows-msvc.exe -Algorithm SHA256
.\monitor-hub-x86_64-pc-windows-msvc.exe --listen 127.0.0.1:28080 --db monitor.db
```

打开 `http://127.0.0.1:28080/admin`，首次启动的 `Emergency password` 在终端输出。
按 Ctrl+C 停止。以后从同一目录启动即可沿用数据库与主题。需要接入其他机器时，配置 HTTPS 反向代理。
Windows 和 macOS 目前采用前台启动，升级时停止 Hub、备份数据库并替换二进制。Linux 上仍可使用 systemd 安装脚本或 Docker。

## 识别 Hub 本机节点

在 Linux 上，Hub 会从当前已上报的 Agent 中查找与本机 Linux 启动标识一致的一条节点记录。Hub 和 Agent 共用同一启动标识、且只有一条匹配记录时，`/api/nodes` 和 `/api/ws` 的顶层 `hub_node_id` 会给出该节点 ID。访客只能收到公开节点的 ID。尚未上报、匹配不唯一或节点对当前访问者不可见时返回 `null`。

如果容器读到独立的启动标识、同机配置了多个 Agent，或 Hub 使用 macOS / Windows，可为 Hub 进程设置 `MONITOR_HUB_LOCAL_AGENT_TOKEN_FILE`。它指向当前主机上由 Hub 账号可读的私有文件，内容为本机指定 Agent 的节点 token，或 Linux 安装器生成的 `agent.env`。容器可将该文件只读挂载，保持原凭据的访问权限。Hub 会按该凭据查找已上报的节点。

迁移后，目标主机的 Agent 使用其自己的节点凭据连接新 Hub 并上报。使用凭据文件的部署在目标主机上提供目标 Agent 的凭据文件。识别结果随节点快照更新，由支持该字段的主题使用。

## 访客节点地址

从 Hub v1.12.0 起，`/api/nodes` 与 `/api/ws` 的节点对象包含 `ipv4_a`。它是节点所选公网 IPv4 的第一个八位组，没有可用公网 IPv4 时为 `null`。访客仍只收到公开节点，完整地址仍属于管理员视图。

## 状态页自定义 Header

在探针后台「设置 → 站点 → 自定义 Header」粘贴 HTML 并保存。内容插入状态页与节点详情的 `<head>`，切换主题时保留。可直接粘贴完整的 `<script>`，样式可以放在 `<style>` 标签内。
旧版站点 CSS 会以样式表链接显示在同一输入框中，保留该链接即可继续使用原样式。清空并保存可停用整个自定义 Header。

## 主题设置

后台按行显示设置，较长的表单通过分组切换。主题可在 `theme.json` 声明 `"settings_palette": "neutral"`，让设置弹窗使用明暗两套中性色。该预设仅用于弹窗及其下拉菜单。

## 后台设置

后台亮色与暗色沿用 Monitor M 的浅灰和暖灰配色。「设置」分为「站点」和「访问与代理」。站点图标选中后立即生效，其余修改通过页尾的「保存」提交。

历史记录可保留 1–365 天，默认为 30 天。最近 7 天按分钟保存，更早的记录按小时汇总。累计流量另行保留。时区用于计算每日流量、到期和通知。

## 从上游 Docker 部署迁移

1. 在旧 Hub 的「数据」页导出数据库备份。另备份原 Compose 配置，并保留旧镜像的版本或摘要。安装过自定义主题时，也请备份旧 Hub 的整个 `/data` 挂载。复制整个数据目录前先停止旧 Hub，确保 SQLite 数据和 WAL 一致。
2. 在原 Compose 文件中只把 Hub 的 `image` 改成 `ghcr.io/mghts/monitor:1.5.3`，沿用原来的 Compose 项目、服务名、`/data` 挂载、环境变量、端口、网络和命令行参数。在原目录重新部署该服务，例如服务名为 `monitor` 时：

   ```sh
   docker compose pull monitor
   docker compose up -d --no-deps monitor
   ```

   如果原来使用 `docker run`，复用原命令的参数，只替换镜像。启动新容器前先停止旧容器，避免两个 Hub 同时写同一个库。
3. 在原域名打开面板，确认原密码、节点、历史数据及主题可用，并等已有 Agent 自动重连。保持 Hub 地址不变，Agent 可继续使用原 token。
4. 要把 Agent 也升级到本仓库的版本，在 Hub 切换后按[手动升级步骤](https://monitor-document.pages.dev/install/batch#升级命令)操作。脚本沿用节点上已有的地址、token 和设置。建议先验证一台，再批量升级。

回滚时先停止新 Hub，将镜像恢复为原版本。需要恢复到迁移前的数据状态时，用停机备份恢复原 `/data`，再启动原 Hub。

## 从后台批量升级 Agent

面板生成的 Linux 单台和批量安装命令默认带 `--manage-upgrades`。已安装但尚未启用后台升级的 Linux 节点可重跑该节点的安装命令，或以 root 执行以下命令。安装后的监督进程和 Agent 均以 `monitor-agent` 用户运行。

```sh
curl -fsSL https://你的-Hub-域名/install.sh | sudo sh -s -- --upgrade --manage-upgrades
```

macOS 和 Windows 从 Hub v1.8.0 和 Agent v1.5.0 起支持后台升级。已有桌面节点在「节点」页打开原节点的安装弹窗，选对应系统，在原用户账号下重跑一次安装命令。安装器沿用原节点凭证和上报间隔。

「更新」页显示可后台升级的在线节点数。点击「一键升级」后，符合条件的节点在下一次轮询时领取任务并行升级。节点在本机验签，新版未上报时恢复上一版。手动暂停或收到失败报告时，Hub 暂停向尚未领取任务的节点发放任务，已经开始的节点继续处理。离线节点可等上线后再发起，Hub 重启后可重新发起未完成的升级。

Linux 节点手动重装时可用 `--no-manage-upgrades` 关闭后台升级。
