# PicCove（图湾）`v0.9` 小白友好全站交互式配置向导、云盘 OAuth 闭环加固与客户端接入指南方案集

> **当前状态**：✅ **方案设计与全栈代码实施已完成（AGY × Codex 联合实施、交叉复审与全链路自测收口）**  
> **基线版本**：`main` 分支 `fe7c844`（`v0.8.0`）  
> **对标参考**：`/home/wwwroot/vela/colab-studio-rust`（`GoogleSetupGuideModal` 分步向导、纯 DOM 控制台仿真示意图、JSON 导入与 7 天掉线排错体系）  
> **联合编制**：Antigravity (AGY) 总架构师与代码监工 + Codex (`gpt-6.2-astra` 最高推理强度只读交叉审计)

---

## 一、先回答核心问题：为什么现在小白不会配，改造后体验会变成什么样？

### 1. 现状痛点（不仅缺教程按钮，还有 4 个让新手必卡死的交互断点）
经 AGY 与 Codex 对 PicCove 全栈源码联合排查，当前非开发者用户面对 Google Drive、OneDrive 及全站各类密钥配置时存在 **“三无 + 四断点”**：
1. **看不到回调地址（先有鸡还是先有蛋死锁）**：去 Google Cloud 或微软 Azure 创建应用时必填「重定向 URI（`/api/v1/storage-oauth/callback`）」，但当前弹窗里根本没有展示和复制这个地址的地方！
2. **不知道云后台怎么点（处处是隐形大坑）**：
   - **Google Drive**：不知道要先开 `Google Drive API`（不开必报 403）、不知道去 Audience 点「发布应用（In production）」（不发正式版每 **7 天**自动掉线过期）、遇到「尚未验证此应用」不敢点「高级 → 前往…」、创建凭据选错成「桌面应用」；
   - **OneDrive**：在微软后台默认选成「单租户」导致个人微软账号登不上、平台选错成 `SPA`、尤其是**把 UUID 格式的「机密 ID (Secret ID)」当成密钥「值 (Value)」复制**（新手十有八九踩坑）；
   - **其他存储与密钥**：OSS/COS 把桶名重复写进 Endpoint、坚果云 WebDAV 填成登录密码而非第三方应用密码、高德逆地理选错成「Web端 JS API」报 `10009`、腾讯位置服务误开强制签名被拒、国内服务器拉不下 HuggingFace 人像模型不知怎么离线放文件、PicGo/Typora/ShareX 关掉一次性弹窗后再也找不到接入教程。
3. **点“取消”或配错一步直接白屏显示冷冰冰的 JSON**：OAuth 回调失败时浏览器直接停在 `/api/v1/storage-oauth/callback` 显示 `{"error":"..."}`，回不到后台配置页。
4. **重授权与改认证方式暗藏隐患**：已有云盘重授权若选错另一个账号会静默覆盖凭据导致旧图读不出；WebDAV / SFTP / OpenList 从令牌/私钥改填密码保存后，底层仍优先读取残留的旧令牌/旧私钥。

---

### 2. 演进后目标体验（小白照着点就能一次配通）

1. **存储配置弹窗自带「保姆级分步图文教程」按钮 + 内联回调地址与防呆自检**：
   - 选中 **Google Drive** 或 **OneDrive** 时，弹窗内直接提供 **一键复制真实授权回调地址**（自动检测当前是否启用 HTTPS、访问域名与服务端回调域名是否一致）；
   - 点击 **「Google Drive / OneDrive 保姆级接入教程（4 步）」** 弹出与 `colab-studio-rust` 同水准的交互式分步向导：**左侧直达云控制台子页面的按钮 + 操作清单，右侧深浅色自适应的纯 DOM 控制台仿真位置示意图**；
   - **Google Drive 专属省心能力**：在 Google Cloud 创建 Web 客户端下载 JSON 后，回到弹窗点击 **「导入客户端 JSON」** 即可自动填入 `Client ID` 和 `Client Secret`（若误下成桌面应用或服务账号会直接中文点明原因）；
   - **OneDrive 专属防坑能力**：示意图高亮对比 **`值 (Value)` ✅** 与 **`机密 ID (Secret ID)` ✕**，输入框检测到粘贴了 UUID 格式时立即温和提醒核对；
   - **授权失败优雅回跳排错**：即使中途点错取消或忘开 API，浏览器也会安全跳回存储设置页，用大白话说明原因并提供「一键打开对应排错步骤」；
   - **S3（R2/OSS/COS）、OpenList、WebDAV（坚果云/Nextcloud/群晖）、SFTP/FTP** 全部配备针对性的拿密钥与填地址图文指引。
2. **后台其他密钥/模型面板全覆盖「配置指引」**：
   - **AI 生图与审核**：讲清 `/v1` 地址怎么填、独立图片模型怎么选、Docker 环境避开 `127.0.0.1` 误区；
   - **智能相册**：高德必选「Web服务」、腾讯必选「WebServiceAPI + 授权 IP 模式」图文防坑 + 国内服务器离线放置 2 个 ONNX 人像模型的即拷即用命令；
   - **服务端批量导入**：未启用时直接给出 3 步挂载启用命令。
3. **普通成员（非管理员）同样一学就会**：
   - **账号页「上传 API 令牌」**：新增常驻 **「连接 PicGo / Typora / ShareX」** 教程按钮，展示可选中的配置代码，支持 PicGo `web-uploader` 逐项复制、Typora 笔记粘贴自动传图说明、**Windows ShareX `.sxcu` 配置文件一键下载双击导入**；
   - **账号安全 & 上传工作台**：补齐手机验证器 App 推荐（苹果自带密码 App / Authenticator）、Passkey 域名规则、以及「图床外链 vs 家庭相册」「公开直链 vs 阅后即焚私密分享」「照片 EXIF 脱敏边界」「Android App 地址填法」30 秒卡片说明。

---

## 二、核心工程决策摘要（反过度设计守卫）

1. **零新增第三方依赖、零数据库迁移、首屏包体积零膨胀**：
   - 纯复用项目现有 Radix `Dialog`、`Alert`、`Badge`、`Button` 与 `copyTextToClipboard`，仅抽离 1 个轻量通用向导外壳 `setup-guide.tsx`；所有教程内容按模块 `React.lazy()` 动态拆包，不点教程不加载。
2. **严守单一事实源与安全防线**：
   - 后端 `oauth::redirect_uri` 唯一生成回调地址增量注入管理员 `/storage-locations`；回调错误仅通过固定枚举短码回跳，绝不在 URL 或浏览器存储中暴露任何密钥、Token 或第三方原始报错；保持 `SameSite=Strict` Cookie 与 CORS 校验不变。
3. **只做温和提示，绝不做破坏性正则拦截**：
   - 对疑似填错的 UUID Secret ID 或 JSON 回调列表差异仅展示非阻断式黄色提醒，绝不用死板的密钥格式正则阻断用户合法保存。
4. **按需唤起，绝不强弹遮罩打扰老用户**：
   - 全部教程通过卡片/弹窗右上角清晰的「配置教程 / 使用说明」按钮触发，不搞全屏强制新手引导遮罩。

---

## 三、文档导航（原因 → 方案 → 计划 → 实施）

请按顺序审阅以下四份详细文档，您确认无误后我们将严格按文档分波次实施：

1. **[01-原因分析与架构交叉审计报告.md](file:///home/wwwroot/piccove/docs/v0.9-onboarding-guide-plan/01-原因分析与架构交叉审计报告.md)** —— **【原因篇】** 4 处 OAuth/凭据底层契约断点、全站 3 大层级 12 项小白卡点源码定位、对标 `colab-studio-rust` 取舍与 AGY × Codex 反过度防御裁定表。
2. **[02-技术方案与全栈架构设计.md](file:///home/wwwroot/piccove/docs/v0.9-onboarding-guide-plan/02-技术方案与全栈架构设计.md)** —— **【方案篇】** 后端 4 项最小契约补齐、`SetupGuideDialog` + 纯 DOM 控制台仿真图设计、Google Drive / OneDrive 4 步交互向导、其余存储/AI/逆地理/ONNX/批量导入及普通用户 PicGo/ShareX/日常使用教程详细设计。
3. **[03-分阶段演进计划与里程碑排期.md](file:///home/wwwroot/piccove/docs/v0.9-onboarding-guide-plan/03-分阶段演进计划与里程碑排期.md)** —— **【计划篇】** `Wave 1 ~ Wave 4` 分波次交付路线、里程碑验收门槛与前向兼容保障矩阵。
4. **[04-实施手册与AGYxCodex协作监督规范.md](file:///home/wwwroot/piccove/docs/v0.9-onboarding-guide-plan/04-实施手册与AGYxCodex协作监督规范.md)** —— **【实施篇】** 文件级增改清单、5 条安全与交互强制不变量、AGY 指挥监督 Codex 的 8 条反过度防御铁律。
