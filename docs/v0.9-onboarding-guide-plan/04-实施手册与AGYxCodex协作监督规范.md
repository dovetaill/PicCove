# 04 — 实施手册与 AGY × Codex 协作监督规范

> **协作定位**：待您审阅确认本文档集后，由 **Antigravity (AGY)** 担任总架构师与代码监工，按 `Wave 1 ~ Wave 4` 将职责边界清晰的子任务下发给 **Codex（严格使用 `/root/.codex/config.toml` 全局默认配置）** 实施，每一波完成后由 AGY 亲自逐行审查 `git diff`、剔除任何过度防御代码，并独立复跑类型检查、生产构建与回归测试。

---

## 一、文件级增改清单

### 1. Rust 服务端最小契约补齐（`apps/api/`）
- **修改 [apps/api/src/storage/oauth.rs](file:///home/wwwroot/piccove/apps/api/src/storage/oauth.rs)**：
  - 新增 `pub(super) fn redirect_uri(state: &AppState) -> String` 单一构造函数，`oauth::start` 改为直接调用该函数；
  - 扩展 `Callback` 结构体支持可选 `state: Option<String>`、`code: Option<String>`、`error: Option<String>`、`resume: Option<String>` 与 `denied: Option<String>`；
  - 新增浏览器导航识别辅助函数（检查 `Accept` 包含 `text/html`）与受控静态短码重定向函数（附带 `Referrer-Policy: no-referrer`，仅允许 `state_expired`、`access_denied`、`token_exchange_failed`、`missing_refresh_token`、`drive_api_failed`、`account_mismatch` 六个枚举值）；
  - 在 `callback` 更新已有实例（`input.storage_id = Some(id)`）分支中，读取原实例 `config`：若 Google Drive 非空 `account_id`（忽略 ASCII 大小写）或 OneDrive 非空 `drive_id` 与本次 `info` 不一致，拒绝覆盖 `credentials_cipher` 并返回 `account_mismatch`；若原字段为空则补齐对应标识，重授权成功跳转携带 `?oauth_reauthorized=<id>#settings-storage`。
- **修改 [apps/api/src/storage/mod.rs](file:///home/wwwroot/piccove/apps/api/src/storage/mod.rs)**：
  - `storage::list`（`GET /api/v1/storage-locations`）顶层 JSON 增量补充 `"oauth_redirect_uri": oauth::redirect_uri(&state)`；
  - `storage::update`（`PATCH /api/v1/storage-locations/{id}`）在合并非空 `updates` 对象时，清理 `Sftp`、`Webdav`、`Openlist` 互斥认证模式的旧凭据键。
- **修改 [apps/api/src/storage/tests/oauth.rs](file:///home/wwwroot/piccove/apps/api/src/storage/tests/oauth.rs)（及相关存储单测）**：
  - 补充 `oauth_redirect_uri` 返回校验、浏览器 `Accept: text/html` 取消/换票失败/探盘失败/错号重授权安全回跳单测、以及互斥凭据切换更新单测。

### 2. 前端共享原语与三层交互式引导组件（`admin/src/`）
- **修改 [admin/src/lib/api.ts](file:///home/wwwroot/piccove/admin/src/lib/api.ts)**：
  - `useStorageLocations` 返回类型增量补充 `oauth_redirect_uri?: string`。
- **新增 `admin/src/components/setup-guide.tsx`**：
  - 提供全站复用的 `SetupGuideDialog`（分步/单页教程弹窗外壳，支持 `aria-current="step"`、切步滚顶、移动端自适应）、`CopyCodeRow`（始终显示 `select-all` 文本 + 复用 `copyTextToClipboard`）、`ConsoleMockCard`（纯 DOM 深浅色自适应示意图容器）。
- **新增 `admin/src/features/admin/storage-setup-guide.tsx`（按需 `lazy` 加载）**：
  - 实现 Google Drive 4 步交互向导（含 Google Cloud 子页直达带 `?project=`、DOM 示意图、`In production` 告别 7 天掉线、未验证提示页示意、JSON 一键导入与 10 秒排错）+ Google 客户端 JSON 本地解析辅助函数；
  - 实现 Microsoft OneDrive 4 步交互向导（含 Entra 注册 `common` + `Web` 平台、`Secret Value` vs `Secret ID` 表格对照示意、Graph 权限说明与排错）；
  - 实现 S3（R2 / OSS / COS / AWS / 通用 S3）、OpenList、WebDAV（坚果云 / Nextcloud / 群晖）、SFTP / FTP 场景化配置教程。
- **修改 [admin/src/features/admin/storage-config-dialog.tsx](file:///home/wwwroot/piccove/admin/src/features/admin/storage-config-dialog.tsx) & [storage-connection-fields.tsx](file:///home/wwwroot/piccove/admin/src/features/admin/storage-connection-fields.tsx)**：
  - 接入显著的「分步配置教程」按钮（父表单保持挂载不丢失已填内容）；
  - 新建云盘展示 `oauth_redirect_uri` 复制框与三态地址错配前置自检；
  - Google Drive 接入「导入客户端 JSON」按钮；OneDrive 接入 `Client Secret` 疑似 UUID 非阻断提醒；
  - 未授权前折叠云盘内部目录/共享盘高级项；编辑已有云盘展示已绑定账号摘要；修正新建 WebDAV 默认选中 `password`；修正 SFTP 修改主机/端口时清除旧指纹提示。
- **修改 [admin/src/features/admin/settings-page.tsx](file:///home/wwwroot/piccove/admin/src/features/admin/settings-page.tsx) & [storage-location-card.tsx](file:///home/wwwroot/piccove/admin/src/features/admin/storage-location-card.tsx)**：
  - `StorageLocationsPanel` 处理 `oauth_error` / `oauth_reauthorized` 回跳横幅与排错跳步，优化 `oauth_ticket` 过期重授入口；
  - `StorageLocationCard` 为 `auth_expired` 状态补充「重新授权 / 更新凭据」直达按钮；
  - 在 `AiSettingsForm`、`SmartSettingsPanel`、`BatchImportPanel` 接入按需加载的后台配置指南按钮。
- **新增 `admin/src/features/admin/admin-config-guides.tsx`（按需 `lazy` 加载）**：
  - 承载 AI 接口协议与地址规则、高德（Web服务）/ 腾讯（WebServiceAPI + 授权 IP）/ Nominatim 逆地理防坑指南、国内离线放置 YuNet/SFace ONNX 模型命令、批量导入挂载三步说明。
- **新增 `admin/src/features/account/upload-token-guide.tsx`（按需 `lazy` 加载）并修改 [account-page.tsx](file:///home/wwwroot/piccove/admin/src/features/account/account-page.tsx)**：
  - 「上传 API 令牌」卡片常驻「连接 PicGo / Typora / ShareX」教程按钮，并与创建令牌成功弹窗共用可视代码块与 **ShareX `.sxcu` 一键下载**；
  - 补充 TOTP 验证器 App 推荐/同机复制密钥提示与 Passkey HTTPS 域名规则提示。
- **新增轻量上传与分享使用说明并接入 [upload-page.tsx](file:///home/wwwroot/piccove/admin/src/features/uploads/upload-page.tsx)**：
  - 右上角工具栏新增「使用说明」按钮，清晰说明归属空间、公开直链 vs 私密阅后即焚分享、照片 EXIF 脱敏与视频原始流边界、以及 Android 客户端 `https://域名`（不带 `/api`）连接规则。
- **更新测试与文档**：扩充 [tests/media-storage.test.mjs](file:///home/wwwroot/piccove/tests/media-storage.test.mjs)，同步微调 [README.md](file:///home/wwwroot/piccove/README.md) 对应指引说明。

---

## 二、安全、状态与交互强制不变量

1. **绝不在 URL、日志或浏览器持久化存储中暴露敏感凭据**：
   - 严禁把 `client_secret`、`refresh_token`、API Key、TOTP 密钥或上传 Token 明文写入 `localStorage` / `sessionStorage` 或拼接到 URL 查询串中；
   - `oauth::callback` 错误回跳查询参数 `oauth_error` 仅限后端硬编码的 6 个固定英文短码，**严禁将 Google / Microsoft 返回的 `error_description` 或响应原文直接拼入重定向 URL**。
2. **绝不削弱既有鉴权与 CSRF / Cookie 防线**：
   - `piccove_session` 的 `SameSite=Strict`、`HttpOnly`、写请求 `Origin` 校验、管理员权限校验与一次性 `state` + PKCE S256 校验必须 100% 保持原样。
3. **打开教程绝不破坏正在填写的表单状态**：
   - 从 `StorageConfigDialog` 内打开教程弹窗时，底层 `StorageConfigDialog` 必须保持挂载状态（禁止用互斥三元表达式卸载重挂表单导致未受控 `<Input name="...">` 或已导入的密钥被清空），关闭教程后键盘焦点自然回到触发按钮。
4. **所有可复制配置必须同时渲染可见可选文本**：
   - 无论是 `oauth_redirect_uri`、PicGo 配置、ShareX `.sxcu` 还是 `curl` / 宿主机命令，界面上必须渲染可见的 `<code>` / `<pre>` 文本，确保在非 HTTPS 调试或严格浏览器策略拦截 `navigator.clipboard` 时用户可直接选中复制。
5. **诚实陈述功能边界，绝不虚假承诺**：
   - 明确区分「照片 EXIF 脱敏（清除 GPS 且不可逆）」与「视频原字节流式存储（不改写视频容器元数据）」；
   - 明确说明开启 AI 审核/智能分类与在线逆地理编码会将图片或经纬度发送给管理员所选的上游服务商；
   - 明确说明 S3「公开 CDN 跳转」仅适用于公开外链场景，家庭私有相册切勿将源存储桶设为公开可读。

---

## 三、AGY 指挥监督 Codex 的 8 条「反过度防御」铁律

每次向 Codex（严格沿用 `/root/.codex/config.toml` 全局默认配置，**严禁传入 `-m`、`--model`、`-c` 或 `--ignore-user-config`**）下发编码任务时，AGY 强制执行以下监督闭环：

1. **严守单一事实源**：
   - 后端 OAuth 回调地址只允许由 `oauth::redirect_uri` 一处生成；前端存储名称、分类、预设默认值只允许读取 `STORAGE_TYPES` 与 `storageTemplate`，复制逻辑统一复用 `copyTextToClipboard`，禁止各组件私自复制一套剪贴板或路径拼装函数。
2. **严禁静默吞错与猜测兜底**：
   - 禁止编写 `catch {}` 静默吞掉 Google JSON 解析错误或剪贴板失败；禁止在 `oauth_redirect_uri` 尚未加载或读取失败时用 `window.location.origin` 伪造一个看似可复制的回调地址误导用户。
3. **严禁堆叠破坏合法输入的格式校验**：
   - 禁止对 Google / Microsoft `Client ID`、`Client Secret`、S3 AccessKey、高德/腾讯 Key、OpenAI API Key 编写死板的长度或前缀正则阻断提交（如 Azure `Secret ID` UUID 检测**仅限展示黄色温和提醒文字**，绝不可 `disabled` 提交按钮或抛错拦截）。
4. **严禁引入第三方重型库或数据库膨胀**：
   - `admin/package.json` 与 `apps/api/Cargo.toml` **零新增外部依赖**；`apps/api/migrations/` **零新增 SQL 迁移**（不建什么“教程阅读进度表”）。
5. **严禁自动弹窗打扰与隐式副作用**：
   - 所有向导与说明弹窗仅在用户主动点击按钮（或点击 OAuth 错误横幅中的排错按钮）时打开，严禁进入页面自动强弹遮罩；打开任何教程严禁自动发起网盘探测写文件或调用付费外部 API。
6. **严守前端按需分包（Code Splitting）边界**：
   - `storage-setup-guide.tsx`、`admin-config-guides.tsx`、`upload-token-guide.tsx` 必须通过 `React.lazy` 按需加载，严禁静态 `import` 进 `admin/src/lib/api.ts` 或首屏主入口。
7. **保护当前服务器现网运行环境**：
   - 所有后端与前端测试均在内存/临时目录隔离执行，严禁修改宿主机 `/opt/piccove` 现网服务或真实云盘数据。
8. **逐波人工复审 Diff 与独立验收**：
   - 每波 Codex 执行完毕后，AGY 亲自逐文件检查 `git status` 与 `git diff`，清理任何冗余包装层、死代码或临时文件，独立运行 `cargo fmt --check`、`cargo test --locked`、`npm --prefix admin run lint`、`npm --prefix admin run build` 与前端存储测试套件通过后再进入下一波。
