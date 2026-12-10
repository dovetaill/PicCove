# PicCove · 图湾

**让每一张图片，都有它的归处。**

面向自用和小范围开放的图片与视频托管平台。保存原图与原画视频、整理多级相册、复制外链，支持异构多存储挂载，并由管理员控制注册、用户配额和内容下架。

[安装](#安装与本机试用) · [正式上线](#正式上线) · [使用说明](#使用说明) · [自测](#如何自测) · [构建与发版](#构建与-github-发版)

Android 原生客户端（Kotlin + Jetpack Compose）支持网页扫码免密配对、WorkManager 手机相册单向自动备份、原画视频 Range 流式播放、系统分享接图、多级相册与私密二维码分享。[安卓安装、构建和使用说明](docs/ANDROID.md)

自建站点的 HTTPS 反向代理与宿主机 AI 网关示例见[部署指南](docs/DEPLOY.md)。

> Linux x86_64 和 aarch64 分别原生构建。通过 GitHub Release 分发 API、Web 和 Rust 运维工具。页面截图来自实际运行的 PicCove，图片和账号为演示数据。[dovetaill/PicCove](https://github.com/dovetaill/PicCove)

## 一键管理

首次安装：

```sh
curl -fsSL https://raw.githubusercontent.com/dovetaill/PicCove/main/scripts/install-server.sh | sudo sh
```

安装后运行 `sudo piccovectl` 打开中文菜单，或执行 `sudo piccovectl update` 升级。升级成功不保留旧程序版本，不自动备份；需要备份时显式运行 `piccovectl backup`。默认目录 `/opt/piccove`，本机端口 `18081`。

[安装参数、命令及失败处理](docs/OPERATIONS.md)。GitHub Release 同时分发 Linux `x86_64` / `aarch64` 服务端压缩包、独立 `piccovectl` 运维工具与 Android 客户端 APK。

## 页面预览

### 首页

![PicCove 首页](docs/screenshots/home.png)

### 用户图片库

![图片上传与管理](docs/screenshots/gallery.png)

### 管理员控制台

![用户与配额管理](docs/screenshots/admin.png)

## 可以做什么

- **家庭相册 + 自建图床双轨工作台**：统一底层存储去重，按「家庭相册」「图床外链」「双栖共享」自由分流与一键流转；支持桌面与移动端 PWA 独立窗口安装。
- **批量上传、原画视频托管与论坛外链**：在 `/app/upload` 批量工作台选择、拖入或粘贴图片（JPEG、PNG、WebP、GIF，后台可调 1–200 MiB，默认 20 MiB）与原画视频（MP4、MOV、WebM 流式上传与 HTTP Range 拖拽播放，后台可调 10 MiB–20 GiB，默认 2 GiB）。可调整队列和外链输出顺序，批量复制 URL 直链、Markdown、BBCode 或 HTML。
- **多对多虚拟相册、相机 EXIF 与专业灯箱**：同一张图片可同时归入多个相册而不占双份空间；自动提取机身、镜头、焦段、光圈、快门、ISO 等 EXIF 拍摄参数，支持在线编辑拍摄时间与地点、90° 顺逆时针无损级像素旋转；灯箱支持滚轮与按钮无级缩放平移、幻灯片轮播与原图直下。
- **零临时文件流式 ZIP64 打包与受控密码分享**：支持图库多选、整本相册及访客分享页浏览器原生流式 ZIP / ZIP64（单次最高 20 GiB）打包下载；单图与相册私密分享均支持可选提取密码（4–32 位）、查看次数与到期限制、防预抓取阅后即焚确认页、独立下载开关与一键二维码生成。
- **30 天防误删回收站**：前台删除默认进入回收站（管理员可在 1–365 天间调整保留天数），期间暂停外链与分享访问，支持随时一键恢复原位或彻底销毁释放配额。
- **安全登录与 API 令牌**：支持 Passkey 通行密钥、密码 + TOTP 二步验证及一次性恢复码；为 PicGo、ShareX、Typora 等工具创建独立上传 API Token，内置配置说明与 ShareX `.sxcu` 配置文件一键导出，可指定默认相册、默认归属空间和公开状态。
- **AI 创作台与本地智能相册**：AI 工作室支持文生图、历史版本微调及画笔蒙版局部重绘；智能相册支持场景分类、本地 ONNX 人像自动聚类（多人合照归属、改名搜索与人物合并）及「城市 → 区县 → 街道」三级拍摄地点归档，后台内置高德/腾讯逆地理与离线人像模型配置指引。
- **异构多存储与多用户配额运维**：统一支持本机多目录、S3 兼容对象存储（R2/MinIO/COS/OSS）、WebDAV、SFTP、FTP/FTPS、OneDrive、Google Drive 与 OpenList 共 8 类存储驱动（AES-256-GCM 凭据加密，内置各云盘与存储后台分步图文配置教程及 Google 客户端 JSON 导入），支持按相册绑定存储及后台在线跨存储迁移；管理员可控制注册开关、创建账号、重置密码、禁用用户与配额管理（新用户默认 1 GiB，本机剩余磁盘小于 1 GiB 时自动暂停上传）。

Web 上传可选公开或私有，默认公开。安卓新上传默认私有。公开外链可直接访问，私有图片可通过单独授权的私密链接分享。管理员可查看原图。删除相册保留图片，修改展示名或移动相册保留原外链。

## 安装与本机试用

### 环境要求

| 用途 | 要求 |
| --- | --- |
| 安装发行包 | Linux x86_64 或 aarch64 的对应架构发行包、tar、sha256sum 或 shasum（联网下载需 curl）。向导可安装 Docker Engine、Compose v2.20.2+ 和 Buildx |
| 本地源码构建 | Rust 1.96.0（含 rustfmt 和宿主架构的 musl 目标）、Node.js 22+、npm、musl-gcc，以及用于测试的 PostgreSQL |
| 存储 | 为 PostgreSQL、原图与备份预留磁盘；API 的上传保护阈值之外还需要图片空间 |

安装发行包**无需在服务器安装 Python、Rust 或 Node.js**。安装脚本会生成配置、构建两个轻量运行镜像并启动 API、网页和 PostgreSQL。首次需要访问容器镜像仓库。新服务器可用 `--domain img.example.com` 配置宿主机 Nginx、申请 HTTPS 证书并每 12 小时检查续期。已有反向代理使用 `--origin https://img.example.com`。公网端口按所选方式自行放行。

### 本机试用

```sh
curl -fsSL https://raw.githubusercontent.com/dovetaill/PicCove/main/scripts/install-server.sh | sudo sh -s -- --non-interactive --origin http://127.0.0.1:18081 --port 18081
```

浏览器打开 `http://127.0.0.1:18081`，用户名 `admin`。新建管理员的初始密码在安装验收后显示一次，随后清空 `.env` 中的引导密码。登录后在账号设置中修改密码。已有管理员不会因重启或更改初始化变量而被重置。

首次安装失败时保留目录和 `.env`，按[运维文档](docs/OPERATIONS.md)排查，不重新生成数据库密码。

服务仅绑定服务器的 `127.0.0.1`。如果在远程 VPS 上试用，通过 SSH 隧道访问：

```bash
ssh -L 18081:127.0.0.1:18081 your-user@your-server
```

保持该 SSH 会话，在自己电脑打开 `http://127.0.0.1:18081`。需要多个独立安装时，分别指定不同目录、`--project` 和 `--port`，Origin 的端口也必须对应。

## 正式上线

支持**宿主机受管 HTTPS（推荐全新服务器）**与**接入已有反向代理**两种上线模式：

### 模式 A：自动配置宿主机 Nginx 与 Let's Encrypt 证书（全新服务器推荐）

将域名解析到本机公网 IP 并放行 80/443 端口后，可直接运行零参数交互向导（`curl ... | sudo sh` 选择第 1 项），或执行非交互命令：

```bash
# 默认 HTTP-01 自动签发并开启每 12 小时续期检查（需域名直连本机，未开启 CDN 代理）
curl -fsSL https://raw.githubusercontent.com/dovetaill/PicCove/main/scripts/install-server.sh | sudo sh -s -- --non-interactive --domain img.example.com --contact mailto:admin@example.com

# 开启 Cloudflare CDN（小黄云）或未开放公网 80 端口时，直接传入 API Token（自动创建 0600 受管凭据文件）
# 若宿主机挂载了独立大容量数据盘（如 /data），可同时加 --data-dir /data/piccove/storage 实现“程序在系统盘、原图在挂载盘”
curl -fsSL https://raw.githubusercontent.com/dovetaill/PicCove/main/scripts/install-server.sh | sudo sh -s -- --non-interactive --domain img.example.com --cloudflare-token <你的Cloudflare_API_Token> --data-dir /data/piccove/storage
```

### 模式 B：接入已有反向代理（1Panel / Caddy / OpenResty / Cloudflare Tunnel）

1. 将实际域名解析到服务器，在你现有的站点管理方式中配置有效 HTTPS。
2. 使用 `--origin`（或 `--domain img.example.com --external-proxy`）仅启动本机回环监听：

   ```bash
   curl -fsSL https://raw.githubusercontent.com/dovetaill/PicCove/main/scripts/install-server.sh | sudo sh -s -- --non-interactive --origin https://img.example.com --port 18081 --contact mailto:admin@example.com
   ```

3. 在**该域名已有的 HTTPS server 块**中，合入零缓冲流式反向代理规则（完整模板见[部署指南](docs/DEPLOY.md)）：

   ```nginx
   client_max_body_size 0;
   proxy_http_version 1.1;
   proxy_set_header Connection "";
   proxy_set_header Host $http_host;
   proxy_set_header Origin $http_origin;
   proxy_set_header X-Real-IP $remote_addr;
   proxy_set_header X-Forwarded-Proto https;

   location /api/ {
       proxy_request_buffering off;
       proxy_buffering off;
       proxy_read_timeout 3600s;
       proxy_send_timeout 3600s;
       proxy_pass http://127.0.0.1:18081;
   }
   location / {
       proxy_pass http://127.0.0.1:18081;
   }
   ```

4. 打开域名完成下方人工自测，再配置独立服务器备份。确定管理员联系方式、模板使用授权及项目命名后，再邀请用户。

`PICCOVE_ORIGIN` 必须精确匹配浏览器地址：协议、主机和非默认端口一致，不带路径或末尾 `/`。HTTPS Origin 会启用 Secure Cookie。安装端不会公开数据库或 API 端口，图片与接口通过同一个网站访问。

默认限流使用连接来源 IP；若已在上方反向代理配置 `proxy_set_header X-Real-IP $remote_addr;`，可在安装目录 `.env` 中增加 `PICCOVE_TRUST_PROXY=true` 按真实访客 IP 限流（登录同时具备按账号失败次数限流保护）。

## 使用说明

### 普通用户

1. 登录 `/login`；管理员开放注册后，首页才显示注册入口。
2. 在「上传工作台」确认目标相册、公开状态和元数据选项，再提交批次。上传中可追加、移除排队项或停止后续上传。待传文件按账号保存在本浏览器，刷新后可重试未完成项；结果未知时先与服务端核对。清理浏览器数据会丢失本地队列。
3. 图片卡片「复制」可直接复制直链；「更多 → 选择链接格式」、选图后的「复制链接」和上传结果的「复制本次链接」使用同一格式预览。私有、待清理或审核限制图片会被跳过并提示。复制需要 HTTPS，或浏览器认可的 localhost 环境。
4. 在「相册」创建后直接进入相册，可上传或「从图库移入」，也可勾选图片在移动弹窗中开启「保留原相册归属」实现一图多相册共享，或一键打包下载整本相册 ZIP。移出相册保留原图和外链；在详情抽屉可编辑名称、多相册归属、所属空间、拍摄时间与地点。
5. 图库删除默认移入「回收站」（保留期内可随时恢复），在回收站中执行「彻底删除」或清空回收站后才会物理销毁文件并释放存储配额。
6. 在「账号设置」修改用户名（包括默认 `admin`）、密码，或绑定验证器与 Passkey。修改密码后所有设备需重新登录；修改其他安全设置会退出其他设备。忘记密码请联系管理员。

Passkey 绑定需要 HTTPS（本机 localhost 除外），迁移域名后需要重新绑定。开启 TOTP 时请保存系统显示的恢复码，每个恢复码只能使用一次。重新生成后，旧恢复码全部失效。管理员重置密码不会解除二步验证。

### 管理员

- **用户与配额**：创建账号，调整容量、禁用用户或重置密码。降低配额不删除已有图片，只阻止超额上传。
- **全部图片**：查看和删除用户托管的图片。
- **站点设置**可配置注册开关和站点联系地址。注册默认关闭，已有账号仍可使用。
- 禁用账号会撤销登录、阻止上传，但保留图片外链。需要下架图片时请单独删除。

## 如何自测

### 上线前手工验收

使用管理员和新建的普通账号，分别在两个浏览器会话中操作：

- [ ] 默认没有注册入口；开启后能够注册；关闭后直接访问 `/register` 也不能提交注册。
- [ ] 上传 JPEG、PNG、WebP、GIF 图片与 MP4/WebM 视频；超出后台设定上限的文件被拒绝。
- [ ] 图片实际显示，点击原图可完整下载；使用一张数 MB 的图片比较下载文件与原文件校验值。
- [ ] 三种复制格式均可使用；在另一浏览器直接打开图片外链。
- [ ] 创建相册、批量移动、改名、删除相册；改名与移动不改变外链，删除相册保留图片。
- [ ] 普通账号看不到他人图库，不能进入管理员页面。
- [ ] 降低配额会阻止新上传；禁用账号使其退出登录，但原外链仍正常；恢复账号及重置密码可生效。
- [ ] 删除测试图片后原链接返回 404，容量相应释放。
- [ ] 改密与退出登录后，旧会话不能继续访问工作台。
- [ ] 在实际手机／桌面浏览器检查按钮、弹窗、文件选择和横竖屏显示。

完成后删除本次测试图片和相册；临时账号可禁用。不要用真实用户图片测试删除功能。

### 专用测试机自测

发行包自测会注册系统管理服务，**只能在专用、可销毁的 Linux 测试机运行，不能在生产或共享宿主机运行**。脚本创建独立 Compose 项目，结束后删除本次管理服务、容器、卷及专用镜像：

```bash
# 使用本架构构建输出中的 verify-xtask，传入尚未安装的解包目录。
sudo env PICCOVE_SMOKE_DISPOSABLE_HOST=1 ./verify-xtask smoke /path/to/piccove-vX.Y.Z-linux-$(uname -m)
```

该脚本检查真实 Nginx 下的网页及 JS/CSS 完整传输，再执行账号、图片、隔离、配额等 HTTP 功能检查。它不能替代实体设备操作或实际公网 HTTPS 验收。注册服务需要 root；HTTP 测试子进程会降权，数据库和网页位于独立容器。环境标记只确认测试机用途，不提供系统隔离。

## 日常管理、升级与备份

```sh
sudo piccovectl                                       # 打开中文分组交互运维菜单（非 root 自动调用 sudo）
sudo piccovectl access                                # 查看访问地址、入口模式、证书剩余天数与管理员账号
sudo piccovectl status                                # 查看容器与版本状态（免写锁）
sudo piccovectl start | stop | restart                # 启动、停止、重启并执行完整健康自检
sudo piccovectl logs -f --service api                 # 实时跟随查看 api / web / postgres / manager 日志
sudo piccovectl user list                             # 列出全部用户、角色、配额与二步验证状态
sudo piccovectl user passwd <用户名> [--generate]     # 修改或重置任意用户/管理员密码，自动吊销旧会话
sudo piccovectl user create <用户名> [--admin]        # 命令行新建普通用户或管理员（可加 --quota-gb N）
sudo piccovectl user enable | disable <用户名>        # 启用或禁用普通账号
sudo piccovectl user reset-auth <用户名> [--all]      # 重置 TOTP 二步验证与换域名后失效的 Passkey
sudo piccovectl config [--domain 新域名]              # 修改受管域名、HTTPS 模式、Origin、本机端口或联系地址
sudo piccovectl config --data-dir /data/piccove/storage # 在线将默认图片存储无损迁往独立挂载的大容量数据盘
sudo piccovectl import <源目录> --user <用户名>       # 宿主机海量图片流式导入（支持 --prefix thumb 保留旧站原路径直链）
sudo piccovectl https [--cloudflare-token 新Token]    # 切换 HTTP-01 / Cloudflare DNS-01 或直接更换 Cloudflare 密钥
sudo piccovectl cert-renew                            # 手动检查/续期宿主机受管 HTTPS 证书
sudo piccovectl doctor                                # 全链路自检（Docker、DB、存储挂载、主密钥、HTTPS 证书）
sudo piccovectl backup [--keep 7 | --output 迁移包.tar] # 一致性备份（含 DB、原图、master.key、证书与 Cloudflare 凭据）
sudo piccovectl restore --backup <目录或.tar>         # 候选库与同卷暂存原子安全恢复（支持单文件 .tar 与切换数据盘）
sudo piccovectl update                                # 零停机预构建升级至最新稳定版
sudo piccovectl uninstall [--purge]                   # 安全卸载（默认保留数据卷；--purge 彻底销毁）
```

### 整站无损迁移到新服务器（单包导出 + 裸机一条命令恢复）

1. **旧服务器一键导出单文件整站迁移包**（最终切流可加 `--leave-stopped` 锁定原站零丢写）：
   ```sh
   sudo piccovectl backup --output /data/piccove/backups/piccove-migrate.tar
   ```
2. **传输单文件包至新服务器**（建议直接传至新机大容量数据盘，避免占用小容量 `/tmp`）：
   ```sh
   scp /data/piccove/backups/piccove-migrate.tar root@新服务器:/data/piccove-migrate.tar
   ```
3. **全新裸机一条命令安装并无损恢复**（自动安装 Docker、绑定新机数据盘、恢复数据库/原图/主密钥/HTTPS 证书及 Cloudflare DNS-01 自动续期；若更换新域名追加 `--domain 新域名` 即可）：
   ```sh
   curl -fsSL https://raw.githubusercontent.com/dovetaill/PicCove/main/scripts/install-server.sh | sudo sh -s -- \
     --non-interactive --install-docker \
     --restore /data/piccove-migrate.tar \
     --data-dir /data/piccove/storage
   ```
   （若目标机器已安装 PicCove，直接执行 `sudo piccovectl restore --backup /data/piccove-migrate.tar` 即可。）

升级先预构建镜像，再切换服务，沿用安装目录、配置和数据卷。中断恢复与多存储细节见[运维说明](docs/OPERATIONS.md)与[备份恢复](docs/BACKUP.md)。

**不要对正式安装执行 `docker compose down -v`**，它会删除数据库和原图卷。

## 构建与 GitHub 发版

### 源码一键构建

准备一次构建环境，例如 Debian／Ubuntu 的普通开发账号：

```bash
# 由你在开发机安装构建依赖，脚本不会替你修改系统。
sudo apt-get install -y build-essential musl-tools postgresql-client
rustup toolchain install 1.96.0 --profile minimal --component rustfmt --target "$(uname -m)-unknown-linux-musl"
# 安装 Node.js 22+ 与 npm，将 DATABASE_URL 指向有建库权限的专用测试 PostgreSQL。
RUSTUP_TOOLCHAIN=1.96.0 ./piccove.sh build
```

脚本检查 Rust 格式、运行单元测试、编译静态 musl API、构建网页并运行前端断言，输出：

```text
release-output/server/vX.Y.Z-linux-<arch>/
├── piccove-vX.Y.Z-linux-<arch>.tar.gz
├── piccovectl-linux-<arch>
├── SHA256SUMS
├── release.json
└── verify-xtask
```

构建在独占临时目录中复制源码、构建前端并运行测试。可用 `CARGO_TARGET_DIR` 复用编译目录。每个架构的 `verify-xtask` 供后续 CI 验证使用，`release.json` 同时随服务器压缩包交付。输出目录已存在时拒绝覆盖。

### 同步版本并创建 tag

```bash
./piccove.sh version                 # 核对 Cargo/npm 清单和锁文件
./piccove.sh version --set X.Y.Z     # 替换为待发布的新版本
# 检查差异，按项目规范用中文标题与详细正文提交实际变更。
git add apps/api/Cargo.toml apps/api/Cargo.lock admin/package.json admin/package-lock.json
# git commit：正文记录背景、内容、影响和实际验证，勿省略。
```

把发行源码提交到 `main` 后，执行发版命令。

```bash
./piccove.sh release --yes
```

版本、打包、校验和推送由 Rust `xtask` 处理。发版命令核对工作区、分支和本地及远端 tag，创建附注 tag 后原子推送 main 与 tag。推送失败会保留本地 tag，供核对远端结果。

### GitHub Actions 自动流程

GitHub Actions 自动验证并构建 Linux 双架构服务端、Web 前端与 Android 客户端 APK：

- `main` push / PR 并行使用刚构建的 API + PostgreSQL 16 验证相册、账号、设备会话、上传、分享、审核与智能归档契约并在独立 Compose 项目验收发行包，同时执行 Android 单元测试、Lint 与 APK 构建校验。
- `v*` tag 在 `x86_64` 与 `aarch64` 原生 runner 上分别校验版本与全量测试，并同步构建 `piccove-android-vX.Y.Z.apk`。
- 全部构建通过后汇总两份服务端压缩包、两份独立 `piccovectl`、一份 Android APK 和一份五行的 `SHA256SUMS`。发布任务将六个附件上传到草稿，下载核对文件名与 SHA-256 后公开 Release。
- 已发布版本不覆盖；失败的同提交草稿可通过重新运行该 tag 的 workflow 重试。
- 使用仓库自带 `GITHUB_TOKEN`，发布 job 需要 `contents: write`；不需要额外 PAT，不推送容器仓库，不保留编译缓存。

需要在 GitHub 仓库中启用 Actions。只有真正推送 tag 后才能验证远端 runner、仓库策略和 Release 权限；当前本地验证不代表远端发布已经成功。[GitHub 官方发布命令说明](https://cli.github.com/manual/gh_release_create)。

## 源码目录与开发

`apps/api` 包含 Rust API、原生运维 CLI `piccovectl`（`src/ctl`）和位于 `src/task` 的构建、发版与测试工具。`admin` 是统一的 React 前台与后台，`deploy` 存放部署配置，`scripts` 提供安装引导器，`tests` 存放前端测试，`docs` 包含截图及运维说明。

本地调试可在独立数据库中配置 `apps/api/.env.example` 后运行 `cargo run`，另在 `admin` 执行 `npm ci && npm run dev`。不要连接生产数据库或以 root 启动调试服务。完成后停止进程、清理本次 target／临时产物；保留正式安装和原有数据。

## 当前边界

支持本机多目录存储与主流远端存储（S3 兼容对象存储、WebDAV、SFTP、FTP/FTPS、OneDrive、Google Drive、OpenList）、原画视频流式托管（MP4/MOV/WebM，不内置在线转码）以及 Android 客户端单向自动备份与扫码连接。支付计费、服务端自动压缩与水印、家庭共享空间与人物自动共享、多语言 SDK、iOS 与桌面客户端暂未实现。服务端支持 Linux `x86_64` 与 `aarch64`，尚未支持 Windows 或 macOS 直接作为服务端运行。购买模板的源码与成品分发须遵守原授权；项目商标与域名尚未完成商业核查。

已存储私有图片后，不能直接回退到不检查图片权限的旧 API，否则可能暴露私有原图。详见 [安卓版本的升级与回退边界](docs/ANDROID.md#服务端先升级)。
