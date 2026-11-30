# PicCove（图湾）`v0.3.2 → v0.4.0` 全系统交叉审计、精简与演进方案文档集

> **当前状态**：✅ **已完成全部四阶段实施、只读交叉复审与全链路自动化回归验收**（60 项 Rust 单测 + 13 项发版/引导单测 + 前端 Lint/TypeScript/Vite 分包构建 + 6 套隔离 PostgreSQL 实机 HTTP 集成套件全部通过）。源码发版入口已统一收口至 `scripts/release.py`。
> **审计基线**：`main` 分支 `42ef1af`（标签 `v0.3.2`，Android 客户端清单版本 `0.2.0`）  
> **联合编制**：Antigravity (AGY) 全栈逐行排查 + Codex (`gpt-6.2-astra` 最高推理强度只读模式) 独立交叉审查 + AGY 去伪存真复核把关

---

## 一、四大维度核心结论速览

经过 `v0.2.0`（安全加固）、`ef02019`（Metronic 界面重构）与 `v0.3.0 ~ v0.3.2`（独立上传工作台、私密分享、多级相册与 AI 智能分类）三轮快速迭代，PicCove 核心功能骨架已相当扎实（如 Passkey/TOTP 原子防重放、`openat + O_NOFOLLOW` 目录句柄防符号链接逃逸、阅后即焚确认页防爬虫预抓取均已落实）。但在多模块交叉边界、近期新特性联动与历史演进沉淀上，我们联合 Codex 定位出以下高价值改进空间：

### 1. 潜在漏洞、隐私风险与可靠性缺陷（共 14 项源码级确认，含 6 项高优 P0/P1）
- **`[P0 数据丢失隐患]` 同物理目录双路径挂载导致「迁移 + 清理旧副本」误删唯一原图**：[0006_storage_jobs.sql](file:///home/wwwroot/piccove/apps/api/migrations/0006_storage_jobs.sql#L1-L6) 与 [storage.rs](file:///home/wwwroot/piccove/apps/api/src/storage.rs#L444-L467) 仅校验路径唯一与前缀不重叠，未校验 `identity`（`dev:ino`）唯一。若两个挂载路径指向同一底层目录，迁移任务判定目标文件已存在并切换记录，随后执行「清理旧副本」（[file_jobs.rs](file:///home/wwwroot/piccove/apps/api/src/file_jobs.rs#L352)）会将磁盘上唯一的原图彻底删除。
- **`[P1 私密分享自毁回归]` `v0.3.2` 批量外链面板缩略图误请求 `/s/{token}`**：[batch-links-panel.tsx](file:///home/wwwroot/piccove/admin/src/features/uploads/batch-links-panel.tsx#L231-L263) 将 `thumbnail_url` 一并替换为私密分享链，面板默认渲染 `<img src="/s/{token}">`（[batch-links-panel.tsx](file:///home/wwwroot/piccove/admin/src/features/uploads/batch-links-panel.tsx#L631)），导致 `direct` 模式的限 1 次分享在生成瞬间被发送者自己的浏览器消耗作废（悬停放大再扣 1 次），而 `confirm`（阅后即焚）模式返回 HTML 导致缩略图全部裂图；同时 Nginx 默认将 `/s/{token}` 明文写入标准输出访问日志（[nginx.conf](file:///home/wwwroot/piccove/deploy/nginx.conf#L8)）。
- **`[P1 上传脱敏与隐私开关三处穿透]`**：
  1. 暂缓区勾选「私有 + 去隐私信息」后切换页面或刷新再返回工作台，[upload-page.tsx](file:///home/wwwroot/piccove/admin/src/features/uploads/upload-page.tsx#L432-L434) 重置为默认公开且不脱敏，点击「开始上传」直接覆盖草稿原隐私设置；
  2. 勾选 `strip_metadata=true` 的上传在断线恢复核对时（[upload-manager.tsx](file:///home/wwwroot/piccove/admin/src/features/uploads/upload-manager.tsx#L445-L496)），后端同时匹配 `source_hash`（[main.rs](file:///home/wwwroot/piccove/apps/api/src/main.rs#L734)），会把图库中旧的**未脱敏/已公开原图**当成本次脱敏结果直接返回；
  3. GIF 脱敏仅剥离 `0xFE` 注释块（[metadata.rs](file:///home/wwwroot/piccove/apps/api/src/metadata.rs#L425)），遗漏了 GIF89a `XMP DataXMP` 应用扩展中的 GPS 定位信息。
- **`[P1 竖拍照片方向横倒]`**：手机竖拍 JPEG 依赖 EXIF `Orientation` 标签旋转，[thumbnails.rs](file:///home/wwwroot/piccove/apps/api/src/thumbnails.rs#L13-L18) 生成无 EXIF 的 PNG 缩略图时未旋转像素，且勾选「去隐私信息」时 [metadata.rs](file:///home/wwwroot/piccove/apps/api/src/metadata.rs#L340) 直接删掉含方向标签的 APP1 段，导致缩略图与脱敏原图双双横倒、宽高颠倒。
- **`[P1 容器停机强杀与升级锁死]`**：[main.rs](file:///home/wwwroot/piccove/apps/api/src/main.rs#L1974-L1977) 作为容器 PID 1 仅监听 `SIGINT` 而忽略 Docker `stop` 的 `SIGTERM`，每次重启/备份/升级均超时 10 秒后被 `SIGKILL` 强杀；[ctl/mod.rs](file:///home/wwwroot/piccove/apps/api/src/ctl/mod.rs#L1058-L1094) 升级时先停服改文件再拉取 `moby/buildkit` 构建镜像，网络或构建异常即造成持续停机且锁死 `start`/`update`。
- **`[P1/P2 权限、时间轴、旧盘退役与多端缺陷]`**：自定义安装父目录属主/权限校验缺口、API 上传令牌创建缺二次验证与改密连带吊销选项、默认时间轴未传 `sort=timeline` 致跨页乱序且 Shift 连选跨组误选删除、已清理退役旧盘仍阻塞日后删图并泄漏配额、失败上传补偿误删已计次违规记录、反代 `X-Real-IP` 默认坍缩/伪造错配、Android 选图返回空指针崩溃与深色切换掉登录等。

### 2. 可删除、合并与精简的冗余资产（8 项瘦身合并，预计净减 ~3,500+ 行冗余代码与旧文档）
- **打包与发版二合一**。`piccove.sh` 与 CI 直接调用 [scripts/release.py](../../scripts/release.py)，统一测试在 [tests/test_release.py](../../tests/test_release.py)。本地开发库和 `GET /api/v1/me/tokens` 的契约继续保留。
- **历史文档清理与脱敏**。已移除三个历史方案目录和五份过期草稿。公开发行包收录通用[部署指南](../DEPLOY.md)，旧构建残留 `release-output/` 已清理。
- **前端模板残留清理**：删除零引用的 `scrollable.css`、`tooltip.tsx`、`ProgressRadial` 与未用 npm 依赖；用 ~35 行 `<nav>` 替换 583 行 Metronic 多级手风琴菜单（顺带修复 `<button><a href>` 非法嵌套）；可选用轻量表格替换仅 2 页使用的 899 行 `data-grid*.tsx` + `@tanstack/react-table`。
- **消除重叠 UI 与复制粘贴代码**：收口图库顶部与 `/app/upload` 重复的 170 行内联上传栏（保留图库全画布拖拽/粘贴直传）；收口后台总览页与系统设置页重复的升级重启卡片与存储列表；统一前后端重复的会话签发、版本解析、剪贴板、删图缓存刷新及 8 处相册树选择器。

### 3. 现有功能与工程性能改进（7 项体验提速）
- **媒体交付与缩略图提速**：`HEAD /i/{*key}` 零读盘快速响应，`GET /i/{*key}` 流式输出降内存；缩略图缓存命中绕过 `Semaphore(2)` 解码锁与全局 `storage_write` 锁。
- **首屏包体减半与容器/Nginx 治理**：懒加载 `/app` 工作台路由并增加升级后 chunk 404 自动恢复边界；Nginx 补 `/index.html` `no-cache`、开启 upstream keepalive、关闭媒体代理落盘缓冲；Compose 健康检查从 2 秒高频轮询改为启动期 2s / 稳态 30s（日均减少 ~12 万次容器 exec 与 4 万行健康日志），补齐日志轮转与最小权限加固。
- **全链路交互打磨**：`piccovectl update` 先构建新镜像再秒级切换容器；上传队列限制 SHA-256 预计算并发消除百图内存尖峰；图库筛选/页码/体积排序同步至 URL、`Lightbox` 缩略图垫底渐进加载与快捷键、`⌘K` 支持搜图片与 AI 标签；Android 补齐缩略图内存缓存、流式上传与子相册/去隐私/私密分享对接；CI 接入现有 HTTP 与浏览器回归套件。

### 4. 契合轻量定位的 5 项高价值新增功能（按需选用）
不引入 Redis、对象存储或计费重基建，基于现有 PostgreSQL + Rust 单体架构最小化闭环：
1. **「我的分享」全局管理中心 + 图库卡片「分享中」状态角标**（一眼看清并随时一键撤销全账号有效 `/s/{token}` 私密链）。
2. **整本相册私密分享（`/s/a/{token}`）**（支持有效期、限次与撤销的只读网格画廊分享）。
3. **管理员用户治理闭环**（安全删除无图测试账号/连带清理废弃账号、重置用户违规计数、后台在线配置联系入口 `contact_url`）。
4. **常用图片「星标收藏（Favorites）」**（单布尔列支持一键加星筛选常用素材与表情包批量复制）。
5. **Android 系统相册「分享发送到 PicCove」 + `piccovectl` 自动备份轮转与一键异盘恢复（`restore`）**。

---

## 二、文档导航（原因 → 方案 → 计划 → 实施）

1. **[01-原因分析与全系统交叉审计报告.md](file:///home/wwwroot/piccove/docs/v0.4-audit-plan/01-原因分析与全系统交叉审计报告.md)** —— **【原因篇】**  
   逐项列出全部漏洞/缺陷、冗余资产与性能卡点的精确源码位置、触发链路及 **AGY × Codex 交叉审查与去伪存真核验记录**。
2. **[02-技术方案与精简演进设计.md](file:///home/wwwroot/piccove/docs/v0.4-audit-plan/02-技术方案与精简演进设计.md)** —— **【方案篇】**  
   给出遵循“最小完整改动”与“单一事实源”的后端/数据库/前端/Android/运维修复方案、精简合并对照表及 5 项新功能架构设计。
3. **[03-分阶段演进计划与里程碑排期.md](file:///home/wwwroot/piccove/docs/v0.4-audit-plan/03-分阶段演进计划与里程碑排期.md)** —— **【计划篇】**  
   拆分为 `Phase 1（安全止血与核心正确性修复）→ Phase 2（删繁就简与资产清理）→ Phase 3（性能、运维与多端体验升级）→ Phase 4（精选新功能按需落地）` 四个可独立交付验收的里程碑。
4. **[04-实施手册与AGYxCodex协作监督规范.md](file:///home/wwwroot/piccove/docs/v0.4-audit-plan/04-实施手册与AGYxCodex协作监督规范.md)** —— **【实施篇】**  
   明确文件级改动清单、数据库迁移契约、自动化测试验收矩阵，以及编码阶段 **AGY 指挥监督 Codex 的反过度防御强制规范**。

---

## 三、审计时记录的 6 个范围选择

审阅后，请告知您的推进范围与偏好（未特别说明项将按括号内推荐方案执行）：

1. **阶段实施范围**：本轮是先推进 **`Phase 1 ~ Phase 3`（全部漏洞修复 + 精简瘦身 + 性能与体验升级）**，还是将 **`Phase 4` 新增功能** 一并纳入实施？
2. **`Phase 4` 新增功能取舍**：在候选的 5 项新功能中（`① 我的分享全局管理中心`、`② 整本相册私密分享 /s/a/{token}`、`③ 管理员删除用户与重置违规计数`、`④ 常用图片星标收藏`、`⑤ Android 系统分享直传 + piccovectl 自动备份与 restore`），您希望落地哪几项？（推荐优先必做 `① + ③`，其余按需勾选）
3. **图库顶部内联上传框精简方式**：图库 `/app` 现有一块常驻的 170 行内联上传区（与 `/app/upload` 工作台重复）。是否同意**收起该常驻大框，保留图库页面任意位置直接拖拽/粘贴上传 + 顶栏「上传图片」醒目按钮**？（推荐：精简常驻框，首屏直接展示图库内容，清爽不割裂）
4. **用户名大小写规则**：当前数据库区分大小写（允许同时存在 `Admin` 与 `admin`）但限流桶不区分。推荐**新增注册/创建/改名时对大小写不敏感查重（`LOWER(username)` 唯一，已有同拼写冲突先核查，登录保持精确或统一大小写不敏感匹配）**，您倾向登录保持区分大小写仅禁止近似重名注册，还是登录也改为不区分大小写？
5. **历史方案文档与私有部署记录处理**：
   - 是否同意直接从 Git 移除已落地的 3 个历史过程目录（`docs/system-audit`、`docs/ui-redesign`、`docs/ux-evolution`）及过时的 `ARCHITECTURE.md` / `AI-PLAN.md` / `STORAGE-PLAN.md`？
   - Wave 4 已采用脱敏示例域名和文档专用 IP，保留通用反向代理配置。
6. **前端重型表格依赖精简**：仅在后台「用户与配额」和「全部图片」两页静态列表使用的 `data-grid*.tsx`（899 行）+ `@tanstack/react-table`（60 KiB），是否同意**替换为 ~90 行同视觉风格的轻量原生表格组件**？（推荐：替换，消除加载态 48 空行闪烁并减小前端包体）
