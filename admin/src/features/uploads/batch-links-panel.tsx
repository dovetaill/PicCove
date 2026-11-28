import { useEffect, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Check, Clock, Copy, Flame, Globe, RefreshCw } from 'lucide-react';
import { toast } from 'sonner';
import { Alert, AlertTitle } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { Textarea } from '@/components/ui/textarea';
import {
  buildSharePayload,
  ShareConfigBuilder,
} from '@/features/gallery/share-config-popover';
import {
  api,
  errorMessage,
  imageLink,
  latestPictures,
  LINK_FORMATS,
  sharingProblem,
  useMe,
  type ImageShareItem,
  type Picture,
} from '@/lib/api';
import { cn } from '@/lib/utils';

const PREFERRED_FORMAT_KEY = 'piccove.preferred.link.format';
const PREFERRED_SPACER_KEY = 'piccove.preferred.link.spacer';

export async function copyTextToClipboard(text: string, label = '链接已复制') {
  try {
    await navigator.clipboard.writeText(text);
    toast.success(label);
    return true;
  } catch {
    toast.error('未能自动复制，请选中下方文本手动复制');
    return false;
  }
}

const SHORT_FORMAT_LABELS: Record<string, string> = {
  url: 'URL 直链',
  markdown: 'Markdown',
  bbcode: 'BBCode 论坛',
  html: 'HTML',
  'markdown-thumbnail': 'MD 缩略图跳转',
  'bbcode-thumbnail': 'BBCode 缩略图跳转',
  'html-thumbnail': 'HTML 缩略图跳转',
};

export function BatchLinksPanel({
  pictures,
  all = false,
  preserveFormatOnChange = true,
  dialogMode = false,
}: {
  pictures: Picture[];
  all?: boolean;
  preserveFormatOnChange?: boolean;
  dialogMode?: boolean;
}) {
  const [format, setFormatState] = useState<string>(() => {
    if (!preserveFormatOnChange) return 'url';
    try {
      const saved = localStorage.getItem(PREFERRED_FORMAT_KEY);
      if (saved && LINK_FORMATS.some(([k]) => k === saved)) {
        return saved;
      }
    } catch {
      // Ignore storage failures.
    }
    return 'url';
  });
  const [doubleNewline, setDoubleNewlineState] = useState<boolean>(() => {
    try {
      return localStorage.getItem(PREFERRED_SPACER_KEY) === '1';
    } catch {
      return false;
    }
  });

  const [publishing, setPublishing] = useState(false);
  const [showShareBuilder, setShowShareBuilder] = useState(false);
  const [sharePreset, setSharePreset] = useState<string>('24h');
  const [customDuration, setCustomDuration] = useState(3);
  const [customUnit, setCustomUnit] = useState<'minutes' | 'hours' | 'days' | 'forever'>('days');
  const [customMaxViews, setCustomMaxViews] = useState('');
  const [customReadMode, setCustomReadMode] = useState<'direct' | 'confirm'>('direct');
  const [creatingShares, setCreatingShares] = useState(false);
  // Maps image.id -> generated temporary share URL so private images can be formatted in order!
  const [shareUrlById, setShareUrlById] = useState<Record<string, ImageShareItem>>({});

  const me = useMe();
  const client = useQueryClient();

  useEffect(() => {
    if (!preserveFormatOnChange) {
      setFormatState('url');
    }
  }, [pictures, preserveFormatOnChange]);

  const setFormat = (next: string) => {
    setFormatState(next);
    try {
      localStorage.setItem(PREFERRED_FORMAT_KEY, next);
    } catch {
      // Ignore storage failures.
    }
  };

  const setDoubleNewline = (next: boolean) => {
    setDoubleNewlineState(next);
    try {
      localStorage.setItem(PREFERRED_SPACER_KEY, next ? '1' : '0');
    } catch {
      // Ignore storage failures.
    }
  };

  const uniqueIdsKey = pictures.map((p) => p.id).join(',');
  const query = useQuery({
    queryKey: ['image-links', all, uniqueIdsKey],
    enabled: pictures.length > 0,
    queryFn: ({ signal }) => latestPictures(pictures, all, signal),
    refetchInterval: (q) =>
      q.state.data?.some((item) =>
        ['pending', 'running'].includes(item.moderation_status),
      )
        ? 5000
        : false,
  });

  // Strictly preserve the exact slot order passed in `pictures`!
  const orderedItems = query.data || pictures;

  const effectiveItems: Picture[] = [];
  let skippedCount = 0;
  const privateEligible: Picture[] = [];
  const seenPrivateIds = new Set<string>();

  for (const item of orderedItems) {
    const shareOverride = shareUrlById[item.id];
    const canTempShare =
      !item.is_public &&
      !item.deleted_at &&
      !['blocked', 'review'].includes(item.moderation_status) &&
      !(
        item.moderation_hold &&
        ['pending', 'running', 'failed'].includes(item.moderation_status)
      ) &&
      item.user_id === me.data?.user.id;

    if (canTempShare && !seenPrivateIds.has(item.id)) {
      seenPrivateIds.add(item.id);
      privateEligible.push(item);
    }

    if (!sharingProblem(item)) {
      effectiveItems.push(item);
    } else if (shareOverride && canTempShare) {
      effectiveItems.push({
        ...item,
        url: shareOverride.url,
        thumbnail_url: shareOverride.url,
      });
    } else {
      skippedCount += 1;
    }
  }

  const separator = doubleNewline ? '\n\n' : '\n';
  const effectiveFormat =
    sharePreset === 'burn' &&
    privateEligible.length > 0 &&
    effectiveItems.some((i) => shareUrlById[i.id]?.read_mode === 'confirm') &&
    format.includes('thumbnail')
      ? 'url'
      : format;

  const text = effectiveItems
    .map((item) => {
      const share = shareUrlById[item.id];
      if (share?.read_mode === 'confirm' && ['bbcode', 'html', 'bbcode-thumbnail', 'html-thumbnail'].includes(effectiveFormat)) {
        // Confirm-read links open an interactive confirmation page rather than raw image bytes.
        return share.url;
      }
      return imageLink(item, effectiveFormat);
    })
    .join(separator);

  const singleItem = orderedItems.length === 1 ? orderedItems[0] : null;
  const singleProblem = singleItem ? sharingProblem(singleItem) : null;

  async function publishAllPrivateAndCopy() {
    if (!privateEligible.length || publishing) return;
    setPublishing(true);
    try {
      if (privateEligible.length > 1) {
        await api('/images/batch', 'POST', {
          ids: privateEligible.map((i) => i.id),
          action: 'visibility',
          is_public: true,
        });
      } else {
        await api(`/images/${privateEligible[0].id}/visibility`, 'PATCH', {
          is_public: true,
        });
      }
      const [refreshed] = await Promise.all([
        query.refetch(),
        client.invalidateQueries({ queryKey: ['images'] }),
      ]);
      const latestList = refreshed.data || orderedItems.map((i) => ({ ...i, is_public: true }));
      const ready = latestList.filter((i) => !sharingProblem(i));
      if (ready.length > 0) {
        await copyTextToClipboard(
          ready.map((i) => imageLink(i, format)).join(separator),
          `已设为公开并复制 ${ready.length} 条外链`,
        );
      } else {
        toast.success('已设为公开');
      }
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setPublishing(false);
    }
  }

  async function generateSharesForPrivate() {
    if (!privateEligible.length || creatingShares) return;
    setCreatingShares(true);
    try {
      const payload = buildSharePayload(
        sharePreset,
        customDuration,
        customUnit,
        customMaxViews,
        customReadMode,
      );
      const nextMap = { ...shareUrlById };
      let createdCount = 0;
      for (const pic of privateEligible) {
        const created = await api<ImageShareItem>(
          `/images/${pic.id}/shares`,
          'POST',
          payload,
        );
        nextMap[pic.id] = created;
        createdCount += 1;
        await client.invalidateQueries({ queryKey: ['image-shares', pic.id] });
      }
      setShareUrlById(nextMap);
      setShowShareBuilder(false);
      const lines = orderedItems
        .flatMap((item) => {
          if (!sharingProblem(item)) return [imageLink(item, format)];
          const sh = nextMap[item.id];
          if (!sh) return [];
          if (sh.read_mode === 'confirm') return [sh.url];
          return [imageLink({ ...item, url: sh.url, thumbnail_url: sh.url }, format)];
        })
        .join(separator);
      await copyTextToClipboard(
        lines,
        `已为 ${createdCount} 张私有图片生成私密分享链接并复制`,
      );
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setCreatingShares(false);
    }
  }

  if (pictures.length === 0) {
    return null;
  }

  if (query.isPending && !query.data) {
    return (
      <div
        className="py-8 text-center text-sm text-muted-foreground"
        role="status"
      >
        正在同步图片最新状态…
      </div>
    );
  }

  if (query.isError) {
    return (
      <div role="alert" className="space-y-3 py-4">
        <p className="text-sm text-destructive">
          {errorMessage(query.error, '无法核对图片状态')}
        </p>
        <Button
          size="sm"
          variant="outline"
          onClick={() => void query.refetch()}
        >
          <RefreshCw />
          重试
        </Button>
      </div>
    );
  }

  return (
    <div className="space-y-3.5">
      {/* Format Switcher Bar */}
      <div className="flex flex-wrap items-center justify-between gap-2.5">
        {dialogMode ? (
          <Select value={format} onValueChange={setFormat}>
            <SelectTrigger
              aria-label="外链格式"
              size="sm"
              className="w-[210px]"
            >
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {LINK_FORMATS.map(([value, fullLabel]) => (
                <SelectItem key={value} value={value}>
                  {fullLabel}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        ) : (
          <div
            role="tablist"
            aria-label="外链格式切换"
            className="flex flex-wrap items-center gap-1 rounded-xl border border-border bg-muted/45 p-1"
          >
            {LINK_FORMATS.map(([value, fullLabel]) => {
              const active = format === value;
              return (
                <button
                  key={value}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  title={fullLabel}
                  onClick={() => setFormat(value)}
                  className={cn(
                    'cursor-pointer rounded-lg px-2.5 py-1.5 text-xs font-medium transition-colors',
                    active
                      ? 'bg-background text-primary shadow-2xs font-semibold'
                      : 'text-muted-foreground hover:text-foreground',
                  )}
                >
                  {SHORT_FORMAT_LABELS[value] || fullLabel}
                </button>
              );
            })}
          </div>
        )}

        <div className="flex flex-wrap items-center gap-2 ms-auto">
          <div
            role="group"
            aria-label="行距分隔模式"
            className="inline-flex h-8 items-center rounded-lg border border-border bg-muted/40 p-0.5 text-xs"
          >
            <button
              type="button"
              onClick={() => setDoubleNewline(false)}
              className={cn(
                'cursor-pointer rounded-md px-2 py-1 transition-colors',
                !doubleNewline
                  ? 'bg-background text-mono font-medium shadow-2xs'
                  : 'text-muted-foreground hover:text-foreground',
              )}
            >
              逐行紧凑
            </button>
            <button
              type="button"
              onClick={() => setDoubleNewline(true)}
              className={cn(
                'cursor-pointer rounded-md px-2 py-1 transition-colors',
                doubleNewline
                  ? 'bg-background text-mono font-medium shadow-2xs'
                  : 'text-muted-foreground hover:text-foreground',
              )}
            >
              空行分隔
            </button>
          </div>

          <Badge variant="secondary" appearance="light" size="sm">
            已按序就绪 {effectiveItems.length} / {orderedItems.length} 条
          </Badge>

          <Button
            variant="primary"
            size="sm"
            disabled={query.isFetching || !effectiveItems.length}
            onClick={() =>
              void copyTextToClipboard(
                text,
                `已按排列顺序复制 ${effectiveItems.length} 条 ${SHORT_FORMAT_LABELS[format] || '链接'}`,
              )
            }
          >
            <Copy />
            复制全部链接
          </Button>
        </div>
      </div>

      {/* Private / Restricted Handling Banner */}
      {privateEligible.length > 0 && (
        <Alert variant="info" appearance="light">
          <div className="w-full space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <AlertTitle>
                {singleProblem ||
                  `所选包含 ${privateEligible.length} 张私有图片（私有原图默认不暴露公开直链）`}
              </AlertTitle>
              <div className="flex flex-wrap items-center gap-2">
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  disabled={creatingShares || publishing}
                  onClick={() => setShowShareBuilder((v) => !v)}
                >
                  {sharePreset === 'burn' ? <Flame /> : <Clock />}
                  {showShareBuilder
                    ? '收起私密分享设置'
                    : '生成限时 / 阅后即焚链接'}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant="primary"
                  disabled={publishing || creatingShares}
                  onClick={() => void publishAllPrivateAndCopy()}
                >
                  <Globe />
                  {publishing ? '正在公开…' : '设为公开并复制'}
                </Button>
              </div>
            </div>

            {showShareBuilder && (
              <div className="rounded-xl border border-border bg-background p-3.5 space-y-3">
                <ShareConfigBuilder
                  preset={sharePreset}
                  onPresetChange={setSharePreset}
                  customDuration={customDuration}
                  onCustomDurationChange={setCustomDuration}
                  customUnit={customUnit}
                  onCustomUnitChange={setCustomUnit}
                  customMaxViews={customMaxViews}
                  onCustomMaxViewsChange={setCustomMaxViews}
                  customReadMode={customReadMode}
                  onCustomReadModeChange={setCustomReadMode}
                />
                <div className="flex justify-end">
                  <Button
                    type="button"
                    size="sm"
                    variant="primary"
                    disabled={creatingShares}
                    onClick={() => void generateSharesForPrivate()}
                  >
                    <Check />
                    {creatingShares
                      ? '正在生成…'
                      : `按此模式生成 ${privateEligible.length} 条私密链接并复制`}
                  </Button>
                </div>
              </div>
            )}
          </div>
        </Alert>
      )}

      {privateEligible.length === 0 && singleProblem && (
        <Alert variant="warning" appearance="light">
          <AlertTitle>{singleProblem}</AlertTitle>
        </Alert>
      )}

      {!singleItem && skippedCount > 0 && (
        <p className="text-xs text-muted-foreground" role="status">
          已跳过 {skippedCount} 张私有或受限图片。
        </p>
      )}

      <Textarea
        aria-label="批量图片链接"
        readOnly
        rows={Math.min(8, Math.max(3, effectiveItems.length * (doubleNewline ? 2 : 1)))}
        value={text}
        onFocus={(e) => e.currentTarget.select()}
        className="font-mono text-xs leading-relaxed"
      />
    </div>
  );
}
