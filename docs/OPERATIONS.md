# GitHub Release 安装、升级与 Rust 运维

服务器使用编译好的 `piccovectl`；无需 Python、Rust 或 Node.js。引导器支持 Linux x86_64 和 aarch64，需要对应架构的发行包。联网下载使用 curl，解包使用 tar，校验使用 sha256sum 或 shasum。网页继续由现有 Docker Compose 部署，不增加安卓或桌面发行任务。

## 首次安装

```sh
curl -fsSL https://raw.githubusercontent.com/dovetaill/PicCove/main/scripts/install-server.sh | sudo sh
```

默认安装到 `/opt/piccove`，本机监听 `127.0.0.1:18081`，Compose 项目名 `piccove-tu`。安装后创建 `/usr/local/bin/piccovectl` 链接。新建管理员默认名为 `admin`。请保存安装终端显示的一次性初始密码，向导随后清空 `.env`（0600）中的引导密码。登录后可修改用户名、密码，设置二步验证和 Passkey。

`--origin` 填写实际访问地址，省略路径和末尾斜杠。本地试用可用 `http://127.0.0.1:18081`。域名、HTTPS、宿主机反向代理与 AI 网关配置见[部署指南](DEPLOY.md)。

自定义实例可指定 `--directory /绝对路径 --project 独立项目名 --port 独立端口`。宿主机挂载有独立数据盘（如 `/data`）时，交互式 `setup` 会自动探测并询问是否将图片与媒体存放于 `/data/piccove/storage`，自动化安装可直接加 `--data-dir /data/piccove/storage`（程序与配置仍保留在 `/opt/piccove`）；已运行实例后续也可执行 `sudo piccovectl config --data-dir /data/piccove/storage` 在线无损迁移默认存储（自动拷盘、校验文件数与字节数、重绑 `dev:ino` 目录身份并支持失败回滚）。全新裸机搬家支持直接传入 `--restore <备份包.tar或目录>` 一条命令完成安装与整站无损恢复。自定义目录使用 `/安装目录/bin/piccovectl`（自动识别安装目录），或在该目录执行 `sh piccove.sh`。`setup` 自动识别已装实例、中断安装和卸载时保留的数据。自动化安装使用 `--non-interactive`，缺少 Docker 组件时可加 `--install-docker` 授权通过系统软件源安装。

`--domain 域名` 启用宿主机受管 HTTPS。HTTP-01 需要域名直连本机并开放公网 80（未开启 CDN 代理）；开启 Cloudflare CDN（小黄云）或未开放 80 时推荐使用 Cloudflare DNS-01，交互向导支持明文回显直接粘贴 API Token 并自动生成 `0600` 受管凭据文件（非交互可直接传 `--cloudflare-token <Token>`，也兼容 `--dns-cloudflare <凭据文件>`，若传入普通文件会自动收敛权限）。Token 需要目标 Zone 的读取与 DNS 编辑权限。访问服务需开放 443。`piccovectl cert-renew` 手动执行与每 12 小时调度相同的检查，剩余 30 天以内时续期。`piccovectl access` 显示当前入口、验证方式、脱敏 Token 标识、证书和调度状态。

`--origin URL` 或 `--domain 域名 --external-proxy` 使用已有反代。已安装实例可随时执行 `sudo piccovectl https`（或菜单 `s. HTTPS 模式与 Cloudflare 密钥`）交互切换 HTTP-01 / Cloudflare DNS-01 及更换 API Token，也可直接执行 `sudo piccovectl https --cloudflare-token <新Token>`、`sudo piccovectl https --http01`、`sudo piccovectl config --domain 新域名` 或 `sudo piccovectl config --external-proxy --origin https://域名`，无需卸载重装。备份包含当前受管域名的证书历史与入口记录，迁移恢复时支持直接粘贴 Cloudflare API Token。

## 升级和日常管理

```sh
sudo piccovectl                         # 方向键选择、回车执行、数字快捷键；Ctrl+C 退出
sudo piccovectl status
sudo piccovectl access                  # 访问地址、验证方式和管理员
sudo piccovectl config                  # 站点、HTTPS 模式、数据盘目录与端口配置向导（支持 --data-dir 在线切盘）
sudo piccovectl import <源目录> --user <用户名> # 宿主机目录流式批量导入（支持 --prefix 保留原路径直链）
sudo piccovectl https                   # 切换 HTTP-01 / Cloudflare DNS-01 或更换 Cloudflare API Token
sudo piccovectl doctor                  # 容器、数据库、存储、管理服务与 HTTP
sudo piccovectl health                  # API、网页、JS/CSS 完整传输
sudo piccovectl logs -f --service api   # 支持 -f 跟随、-n 行数及 --service api|web|postgres|manager
sudo piccovectl restart
sudo piccovectl stop
sudo piccovectl start
sudo piccovectl update
sudo piccovectl cert-renew              # 手动检查/续期受管 HTTPS 证书
sudo piccovectl backup --keep 7         # 手动备份并保留最近 7 份（或 --output 导出单文件 .tar 迁移包）
sudo piccovectl restore --backup <目录或.tar> # 从目录或单文件 .tar 迁移包原子恢复
sudo piccovectl uninstall               # 卸载（默认保留数据卷与独立数据盘；--purge 彻底销毁）
```

### 命令行用户与密码管理

无需进入数据库容器即可完成全部账号急救与日常用户管理（与后端共用同一套 `Argon2id` 参数与校验规则）：

```sh
sudo piccovectl user list                                   # 列出用户、角色、状态、配额、TOTP 与 Passkey 数量
sudo piccovectl user passwd <用户名> [--generate]           # 无回显交互改密或随机生成 24 位强密码，自动吊销旧会话并清理限流
sudo piccovectl user create <用户名> [--admin] [--quota-gb 10] [--generate]
sudo piccovectl user enable <用户名>                        # 启用普通用户
sudo piccovectl user disable <用户名>                       # 禁用普通用户（拒绝禁用最后一个有效管理员）
sudo piccovectl user reset-auth <用户名> [--totp|--passkeys|--all]  # 重置二步验证或换域名后失效的 Passkey（兼容旧命令 reset-2fa）
sudo piccovectl user token-list <用户名>                    # 列出该账号名下 API 令牌前缀、权限范围、到期与最近使用时间
sudo piccovectl user token-create <用户名> --name <名称> [--preset spiderflow|upload] [--private] [--expires-days 90]
sudo piccovectl user token-revoke <用户名> (--id <令牌UUID>|--all)
```

发生数据恢复需求时，确认目标实例后执行 `sudo piccovectl restore --backup <目录>`。

直接运行停止、备份、恢复和升级命令默认免确认，在菜单内执行时需要确认。卸载默认保留数据库和原图卷，交互选择后输入 `UNINSTALL` 或 `PURGE`。非交互销毁使用 `uninstall --purge --yes`。安装目录从运维程序实际位置自动识别，无法识别时使用 `/opt/piccove`，通常无需指定目录。

`update`（别名 `upgrade`）默认下载最新稳定 GitHub Release；可用 `--version X.Y.Z` 固定版本，也可直接通过引导脚本升级：

```sh
curl -fsSL https://raw.githubusercontent.com/dovetaill/PicCove/main/scripts/install-server.sh | sudo sh -s -- update
```

升级在旧服务运行时下载、校验并预构建候选镜像。这一阶段零停机，预构建失败可修复后重试。镜像就绪后才切换 API 与网页，容器重建和数据库迁移期间可能短暂中断。升级保留 `.env`、数据库和原图卷；如需升级前备份，请提前执行备份命令。健康与资源检查通过后再清理废弃程序及本次替换后无引用的旧镜像。

仍有其他容器或标签引用的镜像会保留并提示，未知或用户自行修改过的文件不会被误删。

无需联网下载时，可提供可信本地包和同目录的 `SHA256SUMS`：

```sh
sudo piccovectl update --archive /path/to/piccove-vX.Y.Z-linux-x86_64.tar.gz
```

SHA-256 用于验证传输与内容一致性，来源信任仍依赖 GitHub 仓库及 HTTPS。程序拒绝降级、同版本不同提交、符号链接／穿越归档、非程序路径和非本安装拥有的 Compose 项目。运维锁避免同一安装同时运行变更；不要同时手工操作 Compose。

## 手动备份与失败处理

```sh
sudo piccovectl backup --backup /var/backups/piccove/本次新目录
```

备份在同一维护窗口保存数据库、原图、配置与版本信息，随后恢复原本运行的应用。`--backup` 可指定本次的新目录；定期运行 `piccovectl backup --keep 7` 可在成功后轮转该实例的备份。备份含凭据，请保留异机副本。恢复与多存储核对步骤见[备份恢复指南](BACKUP.md)。

若切换中断，保留 `.piccove-update-pending.json`。在宿主机检查日志和记录中的目标版本，修复失败原因，再用支持前向恢复的 CLI 执行 `piccovectl update --version X.Y.Z` 或指定已校验的本地归档，继续完成该目标版本的升级。旧 CLI 若被挂起记录阻塞，可通过上面的引导命令指定目标版本，调用新版 CLI 接管。保留记录和数据直至验收成功，避免直接删除记录或单独回退数据库、二进制。

首次安装中断后，排除错误并使用相同的安装目录再运行引导器或 `piccovectl setup`。向导复用数据库密码，完成容器健康检查和管理服务注册后清理中断记录。

## 开发者发版

安装器拒绝未提交工作区生成的包。正式 Release 必须来自干净提交。

```sh
./piccove.sh version
./piccove.sh version --set X.Y.Z
./piccove.sh build                     # 可加 --output 指定新的输出目录
./piccove.sh validate vX.Y.Z
# 验收并提交发行源码后执行
./piccove.sh release --yes
```

源码子命令通过 Cargo 调用 Rust `xtask`，默认打包输出为 `release-output/server/vX.Y.Z-linux-<arch>/`。安装目录中的 `piccove.sh` 提供服务器运维入口。

Actions 在 x86_64 和 aarch64 上分别构建并测试 API、Web 和 Rust CLI。公开附件为两份服务器压缩包、两份独立 CLI 和一份合并的 `SHA256SUMS`。每个压缩包内的 `release.json` 记录架构、提交和逐文件摘要。发版要求 main、干净工作区、版本一致和新 tag。

## Web 存储、版本与升级

后台「系统设置」可查看运行版本、检测最新稳定版本，修改站点联系地址 `contact_url`。安装时可用 `--contact mailto:admin@example.com` 提供初始联系入口。新上传的原图和外链使用 UTC 日期路径 `YYYY/MM/DD/UUID.扩展名`；旧 `/i/UUID` 链接继续有效，日期链接同样校验访问权限。

后台「存储位置」列出目录、图片数量、容量和可用空间。先登记目录，再设为默认；登记仅允许 `PICCOVE_STORAGE_ROOTS` 内已经存在、可写、无符号链接的目录，存储之间及存储与导入目录不能重叠。切换默认位置立即作用于新上传，每张图片保留自己的存储位置。不会自动创建所选目录、修改现有目录权限或属主。

Docker 内只能选择已经映射给 API 的目录。接入其他磁盘时，在安装目录的 `compose.override.yml` 中增加挂载，例如：

```yaml
services:
  api:
    environment:
      PICCOVE_STORAGE_ROOTS: /data/uploads:/storage
      PICCOVE_IMPORT_DIR: /imports
    volumes:
      - type: bind
        source: /mnt/pictures/piccove
        target: /storage/pictures
        bind:
          create_host_path: false
      - type: bind
        source: /mnt/incoming/piccove
        target: /imports
        read_only: true
        bind:
          create_host_path: false
```

由运维确认磁盘已挂载、目录存在，并核对实际 API 容器 UID/GID 与访问权限。应用 Compose 配置后，在 Web 登记 `/storage/pictures`。不需要 SFTP 导入时省略 `PICCOVE_IMPORT_DIR` 和 `/imports` 挂载。允许根目录使用冒号分隔，未设置时只允许 `UPLOAD_DIR`。升级保留独立的 `compose.override.yml`；备份和恢复均须覆盖所有仍有原图的存储。

Web 升级/重启通过宿主机 `piccovectl web-manager` 执行。API 只读挂载独立控制卷 `/run/piccove`，通过 Unix socket 提交固定的状态查询、升级、重启操作，不接收 shell、路径或任意命令。只有已登录管理员且 Origin 校验通过才能提交操作。管理进程从实际 API 容器读取 UID/GID，仅给新建 socket 配置对应组权限，不修改图片目录权限。

安装和升级默认注册宿主机管理服务，并启用开机启动。安装器根据运行中的服务管理器选择 systemd（例如 Debian、Ubuntu、CentOS、Rocky Linux）或 OpenRC（例如 Alpine Linux）。需使用 root，预先安装 Docker Engine、Compose 插件及 Buildx，并选择与宿主机匹配的 Linux x86_64 或 aarch64 musl 发行包。没有 systemd/OpenRC 的环境会在安装前报错，不会自行安装 init 系统。

默认 `/opt/piccove` 实例使用 `piccove-web-manager` 服务名；其他目录使用带目录哈希后缀的独立服务名，成功后由命令输出。安装器不会覆盖不一致的既有服务配置；遇到冲突需先核对实际安装目录及自定义配置。升级只启用/启动管理服务，不重启已运行进程，以免中断 Web 发起的升级。

旧安装可执行新版本 `piccovectl update` 补装管理服务（即使已经是相同版本也会检查并启用）。需要手动配置时，默认目录模板如下；自定义目录须正确转义启动路径，不能直接照抄：

```sh
# systemd：先确认目标文件不存在，不覆盖已有配置。
sudo cp /opt/piccove/deploy/piccove-web-manager.service /etc/systemd/system/piccove-web-manager.service
sudo systemctl daemon-reload
sudo systemctl enable --now piccove-web-manager.service

# OpenRC（Alpine）：先确认目标文件不存在。
sudo install -m 755 /opt/piccove/deploy/piccove-web-manager.openrc /etc/init.d/piccove-web-manager
sudo rc-update add piccove-web-manager default
sudo rc-service piccove-web-manager start
```

OpenRC 使用 `supervise-daemon`，启动失败后重试，日志经 `logger` 写入系统日志；systemd 使用 `Restart=on-failure`。这样 Docker 刚启动、API 容器尚未就绪时不会只尝试一次就永久退出。服务只等待管理员操作，不自动升级网站。

之后可完全在 Web 检测版本、确认「升级并重启」或单独重启。任务状态保存在安装目录 `.piccove-web-operation.json`，刷新页面后仍可查询；重复运行的管理进程和并发操作会被拒绝。没有管理服务时版本检查仍可使用，操作按钮禁用并说明原因。

升级复用原有下载、SHA256、发行清单、版本校验和 Compose 健康检查，不自动备份、不自动降级。升级或重启期间网页短暂不可用；升级失败可能停止 API/Web，此时 Web 无法显示最终错误，需在宿主机检查：

```sh
# systemd
sudo journalctl -u piccove-web-manager.service -n 100
# OpenRC：检查状态及系统日志中 piccove-web-manager 的记录
sudo rc-service piccove-web-manager status
sudo piccovectl status
```

按既有失败处理流程检查 `.piccove-update-pending.json`，不要绕过记录重新启动旧版。升级成功后刷新网页加载新前端。管理服务自身的协议或启动参数发生变化时，也需按对应发行说明更新 unit 并重启管理服务。


### 目录身份与挂载故障

登记时保存目录的设备号和 inode。上传、读取、删除、迁移及清理都会重新核对，目录被替换或挂载丢失时拒绝访问，避免向替代目录写入。文件操作逐级使用目录句柄并拒绝符号链接、跨设备子目录；这不是对宿主机 root 的隔离，宿主机管理员仍能直接修改文件。原图目录必须只交给受信任的运维和 API 写入，SFTP 用户只使用独立的导入目录。

首次启用本功能前，应挂载全部历史图片目录，启动会登记其身份。此后不会在重启时自动接受新身份；基础 `UPLOAD_DIR` 身份变化会在写入锁文件前阻止启动。运行中的目录异常会在后台显示错误，恢复原挂载后重试即可。不能通过重新登记或改权限来绕过目录身份不匹配。

### 迁移与旧副本清理

1. 登记目标存储，检查空间；后台选择源和目标并创建迁移任务。
2. 若源为默认存储，任务创建时将新上传切换到目标；迁移覆盖创建任务时源目录中的现有图片。
3. 按图复制，校验 SHA256 并同步文件后切换数据库位置；图片 ID、相对路径、外链和私有状态不变。目标已有相同内容可续作，内容不同则失败，绝不覆盖。
4. 任务和逐项结果保存在数据库；刷新页面不丢失，服务重启会恢复未完成项。失败项在修复磁盘、容量或冲突后点击重试。不要直接搬走源文件。
5. 迁移完成后可单独点击「清理旧副本」。每项再次校验当前目标和源文件身份，任一不符就保留源文件并记录失败；只删除任务记录的文件，不递归删除目录。原图删除也会清理迁移记录中的可核验副本。
6. 退役旧盘前，在「存储位置」确认它已不是默认目录，图片、待清理副本和相关未完成任务均已清空。移除该空存储的登记后，再按宿主机流程卸载磁盘。移除登记保留物理目录。

按单文件顺序流式执行迁移任务，协调配额、删除与存储切换。尚不提供运行中任务取消或自动删除迁移历史记录。

### SFTP 待导入目录

应用不启动 FTP/SFTP 服务，也不提供服务器文件编辑器。使用现有 SFTP 账号把文件上传到宿主机待导入目录，API 以只读方式挂载该目录。配置目录时需核对双方实际 UID/GID 和读取权限，不得为方便而递归修改磁盘权限。

传输时使用 `.part` 后缀或隐藏临时文件，传输完成后原子改名为 `.jpg`、`.jpeg`、`.png`、`.webp`、`.gif`。后台点击扫描，选择用户、相册和公开状态，默认私有。每页显示 200 张，可跨页勾选最多 1000 张，或点击「导入全部候选文件」。扫描支持 200000 个目录项、100000 张候选图片和 32 层子目录，会跳过符号链接、隐藏项和超过站点单图上限的文件。填写原路径前缀 `thumb` 后，源文件 `nc.jpg` 可通过 `/thumb/nc.jpg` 访问。

任务会记录每个源文件的签名。文件变化后需重新扫描。实际导入执行图片解码、大小、磁盘余量、用户状态、相册归属和配额检查，首次请求缩略图时生成缓存。坏图逐项记录，配额耗尽或服务不可用时任务暂停，可在修复后点击重试。同用户、同路径、同内容的重复导入保留已有图片和可见性。带原路径的图片在回收站中仍占用该路径，彻底删除后可重新导入。

宿主机已有源目录时，可直接执行 `sudo piccovectl import /root/thumb --user reader --album 历史封面 --prefix thumb --public`。命令通过本机 API 流式上传，默认并发 2，可用 `--jobs 1` 至 `--jobs 4` 调整。配额不足时按提示指定 `--quota-gb`。结束后终端列出 JSON 对账报告路径；中断后用相同参数重跑可核对先前已入库的文件。

**导入源文件始终保留**，图床中的删除不删除 `/imports` 文件。管理员确认导入结果后，可使用原 SFTP 工具清理传入文件。图片格式和内容由后端验证，不信任后缀名。

### 缩略图与上传队列

图片库按需加载最长边 480 像素的 PNG 缩略图，缓存存放在该图片所在存储的 `.thumbnails` 下。原图不改写；GIF 缩略图为静态预览，打开原图仍保留动画。私有缩略图必须通过与原图一致的登录及归属检查，不由 Nginx 直接公开缓存目录。迁移后在目标按需重建缓存，清理旧副本或删除原图会清理相关缓存。

上传工作台支持拖拽、粘贴和文件夹选择，展示逐项结果与已处理数量，失败项可单独重试。文件夹中的图片上传到所选相册。浏览器用 IndexedDB 按账号保存待传队列，刷新后可继续核对和重试未完成项；清除站点数据会移除本地队列。

### 自定义存储备份与恢复

按容器内登记路径逐一核对挂载、备份清单、归属和权限，再对目标实例执行 `piccovectl restore --backup <目录>`。异盘恢复会自动核对并重绑新目录身份。恢复后下载完整原图并核对校验和，再开放写入。详情见[多存储备份与恢复](BACKUP.md)。

### 安装器冒烟测试的环境要求

构建输出中的 `verify-xtask smoke <解包目录>` 会注册开机服务，必须在任务专用、可销毁的 Linux 测试机运行。命令要求显式设置 `PICCOVE_SMOKE_DISPOSABLE_HOST=1`，并清理本次随机安装目录对应的管理服务、容器、镜像与卷。
