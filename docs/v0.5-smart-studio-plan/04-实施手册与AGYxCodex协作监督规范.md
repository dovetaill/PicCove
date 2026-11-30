# 04 — 实施手册与 AGY × Codex 协作监督规范

> **协作定位**：您审阅确认本文档集后，由 **Antigravity (AGY)** 担任总架构师与铁面监工，将编码子任务按文件边界拆解下发给 **Codex（纯执行力工）**，每一波完成后由 AGY 逐行审 Diff、砍除过度防御代码并独立跑通全套数据库与容器回归测试。

---

## 一、文件级改动清单与模块边界

### 1. 数据库与后端（`apps/api/`）
- **新增 [0013_smart_people_places_and_ai_edit.sql](file:///home/wwwroot/piccove/apps/api/migrations/)**：新增 `settings.{geocoder, face_config}`、`ai_messages.{input_mode, has_mask}`、`ai_message_masks`、`people`、`face_scans`、`image_faces`、`image_places`、`geo_cache` 及配套复合索引。
- **修改 [Cargo.toml](file:///home/wwwroot/piccove/apps/api/Cargo.toml)**：仅新增纯 Rust `tract-onnx`（不含任何 C/C++ FFI 特性，锁死 `Cargo.lock`，确保 `x86_64-unknown-linux-musl` 100% 静态编译通过）。
- **修改 [ai.rs](file:///home/wwwroot/piccove/apps/api/src/ai.rs)**：
  - `send_message` 同时支持 JSON 与 `multipart/form-data`（`mask` 模式），校验 `input_mode: auto | none | image | mask`；
  - 拆分「历史受限图片安全门禁」与「本轮上游输入图片/上下文组装」，修复 `none` 隐式串图与 `image` 回选旧版串词；
  - 实现遮罩与 EXIF 摆正底图的尺寸对齐校验、`Images` / `Responses` 双协议转发及 `ai_message_masks` 终态回收。
- **修改 [metadata.rs](file:///home/wwwroot/piccove/apps/api/src/metadata.rs)**：
  - `extract` 返回精确 `Option<(f64, f64)>` 经纬度与 ~500+ 城离线省市兜底结果；保持 `strip` 脱敏逻辑零退步。
- **新增 `apps/api/src/places.rs`**：
  - 本地 `WGS-84 → GCJ-02` 解析转换、`geo_cache` 55 米网格查询/写入、`amap / tencent / nominatim` 三种逆地理适配器、直辖市空 `city` 折叠、解析完成后擦除 `gps_lat / gps_lon`、多级下钻查询 `/api/v1/albums/smart/places` 与存量回填 Worker。
- **新增 `apps/api/src/faces.rs`**：
  - `/data/models` SHA-256 校验加载与管理员受控下载、`YuNet` 检测解码 + NMS、5 点相似变换 `112×112` 对齐、`SFace` 128 维向量提取、`sum_vec / sample_count` 增量质心归并、头像裁剪 `/api/v1/faces/{id}/thumbnail` 及改名/合并/移出/忽略接口。
- **修改 [main.rs](file:///home/wwwroot/piccove/apps/api/src/main.rs)**：
  - `store_image` 事务内写入 `image_places` 初始状态（`stripped` / `no_gps` / `offline_only` / `pending`）与 `face_scans` 初始队列；
  - `delete_image` / 批量删除事务内同步扣减所属 `people` 的质心样本贡献；
  - `GET /api/v1/images` 支持 `person_id`（`EXISTS` 子查询防合照重复行）与 `place_path` 前缀过滤，并在 `q` 搜索中关联已命名人物与省市区街道；
  - 注册 `places_worker` 与 `faces_worker` 至 `graceful_shutdown` 统一启停管理。

### 2. 前端工作台（`admin/src/`）
- **修改 [api.ts](file:///home/wwwroot/piccove/admin/src/lib/api.ts)**：补充 `AiInputMode`、`PersonCluster`、`ImageFaceItem`、`PlaceNode`、`SmartConfig` 等单一类型定义。
- **修改 [ai-studio-page.tsx](file:///home/wwwroot/piccove/admin/src/features/ai/ai-studio-page.tsx) & 新增 `admin/src/features/ai/image-mask-dialog.tsx` + `library-picker-dialog.tsx`**：
  - 生成卡片增加 `#N` 版本标识、「以此图微调」与「局部圈选重绘」；
  - 输入框状态条显式展示当前编辑底图（支持一键 `×` 切为 `input_mode = "none"` 全新构图）；
  - 支持 `?ref={image_id}` 路由参数自动挂载与「从图库选图」弹窗；
  - 原生 `<canvas>` 涂抹重绘弹窗（画笔、橡皮擦、撤销、清空、遮罩导出）。
- **修改 [gallery-page.tsx](file:///home/wwwroot/piccove/admin/src/features/gallery/gallery-page.tsx)、[lightbox-dialog.tsx](file:///home/wwwroot/piccove/admin/src/features/gallery/lightbox-dialog.tsx)、[image-detail-sheet.tsx](file:///home/wwwroot/piccove/admin/src/features/gallery/image-detail-sheet.tsx)**：
  - 新增「送入 AI 微调」快捷入口；
  - 图库支持 `?person_id=` 与 `?place_path=` 过滤标签展示与一键清除；
  - 详情抽屉展示图中识别出的人物头像筹码（支持一键改归属/拆分/忽略）与完整省市区街道路径。
- **修改 [albums-page.tsx](file:///home/wwwroot/piccove/admin/src/features/albums/albums-page.tsx) & 新增 `person-merge-dialog.tsx`**：
  - 「智能分类」页新增 **「人物相册」圆形头像区**（改名、合并人物、隐藏、单张面孔折叠抽屉）；
  - 「拍摄地点足迹」升级为 **城市 → 区县 → 街道** 三级面包屑下钻视图。
- **修改 [settings-page.tsx](file:///home/wwwroot/piccove/admin/src/features/admin/settings-page.tsx)**：
  - 新增「人物面孔聚类 & 模型管理（一键下载 / 离线状态展示）」与「逆地理详细地点配置（高德 / 腾讯 / Nominatim）」面板，顺带更新过期的生图模型示例文案。

---

## 二、并发安全与锁序强制不变量

为杜绝高并发上传、后台推理、删图与人工合并人物时的死锁或质心计数漂移，后端所有事务必须遵守以下固定锁序：
1. **文件锁优先于数据库事务**：凡涉及磁盘写删（如上传、硬删），始终先获取 `state.storage_write`（如需要），绝不在持有数据库行锁时等待磁盘锁。
2. **数据库行锁严格单向顺序**：`users (FOR UPDATE)` → `images / face_scans (FOR UPDATE)` → `people (按 UUID 字典序升序 FOR UPDATE)`。
   - 尤其在 `POST /albums/smart/people/{source_id}/merge`（合并至 `target_id`）时，必须对 `min(source_id, target_id)` 先加锁、再锁 `max(source_id, target_id)`，使并发反向合并（A→B 与 B→A）100% 无死锁串行化。
3. **推理与外部 HTTP 严禁在事务内执行**：`tract-onnx` CPU 推理与逆地理 HTTP 请求必须在数据库连接池事务**外部**执行；写回时开启短事务重查图片 `deleted_at IS NULL` 后再落库。

---

## 三、AGY 指挥监督 Codex 的 6 条「反过度防御」铁律

每次向 Codex（`/root/.codex/config.toml` 全局默认配置，禁止擅改模型参数）派发编码任务时，AGY 将强制执行以下督导闭环：

1. **严禁静默降级白扣生图配额**：`input_mode = "mask"` 时，若遮罩格式非法、底图已删或上游网关返回不支持遮罩的 4xx 错误，**必须直接失败返回明确错误**，严禁 Codex 自作聪明写 `.or_else(|_| fallback_to_full_image_edit())` 吞掉遮罩跑去整图重绘！
2. **严禁对外部接口做无脑重试风暴或猜测性双调**：逆地理编码遇到 401/403（Key 错误）直接标记失败提示管理员，遇到 429/5xx 走标准退避队列并保留离线城市兜底结果；高德/腾讯坐标纠偏统一走本地纯 Rust `wgs84_to_gcj02` 单一函数，严禁多写一次 HTTP 转换请求。
3. **严禁破坏 `strip_metadata=true` 隐私铁律**：AGY 复审必查所有读取 EXIF 的调用点，确认 `strip_metadata=true` 分支在进入数据库与任何异步队列前已彻底截断经纬度，产生**零次**逆地理查询与**零字节**轨迹残留。
4. **单一事实源，禁止多处复制粘贴**：`wgs84_to_gcj02`、五点仿射矩阵计算、单位向量余弦相似度与 `sum_vec` 增减更新、以及前端遮罩坐标换算各自只保留唯一共享函数并配齐确定性单元测试。
5. **严控静态编译与前端包体体积**：
   - Wave 4 完成后必须实测 `cargo build --release --target x86_64-unknown-linux-musl` 并在无 `glibc` 的 `alpine:3.23` 容器内验证运行；
   - 前端局部涂抹画布采用懒加载弹窗组件（`React.lazy` 或随 `ai-studio-page` 独立分包），严禁把画布代码打进首屏 `index` 主包。
6. **逐波独立实机回归验收**：
   - 每完成一波，AGY 亲自审查 `git status` 与完整 `git diff`，剔除一切 `let _ =` 吞错、死分支或冗余包装层；
   - 清理全部临时构建目录，并在隔离一次性 `postgres:16-alpine` 容器中复跑 `cargo test --locked`、前端构建测试及新增的端到端 HTTP 集成断言（`ai_http.py`、`places_http.py`、`faces_http.py`），绝不触碰 `/opt/piccove` 生产环境。
