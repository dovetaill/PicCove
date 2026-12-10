# 04 — 实施手册与 AGY × Codex 协作监督规范

> **协作分工**：在您审阅拍板本方案集后，由 **Antigravity (AGY)** 担任总架构师与代码监工，按 `Phase 1 → Phase 5` 分阶段指挥 **Codex**（使用 `/root/.codex/config.toml` 全局默认配置 `gpt-6.2-astra` + `max` 推理强度）执行受控边界编码与交叉复审；每波代码落地后，AGY 亲自逐行审查 `git diff`、剔除一切过度防御代码，独立跑通全量门禁测试后再推进下一阶段。

---

## 一、全仓文件级增删改清单

### 1. 部署模板与安装引导器（`deploy/` & `scripts/`）
- **修改 [deploy/compose.yml](file:///home/wwwroot/piccove/deploy/compose.yml)**：
  - `api.volumes` 将 `- images:/data` 升级为 `- ${PICCOVE_DATA_DIR:-images}:/data`；
  - `api.environment` 增加 `PICCOVE_HOST_DATA_DIR: ${PICCOVE_DATA_DIR:-}`（仅用于管理员界面展示宿主机物理落点，不参与容器内文件读写寻址）。
- **修改 [deploy/nginx.conf](file:///home/wwwroot/piccove/deploy/nginx.conf)**：
  - 在 `location /`（SPA 回退）之前，新增受控非保留前缀媒体转发规则（排除 `api|app|assets|i|s` 等保留路径），将 `/thumb/thunm_90246.jpg` 等历史兼容路径无缓冲内部转发至 `http://piccove_api/i/$1`，缺图由 API 原样返回 `404`。
- **修改 [scripts/install-server.sh](file:///home/wwwroot/piccove/scripts/install-server.sh)**：
  - 更新 `--help` 说明，补充 `--data-dir <宿主机目录>` 与 `--restore <备份包.tar或目录>` 用法；
  - 确保 `--restore` 参数值以原路径直接透传给 `piccovectl`，**绝不将 `--restore` 大文件拷贝进 `/tmp` 引导临时目录 `$work`**。

### 2. 数据库增量迁移与 API 核心（`apps/api/`）
- **新增 `apps/api/migrations/0018_legacy_image_keys.sql`**：
  - `images` 表新增可空列 `legacy_key TEXT`（带禁止前导 `/`、`..`、`//` 与保留根前缀的 `CHECK` 约束）及部分唯一索引 `images_legacy_key_active_idx`（`WHERE legacy_key IS NOT NULL AND deleted_at IS NULL`）。
- **修改 [apps/api/src/lib.rs](file:///home/wwwroot/piccove/apps/api/src/lib.rs) & [apps/api/src/account.rs](file:///home/wwwroot/piccove/apps/api/src/account.rs)**：
  - 导出单一事实源的 `validate_legacy_key(key: &str) -> Result<&str, &'static str>` 共享校验函数（供 API 入库、路由匹配与 `piccovectl import` 共用，禁止前后端/CLI 各写一套正则）。
- **修改 [apps/api/src/main.rs](file:///home/wwwroot/piccove/apps/api/src/main.rs)**：
  - `ImageRow` 与 `image_dto` 增加 `legacy_key: Option<String>` 及派生的 `legacy_url: Option<String>`；
  - `validate_image_hashed()` 增加 `defer_thumbnail: bool`（批量受控导入为 `true` 时保留完整受限图像解码与尺寸/哈希提取，跳过同步 WebP 缩略图编码，交由首次访问 `thumbnails::serve` 按需生成）；
  - `store_image()` 与管理员受控上传/导入入口支持可选 `legacy_key`（非管理员传入 `legacy_key` 直接返回 `403`；同用户同 `legacy_key` 同 `content_hash` 幂等返回既有记录，不同内容或跨用户冲突返回 `409`）；
  - `linked_image()` 在 `image_id(key)` 未命中时回退查询 `legacy_key = $1 AND deleted_at IS NULL AND trashed_at IS NULL`，复用全部鉴权、`ETag`、`HEAD`、`Range` 与 CDN 跳转逻辑。
- **修改 [apps/api/src/storage/mod.rs](file:///home/wwwroot/piccove/apps/api/src/storage/mod.rs) & [apps/api/src/storage/local.rs](file:///home/wwwroot/piccove/apps/api/src/storage/local.rs) & [apps/api/src/file_jobs.rs](file:///home/wwwroot/piccove/apps/api/src/file_jobs.rs)**：
  - `storage::list()` 对基础本地存储返回 `host_path` 与 `backing_kind`（`host_bind` | `docker_volume`）；
  - 修复 `storage::redirect_image()`（第 1039 行）S3/R2 `public_cdn_redirect` 的路径段前缀边界匹配；
  - 升级 `Directory::scan()` 与 `file_jobs` 导入候选接口为支持大目录（10 万级文件）的稳定分页枚举与按前缀/整目录受控导入（支持可选 `legacy_prefix` 与延迟缩略图）。

### 3. Rust 原生运维 CLI `piccovectl`（`apps/api/src/ctl/`）
- **新增 `apps/api/src/ctl/storage_disk.rs`（或模块化合入 `ctl/operations.rs` 与 `ctl/setup.rs`）**：
  - 复用 `/proc/self/mountinfo` 解析独立挂载数据盘与可用容量；
  - 统一实现 `--data-dir` 规范化、安全边界校验（严禁触碰兄弟目录如 `/data/novel_hub`）、`10001:10001`（`0750`）专属目录创建；
  - 实现 `piccovectl config --data-dir <目录>` 在线热切盘（`.piccove-storage-pending.json` 跨 `.env` 与 PostgreSQL `storage_locations.identity` 成对切换、容器 `Mounts` 核验与失败回滚）。
- **新增 `apps/api/src/ctl/import.rs`**：
  - 实现 `piccovectl import <宿主机目录> --user <用户名> [--album <相册名>] [--prefix <前缀>] [--public] [--quota-gb <N>] [--jobs 1..4] [--report <路径>]`；
  - 包含写前空间与用户配额预检/扩容、短时受控会话自动签发与 `Drop` 自动吊销、Keep-Alive 有界并发流式入库、幂等跳过、坏图逐项隔离与 JSON 报告落盘。
- **修改 [apps/api/src/ctl/mod.rs](file:///home/wwwroot/piccove/apps/api/src/ctl/mod.rs)、[apps/api/src/ctl/restore.rs](file:///home/wwwroot/piccove/apps/api/src/ctl/restore.rs)、[apps/api/src/ctl/setup.rs](file:///home/wwwroot/piccove/apps/api/src/ctl/setup.rs)、[apps/api/src/ctl/https/archive.rs](file:///home/wwwroot/piccove/apps/api/src/ctl/https/archive.rs)、[apps/api/src/ctl/nginx.rs](file:///home/wwwroot/piccove/apps/api/src/ctl/nginx.rs)、[apps/api/src/ctl/terminal.rs](file:///home/wwwroot/piccove/apps/api/src/ctl/terminal.rs)**：
  - `backup`：配置数据盘时默认输出到 `<data_dir_parent>/backups/<project>/manual-...`；补齐 `cloudflare-dns.ini` 与可选 `models.tar.gz`；新增 `--output <file.tar>` 与 `--leave-stopped`；
  - `setup` & `restore`：抽取共享恢复核心，支持 `setup --restore <file.tar|dir>` 在全新裸机直接流式解包至目标数据盘暂存区、多盘自动映射、`dev:ino` 重绑与 Cloudflare DNS-01 证书自动恢复；
  - `nginx.rs` & `update`：受管宿主机 Nginx 站点补充历史媒体无缓冲规则，并在 `update` 时自动刷新本实例拥有的受管站点；
  - `terminal.rs`：中文交互菜单补充数据盘位置配置与服务端目录快速导入入口。

### 4. Web 管理前后台、测试与文档（`admin/` & `tests/` & `docs/`）
- **修改 [storage-location-card.tsx](file:///home/wwwroot/piccove/admin/src/features/admin/storage-location-card.tsx)、[settings-page.tsx](file:///home/wwwroot/piccove/admin/src/features/admin/settings-page.tsx)、[links-dialog.tsx](file:///home/wwwroot/piccove/admin/src/features/gallery/links-dialog.tsx)、[api.ts](file:///home/wwwroot/piccove/admin/src/lib/api.ts)**：
  - 存储位置卡片展示宿主机物理路径与 Docker 卷状态提示；
  - 批量导入面板支持大目录分页浏览、整目录导入与可选原路径前缀；
  - 图片链接弹窗在存在 `legacy_url` 时支持一键复制原路径外链。
- **补充测试与文档**：
  - 在 `apps/api/src/ctl/` 单测、[apps/api/src/task/http/](file:///home/wwwroot/piccove/apps/api/src/task/http/mod.rs)、[apps/api/src/task/smoke.rs](file:///home/wwwroot/piccove/apps/api/src/task/smoke.rs) 与 `tests/*.mjs` 覆盖挂载盘切换、`legacy_key` 全生命周期（含回收站/缺图 `404`/R2 跳转）、38 字节坏图隔离导入与单 `.tar` 恢复；
  - 同步更新 [README.md](file:///home/wwwroot/piccove/README.md)、[DEPLOY.md](file:///home/wwwroot/piccove/docs/DEPLOY.md)、[OPERATIONS.md](file:///home/wwwroot/piccove/docs/OPERATIONS.md)、[BACKUP.md](file:///home/wwwroot/piccove/docs/BACKUP.md)。

---

## 二、8 条强制安全与数据不变量

1. **兄弟业务目录绝对零触碰不变量**：
   - 无论在 `--data-dir` 初始化、在线热切盘、`restore` 还是 `uninstall --purge` 中，**严禁修改挂载点根目录（如 `/data`）或任何非 PicCove 创建的兄弟目录（如 `/data/novel_hub`）的权限、属主或文件**；`--data-dir /data` 必须收敛到专属子目录 `/data/piccove/storage`。
2. **掉盘防误写不变量**：
   - 容器启动必须继续强制比对容器内 `/data/uploads` 的 `dev:ino` 与数据库 `storage_locations.identity`；宿主机数据盘掉线未挂载时，API 必须拒绝启动，绝不向 25G 系统盘静默写入任何文件。
3. **跨文件与数据库成对回滚不变量**：
   - `config --data-dir` 切换期间必须通过 `.piccove-storage-pending.json` 同步记录旧 `.env` 挂载源与旧数据库 `identity`；开放写入前失败必须成对回滚两者，绝不留下“`.env` 已回滚但数据库 `identity` 已改写”的死锁状态。
4. **单一业务写入者不变量**：
   - 在线运行期间，`piccove-api` 进程是唯一持有 `/data/uploads/.piccove.lock` 并执行 `store_image` 写库落盘的写入者；`piccovectl import` 严禁绕过 API 直接并发写图片目录或争抢文件锁。
5. **原路径 `404` 纯净不变量**：
   - 任何未命中的 `/thumb/*`（及受控兼容媒体路径）请求必须返回真实 HTTP `404`，**严禁回退返回 HTTP `200` 的前端 `index.html`**，防止污染浏览器与 CDN 缓存。
6. **回收站别名占坑保护不变量**：
   - 带 `legacy_key` 的图片移入回收站后对外立即返回 `404`，但在彻底物理销毁（`deleted_at IS NOT NULL`）前继续占有该 `legacy_key`，确保从回收站恢复时原外链 100% 无冲突复活。
7. **444MiB `/tmp` 内存盘保护不变量**：
   - `install-server.sh` 与 `piccovectl` 处理 `--restore` 迁移包或 `backup --output` 大归档时，**严禁在 `/tmp`（`TMPDIR`）中复制或解包数据归档**，所有数据级暂存必须直接落在已校验容量的目标数据盘上。
8. **坏图不吞错、不连坐不变量**：
   - 批量导入遇到截断损坏文件（如 38 字节 `thunm_1579.jpg`）或同名异内容冲突时，不得静默忽略，也不得回滚整批其他合法图片，必须在终端汇总与对账报告中精确列出每一条失败原因。

---

## 三、AGY 指挥监督 Codex 的 10 条「反过度防御」铁律

1. **强制使用全局默认配置**：调用 `/root/.local/bin/codex`（自动读取 `/root/.codex/config.toml` 的 `gpt-6.2-astra` 与 `max` 推理强度），**严禁传入 `-m`、`--model`、`-c` 或 `--ignore-user-config`**。
2. **禁止新增多余服务或平行表**：保持 `postgres + api + web` 三容器架构不变；原路径兼容仅在 `images` 表加单列 `legacy_key`，禁止新建 `image_aliases` 表或独立网关容器。
3. **单一校验事实源**：`legacy_key` 路径格式规则只在 `piccove_api` 库层定义一次，API、数据库约束与 `piccovectl` 严格对齐，禁止各处手写语义不一致的白名单。
4. **禁止双倍磁盘拷贝**：`piccovectl import` 直接从宿主机源目录流式读取推送，禁止先把 `/root/thumb` 整份复制到 `/data` 临时收件箱再二次复制入库。
5. **禁止静默吞错与投机降级**：严禁写 `let _ = ...`、`.unwrap_or_default()` 掩盖 IO/SQL/解码错误；空间不足、配额不足、挂载身份不符必须直接返回明确可操作的中文错误。
6. **禁止自动分区格式化或覆写用户自定义文件**：只消费已挂载文件系统；禁止覆写用户手工维护的 `compose.override.yml` 或管理员已自定义的 `storage_locations.name`。
7. **禁止向非管理员暴露 `legacy_key` 写入权限**：普通用户与普通上传 Token 不可指定 `legacy_key`，防止多用户环境下恶意抢注路径。
8. **严控 1C / 929MiB 内存边界**：导入与备份/恢复全程使用流式读写与有界并发（`128 KiB ~ 256 KiB` 块缓冲），禁止把整包 tar 或上万张图片字节积压在内存中。
9. **现网变更前先走完隔离全量验证**：在 Phase 1~4 本地隔离测试全部绿灯并通过 AGY 代码复审前，绝不触碰 `203.0.113.64` 现网实例。
10. **AGY 亲自逐行审 Diff + 清理残留 + 独立复跑验收**：Codex 编码结束后，AGY 绝不直接转发其自评结论，必须亲自核查 `git status` / `git diff`、清理临时目录，并独立执行下方全部门禁命令：
    - `cargo fmt --manifest-path /home/wwwroot/piccove/apps/api/Cargo.toml --check`
    - `cargo test --manifest-path /home/wwwroot/piccove/apps/api/Cargo.toml --locked`
    - `npm --prefix /home/wwwroot/piccove/admin run lint && npm --prefix /home/wwwroot/piccove/admin run build`
    - `node --test /home/wwwroot/piccove/tests/*.mjs`

---

## 四、附：改造完成后「日后整站一键无损搬家到新服务器」极简 SOP 速查

未来您想把这台机器上的全部数据（Docker 数据库、所有账号/密码/令牌、挂载盘上的 22,266+ 张静态图片与 `/thumb/*` 外链、以及 Cloudflare HTTPS 证书）搬到任何新机器时，**全程只需 3 步**：

### 第 1 步：在旧服务器一键打包单文件迁移包
```sh
# 若准备彻底停用旧机、确保最后半秒零新写入，可额外加 --leave-stopped
sudo piccovectl backup --output /data/piccove/backups/piccove-migrate.tar
```
*(自动将数据库、全部原图、主密钥、`.env`、受管 HTTPS 证书及 Cloudflare DNS 凭据封装进单个 `0600` `.tar` 包，含完整 `SHA256SUMS`)*

### 第 2 步：把这 1 个 `.tar` 文件传到新服务器的数据盘
```sh
scp -P <新机SSH端口> /data/piccove/backups/piccove-migrate.tar root@<新服务器IP>:/data/
```

### 第 3 步：在全新裸机执行一条命令，自动装 Docker + 绑数据盘 + 无损恢复上线！
```sh
# 场景 A：保持原域名 img.example.com 无损接管（连 Cloudflare Token 和证书都自动恢复！）
curl -fsSL https://raw.githubusercontent.com/dovetaill/PicCove/main/scripts/install-server.sh \
  | sudo sh -s -- --non-interactive \
  --restore /data/piccove-migrate.tar \
  --data-dir /data/piccove/storage \
  --install-docker

# 场景 B：搬家同时更换为新域名（自动重签新域名证书！）
curl -fsSL https://raw.githubusercontent.com/dovetaill/PicCove/main/scripts/install-server.sh \
  | sudo sh -s -- --non-interactive \
  --restore /data/piccove-migrate.tar \
  --data-dir /data/piccove/storage \
  --domain img.new-domain.com \
  --cloudflare-token <新域名的Cloudflare_Token> \
  --install-docker
```
跑完最后输出 `本机 API、网页及 JS/CSS 完整传输检查通过`，把域名 DNS 指向新服务器 IP 即可实现 **100% 零损无缝切换**！
