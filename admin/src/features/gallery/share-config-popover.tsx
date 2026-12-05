import { useEffect, useRef, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Clock, Copy, Eye, Flame, Infinity as InfinityIcon, Lock, QrCode, ShieldCheck, Trash2 } from 'lucide-react';
import { toast } from 'sonner';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import { api, errorMessage, type ImageShareItem } from '@/lib/api';
import { copyTextToClipboard, invalidateShareQueries } from '@/lib/image-actions';
import { UrlQrDialog } from './share-qr-dialog';
import { cn, formatDateTime } from '@/lib/utils';

export type ShareCreatePayload = {
  ttl_seconds?: number;
  forever?: boolean;
  max_views?: number;
  read_mode?: 'direct' | 'confirm';
  password?: string;
  allow_download?: boolean;
};

export type SharePresetKey =
  | 'burn'
  | '15m'
  | '1h'
  | '24h'
  | '7d'
  | '30d'
  | 'forever'
  | 'custom';

export const SHARE_PRESETS: Array<{
  key: SharePresetKey;
  label: string;
  desc: string;
}> = [
  { key: 'burn', label: '阅后即焚', desc: '确认查看 1 次即销毁（防聊天软件预抓取）' },
  { key: '15m', label: '15 分钟', desc: '短期快速传递' },
  { key: '1h', label: '1 小时', desc: '1 小时内有效' },
  { key: '24h', label: '24 小时', desc: '1 天内有效' },
  { key: '7d', label: '7 天', desc: '一周内有效' },
  { key: '30d', label: '30 天', desc: '一个月内有效' },
  { key: 'forever', label: '长期有效', desc: '不限时间，随时可手动撤销' },
  { key: 'custom', label: '自定义…', desc: '自由组合分钟/小时/天数与查看次数' },
];

export function buildSharePayload(
  preset: SharePresetKey,
  customDuration: number,
  customUnit: 'minutes' | 'hours' | 'days' | 'forever',
  customMaxViews: string,
  customReadMode: 'direct' | 'confirm',
  password = '',
  allowDownload = true,
): ShareCreatePayload {
  let payload: ShareCreatePayload;
  switch (preset) {
    case 'burn':
      payload = {
        ttl_seconds: 86400 * 7,
        max_views: 1,
        read_mode: 'confirm',
      };
      break;
    case '15m':
      payload = { ttl_seconds: 900, read_mode: 'direct' };
      break;
    case '1h':
      payload = { ttl_seconds: 3600, read_mode: 'direct' };
      break;
    case '24h':
      payload = { ttl_seconds: 86400, read_mode: 'direct' };
      break;
    case '7d':
      payload = { ttl_seconds: 86400 * 7, read_mode: 'direct' };
      break;
    case '30d':
      payload = { ttl_seconds: 86400 * 30, read_mode: 'direct' };
      break;
    case 'forever':
      payload = { forever: true, read_mode: 'direct' };
      break;
    default: {
      payload = {
        read_mode: customReadMode,
      };
      if (customUnit === 'forever') {
        payload.forever = true;
      } else {
        const multiplier =
          customUnit === 'minutes' ? 60 : customUnit === 'hours' ? 3600 : 86400;
        payload.ttl_seconds = Math.max(60, Math.round(customDuration * multiplier));
      }
      if (customMaxViews.trim() !== '') {
        const views = Number(customMaxViews.trim());
        if (!Number.isInteger(views) || views < 1 || views > 1_000_000) {
          throw new Error('最大查看次数需为 1–1,000,000 的整数');
        }
        payload.max_views = views;
      }
      break;
    }
  }
  if (password.length > 0) {
    const count = [...password].length;
    if (count < 4 || count > 32) {
      throw new Error('提取密码须为 4–32 个字符');
    }
    payload.password = password;
  }
  if (!allowDownload) {
    payload.allow_download = false;
  }
  return payload;
}

export function ShareConfigBuilder({
  preset,
  onPresetChange,
  customDuration,
  onCustomDurationChange,
  customUnit,
  onCustomUnitChange,
  customMaxViews,
  onCustomMaxViewsChange,
  customReadMode = 'direct',
  onCustomReadModeChange,
  password = '',
  onPasswordChange,
  allowDownload = true,
  onAllowDownloadChange,
  album = false,
}: {
  preset: SharePresetKey;
  onPresetChange: (value: SharePresetKey) => void;
  customDuration: number;
  onCustomDurationChange: (value: number) => void;
  customUnit: 'minutes' | 'hours' | 'days' | 'forever';
  onCustomUnitChange: (value: 'minutes' | 'hours' | 'days' | 'forever') => void;
  customMaxViews: string;
  onCustomMaxViewsChange: (value: string) => void;
  customReadMode?: 'direct' | 'confirm';
  onCustomReadModeChange?: (value: 'direct' | 'confirm') => void;
  password?: string;
  onPasswordChange?: (value: string) => void;
  allowDownload?: boolean;
  onAllowDownloadChange?: (value: boolean) => void;
  album?: boolean;
}) {
  return (
    <div className="@container space-y-3 min-w-0">
      <div className="flex flex-wrap gap-1.5" role="group" aria-label="私密分享模式预设">
        {SHARE_PRESETS.filter((item) => !album || item.key !== 'burn').map((item) => {
          const active = preset === item.key;
          return (
            <button
              key={item.key}
              type="button"
              onClick={() => {
                onPresetChange(item.key);
                if (item.key === 'burn') {
                  onCustomReadModeChange?.('confirm');
                  onCustomMaxViewsChange('1');
                }
              }}
              className={cn(
                'cursor-pointer inline-flex items-center gap-1 rounded-lg border px-2.5 py-1 text-xs font-medium transition-colors',
                active
                  ? item.key === 'burn'
                    ? 'border-amber-500/60 bg-amber-500/12 text-amber-700 dark:text-amber-300'
                    : 'border-primary bg-primary/10 text-primary'
                  : 'border-border bg-muted/35 text-secondary-foreground hover:bg-accent',
              )}
            >
              {item.key === 'burn' && <Flame className="size-3" />}
              {item.key === 'forever' && <InfinityIcon className="size-3" />}
              {item.label}
            </button>
          );
        })}
      </div>

      {preset === 'burn' && (
        <p className="text-[11.5px] text-amber-700 dark:text-amber-300/90 bg-amber-500/10 border border-amber-500/25 rounded-lg px-2.5 py-1.5 leading-relaxed">
          阅后即焚默认启用防误烧确认页：发到微信、Telegram、论坛被机器人预抓取不会消耗次数，仅接收者本人点击展开查看 1 次后立即销毁（最长保留 7 天）。
        </p>
      )}

      {preset === 'custom' && (
        <div className="rounded-xl border border-border bg-muted/25 p-3 space-y-3 min-w-0">
          <div className="grid grid-cols-1 @md:grid-cols-2 gap-2.5">
            <div className="space-y-1.5 min-w-0">
              <Label className="text-xs">有效时长</Label>
              <div className="flex items-center gap-1.5 min-w-0">
                {customUnit !== 'forever' && (
                  <Input
                    variant="sm"
                    type="number"
                    min={1}
                    max={customUnit === 'days' ? 3650 : customUnit === 'hours' ? 87600 : 525600}
                    value={customDuration}
                    onChange={(e) =>
                      onCustomDurationChange(Math.max(1, Number(e.target.value) || 1))
                    }
                    aria-label="自定义时长数值"
                    className="w-20 shrink-0 tabular-nums"
                  />
                )}
                <Select
                  value={customUnit}
                  onValueChange={(v) =>
                    onCustomUnitChange(v as 'minutes' | 'hours' | 'days' | 'forever')
                  }
                >
                  <SelectTrigger size="sm" aria-label="自定义时长单位" className="flex-1 min-w-0">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="minutes">分钟</SelectItem>
                    <SelectItem value="hours">小时</SelectItem>
                    <SelectItem value="days">天</SelectItem>
                    <SelectItem value="forever">不限时长（永久至撤销）</SelectItem>
                  </SelectContent>
                </Select>
              </div>
            </div>

            <div className="space-y-1.5 min-w-0">
              <Label className="text-xs">最多允许查看次数</Label>
              <div className="flex flex-wrap items-center gap-1.5 min-w-0">
                <Input
                  variant="sm"
                  type="text"
                  inputMode="numeric"
                  placeholder="留空为不限次数"
                  value={customMaxViews}
                  onChange={(e) => onCustomMaxViewsChange(e.target.value)}
                  aria-label="自定义最大查看次数"
                  className="flex-1 min-w-[110px] tabular-nums"
                />
                <div className="inline-flex items-center gap-1 shrink-0">
                  {['1', '5', '10'].map((cnt) => (
                    <button
                      key={cnt}
                      type="button"
                      onClick={() => onCustomMaxViewsChange(cnt)}
                      className={cn(
                        'cursor-pointer rounded-md border px-2 h-7 text-xs tabular-nums shrink-0',
                        customMaxViews === cnt
                          ? 'border-primary bg-primary/10 text-primary font-medium'
                          : 'border-border text-muted-foreground hover:text-foreground',
                      )}
                    >
                      {cnt}次
                    </button>
                  ))}
                </div>
              </div>
            </div>
          </div>

          {!album && <div className="space-y-1.5">
            <Label className="text-xs">链接打开方式</Label>
            <Select
              value={customReadMode}
              onValueChange={(v) => onCustomReadModeChange?.(v as 'direct' | 'confirm')}
            >
              <SelectTrigger size="sm" aria-label="分享读取方式">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="direct">
                  图片直链模式（可直接嵌入论坛 [img] / Markdown）
                </SelectItem>
                <SelectItem value="confirm">
                  防预抓取确认页（适合严格限次 / 聊天软件私发）
                </SelectItem>
              </SelectContent>
            </Select>
          </div>}
        </div>
      )}

      {(onPasswordChange || onAllowDownloadChange) && (
        <div className="grid grid-cols-1 @md:grid-cols-2 gap-2.5 rounded-xl border border-border/80 bg-muted/20 p-2.5 min-w-0">
          {onPasswordChange && (
            <div className="space-y-1 min-w-0">
              <Label className="text-xs flex items-center gap-1">
                <Lock className="size-3 text-muted-foreground" />
                提取密码（可选）
              </Label>
              <Input
                variant="sm"
                type="text"
                autoComplete="off"
                maxLength={32}
                placeholder="留空免密，支持 4–32 位"
                aria-label="分享提取密码"
                value={password}
                onChange={(e) => onPasswordChange(e.target.value)}
              />
            </div>
          )}
          {onAllowDownloadChange && (
            <div className="flex items-center justify-between gap-2 rounded-lg border border-border/60 bg-background/60 px-2.5 py-2 min-w-0">
              <div className="min-w-0">
                <p className="text-xs font-medium text-mono truncate">
                  {album ? '允许下载与打包' : '允许保存原图'}
                </p>
                <p className="text-[11px] text-muted-foreground truncate">
                  {album ? '开启后访客可打包 ZIP' : '关闭则仅限网页在线浏览'}
                </p>
              </div>
              <Switch
                className="shrink-0"
                checked={allowDownload}
                onCheckedChange={onAllowDownloadChange}
                aria-label="允许下载"
              />
            </div>
          )}
        </div>
      )}
    </div>
  );
}

export function SingleImageShareSection({
  imageId,
  initiallyExpanded = false,
  canCreate,
}: {
  imageId: string;
  initiallyExpanded?: boolean;
  canCreate: boolean;
}) {
  const client = useQueryClient();
  const [preset, setPreset] = useState<SharePresetKey>('24h');
  const [customDuration, setCustomDuration] = useState(3);
  const [customUnit, setCustomUnit] = useState<'minutes' | 'hours' | 'days' | 'forever'>('days');
  const [customMaxViews, setCustomMaxViews] = useState('');
  const [customReadMode, setCustomReadMode] = useState<'direct' | 'confirm'>('direct');
  const [password, setPassword] = useState('');
  const [allowDownload, setAllowDownload] = useState(true);
  const [creating, setCreating] = useState(false);
  const [revokingId, setRevokingId] = useState<string | null>(null);
  const [expanded, setExpanded] = useState(initiallyExpanded);
  const sectionRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (initiallyExpanded) sectionRef.current?.scrollIntoView({ block: 'start' });
  }, [initiallyExpanded]);

  const shares = useQuery({
    queryKey: ['image-shares', imageId],
    queryFn: () => api<ImageShareItem[]>(`/images/${imageId}/shares`),
    enabled: expanded,
  });

  async function handleCreate() {
    if (creating) return;
    setCreating(true);
    try {
      const payload = buildSharePayload(
        preset,
        customDuration,
        customUnit,
        customMaxViews,
        customReadMode,
        password,
        allowDownload,
      );
      const created = await api<ImageShareItem>(
        `/images/${imageId}/shares`,
        'POST',
        payload,
      );
      setExpanded(true);
      setPassword('');
      await invalidateShareQueries(client, 'image', imageId);
      await copyTextToClipboard(
        created.url,
        preset === 'burn'
          ? '阅后即焚私密链接已生成并复制'
          : payload.password
            ? '加密私密分享链接已生成并复制'
            : '私密分享链接已生成并复制',
      );
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setCreating(false);
    }
  }

  async function handleRevoke(shareId: string) {
    if (revokingId) return;
    setRevokingId(shareId);
    try {
      await api(`/images/${imageId}/shares/${shareId}`, 'DELETE');
      await invalidateShareQueries(client, 'image', imageId);
      toast.success('私密链接已撤销');
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setRevokingId(null);
    }
  }

  const [qrUrl, setQrUrl] = useState<string | null>(null);

  return (
    <div ref={sectionRef} className="space-y-3 border-t border-border pt-5 min-w-0">
      <div className="flex items-center justify-between gap-2 min-w-0">
        <span className="min-w-0 text-xs font-semibold uppercase tracking-wider text-muted-foreground flex items-center gap-1.5">
          <Clock className="size-3.5 shrink-0" />
          <span className="truncate">受控私密分享（阅后即焚 / 限时限次）</span>
        </span>
        <Button
          type="button"
          size="sm"
          variant="ghost"
          className="h-6 px-2 text-xs shrink-0"
          onClick={() => setExpanded((v) => !v)}
        >
          {expanded ? '收起记录' : '查看已有链接'}
        </Button>
      </div>

      {canCreate && (
        <>
          <p className="text-xs text-muted-foreground">
            无需将私有原图公开，按需生成阅后即焚、限时或限定次数的专属链接。
          </p>

          <ShareConfigBuilder
            preset={preset}
            onPresetChange={setPreset}
            customDuration={customDuration}
            onCustomDurationChange={setCustomDuration}
            customUnit={customUnit}
            onCustomUnitChange={setCustomUnit}
            customMaxViews={customMaxViews}
            onCustomMaxViewsChange={setCustomMaxViews}
            customReadMode={customReadMode}
            onCustomReadModeChange={setCustomReadMode}
            password={password}
            onPasswordChange={setPassword}
            allowDownload={allowDownload}
            onAllowDownloadChange={setAllowDownload}
          />

          <Button
            type="button"
            size="sm"
            variant={preset === 'burn' ? 'primary' : 'outline'}
            className="w-full"
            disabled={creating}
            onClick={() => void handleCreate()}
          >
            {preset === 'burn' ? <Flame /> : <Copy />}
            {creating
              ? '正在生成…'
              : preset === 'burn'
                ? '生成并复制阅后即焚链接'
                : '生成并复制私密分享链'}
          </Button>
        </>
      )}

      {expanded && (
        <div className="space-y-2 pt-1">
          {shares.isPending ? (
            <p className="text-xs text-muted-foreground">正在加载生效中的私密链接…</p>
          ) : shares.isError ? (
            <p role="alert" className="text-xs text-destructive">{errorMessage(shares.error)}</p>
          ) : !shares.data?.length ? (
            <p className="text-xs text-muted-foreground">当前没有生效中的私密分享链接</p>
          ) : (
            shares.data.map((item) => (
              <div
                key={item.id}
                className="min-w-0 overflow-hidden rounded-lg border border-border bg-muted/30 px-3 py-2 text-xs space-y-1.5"
              >
                <div className="flex items-center justify-between gap-2 min-w-0">
                  <code
                    title={item.url}
                    className="min-w-0 flex-1 font-mono truncate select-all"
                  >
                    {item.url}
                  </code>
                  <div className="flex items-center gap-1 shrink-0">
                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      className="h-6.5 px-2 text-xs"
                      onClick={() => setQrUrl(item.url)}
                    >
                      <QrCode className="size-3" />
                      二维码
                    </Button>
                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      className="h-6.5 px-2 text-xs"
                      onClick={() => void copyTextToClipboard(item.url)}
                    >
                      复制
                    </Button>
                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      className="h-6.5 px-2 text-xs text-destructive hover:text-destructive"
                      disabled={revokingId === item.id}
                      onClick={() => void handleRevoke(item.id)}
                    >
                      <Trash2 className="size-3" />
                      撤销
                    </Button>
                  </div>
                </div>
                <div className="flex flex-wrap items-center gap-2 text-[11px] text-muted-foreground tabular-nums">
                  {item.has_password && (
                    <Badge size="xs" variant="info" appearance="light">
                      <Lock className="size-2.5" />
                      密码保护
                    </Badge>
                  )}
                  {item.allow_download === false && (
                    <Badge size="xs" variant="secondary" appearance="light">
                      禁止下载
                    </Badge>
                  )}
                  {item.read_mode === 'confirm' && (
                    <Badge size="xs" variant="warning" appearance="light">
                      <ShieldCheck className="size-2.5" />
                      确认页防误烧
                    </Badge>
                  )}
                  <span className="inline-flex items-center gap-1">
                    <Eye className="size-3" />
                    已读 {item.view_count ?? 0}
                    {item.max_views ? ` / ${item.max_views} 次` : ' 次（不限）'}
                  </span>
                  <span>·</span>
                  <span>
                    {item.expires_at
                      ? `有效至 ${formatDateTime(item.expires_at)}`
                      : '长期有效'}
                  </span>
                </div>
              </div>
            ))
          )}
        </div>
      )}
      <UrlQrDialog url={qrUrl} onClose={() => setQrUrl(null)} />
    </div>
  );
}
