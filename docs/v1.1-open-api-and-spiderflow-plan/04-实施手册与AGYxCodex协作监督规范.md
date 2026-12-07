# 04 — 实施手册与 AGY × Codex 协作监督规范

> **协作模式**：在您审阅确认本方案集后，由 **Antigravity (AGY)** 担任总架构师与代码监工，严格按 `Phase 1 → Phase 4` 分波次推进（可调度 **Codex** 按 `/root/.codex/config.toml` 全局默认配置执行受控边界编码与交叉复查）；每一波改动落地后，AGY 必须亲自逐行检查 `git status` 与全部 `git diff`、剔除任何过度防御代码，并独立复跑全套格式化、单测、Lint 与构建验收。

---

## 一、双仓库文件级增删改清单

### 仓库 A：PicCove 图湾（`/home/wwwroot/piccove`）

#### 1. 数据库增量迁移与 Rust 服务端（`apps/api/`）
- **新增 [apps/api/migrations/0017_open_api_scoped_tokens.sql](file:///home/wwwroot/piccove/apps/api/migrations/0017_open_api_scoped_tokens.sql)**：
  - `api_tokens` 表新增 `token_prefix TEXT`、`scopes TEXT[] NOT NULL DEFAULT ARRAY['images:upload']::TEXT[]`（含合法枚举集合 `CHECK`）、`expires_at TIMESTAMPTZ`、`rate_limit_per_min INTEGER CHECK (...)`。
- **修改 [apps/api/src/tokens.rs](file:///home/wwwroot/piccove/apps/api/src/tokens.rs)**：
  - 定义 5 项 `ApiScope` 枚举（`images:upload`、`images:read`、`images:trash`、`albums:read`、`albums:create`）及预设校验；`GET /api/v1/tokens/me` 对任意有效未过期令牌开放自检；
  - 签发令牌时记录前 12 字符 `token_prefix`，单账号上限调整为 50 枚，支持可选 `scopes`、`expires_at`、`rate_limit_per_min`；
  - 新增 `GET /api/v1/tokens/me` 自检处理器（返回令牌元数据、默认相册名、账号配额用量及有效审核拦截状态）；
  - 将令牌鉴权升级为双 CTE 五分钟节流更新 `last_used_at`（校验 `expires_at` 与 `NOT u.disabled`），并提供统一的 `authenticate_caller(&headers, &state, allowed_scope)`。
- **修改 [apps/api/src/main.rs](file:///home/wwwroot/piccove/apps/api/src/main.rs) & [apps/api/src/trash.rs](file:///home/wwwroot/piccove/apps/api/src/trash.rs)**：
  - `protect_origin` 与受控机器路由对齐，允许携带合规 `Bearer pcv_...` 的已声明路由免浏览器 `Origin` 进入 Scope 鉴权；
  - `list_images` 接入 `ImagesRead`（当调用方为 `ApiToken` 时强制锁定 `owner = Some(user.id)`，传 `all=true` 或跨账号 `user_id` 立即返回 `403`）；
  - `albums` 接入 `AlbumsRead`、`create_album` 接入 `AlbumsCreate`、`trash::one` 接入 `ImagesTrash`、`batch_images` 仅在 `action == "add_album"` 时允许 `ImagesUpload + AlbumsRead`；
  - `rate()` 支持返回窗口剩余秒数，429 响应附带 `Retry-After` 头；`ApiError` 支持可选稳定机器码 `code`；
  - 管理端 `users` 列表及用户详情支持返回 `api_tokens_count` 与管理员吊销指定用户令牌接口 `DELETE /api/v1/admin/users/{id}/tokens`。
- **修改 [apps/api/src/ctl/users.rs](file:///home/wwwroot/piccove/apps/api/src/ctl/users.rs) & [apps/api/src/ctl/mod.rs](file:///home/wwwroot/piccove/apps/api/src/ctl/mod.rs)**：
  - 新增 `piccovectl user token-list <username>`、`piccovectl user token-create <username> --name <name> [--preset spiderflow|upload] [--album <uuid>]`、`piccovectl user token-revoke <username> (<token_id>|--all)`。

#### 2. Web 统一前后台与测试（`admin/` & `tests/` & `docs/`）
- **新增 `admin/src/features/tokens/tokens-page.tsx`**（复用并升级原 [upload-token-guide.tsx](file:///home/wwwroot/piccove/admin/src/features/account/upload-token-guide.tsx)）：
  - 实现一级「开放 API 与令牌」工作台：支持权限预设选择、过期时间、速率限制、`token_prefix` 识别展示、**SpiderFlow / CMS 专属接入向导（含免审与默认公开自检提示）**、PicGo / ShareX / Typora 配置生成及标准 REST API 参考速查表。
- **修改 [App.tsx](file:///home/wwwroot/piccove/admin/src/App.tsx)、[menu-config.ts](file:///home/wwwroot/piccove/admin/src/components/layout/menu-config.ts)、[account-page.tsx](file:///home/wwwroot/piccove/admin/src/features/account/account-page.tsx)、[users-page.tsx](file:///home/wwwroot/piccove/admin/src/features/admin/users-page.tsx)、[api.ts](file:///home/wwwroot/piccove/admin/src/lib/api.ts)**：
  - 注册 `/app/tokens` 路由与左侧「个人中心 → 开放 API 与令牌」导航项；
  - `account-page.tsx` 移除沉底大卡片，改为精简摘要行显示当前有效令牌数并一键跳转 `/app/tokens`（消除双处重复签发代码）；
  - `users-page.tsx` 用户编辑抽屉显示活跃令牌数并提供独立吊销按钮及业务服务账号免审提示。
- **更新契约测试与运维文档**：
  - 在 `apps/api/src/task/http/` 与 `tests/` 补充旧令牌兼容、Scope 边界拦截、管理员令牌禁跨租户、`Retry-After` 与前端 `/app/tokens` 页面断言；同步更新 [README.md](file:///home/wwwroot/piccove/README.md) 与 [docs/OPERATIONS.md](file:///home/wwwroot/piccove/docs/OPERATIONS.md)。

---

### 仓库 B：SpiderFlow 小说爬虫与编审中台（`/home/wwwroot/novel_spider_flaresolverr`）

#### 1. 控制面增量迁移与 Rust 后端（`migrations/` & `backend/src/`）
- **新增 `migrations/0007_cover_piccove_integration_and_mirror.sql`**（对线上业务表 `iread_*` 保持 **0 DDL 触碰**）：
  - `spider_ai_assets` 新增可选字段 `remote_image_id VARCHAR(64)`（记录 PicCove 图片 UUID 便于追踪对账）；
  - 更新 `spider_ai_jobs` 的 `job_type` 检查约束，允许 `'cover_mirror'`（存量第三方源封面批量转存镜像）。
- **修改 [backend/src/ai/config.rs](file:///home/wwwroot/novel_spider_flaresolverr/backend/src/ai/config.rs) & [backend/src/ai/cover_storage.rs](file:///home/wwwroot/novel_spider_flaresolverr/backend/src/ai/cover_storage.rs)**：
  - `CoverStorageConfig` 增加 `piccove_album_id`、`piccove_album_name`、`auto_mirror_ingested_covers: bool`；
  - 实现单一事实源的 PicCove 地址规范化函数（兼容根域名与 `/api/v1/images`）；
  - 升级上传函数返回完整发布元数据（`public_url`、`remote_image_id`、`duplicate`、`is_public`、`moderation_status`），支持按 `Retry-After` 退避及未知超时按 `content_hash` 对账；
  - 重写读者外链可达性校验器：**禁止回环/内网主机名、使用匿名无 `Range` 普通 GET 跟随最多 5 跳受控重定向、有界读取前 4 KiB 校验 `image/*` 与魔数**；统一 `load_asset_bytes` 使用有界流读取；
  - 收敛全仓唯一的占位封面判定 SQL 生成器/常量与 Rust `is_placeholder_cover_url`。
- **修改 [backend/src/api/ai.rs](file:///home/wwwroot/novel_spider_flaresolverr/backend/src/api/ai.rs)**：
  - 支持携带当前表单未保存参数执行 `inspect`（零副作用调 `GET /api/v1/tokens/me`）与 `probe_upload`（唯一随机像素 PNG + 读者链路校验 + `201` 自动移入回收站）；
  - 新增代理拉取/新建远端 PicCove 相册接口（后端持长期 Bearer Token 通信，**绝不将长期图床令牌明文下发给浏览器前端**）；
  - 新增 CMS 通用单图直传发布接口（供小说主封面、背景图、分类封面共用）。
- **修改 [backend/src/ai/jobs.rs](file:///home/wwwroot/novel_spider_flaresolverr/backend/src/ai/jobs.rs)、[backend/src/api/library/novels.rs](file:///home/wwwroot/novel_spider_flaresolverr/backend/src/api/library/novels.rs)、[backend/src/api/library/taxonomy.rs](file:///home/wwwroot/novel_spider_flaresolverr/backend/src/api/library/taxonomy.rs)、[backend/src/ingestion/writer.rs](file:///home/wwwroot/novel_spider_flaresolverr/backend/src/ingestion/writer.rs)**：
  - `jobs.rs`：修复 `novel_cover` 两阶段 `asset_id` 落盘复用与最终短事务乐观并发核验（移除吞错的 `is_job_epoch_still_running`）；新增 `cover_mirror` 批量源封面镜像执行分支（无需配置 AI 大模型即可运行）；
  - `novels.rs` & `taxonomy.rs`：封面与背景 URL 超过 255 字符时明确返回 `400 COVER_URL_TOO_LONG`，禁止静默截断成坏链；
  - `writer.rs`：复采时保护已镜像至自有 PicCove 图床的 `thumb` 不被未变更的第三方 `raw_thumb` 覆盖回退；支持可选的新书入库后异步封面转存。

#### 2. React 管理前端（`frontend/src/`）
- **修改 [ai-settings-page.tsx](file:///home/wwwroot/novel_spider_flaresolverr/frontend/src/pages/ai/ai-settings-page.tsx)**：
  - 升级「小说封面发布与图床存储（原生对接 PicCove）」卡片：支持填根域名、直接测试当前输入、展示远端账号配额/权限/免审状态、选择或一键新建「小说封面」相册、开关采集自动转存。
- **修改 [novel-form-sheet.tsx](file:///home/wwwroot/novel_spider_flaresolverr/frontend/src/pages/library/novel-form-sheet.tsx)、[categories-page.tsx](file:///home/wwwroot/novel_spider_flaresolverr/frontend/src/pages/library/categories-page.tsx) & 批量作业创建弹窗**：
  - 小说编辑抽屉（主封面、详情背景图）与分类编辑弹窗（补齐分类封面字段）支持本地选图一键上传预览，确认保存表单时才写入业务记录；
  - 批处理作业中心新增「源站封面批量转存至 PicCove 图床 (`cover_mirror`)」入口。

---

## 二、7 条跨系统强制安全与数据不变量

1. **绝不触碰线上小说读者库 `iread_*` 表结构 DDL，绝不静默截断封面 URL**：
   - 所有写入 `iread_novels.thumb`、`iread_novels.background`、`iread_categories.thumb` 的 URL 必须满足公网可达且字符数 $\le 255$；超长或指向 `127.0.0.1`/内网地址一律显式报错拦截。
2. **严守原始溯源与人工精修优先级**：
   - 封面生图与源站镜像仅更新 `iread_novels.thumb`，**永远保留 `iread_novels.raw_thumb` 原始采集溯源**；慢速 HTTP 上传期间不得持有数据库行锁，最终写回短事务必须校验 `run_epoch` 与预期旧封面，绝不覆盖人工新换封面。
3. **付费 AI 资产先落盘登记再外发，重试绝不二次扣费**：
   - 批量生图一旦拿到本地 `asset_id` 必须先行持久化到任务项，后续图床限流、网络抖动或审核待定导致的重试一律从已有 `asset_id` 继续发布。
4. **机器令牌权限严格收敛在本人账号与显式 Scope 交集内**：
   - `pcv_` 令牌绝不可调用改密、2FA、签发其他令牌、管理端或 AI 扣费接口；即使令牌归属管理员账号，也严禁放行 `all=true` 跨账号读取，也不开放直接物理硬删活动原图的 `DELETE`。
5. **严守历史私密图片可见性不变量**：
   - 同账号重复上传相同字节图片时，绝不因新令牌默认公开而自动把历史私有照片静默改为公开；测试探针必须使用每次唯一随机字节并在 `201` 后自动移入回收站。
6. **外链验收必须走真实匿名无 `Range` 读者分发路径**：
   - 严禁用 `HEAD`、带 `Range` 请求或后台鉴权缩略图代替读者验收；在 S3 预签名模式下，写库保存的永远是永久 `/i/...` 逻辑外链而非 300 秒临时签名地址。
7. **长期图床令牌仅驻留 SpiderFlow 服务端**：
   - 浏览器前端只见 `piccove_token_set` 布尔掩码，相册拉取、自检与直传全部经 SpiderFlow 后端转发，无需放宽 PicCove 浏览器 CORS。

---

## 三、AGY 指挥监督 Codex 的 10 条「反过度防御」铁律

每次向 Codex 下发编码或复审指令时，AGY 严格执行以下监督规约：

1. **强制遵循全局默认配置**：直接调用 `/root/.local/bin/codex`（自动加载 `/root/.codex/config.toml` 的 `gpt-6.2-astra` 与 `max` 推理强度），**严禁擅自传入 `-m`、`--model`、`-c` 或 `--ignore-user-config`**。
2. **禁止复制 `/api/v1/open/*` 平行路由或新建多余数据表**：PicCove 直接在现有路由声明 `ApiScope` 并增量扩展 `api_tokens` 表；SpiderFlow 直接复用 `spider_settings`、`spider_ai_assets` 与 `spider_ai_jobs`。
3. **禁止在 PicCove 暴露 `upload-by-url` 出站抓图接口**：源站封面统一由 SpiderFlow 受控下载校验图片字节后以标准 `multipart` 推送 PicCove，不在 PicCove 侧堆砌第二套 SSRF 防护器。
4. **禁止静默吞错与猜测性回退**：严禁编写 `let _ = ...`、`.ok().flatten().unwrap_or(false)`、`catch {}` 或把超长 URL 静默截断、把图床不可达静默回退写成源站坏链。
5. **禁止维护多套不一致的规则副本**：PicCove 的 Scope 放行规则、SpiderFlow 的地址规范化与占位封面判定（`nc.jpg` / `nocover` / `no_cover` / `no-cover` / `thunm_`）各自只保留唯一共享实现。
6. **禁止每请求无节流写库与持锁等待网络 I/O**：`api_tokens.last_used_at` 必须采用双 CTE 5 分钟节流更新；SpiderFlow 严禁在 `BEGIN ... COMMIT` 事务内发起 HTTP 请求。
7. **禁止堆叠破坏合法输入的死板校验**：相册名、令牌名、文件名允许完整 UTF-8 中文与常见符号，仅限制合理长度与控制字符。
8. **保护宿主机现网生产实例**：开发与测试全程使用隔离测试库与临时目录，在未经用户确认前不改动 `/opt/piccove` 现网容器或线上生产配置。
9. **清理全部临时与构建残留**：每波任务结束后清理 `/tmp`、未跟踪临时文件与测试产物，确保双仓 `git status` 清晰受控。
10. **AGY 逐行复审 Diff + 独立执行全量门禁验收**：绝不直接采信 Codex 自评报告，每阶段完成后由 AGY 亲自审查 `git diff` 并独立跑通：
    - **PicCove 验收**：
      - `cargo fmt --manifest-path /home/wwwroot/piccove/apps/api/Cargo.toml --check`
      - `cargo test --manifest-path /home/wwwroot/piccove/apps/api/Cargo.toml --locked`
      - `npm --prefix /home/wwwroot/piccove/admin run lint && npm --prefix /home/wwwroot/piccove/admin run build`
      - `node --test /home/wwwroot/piccove/tests/*.mjs`
    - **SpiderFlow 验收**：
      - `cargo fmt --manifest-path /home/wwwroot/novel_spider_flaresolverr/backend/Cargo.toml --check`
      - `cargo test --manifest-path /home/wwwroot/novel_spider_flaresolverr/backend/Cargo.toml --locked`
      - `npm --prefix /home/wwwroot/novel_spider_flaresolverr/frontend run lint && npm --prefix /home/wwwroot/novel_spider_flaresolverr/frontend run build`
