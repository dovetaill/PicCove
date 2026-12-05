import {
  AlertTriangle,
  Cpu,
  FolderInput,
  MapPin,
  Sparkles,
} from 'lucide-react';
import { Alert, AlertContent, AlertIcon } from '@/components/ui/alert';
import {
  ConsoleMockCard,
  CopyCodeRow,
  ExternalConsoleLink,
  SetupGuideDialog,
} from '@/components/setup-guide';

export type AdminGuideTopic = 'ai' | 'smart' | 'import';

export default function AdminConfigGuides({
  open,
  onOpenChange,
  topic,
  modelDir = '/data/models',
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  topic: AdminGuideTopic;
  modelDir?: string;
}) {
  if (topic === 'ai') {
    return (
      <SetupGuideDialog
        open={open}
        onOpenChange={onOpenChange}
        size="lg"
        title="AI 生图、视觉审核与智能分类配置指南"
        description="支持官方 OpenAI 接口及各类 OpenAI 兼容网关（如硅基流动、火山方舟、阿里云百炼、NewAPI / OneAPI 等）。"
      >
        <div className="space-y-3.5 leading-relaxed">
          <div className="rounded-xl border border-border bg-card p-3.5 space-y-2.5">
            <div className="flex items-center gap-2 font-semibold text-foreground">
              <Sparkles className="size-4 text-primary shrink-0" />
              <span>1. API 基础地址（Base URL）怎么填才不会报 404？</span>
            </div>
            <ul className="list-disc ps-4 space-y-1.5 text-muted-foreground">
              <li>
                填写服务商提供的 <strong>OpenAI 兼容接口前缀</strong>（通常以 <code className="rounded bg-muted px-1">/v1</code> 结尾，例如 <code className="rounded bg-muted px-1">https://api.openai.com/v1</code> 或 <code className="rounded bg-muted px-1">https://api.siliconflow.cn/v1</code>）。
              </li>
              <li>
                <strong className="text-foreground">末尾不要粘贴具体接口名</strong>（切勿带 <code className="rounded bg-muted px-1">/chat/completions</code> 或 <code className="rounded bg-muted px-1">/images/generations</code>），系统会按功能自动拼接后缀。
              </li>
              <li>
                <strong className="text-foreground">自建本地网关防坑</strong>：PicCove 运行在 Docker 容器内，容器里的 <code className="rounded bg-muted px-1">127.0.0.1</code> 指向容器自身而非宿主机——连接同服务器上的网关请填公网 HTTPS 域名或容器可达的宿主机地址。
              </li>
            </ul>
          </div>

          <div className="rounded-xl border border-border bg-card p-3.5 space-y-2">
            <strong className="block font-semibold text-foreground">
              2. 生图调用协议选哪一种？
            </strong>
            <ul className="list-disc ps-4 space-y-1.5 text-muted-foreground">
              <li>
                <strong className="text-foreground">独立图片模型（推荐 · 95% 场景选它）</strong>：直接调用标准的图片生成/编辑接口，只需填写一个图片模型 ID（如 <code className="rounded bg-muted px-1">gpt-image-1</code>、<code className="rounded bg-muted px-1">Kwai-Kolors/Kolors</code> 等），兼容绝大多数第三方 AI 平台与中转站。
              </li>
              <li>
                <strong className="text-foreground">Responses 对话工具调用模式</strong>：仅在使用 OpenAI 原生 <code className="rounded bg-muted px-1">/responses</code> 对话工具链多轮改图时选用，需同时填写主对话模型 ID（如 <code className="rounded bg-muted px-1">gpt-4.1</code>）与图片模型 ID。
              </li>
            </ul>
          </div>

          <div className="rounded-xl border border-border bg-card p-3.5 space-y-2">
            <strong className="block font-semibold text-foreground">
              3. 内容视觉审核 &amp; 智能相册分类怎么选模型？
            </strong>
            <p className="text-muted-foreground">
              这两项功能需要让模型“看懂图片”，<strong>必须选择支持图像输入（Vision 多模态）的对话模型</strong>（例如 <code className="rounded bg-muted px-1">gpt-4o-mini</code>、<code className="rounded bg-muted px-1">gemini-2.5-flash</code>、<code className="rounded bg-muted px-1">Qwen/Qwen2.5-VL-72B-Instruct</code>）。注意「拉取模型列表」会列出服务商账号下的全部模型，请勿误选纯文本模型（如 <code className="rounded bg-muted px-1">deepseek-chat</code>）。
            </p>
          </div>

          <Alert variant="info" appearance="light" size="sm">
            <AlertContent className="text-xs leading-relaxed">
              隐私说明：启用视觉审核或 AI 智能分类后，系统会将待处理的图片缩略图/内容发送至你配置的 API 服务商完成识别。
            </AlertContent>
          </Alert>
        </div>
      </SetupGuideDialog>
    );
  }

  if (topic === 'smart') {
    const safeModelDir = modelDir.replace(/'/g, "'\\''");
    const offlineScript = `# 1. 在宿主机独立临时目录通过国内可达镜像下载两个固定版本模型并校验 SHA-256
TMP_DIR=$(mktemp -d)
(
  cd "$TMP_DIR" &&
  curl -fLO https://hf-mirror.com/opencv/face_detection_yunet/resolve/main/face_detection_yunet_2023mar.onnx &&
  curl -fLO https://hf-mirror.com/opencv/face_recognition_sface/resolve/main/face_recognition_sface_2021dec.onnx &&
  cat <<'EOF' | sha256sum -c - &&
8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4  face_detection_yunet_2023mar.onnx
0ba9fbfa01b5270c96627c4ef784da859931e02f04419c829e83484087c34e79  face_recognition_sface_2021dec.onnx
EOF
  sudo docker compose --project-directory /opt/piccove exec -T api mkdir -p '${safeModelDir}' &&
  sudo docker compose --project-directory /opt/piccove cp face_detection_yunet_2023mar.onnx 'api:${safeModelDir}/' &&
  sudo docker compose --project-directory /opt/piccove cp face_recognition_sface_2021dec.onnx 'api:${safeModelDir}/' &&
  sudo docker compose --project-directory /opt/piccove exec -T -u 0 api chmod 0644 '${safeModelDir}/face_detection_yunet_2023mar.onnx' '${safeModelDir}/face_recognition_sface_2021dec.onnx'
)
rm -rf "$TMP_DIR"`;

    return (
      <SetupGuideDialog
        open={open}
        onOpenChange={onOpenChange}
        size="xl"
        title="智能相册：逆地理编码 Key 申请与人像模型离线部署指南"
        description="一步配通国内/海外照片省市区街道归档，并解决国内服务器下载 HuggingFace 模型超时问题。"
      >
        <div className="space-y-4 leading-relaxed">
          <div className="grid grid-cols-1 lg:grid-cols-12 gap-4 items-start min-w-0">
            <div className="lg:col-span-7 rounded-xl border border-border bg-card p-3.5 space-y-3">
              <div className="flex items-center gap-2 font-semibold text-foreground">
                <MapPin className="size-4 text-primary shrink-0" />
                <span>一、逆地理编码服务商 Key 申请防坑指南</span>
              </div>

              <div className="space-y-2.5 text-muted-foreground">
                <div className="rounded-lg border border-border bg-muted/20 p-3 space-y-1.5">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <strong className="text-foreground">
                      1. 高德地图 Web API（国内照片首选）
                    </strong>
                    <ExternalConsoleLink href="https://console.amap.com/dev/key/app">
                      高德控制台申请 Key
                    </ExternalConsoleLink>
                  </div>
                  <p>
                    登录后进入「应用管理 → 我的应用 → 创建新应用 → 添加 Key」，<strong>服务平台必须选择「Web服务」</strong>！切勿误选「Web端 (JS API)」，否则服务端调用必报 <code className="rounded bg-muted px-1">infocode=10009</code> 平台不匹配。
                  </p>
                </div>

                <div className="rounded-lg border border-border bg-muted/20 p-3 space-y-1.5">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <strong className="text-foreground">
                      2. 腾讯位置服务
                    </strong>
                    <ExternalConsoleLink href="https://lbs.qq.com/dev/console/application/mine">
                      腾讯位置服务控制台
                    </ExternalConsoleLink>
                  </div>
                  <p>
                    进入「应用管理 → 我的应用 → 创建应用 → 添加 Key」，启用产品勾选 <strong>「WebServiceAPI」</strong>，下方安全校验方式请选择 <strong>「授权 IP」</strong>（填入这台 PicCove 服务器的公网出口 IP，或测试期留空；<strong>切勿选择「签名校验 SecretKey」</strong>，否则请求会被拒）。若报 <code className="rounded bg-muted px-1">status=112</code> 请核对出口 IP 白名单，并在「配额管理」确认逆地址解析有每日额度。
                  </p>
                </div>

                <div className="rounded-lg border border-border bg-muted/20 p-3 space-y-1">
                  <strong className="block text-foreground">
                    3. OpenStreetMap Nominatim（海外照片免 Key）
                  </strong>
                  <p>
                    无需申请密钥即可使用，但官方公共服务严格限速最高 1 次/秒，仅适合日常增量上传或少量补全，不建议用于上万张存量图片一次性全库回填。注：启用任一在线逆地理均会将含 GPS 照片的坐标发往对应服务商。
                  </p>
                </div>
              </div>
            </div>

            <ConsoleMockCard
              title="高德 / 腾讯建 Key 平台选择对照"
              className="lg:col-span-5"
            >
              <div className="p-3.5 space-y-3">
                <div className="space-y-1">
                  <div className="text-[11px] font-semibold text-foreground">
                    高德开放平台 → 添加 Key → 服务平台：
                  </div>
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="rounded border-2 border-primary bg-primary/10 px-2 py-0.5 font-semibold text-primary">
                      ◉ Web服务 ✅
                    </span>
                    <span className="text-[11px] text-destructive">
                      ✕ 勿选 Web端(JS API)
                    </span>
                  </div>
                </div>
                <div className="border-t border-border pt-2.5 space-y-1">
                  <div className="text-[11px] font-semibold text-foreground">
                    腾讯位置服务 → 添加 Key → WebServiceAPI：
                  </div>
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="rounded border-2 border-primary bg-primary/10 px-2 py-0.5 font-semibold text-primary">
                      ◉ 授权 IP（填服务器出口 IP）✅
                    </span>
                    <span className="text-[11px] text-destructive">
                      ✕ 勿选签名校验
                    </span>
                  </div>
                </div>
              </div>
            </ConsoleMockCard>
          </div>

          <div className="rounded-xl border border-border bg-card p-3.5 space-y-2.5">
            <div className="flex items-center gap-2 font-semibold text-foreground">
              <Cpu className="size-4 text-primary shrink-0" />
              <span>
                二、国内服务器连不上 HuggingFace？一键命令离线安装人像聚类模型
              </span>
            </div>
            <p className="text-muted-foreground">
              本地人像识别完全在服务器 CPU 离线运行，照片不外发。若点击页面上的「一键下载并校验模型」因连接 <code className="rounded bg-muted px-1">huggingface.co</code> 超时报错，可在服务器 SSH 终端执行以下命令从国内镜像下载并拷入容器目录 <code className="rounded bg-muted px-1">{modelDir}</code>，完成后回到本页刷新即变为「已就绪」：
            </p>
            <CopyCodeRow
              multiline
              value={offlineScript}
              toastLabel="离线部署命令已复制"
            />
          </div>
        </div>
      </SetupGuideDialog>
    );
  }

  const composeSnippet = `# /opt/piccove/compose.override.yml
services:
  api:
    volumes:
      - /srv/piccove-imports:/imports:ro`;

  const envSnippet = `echo 'PICCOVE_IMPORT_DIR=/imports' | sudo tee -a /opt/piccove/.env
sudo piccovectl start`;

  return (
    <SetupGuideDialog
      open={open}
      onOpenChange={onOpenChange}
      size="lg"
      title="服务端目录批量导入启用与使用指南"
      description="适合通过 SFTP / rsync 将成百上千张相机原片先传到服务器磁盘，再在网页端免重复上传直接归入指定用户与相册。"
    >
      <div className="space-y-3.5 leading-relaxed">
        <div className="rounded-xl border border-border bg-card p-3.5 space-y-2.5">
          <div className="flex items-center gap-2 font-semibold text-foreground">
            <FolderInput className="size-4 text-primary shrink-0" />
            <span>三步开启待导入挂载目录</span>
          </div>
          <ol className="list-decimal ps-4 space-y-2.5 text-muted-foreground">
            <li>
              <strong className="text-foreground">准备宿主机待导入目录并上传照片</strong>：在服务器新建独立目录（如 <code className="rounded bg-muted px-1">sudo mkdir -p /srv/piccove-imports</code>，<strong>切勿与现有存储位置目录重叠</strong>）。用 SFTP 工具上传大批文件期间，建议让上传工具使用 <code className="rounded bg-muted px-1">.part</code> 临时后缀避免传到一半被提前扫描。
            </li>
            <li className="space-y-1.5">
              <strong className="text-foreground">只读挂载进 API 容器</strong>：编辑或新建 <code className="rounded bg-muted px-1">/opt/piccove/compose.override.yml</code> 加入只读卷映射：
              <CopyCodeRow
                multiline
                value={composeSnippet}
                toastLabel="compose.override.yml 片段已复制"
              />
            </li>
            <li className="space-y-1.5">
              <strong className="text-foreground">写入环境变量并重启生效</strong>：
              <CopyCodeRow
                multiline
                value={envSnippet}
                toastLabel="重启命令已复制"
              />
            </li>
          </ol>
        </div>

        <Alert variant="info" appearance="light" size="sm">
          <AlertIcon>
            <AlertTriangle className="size-4" />
          </AlertIcon>
          <AlertContent className="text-xs leading-relaxed">
            安全说明：批量导入会将所选图片完整校验并复制到当前默认存储位置入库，<strong>不会删除宿主机待导入目录里的原始文件</strong>；导入完成后你可自行清理宿主机源目录释放磁盘空间。
          </AlertContent>
        </Alert>
      </div>
    </SetupGuideDialog>
  );
}
