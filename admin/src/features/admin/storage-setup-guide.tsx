import { useEffect, useState } from 'react';
import {
  AlertTriangle,
  CheckCircle2,
  Cloud,
  Database,
  FileJson,
  FolderSync,
  HelpCircle,
  KeyRound,
  Network,
  Server,
  ShieldAlert,
  Users,
} from 'lucide-react';
import { Alert, AlertContent, AlertIcon } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import {
  ConsoleMockCard,
  CopyCodeRow,
  ExternalConsoleLink,
  SetupGuideDialog,
} from '@/components/setup-guide';
import { STORAGE_TYPES, type StorageKind } from '@/lib/api';

function googleCloudUrl(baseUrl: string, projectId?: string) {
  return projectId
    ? `${baseUrl}?project=${encodeURIComponent(projectId)}`
    : baseUrl;
}

export default function StorageSetupGuide({
  open,
  onOpenChange,
  kind,
  provider,
  redirectUri,
  projectId,
  clientImported,
  importNotice,
  initialStep = 1,
  onPickGoogleJson,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  kind: StorageKind;
  provider: string;
  redirectUri?: string | null;
  projectId?: string;
  clientImported?: boolean;
  importNotice?: {
    tone: 'success' | 'warning' | 'destructive';
    text: string;
  } | null;
  initialStep?: number;
  onPickGoogleJson?: () => void;
}) {
  const [step, setStep] = useState(initialStep);

  useEffect(() => {
    if (open) {
      setStep(initialStep);
    }
  }, [open, initialStep, kind]);

  if (kind === 'gdrive') {
    const steps = [
      { id: 1, shortTitle: '开启 Drive API' },
      { id: 2, shortTitle: '发布为正式版' },
      { id: 3, shortTitle: '建 Web 凭据导入 JSON', done: clientImported },
      { id: 4, shortTitle: '授权保存与排错' },
    ];
    return (
      <SetupGuideDialog
        open={open}
        onOpenChange={onOpenChange}
        title="Google Drive 云盘分步接入向导"
        description="首次配置约需 3 分钟：在 Google Cloud 开启云端硬盘接口并创建自建 Web 客户端，凭据仅使用主密钥加密保存在你自己的服务器上。"
        steps={steps}
        step={step}
        onStepChange={setStep}
        footerHint="按顺序完成 4 步即可接入"
      >
        {step === 1 && (
          <div className="grid grid-cols-1 lg:grid-cols-12 gap-4 items-start min-w-0">
            <div className="lg:col-span-7 space-y-3.5 min-w-0">
              <div className="space-y-1">
                <div className="flex flex-wrap items-center gap-2">
                  <Badge variant="primary" appearance="light" size="sm">
                    第 1 步
                  </Badge>
                  <h3 className="text-sm font-semibold text-foreground">
                    新建 Google Cloud 项目并启用 Google Drive API
                  </h3>
                </div>
                <p className="text-muted-foreground leading-relaxed">
                  开启 API 完全免费，无需绑定信用卡计费。注意所有操作必须在<strong>同一个项目</strong>下进行。
                </p>
              </div>

              <ol className="space-y-3 leading-relaxed">
                <li className="rounded-xl border border-border bg-card p-3.5 space-y-2">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <strong className="font-semibold text-foreground">
                      1. 创建或选择一个专属项目
                    </strong>
                    <ExternalConsoleLink href="https://console.cloud.google.com/projectcreate">
                      新建 Google 项目
                    </ExternalConsoleLink>
                  </div>
                  <p className="text-muted-foreground">
                    项目名称可随意填写（例如 <code className="rounded bg-muted px-1 py-0.5">piccove-drive</code>）。创建完成后请看控制台顶部左上角，确认当前已切换到这个项目。
                  </p>
                </li>

                <li className="rounded-xl border border-border bg-card p-3.5 space-y-2.5">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <strong className="font-semibold text-foreground">
                      2. 打开并点击「启用（Enable）」Google Drive API
                    </strong>
                    <ExternalConsoleLink
                      href={googleCloudUrl(
                        'https://console.cloud.google.com/apis/library/drive.googleapis.com',
                        projectId,
                      )}
                    >
                      去启用 Drive API
                    </ExternalConsoleLink>
                  </div>
                  <p className="text-muted-foreground">
                    若漏开此开关，即使浏览器跳转到 Google 点了同意，跳回本站读取网盘信息时也会立即报 <code className="rounded bg-muted px-1 py-0.5">HTTP 403</code> 失败。
                  </p>
                  <CopyCodeRow
                    label="如在库中搜索，可复制接口名称："
                    value="drive.googleapis.com"
                    toastLabel="接口名称已复制"
                  />
                </li>
              </ol>
            </div>

            <ConsoleMockCard
              title="Google Cloud 启用 API 位置"
              className="lg:col-span-5"
            >
              <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border bg-muted/50 px-3 py-2">
                <span className="font-semibold text-muted-foreground text-[11px]">
                  Google Cloud Console
                </span>
                <span className="inline-flex items-center rounded-md border-2 border-primary bg-primary/10 px-2 py-0.5 text-[11px] font-semibold text-primary break-all">
                  ① 项目：{projectId || 'piccove-drive（示例）'} ▾
                </span>
              </div>
              <div className="p-3.5 space-y-3">
                <div className="text-[11px] text-muted-foreground">
                  菜单路径：API 和服务 → 库（Library）
                </div>
                <div className="flex items-center justify-between gap-2 rounded-lg border border-border bg-muted/15 p-2.5">
                  <div className="min-w-0 space-y-0.5">
                    <div className="flex items-center gap-1.5 font-semibold text-foreground">
                      <Cloud className="size-3.5 text-primary shrink-0" />
                      <span>Google Drive API</span>
                    </div>
                    <div className="font-mono text-[10px] text-muted-foreground">
                      drive.googleapis.com
                    </div>
                  </div>
                  <span className="shrink-0 rounded-md bg-primary px-2.5 py-1 text-[11px] font-semibold text-primary-foreground">
                    ② 点击「启用」
                  </span>
                </div>
                <p className="rounded-lg border border-amber-500/25 bg-amber-500/10 px-2.5 py-2 text-[11px] text-amber-800 dark:text-amber-300 leading-relaxed">
                  提示：点击启用后，若蓝色按钮变为「管理（Manage）」，说明已成功开启。
                </p>
              </div>
            </ConsoleMockCard>
          </div>
        )}

        {step === 2 && (
          <div className="grid grid-cols-1 lg:grid-cols-12 gap-4 items-start min-w-0">
            <div className="lg:col-span-7 space-y-3.5 min-w-0">
              <div className="space-y-1">
                <div className="flex flex-wrap items-center gap-2">
                  <Badge variant="primary" appearance="light" size="sm">
                    第 2 步
                  </Badge>
                  <h3 className="text-sm font-semibold text-foreground">
                    配置同意屏幕并切换「正式版」告别 7 天掉线
                  </h3>
                </div>
                <p className="text-muted-foreground leading-relaxed">
                  本站请求 <code className="rounded bg-muted px-1 py-0.5">https://www.googleapis.com/auth/drive</code> 管理图床文件。若停留在 Testing 测试版，Google 强制让刷新令牌每 <strong>7 天</strong>失效一次。
                </p>
              </div>

              <ol className="space-y-3 leading-relaxed">
                <li className="rounded-xl border border-border bg-card p-3.5 space-y-2">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <strong className="font-semibold text-foreground">
                      1. 填写基础品牌信息，用户类型选「外部（External）」
                    </strong>
                    <ExternalConsoleLink
                      href={googleCloudUrl(
                        'https://console.cloud.google.com/apis/credentials/consent',
                        projectId,
                      )}
                    >
                      打开同意屏幕设置
                    </ExternalConsoleLink>
                  </div>
                  <p className="text-muted-foreground">
                    首次进入点击「开始使用（Get started）」，应用名称填 <code className="rounded bg-muted px-1 py-0.5">PicCove</code>，支持邮箱与开发者联系邮箱均填你自己的 Gmail，目标对象选 <strong>外部（External）</strong> 保存。
                  </p>
                </li>

                <li className="rounded-xl border border-amber-500/40 bg-amber-500/5 p-3.5 space-y-2">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <strong className="inline-flex items-center gap-1.5 font-semibold text-foreground">
                      <Users className="size-4 text-amber-600 dark:text-amber-400 shrink-0" />
                      2. 在目标对象（Audience）点击「发布应用」
                    </strong>
                    <ExternalConsoleLink
                      href={googleCloudUrl(
                        'https://console.cloud.google.com/auth/audience',
                        projectId,
                      )}
                    >
                      打开目标对象（Audience）
                    </ExternalConsoleLink>
                  </div>
                  <ul className="list-disc ps-4 space-y-1 text-muted-foreground">
                    <li>
                      点击 <strong>「发布应用（Publish app）」</strong> 并确认，使状态变为 <strong>正式版（In production）</strong>。
                    </li>
                    <li>
                      个人自用无需提交官方商业验证材料。稍后跳转登录你自己的应用时，如看到「Google 尚未验证此应用」，核对是你刚建的应用后点击 <strong>「高级 → 前往…（不安全）」</strong>，并在下一页勾选云端硬盘权限框继续（若企业 Workspace 组织管理员禁止未验证应用，则需组织放行或选内部应用）。
                    </li>
                    <li>
                      若暂保持 Testing 测试版，则必须把你的 Gmail 加入 <code className="rounded bg-muted px-1 py-0.5">Test users</code> 白名单，且每 7 天需重新授权一次。
                    </li>
                  </ul>
                </li>
              </ol>
            </div>

            <div className="lg:col-span-5 space-y-3 min-w-0">
              <ConsoleMockCard title="Audience 发布与未验证提示页">
                <div className="p-3.5 space-y-3">
                  <div className="rounded-lg border-2 border-primary bg-primary/5 p-2.5 space-y-1.5">
                    <div className="text-[11px] font-semibold text-foreground">
                      ① Publishing status: In production（正式版）
                    </div>
                    <span className="inline-block rounded bg-primary px-2 py-0.5 text-[11px] font-semibold text-primary-foreground">
                      点击「发布应用 (Publish app)」
                    </span>
                  </div>
                  <div className="rounded-lg border border-border bg-muted/20 p-2.5 space-y-1.5">
                    <div className="inline-flex items-center gap-1 font-semibold text-foreground">
                      <ShieldAlert className="size-3.5 text-amber-600 dark:text-amber-400" />
                      ② 首次授权遇到「尚未验证此应用」时
                    </div>
                    <p className="text-[11px] text-muted-foreground leading-snug">
                      核对自建应用名称后，依次点击左下角 <strong>「高级」→「前往 PicCove（不安全）」</strong>，并在权限页<strong>勾选云端硬盘复选框</strong>点继续。
                    </p>
                  </div>
                </div>
              </ConsoleMockCard>
            </div>
          </div>
        )}

        {step === 3 && (
          <div className="grid grid-cols-1 lg:grid-cols-12 gap-4 items-start min-w-0">
            <div className="lg:col-span-7 space-y-3.5 min-w-0">
              <div className="space-y-1">
                <div className="flex flex-wrap items-center gap-2">
                  <Badge variant="primary" appearance="light" size="sm">
                    第 3 步
                  </Badge>
                  {clientImported && (
                    <Badge variant="success" appearance="light" size="sm">
                      已填入客户端凭据
                    </Badge>
                  )}
                  <h3 className="text-sm font-semibold text-foreground">
                    创建「Web 应用」客户端并导入 JSON（或粘贴密钥）
                  </h3>
                </div>
                <p className="text-muted-foreground leading-relaxed">
                  应用类型<strong>必须选择「Web 应用（Web application）」</strong>，先粘贴下方重定向 URI 创建，并在创建成功弹窗<strong>立即下载保存 JSON</strong>（Google 仅在创建弹窗提供一次完整 <code className="rounded bg-muted px-1 py-0.5">client_secret</code>）。
                </p>
              </div>

              <div className="rounded-xl border border-border bg-card p-3.5 space-y-3 min-w-0">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <strong className="font-semibold text-foreground">
                    ① 复制本站回调地址填入 Google Cloud
                  </strong>
                  <ExternalConsoleLink
                    href={googleCloudUrl(
                      'https://console.cloud.google.com/auth/clients',
                      projectId,
                    )}
                  >
                    前往创建 OAuth 客户端
                  </ExternalConsoleLink>
                </div>
                <CopyCodeRow
                  label="已获授权的重定向 URI（Authorized redirect URIs · 必填）"
                  hint="一字不差完整粘贴"
                  value={redirectUri}
                  placeholder="请先关闭向导刷新存储设置页获取回调地址"
                  toastLabel="Google 重定向 URI 已复制"
                />
              </div>

              {onPickGoogleJson && (
                <div className="space-y-2.5">
                  <div className="rounded-xl border border-border bg-muted/20 p-3.5 flex flex-wrap items-center justify-between gap-3">
                    <div className="space-y-0.5 min-w-0 flex-1">
                      <strong className="block font-semibold text-foreground">
                        ② 一键导入刚下载的客户端 JSON（推荐，免手动抄密钥）
                      </strong>
                      <p className="text-[11px] text-muted-foreground">
                        浏览器本地提取 <code className="rounded bg-muted px-1">client_id</code> 与 <code className="rounded bg-muted px-1">client_secret</code> 自动填入底层表单，也可关闭本向导直接手动粘贴。
                      </p>
                    </div>
                    <Button
                      type="button"
                      size="sm"
                      variant={clientImported ? 'outline' : 'primary'}
                      onClick={onPickGoogleJson}
                    >
                      <FileJson className="size-3.5" />
                      {clientImported ? '重新选择 JSON' : '选择并导入 JSON'}
                    </Button>
                  </div>
                  {importNotice && (
                    <Alert
                      variant={importNotice.tone}
                      appearance="light"
                      size="sm"
                    >
                      <AlertContent className="text-xs leading-relaxed">
                        {importNotice.text}
                      </AlertContent>
                    </Alert>
                  )}
                </div>
              )}
            </div>

            <ConsoleMockCard
              title="创建 OAuth 客户端表单对照"
              className="lg:col-span-5"
            >
              <div className="p-3.5 space-y-3">
                <div className="space-y-1">
                  <div className="text-[11px] text-muted-foreground">
                    Application type（应用类型）
                  </div>
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="rounded-md border-2 border-primary bg-primary/10 px-2.5 py-1 font-semibold text-primary">
                      Web 应用 (Web application) ▾
                    </span>
                    <span className="text-[11px] text-destructive font-medium">
                      ✕ 勿选桌面应用 / 服务账号
                    </span>
                  </div>
                </div>
                <div className="space-y-1">
                  <div className="text-[11px] font-semibold text-primary">
                    已获授权的重定向 URI（必填）
                  </div>
                  <div className="rounded border-2 border-primary bg-primary/5 px-2.5 py-1.5 font-mono text-[11px] text-foreground break-all">
                    {redirectUri || 'https://你的站点域名/api/v1/storage-oauth/callback'}
                  </div>
                </div>
                <div className="border-t border-border pt-2.5 flex flex-wrap items-center justify-between gap-2">
                  <span className="text-[11px] text-muted-foreground">
                    创建成功弹窗出现时立即点击：
                  </span>
                  <span className="rounded-md bg-primary px-2.5 py-1 text-[11px] font-semibold text-primary-foreground">
                    ⬇ 下载 JSON
                  </span>
                </div>
              </div>
            </ConsoleMockCard>
          </div>
        )}

        {step === 4 && (
          <div className="grid grid-cols-1 lg:grid-cols-12 gap-4 items-start min-w-0">
            <div className="lg:col-span-5 space-y-3 min-w-0">
              <div className="space-y-1">
                <div className="flex items-center gap-2">
                  <Badge variant="primary" appearance="light" size="sm">
                    第 4 步
                  </Badge>
                  <h3 className="text-sm font-semibold text-foreground">
                    完成浏览器授权并保存存储实例
                  </h3>
                </div>
              </div>

              <ol className="space-y-2.5 leading-relaxed">
                <li className="rounded-xl border border-border bg-card p-3 space-y-1">
                  <strong className="flex items-center gap-1.5 font-semibold text-foreground">
                    <CheckCircle2 className="size-3.5 text-primary shrink-0" />
                    1. 点击表单中的「跳转浏览器 OAuth 授权」
                  </strong>
                  <p className="text-muted-foreground">
                    登录 Google 并勾选权限后，会自动跳回本弹窗并带出你的 Gmail 账号与默认根目录。
                  </p>
                </li>
                <li className="rounded-xl border border-border bg-card p-3 space-y-1">
                  <strong className="flex items-center gap-1.5 font-semibold text-foreground">
                    <CheckCircle2 className="size-3.5 text-primary shrink-0" />
                    2. 填写实例名称并点击「保存存储实例」
                  </strong>
                  <p className="text-muted-foreground">
                    注意：授权跳回后<strong>还需点一次底部「保存存储实例」</strong>才算正式入库；保存后可点卡片上的「测试连接」验证读写与配额。
                  </p>
                </li>
                <li className="rounded-xl border border-border bg-muted/20 p-3 space-y-1">
                  <strong className="block font-semibold text-foreground">
                    可选进阶：指定子文件夹或团队共享盘
                  </strong>
                  <p className="text-muted-foreground">
                    默认保存在个人云盘根目录下的日期目录。若想放进指定文件夹，在网页版 Google Drive 打开该文件夹，复制地址栏 <code className="rounded bg-muted px-1">folders/</code> 后面的 ID 填入「根文件夹 ID」；若用团队共享盘（Shared Drive），填入共享盘 Drive ID 并将「根文件夹 ID」清空或改为该共享盘内的文件夹 ID。
                  </p>
                </li>
              </ol>
            </div>

            <div className="lg:col-span-7 rounded-xl border border-border bg-muted/20 p-3.5 sm:p-4 space-y-3 min-w-0">
              <div className="flex items-center gap-1.5">
                <HelpCircle className="size-4 text-primary shrink-0" />
                <h4 className="font-semibold text-foreground">
                  Google Drive 常见报错 10 秒排错速查
                </h4>
              </div>
              <div className="divide-y divide-border/70 rounded-lg border border-border bg-card px-3.5 py-1">
                <div className="py-2.5 space-y-1">
                  <strong className="block font-semibold text-foreground">
                    跳转 Google 报 <code className="rounded bg-muted px-1">redirect_uri_mismatch</code>
                  </strong>
                  <p className="text-muted-foreground leading-relaxed">
                    Google 客户端未保存本站回调地址或少填了路径。{' '}
                    <button
                      type="button"
                      className="cursor-pointer font-medium text-primary hover:underline"
                      onClick={() => setStep(3)}
                    >
                      回到第 3 步
                    </button>{' '}
                    复制完整重定向 URI 填入该 Web 客户端并保存。
                  </p>
                </div>
                <div className="py-2.5 space-y-1">
                  <strong className="block font-semibold text-foreground">
                    报 <code className="rounded bg-muted px-1">403: access_denied</code> 或每隔 7 天提示「授权已过期」
                  </strong>
                  <p className="text-muted-foreground leading-relaxed">
                    同意屏幕仍在 Testing 测试版。{' '}
                    <button
                      type="button"
                      className="cursor-pointer font-medium text-primary hover:underline"
                      onClick={() => setStep(2)}
                    >
                      回到第 2 步
                    </button>{' '}
                    在 Audience 点击「发布应用」切为正式版，再重新授权一次即可。
                  </p>
                </div>
                <div className="py-2.5 space-y-1">
                  <strong className="block font-semibold text-foreground">
                    点同意跳回后提示「读取云盘空间信息失败 / HTTP 403」
                  </strong>
                  <p className="text-muted-foreground leading-relaxed">
                    同项目漏开了 Google Drive API。{' '}
                    <button
                      type="button"
                      className="cursor-pointer font-medium text-primary hover:underline"
                      onClick={() => setStep(1)}
                    >
                      回到第 1 步
                    </button>{' '}
                    点击启用 <code className="rounded bg-muted px-1">drive.googleapis.com</code>，稍等半分钟再试。
                  </p>
                </div>
              </div>
            </div>
          </div>
        )}
      </SetupGuideDialog>
    );
  }

  if (kind === 'onedrive') {
    const steps = [
      { id: 1, shortTitle: '注册 Entra 应用' },
      { id: 2, shortTitle: '取 ID 与密码 Value' },
      { id: 3, shortTitle: '核对 Graph 权限' },
      { id: 4, shortTitle: '授权保存与排错' },
    ];
    return (
      <SetupGuideDialog
        open={open}
        onOpenChange={onOpenChange}
        title="Microsoft OneDrive 云盘分步接入向导"
        description="支持个人版 OneDrive（@outlook.com / @hotmail.com）及 Microsoft 365 组织网盘，按以下 4 步避开微软后台常见填错项。"
        steps={steps}
        step={step}
        onStepChange={setStep}
        footerHint="重点留意账户类型选 common、密钥复制 Value 列"
      >
        {step === 1 && (
          <div className="grid grid-cols-1 lg:grid-cols-12 gap-4 items-start min-w-0">
            <div className="lg:col-span-7 space-y-3.5 min-w-0">
              <div className="space-y-1">
                <div className="flex items-center gap-2">
                  <Badge variant="primary" appearance="light" size="sm">
                    第 1 步
                  </Badge>
                  <h3 className="text-sm font-semibold text-foreground">
                    在 Microsoft Entra 新建应用注册并填好 Web 回调
                  </h3>
                </div>
                <p className="text-muted-foreground leading-relaxed">
                  使用微软账号登录 Azure 应用注册页面（免费，无需开通付费 Azure 订阅）。
                </p>
              </div>

              <div className="rounded-xl border border-border bg-card p-3.5 space-y-3">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <strong className="font-semibold text-foreground">
                    打开应用注册页面，核对以下 3 个关键选项
                  </strong>
                  <ExternalConsoleLink href="https://portal.azure.com/#view/Microsoft_AAD_RegisteredApps/CreateApplicationBlade">
                    前往微软应用注册
                  </ExternalConsoleLink>
                </div>
                <ol className="list-decimal ps-4 space-y-2 text-muted-foreground leading-relaxed">
                  <li>
                    <strong className="text-foreground">名称</strong>：随意填写（如 <code className="rounded bg-muted px-1">PicCove</code>）。
                  </li>
                  <li>
                    <strong className="text-foreground">受支持的账户类型（必看）</strong>：使用个人 OneDrive 或个人+商业混用时，<strong>必须选择第 3 项「任何组织目录中的账户和个人 Microsoft 账户」</strong>（对应本站租户 <code className="rounded bg-muted px-1">common</code>）；若仅限单一企业组织内部账号，可填对应租户 ID。
                  </li>
                  <li>
                    <strong className="text-foreground">重定向 URI（必填）</strong>：左侧选择平台<strong>必须选 <code className="rounded bg-muted px-1">Web</code></strong>（勿选单页应用 SPA 或公共客户端），右侧填入下方本站回调地址后点击「注册」。
                  </li>
                </ol>
                <CopyCodeRow
                  label="重定向 URI（平台选 Web 后填入右侧输入框）"
                  value={redirectUri}
                  placeholder="请先关闭向导刷新存储设置页获取回调地址"
                  toastLabel="OneDrive 重定向 URI 已复制"
                />
              </div>
            </div>

            <ConsoleMockCard
              title="微软注册应用表单对照"
              className="lg:col-span-5"
            >
              <div className="p-3.5 space-y-3">
                <div className="space-y-1">
                  <div className="text-[11px] text-muted-foreground">
                    受支持的账户类型（Supported account types）
                  </div>
                  <div className="rounded-lg border-2 border-primary bg-primary/8 p-2 font-semibold text-primary leading-snug">
                    ◉ 任何组织目录(任何 Microsoft Entra ID 租户 - 多租户)中的账户和个人 Microsoft 账户(例如 Skype、Xbox)
                  </div>
                  <div className="text-[11px] text-destructive">
                    ✕ 个人 OneDrive 切勿保留默认的第 1 项「仅此组织目录」
                  </div>
                </div>
                <div className="space-y-1 border-t border-border pt-2.5">
                  <div className="text-[11px] font-semibold text-primary">
                    重定向 URI（Redirect URI）
                  </div>
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="rounded border-2 border-primary bg-primary/10 px-2 py-1 font-semibold text-primary">
                      Web ▾
                    </span>
                    <span className="text-[11px] text-destructive">
                      ✕ 勿选 SPA
                    </span>
                  </div>
                  <div className="rounded border border-border bg-muted/30 px-2 py-1.5 font-mono text-[11px] break-all">
                    {redirectUri || 'https://你的站点域名/api/v1/storage-oauth/callback'}
                  </div>
                </div>
              </div>
            </ConsoleMockCard>
          </div>
        )}

        {step === 2 && (
          <div className="grid grid-cols-1 lg:grid-cols-12 gap-4 items-start min-w-0">
            <div className="lg:col-span-7 space-y-3.5 min-w-0">
              <div className="space-y-1">
                <div className="flex items-center gap-2">
                  <Badge variant="primary" appearance="light" size="sm">
                    第 2 步
                  </Badge>
                  <h3 className="text-sm font-semibold text-foreground">
                    获取 Client ID 与创建客户端密码（避开 Secret ID 陷阱）
                  </h3>
                </div>
              </div>

              <ol className="space-y-3 leading-relaxed">
                <li className="rounded-xl border border-border bg-card p-3.5 space-y-1.5">
                  <strong className="block font-semibold text-foreground">
                    1. 在「概述（Overview）」复制 Client ID
                  </strong>
                  <p className="text-muted-foreground">
                    注册成功后默认停留在「概述」页，复制 <strong>「应用程序(客户端) ID」</strong>（形如 <code className="rounded bg-muted px-1">xxxxxxxx-xxxx-...</code> 的 UUID），粘贴到本站表单的 <code className="rounded bg-muted px-1">Client ID</code>。
                  </p>
                </li>

                <li className="rounded-xl border border-amber-500/40 bg-amber-500/5 p-3.5 space-y-2">
                  <strong className="flex items-center gap-1.5 font-semibold text-foreground">
                    <KeyRound className="size-4 text-amber-600 dark:text-amber-400 shrink-0" />
                    2. 在「证书和密码」新建客户端密码并复制「值（Value）」
                  </strong>
                  <ul className="list-disc ps-4 space-y-1 text-muted-foreground">
                    <li>
                      点击左侧菜单 <strong>「证书和密码（Certificates & secrets）→ 客户端密码 → 新建客户端密码」</strong>，截止期限建议选最长（如 24 个月，建议记下到期日以便日后续期）。
                    </li>
                    <li>
                      <strong className="text-foreground">新手头号易错点</strong>：创建后表格会同时出现「值 (Value)」和「机密 ID (Secret ID)」两列——<strong>必须复制「值 (Value)」填入本站 Client Secret</strong>，切勿复制 UUID 格式的「机密 ID」！离开该页面后 Value 将不再显示明文。
                    </li>
                  </ul>
                </li>
              </ol>
            </div>

            <ConsoleMockCard
              title="证书和密码列表（务必复制 Value 列）"
              className="lg:col-span-5"
            >
              <div className="p-3.5 space-y-3">
                <div className="text-[11px] text-muted-foreground">
                  菜单路径：管理 → 证书和密码 → 客户端密码
                </div>
                <div className="space-y-2 rounded-lg border border-border p-2.5 bg-muted/15">
                  <div className="rounded border-2 border-emerald-600/60 bg-emerald-500/10 p-2 space-y-0.5">
                    <div className="text-[11px] font-semibold text-emerald-700 dark:text-emerald-300">
                      ✅ 值 (Value) —— 复制这一项填入 Client Secret！
                    </div>
                    <div className="font-mono text-[11px] text-foreground">
                      8kQ8Q~xYzAbCdEfGhIjKlMnOpQrStUvWxYz...
                    </div>
                  </div>
                  <div className="rounded border border-destructive/40 bg-destructive/5 p-2 space-y-0.5">
                    <div className="text-[11px] font-semibold text-destructive">
                      ✕ 机密 ID (Secret ID) —— 切勿复制这个 UUID！
                    </div>
                    <div className="font-mono text-[11px] text-muted-foreground line-through">
                      a1b2c3d4-e5f6-7890-abcd-ef1234567890
                    </div>
                  </div>
                </div>
              </div>
            </ConsoleMockCard>
          </div>
        )}

        {step === 3 && (
          <div className="space-y-3.5 min-w-0">
            <div className="flex items-center gap-2">
              <Badge variant="primary" appearance="light" size="sm">
                第 3 步
              </Badge>
              <h3 className="text-sm font-semibold text-foreground">
                核对 Microsoft Graph 委托权限
              </h3>
            </div>
            <div className="rounded-xl border border-border bg-card p-4 space-y-2.5 leading-relaxed">
              <p className="text-muted-foreground">
                本站发起授权时会自动向微软动态请求以下三项<strong>委托的权限（Delegated permissions）</strong>，你也可在左侧「API 权限 → 添加权限 → Microsoft Graph → 委托的权限」中核对：
              </p>
              <div className="grid sm:grid-cols-3 gap-2.5">
                {[
                  ['User.Read', '读取基础账号标识与邮箱展示'],
                  ['Files.ReadWrite.All', '在指定网盘目录流式上传与读取媒体'],
                  ['offline_access', '签发长期刷新令牌免重复登录'],
                ].map(([perm, desc]) => (
                  <div
                    key={perm}
                    className="rounded-lg border border-border bg-muted/25 p-2.5 space-y-1"
                  >
                    <code className="font-mono font-semibold text-foreground">
                      {perm}
                    </code>
                    <p className="text-[11px] text-muted-foreground">{desc}</p>
                  </div>
                ))}
              </div>
              <p className="text-[11px] text-muted-foreground">
                注：个人版 OneDrive 账号跳转登录时直接点击「接受」即可生效；若使用受严格管控的企业/学校 Microsoft 365 组织账号，可能需组织全局管理员在「API 权限」页点击一次「代表组织授予管理员同意」。
              </p>
            </div>
          </div>
        )}

        {step === 4 && (
          <div className="grid grid-cols-1 lg:grid-cols-12 gap-4 items-start min-w-0">
            <div className="lg:col-span-5 space-y-3 min-w-0">
              <div className="flex items-center gap-2">
                <Badge variant="primary" appearance="light" size="sm">
                  第 4 步
                </Badge>
                <h3 className="text-sm font-semibold text-foreground">
                  跳转授权、保存实例并验证读写
                </h3>
              </div>
              <ol className="space-y-2.5 leading-relaxed">
                <li className="rounded-xl border border-border bg-card p-3 space-y-1">
                  <strong className="block font-semibold text-foreground">
                    1. 填好 Client ID 与 Client Secret 后点击「跳转浏览器 OAuth 授权」
                  </strong>
                  <p className="text-muted-foreground">
                    个人账号保持租户为默认的 <code className="rounded bg-muted px-1">common</code> 即可。
                  </p>
                </li>
                <li className="rounded-xl border border-border bg-card p-3 space-y-1">
                  <strong className="block font-semibold text-foreground">
                    2. 跳回本站后确认网盘目录并点「保存存储实例」
                  </strong>
                  <p className="text-muted-foreground">
                    默认存入 <code className="rounded bg-muted px-1">/PicCove</code> 目录（首次上传或测试连接时会自动创建不存在的文件夹）。保存后再点卡片「测试连接」确认健康。
                  </p>
                </li>
              </ol>
            </div>

            <div className="lg:col-span-7 rounded-xl border border-border bg-muted/20 p-3.5 sm:p-4 space-y-3 min-w-0">
              <div className="flex items-center gap-1.5">
                <HelpCircle className="size-4 text-primary shrink-0" />
                <h4 className="font-semibold text-foreground">
                  OneDrive 常见报错 10 秒排错速查
                </h4>
              </div>
              <div className="divide-y divide-border/70 rounded-lg border border-border bg-card px-3.5 py-1">
                <div className="py-2.5 space-y-1">
                  <strong className="block font-semibold text-foreground">
                    微软页面报 <code className="rounded bg-muted px-1">unauthorized_client</code> 或个人账号无法登录
                  </strong>
                  <p className="text-muted-foreground leading-relaxed">
                    应用注册时选成了默认的「单租户」。可在应用左侧「身份验证（Authentication）」将受支持账户类型改为多租户 + 个人账户，或直接{' '}
                    <button
                      type="button"
                      className="cursor-pointer font-medium text-primary hover:underline"
                      onClick={() => setStep(1)}
                    >
                      按第 1 步重新注册一个应用
                    </button>
                    。
                  </p>
                </div>
                <div className="py-2.5 space-y-1">
                  <strong className="block font-semibold text-foreground">
                    跳回本站报「授权码换取令牌失败」
                  </strong>
                  <p className="text-muted-foreground leading-relaxed">
                    90% 是把 UUID 格式的「机密 ID」当成了密钥。{' '}
                    <button
                      type="button"
                      className="cursor-pointer font-medium text-primary hover:underline"
                      onClick={() => setStep(2)}
                    >
                      回到第 2 步
                    </button>{' '}
                    新建一个客户端密码并复制「值（Value）」。
                  </p>
                </div>
                <div className="py-2.5 space-y-1">
                  <strong className="block font-semibold text-foreground">
                    微软页面报 <code className="rounded bg-muted px-1">AADSTS50011</code> 重定向 URI 不匹配
                  </strong>
                  <p className="text-muted-foreground leading-relaxed">
                    检查微软应用「身份验证」中是否添加了完全一致的回调地址，且平台类型必须是 <strong>Web</strong> 而非 SPA。
                  </p>
                </div>
              </div>
            </div>
          </div>
        )}
      </SetupGuideDialog>
    );
  }

  const meta = STORAGE_TYPES[kind];
  const currentTemplate = meta.templates[provider]?.label || meta.label;

  return (
    <SetupGuideDialog
      open={open}
      onOpenChange={onOpenChange}
      size="lg"
      title={`${currentTemplate} 配置与密钥获取指南`}
      description="按照下方对应服务商说明获取连接地址与凭据，保存后可点击卡片「测试连接」验证真实读写能力。"
    >
      {kind === 's3' && (
        <div className="space-y-3.5 leading-relaxed">
          <div className="rounded-xl border border-border bg-card p-3.5 space-y-2.5">
            <div className="flex items-center gap-2 font-semibold text-foreground">
              <Database className="size-4 text-primary shrink-0" />
              <span>各家对象存储参数与密钥获取位置</span>
            </div>
            <ul className="list-disc ps-4 space-y-2 text-muted-foreground">
              <li>
                <strong className="text-foreground">Cloudflare R2（免流量费热门选型）</strong>：在 R2 概览页右上角复制 <code className="rounded bg-muted px-1">账户 ID</code>，Endpoint 填 <code className="rounded bg-muted px-1">https://&lt;账户ID&gt;.r2.cloudflarestorage.com</code>，区域保持 <code className="rounded bg-muted px-1">auto</code> 并开启路径式寻址；点击右上角「管理 R2 API 令牌 → 创建 API 令牌」，权限选 <strong>对象读和写 (Object Read &amp; Write)</strong> 并限定目标桶，创建成功后<strong>往下拉复制底部的 S3 客户端凭据 <code className="rounded bg-muted px-1">Access Key ID</code> 与 <code className="rounded bg-muted px-1">Secret Access Key</code></strong>（切勿复制顶部的 Cloudflare API 令牌）。
              </li>
              <li>
                <strong className="text-foreground">阿里云 OSS / 腾讯云 COS / AWS S3（必看防错）</strong>：这三家默认关闭路径式寻址，系统会自动把桶名拼到域名前面。因此 <strong>Endpoint 请只填纯地域节点</strong>（例如阿里云填 <code className="rounded bg-muted px-1">https://oss-cn-hangzhou.aliyuncs.com</code>、腾讯云填 <code className="rounded bg-muted px-1">https://cos.ap-guangzhou.myqcloud.com</code>，腾讯云桶名需带 <code className="rounded bg-muted px-1">-APPID</code> 后缀），<strong>切勿把带桶名的完整外网域名填进 Endpoint</strong>，否则会拼成双层桶名报错！建议在 RAM / CAM 创建仅具该桶读写权限的子账号密钥。
              </li>
              <li>
                <strong className="text-foreground">自建 MinIO / 通用 S3</strong>：填服务 API 端口地址（非 Web 管理端口），保持开启「路径式寻址（Path Style）」。
              </li>
            </ul>
          </div>

          <Alert variant="warning" appearance="light" size="sm">
            <AlertIcon>
              <AlertTriangle className="size-4" />
            </AlertIcon>
            <AlertContent className="text-xs leading-relaxed">
              <strong>文件分发方式怎么选？</strong> 默认选 <strong>「本站代理」</strong> 最省心（兼容私有相册鉴权与视频拖动播放）；<strong>「预签名跳转」</strong> 适合私有桶直连分流服务器带宽；<strong>「公开 CDN 跳转」</strong> 要求源桶已绑定公开可读的自定义域名，且仅对满足条件的公开图片生效——<strong>若用于存放家庭隐私照片，切勿将源存储桶设为公开可读！</strong>
            </AlertContent>
          </Alert>
        </div>
      )}

      {kind === 'openlist' && (
        <div className="rounded-xl border border-border bg-card p-3.5 space-y-2.5 leading-relaxed">
          <div className="flex items-center gap-2 font-semibold text-foreground">
            <FolderSync className="size-4 text-primary shrink-0" />
            <span>OpenList / AList 聚合网盘填写要点</span>
          </div>
          <ol className="list-decimal ps-4 space-y-2 text-muted-foreground">
            <li>
              <strong className="text-foreground">服务地址</strong>：填写 OpenList 的访问根地址（如 <code className="rounded bg-muted px-1">https://pan.example.com</code>，若部署在子路径则保留子路径），<strong>末尾不要加 <code className="rounded bg-muted px-1">/dav</code> 或 <code className="rounded bg-muted px-1">/api</code></strong>（系统会自动调用 <code className="rounded bg-muted px-1">api/fs/...</code> 接口）。
            </li>
            <li>
              <strong className="text-foreground">挂载路径</strong>：填写你在 OpenList 后台「存储」中挂载的具体路径及子目录（例如 <code className="rounded bg-muted px-1">/baidu/PicCove</code>）。
            </li>
            <li>
              <strong className="text-foreground">认证凭据</strong>：可在 OpenList 管理后台「设置 → 其他 → 令牌」复制永久令牌（注意该令牌拥有全局管理权限，请勿泄露）；若希望限制访问目录范围，也可在 OpenList「用户」中新建仅限指定目录读写权限的子账号，并在本站切换为「用户名和密码」方式。
            </li>
          </ol>
        </div>
      )}

      {kind === 'webdav' && (
        <div className="space-y-3.5 leading-relaxed">
          <div className="rounded-xl border border-border bg-card p-3.5 space-y-2.5">
            <div className="flex items-center gap-2 font-semibold text-foreground">
              <Network className="size-4 text-primary shrink-0" />
              <span>常见 WebDAV 网盘与 NAS 对照填法</span>
            </div>
            <ul className="list-disc ps-4 space-y-2 text-muted-foreground">
              <li>
                <strong className="text-foreground">坚果云（Nutstore）</strong>：服务地址填 <code className="rounded bg-muted px-1">https://dav.jianguoyun.com/dav/</code>；挂载路径填你已在坚果云网页端<strong>提前新建好的文件夹名</strong>（如 <code className="rounded bg-muted px-1">/PicCove</code>，坚果云禁止直接在根 <code className="rounded bg-muted px-1">/dav/</code> 下写入文件）；认证选「用户名和密码」，用户名填坚果云注册邮箱，<strong>密码必须在坚果云网页「账户信息 → 安全选项 → 第三方应用管理 → 添加应用」生成专用应用密码</strong>（直接填登录密码必报 401）。
              </li>
              <li>
                <strong className="text-foreground">Nextcloud</strong>：登录 Nextcloud 网页端点击左下角「文件设置（Files settings）」，复制完整的 WebDAV 地址（形如 <code className="rounded bg-muted px-1">https://你的域名/remote.php/dav/files/你的用户名/</code>），若开启了双因素认证同样需在个人安全设置生成「应用密码」。
              </li>
              <li>
                <strong className="text-foreground">群晖 Synology / 飞牛 fnOS</strong>：安装启用 WebDAV Server 套件后，填写对应的 HTTPS 地址与具备目标共享文件夹读写权限的账号密码。
              </li>
            </ul>
          </div>
          <p className="rounded-lg border border-border bg-muted/25 p-3 text-muted-foreground">
            <strong className="text-foreground">什么时候开启「直接 PUT 写入」？</strong> 默认采用先上传 <code className="rounded bg-muted px-1">.part</code> 临时文件再原子重命名的安全模式；仅当部分精简 WebDAV 服务不支持 <code className="rounded bg-muted px-1">MOVE</code> 导致上传报错时开启此开关。
          </p>
        </div>
      )}

      {(kind === 'sftp' || kind === 'ftp') && (
        <div className="rounded-xl border border-border bg-card p-3.5 space-y-2.5 leading-relaxed">
          <div className="flex items-center gap-2 font-semibold text-foreground">
            <Server className="size-4 text-primary shrink-0" />
            <span>
              {kind === 'sftp' ? '远程 SFTP 服务器接入步骤' : '远程 FTP / FTPS 接入说明'}
            </span>
          </div>
          {kind === 'sftp' ? (
            <ol className="list-decimal ps-4 space-y-2 text-muted-foreground">
              <li>
                <strong className="text-foreground">准备远程目录权限</strong>：在目标存储服务器上提前建好目录并赋予所填 SSH 用户完整读写删除权限（例如 <code className="rounded bg-muted px-1">mkdir -p /data/piccove &amp;&amp; chown alice:alice /data/piccove</code>）。
              </li>
              <li>
                <strong className="text-foreground">获取并核对主机指纹</strong>：填好主机地址与端口（默认 22）后，直接点击表单上的 <strong>「一键获取主机指纹」</strong> 自动填入；首次连接可在目标服务器执行 <code className="rounded bg-muted px-1">ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub</code> 核对 SHA256 指纹一致，防止中间人劫持（若后续更换了主机或端口，请重新点击获取指纹）。
              </li>
              <li>
                <strong className="text-foreground">选择密码或 SSH 私钥</strong>：若选 SSH 私钥，请将完整的私钥文本（以 <code className="rounded bg-muted px-1">-----BEGIN OPENSSH PRIVATE KEY-----</code> 开头）粘贴进文本框，并在目标服务器 <code className="rounded bg-muted px-1">~/.ssh/authorized_keys</code> 登记对应公钥。
              </li>
            </ol>
          ) : (
            <ul className="list-disc ps-4 space-y-2 text-muted-foreground">
              <li>
                <strong className="text-foreground">协议选择</strong>：公网传输优先选择 <strong>「显式 FTPS（默认 21 端口升级 TLS）」</strong> 或「隐式 FTPS（默认 990 端口）」；明文 FTP 密码与文件不加密，仅建议可信内网使用。
              </li>
              <li>
                <strong className="text-foreground">TLS 证书校验</strong>：正规证书请保持关闭「跳过 TLS 证书校验」；仅在内网 NAS 使用自签名证书测试且确认网络可信时按需开启。
              </li>
            </ul>
          )}
        </div>
      )}
    </SetupGuideDialog>
  );
}
