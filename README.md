# PicCove · 图湾

**让每一张图片，都有它的归处。**

面向自用和小范围开放的图片托管平台。保存原图、整理相册、复制外链，并由管理员控制注册、用户配额和图片下架。

[安装](#安装与本机试用) · [正式上线](#正式上线) · [使用说明](#使用说明) · [自测](#如何自测) · [构建与发版](#构建与-github-发版)

Android 原生相册支持系统分享接图、批量私有上传、清除拍摄元数据、多级相册、收藏和私密链接。[安卓安装、构建和使用说明](docs/ANDROID.md)

自建站点的 HTTPS 反向代理与宿主机 AI 网关示例见[部署指南](docs/DEPLOY.md)。

> 当前提供 Linux x86_64 发行流程；仓库为 [dovetaill/PicCove](https://github.com/dovetaill/PicCove)，通过 GitHub Release 分发 API、Web 和 Rust 运维工具。页面截图来自实际运行的 PicCove，图片和账号为演示数据。

## 一键管理

首次安装：

```sh
curl -fsSL https://raw.githubusercontent.com/dovetaill/PicCove/main/scripts/install-server.sh | sudo sh -s -- install --origin https://img.example.com
```

安装后运行 `sudo piccovectl` 打开中文菜单，或执行 `sudo piccovectl update` 升级。升级成功不保留旧程序版本，不自动备份；需要备份时显式运行 `piccovectl backup`。默认目录 `/opt/piccove`，本机端口 `18081`。

[安装参数、命令及失败处理](docs/OPERATIONS.md)。目前 GitHub 只构建 Linux 服务端、Web 和 Rust CLI，不构建 Android／Windows PC。

## 页面预览

### 首页

![PicCove 首页](docs/screenshots/home.png)

### 用户图片库

![图片上传与管理](docs/screenshots/gallery.png)

### 管理员控制台

![用户与配额管理](docs/screenshots/admin.png)

## 可以做什么

- **家庭相册 + 自建图床双轨工作台**：统一底层存储去重，按「家庭相册」「图床外链」「双栖共享」自由分流与一键流转；支持桌面与移动端 PWA 独立窗口安装。
- **批量上传与论坛外链**：在 `/app/upload` 批量工作台选择、拖入或粘贴 JPEG、PNG、WebP、GIF，单张最大 10 MiB。可调整队列和外链输出顺序，批量复制 URL 直链、Markdown、BBCode 或 HTML。
- **多对多虚拟相册、相机 EXIF 与专业灯箱**：同一张图片可同时归入多个相册而不占双份空间；自动提取机身、镜头、焦段、光圈、快门、ISO 等 EXIF 拍摄参数，支持在线编辑拍摄时间与地点、90° 顺逆时针无损级像素旋转；灯箱支持滚轮与按钮无级缩放平移、幻灯片轮播与原图直下。
- **零临时文件流式 ZIP 打包与受控密码分享**：支持图库多选、整本相册及访客分享页流式 ZIP 打包下载；单图与相册私密分享均支持可选提取密码（4–32 位）、查看次数与到期限制、防预抓取阅后即焚确认页以及独立下载开关。
- **30 天防误删回收站**：前台删除默认进入回收站（管理员可在 1–365 天间调整保留天数），期间暂停外链与分享访问，支持随时一键恢复原位或彻底销毁释放配额。
- **安全登录与 API 令牌**：支持 Passkey 通行密钥、密码 + TOTP 二步验证及一次性恢复码；为 PicGo、ShareX、Typora 等工具创建独立上传 API Token，指定默认相册、默认归属空间和公开状态。
- **AI 创作台与本地智能相册**：AI 工作室支持文生图、历史版本微调及画笔蒙版局部重绘；智能相册支持场景分类、本地 ONNX 人像自动聚类（多人合照归属、改名搜索与人物合并）及「城市 → 区县 → 街道」三级拍摄地点归档。
- **多用户配额与存储运维**：管理员开启／关闭注册、创建用户、重置密码、禁用账号、调整配额、管理多挂载点在线迁移与导入。新用户默认 1 GiB 配额，剩余磁盘小于 1 GiB 时自动暂停上传。

Web 上传可选公开或私有，默认公开。安卓新上传默认私有。公开外链可直接访问，私有图片可通过单独授权的私密链接分享。管理员可查看原图。删除相册保留图片，修改展示名或移动相册保留原外链。

## 安装与本机试用

### 环境要求

| 用途 | 要求 |
| --- | --- |
| 安装发行包 | Linux x86_64、Docker Engine、Docker Compose v2.20.2+（支持 `--wait` 与 `start_interval`）、Buildx、curl、sha256sum |
| 本地源码构建 | 以上环境，加 Python 3.11+、Rust 1.96.0、Node.js 22+、npm、musl 工具链 |
| 存储 | 为 PostgreSQL、原图与备份预留磁盘；API 的上传保护阈值之外还需要图片空间 |

安装发行包**无需在服务器安装 Python、Rust 或 Node.js**。安装脚本会生成配置、构建两个轻量运行镜像并启动 API、网页和 PostgreSQL；不会安装或改写宿主机 Nginx、修改防火墙或申请证书。首次需要访问容器镜像仓库。

### 本机试用

```sh
curl -fsSL https://raw.githubusercontent.com/dovetaill/PicCove/main/scripts/install-server.sh | sudo sh -s -- install --origin http://127.0.0.1:8080 --port 8080
```

浏览器打开 `http://127.0.0.1:8080`，用户名 `admin`。初始密码在 `/opt/piccove/.env` 的 `PICCOVE_ADMIN_PASSWORD` 中；不要提交或分享此文件。登录后在账号设置中修改密码。已有管理员不会因重启或更改初始化变量而被重置。

首次安装失败时保留目录和 `.env`，按[运维文档](docs/OPERATIONS.md)排查，不重新生成数据库密码。

服务仅绑定服务器的 `127.0.0.1`。如果在远程 VPS 上试用，通过 SSH 隧道访问：

```bash
ssh -L 8080:127.0.0.1:8080 your-user@your-server
```

保持该 SSH 会话，在自己电脑打开 `http://127.0.0.1:8080`。需要多个独立安装时，分别指定不同目录、`--project` 和 `--port`，Origin 的端口也必须对应。

## 正式上线

1. 将实际域名解析到服务器，在你现有的站点管理方式中配置有效 HTTPS。
2. 使用引导脚本，填写真实域名与联系入口：

   ```bash
   curl -fsSL https://raw.githubusercontent.com/dovetaill/PicCove/main/scripts/install-server.sh | sudo sh -s -- install --origin https://img.example.com --port 8080 --contact mailto:admin@example.com
   ```

3. 在**该域名已有的 HTTPS server 块**中，把流量反向代理到安装时的本机端口。例如：

   ```nginx
   client_max_body_size 11m;
   location / {
       proxy_pass http://127.0.0.1:8080;
       proxy_set_header Host $host;
       proxy_set_header Origin $http_origin;
       proxy_set_header X-Real-IP $remote_addr;
   }
   ```

   这是需要合入现有站点的片段，不是可覆盖整份生产配置的文件。证书、监听地址和其他站点保持由原部署方式管理；不要直接以 root 运行未经隔离的 Nginx 测试配置。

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
- [ ] 上传 JPEG、PNG、WebP、GIF；超过 10 MiB 的图片被拒绝。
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
# 在源码目录执行；参数必须是尚未安装、没有 .env 的解压发行包。
sudo env PICCOVE_SMOKE_DISPOSABLE_HOST=1 python3 -B scripts/smoke.py /path/to/piccove-vX.Y.Z-linux-x86_64
```

该脚本检查真实 Nginx 下的网页及 JS/CSS 完整传输，再执行账号、图片、隔离、配额等 HTTP 功能检查。它不能替代实体设备操作或实际公网 HTTPS 验收。注册服务需要 root；HTTP 测试子进程会降权，数据库和网页位于独立容器。环境标记只确认测试机用途，不提供系统隔离。

## 日常管理、升级与备份

```sh
sudo piccovectl status
sudo piccovectl health
sudo piccovectl logs
sudo piccovectl backup --keep 7
sudo piccovectl update
```

升级先预构建镜像，再切换服务，沿用安装目录、配置和数据卷。备份可用 `--keep` 指定保留份数。恢复时先确认目标实例与备份，再执行 `piccovectl restore --backup <目录>`。版本要求和中断处理见[运维说明](docs/OPERATIONS.md)与[备份恢复](docs/BACKUP.md)。

**不要对正式安装执行 `docker compose down -v`**，它会删除数据库和原图卷。

## 构建与 GitHub 发版

### 源码一键构建

准备一次构建环境，例如 Debian／Ubuntu 的普通开发账号：

```bash
# 由你在开发机安装构建依赖，脚本不会替你修改系统。
sudo apt-get install -y build-essential musl-tools python3
rustup toolchain install 1.96.0 --profile minimal --component rustfmt --target x86_64-unknown-linux-musl
# 另需已安装 Node.js 22+ 与 npm。
RUSTUP_TOOLCHAIN=1.96.0 ./piccove.sh build
```

脚本检查 Rust 格式、运行单元测试、编译静态 musl API、构建网页并运行前端断言，输出：

```text
release-output/server/vX.Y.Z/
├── piccove-vX.Y.Z-linux-x86_64.tar.gz
├── piccovectl-linux-x86_64
├── SHA256SUMS
└── release.json
```

构建只使用独占临时工作目录，不覆盖已有 `admin/dist`。结束时删除 target、依赖副本和临时缓存，只保留指定输出中的发行交付物；下一次干净构建会较慢。输出目录已存在时拒绝覆盖。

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

版本、打包、校验和推送由 `scripts/release.py` 统一处理。发版命令核对工作区、分支和本地及远端 tag，创建附注 tag 后原子推送 main 与 tag。推送失败会保留本地 tag，核对远端结果后处理。直接运行 `python3 -B scripts/release.py` 可查看帮助。

### GitHub Actions 自动流程

GitHub Actions 仅构建 Linux 服务端和 Web；Android 与 Windows PC 客户端不加入 GitHub 构建。

- `main` push / PR 使用刚构建的 API 和 PostgreSQL 16，运行相册、账号与上传、私密分享、时间轴和智能分类 HTTP 回归，再在独立 Compose 项目验收发行包。
- `v*` tag：校验 tag 与 Cargo/npm 四份版本文件一致，构建发行包并完成自测。
- 验证通过后创建 GitHub Release 草稿，上传压缩包、独立 piccovectl、SHA256SUMS、release.json，再下载逐字节核对，最后公开 Release。
- 已发布版本不覆盖；失败的同提交草稿可通过重新运行该 tag 的 workflow 重试。
- 使用仓库自带 `GITHUB_TOKEN`，发布 job 需要 `contents: write`；不需要额外 PAT，不推送容器仓库，不保留编译缓存。

需要在 GitHub 仓库中启用 Actions。只有真正推送 tag 后才能验证远端 runner、仓库策略和 Release 权限；当前本地验证不代表远端发布已经成功。[GitHub 官方发布命令说明](https://cli.github.com/manual/gh_release_create)。

## 源码目录与开发

`apps/api` 是 Rust API；`admin` 是统一的 React 前台与后台；`deploy` 是发行包部署配置；`scripts` 是构建、安装和隔离自测脚本；`tests` 是定向验证；`docs` 是截图及运维说明。原 `apps/web` 已迁移到 `admin`。

本地调试可在独立数据库中配置 `apps/api/.env.example` 后运行 `cargo run`，另在 `admin` 执行 `npm ci && npm run dev`。不要连接生产数据库或以 root 启动调试服务。完成后停止进程、清理本次 target／临时产物；保留正式安装和原有数据。

## 当前边界

首版为单进程、本地存储的自用／小范围试用版本。支付、对象存储（S3/WebDAV）、自动压缩和水印、家庭共享空间与人物自动共享、视频托管转码、多语言 SDK、iOS 与桌面客户端暂未实现。Android 首版不含后台自动备份。尚未验证 ARM64、Windows、macOS 服务端安装及大规模公开注册。购买模板的源码与成品分发须遵守原授权；项目商标与域名尚未完成商业核查。

已存储私有图片后，不能直接回退到不检查图片权限的旧 API，否则可能暴露私有原图。详见 [安卓版本的升级与回退边界](docs/ANDROID.md#服务端先升级)。
