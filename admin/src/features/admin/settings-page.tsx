import { buildAlbumTreeOptions } from '@/lib/albums-tree';
import { lazy, Suspense, useEffect, useState, type FormEvent } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  ArrowRightLeft,
  BookOpen,
  Check,
  CheckCircle2,
  ChevronsUpDown,
  FolderInput,
  HardDrive,
  ListTodo,
  RefreshCw,
  Server,
  SlidersHorizontal,
  Sparkles,
  Users,
} from 'lucide-react';
import { Link, useLocation, useNavigate } from 'react-router-dom';
import { toast } from 'sonner';
import { Toolbar, ToolbarHeading } from '@/components/layout/page-toolbar';
import { Alert, AlertContent, AlertIcon } from '@/components/ui/alert';
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardHeading,
  CardTitle,
  CardToolbar,
} from '@/components/ui/card';
import { Checkbox } from '@/components/ui/checkbox';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from '@/components/ui/popover';
import { Progress } from '@/components/ui/progress';
import { ScrollArea } from '@/components/ui/scroll-area';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import {
  api,
  errorMessage,
  size,
  useSettings,
  type Account,
  type Album,
  type FileJob,
  type FileJobItem,
  type ImportCandidate,
  type Page,
  useStorageLocations, STORAGE_CATEGORIES, STORAGE_TYPES, type StorageCategory, type StorageKind, type StorageLocation,
} from '@/lib/api';
import { cn } from '@/lib/utils';
import { AiSettingsPanel, SmartSettingsPanel } from './settings-ai-panels';
import { SystemServiceCard } from './system-service-card';

import { MediaLimitsCard } from './media-limits-card';
import { StorageLocationCard } from './storage-location-card';
import { OAUTH_ERROR_DETAILS } from './storage-oauth-helpers';
import type { OAuthSession } from './storage-config-dialog';

const StorageConfigDialog = lazy(() => import('./storage-config-dialog'));
const AdminConfigGuides = lazy(() => import('./admin-config-guides'));

const PRIMARY_SECTIONS = [
  ['site', '站点与媒体策略', SlidersHorizontal],
  ['storage', '存储与数据流转', HardDrive],
  ['ai', 'AI 与智能相册', Sparkles],
  ['system', '版本与服务', Server],
] as const;

type PrimarySectionId = (typeof PRIMARY_SECTIONS)[number][0];

type SectionId =
  | 'site'
  | 'registration'
  | 'storage'
  | 'migration'
  | 'import'
  | 'jobs'
  | 'ai'
  | 'smart'
  | 'system';

const STORAGE_SUBTABS = [
  ['storage', '存储位置', HardDrive],
  ['migration', '图片迁移', ArrowRightLeft],
  ['import', '批量导入', FolderInput],
  ['jobs', '任务记录', ListTodo],
] as const;

const AI_SUBTABS = [
  ['ai', 'AI 生图与审核', Sparkles],
  ['smart', '智能相册与逆地理', Users],
] as const;

const ALL_HASH_IDS: SectionId[] = [
  'site',
  'registration',
  'storage',
  'migration',
  'import',
  'jobs',
  'ai',
  'smart',
  'system',
];

function primaryOf(section: SectionId): PrimarySectionId {
  switch (section) {
    case 'site':
    case 'registration':
      return 'site';
    case 'storage':
    case 'migration':
    case 'import':
    case 'jobs':
      return 'storage';
    case 'ai':
    case 'smart':
      return 'ai';
    case 'system':
      return 'system';
  }
}

const JOB_LABELS: Record<string, string> = {
  queued: '排队中',
  running: '执行中',
  completed: '已完成',
  failed: '失败',
  migration: '存储迁移',
  cleanup: '清理旧副本',
  import: '批量导入',
};

function RegistrationPanel() {
  const settings = useSettings();
  const client = useQueryClient();
  const [busy, setBusy] = useState(false);

  async function saveContact(e: FormEvent<HTMLFormElement>) {
    e.preventDefault();
    const contact = String(new FormData(e.currentTarget).get('contact_url') ?? '').trim();
    setBusy(true);
    try {
      await api('/settings', 'PATCH', { contact_url: contact || null });
      await client.invalidateQueries({ queryKey: ['settings'] });
      toast.success('站点联系地址已保存');
    } catch (error) { toast.error(errorMessage(error)); }
    finally { setBusy(false); }
  }

  async function toggleOpen(open: boolean) {
    setBusy(true);
    try {
      await api('/settings', 'PATCH', { registration_open: open });
      await Promise.all([
        client.invalidateQueries({ queryKey: ['settings'] }),
        client.invalidateQueries({ queryKey: ['admin-overview'] }),
      ]);
      toast.success(open ? '已开启公开注册' : '已关闭公开注册');
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setBusy(false);
    }
  }

  async function saveRetention(e: FormEvent<HTMLFormElement>) {
    e.preventDefault();
    const raw = Number(new FormData(e.currentTarget).get('trash_retention_days'));
    if (!Number.isInteger(raw) || raw < 1 || raw > 365) {
      toast.error('回收站保留天数须为 1–365 天');
      return;
    }
    setBusy(true);
    try {
      await api('/settings', 'PATCH', { trash_retention_days: raw });
      await client.invalidateQueries({ queryKey: ['settings'] });
      toast.success('回收站保留策略已保存');
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="space-y-4"><Card>
      <CardHeader>
        <CardHeading>
          <CardTitle>用户注册与站点策略</CardTitle>
          <CardDescription>控制公开注册开关、回收站保留时长与站点联系地址</CardDescription>
        </CardHeading>
      </CardHeader>
      <CardContent className="space-y-4">
        <div className="flex items-center justify-between gap-4 rounded-xl border border-border p-4 min-w-0">
          <div className="space-y-1 min-w-0">
            <h3 id="registration-label" className="text-sm font-semibold text-mono">
              允许新用户自助注册
            </h3>
            <p className="text-xs text-muted-foreground">
              新注册账号默认分配 1 GiB 配额；关闭后仅管理员可手动创建账号
            </p>
          </div>
          <Switch
            className="shrink-0"
            aria-labelledby="registration-label"
            checked={settings.data?.registration_open || false}
            disabled={busy || !settings.data}
            onCheckedChange={(v) => void toggleOpen(v)}
          />
        </div>
        {settings.data && (
          <form
            key={`retention-${settings.data.trash_retention_days ?? 30}`}
            className="space-y-2"
            onSubmit={(e) => void saveRetention(e)}
          >
            <Label htmlFor="trash-retention-days">回收站自动清理保留天数（1–365 天）</Label>
            <div className="flex flex-col sm:flex-row gap-2">
              <Input
                id="trash-retention-days"
                name="trash_retention_days"
                type="number"
                min={1}
                max={365}
                className="sm:max-w-[180px] tabular-nums"
                defaultValue={settings.data.trash_retention_days ?? 30}
              />
              <Button type="submit" variant="outline" className="shrink-0" disabled={busy}>
                保存保留天数
              </Button>
            </div>
          </form>
        )}
        {settings.data && <form key={settings.data.contact_url ?? ''} className="space-y-2" onSubmit={(e) => void saveContact(e)}>
          <Label htmlFor="contact-url">站点联系地址（Contact URL）</Label>
          <div className="flex flex-col sm:flex-row gap-2"><Input id="contact-url" name="contact_url" type="url" maxLength={500} className="flex-1" defaultValue={settings.data.contact_url ?? ''} placeholder="https:// 或 mailto:，留空恢复默认" />
            <Button type="submit" variant="outline" className="shrink-0" disabled={busy}>保存联系地址</Button>
          </div>
        </form>}
      </CardContent>
    </Card>
    {settings.isError && <p role="alert">{errorMessage(settings.error)}</p>}
    {settings.data && <MediaLimitsCard key={`${settings.data.max_image_bytes}-${settings.data.max_video_bytes}-${settings.data.video_upload_enabled}`} settings={settings.data} />}
    </div>
  );
}

function StorageLocationsPanel() {
  const [removing, setRemoving] = useState<StorageLocation | null>(null);
  const client = useQueryClient();
  const [busy, setBusy] = useState(false);

  const [category, setCategory] = useState<StorageCategory | 'all'>('all');
  const [dialog, setDialog] = useState<
    | {
        target: 'new' | StorageLocation;
        initialKind?: StorageKind;
        initialGuideStep?: number;
      }
    | null
  >(null);
  const [ticket, setTicket] = useState(() =>
    new URLSearchParams(window.location.search).get('oauth_ticket'),
  );
  const [oauthFeedback, setOauthFeedback] = useState<
    | {
        type: 'error';
        code: string;
        kind?: StorageKind;
        storageId?: string;
      }
    | { type: 'reauthorized'; storageId: string }
    | null
  >(() => {
    const p = new URLSearchParams(window.location.search);
    const err = p.get('oauth_error');
    if (err) {
      const k = p.get('kind');
      return {
        type: 'error',
        code: err,
        kind: k === 'gdrive' || k === 'onedrive' ? k : undefined,
        storageId: p.get('storage_id') || undefined,
      };
    }
    const reauthId = p.get('oauth_reauthorized');
    if (reauthId) return { type: 'reauthorized', storageId: reauthId };
    return null;
  });
  const navigate = useNavigate();
  const session = useQuery({
    queryKey: ['storage-oauth-session', ticket],
    queryFn: () => api<OAuthSession>(`/storage-oauth/session/${encodeURIComponent(ticket!)}`),
    enabled: !!ticket, retry: false, staleTime: Infinity, gcTime: 0,
  });
  useEffect(() => {
    const params = new URLSearchParams(window.location.search);
    const keys = ['oauth_ticket', 'oauth_error', 'kind', 'storage_id', 'oauth_reauthorized'];
    if (keys.some((k) => params.has(k))) {
      for (const k of keys) params.delete(k);
      navigate({ search: params.toString(), hash: '#settings-storage' }, { replace: true });
    }
  }, [navigate, ticket, oauthFeedback]);
  const locations = useStorageLocations();

  async function handleAdd(e: FormEvent<HTMLFormElement>) {
    e.preventDefault();
    if (busy) return;
    const formEl = e.currentTarget;
    const path = String(new FormData(formEl).get('path') || '').trim();
    setBusy(true);
    try {
      await api('/storage-locations', 'POST', { path });
      formEl.reset();
      await client.invalidateQueries({ queryKey: ['storage-locations'] });
      toast.success('存储位置已添加');
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setBusy(false);
    }
  }

  async function removeLocation() {
    if (!removing) return;
    setBusy(true);
    try {
      await api(`/storage-locations/${removing.id}`, 'DELETE');
      setRemoving(null);
      await client.invalidateQueries({ queryKey: ['storage-locations'] });
      toast.success('存储目录已移除');
    } catch (error) { toast.error(errorMessage(error)); }
    finally { setBusy(false); }
  }

  async function selectDefault(id: string) {
    if (busy) return;
    setBusy(true);
    try {
      await api(`/storage-locations/${id}/default`, 'POST');
      await client.invalidateQueries({ queryKey: ['storage-locations'] });
      toast.success('默认写入存储已切换');
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setBusy(false);
    }
  }

  async function probe(id: string) {
    setBusy(true);
    try {
      await api(`/storage-locations/${id}/probe`, 'POST');
      toast.success('连接测试成功');
    } catch (e) { toast.error(errorMessage(e)); }
    finally {
      await client.invalidateQueries({ queryKey: ['storage-locations'] });
      setBusy(false);
    }
  }

  return (
    <Card>
      <CardHeader>
        <CardHeading>
          <CardTitle>存储位置管理</CardTitle>
          <CardDescription>
            本机磁盘位于当前 PicCove 宿主机。远程服务器、对象存储与授权云盘可以各自添加多个实例。切换默认存储只影响后续上传。
          </CardDescription>
        </CardHeading>
      </CardHeader>
      <CardContent className="space-y-6">
        <div className="flex flex-wrap gap-2">
          <Button onClick={() => setDialog({ target: 'new' })}>
            添加远程 / 云端存储
          </Button>
        </div>
        {oauthFeedback?.type === 'reauthorized' && (() => {
          const reauthLoc = locations.data?.items.find(
            (item) =>
              item.id === oauthFeedback.storageId &&
              (item.kind === 'gdrive' || item.kind === 'onedrive'),
          );
          return (
            <Alert variant="success" appearance="light" size="sm" close onClose={() => setOauthFeedback(null)}>
              <AlertIcon>
                <CheckCircle2 className="size-4" />
              </AlertIcon>
              <AlertContent className="flex flex-wrap items-center justify-between gap-2 text-xs">
                <span>云盘实例已完成重新授权并恢复就绪，建议点击测试连接确认读写。</span>
                {reauthLoc && (
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    disabled={busy}
                    onClick={() => {
                      setOauthFeedback(null);
                      void probe(reauthLoc.id);
                    }}
                  >
                    立即测试连接
                  </Button>
                )}
              </AlertContent>
            </Alert>
          );
        })()}
        {oauthFeedback?.type === 'error' && (() => {
          const info = OAUTH_ERROR_DETAILS[oauthFeedback.code] ?? {
            title: '云盘授权未完成',
            description: '浏览器授权过程未成功结束，请打开教程核对回调地址与客户端凭据后重试。',
            step: 1,
          };
          const expectsExisting = Boolean(oauthFeedback.storageId);
          const matchedLoc = oauthFeedback.storageId
            ? locations.data?.items.find((item) => item.id === oauthFeedback.storageId)
            : undefined;
          const missingTarget =
            expectsExisting && !locations.isPending && !matchedLoc;
          return (
            <Alert variant="warning" appearance="light" size="sm" close onClose={() => setOauthFeedback(null)}>
              <AlertContent className="space-y-2 text-xs leading-relaxed">
                <div className="font-semibold text-foreground">{info.title}</div>
                <p className="text-muted-foreground">{info.description}</p>
                {missingTarget ? (
                  <p className="text-destructive">
                    原存储实例已不存在或已被移除，无法对该实例发起重新授权。
                  </p>
                ) : (
                  <div className="flex flex-wrap gap-2">
                    <Button
                      type="button"
                      size="sm"
                      variant="primary"
                      disabled={expectsExisting && locations.isPending}
                      onClick={() => {
                        setDialog({
                          target: expectsExisting ? matchedLoc! : 'new',
                          initialKind: matchedLoc?.kind ?? oauthFeedback.kind ?? 'gdrive',
                          initialGuideStep: info.step,
                        });
                      }}
                    >
                      <BookOpen className="size-3.5" />
                      查看对应排错步骤
                    </Button>
                    <Button
                      type="button"
                      size="sm"
                      variant="outline"
                      disabled={expectsExisting && locations.isPending}
                      onClick={() => {
                        setDialog({
                          target: expectsExisting ? matchedLoc! : 'new',
                          initialKind: matchedLoc?.kind ?? oauthFeedback.kind ?? 'gdrive',
                        });
                      }}
                    >
                      重新配置 / 发起授权
                    </Button>
                  </div>
                )}
              </AlertContent>
            </Alert>
          );
        })()}
        <div role="group" aria-label="存储分类" className="flex flex-wrap gap-2">
          {(['all', ...Object.keys(STORAGE_CATEGORIES)] as const).map(k => <Button key={k} size="sm"
            variant={category === k ? 'primary' : 'outline'} aria-pressed={category === k}
            onClick={() => setCategory(k as typeof category)}>{k === 'all' ? '全部' : STORAGE_CATEGORIES[k as StorageCategory]}</Button>)}
        </div>
        {ticket && session.isPending && <p role="status">正在读取授权账号…</p>}
        {session.isError && ticket && (
          <div role="alert" className="flex flex-wrap items-center gap-2 rounded-xl border border-destructive/30 bg-destructive/5 p-3 text-xs text-destructive">
            <span>{errorMessage(session.error)}</span>
            <Button size="sm" variant="outline" onClick={() => void session.refetch()}>
              重新读取票据
            </Button>
            <Button
              size="sm"
              variant="primary"
              onClick={() => {
                setTicket(null);
                setDialog({ target: 'new', initialKind: 'gdrive' });
              }}
            >
              重新发起云盘授权
            </Button>
          </div>
        )}
        {locations.isPending ? (
          <p className="text-sm text-muted-foreground" role="status">
            正在读取存储目录…
          </p>
        ) : locations.isError ? (
          <div role="alert" className="space-y-2">
            <p className="text-sm text-destructive">
              {errorMessage(locations.error)}
            </p>
            <Button
              size="sm"
              variant="outline"
              onClick={() => void locations.refetch()}
            >
              重试
            </Button>
          </div>
        ) : (
          <div className="space-y-3">
            {locations.data.items.filter(loc => category === 'all' || STORAGE_TYPES[loc.kind].category === category).map(loc =>
              <StorageLocationCard key={loc.id} loc={loc} busy={busy} select={() => void selectDefault(loc.id)} probe={() => void probe(loc.id)}
                edit={() => setDialog({ target: loc })}
                reauth={
                  loc.kind !== 'local'
                    ? () =>
                        setDialog({
                          target: loc,
                          initialGuideStep:
                            loc.kind === 'gdrive' || loc.kind === 'onedrive'
                              ? 2
                              : undefined,
                        })
                    : undefined
                }
                remove={() => setRemoving(loc)} />)}
          </div>
        )}

        <form
          onSubmit={(e) => void handleAdd(e)}
          className="border-t border-border pt-5 space-y-3"
        >
          <div className="space-y-1">
            <Label htmlFor="storage-path">添加新存储位置</Label>
            {locations.data && locations.data.allowed_roots.length > 0 && (
              <p className="text-xs text-muted-foreground">
                允许挂载根目录：
                {locations.data.allowed_roots.map((r) => (
                  <code
                    key={r}
                    className="mx-1 break-all rounded bg-muted px-1.5 py-0.5 font-mono"
                  >
                    {r}
                  </code>
                ))}
              </p>
            )}
          </div>
          <div className="flex flex-col sm:flex-row gap-2.5">
            <Input
              id="storage-path"
              name="path"
              required
              placeholder="例如 /storage/pictures"
              className="flex-1"
            />
            <Button type="submit" disabled={busy}>
              添加位置
            </Button>
          </div>
        </form>
        {(dialog || (ticket && session.data)) && <Suspense fallback={<p role="status">正在打开存储配置…</p>}>
          <StorageConfigDialog
            key={
              dialog
                ? `${dialog.target === 'new' ? 'new' : dialog.target.id}-${dialog.initialKind ?? ''}-${dialog.initialGuideStep ?? ''}`
                : ticket
            }
            location={dialog && dialog.target !== 'new' ? dialog.target : undefined}
            grant={!dialog && ticket && session.data ? { ticket, session: session.data } : undefined}
            oauthRedirectUri={locations.data?.oauth_redirect_uri}
            initialKind={dialog?.initialKind}
            initialGuideStep={dialog?.initialGuideStep}
            onClose={() => dialog ? setDialog(null) : setTicket(null)} />
        </Suspense>}
        <AlertDialog open={!!removing} onOpenChange={(open) => { if (!open && !busy) setRemoving(null); }}>
          <AlertDialogContent>
            <AlertDialogHeader><AlertDialogTitle>移除存储目录？</AlertDialogTitle>
              <AlertDialogDescription className="break-all">从存储位置列表移除 {removing?.name || removing?.path}。</AlertDialogDescription></AlertDialogHeader>
            <AlertDialogFooter><AlertDialogCancel disabled={busy}>取消</AlertDialogCancel>
              <AlertDialogAction variant="destructive" disabled={busy} onClick={(e) => { e.preventDefault(); void removeLocation(); }}>确认移除</AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      </CardContent>
    </Card>
  );
}

function MigrationPanel({ onJobCreated }: { onJobCreated: (id: string) => void }) {
  const [source, setSource] = useState('');
  const [target, setTarget] = useState('');
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const client = useQueryClient();

  const locations = useStorageLocations();

  async function executeMigrate() {
    if (busy) return;
    setBusy(true);
    try {
      const created = await api<{ id: string }>('/file-jobs/migrate', 'POST', {
        source_id: source,
        target_id: target,
      });
      await Promise.all([
        client.invalidateQueries({ queryKey: ['storage-locations'] }),
        client.invalidateQueries({ queryKey: ['file-jobs'] }),
      ]);
      toast.success('存储迁移任务已创建');
      setConfirmOpen(false);
      onJobCreated(created.id);
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setBusy(false);
    }
  }

  const options = locations.data?.items.map((loc) => (
    <SelectItem key={loc.id} value={loc.id}>
      {loc.name || loc.path}
    </SelectItem>
  ));

  return (
    <>
      <Card>
        <CardHeader>
          <CardHeading>
            <CardTitle>跨存储平滑迁移</CardTitle>
            <CardDescription>
              将源目录原图完整复制并校验后切换至目标目录，全程保持图片外链不变
            </CardDescription>
          </CardHeading>
        </CardHeader>
        <CardContent className="space-y-5">
          <div className="grid sm:grid-cols-2 gap-4">
            <div className="space-y-2">
              <Label>源存储位置</Label>
              <Select value={source} onValueChange={setSource}>
                <SelectTrigger aria-label="原存储位置">
                  <SelectValue placeholder="选择源目录" />
                </SelectTrigger>
                <SelectContent>{options}</SelectContent>
              </Select>
            </div>
            <div className="space-y-2">
              <Label>目标存储位置</Label>
              <Select value={target} onValueChange={setTarget}>
                <SelectTrigger aria-label="目标存储位置">
                  <SelectValue placeholder="选择目标目录" />
                </SelectTrigger>
                <SelectContent>{options}</SelectContent>
              </Select>
            </div>
          </div>

          <Button
            disabled={busy || !source || !target || source === target}
            onClick={() => setConfirmOpen(true)}
          >
            <ArrowRightLeft />
            开始迁移
          </Button>
        </CardContent>
      </Card>

      <AlertDialog open={confirmOpen} onOpenChange={setConfirmOpen}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>确认启动存储迁移？</AlertDialogTitle>
            <AlertDialogDescription>
              若源目录当前为默认写入位置，默认写入也将一并切换到目标目录。旧目录原图副本会暂时保留，迁移完成后可在任务记录中安全清理。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={busy}>取消</AlertDialogCancel>
            <AlertDialogAction
              disabled={busy}
              onClick={(e) => {
                e.preventDefault();
                void executeMigrate();
              }}
            >
              {busy ? '创建中…' : '确认开始迁移'}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}

function BatchImportPanel({
  onJobCreated,
}: {
  onJobCreated: (id: string) => void;
}) {
  const [userSearch, setUserSearch] = useState('');
  const [userPickerOpen, setUserPickerOpen] = useState(false);
  const [selectedUser, setSelectedUser] = useState<{
    id: string;
    username: string;
  } | null>(null);
  const [albumId, setAlbumId] = useState('none');
  const [isPublic, setIsPublic] = useState(false);
  const [chosen, setChosen] = useState(new Map<string, ImportCandidate>());
  const [scanned, setScanned] = useState(false);
  const [page, setPage] = useState(1);
  const [legacyPrefix, setLegacyPrefix] = useState('');
  const [busy, setBusy] = useState(false);
  const [guideOpen, setGuideOpen] = useState(false);
  const client = useQueryClient();

  const candidates = useQuery({
    queryKey: ['import-candidates', page],
    queryFn: () =>
      api<{ enabled: boolean; items: ImportCandidate[]; total: number; total_bytes: number; per_page: number }>(
        page === 1 ? '/import-candidates' : `/import-candidates?page=${page}`,
      ),
    enabled: scanned,
    refetchOnWindowFocus: false,
  });
  const items = candidates.data?.items ?? [];
  const total = candidates.data?.total ?? items.length;
  const pages = Math.max(1, Math.ceil(total / (candidates.data?.per_page ?? 200)));
  const pageSelected = items.length > 0 && items.every((f) => chosen.has(f.key));

  function selectFiles(files: ImportCandidate[], select: boolean) {
    const next = new Map(chosen);
    for (const file of files) {
      if (select) next.set(file.key, file);
      else next.delete(file.key);
    }
    if (next.size > 1000) {
      toast.error('手动选择最多 1000 张。整目录导入请使用「导入全部候选文件」。');
      return;
    }
    setChosen(next);
  }

  const users = useQuery({
    queryKey: ['import-users-search', userSearch.trim()],
    queryFn: () =>
      api<Page<Account>>(
        `/admin/users?page=1&status=active${userSearch.trim() ? `&q=${encodeURIComponent(userSearch.trim())}` : ''}`,
      ),
    enabled: !!candidates.data?.enabled,
  });

  const albums = useQuery({
    queryKey: ['import-albums', selectedUser?.id],
    queryFn: () => api<Album[]>(`/import-albums/${selectedUser!.id}`),
    enabled: !!selectedUser?.id,
  });

  async function submitImport(all = false) {
    if (!selectedUser || (!all && !chosen.size) || busy || !candidates.data) return;
    setBusy(true);
    try {
      const created = await api<{ id: string }>('/file-jobs/import', 'POST', {
        user_id: selectedUser.id,
        album_id: albumId === 'none' ? null : albumId,
        is_public: isPublic,
        legacy_prefix: legacyPrefix || undefined,
        ...(all ? { import_all: true } : { files: Array.from(chosen.values()) }),
      });
      await client.invalidateQueries({ queryKey: ['file-jobs'] });
      toast.success('批量导入任务已创建');
      setChosen(new Map());
      onJobCreated(created.id);
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Card>
      <CardHeader>
        <CardHeading>
          <CardTitle>服务端目录批量导入</CardTitle>
          <CardDescription>
            可导入整个目录，或手动选择最多 1000 张图片归入指定用户图库。
          </CardDescription>
        </CardHeading>
        <CardToolbar>
          <Button
            type="button"
            size="sm"
            variant="outline"
            onClick={() => setGuideOpen(true)}
          >
            <BookOpen className="size-3.5" />
            导入说明与启用步骤
          </Button>
          <Button
            size="sm"
            variant="outline"
            disabled={candidates.isFetching}
            onClick={() => {
              setChosen(new Map());
              setScanned(true);
              setPage(1);
              if (page === 1) void candidates.refetch();
            }}
          >
            <RefreshCw
              className={candidates.isFetching ? 'animate-spin' : undefined}
            />
            {candidates.isFetching ? '扫描中…' : '扫描待导入图片'}
          </Button>
        </CardToolbar>
      </CardHeader>

      <CardContent className="space-y-5">
        {candidates.isError && (
          <p role="alert" className="text-sm text-destructive">
            {errorMessage(candidates.error)}
          </p>
        )}

        {!candidates.data ? (
          <p className="text-sm text-muted-foreground py-6 text-center">
            {candidates.isFetching ? '正在读取候选文件…' : '点击右上角「扫描待导入图片」读取待导入文件列表。'}
          </p>
        ) : !candidates.data.enabled ? (
          <div className="py-6 text-center space-y-3">
            <p className="text-sm text-muted-foreground">
              服务端尚未配置待导入挂载目录（<code>PICCOVE_IMPORT_DIR</code>）。
            </p>
            <Button
              type="button"
              size="sm"
              variant="outline"
              onClick={() => setGuideOpen(true)}
            >
              <BookOpen className="size-3.5" />
              查看三步挂载启用教程
            </Button>
          </div>
        ) : (
          <div className="space-y-5">
            <div className="grid sm:grid-cols-2 gap-4">
              {/* Searchable User Combobox (Preserves selection across searches!) */}
              <div className="space-y-2">
                <Label>归属目标用户</Label>
                <Popover open={userPickerOpen} onOpenChange={setUserPickerOpen}>
                  <PopoverTrigger asChild>
                    <Button
                      variant="outline"
                      role="combobox"
                      aria-expanded={userPickerOpen}
                      aria-label="导入到用户"
                      className="w-full justify-between font-normal"
                    >
                      <span className="truncate">
                        {selectedUser ? selectedUser.username : '搜索并选择用户…'}
                      </span>
                      <ChevronsUpDown className="size-4 opacity-50 shrink-0" />
                    </Button>
                  </PopoverTrigger>
                  <PopoverContent className="w-[260px] p-2 space-y-2" align="start">
                    <Input
                      variant="sm"
                      value={userSearch}
                      maxLength={100}
                      onChange={(e) => setUserSearch(e.target.value)}
                      placeholder="输入用户名搜索…"
                    />
                    <ScrollArea className="max-h-48">
                      <div className="space-y-0.5">
                        {users.data?.items.map(({ user: u }) => (
                          <button
                            key={u.id}
                            type="button"
                            onClick={() => {
                              if (selectedUser?.id !== u.id) {
                                setSelectedUser({
                                  id: u.id,
                                  username: u.username,
                                });
                                setAlbumId('none');
                              }
                              setUserPickerOpen(false);
                            }}
                            className="cursor-pointer w-full flex items-center justify-between rounded-md px-2.5 py-1.5 text-xs hover:bg-accent text-start"
                          >
                            <span className="font-medium truncate">
                              {u.username}
                            </span>
                            {selectedUser?.id === u.id && (
                              <Check className="size-3.5 text-primary shrink-0" />
                            )}
                          </button>
                        ))}
                        {users.data && users.data.items.length === 0 && (
                          <p className="py-4 text-center text-xs text-muted-foreground">
                            未找到匹配用户
                          </p>
                        )}
                      </div>
                    </ScrollArea>
                  </PopoverContent>
                </Popover>
              </div>

              <div className="space-y-2">
                <Label>归入相册</Label>
                <Select
                  value={albumId}
                  onValueChange={setAlbumId}
                  disabled={!selectedUser}
                >
                  <SelectTrigger aria-label="导入相册">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="none">不放入相册</SelectItem>
                    {buildAlbumTreeOptions(albums.data).map(({ album: a, pathLabel }) => (
                      <SelectItem key={a.id} value={a.id}>
                        {pathLabel}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>
            </div>

            <div className="flex items-center justify-between gap-3 rounded-xl border border-border bg-muted/30 p-3.5">
              <div>
                <p className="text-sm font-medium text-mono">设为公开访问</p>
                <p className="text-xs text-muted-foreground">
                  默认以私有状态导入，开启后直接生成可公开访问外链
                </p>
              </div>
              <Switch
                checked={isPublic}
                onCheckedChange={setIsPublic}
                aria-label="公开导入图片"
              />
            </div>

            <div className="space-y-2">
              <Label htmlFor="import-legacy-prefix">保留原路径前缀（可选）</Label>
              <Input id="import-legacy-prefix" value={legacyPrefix} onChange={(e) => setLegacyPrefix(e.target.value)} placeholder="如 thumb" />
            </div>
            {(pages > 1 || page > 1) && (
              <div className="flex items-center gap-3">
                <Button size="sm" variant="outline" disabled={page <= 1} onClick={() => setPage(page - 1)}>上一页</Button>
                <span className="text-xs text-muted-foreground">第 {page} / {pages} 页</span>
                <Button size="sm" variant="outline" disabled={page >= pages} onClick={() => setPage(page + 1)}>下一页</Button>
              </div>
            )}
            {items.length === 0 ? (
              <p className="text-sm text-muted-foreground py-6 text-center">
                待导入目录中没有发现可导入的图片文件
              </p>
            ) : (
              <div className="space-y-3">
                <div className="flex items-center justify-between">
                  <span className="text-xs text-muted-foreground">
                    共扫描到 {total} 个文件，{size(candidates.data.total_bytes ?? items.reduce((sum, f) => sum + f.size, 0))}，已选{' '}
                    <strong className="text-foreground">
                      {chosen.size}
                    </strong>{' '}
                    个
                  </span>
                  <Button
                    size="sm"
                    variant="outline"
                    onClick={() => selectFiles(items, !pageSelected)}
                  >
                    {pageSelected ? '取消本页全选' : '全选本页'}
                  </Button>
                </div>

                <ScrollArea className="h-64 rounded-xl border border-border">
                  <ul className="divide-y divide-border">
                    {items.map((file) => {
                      const checked = chosen.has(file.key);
                      return (
                        <li key={file.key}>
                          <label className="flex items-center justify-between gap-3 px-3.5 py-2.5 text-xs cursor-pointer hover:bg-muted/40">
                            <span className="flex items-center gap-2.5 min-w-0">
                              <Checkbox
                                size="sm"
                                checked={checked}
                                onCheckedChange={(v) => selectFiles([file], v === true)}
                              />
                              <span className="font-mono break-all">
                                {file.key}
                              </span>
                            </span>
                            <span className="text-muted-foreground tabular-nums shrink-0">
                              {size(file.size)}
                            </span>
                          </label>
                        </li>
                      );
                    })}
                  </ul>
                </ScrollArea>

                <Button
                  disabled={busy || !selectedUser || chosen.size === 0}
                  onClick={() => void submitImport()}
                >
                  <FolderInput />
                  {busy
                    ? '正在创建任务…'
                    : `导入所选图片（${chosen.size}）`}
                </Button>
                <Button variant="outline" disabled={busy || !selectedUser || !total} onClick={() => void submitImport(true)}>
                  导入全部候选文件（{total}）
                </Button>
              </div>
            )}
          </div>
        )}
        {guideOpen && (
          <Suspense fallback={null}>
            <AdminConfigGuides
              open={guideOpen}
              onOpenChange={setGuideOpen}
              topic="import"
            />
          </Suspense>
        )}
      </CardContent>
    </Card>
  );
}

function JobsPanel({ initialJobId }: { initialJobId?: string }) {
  const [detailId, setDetailId] = useState(initialJobId || '');
  const [detailPage, setDetailPage] = useState(1);
  const [cleanupTargetId, setCleanupTargetId] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const client = useQueryClient();

  useEffect(() => {
    if (initialJobId) {
      setDetailId(initialJobId);
      setDetailPage(1);
    }
  }, [initialJobId]);

  const jobs = useQuery({
    queryKey: ['file-jobs'],
    queryFn: () => api<FileJob[]>('/file-jobs'),
    refetchInterval: (q) =>
      q.state.data?.some((j) => ['queued', 'running'].includes(j.status))
        ? 3000
        : false,
  });

  const selectedJob = jobs.data?.find((j) => j.id === detailId);

  const details = useQuery({
    queryKey: ['file-job', detailId, detailPage],
    queryFn: () =>
      api<FileJobItem[]>(`/file-jobs/${detailId}?page=${detailPage}`),
    enabled: !!detailId,
    refetchInterval:
      selectedJob && ['queued', 'running'].includes(selectedJob.status)
        ? 3000
        : false,
  });

  async function retryJob(id: string) {
    setBusy(true);
    try {
      await api(`/file-jobs/${id}/retry`, 'POST');
      await client.invalidateQueries({ queryKey: ['file-jobs'] });
      toast.success('已重新排队失败项');
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setBusy(false);
    }
  }

  async function confirmCleanup() {
    if (!cleanupTargetId || busy) return;
    setBusy(true);
    try {
      const created = await api<{ id?: string }>(
        `/file-jobs/${cleanupTargetId}/cleanup`,
        'POST',
      );
      await client.invalidateQueries({ queryKey: ['file-jobs'] });
      toast.success('旧副本清理任务已创建');
      setCleanupTargetId(null);
      if (created?.id) {
        setDetailId(created.id);
        setDetailPage(1);
      }
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <Card>
        <CardHeader>
          <CardHeading>
            <CardTitle>后台文件任务记录</CardTitle>
            <CardDescription>
              跟踪存储迁移、批量导入与旧副本清理任务的执行进度
            </CardDescription>
          </CardHeading>
        </CardHeader>
        <CardContent className="space-y-5">
          {jobs.isPending ? (
            <p className="text-sm text-muted-foreground" role="status">
              正在读取任务列表…
            </p>
          ) : jobs.data?.length === 0 ? (
            <p className="text-sm text-muted-foreground py-8 text-center">
              暂无后台文件任务记录
            </p>
          ) : (
            <div className="space-y-3">
              {jobs.data?.map((job) => {
                const pct =
                  job.total > 0
                    ? Math.min(100, Math.round((job.completed / job.total) * 100))
                    : job.status === 'completed'
                      ? 100
                      : 0;
                const isSelected = detailId === job.id;
                return (
                  <div
                    key={job.id}
                    className={cn(
                      'rounded-xl border p-4 space-y-3 transition-colors',
                      isSelected ? 'border-primary bg-primary/5' : 'border-border',
                    )}
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex items-center gap-2">
                        <h3 className="text-sm font-semibold text-mono">
                          {JOB_LABELS[job.kind] || job.kind}
                        </h3>
                        <Badge
                          size="xs"
                          appearance="light"
                          variant={
                            job.status === 'completed'
                              ? 'success'
                              : job.status === 'failed'
                                ? 'destructive'
                                : 'warning'
                          }
                        >
                          {JOB_LABELS[job.status] || job.status}
                        </Badge>
                      </div>
                      <span className="text-xs text-muted-foreground tabular-nums">
                        完成 {job.completed} / {job.total} · 失败 {job.failed}
                      </span>
                    </div>

                    <Progress value={pct} />

                    <div className="flex flex-wrap items-center gap-2">
                      <Button
                        size="sm"
                        variant={isSelected ? 'secondary' : 'outline'}
                        onClick={() => {
                          setDetailId(isSelected ? '' : job.id);
                          setDetailPage(1);
                        }}
                      >
                        {isSelected ? '收起明细' : '查看明细'}
                      </Button>
                      {job.status === 'failed' && (
                        <Button
                          size="sm"
                          disabled={busy}
                          onClick={() => void retryJob(job.id)}
                        >
                          重试失败项
                        </Button>
                      )}
                      {job.kind === 'migration' &&
                        job.status === 'completed' && (
                          <Button
                            size="sm"
                            variant="outline"
                            disabled={busy}
                            onClick={() => setCleanupTargetId(job.id)}
                          >
                            清理源目录旧副本
                          </Button>
                        )}
                    </div>
                  </div>
                );
              })}
            </div>
          )}

          {detailId && (
            <div className="border-t border-border pt-5 space-y-3">
              <h3 className="text-sm font-semibold text-mono">任务逐项结果</h3>
              {details.isError ? (
                <p role="alert" className="text-xs text-destructive">
                  读取文件明细失败
                </p>
              ) : (
                <ScrollArea className="max-h-72 rounded-xl border border-border">
                  <ul className="divide-y divide-border text-xs">
                    {details.data?.map((item) => (
                      <li
                        key={item.id}
                        className="px-3.5 py-2.5 flex flex-wrap items-center justify-between gap-2"
                      >
                        <span className="font-mono break-all">
                          {item.source_key}
                        </span>
                        <span
                          className={cn(
                            item.status === 'failed'
                              ? 'text-destructive font-medium'
                              : 'text-muted-foreground',
                          )}
                        >
                          {JOB_LABELS[item.status] || item.status}
                          {item.error ? `：${item.error}` : ''}
                        </span>
                      </li>
                    ))}
                  </ul>
                </ScrollArea>
              )}
              <div className="flex items-center gap-2">
                <Button
                  size="sm"
                  variant="outline"
                  disabled={detailPage === 1}
                  onClick={() => setDetailPage((p) => p - 1)}
                >
                  上一页
                </Button>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={details.data?.length !== 48}
                  onClick={() => setDetailPage((p) => p + 1)}
                >
                  下一页
                </Button>
              </div>
            </div>
          )}
        </CardContent>
      </Card>

      <AlertDialog
        open={!!cleanupTargetId}
        onOpenChange={(open) => {
          if (!open && !busy) setCleanupTargetId(null);
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>清理本次迁移的源目录旧副本？</AlertDialogTitle>
            <AlertDialogDescription>
              系统将再次逐张校验目标目录原图完整性，仅删除已确认迁移成功且未发生变化的源文件副本。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={busy}>取消</AlertDialogCancel>
            <AlertDialogAction
              disabled={busy}
              onClick={(e) => {
                e.preventDefault();
                void confirmCleanup();
              }}
            >
              {busy ? '提交中…' : '确认清理旧副本'}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}

function SystemServicePanel() {
  return <SystemServiceCard refetchInterval={5000} />;
}

export function AdminSettingsPage() {
  const { hash } = useLocation();
  const navigate = useNavigate();
  const [focusJobId, setFocusJobId] = useState<string | undefined>(undefined);

  const activeSection: SectionId = ALL_HASH_IDS.some(
    (id) => hash === `#settings-${id}`,
  )
    ? (hash.slice(10) as SectionId)
    : (() => {
        const p = new URLSearchParams(window.location.search);
        return ['oauth_ticket', 'oauth_error', 'oauth_reauthorized'].some((k) =>
          p.has(k),
        )
          ? 'storage'
          : 'ai';
      })();

  const activePrimary = primaryOf(activeSection);

  const jumpToJob = (jobId: string) => {
    setFocusJobId(jobId);
    navigate('#settings-jobs');
  };

  return (
    <div className="container space-y-6">
      <Toolbar>
        <ToolbarHeading
          title="系统设置"
          description="配置站点媒体策略、多源存储与数据流转、AI 与智能相册，以及版本与服务"
        />
      </Toolbar>

      <div className="grid lg:grid-cols-12 gap-6 items-start">
        {/* Left Settings Navigation (4 Consolidated Domain Tabs) */}
        <nav
          aria-label="设置分类"
          className="lg:col-span-3 flex lg:flex-col gap-1 overflow-x-auto pb-1 lg:pb-0 lg:sticky lg:top-[calc(var(--header-height)+24px)]"
        >
          {PRIMARY_SECTIONS.map(([id, label, Icon]) => {
            const active = activePrimary === id;
            return (
              <Link
                key={id}
                to={`#settings-${id}`}
                aria-current={active ? 'page' : undefined}
                className={cn(
                  'flex items-center gap-2.5 rounded-lg px-3 py-2 text-sm font-medium whitespace-nowrap transition-colors',
                  active
                    ? 'bg-primary/10 text-primary font-semibold'
                    : 'text-secondary-foreground hover:bg-accent',
                )}
              >
                <Icon className="size-4 shrink-0" />
                <span>{label}</span>
              </Link>
            );
          })}
        </nav>

        {/* Active Panel ONLY (Zero Hidden Background Polling!) */}
        <div className="lg:col-span-9 min-w-0 space-y-4">
          {activePrimary === 'storage' && (
            <nav
              aria-label="存储与数据子分类"
              className="flex flex-wrap items-center gap-1 rounded-xl border border-border bg-muted/40 p-1"
            >
              {STORAGE_SUBTABS.map(([id, label, Icon]) => {
                const active = activeSection === id;
                return (
                  <Link
                    key={id}
                    to={`#settings-${id}`}
                    aria-current={active ? 'page' : undefined}
                    className={cn(
                      'inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition-colors',
                      active
                        ? 'bg-background text-primary shadow-2xs font-semibold'
                        : 'text-muted-foreground hover:text-foreground',
                    )}
                  >
                    <Icon className="size-3.5" />
                    <span>{label}</span>
                  </Link>
                );
              })}
            </nav>
          )}

          {activePrimary === 'ai' && (
            <nav
              aria-label="AI 与智能相册子分类"
              className="flex flex-wrap items-center gap-1 rounded-xl border border-border bg-muted/40 p-1"
            >
              {AI_SUBTABS.map(([id, label, Icon]) => {
                const active = activeSection === id;
                return (
                  <Link
                    key={id}
                    to={`#settings-${id}`}
                    aria-current={active ? 'page' : undefined}
                    className={cn(
                      'inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition-colors',
                      active
                        ? 'bg-background text-primary shadow-2xs font-semibold'
                        : 'text-muted-foreground hover:text-foreground',
                    )}
                  >
                    <Icon className="size-3.5" />
                    <span>{label}</span>
                  </Link>
                );
              })}
            </nav>
          )}

          {activePrimary === 'site' && <RegistrationPanel />}
          {activeSection === 'ai' && <AiSettingsPanel />}
          {activeSection === 'smart' && <SmartSettingsPanel />}
          {activeSection === 'storage' && <StorageLocationsPanel />}
          {activeSection === 'migration' && (
            <MigrationPanel onJobCreated={jumpToJob} />
          )}
          {activeSection === 'import' && (
            <BatchImportPanel onJobCreated={jumpToJob} />
          )}
          {activeSection === 'jobs' && <JobsPanel initialJobId={focusJobId} />}
          {activeSection === 'system' && <SystemServicePanel />}
        </div>
      </div>
    </div>
  );
}
