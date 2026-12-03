# PicCove（图湾）`v0.8` 一键引导部署、Rust 原生运维 `piccovectl` 演进与全链路去 Python 化方案集

> **当前状态**：✅ **已完成全部实施与独立验收（Wave 1 ~ Wave 4 全部落地，全仓零 Python）**  
> **基线版本**：`main` 分支 `60c76a9`（`v0.7.0`）  
> **对标参考**：`dovetaill/vless-chain`（`scripts/install-server.sh` + Rust `chainctl` + Rust `xtask`）  
> **联合编制**：Antigravity (AGY) 总架构师与代码监工 + Codex (`gpt-6.2-astra` 最高推理强度只读交叉审计)

---

## 一、先回答核心问题：把当前项目部署到其他服务器，现在怎么弄 vs 改造后怎么弄？

### 1. 现状（`v0.7.0` 已有基础，但体验卡点明显）
PicCove 在早期版本中已经具备了雏形的 [install-server.sh](file:///home/wwwroot/piccove/scripts/install-server.sh) 和 Rust 编写的 **`piccovectl`**（[apps/api/src/ctl/mod.rs](file:///home/wwwroot/piccove/apps/api/src/ctl/mod.rs)），但与您成熟的 `vless-chain` 相比，**目前往新服务器上部署和日常运维仍有 5 大断层**：
1. **不能像 `vless-chain` 那样无参一键跑通**：直接执行 `curl -fsSL .../install-server.sh | sudo sh` 会立刻报错 `请指定 install 或 update。` 退出；管道下未重绑 `/dev/tty` 无法交互提问；全新 VPS 未预装 Docker / Compose / Buildx 时直接中断退出。
2. **装完不能直接通过域名访问**：现有安装只启动 `127.0.0.1:18081` 容器，**不会配置宿主机 Nginx 也不会申请 HTTPS 证书**，每次换服务器都要手工装 Nginx、手工申请证书、手工粘贴 45 行流式反代配置，再去翻 `/opt/piccove/.env` 找初始密码。
3. **`piccovectl` 缺少账号与密码运维能力**：目前只有 `reset-2fa <username>`，**无法列出用户、无法在命令行修改/重置管理员或普通用户密码、无法创建账号或启停用户、无法在换域名后清理失效 Passkey**；且 `logs` 不支持 `-f` 实时跟随，没有 `access`、`config`（改域名/端口）、`doctor`、`uninstall`（卸载）。
4. **整站搬家恢复存在破坏性顺序隐患**：经 AGY × Codex 联合审计发现，现有 `piccovectl restore` 先直接覆盖生产库、再删空原图目录解压，中途磁盘满或旧版备份恢复到新版实例时有损坏现场风险。
5. **仓库历史遗留 Python 脚本（已在 v0.8 彻底清零）**：在 `v0.7.0` 基线中，打包发版（原 `scripts/release.py`、`scripts/publish.py`）、安装冒烟（原 `scripts/smoke.py`）及 CI 验收曾依赖 Python 且硬编码仅支持 `Linux x86_64`，现已全部迁移至纯 Rust [xtask.rs](file:///home/wwwroot/piccove/apps/api/src/bin/xtask.rs) 与 [apps/api/src/task/](file:///home/wwwroot/piccove/apps/api/src/task/mod.rs) 并支持 `x86_64` + `aarch64` 双架构。

---

### 2. 演进后目标体验（`v0.8` 完整对齐 `vless-chain` 丝滑体验）

#### 场景 A：全新服务器一键交互部署（零参数向导）
在任何全新 Linux 服务器（`x86_64` 或 `ARM64`，Debian / Ubuntu / Rocky / Alpine 等）直接运行：
```sh
curl -fsSL https://raw.githubusercontent.com/dovetaill/PicCove/main/scripts/install-server.sh | sudo sh
```
1. 引导脚本自动检测系统架构、校验下载最新正式版 `piccovectl` 并重绑 `/dev/tty` 进入中文交互向导 `piccovectl setup`；
2. 若新机未装 Docker Engine / Compose v2 / Buildx，向导询问确认后自动通过官方源安装并启用；
3. 向导交互选择入口模式：
   - **模式 1 · 自动 HTTPS 建站（推荐新机）**：输入域名（如 `img.example.com`），由 Rust 原生安装/检查宿主机 Nginx（绝不覆盖其他站点）、通过内置纯 Rust ACME 自动签发 Let's Encrypt 证书并配置 12 小时自动续期定时任务，自动写入大视频零缓冲反代配置；
   - **模式 2 · 接入已有反代 / 1Panel / Caddy / 隧道**：仅绑定 `127.0.0.1:端口`，自动打印按当前端口与域名生成的即贴即用 Nginx/Caddy 配置片段；
4. 自动完成镜像构建、健康自检、注册宿主机 `piccove-web-manager` 服务与 `/usr/local/bin/piccovectl`，屏显访问地址、管理员账号与一次性初始密码（随后自动从 `.env` 抹除明文初始密码防残留误导）。
5. 同样支持一行非交互自动化部署：
   ```sh
   curl -fsSL https://raw.githubusercontent.com/dovetaill/PicCove/main/scripts/install-server.sh | sudo sh -s -- install --domain img.example.com --non-interactive
   ```

#### 场景 B：将当前这台服务器的数据整站迁移到新服务器
1. **旧服务器打包一致性快照**：`sudo piccovectl backup`（保存数据库、本机原图卷、`master.key` 远端存储解密主密钥、多盘清单与 `SHA256SUMS`）；
2. **传输备份目录到新服务器**：`rsync -aP /var/backups/piccove/manual-xxx/ root@新服务器:/var/backups/piccove/migrate/`；
3. **新服务器一键安装并无损恢复**：在新机跑完上方一键安装命令后，执行 `sudo piccovectl restore --backup /var/backups/piccove/migrate`（若同时换了新域名，再执行 `sudo piccovectl config --domain 新域名` 即可无缝切换！）。

#### 场景 C：日常运维与用户密码管理（`piccovectl`，纯 Rust 原生）
直接输入 `piccovectl`（非 root 自动调用 `sudo` 提权）打开中文交互菜单，或直接执行子命令：
```sh
piccovectl                              # 打开中文分组交互运维菜单（支持上下键与快捷键）
piccovectl access                       # 查看站点地址、监听端口、HTTPS 证书有效期与管理员账号
piccovectl status                       # 查看容器、数据库与宿主机管理服务状态（免写锁，升级中也可看）
piccovectl start | stop | restart       # 启动 / 停止 / 重启并自动跑完整健康检查
piccovectl logs [-f] [--service api]    # 实时流式查看 api / web / postgres / manager 日志
piccovectl update                       # 零停机预构建并升级至最新正式版（支持 --package 本地/HTTPS 包）
piccovectl config --domain img.new.com  # 修改域名、Origin、本机端口、反代信任或联系地址
piccovectl user list                    # 列出全部用户（角色、状态、已用容量/配额、2FA/Passkey 绑定数）
piccovectl user passwd <用户名>         # 修改/重置任意用户或管理员密码（隐藏输入或 --generate 随机生成）
piccovectl user create <用户名>         # 命令行创建普通用户或管理员（--admin --quota-gb 10）
piccovectl user enable|disable <用户名> # 启用或禁用普通用户（自动吊销会话与上传令牌）
piccovectl user reset-auth <用户名>     # 重置 TOTP 二步验证、Passkey 通行密钥并解除登录限流锁定
piccovectl backup [--keep 7]            # 一致性备份并按份数轮转
piccovectl restore --backup <目录>      # 候选库+同卷暂存目录原子安全恢复（支持跨版本/跨架构）
piccovectl doctor                       # 全链路自检（Docker、DB、存储挂载 dev:ino、主密钥、证书有效期）
piccovectl uninstall [--purge]          # 安全卸载（可选保留数据卷，或输入 PURGE 彻底销毁）
```

---

## 二、核心架构决策摘要（反过度设计守卫）

1. **保留 Docker Compose 三容器运行基座（`postgres:16-alpine` + `api` + `web`），不折腾宿主机裸装 PostgreSQL**：
   - `vless-chain` 裸跑 systemd 是因为它用嵌入式 SQLite；而 PicCove 深度依赖 PostgreSQL 16。保留 Compose `postgres:16-alpine` 能 **100% 兼容现有 `/opt/piccove` 存量安装与备份格式**，彻底规避不同 Linux 发行版自带 PG 13/14/15/16/17 版本分裂与 `pg_hba.conf` 冲突；新机缺 Docker 时由 `piccovectl setup` 自动安装即可。
2. **运维工具命名定为 `piccovectl`（延续 PicCove 既有命名，绝不使用 `chainctl`）**：
   - 与 `apps/api` 共享 `account.rs`（用户名校验 + `Argon2id` 密码哈希）与 `storage/crypto.rs`（主密钥解析），保证单一事实源。
3. **构建、发版、GitHub Release 发布与冒烟测试全面迁移至 Rust `xtask`，彻底清零 Python**：
   - 新增 `apps/api/src/bin/xtask.rs`（及 `apps/api/src/task/*`），替代 `scripts/release.py`、`scripts/publish.py`、`scripts/smoke.py` 与全部 `tests/*.py`，使服务端安装、日常运维、源码构建、CI 回归与发版全链路 **零 Python 依赖**。
4. **原生支持 `Linux x86_64` + `Linux ARM64 (aarch64)` 双架构静态 musl 发行包**。

---

## 三、文档导航（原因 → 方案 → 计划 → 实施）

请按顺序审阅以下四份详细设计文档，确认无误后我们将严格按文档分波次实施：

1. **[01-原因分析与架构交叉审计报告.md](file:///home/wwwroot/piccove/docs/v0.8-deploy-ops-plan/01-原因分析与架构交叉审计报告.md)** —— **【原因篇】** 现有 `v0.7.0` 部署与运维 6 大痛点、存量隐性 Bug 源码级定位、AGY × Codex 交叉审查共识与反过度防御裁定。
2. **[02-技术方案与全栈架构设计.md](file:///home/wwwroot/piccove/docs/v0.8-deploy-ops-plan/02-技术方案与全栈架构设计.md)** —— **【方案篇】** `install-server.sh` 引导器、`piccovectl` 全模块架构、自动 HTTPS（Rust ACME + Nginx）与外部反代双模式、用户密码事务模型、原子 `restore` 与 Rust `xtask` 详细设计。
3. **[03-分阶段演进计划与里程碑排期.md](file:///home/wwwroot/piccove/docs/v0.8-deploy-ops-plan/03-分阶段演进计划与里程碑排期.md)** —— **【计划篇】** `Wave 1 ~ Wave 4` 分波次演进路线、前向兼容矩阵与验收门槛。
4. **[04-实施手册与AGYxCodex协作监督规范.md](file:///home/wwwroot/piccove/docs/v0.8-deploy-ops-plan/04-实施手册与AGYxCodex协作监督规范.md)** —— **【实施篇】** 文件级增改清单、安全与并发强制不变量、AGY 监督 Codex 编码的 7 条反过度防御铁律、跨服务器部署与迁移实操 SOP。
