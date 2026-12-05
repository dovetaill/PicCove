# 图湾 Android 客户端

Android 8.0（API 26）及以上的现代原生 Kotlin + Jetpack Compose + Material 3 客户端，源码位于 `apps/android`。客户端通过 HTTPS 直连你自托管的 PicCove 服务端接口（`/api/v1/*`、`/i/*`），采用独立设备级会话令牌（`Bearer psess_<64hex>`）与 Android Keystore 硬件级 `AES/GCM/NoPadding` 加密持久化，兼容国内外全系 Android 机型（无需 Google Play 服务）。

## 核心功能

- **网页端 90 秒扫码免密绑定 + 密码/2FA 登录**：在电脑端「账号与安全 → 登录设备与移动端连接」点击「扫码绑定手机」，手机扫码 3 秒完成绑定；也支持手动输入 HTTPS 站点地址（含国际化域名 IDN）、用户名、密码及 TOTP 六位动态码 / 恢复码。
- **日期分组时间线瀑布流与空间分流**：底部四栏导航（`照片`、`相册`、`备份`、`我的`），支持按「全部空间 / 家庭相册 / 图床外链」、「仅图片 / 仅视频」、「收藏」及关键词（文件名、人物姓名、城市、AI 标签）检索，长按多选支持批量收藏、追加到相册、公开/私有切换、拍摄时间偏移/清除、前缀重命名及移入回收站。
- **全屏手势灯箱与原画视频 HTTP Range 流式播放**：基于 Coil 3 鉴权磁盘缓存加载 WebP 高清缩略图与原图，支持双指无级缩放与双击放大；内置 Media3 `ExoPlayer` + `OkHttpDataSource`（`206 Partial Content` 分片流式点播），千兆大视频秒开拖拽。
- **无损多相册管理、90° 旋转、图床代码与受控私密分享**：灯箱详情抽屉支持查看相机 EXIF、多选勾选相册归属（不覆盖已有相册）、一键设为当前相册封面、90° 无损旋转（同步更新人脸框坐标）、一键复制 URL / Markdown / HTML / BBCode（自动区分图片与 `<video>` 标签），以及创建带密码、到期时间与离线二维码的单图/相册私密分享。
- **智能相册浏览**：聚合展示本地 ONNX 人像聚类（支持改名、隐藏与恢复已隐藏人物）、拍摄城市足迹与 AI 识别分类。
- **WorkManager 手机相册单向自动备份与系统分享接图**：后台基于 `WorkManager` + 本地 SQLite 去重库按 Wi-Fi / 充电策略单向增量备份指定目录的照片与视频（永不反向删除手机本地照片），HEIC/HEIF/AVIF 自动转码为高质量 WebP 上传，视频自动截取首帧封面；同时支持从微信、系统相册或文件管理器「分享 → 图湾相册」一键上传。
- **安全与隐私控制**：支持指纹/面容 `BiometricPrompt` 应用锁、深浅色主题切换、30 天防误删回收站恢复/彻底销毁、有效分享管理，以及在线设备会话审计与一键踢出其他设备。

## 服务端要求与回退边界

- 请先将 PicCove 服务端升级至支持统一设备会话（迁移 `0016`）的版本。网页端 Cookie 会话（7 天固定有效期）与移动端 `Bearer psess_` 会话（90 天滑动续期）共用单表管理，修改密码、重置二步验证或管理员禁用账号会立即吊销全部设备会话。
- 已保存私有图片或视频后，**不可直接回退到不检查 `is_public` 的旧版 API**，否则可能暴露私有媒体。升级前可使用 `sudo piccovectl backup` 留存完整备份。

## 构建 APK

普通开发账号需安装 JDK 17+（推荐 JDK 21）、Android SDK Platform 36 与 Build Tools 35.0.0，并配置 `JAVA_HOME` 与 `ANDROID_HOME`：

```bash
# 构建测试签名 Debug APK（执行单元测试 + Android Lint + Debug 打包）
bash scripts/build-android.sh ./release-output/android-local

# 构建正式版 Release APK（CI / 发版流水线使用，未提供签名密钥时自动回退测试签名）
bash scripts/build-android.sh --release --tag v1.0.0 ./release-output/android-release
```

若配置环境变量 `ANDROID_KEYSTORE_BASE64`（或 `ANDROID_KEYSTORE_PATH`）、`ANDROID_KEYSTORE_PASSWORD`、`ANDROID_KEY_ALIAS`、`ANDROID_KEY_PASSWORD`，脚本会在隔离临时目录中使用正式签名密钥打包，完成后自动销毁临时密钥与构建缓存，仅输出 APK 与 `SHA256SUMS`。Release 构建强制要求 HTTPS Origin；Debug 构建额外允许本机回环地址（`127.0.0.1`、`localhost`、`[::1]`、模拟器 `10.0.2.2`）使用 HTTP 联调。
