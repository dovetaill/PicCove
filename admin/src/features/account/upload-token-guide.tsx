import { useState } from 'react';
import { Download, FileText, ImageUp, Share2, Terminal, Workflow } from 'lucide-react';
import { Alert, AlertContent } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import { CopyCodeRow, SetupGuideDialog } from '@/components/setup-guide';
import { cn } from '@/lib/utils';

type ClientTab = 'spiderflow' | 'picgo' | 'typora' | 'sharex' | 'curl';

const TABS: [ClientTab, string, typeof ImageUp][] = [
  ['spiderflow', 'SpiderFlow / 业务系统', Workflow],
  ['picgo', 'PicGo 图床', ImageUp],
  ['typora', 'Typora / Obsidian', FileText],
  ['sharex', 'ShareX 截图', Share2],
  ['curl', 'curl 命令行', Terminal],
];

export function UploadTokenGuideContent({
  token,
  tokenName,
}: {
  token?: string;
  tokenName?: string;
}) {
  const [tab, setTab] = useState<ClientTab>('spiderflow');
  const origin = window.location.origin;
  const apiUrl = `${origin}/api/v1/images`;
  const effectiveToken = token || '<粘贴你刚生成的上传令牌>';
  const authHeaderObj = JSON.stringify({
    Authorization: `Bearer ${effectiveToken}`,
  });

  const picgoJson = JSON.stringify(
    {
      url: apiUrl,
      paramName: 'file',
      jsonPath: 'url',
      customHeader: authHeaderObj,
    },
    null,
    2,
  );

  const sharexObj = {
    Version: '16.1.0',
    Name: tokenName ? `PicCove (${tokenName})` : 'PicCove 图湾直传',
    DestinationType: 'ImageUploader, FileUploader',
    RequestMethod: 'POST',
    RequestURL: apiUrl,
    Body: 'MultipartFormData',
    FileFormName: 'file',
    Headers: {
      Authorization: `Bearer ${effectiveToken}`,
    },
    URL: '{json:url}',
  };
  const sharexJson = JSON.stringify(sharexObj, null, 2);
  const curlCmd = `curl -X POST "${apiUrl}" \\\n  -H "Authorization: Bearer ${effectiveToken}" \\\n  -F "file=@photo.png"`;

  function downloadSharexSxcu() {
    const blob = new Blob([sharexJson + '\n'], {
      type: 'application/json;charset=utf-8',
    });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `piccove-${(tokenName || 'uploader').replace(/[^a-zA-Z0-9_-]/g, '_')}.sxcu`;
    a.click();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
  }

  return (
    <div className="space-y-3.5 text-xs min-w-0">
      {!token && (
        <Alert variant="info" appearance="light" size="sm">
          <AlertContent className="text-xs leading-relaxed">
            安全提示：完整令牌明文仅在「生成上传令牌」成功弹窗展示一次。下方示例使用占位符演示，请把 <code>&lt;粘贴你刚生成的上传令牌&gt;</code> 替换为你保存的真实令牌（若已遗忘旧令牌，直接新建一枚即可）。
          </AlertContent>
        </Alert>
      )}

      <div
        role="tablist"
        aria-label="客户端工具类型"
        className="flex flex-wrap gap-1.5 rounded-xl border border-border bg-muted/25 p-1"
      >
        {TABS.map(([id, label, Icon], idx) => {
          const active = tab === id;
          return (
            <button
              key={id}
              id={`token-guide-tab-${id}`}
              type="button"
              role="tab"
              aria-selected={active}
              aria-controls={`token-guide-panel-${id}`}
              tabIndex={active ? 0 : -1}
              onClick={() => setTab(id)}
              onKeyDown={(e) => {
                if (e.key !== 'ArrowRight' && e.key !== 'ArrowLeft') return;
                e.preventDefault();
                const next =
                  e.key === 'ArrowRight'
                    ? (idx + 1) % TABS.length
                    : (idx - 1 + TABS.length) % TABS.length;
                const nextId = TABS[next][0];
                setTab(nextId);
                document.getElementById(`token-guide-tab-${nextId}`)?.focus();
              }}
              className={cn(
                'cursor-pointer flex items-center justify-center gap-1.5 rounded-lg px-2.5 py-1.5 text-xs font-medium transition-colors',
                active
                  ? 'bg-primary text-primary-foreground shadow-2xs'
                  : 'text-secondary-foreground hover:bg-accent hover:text-foreground',
              )}
            >
              <Icon className="size-3.5 shrink-0" />
              <span className="truncate">{label}</span>
            </button>
          );
        })}
      </div>

      <div
        id={`token-guide-panel-${tab}`}
        role="tabpanel"
        aria-labelledby={`token-guide-tab-${tab}`}
      >
      {tab === 'spiderflow' && (
        <div className="rounded-xl border border-border bg-card p-3.5 space-y-3">
          <p>为 SpiderFlow 或 CMS 选择「业务系统全功能对接」预设。需要匿名外链时，开启「默认公开外链」。</p>
          <p>将下面两项分别复制到业务系统的站点地址和 Bearer Token 栏。客户端用 GET /api/v1/tokens/me 检查权限、剩余配额和发布策略。</p>
          <CopyCodeRow label="站点地址" value={origin} />
          <CopyCodeRow label="Bearer Token" value={effectiveToken} />
        </div>
      )}
      {tab === 'picgo' && (
        <div className="rounded-xl border border-border bg-card p-3.5 space-y-3 leading-relaxed">
          <ol className="list-decimal ps-4 space-y-1.5 text-muted-foreground">
            <li>
              打开 PicGo 桌面端，在左侧 <strong>「插件设置」</strong> 搜索 <code className="rounded bg-muted px-1">web-uploader</code>（自定义 Web 图床）并点击安装。
            </li>
            <li>
              进入左侧 <strong>「图床设置 → 自定义 Web 图床」</strong>，将下方 4 项对应复制填入并设为默认图床：
            </li>
          </ol>

          <div className="grid gap-2.5 sm:grid-cols-2">
            <CopyCodeRow
              label="① API 地址"
              value={apiUrl}
              toastLabel="API 地址已复制"
            />
            <CopyCodeRow
              label="② POST 参数名"
              value="file"
              toastLabel="POST 参数名已复制"
            />
            <CopyCodeRow
              label="③ JSON 路径"
              value="url"
              toastLabel="JSON 路径已复制"
            />
            <CopyCodeRow
              label="④ 自定义请求头"
              value={authHeaderObj}
              toastLabel="自定义请求头已复制"
            />
          </div>

          <details className="rounded-lg border border-border bg-muted/20 p-2.5">
            <summary className="cursor-pointer font-medium text-secondary-foreground select-none">
              查看完整 PicGo JSON 配置片段
            </summary>
            <div className="mt-2">
              <CopyCodeRow
                multiline
                value={picgoJson}
                toastLabel="PicGo 自定义图床配置已复制"
              />
            </div>
          </details>
        </div>
      )}

      {tab === 'typora' && (
        <div className="rounded-xl border border-border bg-card p-3.5 space-y-2.5 leading-relaxed">
          <strong className="block font-semibold text-foreground">
            写 Markdown 粘贴截图自动上传为图床链接
          </strong>
          <ol className="list-decimal ps-4 space-y-2 text-muted-foreground">
            <li>
              先切换到 <strong>「PicGo 图床」</strong>，在电脑上的 PicGo 完成 <code className="rounded bg-muted px-1">web-uploader</code> 配置并设为默认图床。
            </li>
            <li>
              <strong className="text-foreground">Typora 设置</strong>：打开「文件 / 偏好设置 → 图像」，将「插入图片时…」改为 <strong>上传图片</strong>，下方「上传服务」选择 <code className="rounded bg-muted px-1">PicGo (app)</code> 并保持桌面 PicGo 运行，点击「验证图片上传选项」测试通过即可。
            </li>
            <li>
              <strong className="text-foreground">Obsidian 设置</strong>：在社区插件市场安装 <code className="rounded bg-muted px-1">Image auto upload Plugin</code>，默认上传器选 PicGo，确保桌面 PicGo 开启了内置 Server（默认 <code className="rounded bg-muted px-1">http://127.0.0.1:36677/upload</code>）。
            </li>
          </ol>
          <p className="rounded-lg border border-amber-500/30 bg-amber-500/10 px-2.5 py-2 text-amber-800 dark:text-amber-300">
            外链可见性提示：若文章需公开发布给读者阅读，创建令牌时请开启<strong>「默认公开外链」</strong>（私有图片外链仅登录本人及站点管理员可见；注意重复上传已存在的相同图片会沿用原图的公开/私有状态）。
          </p>
        </div>
      )}

      {tab === 'sharex' && (
        <div className="rounded-xl border border-border bg-card p-3.5 space-y-3 leading-relaxed">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="space-y-0.5">
              <strong className="block font-semibold text-foreground">
                Windows ShareX 自定义上传器（一键导入）
              </strong>
              <p className="text-muted-foreground">
                下载下方 <code className="rounded bg-muted px-1">.sxcu</code> 文件后双击打开，ShareX 会自动导入并询问是否设为默认图片上传器。
              </p>
            </div>
            <Button
              type="button"
              size="sm"
              variant="primary"
              onClick={downloadSharexSxcu}
            >
              <Download className="size-3.5" />
              下载 .sxcu 配置文件
            </Button>
          </div>
          <CopyCodeRow
            label="ShareX 自定义上传器 JSON（也可手动导入剪贴板）"
            multiline
            value={sharexJson}
            toastLabel="ShareX 配置已复制"
          />
        </div>
      )}

      {tab === 'curl' && (
        <div className="rounded-xl border border-border bg-card p-3.5 space-y-2.5 leading-relaxed">
          <p className="text-muted-foreground">
            在 Linux / macOS 终端、GitHub Actions 或自动化脚本中直接调用 <code className="rounded bg-muted px-1">POST /api/v1/images</code> 上传图片或视频，响应 JSON 顶层 <code className="rounded bg-muted px-1">url</code> 字段即为直链地址：
          </p>
          <CopyCodeRow
            label="curl 命令示例"
            multiline
            value={curlCmd}
            toastLabel="curl 上传示例已复制"
          />
        </div>
      )}
      </div>
    </div>
  );
}

export default function UploadTokenGuideDialog({
  open,
  onOpenChange,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  return (
    <SetupGuideDialog
      open={open}
      onOpenChange={onOpenChange}
      size="lg"
      title="桌面图床工具与笔记软件接入教程"
      description="将个人 API 令牌接入业务系统或桌面工具，可随时在令牌工作台单独吊销。"
    >
      <UploadTokenGuideContent />
    </SetupGuideDialog>
  );
}
