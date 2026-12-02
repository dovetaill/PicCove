# 04 — 实施手册与 AGY × Codex 协作监督规范

> **协作定位**：待您审阅确认本文档集后，由 **Antigravity (AGY)** 担任总架构师与代码质量监工，按 `Wave 1 ~ Wave 5` 将明确边界的子任务下发给 **Codex（默认 `/root/.codex/config.toml` 配置）** 编码，每一波由 AGY 亲自逐行审查 `git diff`、剔除过度防御代码，并在隔离测试环境中独立跑通构建与回归测试。

---

## 一、文件级增改清单与模块边界

### 1. 后端与运维 CLI（`apps/api/` & `deploy/`）
- **新增 [0015_multi_storage_and_video.sql](file:///home/wwwroot/piccove/apps/api/migrations/)**：演进 `storage_locations`（8 种驱动含 `openlist`）、`images`（`storage_id`、`object_key`、`remote_id`、`media_kind`、`duration_ms`、`upload_state`）、`settings`（`default_storage_id`、`video_upload_enabled`、`max_image_bytes`、`max_video_bytes`）、`albums.default_storage_id`、`api_tokens.default_storage_id` 及 `file_job_items` 双端引用列。
- **修改 [Cargo.toml](file:///home/wwwroot/piccove/apps/api/Cargo.toml)**（严守纯静态 `musl` 零动态库铁律）：
  - `russh` + `russh-sftp`（纯 Rust 异步 SSH2 / SFTP）；
  - `suppaftp`（仅启用 `tokio` + `async-rustls`）；
  - `hmac` + `quick-xml` + `tokio-util`（`io` `ReaderStream` 流式读取，纯 Rust 轻量基础库）；
  - 复用已有的 `openssl`（`AES-256-GCM` 凭据加密）、`sha2`、`base64`、`reqwest`（启用 `stream` + `rustls-tls`）。
- **新增 `apps/api/src/video.rs`**：纯 Rust 有界解析 `MP4 / MOV (ISO-BMFF)` 与 `WebM (EBML)` 容器魔数、宽高、时长 `duration_ms` 与拍摄时间，并提供无封面时的纯 Rust 默认视频海报渲染器。
- **重构 `apps/api/src/storage/` 模块目录**：
  - `storage/mod.rs`：流式 `StorageBackend` trait（含 `PayloadSource` 与 `ByteRange` `ObjectStream`）、`StorageCoordinator`、四级路由解析、CRUD 与显式 `probe` 接口；
  - `storage/crypto.rs`：`/data/master.key` 原子初始化/加载与 `AES-256-GCM`（绑定 `id + kind` AAD）加解密单一实现；
  - `storage/local.rs`：保留原 `Directory` 防逃逸能力，补充同卷暂存文件零拷贝转正与 `seek` 流式 `Range` 读取；
  - `storage/sftp.rs`：SSH 私钥/密码、主机指纹预取与锁定、流式 `.part + posix-rename`、SFTP 偏移量 `Range` 读取、`statvfs@openssh.com`；
  - `storage/openlist.rs`：Token / 账密自动续期登录、`/api/fs/put` 带 `Content-Length` 流式大文件上传、`/api/fs/get` 透传 `data.header`（如百度网盘 `User-Agent`）流式 `Range` 读取；
  - `storage/webdav.rs` & `storage/ftp.rs`：WebDAV 流式上传/`MKCOL`/`PROPFIND` 与 FTP/FTPS 严格模式流式读写；
  - `storage/s3.rs`：AWS SigV4 签名器、五大厂商预设模板、`≤ 32 MiB` 单传 + `> 32 MiB` `16 MiB` Multipart 自动分片流式上传、公开图片直链守卫；
  - `storage/oauth.rs`、`storage/gdrive.rs`、`storage/onedrive.rs`：Google Drive（`resumable` 分块流）与 OneDrive（`createUploadSession` 分块流）接入及单飞 Token 续期。
- **修改 [thumbnails.rs](file:///home/wwwroot/piccove/apps/api/src/thumbnails.rs)**：统一普通缩略图与人脸裁剪图落盘至本机 `state.upload_directory/.thumbnails/`，新增上传后内存预热入口 `warm_from_bytes`，获取信号量后补充二次缓存命中检查。
- **修改 [file_jobs.rs](file:///home/wwwroot/piccove/apps/api/src/file_jobs.rs)**：迁移与清理任务改走 `StorageBackend` 异步接口与双端 `(object_key, remote_id)`，迁移切库校验 `rows_affected() == 1`。
- **修改 [main.rs](file:///home/wwwroot/piccove/apps/api/src/main.rs)、[tokens.rs](file:///home/wwwroot/piccove/apps/api/src/tokens.rs)、[archive.rs](file:///home/wwwroot/piccove/apps/api/src/archive.rs)、[places.rs](file:///home/wwwroot/piccove/apps/api/src/places.rs)**：
  - `upload_image` / `store_image` 接入四级 `storage_id` 路由、`upload_state` 状态机、`USER_USAGE` 预留字节统计、去重 `stat` 快路径与本地缩略图预热；
  - `rotate_image` 改为事务外上传新 `object_key` → 短事务切引用 → 异步删旧物理对象；
  - `serve_image` / `head_image` 接入 `StorageBackend::stat` 与带安全守卫的 `302` 直链/预签名分流；
  - `places.rs` 的 EXIF 批量回填将单图远端读取失败局部化记录，避免单张远端超时中断整批回填。
- **修改 [ctl/mod.rs](file:///home/wwwroot/piccove/apps/api/src/ctl/mod.rs) & [nginx.conf](file:///home/wwwroot/piccove/deploy/nginx.conf)**：
  - `backup` / `restore` 仅对 `kind = 'local'` 执行容器目录打包与 `dev:ino` 重绑，并将 `/data/master.key` 纳入备份、`SHA256SUMS` 与恢复解密预检；
  - `nginx.conf` 对 `/api/v1/storage-oauth/callback` 屏蔽查询串访问日志。

### 2. 前端工作台（`admin/src/`）
- **修改 [api.ts](file:///home/wwwroot/piccove/admin/src/lib/api.ts)**：收敛 `StorageKind`、`StorageProviderPreset`、`StorageLocationItem`、`StorageInput`、`OAuthStartResponse` 等单一类型定义。
- **新增 `admin/src/features/admin/storage-config-dialog.tsx` & 修改 [settings-page.tsx](file:///home/wwwroot/piccove/admin/src/features/admin/settings-page.tsx)**：
  - 四分类标签页（本机磁盘 / 远程服务器 / 对象存储 / 授权云盘）存储卡片列表，移除无脑 10 秒全量探活，改为展示缓存状态 + 单卡「测试连接」按钮；
  - 动态协议表单向导（含 SFTP 主机指纹一键获取确认、S3 五大厂商预设模板切换、Google/OneDrive 网页回调授权、百度网盘设备码扫码弹窗、密钥留空保留原值编辑）；
  - 跨存储平滑迁移下拉框展示 `实例名称 · [协议徽章]`。
- **修改 [upload-page.tsx](file:///home/wwwroot/piccove/admin/src/features/uploads/upload-page.tsx)、[upload-manager.tsx](file:///home/wwwroot/piccove/admin/src/features/uploads/upload-manager.tsx)、[upload-store.ts](file:///home/wwwroot/piccove/admin/src/features/uploads/upload-store.ts)**：上传工作台支持可选目标存储实例（断点重试队列持久化所选 `storage_id`）。
- **修改 [albums-page.tsx](file:///home/wwwroot/piccove/admin/src/features/albums/albums-page.tsx)、[account-page.tsx](file:///home/wwwroot/piccove/admin/src/features/account/)、[image-detail-sheet.tsx](file:///home/wwwroot/piccove/admin/src/features/gallery/image-detail-sheet.tsx)、[gallery-page.tsx](file:///home/wwwroot/piccove/admin/src/features/gallery/gallery-page.tsx)**：相册与 API Token 支持绑定默认存储；详情抽屉展示图片所在存储实例标签；后台图库支持按存储实例筛选。

---

## 二、并发锁序、网络隔离与安全强制不变量

1. **严禁在数据库事务内执行任何远程存储网络 I/O**：
   - 凡调用 `StorageBackend::{put_new, get, stat, delete, probe}` 或 OAuth 刷新接口，**100% 必须在 `sqlx::Transaction` 外部执行**，严禁网络卡顿占满 `max_connections = 10` 的数据库连接池！
2. **固定锁获取顺序（杜绝死锁）**：
   - 实例拓扑读写协调锁（`StorageCoordinator` 读锁用于检查实例可用，写锁仅用于删除存储实例） → 实例并发信号量（`Semaphore`） → 数据库行锁 `users (FOR UPDATE)` → `images (FOR UPDATE)`。
   - OAuth 令牌单飞锁（`per_storage_oauth_mutex`）独立于业务事务：刷新拿到新 Token 后开启极短独立事务 `UPDATE storage_locations SET credentials_cipher = $1 WHERE id = $2` 立即提交释放。
3. **错误语义严格分层（严禁把网络抖动/权限错误当成文件不存在）**：
   - `StorageError::NotFound`：仅在远端明确确认对象不存在（HTTP `404`、SFTP `SSH_FX_NO_SUCH_FILE`、OpenList 明确返回目标不存在）时返回——仅此状态允许上传去重创建新副本或让幂等删除放行；
   - `StorageError::AuthExpired` / `PermissionDenied` / `QuotaExceeded` / `TransientNetwork`：必须原样上抛明确业务错误（如 S3 缺权限返回 `403` 绝不能当成 `NotFound`！），防止误删数据库记录或重复扣配额。
4. **凭据与签名零泄露红线**：
   - `GET /api/v1/storage-locations` 与普通用户接口严禁序列化 `credentials_cipher`；普通用户可选存储接口仅返回 `{ id, name, category, kind }` 四个脱敏字段；
   - 所有记入 `tracing` 日志或写入 `file_job_items.error` / `storage_locations.last_error` 的错误文本，统一经过 `redact_url_secrets()` 剥离查询参数中的 `access_token`、`X-Amz-Signature`、`sign` 及内嵌账号密码。

---

## 三、AGY 指挥监督 Codex 的 7 条「反过度防御」铁律

每次向 Codex（严格沿用 `/root/.codex/config.toml` 全局默认配置，绝不擅传 `-m` 或 `-c` 覆盖参数）下发编码指令时，AGY 将强制执行以下监督闭环：

1. **严禁协议静默降级或冲突吞错**：
   - 管理员配置为显式/隐式 `FTPS` 或 `HTTPS` 时，TLS 握手或证书校验失败必须直接报错，**严禁** Codex 编写回退明文 FTP/HTTP 的兜底分支；
   - OpenList `/api/fs/put` 与 `/api/fs/get` 必须严格校验返回 JSON `code == 200`（HTTP 200 但 `code != 200` 时直接返回上游 `message` 错误），**严禁**忽略业务状态码导致“数据库记成功、远端网盘实际未落盘”。
2. **严禁多处复制粘贴 S3 / OAuth / 路径拼接逻辑**：
   - `Cloudflare R2`、`阿里云 OSS`、`腾讯云 COS`、`AWS S3`、`MinIO` 后端**必须共用唯一一套 `S3Backend` 实现**，仅通过配置预设模板区分默认参数，禁止复制出多份相似驱动文件；
   - 远端 `prefix + object_key` 的斜杠规范化与防 `..` 路径穿越校验只保留唯一共享函数 `join_remote_key(prefix, key)` 并配齐单元测试。
3. **严禁无根据的盲目重试风暴**：
   - 前台同步请求（上传、读图、探活）遇到远端失败直接快速返回清晰中文错误交由前端队列按用户意愿重试，**严禁**在请求链路内套多层 `sleep` 重试循环拖垮工作线程；仅后台任务（`file_jobs`）按既有队列机制支持显式重试。
4. **严禁破坏存量外链、安卓客户端与 `<canvas>` 兼容性**：
   - AGY 复审必查 `/i/{*key}` 路由，确保 `images.storage_key` 在旋转和迁移前后只读不变，且 `302` 直链跳转绝对不会作用于安卓 `/i/{uuid}` 或本站同源 `Origin` 请求。
5. **严禁把临时加密/状态校验散落到上下游重复堆叠**：
   - 凭据加解密统一收口于 `storage/crypto.rs`，前端编辑表单留空密钥时后端直接沿用原密文（更新了连接主机但确属换 IP 运维时允许保留，切换了存储类型 `kind` 时强制重填凭据）。
6. **严控静态 `musl` 二进制与前端首屏体积**：
   - 每引入一个 crate（`russh`、`suppaftp` 等），当波必须立即实测 `cargo build --locked --release --target x86_64-unknown-linux-musl`，并用 `readelf -l` / `alpine:3.23` 容器确认零动态链接依赖；
   - 前端新增的多协议配置抽屉与扫码授权弹窗随后台设置页路由懒加载分包，绝不污染公共图库首屏包体。
7. **逐波独立实机回归与清场**：
   - 每一波 Codex 完工后，AGY 亲自逐文件审阅 `git status` 与完整 `git diff`，删改一切 `let _ =` 静默吞错、冗余包装层与死代码；
   - 清理全部 `/tmp` 构建缓存与临时容器，在独立一次性 `postgres:16-alpine` 及本地协议测试桩上跑通 `cargo fmt --check`、`cargo test --locked`、前端单测及新增的多存储集成回归测试后，再进入下一波。
