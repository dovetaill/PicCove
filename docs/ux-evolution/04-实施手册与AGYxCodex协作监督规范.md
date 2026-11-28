# 04 · 实施手册与 AGY × Codex 协作监督规范

> **执行铁律**：在您审阅本系列文档并下达实施指令前，仓库保持 100% 只读干净状态。启动实施后，严格按本手册的文件边界、分工机制、反过度防御红线与隔离验收门禁执行。

---

## 一、全阶段文件级增删改清单

### Phase 1：样式平衡与侧边栏交互修复
- **修改文件**：
  - [admin/src/components/ui/card.tsx](file:///home/wwwroot/piccove/admin/src/components/ui/card.tsx)：补齐 `CardHeader` 纵向 `py-4` 与 `px-6`、`CardHeading` `space-y-1.5`、`CardTitle` `leading-snug`。
  - [admin/src/components/ui/label.tsx](file:///home/wwwroot/piccove/admin/src/components/ui/label.tsx)：补齐 `inline-flex items-center gap-1.5` 修复 Tailwind v4 行内元素垂直间距失效。
  - [admin/src/components/layout/page-toolbar.tsx](file:///home/wwwroot/piccove/admin/src/components/layout/page-toolbar.tsx)：统一移除重复底部 `pb-6`，收口至页面容器 `space-y-6`。
  - [admin/src/features/admin/settings-page.tsx](file:///home/wwwroot/piccove/admin/src/features/admin/settings-page.tsx)、[account-page.tsx](file:///home/wwwroot/piccove/admin/src/features/account/account-page.tsx)、[overview-page.tsx](file:///home/wwwroot/piccove/admin/src/features/admin/overview-page.tsx)、[system-service-card.tsx](file:///home/wwwroot/piccove/admin/src/features/admin/system-service-card.tsx)、[all-images-page.tsx](file:///home/wwwroot/piccove/admin/src/features/admin/all-images-page.tsx)、[users-page.tsx](file:///home/wwwroot/piccove/admin/src/features/admin/users-page.tsx)：统一使用 `<CardHeading>` / `<CardToolbar>` 并清理局部补丁。
  - [admin/src/components/layout/sidebar.tsx](file:///home/wwwroot/piccove/admin/src/components/layout/sidebar.tsx)、[header.tsx](file:///home/wwwroot/piccove/admin/src/components/layout/header.tsx)、[layout-context.tsx](file:///home/wwwroot/piccove/admin/src/components/layout/layout-context.tsx)、[demo1.css](file:///home/wwwroot/piccove/admin/src/styles/demos/demo1.css)：侧栏 `lg:z-30`、合并单 `<BrandLogo>` 链接、顶栏常驻 `PanelLeft` + `Ctrl/Cmd+B`、侧栏头部稳定 `Pin / 收起` 按钮及收起瞬态抑制 `:hover`。

### Phase 2：独立上传工作台（暂缓排序 + 严格保序 + 并发加速）
- **新增文件**：
  - `admin/src/features/uploads/upload-page.tsx`：独立一级上传工作台（投递策略区 + 暂缓预览/拖拽排序/结果勾选一体化画布 + 同屏多格式代码输出台）。
  - `admin/src/features/uploads/batch-links-panel.tsx`：严格按 `orderIndex` 排序的可复用多格式实时联动代码面板（供 `/app/upload` 与 `LinksDialog` 共享单一事实源，杜绝两套格式拼接逻辑！）。
  - `admin/src/features/uploads/staged-preview.ts`：基于 `createImageBitmap` + 512px Canvas 的非动图轻量缩略图缓存与严格 `revokeObjectURL` 回收器。
- **修改文件**：
  - [admin/src/App.tsx](file:///home/wwwroot/piccove/admin/src/App.tsx)、[menu-config.ts](file:///home/wwwroot/piccove/admin/src/components/layout/menu-config.ts)、[command-palette.tsx](file:///home/wwwroot/piccove/admin/src/components/layout/command-palette.tsx)、[gallery-page.tsx](file:///home/wwwroot/piccove/admin/src/features/gallery/gallery-page.tsx)：注册 `/app/upload` 路由并置顶侧边栏与快捷命令，图库拖入/粘贴联动公用「自动开始上传」开关。
  - [admin/src/features/uploads/upload-manager.tsx](file:///home/wwwroot/piccove/admin/src/features/uploads/upload-manager.tsx)、[upload-store.ts](file:///home/wwwroot/piccove/admin/src/features/uploads/upload-store.ts)、[upload-center-sheet.tsx](file:///home/wwwroot/piccove/admin/src/features/uploads/upload-center-sheet.tsx)、[header.tsx](file:///home/wwwroot/piccove/admin/src/components/layout/header.tsx)：引入 `batchId`、`orderIndex`、独立 `'暂缓'` 状态与单事务排序保存、确认上传冻结配置、流水线预哈希、3 路并发原槽回填调度与多活动项总进度计算。
  - [admin/src/lib/api.ts](file:///home/wwwroot/piccove/admin/src/lib/api.ts)：`LINK_FORMATS` 与 `imageLink()` 新增 `bbcode-thumbnail` 格式。
  - [apps/api/src/main.rs](file:///home/wwwroot/piccove/apps/api/src/main.rs)：每用户 `user_uploads` 升级为有界 3 读在途锁 + 独占对账写锁 + 查重落盘互斥锁。

### Phase 3：全模式私有分享与阅后即焚
- **新增文件**：
  - `apps/api/migrations/0011_rich_shares.sql`：扩展 `image_shares`（及可选 `album_shares`）。
  - `admin/src/features/gallery/share-config-popover.tsx`：全站复用的私密分享配置器（阅后即焚 / 分钟·小时·天·自定义 / 次数限制）。
- **修改文件**：
  - [apps/api/src/shares.rs](file:///home/wwwroot/piccove/apps/api/src/shares.rs) & [main.rs](file:///home/wwwroot/piccove/apps/api/src/main.rs)：实现 `head` 零扣次、`confirm` 模式确认页与 `/s/{token}/consume` 原子扣次、`direct` 模式多粒度时长与次数校验，统一三处有效分享 SQL 条件。
  - [admin/src/features/gallery/image-detail-sheet.tsx](file:///home/wwwroot/piccove/admin/src/features/gallery/image-detail-sheet.tsx)、[links-dialog.tsx](file:///home/wwwroot/piccove/admin/src/features/gallery/links-dialog.tsx)、`upload-page.tsx`：接入新分享组件与剩余次数展示。

### Phase 4：图库时间轴、多级子相册与虚拟日期归档
- **新增文件**：
  - `apps/api/migrations/0012_albums_and_timeline.sql`：`images(taken_at, location_name)` 与 `albums(parent_id)` 复合外键迁移。
  - `apps/api/src/exif_meta.rs`（或内聚于 `metadata.rs`）：无损只读提取 EXIF `DateTimeOriginal` 与离线城市归属（严格受 `!strip_metadata` 控制）。
- **修改文件**：
  - [apps/api/src/main.rs](file:///home/wwwroot/piccove/apps/api/src/main.rs)：扩展 `/api/v1/albums` 支持 `parent_id` 与事务级 `WITH RECURSIVE` 防环校验；新增 `/api/v1/images/timeline-buckets` 日期聚合接口并扩展 `/api/v1/images` 日期区间查询。
  - [admin/src/features/gallery/gallery-page.tsx](file:///home/wwwroot/piccove/admin/src/features/gallery/gallery-page.tsx)：新增「时间轴视图 + 年月定位刻度条 + 单日跨页全选/复制外链」。
  - [admin/src/features/albums/albums-page.tsx](file:///home/wwwroot/piccove/admin/src/features/albums/albums-page.tsx)：重构为多 Tab 架构（`自定义相册` 子文件夹树与面包屑 + `日期归档` 年/月/日虚拟目录钻取）。

### Phase 5：AI 智能分类相册与语义标签检索
- **新增文件**：
  - `apps/api/migrations/0013_ai_classifications.sql`（或并入 `0012`）：创建 `image_classifications` 表。
- **修改文件**：
  - [apps/api/src/ai.rs](file:///home/wwwroot/piccove/apps/api/src/ai.rs) & [main.rs](file:///home/wwwroot/piccove/apps/api/src/main.rs)：新增分类异步 Worker、管理员配置项、存量回扫接口、人工覆盖分类/标签 `PATCH` 接口，以及 `list_images` 标签联表检索。
  - [admin/src/features/albums/albums-page.tsx](file:///home/wwwroot/piccove/admin/src/features/albums/albums-page.tsx)、[image-detail-sheet.tsx](file:///home/wwwroot/piccove/admin/src/features/gallery/image-detail-sheet.tsx)、[settings-page.tsx](file:///home/wwwroot/piccove/admin/src/features/admin/settings-page.tsx)：点亮「AI 智能分类」Tab、详情页标签编辑与后台分类开关/回扫控制。

---

## 二、AGY × Codex 互补协作与反过度防御监督规范

后续进入编码阶段时，我们将严格执行以下协作纪律，确保代码精炼、审美在线、零防御性垃圾代码：

### 1. 职责互补分工
- **AGY 主导负责**：
  - 全局审美、排版留白、侧边栏动画状态机、上传工作台与时间轴/相册核心前端交互体验；
  - 跨模块数据模型与 API 契约定义；
  - 对 Codex 产出的每一行代码进行 `git diff` 逐行复审、裁剪与集成验收。
- **Codex (`gpt-6.2-astra`, 默认 `/root/.codex/config.toml`) 协同负责**：
  - 边界高度明确的 Rust 后端 SQL 事务、EXIF 二进制安全只读解析、并发锁单测与 Python / Playwright 自动化回归脚本编写；
  - 每个里程碑完成后的二次独立交叉挑刺审查。

### 2. 下发给 Codex 的四条强制红线（每次必带）
1. **最小完整改动**：直击根因，优先复用仓库现有 `ApiError`、`Card`、`Dialog`、`useUploads`、`sqlx` 事务模式，**严禁发明无人要求的抽象层、泛型 Wrapper、配置开关或预留字段**。
2. **单一事实源**：
   - 多格式链接生成只保留一处共享实现（供上传结果页、详情抽屉、外链弹窗共用）；
   - 分享链接有效性 SQL 条件只保留一处常量/辅助函数（供配额检查、列表、访问共用）；
   - 相册平铺转树形与祖先面包屑计算只保留一处纯函数。
3. **严禁静默吞错与投机降级**：
   - 禁止任何无根据的 `let _ =`、`unwrap_or_default()` 吞掉数据库/IO 错误或空 `catch {}`；
   - 勾选 `strip_metadata=true` 时严禁回退保存未脱敏原图或偷偷提取 EXIF；
   - 阅后即焚文件读取失败或审核未过时必须在事务提交前报错返回，严禁白扣查看次数。
4. **不堆叠破坏性冗余校验**：
   - 已由 PostgreSQL 复合外键 `(parent_id, user_id)` 和 `CHECK` 约束保证的不变量，不在业务代码各处重复手写多轮冗余防御重查；
   - 不在前端输入框堆砌阻碍合法输入的死板校验。

---

## 三、隔离环境端到端验收门禁（零触碰生产环境）

每个阶段交付前，均在 `/var/tmp` 独占临时目录与临时 PostgreSQL 实例中完成全量自动化验证（**绝不触碰 `/opt/piccove` 线上服务与线上数据**）：

1. **静态与编译门禁**：
   - Rust：`cargo fmt --check`、`cargo test --locked`、`x86_64-unknown-linux-musl` 零警告编译通过；
   - Web：`npm run build`（含 `tsc -b` 全量严格类型检查）、`tests/web.test.mts`、`tests/upload.test.mjs` 通过。
2. **真实浏览器交互门禁（Chromium Headless）**：
   - **卡片与侧栏专项**：实测 390px / 1024px / 1440px 下卡头顶距 `>= 16px`；模拟真实鼠标逐步移入收起态侧边栏顶部（`y = 32px` 穿过 `x = 76px` 至 `Pin` 按钮）验证不丢失展开态、点击成功固定并持久化、点击收起立即缩回 `76px`。
   - **上传工作台专项**：模拟一次拖入多图 + 粘贴追加进入暂缓区、在暂缓区剔除错图并拖拽交换 `#1/#2` 顺序及修改隐私/相册配置、点击开始上传后故意让 `#2` 先于 `#1` 返回且 `#3` 重试后返回，验证最终 7 种格式代码严格按新顺序输出，且上传完成后再次拖拽卡片仍实时重排代码框；验证双批次刷新保留 `'暂缓'` 草稿不误传及切换账号隔离。
3. **HTTP + PostgreSQL 契约回归门禁**：
   - 全量跑通既有 `api_smoke.py`、`albums_http.py`、`storage_http.py`、`ai_http.py`、`evolution_http.py`；
   - 新增专项断言：
     - 3 路同文件/异文件并发上传 + 半包断线 `content_hash` 对账；
     - 阅后即焚链接经真实 Nginx 反代接收 `HEAD` 与确认页 `GET` 零扣次、10 并发 `POST /consume` 严格仅 1 个 `200` 其余 `404`；
     - 子相册并发互移 `A -> B` 与 `B -> A` 防死锁防成环、删除父相册保留子相册与图片、Android `GET /api/v1/albums` 契约兼容；
     - 勾选 `strip_metadata=true` 时数据库 `taken_at IS NULL AND location_name IS NULL` 隐私断言；
     - 审核关闭/免审下 AI 分类独立完成、人工修正 `manual` 状态抗重扫断言。
4. **环境零残留检查**：验收完毕立即销毁临时容器、临时端口与编译目录，核对 `git status` 干净整洁。
