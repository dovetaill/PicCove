import { lazy, Suspense, useRef, useState, type FormEvent } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { BookOpen } from 'lucide-react';
import { toast } from 'sonner';
import {
  api,
  errorMessage,
  GiB,
  STORAGE_CATEGORIES,
  STORAGE_TYPES,
  storageTemplate,
  type StorageConfig,
  type StorageKind,
  type StorageLocation,
} from '@/lib/api';
import { Button } from '@/components/ui/button';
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
import {
  StorageConnectionFields,
  type GoogleImportNotice,
} from './storage-connection-fields';

const StorageSetupGuide = lazy(() => import('./storage-setup-guide'));

export type OAuthSession = {
  kind: 'gdrive' | 'onedrive';
  email?: string;
  account_id?: string;
  account_label?: string;
  tenant?: string;
  drive_id?: string;
  root_folder_id?: string;
};

export default function StorageConfigDialog({
  location,
  grant,
  oauthRedirectUri,
  initialKind,
  initialGuideStep,
  onClose,
}: {
  location?: StorageLocation;
  grant?: { ticket: string; session: OAuthSession };
  oauthRedirectUri?: string | null;
  initialKind?: StorageKind;
  initialGuideStep?: number;
  onClose: () => void;
}) {
  const client = useQueryClient();
  const jsonInputRef = useRef<HTMLInputElement>(null);
  const [kind, setKind] = useState<StorageKind>(
    grant?.session.kind ?? location?.kind ?? initialKind ?? 'sftp',
  );
  const templates = STORAGE_TYPES[kind].templates;
  const [provider, setProvider] = useState(
    storageTemplate(kind, location?.provider).provider,
  );
  const [config, setConfig] = useState<StorageConfig>(() => {
    const draft = {
      ...storageTemplate(kind, provider).defaults,
      ...location?.config,
    };
    if (grant) {
      for (const [k, v] of Object.entries(grant.session)) {
        if (k !== 'kind' && k !== 'email' && v !== undefined) {
          draft[k] = v;
        }
      }
    }
    return draft;
  });
  const [mode, setMode] = useState(location?.delivery_mode ?? 'proxy');
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState('');
  const [guideOpen, setGuideOpen] = useState(Boolean(initialGuideStep));
  const [guideStep, setGuideStep] = useState(initialGuideStep ?? 1);
  const [googleMeta, setGoogleMeta] = useState<{
    projectId?: string;
    imported: boolean;
    notice: GoogleImportNotice | null;
  }>({ imported: false, notice: null });

  function changeKind(next: StorageKind) {
    const template = storageTemplate(next);
    setKind(next);
    setProvider(template.provider);
    setConfig({ ...template.defaults });
    setMode('proxy');
    setProblem('');
    setGuideStep(1);
    setGoogleMeta({ imported: false, notice: null });
  }

  function changeTemplate(next: string) {
    setProvider(next);
    const defaults = templates[next].defaults;
    setConfig((previous) =>
      kind === 'ftp'
        ? { ...previous, port: defaults.port }
        : { ...previous, ...defaults },
    );
  }

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    const form = new FormData(event.currentTarget);
    const credentials: Record<string, string> = {};
    for (const [key, value] of form) {
      if (
        key.startsWith('credential.') &&
        typeof value === 'string' &&
        value.trim()
      )
        credentials[key.slice(11)] = value;
    }
    if (
      !location &&
      !grant &&
      STORAGE_TYPES[kind].category === 'cloud_drive' &&
      !Object.keys(credentials).length
    ) {
      setProblem('请先完成浏览器授权，或展开高级项填写令牌。');
      return;
    }
    const quota = String(form.get('quota') ?? '').trim();
    const connection = Object.fromEntries(
      Object.entries(config).filter(([, v]) => v !== '' && v != null),
    );
    if (kind === 'onedrive' && !connection.root_path)
      connection.root_path = storageTemplate(kind).defaults.root_path;
    const payload = {
      name: form.get('name'),
      kind,
      provider,
      config: connection,
      credentials:
        !grant && Object.keys(credentials).length ? credentials : undefined,
      oauth_ticket: grant?.ticket,
      max_bytes: quota ? Math.round(Number(quota) * GiB) : null,
      allow_user_select: form.has('allow_user_select'),
      enabled: form.has('enabled'),
      delivery_mode: kind === 's3' ? mode : undefined,
      public_base_url:
        kind === 's3' ? form.get('public_base_url') || null : undefined,
    };
    setBusy(true);
    setProblem('');
    try {
      await api(
        location ? `/storage-locations/${location.id}` : '/storage-locations',
        location ? 'PATCH' : 'POST',
        payload,
      );
      await client.invalidateQueries({ queryKey: ['storage-locations'] });
      toast.success('存储实例已保存');
      onClose();
    } catch (e) {
      setProblem(errorMessage(e));
    } finally {
      setBusy(false);
    }
  }

  const guideButtonLabel =
    kind === 'gdrive'
      ? 'Google Drive 分步接入教程（4 步）'
      : kind === 'onedrive'
        ? 'OneDrive 分步接入教程（4 步）'
        : '查看配置与获取密钥教程';

  return (
    <>
      <Dialog
        open
        onOpenChange={(open) => {
          if (!open && !busy && !guideOpen) onClose();
        }}
      >
        <DialogContent className="max-h-[calc(100dvh-1.5rem)] sm:max-w-xl">
          <DialogHeader className="mb-3">
            <DialogTitle>
              {location ? '编辑存储实例' : '添加远程 / 云端存储'}
            </DialogTitle>
            <DialogDescription>
              {location
                ? '密钥留空会保留已保存的凭据。'
                : '为这个实例指定名称和连接方式。'}
            </DialogDescription>
          </DialogHeader>
          <form onSubmit={save} className="flex min-h-0 flex-col">
            <fieldset
              disabled={busy}
              className="min-h-0 min-w-0 space-y-4 overflow-y-auto px-1 pb-1"
            >
              <div className="space-y-1.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <Label htmlFor="storage-kind">存储类型</Label>
                  {kind !== 'local' && (
                    <Button
                      type="button"
                      size="sm"
                      variant={
                        kind === 'gdrive' || kind === 'onedrive'
                          ? 'primary'
                          : 'outline'
                      }
                      onClick={() => {
                        setGuideStep(1);
                        setGuideOpen(true);
                      }}
                    >
                      <BookOpen className="size-3.5" />
                      {guideButtonLabel}
                    </Button>
                  )}
                </div>
                <Select
                  value={kind}
                  disabled={!!location || !!grant || busy}
                  onValueChange={(value) => changeKind(value as StorageKind)}
                >
                  <SelectTrigger id="storage-kind" className="w-full">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    {(Object.keys(STORAGE_TYPES) as StorageKind[])
                      .filter((k) => k !== 'local' || !!location)
                      .map((k) => (
                        <SelectItem value={k} key={k}>
                          {STORAGE_TYPES[k].label}
                        </SelectItem>
                      ))}
                  </SelectContent>
                </Select>
                <p className="text-xs text-muted-foreground">
                  {STORAGE_CATEGORIES[STORAGE_TYPES[kind].category]}
                </p>
              </div>
              <div className="space-y-1">
                <Label htmlFor="instance-name">实例名称</Label>
                <Input
                  id="instance-name"
                  name="name"
                  required
                  defaultValue={
                    location?.name ||
                    location?.path ||
                    grant?.session.email ||
                    grant?.session.account_label ||
                    ''
                  }
                />
              </div>
              {kind === 'local' && (
                <p className="break-all text-sm">{location?.path}</p>
              )}
              {(kind === 'ftp' || kind === 's3') && (
                <Select
                  value={provider}
                  onValueChange={changeTemplate}
                  disabled={busy}
                >
                  <SelectTrigger
                    aria-label={kind === 's3' ? '对象存储模板' : 'FTP 协议'}
                  >
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    {Object.entries(templates).map(([k, v]) => (
                      <SelectItem value={k} key={k}>
                        {v.label}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              )}
              <StorageConnectionFields
                key={kind}
                kind={kind}
                provider={provider}
                config={config}
                change={(key, value) =>
                  setConfig((old) => ({ ...old, [key]: value }))
                }
                storageId={location?.id}
                initialAuthMode={location?.auth_mode}
                authorized={!!grant}
                setPending={setBusy}
                oauthRedirectUri={oauthRedirectUri}
                jsonInputRef={jsonInputRef}
                onGoogleClientMeta={setGoogleMeta}
              />
              {kind === 's3' && (
                <div className="space-y-2">
                  <Label>文件分发方式</Label>
                  <Select
                    value={mode}
                    onValueChange={(v) => setMode(v as typeof mode)}
                    disabled={busy}
                  >
                    <SelectTrigger aria-label="文件分发方式">
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="proxy">本站代理</SelectItem>
                      <SelectItem value="public_cdn_redirect">
                        公开 CDN 跳转
                      </SelectItem>
                      <SelectItem value="presigned_redirect">
                        预签名跳转
                      </SelectItem>
                    </SelectContent>
                  </Select>
                  <Label htmlFor="public-base-url">公开访问地址</Label>
                  <Input
                    id="public-base-url"
                    name="public_base_url"
                    defaultValue={location?.public_base_url ?? ''}
                  />
                </div>
              )}
              <div className="space-y-3 border-t pt-3">
                <Label htmlFor="storage-quota">容量软上限（GiB）</Label>
                <Input
                  id="storage-quota"
                  type="number"
                  step="any"
                  name="quota"
                  placeholder="不限"
                  defaultValue={
                    location?.max_bytes ? location.max_bytes / GiB : ''
                  }
                />
                <div className="flex flex-wrap gap-5">
                  <Label>
                    <Switch
                      name="allow_user_select"
                      defaultChecked={location?.allow_user_select ?? false}
                    />
                    用户可选
                  </Label>
                  <Label>
                    <Switch
                      name="enabled"
                      defaultChecked={location?.enabled ?? true}
                    />
                    启用实例
                  </Label>
                </div>
              </div>
            </fieldset>
            {problem && (
              <p
                role="alert"
                className="mt-2 break-all text-sm text-destructive"
              >
                {problem}
              </p>
            )}
            <DialogFooter>
              <Button
                type="button"
                variant="outline"
                disabled={busy}
                onClick={onClose}
              >
                取消
              </Button>
              <Button disabled={busy} type="submit">
                保存存储实例
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>

      {guideOpen && kind !== 'local' && (
        <Suspense fallback={null}>
          <StorageSetupGuide
            open={guideOpen}
            onOpenChange={setGuideOpen}
            kind={kind}
            provider={provider}
            redirectUri={oauthRedirectUri}
            projectId={googleMeta.projectId}
            clientImported={googleMeta.imported}
            importNotice={googleMeta.notice}
            initialStep={guideStep}
            onPickGoogleJson={
              kind === 'gdrive' && !grant
                ? () => jsonInputRef.current?.click()
                : undefined
            }
          />
        </Suspense>
      )}
    </>
  );
}
