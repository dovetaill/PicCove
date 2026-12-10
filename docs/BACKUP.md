# 本地存储的备份与恢复

数据库保存归属、配额、相册和外链 ID，各存储目录保存原图。完整备份需要在同一个写入暂停窗口内保存数据库、全部原图、安装配置及版本信息。

## 使用 piccovectl 备份与轮转

```sh
sudo piccovectl backup --keep 7
# 或直接导出单文件整站迁移包（可加 --leave-stopped 在备份后保持原站暂停写入，用于最终迁机割接）
sudo piccovectl backup --output /data/piccove/backups/piccove-migrate.tar
```

这次备份完成后轮转旧备份，保留最近 7 份。未指定路径时，若实例配置了独立数据盘（`PICCOVE_DATA_DIR`，如 `/data/piccove/storage`），默认备份到同一挂载盘下的兄弟目录 `<数据盘父目录>/backups/<项目名>/manual-<UTC时间戳>`；否则默认输出到 `/var/backups/piccove/manual-<UTC时间戳>`。需要单独指定目录时执行 `piccovectl backup --backup /path/to/new-dir`，需要单文件便携迁移包时执行 `piccovectl backup --output /path/to/migrate.tar`（外层为不二次压缩的标准 `.tar`，且自动校验目标路径不在安装目录或任何存储挂载源内部）。`--keep` 控制保留份数；按天备份还需按所需周期调用命令。备份自动包含数据库 `database.dump`、默认盘 `images.tar.gz`、本地人脸模型 `models.tar.gz`（若存在）、已登记本机外置盘归档、`storage-manifest.json`、远端存储凭据解密主密钥 `master.key`（若存在）、受管 HTTPS 入口与证书归档 `piccove-certificates.tar.gz` 及 Cloudflare DNS-01 受管凭据 `cloudflare-dns.ini`（若启用）以及完整 `SHA256SUMS`。检查完整备份中的 `SHA256SUMS`，另存一份受保护的异机副本。备份中的 `.env`、`master.key` 与 `cloudflare-dns.ini` 含敏感凭据，务必加密妥善保管。

## 多存储目录

备份前在后台「存储位置」核对所有登记路径，记录容器路径、对应宿主机挂载和访问身份。备份集须覆盖默认上传卷、所有外置原图目录以及 `compose.override.yml`。只切换默认存储不会移动旧照片。已有迁移或清理任务时，连同数据库中的任务状态保存一致快照；SFTP 待导入源目录按需单独备份。

核对每个本机与远端存储位置均已在 `storage-manifest.json` 备份清单内（远端存储备份实例登记与加密凭据，远端对象原文件保留在对应服务端）。

## 手工备份

1. 确认实际服务的 UID/GID、数据库连接和 `UPLOAD_DIR` 真实路径，记录目录及文件的数值 UID/GID、权限、符号链接、ACL／扩展属性（如存在）。备份凭据通过受保护的配置提供，不放入命令历史或仓库。
2. 进入维护窗口，使用部署系统正常停止 PicCove API，并确认进程退出。不得按进程名称批量停止其他服务。数据库可以继续运行，但不允许其他应用写 PicCove 的表或图片目录。
3. 以有权限的非特权身份执行 `pg_dump --format=custom --file=<本次备份目录>/database.dump <目标数据库>`。逐个归档所有原图目录，保留文件名、相对路径和存储键，并记录文件大小和 SHA-256 清单。
4. 记录应用版本、配置中非密钥部分、数据库版本、备份时间及数据库／文件校验值。密钥需单独保护。检查命令退出状态和产物可读性，再恢复 API 服务。
5. 将这一组备份加密保存到独立于原服务器的位置。备份位置、访问身份和保留周期须在实际部署时确定；没有异机副本前不能声称已具备灾难恢复保障。

禁止为了让备份通过而递归更改既有目录权限。若服务身份无法读取文件，先核对归属与实际原因。

## 一键恢复与全新裸机一条命令搬家

### 场景 A：全新裸机一条命令安装并无损恢复（推荐跨服务器搬家）

将单文件迁移包 `.tar`（或备份目录）传到新机器大容量磁盘后，无需预先手工安装 Docker 或分步初始化空白实例，直接执行一条命令完成安装与全量恢复：

```sh
curl -fsSL https://raw.githubusercontent.com/dovetaill/PicCove/main/scripts/install-server.sh | sudo sh -s -- \
  --non-interactive --install-docker \
  --restore /data/piccove-migrate.tar \
  --data-dir /data/piccove/storage
```

裸机恢复在目标数据盘父目录（无数据盘时使用 `/var/tmp`，绝不占用小容量 `/tmp` `tmpfs`）离线校验 `SHA256SUMS`，自动使用新发行包程序文件与原站数据库/项目配置，自动为多盘实例在新机数据盘下创建外置卷映射，完成数据库、原图、主密钥、`dev:ino` 目录身份重绑，并无人值守恢复受管 HTTPS 证书、Cloudflare DNS-01 凭据、宿主机 Nginx 与自动续期任务。若迁机同时更换域名，在命令后追加 `--domain 新域名`（或 `--external-proxy --origin https://新域名`）即可。

### 场景 B：对已安装实例执行恢复

使用支持 `restore` 的 CLI，在目标安装实例执行 `piccovectl restore --backup <目录或.tar>`（支持附加 `--data-dir <宿主机目录>` 同步切换图片盘）。例如，在确认用于恢复演练的独立安装目录后运行：

```sh
sudo /srv/piccove-drill/bin/piccovectl --directory /srv/piccove-drill restore --backup /data/piccove/backups/piccove-migrate.tar
```

恢复采用四阶段候选安全切换（离线 `SHA256SUMS` 与磁盘容量预检 → 导入独立候选库并由新版 API 补跑差量 SQL 迁移、在同一挂载点暂存目录解包原图 → 事务外会话锁原子互换生产库与目录条目、`master.key` 及挂载 `dev:ino` 重绑 → 完整健康检查通过后清理旧数据；任一步失败自动回滚且支持重入收尾），支持跨架构（如 `x86_64` 迁往 `aarch64`）及跨小版本前向恢复。先核对目标实例、备份校验和、版本兼容性和全部挂载，保留目标已有数据的独立副本。异机迁移若更换了新域名，恢复完成后执行 `sudo piccovectl config --domain 新域名`（或 `--origin`）即可切换入口。

恢复后使用原账号核对相册、配额和分享状态，完整下载默认盘及外置盘各一张原图并比较 SHA-256，确认私有原图对访客仍受限。核对通过后再恢复对外写入。

## 手工隔离恢复

1. 创建全新的数据库和任务独占图片目录。禁止覆盖生产数据库、已有图片目录或修改其权限。
2. 使用 `pg_restore --exit-on-error --dbname=<新数据库> <备份目录>/database.dump` 恢复数据库，把对应图片副本恢复到新目录。检查校验清单、文件数量与大小，按事先记录的身份及运行方案核对访问权限；不要猜测生产文件属主。
3. 对每个已核验的恢复目录，在容器视角记录 `stat -c '%d:%i' /实际存储目录`，核对恢复库中 `storage_locations` 的路径和身份。新卷需要按目录重绑到已核实的身份才能启动。给独立 API 实例指定恢复数据库、全部挂载、独立端口和测试 Origin。
4. 验证用户／相册／配额数据存在、登录可用、原图片 ID 路径可访问。必须下载完整文件并比对 SHA-256，包含较大图片；响应头 200 不足以证明恢复成功。使用已有账号登录还要考虑备份中未过期的限流窗口。
5. 停止这次恢复实例及子进程，删除测试数据库、恢复目录、临时日志和产物；核对测试端口已释放及原生产路径元数据未被更改。保留正式备份，不要误删备份源。

HTTPS、挂载和运维命令见[部署指南](DEPLOY.md)与[运维说明](OPERATIONS.md)。
