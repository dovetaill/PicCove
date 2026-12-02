# PicCove（图湾）`v0.7` 异构多存储后端、视频流式托管与多实例大盘鸡/OpenList 接入方案集

> **当前状态**：🚀 **已按用户拍板决策定稿，进入全栈分波次实施与监督验收阶段**  
> **基线版本**：`main` 分支 `265dae0`（`v0.6.0`）  
> **联合编制与实施**：Antigravity (AGY) 总架构师与代码监工 + Codex (`gpt-6.2-astra` 纯执行编码与交叉核查)

---

## 一、已拍板定稿的核心能力全景

1. **四大类 · 八种存储驱动 · 每种均支持添加任意多个独立实例**
   - **🖥️ 本机存储（当前建站宿主机本地磁盘 `local`）**：完整保留 `openat + dev:ino` 本机防逃逸挂载盘能力，界面清晰标定为「当前 PicCove 宿主机磁盘」，彻底与远程 VPS 区分。
   - **🖧 远程服务器 / 大盘鸡 / NAS 存储**：
     - **`SFTP`（多台大硬盘 VPS 首选）**：纯 Rust SSH2/SFTP 接入，支持密码或 SSH 私钥、一键获取确认主机指纹、流式 `.part + posix-rename` 原子落盘，以及 `statvfs@openssh.com` 读取远程 VPS 真实硬盘总空间与剩余空间；
     - **`OpenList / AList`（百度网盘 / 夸克 / 阿里云盘 / 115 等大文件直通车）**：采用 OpenList 原生流式 API（`/api/fs/put` 带 `Content-Length` 流式直传大视频、`/api/fs/get` 自动透传百度网盘 `User-Agent: pan.baidu.com` 等必需头 + `Range` 分段拉流），绕开个人无法认证百度 `xpan` 企业开放平台的门槛，同时完美支持 GB 级大视频上传与在线拖动播放；
     - **`WebDAV`**：兼容群晖/威联通/飞牛 NAS、Nextcloud、Hetzner Storage Box 等标准 WebDAV 源；
     - **`FTP / FTPS`**：支持显式 FTPS、隐式 FTPS 与内网明文 FTP 多实例接入。
   - **☁️ 对象存储（统一纯 Rust S3v4 引擎 + 五大厂商预设向导）**：
     - 内置 **`Cloudflare R2`**、**`阿里云 OSS`**、**`腾讯云 COS`**、**`AWS S3`**、**`通用 S3 兼容（MinIO / RustFS / Backblaze B2 等）`** 模板，支持小文件直传与大视频 S3 Multipart 分片上传（`> 32 MiB` 自动走分片，突破 CDN 单请求体积限制）；
     - 默认 `proxy` 服务端安全代理，可选对外部公开直链开启自定义 CDN 域名或短期预签名 `302` 分流（自动豁免安卓端、视频 `Range` 与本站 `<canvas>`）。
   - **📂 国际授权云盘（OAuth2 + 单飞自动续期）**：
     - 支持 **`Google Drive`**（含共享盘，`resumable` 分块流式上传支持大视频）与 **`Microsoft OneDrive`**（Graph `createUploadSession` 分块流式上传支持大视频），均可绑定多个不同账号。

2. **原生视频流式托管 + 后台独立图片/视频限额与四档「一键预设」**
   - **支持主流视频直传与在线播放**：支持 `MP4 / WebM / MOV` 流式落盘与转发（全链路零整文件内存缓冲，防 OOM），纯 Rust 解析容器头提取宽高与时长，Web 上传自动截取高清视频封面（无封面时后端纯 Rust 生成兜底海报），全站图库、灯箱、单文件分享 `/s/*` 与相册分享 `/s/a/*` 全面支持 **HTTP `206 Partial Content`（`Range` 字节范围请求）秒开与任意拖动进度条**！
   - **图片与视频独立限额 + 四档一键预设**：拆除原有的 `10 MiB` 死限制与内置 Nginx `11m / 64m tmpfs` 瓶颈（`deploy/nginx.conf` 升级为 `client_max_body_size 0` + `proxy_request_buffering off`）；后台「站点设置」支持随时独立修改**单张图片上限**与**单个视频上限**，并提供四档一键预设按钮：
     - **轻量图床**：图片 `10 MB` / 视频 `100 MB`
     - **均衡相册（默认）**：图片 `25 MB` / 视频 `500 MB`
     - **高清原片**：图片 `50 MB` / 视频 `2 GB`
     - **影音大盘**：图片 `100 MB` / 视频 `10 GB`

3. **分级选盘权限、本机缩略图秒开与跨任意异构存储无损搬家**
   - 管理员可在上传台任选存储、为相册或 API 令牌指定默认存储，并可按实例勾选 `允许普通用户上传时选择`（普通用户仅见友好名称，零敏感信息暴露）；
   - 所有图片缩略图与视频封面统一缓存在建站宿主机本机 `/data/uploads/.thumbnails/`，刷图库零远端 API 消耗；
   - 支持任意异构存储间在线迁移，采用 `/data/master.key`（`AES-256-GCM`）闭环凭据加密与 `piccovectl` 升级/备份/恢复。

---

## 二、文档导航（原因 → 方案 → 计划 → 实施）

1. **[01-原因分析与架构交叉审计报告.md](file:///home/wwwroot/piccove/docs/v0.7-multi-storage-plan/01-原因分析与架构交叉审计报告.md)** —— **【原因篇】**
2. **[02-技术方案与全栈架构设计.md](file:///home/wwwroot/piccove/docs/v0.7-multi-storage-plan/02-技术方案与全栈架构设计.md)** —— **【方案篇】**
3. **[03-分阶段演进计划与里程碑排期.md](file:///home/wwwroot/piccove/docs/v0.7-multi-storage-plan/03-分阶段演进计划与里程碑排期.md)** —— **【计划篇】**
4. **[04-实施手册与AGYxCodex协作监督规范.md](file:///home/wwwroot/piccove/docs/v0.7-multi-storage-plan/04-实施手册与AGYxCodex协作监督规范.md)** —— **【实施篇】**
