# 04 — 实施手册与 AGY × Codex 协作监督规范

> **协作定位**：待您审阅确认本文档集后，由 **Antigravity (AGY)** 担任总架构师与代码质量监工，按 `Wave 1 ~ Wave 4` 将边界清晰的子任务下发给 **Codex（严格使用 `/root/.codex/config.toml` 全局默认配置）** 编码，每一波由 AGY 亲自逐行复审 `git diff`、剔除任何过度防御代码，并在隔离环境独立跑通静态编译与回归测试。

---

## 一、文件级增改与删除清单

### 1. Rust 服务端、运维 CLI 与构建工具（`apps/api/`）
- **修改 [apps/api/Cargo.toml](file:///home/wwwroot/piccove/apps/api/Cargo.toml)**：
  - 新增纯 Rust ACME 轻量依赖 `instant-acme` 与 `rcgen`（复用既有 `rustls` / vendored `openssl`、`reqwest`、`argon2`、`tar`、`flate2`、`tempfile`、`libc`、`signal-hook`），严守 `musl` 纯静态编译零宿主动态库铁律；
  - 声明 `[[bin]] name = "piccove-api"`、`[[bin]] name = "piccovectl"`、`[[bin]] name = "xtask"`。
- **扩展 [apps/api/src/account.rs](file:///home/wwwroot/piccove/apps/api/src/account.rs)**：
  - 下沉 `validate_password`（12–128 字节）、`validate_credentials`、`hash_account_password`、`verify_account_password`、`generate_random_password`；
  - 新增 `Arch` 枚举（`x86_64` / `aarch64` 到 musl target triple 与发行附件名单一映射）与 `resolve_master_key_path` 共享函数。
- **修改 [apps/api/src/main.rs](file:///home/wwwroot/piccove/apps/api/src/main.rs) & [apps/api/src/storage/crypto.rs](file:///home/wwwroot/piccove/apps/api/src/storage/crypto.rs)**：
  - 改为调用 `account.rs` 中的密码校验/哈希与主密钥路径函数，删除重复定义（保留 `shares.rs` 独立的 4–32 位提取码规则不变）。
- **重构扩展 `apps/api/src/ctl/` 模块群**：
  - `ctl/mod.rs`：命令行解析扩展（`setup`、`access`、`config`、`doctor`、`uninstall`、`user`、`--domain`、`--package`、`--install-docker`、`--version`）、非 root 自动 `sudo --` 提权、免写锁只读分派、`.env` 保序定点更新与引导密码自动擦除、四阶段原子 `restore`；
  - `ctl/terminal.rs`：支持从 `/dev/tty` 打开交互终端、无回显密码读取 `read_secret`、动态派生长度的分组中文运维菜单与交互式单选/文本输入组件；
  - `ctl/users.rs`（新增）：实现 `user list | passwd | create | enable | disable | reset-auth`，封装零 `argv` 泄露的 `postgres_script` 标准输入事务管道与 `sql_text_literal` 单一转义函数；
  - `ctl/setup.rs`（新增）：交互式 `setup` 向导、中断续装检测、保留数据重装、Docker Engine / Compose / Buildx 官方源可选安装与外部反代配置片段生成；
  - `ctl/acme.rs` & `ctl/https.rs`（新增）：纯 Rust ACME（HTTP-01 / Cloudflare DNS-01）、宿主机 Nginx 站点目录解析与冲突守卫、PicCove 大视频零缓冲反代配置渲染、TLS SNI 生效证书校验及 `cert-renew` 续期调度；
  - `ctl/service.rs` & `ctl/web.rs`：新增证书续期 systemd timer / OpenRC 周期服务注册，补齐升级后空闲 `piccove-web-manager` 守护进程的平滑重启交接。
- **新增 `apps/api/src/bin/xtask.rs` & `apps/api/src/task/{mod.rs, version.rs, build.rs, publish.rs, smoke.rs, cli_tests.rs, http_suites.rs}`**：
  - 纯 Rust 完整接管版本同步、双架构打包、GitHub Release 草稿校验发布、Compose 隔离冒烟、PTY 终端交互回归与 HTTP 契约回归。

### 2. 引导脚本、CI/Release 工作流与文档（`scripts/`、`.github/`、`docs/`）
- **重写 [scripts/install-server.sh](file:///home/wwwroot/piccove/scripts/install-server.sh)**：对齐 `vless-chain` 薄 POSIX `sh` 引导（零参数默认 `setup`、`/dev/tty` 重绑、`x86_64/aarch64` 识别、`/tmp` 与 `/var/tmp` 空间预检回退、`--package` 本地/HTTPS 归档支持）。
- **更新 [piccove.sh](file:///home/wwwroot/piccove/piccove.sh)**：源码子命令改为隔离构建并调用 Rust `xtask`，彻底移除 `python3` 调用。
- **更新 [.github/workflows/ci.yml](file:///home/wwwroot/piccove/.github/workflows/ci.yml) & [.github/workflows/release.yml](file:///home/wwwroot/piccove/.github/workflows/release.yml)**：切换为 `xtask` 驱动 + `ubuntu-24.04` (`x86_64`) / `ubuntu-24.04-arm` (`aarch64`) 双架构构建冒烟与 `publish` 汇总发布。
- **删除遗留 Python 脚本（Wave 4 验收替换完成后移除）**：
  - 删除 `scripts/release.py`、`scripts/publish.py`、`scripts/smoke.py`；
  - 删除 `tests/test_bootstrap.py`、`tests/test_release.py`、`tests/test_smoke.py`、`tests/cli_menu.py`、`tests/api_smoke.py` 及已迁入 `xtask` 的 `tests/*_http.py`。
- **更新文档**：[README.md](file:///home/wwwroot/piccove/README.md)、[docs/OPERATIONS.md](file:///home/wwwroot/piccove/docs/OPERATIONS.md)、[docs/DEPLOY.md](file:///home/wwwroot/piccove/docs/DEPLOY.md)、[docs/BACKUP.md](file:///home/wwwroot/piccove/docs/BACKUP.md)。

---

## 二、安全、事务与运维强制不变量

1. **密码与凭据零命令行参数暴露**：
   - `piccovectl` 严禁接收 `--password <明文>` 或在 `psql -c` / `-v` 参数中传递密码哈希与 Token；交互输入一律走 `/dev/tty` 关闭 `ECHO`，非交互一律走 `stdin` 或私有 `0600` 文件。
2. **账号变更事务原子性与大小写一致性**：
   - 所有 `user` 子命令统一按 `LOWER(username) = LOWER(...)` 定位唯一用户并加 `FOR UPDATE` 行锁；改密、禁用与重置认证必须同事务递增 `security_version` 并清理对应 `sessions`（解锁操作同步清除 `login:fail:<lower_username>` 与 `security:<uuid>`）。
3. **宿主机 Nginx 与证书绝不越界**：
   - `piccovectl` 仅允许创建、更新或删除首行带有 `# piccove managed https site v1` 本实例归属标记的配置文件；遇到同域名其他站点或非 Nginx 占用 80/443 时必须立即报错中止并保留原状。
   - 受管 Nginx 配置必须保持 `client_max_body_size 0` 与 `/api/` `proxy_request_buffering off`、`/i/` `/s/` `proxy_buffering off`，确保大视频流式上传与 `206 Range` 播放零退化。
4. **`restore` 先验后切、可逆回退**：
   - 严禁在候选数据库 `pg_restore` 成功且同卷暂存目录完整解包校验通过前，删除或覆盖现网 `piccove` 数据库与 `/data/uploads` 原图目录。
5. **只读诊断永不阻塞**：
   - `status`、`logs`、`health`、`access`、`doctor`、`user list` 严禁获取 `.piccove-ops.lock` 排他锁，确保升级、备份或迁移执行期间随时可从另一终端观测进度与日志。

---

## 三、AGY 指挥监督 Codex 的 7 条「反过度防御」铁律

每次向 Codex（严格沿用 `/root/.codex/config.toml` 全局默认配置，**严禁传入 `-m`、`--model`、`-c` 或 `--ignore-user-config`**）下发编码任务时，AGY 强制执行以下监督闭环：

1. **严守单一事实源，禁止复制粘贴逻辑**：
   - 密码长度校验与 Argon2 哈希、版本号解析、架构 target 映射、`.env` 键值解析、`master.key` 路径推导只允许存在唯一共享实现，若 Codex 在 `ctl` 或 `xtask` 中另写一套副本，AGY 复审直接退回删改。
2. **严禁静默吞错与模糊兜底**：
   - 禁止编写 `let _ = ...` 吞掉文件同步、服务重载、数据库清理或证书读取错误；如 `gh release view` 或证书有效期检查必须精确区分“资源不存在（404 / NotFound）”与“权限/网络/损坏错误”，严禁把一切失败混为一谈。
3. **严禁堆叠破坏合法运维的无益限制**：
   - 允许管理员在 `piccovectl user passwd` 中重置包括自身管理员在内的任意账号密码；允许 `piccovectl config` 在模式 A 与模式 B 之间自由切换；允许跨版本（如 `v0.6` → `v0.8`）与跨架构（`x86_64` → `aarch64`）执行 `restore`。
4. **严禁过度工程化与抽象膨胀**：
   - 禁止把 PostgreSQL 改成宿主机裸装，禁止拆出多余 Workspace Crate，禁止引入重量级 TUI 框架（如 `ratatui`/`crossterm`）替代已验证轻量可靠的 `ctl/terminal.rs`（仅不到 200 行 `termios` 原生实现）。
5. **严守静态 `musl` 单二进制纯洁性**：
   - 每波编译必跑 `cargo build --locked --release --target x86_64-unknown-linux-musl`（及 `aarch64-unknown-linux-musl`），确认 `piccove-api` 与 `piccovectl` 零动态链接依赖，且发行包 `tar.gz` 内绝不混入 `xtask` 或测试产物。
6. **保护当前服务器现网 `/opt/piccove` 实例**：
   - 所有安装、升级、卸载与恢复测试**一律在独立临时目录、随机高端口与独立 Compose 项目名下隔离执行**，严禁触碰当前宿主机正在运行的 `/opt/piccove` 生产实例与系统 Nginx 生产站点！
7. **逐波清理残留与独立验收**：
   - 每波 Codex 完成后，AGY 亲自审查 `git status` 与完整 `git diff`，清理 `/tmp` / `/var/tmp` 构建缓存、测试容器与临时卷，独立复跑 `cargo fmt --check`、`cargo test --locked`、前端构建单测及隔离冒烟测试后再推进下一波。

---

## 四、附：跨服务器部署与整站搬家标准操作手册（SOP 预览）

待方案实施并发布新版 Release 后，您将拥有以下极简标准操作流：

### 1. 在任意新服务器上全新一键部署
```sh
# 交互式向导（自动检测环境、可选装 Docker、可选自动签发 HTTPS 证书、自动输出访问信息）
curl -fsSL https://raw.githubusercontent.com/dovetaill/PicCove/main/scripts/install-server.sh | sudo sh
```

### 2. 将当前服务器整站无损搬家到另一台新服务器
```sh
# 第一步：在旧服务器上暂停前台新写入并生成完整一致性备份
sudo piccovectl backup --backup /var/backups/piccove/migrate-out
sudo piccovectl stop

# 第二步：将备份目录完整传输至新服务器（保留 0600 私有权限）
rsync -azP /var/backups/piccove/migrate-out/ root@新服务器IP:/var/backups/piccove/migrate-in/

# 第三步：在新服务器上一键安装 PicCove（若换新域名直接输入新域名，若同域名先选模式 B 或切好 DNS 选模式 A）
curl -fsSL https://raw.githubusercontent.com/dovetaill/PicCove/main/scripts/install-server.sh | sudo sh

# 第四步：一键原子恢复数据库、原图卷与远端存储加密主密钥
sudo piccovectl restore --backup /var/backups/piccove/migrate-in

# 第五步：自检确认全绿
sudo piccovectl doctor
```

### 3. 日常运维与改密码速查
```sh
piccovectl                          # 打开中文交互菜单
piccovectl update                   # 一键升级到最新正式版
piccovectl restart                  # 重启并自动健康检查
piccovectl user list                # 查看所有用户列表
piccovectl user passwd admin        # 修改/重置 admin 密码（同时解除登录锁定并踢出旧会话）
piccovectl user reset-auth admin    # 重置 TOTP 二步验证或换域名后失效的 Passkey
```
