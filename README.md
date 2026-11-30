# monitor

上游文档：[monitor-document.pages.dev](https://monitor-document.pages.dev)，可查配置、反向代理与主题开发。本仓库的镜像及迁移步骤见下文。

主题站：[monitor-themes.pages.dev](https://monitor-themes.pages.dev)，在线预览各个公开页主题，复制地址即可在面板安装。

## 特性

- 实时监控：秒级实时数据展示
- 轻量高效：Rust 语言构建，低资源占用，极简高效
- 自托管：完全掌控数据隐私，部署简单
- 通知：节点掉线、流量、到期与登录，推送到 Telegram 或自定义 Webhook

## 组成

| 仓库 | 说明 |
|---|---|
| [monitor](https://github.com/mghts/monitor) | hub：后台、API、公开页宿主 |
| [agent](https://github.com/mghts/agent) | Linux agent |
| [monitor-theme-default](https://github.com/monitor-probe/monitor-theme-default) | 内置默认主题 |
| [themes](https://github.com/monitor-probe/themes) | 主题站：收录第三方主题，提供在线预览 |

```
agent (Linux)  ──WebSocket / JSON-RPC 2.0──▶  hub (axum + SQLite)  ──▶  后台 + 状态页
```

## 从上游 Docker 部署迁移

1. 在旧 Hub 的「数据」页导出数据库备份。另备份原 Compose 配置，并保留旧镜像的版本或摘要。安装过自定义主题时，也请备份旧 Hub 的整个 `/data` 挂载。复制整个数据目录前先停止旧 Hub，确保 SQLite 数据和 WAL 一致。
2. 在原 Compose 文件中只把 Hub 的 `image` 改成 `ghcr.io/mghts/monitor:1.5.3`，沿用原来的 Compose 项目、服务名、`/data` 挂载、环境变量、端口、网络和命令行参数。在原目录重新部署该服务，例如服务名为 `monitor` 时：

   ```sh
   docker compose pull monitor
   docker compose up -d --no-deps monitor
   ```

   如果原来使用 `docker run`，复用原命令的参数，只替换镜像。启动新容器前先停止旧容器，避免两个 Hub 同时写同一个库。
3. 在原域名打开面板，确认原密码、节点、历史数据及主题可用，并等已有 Agent 自动重连。保持 Hub 地址不变，Agent 可继续使用原 token。
4. 要把 Agent 也升级到本仓库的版本，在 Hub 切换后用面板生成的升级命令。脚本沿用节点上已有的地址、token 和设置。建议先验证一台，再批量升级。

回滚时先停止新 Hub，将镜像恢复为原版本。需要恢复到迁移前的数据状态时，用停机备份恢复原 `/data`，再启动原 Hub。
