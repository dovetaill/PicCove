import { useState, type FormEvent } from 'react';
import { ReauthFields } from '@/features/account/reauth-fields';
import UploadTokenGuideDialog, {
  UploadTokenGuideContent,
} from '@/features/account/upload-token-guide';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { BookOpen, Copy, Plus, Terminal, Trash2 } from 'lucide-react';
import { toast } from 'sonner';
import { buildAlbumTreeOptions } from '@/lib/albums-tree';
import {
  api,
  errorMessage,
  SCENE_LABELS,
  TOKEN_PRESETS,
  TOKEN_SCOPES,
  tokenExpired,
  useMe,
  type Album,
  type ApiTokenItem,
  type CreatedApiToken,
  type PictureScene,
} from '@/lib/api';
import { copyTextToClipboard } from '@/lib/image-actions';
import { formatDateTime } from '@/lib/utils';
import { Alert, AlertContent } from '@/components/ui/alert';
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
} from '@/components/ui/card';
import { Checkbox } from '@/components/ui/checkbox';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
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
import { Toolbar, ToolbarHeading } from '@/components/layout/page-toolbar';
import { CopyCodeRow } from '@/components/setup-guide';
import { StorageSelect } from '@/components/storage-select';
import { ApiReference } from './api-reference';

const MAX_API_TOKENS = 50;

export default function TokensPage() {
  const account = useMe().data;
  const client = useQueryClient();
  const tokens = useQuery({
    queryKey: ['api-tokens', account?.user.id],
    queryFn: () => api<ApiTokenItem[]>('/me/tokens'),
    enabled: !!account,
  });
  const apiTokens = tokens.data;
  const totpEnabled = !!account?.user.totp_enabled;
  const [tokenCreateOpen, setTokenCreateOpen] = useState(false);
  const [preset, setPreset] = useState<keyof typeof TOKEN_PRESETS | 'custom'>(
    'upload',
  );
  const [customScopes, setCustomScopes] = useState<string[]>([
    TOKEN_PRESETS.upload[0],
  ]);
  const [expiryDays, setExpiryDays] = useState('never');
  const [rateLimitInput, setRateLimitInput] = useState('');
  const [tokenName, setTokenName] = useState('');
  const [tokenAlbumId, setTokenAlbumId] = useState('none');
  const [tokenStorageId, setTokenStorageId] = useState<string>();
  const [tokenScene, setTokenScene] = useState<PictureScene>('hosting');
  const [tokenPublic, setTokenPublic] = useState(true);
  const [createdToken, setCreatedToken] = useState<CreatedApiToken | null>(
    null,
  );
  const [tokenGuideOpen, setTokenGuideOpen] = useState(false);
  const [revokeTokenTarget, setRevokeTokenTarget] = useState<
    ApiTokenItem | 'all' | null
  >(null);
  const [busy, setBusy] = useState(false);

  const albums = useQuery({
    queryKey: ['albums', account?.user.id || ''],
    queryFn: () => api<Album[]>('/albums'),
    enabled: tokenCreateOpen,
  });

  function refreshTokens() {
    return Promise.all(
      ['api-tokens', 'security', 'users'].map((key) =>
        client.invalidateQueries({ queryKey: [key] }),
      ),
    );
  }

  async function submitCreateToken(e: FormEvent<HTMLFormElement>) {
    e.preventDefault();
    if (busy) return;
    const proof = new FormData(e.currentTarget);
    const trimmedRate = rateLimitInput.trim();
    setBusy(true);
    try {
      const created = await api<CreatedApiToken>('/me/tokens', 'POST', {
        name: tokenName,
        scopes: preset === 'custom' ? customScopes : TOKEN_PRESETS[preset],
        expires_in_days: expiryDays === 'never' ? null : Number(expiryDays),
        rate_limit_per_min: trimmedRate ? Number(trimmedRate) : null,
        default_album_id: tokenAlbumId === 'none' ? null : tokenAlbumId,
        default_storage_id: tokenStorageId,
        default_scene: tokenScene,
        default_public: tokenPublic,
        current_password: proof.get('current_password'),
        ...(totpEnabled ? { code: String(proof.get('code')).trim() } : {}),
      });
      setTokenCreateOpen(false);
      setTokenName('');
      setTokenAlbumId('none');
      setTokenStorageId(undefined);
      setTokenScene('hosting');
      setTokenPublic(true);
      setPreset('upload');
      setCustomScopes([TOKEN_PRESETS.upload[0]]);
      setExpiryDays('never');
      setRateLimitInput('');
      setCreatedToken(created);
      await refreshTokens();
      toast.success('上传令牌已生成，请立即复制保存');
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setBusy(false);
    }
  }

  async function confirmRevokeToken() {
    if (!revokeTokenTarget || busy) return;
    setBusy(true);
    try {
      await api(
        revokeTokenTarget === 'all'
          ? '/me/tokens'
          : `/me/tokens/${revokeTokenTarget.id}`,
        'DELETE',
      );
      setRevokeTokenTarget(null);
      await refreshTokens();
      toast.success('令牌已吊销');
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="container max-w-4xl space-y-6">
      <Toolbar>
        <ToolbarHeading
          title="开放 API 与令牌"
          description="为上传工具和业务系统签发独立令牌，并按需授予权限。"
        />
      </Toolbar>
      <div className="grid gap-3 sm:grid-cols-2">
        <CopyCodeRow
          label="SpiderFlow 站点地址"
          value={window.location.origin}
        />
        <CopyCodeRow
          label="REST API 根地址"
          value={`${window.location.origin}/api/v1`}
        />
      </div>
      {account && !account.user.is_admin && !account.user.moderation_exempt && (
        <Alert variant="info" appearance="light">
          <AlertContent>
            如果站点启用了先审后发，直传后立即匿名检查外链可能返回
            404。需要即时公开时，可联系管理员将业务账号加入免审白名单。
          </AlertContent>
        </Alert>
      )}
      <Card>
        <CardHeader>
          <CardHeading>
            <CardTitle className="flex items-center gap-2">
              我的 API 令牌
              {apiTokens && (
                <Badge size="xs" variant="secondary" appearance="light">
                  {apiTokens.length} / {MAX_API_TOKENS}
                </Badge>
              )}
            </CardTitle>
            <CardDescription>
              每个客户端可使用独立令牌。吊销后，该客户端的授权立即失效。
            </CardDescription>
          </CardHeading>
          <div className="flex flex-wrap items-center gap-2">
            <Button
              type="button"
              size="sm"
              variant="outline"
              onClick={() => setTokenGuideOpen(true)}
            >
              <BookOpen className="size-3.5" />
              连接 PicGo / Typora / ShareX
            </Button>
            {!!apiTokens?.length && (
              <Button
                size="sm"
                variant="destructive"
                onClick={() => setRevokeTokenTarget('all')}
              >
                吊销全部令牌
              </Button>
            )}
            <Button
              size="sm"
              variant="primary"
              disabled={apiTokens && apiTokens.length >= MAX_API_TOKENS}
              onClick={() => setTokenCreateOpen(true)}
            >
              <Plus />
              生成上传令牌
            </Button>
          </div>
        </CardHeader>
        <CardContent>
          {tokens.isError ? (
            <p role="alert" className="text-destructive">
              {errorMessage(tokens.error)}
            </p>
          ) : !apiTokens ? (
            <p className="text-muted-foreground">正在读取令牌…</p>
          ) : apiTokens.length === 0 ? (
            <p className="py-6 text-center text-xs text-muted-foreground">
              暂未创建上传令牌，点击右上角即可为桌面图床工具生成专属密钥。
            </p>
          ) : (
            <div className="divide-y divide-border -my-2">
              {apiTokens.map((tok) => {
                const expired = tokenExpired(tok.expires_at);
                return (
                  <div
                    key={tok.id}
                    className="flex flex-wrap items-center justify-between gap-3 py-3"
                  >
                    <div className="space-y-0.5 min-w-0">
                      <div className="flex flex-wrap items-center gap-2">
                        <Terminal className="size-3.5 text-primary shrink-0" />
                        <span className="text-sm font-medium text-mono truncate">
                          {tok.name}
                        </span>
                        {tok.token_prefix && (
                          <Badge
                            size="xs"
                            variant="secondary"
                            className="font-mono"
                          >
                            {tok.token_prefix}…
                          </Badge>
                        )}
                        <Badge
                          size="xs"
                          appearance="light"
                          variant={tok.default_public ? 'success' : 'secondary'}
                        >
                          {tok.default_public ? '默认公开' : '默认私有'}
                        </Badge>
                        <Badge size="xs" appearance="light" variant="info">
                          {SCENE_LABELS[tok.default_scene]}
                        </Badge>
                      </div>
                      <div className="flex flex-wrap gap-1 py-1">
                        {tok.scopes.map((scope) => (
                          <Badge
                            key={scope}
                            size="xs"
                            variant="secondary"
                            className="font-mono"
                          >
                            {scope}
                          </Badge>
                        ))}
                      </div>
                      <p className="text-xs text-muted-foreground">
                        相册 ·{' '}
                        {tok.default_album_name ?? tok.default_album_id ?? '无'}
                        　存储 ·{' '}
                        {tok.default_storage_name ??
                          tok.default_storage_id ??
                          '跟随相册或系统默认'}
                        {tok.rate_limit_per_min !== null &&
                          `　上传速率 · ${tok.rate_limit_per_min} 次/分钟`}
                      </p>
                      <p className="text-xs text-muted-foreground tabular-nums">
                        <span
                          className={expired ? 'text-destructive' : undefined}
                        >
                          {tok.expires_at
                            ? `${expired ? '已过期' : '到期'} · ${formatDateTime(tok.expires_at)}`
                            : '永不过期'}
                        </span>
                        {' · 创建于 '}
                        {formatDateTime(tok.created_at)}
                        {tok.last_used_at
                          ? ` · 最近使用 ${formatDateTime(tok.last_used_at)}`
                          : ' · 尚未使用'}
                      </p>
                    </div>
                    <Button
                      size="sm"
                      variant="ghost"
                      className="text-destructive hover:text-destructive"
                      onClick={() => setRevokeTokenTarget(tok)}
                    >
                      <Trash2 className="size-3.5" />
                      吊销
                    </Button>
                  </div>
                );
              })}
            </div>
          )}
        </CardContent>
      </Card>
      <ApiReference />

      <Dialog
        open={tokenCreateOpen}
        onOpenChange={(v) => {
          if (!busy) setTokenCreateOpen(v);
        }}
      >
        <DialogContent className="sm:max-w-[430px] max-h-[calc(100dvh-2rem)] overflow-y-auto">
          <DialogHeader>
            <DialogTitle>生成上传 API 令牌</DialogTitle>
            <DialogDescription>
              选择客户端需要的权限和上传默认值。完整令牌只在创建成功时显示一次。
            </DialogDescription>
          </DialogHeader>
          <form
            onSubmit={(e) => void submitCreateToken(e)}
            className="space-y-4"
          >
            <ReauthFields idPrefix="token" requireTotp={totpEnabled} />
            {tokenCreateOpen && (
              <StorageSelect
                value={tokenStorageId}
                onChange={setTokenStorageId}
              />
            )}
            <div className="space-y-2">
              <Label htmlFor="api-token-name">令牌备注名称</Label>
              <Input
                id="api-token-name"
                value={tokenName}
                onChange={(e) => setTokenName(e.target.value)}
                required
                placeholder="例如：MacBook PicGo、Typora 博客直传"
              />
            </div>
            <div className="space-y-2">
              <Label htmlFor="token-preset">权限范围预设</Label>
              <Select
                value={preset}
                onValueChange={(value) => setPreset(value as typeof preset)}
              >
                <SelectTrigger id="token-preset">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="upload">
                    仅上传（PicGo / ShareX / Typora 推荐）
                  </SelectItem>
                  <SelectItem value="spiderflow">
                    业务系统全功能对接（SpiderFlow / CMS 推荐）
                  </SelectItem>
                  <SelectItem value="custom">自定义权限范围</SelectItem>
                </SelectContent>
              </Select>
              {preset === 'custom' && (
                <fieldset className="flex flex-wrap gap-3">
                  <legend className="sr-only">自定义权限范围</legend>
                  {TOKEN_SCOPES.map((scope) => (
                    <Label key={scope} className="font-mono">
                      <Checkbox
                        checked={customScopes.includes(scope)}
                        onCheckedChange={(checked) =>
                          setCustomScopes((prev) =>
                            checked
                              ? [...new Set([...prev, scope])]
                              : prev.filter((item) => item !== scope),
                          )
                        }
                      />
                      {scope}
                    </Label>
                  ))}
                </fieldset>
              )}
            </div>
            <div className="grid gap-3 sm:grid-cols-2">
              <div className="space-y-2">
                <Label htmlFor="token-expiry">有效期</Label>
                <Select value={expiryDays} onValueChange={setExpiryDays}>
                  <SelectTrigger id="token-expiry">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="never">永不过期</SelectItem>
                    {[30, 90, 365].map((days) => (
                      <SelectItem key={days} value={String(days)}>
                        {days} 天
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>
              <div className="space-y-2">
                <Label htmlFor="token-rate">每分钟上传速率上限</Label>
                <Input
                  id="token-rate"
                  type="number"
                  min={10}
                  max={3600}
                  value={rateLimitInput}
                  onChange={(e) => setRateLimitInput(e.target.value)}
                  placeholder="默认 300"
                />
              </div>
            </div>
            <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
              <div className="space-y-2 min-w-0">
                <Label>默认放入相册</Label>
                {albums.isError && (
                  <p role="alert" className="text-xs text-destructive">
                    {errorMessage(albums.error)}
                  </p>
                )}
                <Select value={tokenAlbumId} onValueChange={setTokenAlbumId}>
                  <SelectTrigger aria-label="默认相册">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="none">不放入相册</SelectItem>
                    {buildAlbumTreeOptions(albums.data).map(
                      ({ album: a, pathLabel }) => (
                        <SelectItem key={a.id} value={a.id}>
                          {pathLabel}
                        </SelectItem>
                      ),
                    )}
                  </SelectContent>
                </Select>
              </div>
              <div className="space-y-2 min-w-0">
                <Label>默认归属空间</Label>
                <Select
                  value={tokenScene}
                  onValueChange={(v) => setTokenScene(v as PictureScene)}
                >
                  <SelectTrigger aria-label="默认归属空间">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="hosting">图床外链</SelectItem>
                    <SelectItem value="album">家庭相册</SelectItem>
                    <SelectItem value="both">相册 + 图床双栖</SelectItem>
                  </SelectContent>
                </Select>
              </div>
            </div>
            <div className="flex items-center justify-between gap-3 rounded-xl border border-border p-3">
              <div>
                <p className="text-sm font-medium text-mono">默认公开外链</p>
                <p className="text-xs text-muted-foreground">
                  适合博客与文档直插图片；关闭则默认存为私有
                </p>
              </div>
              <Switch
                checked={tokenPublic}
                onCheckedChange={setTokenPublic}
                aria-label="默认公开外链"
              />
            </div>
            <DialogFooter>
              <Button
                type="button"
                variant="outline"
                disabled={busy}
                onClick={() => setTokenCreateOpen(false)}
              >
                取消
              </Button>
              <Button type="submit" disabled={busy}>
                {busy ? '生成中…' : '创建令牌'}
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>

      <Dialog
        open={!!createdToken}
        onOpenChange={(open) => {
          if (!open) setCreatedToken(null);
        }}
      >
        <DialogContent className="sm:max-w-2xl max-h-[calc(100dvh-1.5rem)] flex flex-col">
          <DialogHeader className="shrink-0">
            <DialogTitle className="break-all">
              令牌「{createdToken?.name}」已创建
            </DialogTitle>
            <DialogDescription>
              出于安全考虑，完整令牌仅展示这一次，请立即复制并按下方教程填入你的上传工具。
            </DialogDescription>
          </DialogHeader>
          {createdToken && (
            <>
              <div className="min-h-0 flex-1 overflow-y-auto space-y-4 pe-1">
                <div className="flex flex-wrap sm:flex-nowrap items-center gap-2 rounded-xl border border-primary/30 bg-primary/5 p-3 min-w-0">
                  <code className="min-w-0 flex-1 font-mono text-xs break-all select-all">
                    {createdToken.token}
                  </code>
                  <Button
                    type="button"
                    size="sm"
                    className="shrink-0"
                    onClick={() =>
                      void copyTextToClipboard(createdToken.token, '令牌已复制')
                    }
                  >
                    <Copy />
                    复制令牌
                  </Button>
                </div>

                <UploadTokenGuideContent
                  token={createdToken.token}
                  tokenName={createdToken.name}
                />
              </div>
              <DialogFooter className="shrink-0 border-t border-border pt-3">
                <Button type="button" onClick={() => setCreatedToken(null)}>
                  完成
                </Button>
              </DialogFooter>
            </>
          )}
        </DialogContent>
      </Dialog>

      {tokenGuideOpen && (
        <UploadTokenGuideDialog
          open={tokenGuideOpen}
          onOpenChange={setTokenGuideOpen}
        />
      )}

      <AlertDialog
        open={!!revokeTokenTarget}
        onOpenChange={(open) => {
          if (!open && !busy) setRevokeTokenTarget(null);
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              {revokeTokenTarget === 'all'
                ? '吊销全部上传 API 令牌？'
                : `吊销上传令牌「${revokeTokenTarget?.name}」？`}
            </AlertDialogTitle>
            <AlertDialogDescription>
              吊销后使用该令牌的客户端将无法继续上传新图片，此前已上传的图片外链不受影响。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={busy}>取消</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              disabled={busy}
              onClick={(e) => {
                e.preventDefault();
                void confirmRevokeToken();
              }}
            >
              {busy ? '吊销中…' : '确认吊销'}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
