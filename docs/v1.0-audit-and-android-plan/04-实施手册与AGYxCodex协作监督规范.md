# 04 — 实施手册与 AGY × Codex 协作监督规范

> **协作模式**：在您审阅确认本方案集后，由 **Antigravity (AGY)** 担任总架构师与代码监工，按 `Phase 1 → Phase 4` 分波次向 **Codex（严格使用 `/root/.codex/config.toml` 全局默认配置）** 下发边界清晰的子任务；每一波代码落地后，AGY 必须亲自审查 `git status` 与全部 `git diff`、剔除过度防御代码，并独立跑通格式化、单测、Lint、构建与契约测试。

---

## 一、文件级增删改清单

### 1. Rust 服务端与原生运维 CLI（`apps/api/`）
- **新增数据库迁移 `apps/api/migrations/0016_v10_sessions_and_media_polish.sql`**：
  - `sessions` 表新增 `id UUID NOT NULL DEFAULT gen_random_uuid() UNIQUE`、`kind TEXT NOT NULL DEFAULT 'web' CHECK (kind IN ('web', 'device'))`、`device_name TEXT NOT NULL DEFAULT 'Web 浏览器'`、`created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()`、`last_used_at TIMESTAMPTZ NOT NULL DEFAULT NOW()`，补 `sessions_user_idx (user_id, last_used_at DESC)`；
  - `images` 表新增 `location_manual BOOLEAN NOT NULL DEFAULT FALSE`；
  - （若启用 Phase 4 相册自选封面）`albums` 表新增 `cover_image_id UUID REFERENCES images(id) ON DELETE SET NULL`。
- **修改 [apps/api/src/main.rs](file:///home/wwwroot/piccove/apps/api/src/main.rs)**：
  - 移除 `bootstrap()` 外层重复的 `storage_write.lock()`，将残留待删记录交由 `cleanup_worker` 启动后异步清理；
  - `AppState.share_secret` 改为由 `master_key.derive_subkey(b"piccove-share-cookie-v1")` 确定性生成；
  - 扩展 `authenticate()` 与 `protect_origin()` 支持 `Authorization: Bearer psess_<64hex>` 设备会话（带 5 分钟节流更新 `last_used_at`）；新增设备登录、设备列表/下线、90 秒一次性扫码配对路由；
  - `list_images` 与 `timeline_buckets` 共用筛选条件构建器，新增可选 `media_kind` 过滤；
  - 加固 `rotate_image`：拒绝动画 WebP/APNG、旋转变换人工人脸 `bbox`、迁移分类与审核记录、事务提交后旧缓存/旧副本清理失败仅打日志不抛 500；
  - `update_image` 写入非空 `location_name` 时同步置 `location_manual = TRUE`（置空时复位 `FALSE`）。
- **修改 [apps/api/src/file_jobs.rs](file:///home/wwwroot/piccove/apps/api/src/file_jobs.rs)**：移除导入恢复分支（第 303 行）调用 `remove_file_record` 前的外层重复 `storage_write.lock()`。
- **修改 [apps/api/src/places.rs](file:///home/wwwroot/piccove/apps/api/src/places.rs) & [faces.rs](file:///home/wwwroot/piccove/apps/api/src/faces.rs)**：
  - `places.rs`：逆地理与回填仅在 `NOT location_manual` 时更新 `images.location_name`；EXIF 回填对无 EXIF 图片落 `'{}'::jsonb` 标记避免重复读盘；
  - `faces.rs`：`GET /api/v1/albums/smart/people` 支持 `?include_hidden=true` 供前端查看并恢复已隐藏人物；提供旋转时人工人脸框 90° 坐标变换辅助函数。
- **修改 [apps/api/src/thumbnails.rs](file:///home/wwwroot/piccove/apps/api/src/thumbnails.rs) & [shares.rs](file:///home/wwwroot/piccove/apps/api/src/shares.rs)**：
  - 新缩略图禁止放大 `<480px` 小图，统一编码为 `ImageFormat::WebP`（`.thumbnails/{id}-v3.webp`），兼容读取旧 `.thumbnails/{id}-v2.png` 并按实际格式返回 `image/webp` 或 `image/png`（同步更新 `shares::album_thumb` 响应头）；修复密码分享解锁页深色模式样式。
- **修改 [apps/api/src/storage/crypto.rs](file:///home/wwwroot/piccove/apps/api/src/storage/crypto.rs)、[storage/mod.rs](file:///home/wwwroot/piccove/apps/api/src/storage/mod.rs)、[storage/s3.rs](file:///home/wwwroot/piccove/apps/api/src/storage/s3.rs)、[storage/webdav.rs](file:///home/wwwroot/piccove/apps/api/src/storage/webdav.rs)**：
  - `MasterKey::derive_subkey` 实现 HMAC-SHA256 域分离派生；`StorageCoordinator` 提供共享 HTTP `reqwest::Client` 供 S3 与 WebDAV 复用连接池。
- **修改 [apps/api/src/ctl/nginx.rs](file:///home/wwwroot/piccove/apps/api/src/ctl/nginx.rs)、[task/build.rs](file:///home/wwwroot/piccove/apps/api/src/task/build.rs)、[task/version.rs](file:///home/wwwroot/piccove/apps/api/src/task/version.rs)、[task/delivery.rs](file:///home/wwwroot/piccove/apps/api/src/task/delivery.rs)**：
  - `ctl/nginx.rs` 补齐敏感 OAuth URI 日志脱敏与 HTTPS `Strict-Transport-Security`；
  - `task/build.rs` 增加 `npm run lint` 门禁并尊重外部 `NPM_CONFIG_CACHE`；
  - Phase 3 同步扩展 `version.rs`（同步 `apps/android/app/build.gradle(.kts)` 版本）与 `delivery.rs`（纳管签名 APK 附件及 `SHA256SUMS` 校验）。

### 2. Web 统一前后台（`admin/` & `deploy/`）
- **修改 [deploy/nginx.conf](file:///home/wwwroot/piccove/deploy/nginx.conf)**：修正 `oauth_ticket` 任意查询参数脱敏，为 `location /` 补齐 `frame-ancestors 'none'`、`X-Frame-Options: DENY` 与 `Referrer-Policy`。
- **精简与重构导航/设置/账号页**：
  - [menu-config.ts](file:///home/wwwroot/piccove/admin/src/components/layout/menu-config.ts)、[header.tsx](file:///home/wwwroot/piccove/admin/src/components/layout/header.tsx)、[use-scroll-position.ts](file:///home/wwwroot/piccove/admin/src/hooks/use-scroll-position.ts)：收口重复图床菜单、阈值化被动滚动监听；
  - [settings-page.tsx](file:///home/wwwroot/piccove/admin/src/features/admin/settings-page.tsx) 与 [overview-page.tsx](file:///home/wwwroot/piccove/admin/src/features/admin/overview-page.tsx)：8 个标签页合并为 4 组并按职责拆分为独立面板文件，复用唯一 `SystemServiceCard`，修复 [admin-config-guides.tsx](file:///home/wwwroot/piccove/admin/src/features/admin/admin-config-guides.tsx) 模型脚本权限与锚点直达；
  - [account-page.tsx](file:///home/wwwroot/piccove/admin/src/features/account/account-page.tsx)：抽离 `<ReauthFields />`、新增「登录设备与客户端（扫码配对 + APK 下载 + 远程下线）」卡片。
- **修复与打磨图库/上传/相册/回收站/登录**：
  - [image-actions.ts](file:///home/wwwroot/piccove/admin/src/lib/image-actions.ts) & [api.ts](file:///home/wwwroot/piccove/admin/src/lib/api.ts)：原生流式 ZIP 下载、共享非破坏 `addPicturesToAlbum()`、视频 HTML/Markdown 外链语法；
  - [upload-page.tsx](file:///home/wwwroot/piccove/admin/src/features/uploads/upload-page.tsx)、[upload-center-sheet.tsx](file:///home/wwwroot/piccove/admin/src/features/uploads/upload-center-sheet.tsx)、[ai-studio-page.tsx](file:///home/wwwroot/piccove/admin/src/features/ai/ai-studio-page.tsx)：修复多相册覆盖与新建子相册 `allAlbums` 漏传，上传支持轻量归属空间默认记忆；
  - [gallery-page.tsx](file:///home/wwwroot/piccove/admin/src/features/gallery/gallery-page.tsx)、[albums-page.tsx](file:///home/wwwroot/piccove/admin/src/features/albums/albums-page.tsx)、[trash-page.tsx](file:///home/wwwroot/piccove/admin/src/features/trash/trash-page.tsx)、[command-palette.tsx](file:///home/wwwroot/piccove/admin/src/components/layout/command-palette.tsx)、[public-pages.tsx](file:///home/wwwroot/piccove/admin/src/features/auth/public-pages.tsx)：折叠 11 按钮操作岛、年月日弹出定位器、媒体类型筛选、回收站只读预览、私密分享二维码、已隐藏人物恢复、`⌘K` 单图直达、登录默认密码框与 `?next=` 回跳。

### 3. Android 原生客户端与 CI 流水线（`apps/android/` & `.github/workflows/`）
- **升级 `apps/android/` 为现代 Kotlin + Jetpack Compose 工程**：
  - 落地 `data/auth`（Keystore 硬件加密设备会话 + 扫码配对 + 生物识别锁）、`data/api`（OkHttp 流式上传 + 动态大小上限）、`media`（Coil 3 鉴权缓存 + Media3 ExoPlayer HTTP Range 播放 + 视频首帧提取）、`data/backup`（Room + WorkManager 可选相册自动备份）、`ui`（深浅色自适应照片时间轴、多级相册、双指缩放灯箱、传输备份中心、回收站与受控分享）；
  - 配置 Gradle Release 签名读取环境变量（无密钥环境自动允许构建 Debug 包供 CI 门禁验证）。
- **修改 [.github/workflows/ci.yml](file:///home/wwwroot/piccove/.github/workflows/ci.yml) & [release.yml](file:///home/wwwroot/piccove/.github/workflows/release.yml) & [docs/ANDROID.md](file:///home/wwwroot/piccove/docs/ANDROID.md)**：
  - `ci.yml` 新增 Android 单测 + Lint + Debug 构建校验；`release.yml` 新增正式签名 APK 构建并汇总至 Release 发布校验。

---

## 二、6 条安全、数据与多端强制不变量

1. **绝不因后台任务或兼容字段静默抹除用户的既有数据**：
   - 加入相册不得清空其他相册归属；逆地理不得覆盖人工填写的 `location_name`；图片旋转不得压扁多帧动图或清空手动标注的人物；Android 云端删图必须先进回收站，且**任何情况下绝不联动删除手机本地相册原文件**。
2. **严守单一会话事实源与权限隔离**：
   - Web Cookie（强制 `SameSite=Strict` + 写请求 `Origin` 校验）、移动端 `psess_` 设备令牌（仅存 SHA-256 摘要，支持单设备吊销与改密/禁用一键全清）、外部工具 `pcv_` 上传令牌（仅限 `POST /api/v1/images`）三者边界严明，绝不混用降级。
3. **移动端绝不明文落盘敏感凭据**：
   - Android 客户端不持久化用户明文密码与 TOTP 种子；`psess_` 设备令牌必须经 Android Keystore `AES-256-GCM` 加密存储，401 或退出登录时立即擦除本地令牌与私有缩略图缓存。
4. **大文件全链路流式处理，严禁整包驻留内存**：
   - Web 端 ZIP 下载禁止 `await response.blob()`；Android 端大图与大视频上传/播放禁止读入 `byte[]`，必须走流式分块与 HTTP Range。
5. **诚实告知能力边界**：
   - 界面与文档如实说明：私有照片仅本人与站点管理员可读（非端到端加密）；照片脱敏会剥离 EXIF/GPS，而原画视频按原始字节流保存不重编码容器。
6. **严护服务端在线升级契约**：
   - GitHub `releases/latest` 必须始终指向包含完整服务端发行包的 `vX.Y.Z` 正式版本，确保 `piccovectl update` 与一键安装脚本零回归。

---

## 三、AGY 指挥监督 Codex 的 10 条「反过度防御」铁律

每次向 Codex 下发编码指令时，AGY 严格执行以下监督规约：

1. **强制遵循全局默认配置**：直接调用 `codex`（自动读取 `/root/.codex/config.toml` 的默认模型与 `max` 推理强度），**严禁擅自传入 `-m`、`--model`、`-c` 或 `--ignore-user-config`**。
2. **禁止新建重复状态表或多余抽象层**：设备会话直接复用 `sessions` 表，失败上传清理直接复用 `cleanup_worker`，禁止发明“未知上传对账表”或层层包装的 Repository 接口。
3. **禁止跨存储迁移双倍下载校验**：保留现有「源副本不删 + 清理旧副本前强制 SHA-256 校验」的高效安全模型，禁止在迁移写入后立即全量读回远端大视频浪费双倍带宽。
4. **禁止静默吞错与猜测性回退**：严禁编写 `try/except: pass`、`catch {}`、`.or_else(|_| fallback)` 或在鉴权/去重失败时静默降级为公开上传。
5. **禁止堆叠破坏合法输入的死板校验**：设备名、文件名、相册名、地点名只做必要的长度与控制字符裁剪，禁止用狭隘的 ASCII 正则拦截中文、Emoji 或合法符号。
6. **禁止每请求高频写库放大**：`sessions.last_used_at` 更新必须带 `last_used_at < NOW() - interval '5 minutes'` 条件，禁止每加载一张缩略图就对 `sessions` 表发起一次 `UPDATE` 行锁竞争。
7. **禁止在存储驱动构造器内重复创建 HTTP 客户端**：S3 与 WebDAV 必须复用 `StorageCoordinator` 共享连接池。
8. **保护宿主机现网生产环境**：开发测试全程使用隔离的临时目录与测试数据库，严禁触碰现网运行目录或真实云盘数据。
9. **清理全部构建与临时残留**：每波任务收尾必清 `/tmp`、`target` 临时产物与未跟踪垃圾文件，保持工作区干净。
10. **AGY 逐行复审 Diff + 独立复跑全套验收**：绝不轻信 Codex 自评报告，每阶段由 AGY 亲自核查 `git diff` 并独立执行：
    - `cargo fmt --manifest-path apps/api/Cargo.toml --check`
    - `cargo test --manifest-path apps/api/Cargo.toml --locked`
    - `npm --prefix admin run lint && npm --prefix admin run build`
    - 前端回归套件（`node --test tests/*.mjs`）与 Android `./gradlew testDebugUnitTest lintDebug assembleDebug`。
