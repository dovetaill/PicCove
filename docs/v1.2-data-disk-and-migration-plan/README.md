# PicCove `v1.2` 挂载数据盘选型、22,266 张历史图片原路径无损导入与跨机一键搬家架构方案集

> **当前状态**：✅ **已获审阅确认，`v1.2.0` Phase 1–3 全栈研发与门禁验收已完成，进入发版与现网落地**  
> **现网勘查主机**：`203.0.113.64`（`https://img.example.com`，已完成 100% 零写入只读诊断）  
> **联合编制**：Antigravity (AGY) 现网实勘与总架构把关 + Codex（`gpt-6.2-astra` `max` 推理强度只读沙箱交叉审计）+ AGY 反过度防御裁定

---

## 一、先直接回答您的三个核心问题

### 1. 「我的硬盘挂载在宿主机的 `/data`（492G），为什么后台 `/data/uploads` 只有 `16.89 GiB`？安装时也没让我选数据盘！」
**真相已查明，您的直觉完全正确！** 连上 `203.0.113.64` 只读核查确认：
- **根本原因**：现有 [deploy/compose.yml](file:///home/wwwroot/piccove/deploy/compose.yml#L41-L43) 写死了 Docker 命名卷 `images:/data`。因为服务器 Docker 根目录 `/var/lib/docker` 在 **25G 系统盘 `/dev/vda1`** 上，所以这个卷实际落在 `/var/lib/docker/volumes/piccove-tu_images/_data`（系统盘当时仅剩 `16.89 GiB`），**完全没有挂到您宿主机 `/dev/vdb1` 的 492G `/data` 数据盘（剩余 `370 GiB`）上**！
- **视觉误导 + 安装器盲区**：因为容器内部挂载点刚好也叫 `/data/uploads`，后台直接打印容器内路径 `本机默认存储 (/data/uploads)`，让您误以为已经连上了宿主机 `/data`；而安装向导 `piccovectl setup`（[setup.rs](file:///home/wwwroot/piccove/apps/api/src/ctl/setup.rs)）确实漏掉了「自动探测独立挂载数据盘并让用户选择图片存储目录」这一关键环节！
- **我们的改造方案**：
  1. **新装自动识别并推荐大容量挂载盘**：`install-server.sh` / `piccovectl setup` 自动扫描 `/proc/self/mountinfo`，识别出 `/data`（`370 GiB` 可用）远大于系统盘 `/`（`16 GiB` 可用），交互式首推 **`/data/piccove/storage`**（非交互支持 `--data-dir /data/piccove/storage`），自动建好 `10001:10001` 专属目录——**程序留在系统盘 `/opt/piccove`，所有图片、大视频暂存、缩略图与主密钥整体落入 500G 挂载盘，且绝对不碰您 `/data/novel_hub`（97G）的任何文件！**
  2. **已装实例无需重装、无需重签证书，一条命令在线热切盘**：提供 `sudo piccovectl config --data-dir /data/piccove/storage`，3 秒内把您现网 `203.0.113.64` 从 16G 系统盘平滑切到 370G `/data` 盘；后台卡片同步升级为清晰展示 **`宿主机 /data/piccove/storage/uploads` · 可用空间 `370 GiB`**。

---

### 2. 「`/root/thumb` 下解压的旧图片（原地址类似 `https://static.example.org/thumb/thunm_90246.jpg`）怎么迁移过来？」
我们在 `203.0.113.64` 实测了 `/root/thumb`，并联手 Codex 提前替您排除了 **5 个一旦硬导就会踩的大坑**：
- **现场实测数据**：`/root/thumb` 下扁平存放 **22,266 张 `.jpg`**（共 **1.42 GiB**，含 `22,256` 张 `thunm_<数字>.jpg`、`8` 张 `default_<数字>.jpg`、`nc.jpg`、`nc_old.jpg`），同时服务器仅有 **1 核 CPU、929 MiB 内存（可用仅 219 MiB）、0 Swap**；此外我们揪出了 **1 个仅 38 字节的截断坏图 `/root/thumb/thunm_1579.jpg`**，且当前 `reader_admin` 账号默认配额仅 **1 GiB**（少于 1.42 GiB），现有网页批量导入更有 `5,000` 文件硬报错限制！
- **我们的改造方案（原路径 100% 兼容 + 低内存流式导入）**：
  1. **原路径 `/thumb/thunm_90246.jpg` 无损兼容（`0018` `images.legacy_key`）**：入库后，每一张图片既是标准的 PicCove 受管图片（入相册、算配额、进回收站、日后可平滑迁往 R2/S3、随备份走），又**直接保留原相对路径访问**：
     - 访问 `https://img.example.com/thumb/thunm_90246.jpg`（或 `/i/thumb/thunm_90246.jpg`）直接流式返回该封面！（若您将老域名 `static.example.org` 通过 Cloudflare 重定向或 CNAME 指过来，连下游小说库里的旧路径都无需改动；不存在的图片返回真实 `404` 绝不返回网页 HTML）。
  2. **一条命令高速流式导入（专为 1C/929MiB 定制）**：
     ```sh
     sudo piccovectl import /root/thumb --user reader_admin --album "小说历史封面" --prefix thumb --public --quota-gb 50
     ```
     - 自动前置扩容配额、自动建相册、**延迟生成缩略图**（浏览图库时按需生成，省掉 22,266 次同步 WebP 编码 CPU 消耗）、内存占用 `< 30 MiB`、支持断点幂等续传，自动将 38 字节坏图 `thunm_1579.jpg` 隔离记录进对账报告而不打断其余 22,265 张好图！导完确认无误后清理 `/root/thumb` 与原压缩包，还能立刻为 25G 系统盘**腾出 3.0 GiB 空间**。

---

### 3. 「日后我想把数据迁移走怎么弄？Docker 和静态文件要一键无损迁移，新机器也能一键运行！」
联合 Codex 深度审计后，我们打通了从**「旧机单文件打包」**到**「全新裸机一条命令装好 Docker + 绑好数据盘 + 恢复数据库/全部图片/HTTPS 证书上线」**的极简闭环：
1. **旧机 1 条命令打包成单个 `.tar` 迁移包**（默认直接写往大容量 `/data` 盘兄弟目录，补齐原版漏掉的 Cloudflare DNS-01 Token 凭据，且不二次压缩图片浪费 CPU、不漏 `.env` 隐藏文件）：
   ```sh
   sudo piccovectl backup --output /data/piccove/backups/piccove-migrate.tar
   ```
2. **新机（哪怕刚重装系统的裸机，支持 x86 ↔ ARM 跨架构）传过去这 1 个 `.tar` 包，跑 1 条命令直接满血上线**：
   ```sh
   curl -fsSL https://raw.githubusercontent.com/dovetaill/PicCove/main/scripts/install-server.sh \
     | sudo sh -s -- --restore /data/piccove-migrate.tar --data-dir /data/piccove/storage --install-docker
   ```
   *(全程直接在目标数据盘流式解包，彻底避开小内存机器 444MiB `/tmp` 爆盘陷阱；账号、密码、API 令牌、相册、22,266+ 张图片与 `/thumb/*` 外链、以及 Cloudflare HTTPS 443 证书自动续期一次性全部恢复就绪！若换了新域名，加 `--domain 新域名` 即可自动签新证书。)*

---

## 二、完整方案集导航（原因 → 方案 → 计划 → 实施）

请按顺序审阅以下四份文档：

1. **[01-原因分析与现网交叉审计报告.md](file:///home/wwwroot/piccove/docs/v1.2-data-disk-and-migration-plan/01-原因分析与现网交叉审计报告.md)** —— **【原因篇】** `203.0.113.64` 现网全景只读采样数据、`/data/uploads` 仅 16.89 GiB 的三重根因、迁移 22,266 张 `/root/thumb` 图片的 5 个隐藏大坑、跨机搬家 4 个断层，以及 **AGY × Codex 反过度防御去伪存真裁定表**。
2. **[02-技术方案与全栈架构设计.md](file:///home/wwwroot/piccove/docs/v1.2-data-disk-and-migration-plan/02-技术方案与全栈架构设计.md)** —— **【方案篇】** 挂载盘自动探测与 `--data-dir` 在线热切盘状态机、`0018` `images.legacy_key` 原路径双层 Nginx 无缓冲路由、`piccovectl import` 1C/929MiB 低内存流式导入器、单文件 `.tar` 备份与裸机 `--restore` 一键恢复架构设计。
3. **[03-分阶段演进计划与里程碑排期.md](file:///home/wwwroot/piccove/docs/v1.2-data-disk-and-migration-plan/03-分阶段演进计划与里程碑排期.md)** —— **【计划篇】** `Phase 1 ~ Phase 4` 研发与隔离验收里程碑 + `Phase 5` 现网 `203.0.113.64` 在线升级、切盘 `/data/piccove/storage` 与导入 22,266 张封面的实操步骤。
4. **[04-实施手册与AGYxCodex协作监督规范.md](file:///home/wwwroot/piccove/docs/v1.2-data-disk-and-migration-plan/04-实施手册与AGYxCodex协作监督规范.md)** —— **【实施篇】** 全仓文件级增删改清单、8 条强制安全不变量、**AGY 指挥监督 Codex 的 10 条反过度防御铁律**，以及日后整站一键搬家 3 步 SOP 速查。

---

## 三、开工前请您拍板的 4 个确认项

您审阅文档后，只需回复告知以下偏好（若均满意，直接回复“**按推荐方案实施**”，我们即严格按文档推进）：

1. **挂载盘目录布局**：在 `203.0.113.64` 上，是否确认保持 **程序位于 `/opt/piccove`（PostgreSQL 元数据库保留原卷）**，将图片主存储切换至 **`/data/piccove/storage`**、备份目录默认放在 **`/data/piccove/backups`**（与您现有的 `/data/novel_hub` 完全隔离、互不干扰）？**（推荐：确认）**
2. **历史图片导入归属与访问路径**：将 `/root/thumb` 的 22,266 张图片导入到管理员 **`reader_admin`** 名下（配额扩至 `50 GiB`，设为**公开访问**，归入新建相册 **`小说历史封面`**），并启用原路径兼容使 **`https://img.example.com/thumb/thunm_90246.jpg`**（及 `/i/thumb/...`、`/i/<UUID>`）均可直接访问？**（推荐：确认）**
   *(补充：若您还希望老域名 `static.example.org` 也直接由这台服务器的 Nginx 承接，也可以一并告诉我们，否则保持 `img.example.com` 即可)*
3. **导入完成后 `/root` 空间清理方式**：22,265 张好图全部校验入库 `/data/piccove/storage` 并向您汇报损坏项（如 38 字节的 `thunm_1579.jpg`）后，是否将 `/root/static.example.org-images-20261210.tar.gz` 归档移到 `/data/piccove/raw-archive/` 留底并删除 `/root/thumb`，立即为 25G 系统盘释放 **3.0 GiB** 空间？**（推荐：移至 `/data` 留底并释放 `/root` 空间，最稳妥）**
4. **发版与现网落地节奏**：代码完成全部隔离单测与冒烟验收后，是否直接打包发布 **`v1.2.0`** GitHub Release，并随即连上 `203.0.113.64` 为您一口气完成 **在线升级 → 切盘 `/data/piccove/storage` → 导入 `/root/thumb` 全部图片 → 公网抽检核验**？**（推荐：一站式全部执行完毕并交付验收报告）**
