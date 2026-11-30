# 04 · 实施手册与 AGY × Codex 协作监督规范

> **适用阶段**：待您审阅确认 `README.md` 中的推进范围后，正式进入编码实施阶段时严格按本手册执行。

---

## 一、文件级实施清单与数据库迁移边界

### 1.1 数据库迁移设计（`apps/api/migrations/0012_v04_hardening.sql`）
遵循向前兼容、无损已有数据的最小 DDL 原则：
1. **存储身份唯一性**：核验 `storage_locations` 无重复 `identity` 后建立 `CREATE UNIQUE INDEX storage_locations_identity_idx ON storage_locations(identity);`。
2. **迁移旧副本清理追踪与退役外键**：
   - `ALTER TABLE file_job_items ADD COLUMN source_cleaned BOOLEAN NOT NULL DEFAULT FALSE;`
   - 回填历史已完成 `cleanup` 任务对应的原迁移项状态；将 `file_jobs.source_id` / `target_id` 外键调整为 `ON DELETE SET NULL` 以支持安全解绑零图片的退役空存储目录。
3. **用户名大小写防碰撞索引**：`CREATE UNIQUE INDEX IF NOT EXISTS users_username_lower_idx ON users (LOWER(username));`（实施前先在升级检查中确认现有用户表无同拼写大小写冲突）。
4. **分享管理索引优化**：`CREATE INDEX IF NOT EXISTS image_shares_user_active_idx ON image_shares (user_id, created_at DESC) WHERE revoked_at IS NULL;`。
5. **Phase 4 选配字段**（仅在您确认启用对应新功能时合入）：
   - 收藏功能：`ALTER TABLE images ADD COLUMN is_favorite BOOLEAN NOT NULL DEFAULT FALSE;` 及局部索引；
   - 联系入口在线配置：`ALTER TABLE settings ADD COLUMN contact_url TEXT;`；
   - 相册级私密分享：`CREATE TABLE album_shares (...)`。

### 1.2 核心模块修改矩阵

| 子系统 | 目标文件 | 核心修改内容 |
| --- | --- | --- |
| **Rust API 核心** | [main.rs](file:///home/wwwroot/piccove/apps/api/src/main.rs) | PID 1 补 `SIGTERM` 监听；`HEAD /i/{*key}` 零读盘与流式 `GET`；`list_images` 支持 `stripped` 核对参数与 `size_bytes` 排序；统一 `deleted_at IS NULL` 配额统计并增加后台回收任务；修复失败上传误删 `counted` 审核记录与删图孤儿记录清理；提取登录会话签发公共函数。 |
| **元数据与缩略图** | [metadata.rs](file:///home/wwwroot/piccove/apps/api/src/metadata.rs), [thumbnails.rs](file:///home/wwwroot/piccove/apps/api/src/thumbnails.rs) | 提取 EXIF `Orientation` 修正旋转宽高并在脱敏时保留正确视觉方向；剥离 GIF89a `XMP DataXMP` 定位扩展；缩略图解码应用 `apply_orientation`（升 `v2` 缓存键），实现缓存命中免信号量/免全局锁快路径。 |
| **存储与后台作业** | [storage.rs](file:///home/wwwroot/piccove/apps/api/src/storage.rs), [file_jobs.rs](file:///home/wwwroot/piccove/apps/api/src/file_jobs.rs) | 禁止重复 `identity` 登记；`migrate`/`cleanup` 防重复入队与 `source_cleaned` 回写；`remove_copies` 跳过已清旧盘；新增退役空目录移除端点；异步路径阻塞探测统一包裹 `spawn_blocking`；导入相册补选 `parent_id`。 |
| **认证、令牌与分享** | [tokens.rs](file:///home/wwwroot/piccove/apps/api/src/tokens.rs), [security.rs](file:///home/wwwroot/piccove/apps/api/src/security.rs), [shares.rs](file:///home/wwwroot/piccove/apps/api/src/shares.rs) | 创建 API Token 接入密码 + 2FA 核验，改密/重置支持 `revoke_tokens`；用户名大小写不敏感查重并与失败限流键对齐；确认分享页补下载扩展名、`Referrer-Policy` 与 CSP（按需扩展「我的分享」与相册分享）。 |
| **运维 CLI 与服务** | [ctl/mod.rs](file:///home/wwwroot/piccove/apps/api/src/ctl/mod.rs), [ctl/service.rs](file:///home/wwwroot/piccove/apps/api/src/ctl/service.rs), [ctl/web.rs](file:///home/wwwroot/piccove/apps/api/src/ctl/web.rs) | `update` 改为停服前预构建镜像、去除强制 `docker-container` 联网拉取 BuildKit、支持中断后向前恢复；`web-manager` 校验祖先目录 `root` 属主权限与 Unix socket `SO_PEERCRED`；共享 `parse_version`。 |
| **前端上传与外链** | [batch-links-panel.tsx](file:///home/wwwroot/piccove/admin/src/features/uploads/batch-links-panel.tsx), [upload-page.tsx](file:///home/wwwroot/piccove/admin/src/features/uploads/upload-page.tsx), [upload-manager.tsx](file:///home/wwwroot/piccove/admin/src/features/uploads/upload-manager.tsx), [staged-preview.ts](file:///home/wwwroot/piccove/admin/src/features/uploads/staged-preview.ts), [share-config-popover.tsx](file:///home/wwwroot/piccove/admin/src/features/gallery/share-config-popover.tsx) | 预览缩略图与 `/s/{token}` 外链彻底解耦防自毁；`confirm` 模式全格式输出一致；非法次数明确报错；暂缓草稿隐私选项挂载自动同步；修复 Blob URL 提前释放竞态；限制预哈希最多 2 路并发并复用 Promise。 |
| **前端图库与布局** | [App.tsx](file:///home/wwwroot/piccove/admin/src/App.tsx), [gallery-page.tsx](file:///home/wwwroot/piccove/admin/src/features/gallery/gallery-page.tsx), [albums-tree.ts](file:///home/wwwroot/piccove/admin/src/lib/albums-tree.ts), [sidebar.tsx](file:///home/wwwroot/piccove/admin/src/components/layout/sidebar.tsx) | 工作台懒加载 + `RouteErrorBoundary`；时间轴携带 `sort=timeline`、视觉顺序 Shift 连选、筛选与页码同步 URL、精简常驻内联上传框；单次索引优化 `albums-tree.ts` 并接通全部 8 处相册选择器；精简 `accordion-menu`、`data-grid` 与零引用组件。 |
| **管理后台页面** | [settings-page.tsx](file:///home/wwwroot/piccove/admin/src/features/admin/settings-page.tsx), [overview-page.tsx](file:///home/wwwroot/piccove/admin/src/features/admin/overview-page.tsx), [all-images-page.tsx](file:///home/wwwroot/piccove/admin/src/features/admin/all-images-page.tsx), [users-page.tsx](file:///home/wwwroot/piccove/admin/src/features/admin/users-page.tsx) | 修复 `images` 模式冲掉 `generation.model`、补智能分类模型拉取按钮；收口总览页重复运维卡片；统一前后台删图反馈与缓存刷新（移除 `5xx` 提前删本地记录逻辑）。 |
| **Android 客户端** | [MainActivity.java](file:///home/wwwroot/piccove/apps/android/app/src/main/java/app/piccove/android/MainActivity.java), [ApiClient.java](file:///home/wwwroot/piccove/apps/android/app/src/main/java/app/piccove/android/ApiClient.java), [AndroidManifest.xml](file:///home/wwwroot/piccove/apps/android/app/src/main/AndroidManifest.xml) | 修复后台回收选图返回 NPE、深色模式销毁会话与翻页失败跳页；改为流式上传 + `LruCache` 缩略图缓存；补齐子相册路径、上传去隐私开关及私密分享对接。 |
| **部署、脚本与文档** | [deploy/nginx.conf](file:///home/wwwroot/piccove/deploy/nginx.conf), [deploy/compose.yml](file:///home/wwwroot/piccove/deploy/compose.yml), [scripts/release.py](file:///home/wwwroot/piccove/scripts/release.py), `.github/workflows/*.yml`, `docs/*`, `README.md` | Nginx `/index.html` `no-cache`、`/s/` 日志脱敏、`/api/health` 静默、keepalive、禁媒体缓冲；Compose 稳态 30s 健康检查、日志轮转与 `cap_drop`；三合一发版脚本；清理 20 份旧文档并接入 CI 完整测试矩阵。 |

---

## 二、AGY × Codex 互补分工与反过度防御监督规范

在后续正式实施阶段，由 **Antigravity (AGY)** 担任总架构师与质量守门人，按模块边界调度 **Codex** 协同编码与交叉复审，全程执行以下硬性纪律：

### 2.1 任务下发四条铁律（防止 Codex 过度防御性编程）
每次向 Codex 委派子任务时，Prompt 中强制注入并锁死以下边界：
1. **最小完整改动**：直击根因，复用现有 `ApiError`、`storage::Directory`、`api()` 与 shadcn 基础组件；**严禁**新增无人要求的 Trait 抽象层、配置开关、Wrapper 包装函数或防御性重试循环。
2. **单一事实源**：参数校验、错误码映射、外链格式化、相册树构建与缓存失效只允许存在一处共享实现，**严禁**跨文件复制粘贴各自维护兜底分支。
3. **严禁静默吞错与投机降级**：**严禁**编写 `let _ =`、`catch {}`、`.unwrap_or_default()` 吞掉数据库/IO 错误或将非法参数（如 `max_views <= 0`）静默回退成宽松默认值；违反业务不变量时必须立即返回明确错误。
4. **不堆叠破坏性冗余校验**：已在入口路由、SQL 外键/唯一约束或 `openat` 目录层保证的不变量，**严禁**在上下游重复手写更死板的二次拦截（如严禁封禁管理员合法配置的容器网关内网 AI 地址）。

### 2.2 交付后 AGY 强制三步独立复审（绝不直接采信自评）
每当 Codex 完成一个阶段或模块的编码后，AGY 必须亲自执行：
1. **逐行审阅 `git diff` 剔除过度防御代码**：重点排查并删除任何多余的防御性 N+1 重查、泛化吞错兜底、前后端语义不一致的重复正则限制及未授权文件改动。
2. **端到端契约闭环核对**：逐条核对数据库字段 → Rust DTO 序列化 → TypeScript 类型 → TanStack Query 缓存 key 失效 → UI 空状态/错误态是否完全闭环。
3. **环境零残留清理与独立实测验收**：清理所有临时构建缓存（`target/`、`__pycache__`、`/tmp` 或 `/var/tmp` 独占测试目录），确认既有文件属主与权限未受污染，并由 AGY 独立复跑下方验收矩阵全部通过后，再进入下一阶段或向您汇报。

---

## 三、全量自动化验证与回归验收矩阵

实施阶段每个里程碑完成时，必须独立执行并通过以下验证（测试仅使用隔离临时目录与独立测试库，绝不触碰 `/opt/piccove` 生产实例）：

1. **Rust 后端与 CLI 校验**：
   - `cargo fmt --check`
   - `cargo test --locked`（新增覆盖：同 `identity` 存储拦截、退役盘解绑、EXIF `Orientation` 旋转宽高、GIF XMP 剥离、脱敏恢复 `stripped` 匹配、`SIGTERM` 退出、`SO_PEERCRED` 与祖先目录权限校验）
2. **前端类型、构建与单元断言**：
   - `npm --prefix admin run lint` & `npx --prefix admin tsc -b`
   - `npm --prefix admin run build`（核验首屏主包体积下降指标与无死引用）
   - `tests/web.test.mts` & `tests/upload.test.mjs`（新增覆盖：`BatchLinksPanel` 私密分享预览不触发 `/s/` 请求、暂缓草稿跨页保留隐私开关、`staged-preview` 并发挂载不提前释放 Blob）
3. **端到端 HTTP 集成与浏览器交互回归**：
   - Python 真实 PostgreSQL 集成套件：`tests/api_smoke.py`、`tests/albums_http.py`、`tests/storage_http.py`、`tests/ai_http.py`、`tests/evolution_http.py`、`tests/ux_evolution_http.py`、`tests/cli_menu.py`
   - Playwright 隔离浏览器交互套件：`tests/upload-recovery.test.mjs`、`tests/gallery-workflow.test.mjs`、`tests/ux-evolution-ui.test.mjs`、`tests/account-security.test.mjs`、`tests/chat-batch.test.mjs`、`tests/settings-layout.test.mjs`
4. **Android 客户端构建与单测**（如涉及 Android 改动）：
   - `./gradlew testDebugUnitTest lintDebug assembleDebug`
