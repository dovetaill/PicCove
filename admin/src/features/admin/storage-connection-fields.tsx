import { useRef, useState } from 'react';
import { AlertTriangle, CheckCircle2, ExternalLink, FileJson } from 'lucide-react';
import {
  api,
  errorMessage,
  STORAGE_TYPES,
  type StorageConfig,
  type StorageKind,
} from '@/lib/api';
import { Alert, AlertContent, AlertIcon } from '@/components/ui/alert';
import { Button, buttonVariants } from '@/components/ui/button';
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
import { Textarea } from '@/components/ui/textarea';
import { CopyCodeRow } from '@/components/setup-guide';
import {
  inspectOAuthRedirectUri,
  looksLikeUuidSecretId,
  parseGoogleClientJson,
} from './storage-oauth-helpers';

export type GoogleImportNotice = {
  tone: 'success' | 'warning' | 'destructive';
  text: string;
};

export function StorageConnectionFields({
  kind,
  provider,
  config,
  change,
  storageId,
  initialAuthMode,
  authorized,
  setPending,
  oauthRedirectUri,
  jsonInputRef,
  onGoogleClientMeta,
}: {
  kind: StorageKind;
  provider: string;
  config: StorageConfig;
  change: (key: string, value: string | number | boolean) => void;
  storageId?: string;
  initialAuthMode?: 'password' | 'private_key' | 'bearer_token' | 'token' | null;
  authorized: boolean;
  setPending: (value: boolean) => void;
  oauthRedirectUri?: string | null;
  jsonInputRef?: React.RefObject<HTMLInputElement | null>;
  onGoogleClientMeta?: (meta: {
    projectId?: string;
    imported: boolean;
    notice: GoogleImportNotice | null;
  }) => void;
}) {
  const internalFileRef = useRef<HTMLInputElement>(null);
  const fileRef = jsonInputRef ?? internalFileRef;

  const [auth, setAuth] = useState<string>(
    initialAuthMode ??
      (kind === 'openlist'
        ? storageId && config.username
          ? 'password'
          : 'token'
        : kind === 'webdav' && storageId && !config.username
          ? 'bearer_token'
          : 'password'),
  );
  const [manual, setManual] = useState(false);
  const [clientId, setClientId] = useState('');
  const [clientSecret, setClientSecret] = useState('');
  const [jsonNotice, setJsonNotice] = useState<{
    tone: 'success' | 'warning';
    text: string;
  } | null>(null);
  const [fingerprint, setFingerprint] = useState('');
  const [problem, setProblem] = useState('');

  function field(
    key: string,
    label: string,
    placeholder?: string,
    readOnly = false,
  ) {
    return (
      <div className="min-w-0 space-y-1">
        <Label htmlFor={`cfg-${key}`}>{label}</Label>
        <Input
          id={`cfg-${key}`}
          value={String(config[key] ?? '')}
          placeholder={placeholder}
          type={key === 'port' ? 'number' : 'text'}
          readOnly={readOnly}
          onChange={(e) => {
            if (key === 'host' || key === 'port') setFingerprint('');
            change(
              key,
              key === 'port' && e.target.value !== ''
                ? Number(e.target.value)
                : e.target.value,
            );
          }}
        />
      </div>
    );
  }

  function secret(key: string, label: string, oauth = false) {
    const isClientId = key === 'client_id';
    const isClientSecret = key === 'client_secret';
    const controlled = isClientId || isClientSecret;
    const props = {
      id: `cred-${key}`,
      name: (oauth ? 'oauth.' : 'credential.') + key,
      autoComplete: 'off',
    };
    return (
      <div className="min-w-0 space-y-1">
        <Label htmlFor={props.id}>{label}</Label>
        {key === 'private_key' ? (
          <Textarea {...props} rows={4} />
        ) : controlled ? (
          <Input
            {...props}
            type={isClientId ? 'text' : 'password'}
            value={isClientId ? clientId : clientSecret}
            onChange={(e) => {
              if (isClientId) setClientId(e.target.value);
              else setClientSecret(e.target.value);
              if (kind === 'gdrive') {
                setJsonNotice(null);
                onGoogleClientMeta?.({ imported: false, notice: null });
              }
            }}
          />
        ) : (
          <Input
            {...props}
            type={key === 'access_key_id' ? 'text' : 'password'}
          />
        )}
      </div>
    );
  }

  function toggle(key: string, label: string) {
    return (
      <Label className="flex items-center gap-2">
        <Switch
          checked={!!config[key]}
          onCheckedChange={(v) => change(key, v)}
        />
        {label}
      </Label>
    );
  }

  function authentication(options: [string, string][]) {
    return (
      <Select value={auth} onValueChange={setAuth}>
        <SelectTrigger aria-label="认证方式">
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          {options.map(([v, label]) => (
            <SelectItem value={v} key={v}>
              {label}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
    );
  }

  async function handleImportGoogleJson(file: File | undefined) {
    if (!file) return;
    setProblem('');
    setJsonNotice(null);
    try {
      const raw = await file.text();
      const parsed = parseGoogleClientJson(raw, oauthRedirectUri);
      if (!parsed.ok) {
        setProblem(parsed.error);
        onGoogleClientMeta?.({
          imported: false,
          notice: { tone: 'destructive', text: parsed.error },
        });
        return;
      }
      setClientId(parsed.clientId);
      setClientSecret(parsed.clientSecret);
      const notice = parsed.warning
        ? ({ tone: 'warning', text: parsed.warning } as const)
        : ({
            tone: 'success',
            text: `已从 JSON 填入客户端凭据${parsed.projectId ? `（项目：${parsed.projectId}）` : ''}，可关闭向导后点击「跳转浏览器 OAuth 授权」。`,
          } as const);
      setJsonNotice(notice);
      onGoogleClientMeta?.({
        projectId: parsed.projectId,
        imported: true,
        notice,
      });
    } catch (e) {
      const msg = errorMessage(e, '读取 JSON 文件失败');
      setProblem(msg);
      onGoogleClientMeta?.({
        imported: false,
        notice: { tone: 'destructive', text: msg },
      });
    } finally {
      if (fileRef.current) fileRef.current.value = '';
    }
  }

  async function fetchKey() {
    setProblem('');
    setFingerprint('');
    setPending(true);
    try {
      const key = await api<{
        algorithm: string;
        public_key: string;
        fingerprint: string;
      }>('/storage-locations/sftp-host-key', 'POST', {
        host: config.host,
        port: config.port,
      });
      change('host_key', key.public_key);
      setFingerprint(`${key.algorithm} · ${key.fingerprint}`);
    } catch (e) {
      setProblem(errorMessage(e));
    } finally {
      setPending(false);
    }
  }

  async function authorize(form: HTMLFormElement) {
    setPending(true);
    setProblem('');
    const data = new FormData(form);
    try {
      const result = await api<{ authorize_url: string }>(
        '/storage-oauth/start',
        'POST',
        {
          kind,
          storage_id: storageId,
          client_id: data.get('oauth.client_id'),
          client_secret: data.get('oauth.client_secret'),
          tenant: kind === 'onedrive' ? config.tenant || 'common' : undefined,
        },
      );
      window.location.assign(result.authorize_url);
    } catch (e) {
      setProblem(errorMessage(e));
      setPending(false);
    }
  }

  const isCloud = kind === 'gdrive' || kind === 'onedrive';
  const redirectDiag =
    isCloud && !authorized && typeof window !== 'undefined'
      ? inspectOAuthRedirectUri(oauthRedirectUri, window.location.origin)
      : null;
  const showAdvancedCloudFieldsDirectly = authorized || Boolean(storageId);
  const suspectAzureSecretId =
    kind === 'onedrive' && clientSecret && looksLikeUuidSecretId(clientSecret);
  const boundAccountHint =
    kind === 'gdrive'
      ? String(config.account_id || '')
      : String(config.account_label || config.drive_id || '');

  return (
    <div className="grid min-w-0 gap-3 sm:grid-cols-2">
      {(kind === 'sftp' || kind === 'ftp') && (
        <>
          {field('host', '主机地址')}
          {field('port', '端口')}
          {field('username', '用户名')}
          {field('root_path', '远程根目录')}
          {kind === 'sftp' ? (
            <>
              <div className="space-y-2 sm:col-span-2">
                {field('host_key', '主机公钥 / SHA256 指纹')}
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  onClick={() => void fetchKey()}
                >
                  一键获取主机指纹
                </Button>
                {fingerprint && (
                  <p role="status" className="break-all text-xs">
                    请与服务器记录核对：{fingerprint}
                  </p>
                )}
              </div>
              {authentication([
                ['password', '密码'],
                ['private_key', 'SSH 私钥'],
              ])}
              {auth === 'password' ? (
                secret('password', '密码')
              ) : (
                <>
                  {secret('private_key', 'SSH 私钥')}
                  {secret('passphrase', '私钥口令（可选）')}
                </>
              )}
            </>
          ) : (
            <>
              {secret('password', '密码')}
              {provider !== 'ftp_plain' &&
                toggle('insecure_skip_verify', '跳过 TLS 证书校验')}
            </>
          )}
        </>
      )}

      {(kind === 'webdav' || kind === 'openlist') && (
        <>
          {field('base_url', '服务地址', 'https://…')}
          {field('mount_path', '挂载路径')}
          {authentication(
            kind === 'openlist'
              ? [
                  ['token', '永久令牌（推荐）'],
                  ['password', '用户名和密码'],
                ]
              : [
                  ['password', '用户名和密码'],
                  ['bearer_token', 'Bearer Token'],
                ],
          )}
          {auth === 'password' ? (
            <>
              {field('username', '用户名')}
              {secret('password', '密码')}
            </>
          ) : (
            secret(auth, auth === 'token' ? '永久令牌' : 'Bearer Token')
          )}
          {kind === 'webdav' ? (
            toggle('direct_put', '直接 PUT 写入')
          ) : (
            <p className="sm:col-span-2 text-xs text-muted-foreground">
              大视频以流式上传至 OpenList。播放百度网盘等来源的视频时会自动透传网盘要求的请求头。
            </p>
          )}
        </>
      )}

      {kind === 's3' && (
        <>
          {field(
            'endpoint',
            'Endpoint',
            STORAGE_TYPES[kind].templates[provider]?.endpointHint,
          )}
          {field('bucket', '存储桶 Bucket')}
          {field('region', '区域 Region')}
          {field('prefix', '对象前缀（可选）')}
          {toggle('path_style', '路径式寻址（Path Style）')}
          {secret('access_key_id', 'Access Key ID')}
          {secret('secret_access_key', 'Secret Access Key')}
          {secret('session_token', 'Session Token（可选）')}
        </>
      )}

      {isCloud && (
        <>
          {kind === 'gdrive' && !authorized && (
            <input
              ref={fileRef}
              type="file"
              accept=".json,application/json"
              className="sr-only"
              aria-label="导入 Google OAuth 客户端 JSON"
              onChange={(e) => {
                void handleImportGoogleJson(e.target.files?.[0]);
              }}
            />
          )}

          {authorized && (
            <div className="sm:col-span-2">
              <Alert variant="success" appearance="light" size="sm">
                <AlertIcon>
                  <CheckCircle2 className="size-4" />
                </AlertIcon>
                <AlertContent className="text-xs leading-relaxed">
                  已完成浏览器云盘授权，请核对下方账号与目录，点击底部<strong>「保存存储实例」</strong>正式生效。
                </AlertContent>
              </Alert>
            </div>
          )}

          {storageId && !authorized && (
            <div className="sm:col-span-2 rounded-lg border border-border bg-muted/30 px-3 py-2 text-xs text-muted-foreground leading-relaxed">
              仅修改实例名称、目录或容量上限时，下方密钥留空直接点击底部<strong>「保存存储实例」</strong>即可。如需重新授权，请填写客户端密钥并使用原绑定账号
              {boundAccountHint ? (
                <strong className="mx-1 break-all text-foreground">
                  {boundAccountHint}
                </strong>
              ) : null}
              登录。
            </div>
          )}

          {showAdvancedCloudFieldsDirectly ? (
            <>
              {kind === 'gdrive' ? (
                <>
                  {field('account_id', '账号标识', undefined, authorized)}
                  {field('root_folder_id', '根文件夹 ID', 'root')}
                </>
              ) : (
                <>
                  {field('account_label', '账号名称', undefined, authorized)}
                  {field('root_path', '网盘目录', '/PicCove')}
                  {field('tenant', '租户 Tenant', 'common', authorized)}
                </>
              )}
              {field(
                'drive_id',
                'Drive ID（可选）',
                undefined,
                authorized && kind === 'onedrive',
              )}
              {kind === 'gdrive' && Boolean(config.drive_id) && (
                <p className="sm:col-span-2 text-[11px] text-muted-foreground">
                  提示：填写团队共享云端硬盘 Drive ID 时，请将「根文件夹 ID」清空（代表共享盘根）或改为该共享盘内部的文件夹 ID。
                </p>
              )}
            </>
          ) : (
            <>
              {kind === 'onedrive' && (
                <div className="sm:col-span-2 space-y-1">
                  {field('tenant', '租户 Tenant', 'common')}
                  <p className="text-[11px] text-muted-foreground">
                    个人版 OneDrive（@outlook.com / @hotmail.com）及多租户应用请保持默认的 <code>common</code>。
                  </p>
                </div>
              )}

              <details className="sm:col-span-2 rounded-xl border border-border bg-muted/20 p-3 text-xs">
                <summary className="cursor-pointer font-medium text-secondary-foreground select-none">
                  高级目录与共享盘设置（可选，浏览器授权后会自动识别账号）
                </summary>
                <div className="mt-3 grid min-w-0 gap-3 sm:grid-cols-2">
                  {kind === 'gdrive' ? (
                    <>
                      {field('account_id', '账号标识')}
                      {field('root_folder_id', '根文件夹 ID', 'root')}
                    </>
                  ) : (
                    <>
                      {field('account_label', '账号名称')}
                      {field('root_path', '网盘目录', '/PicCove')}
                    </>
                  )}
                  {field('drive_id', 'Drive ID（可选）')}
                </div>
              </details>
            </>
          )}

          {!authorized && (
            <div className="sm:col-span-2 space-y-3 rounded-xl border border-border bg-muted/15 p-3.5">
              {!manual && (
                <div className="space-y-2.5">
                  <CopyCodeRow
                    label={`① 本站 OAuth 重定向 URI（在 ${kind === 'gdrive' ? 'Google Cloud' : 'Microsoft Entra'} 创建 Web 应用时填入）`}
                    value={oauthRedirectUri}
                    placeholder="请刷新存储设置页以读取服务端回调地址"
                    toastLabel="重定向 URI 已复制"
                  />

                  {redirectDiag &&
                    redirectDiag.kind !== 'ok' &&
                    redirectDiag.kind !== 'missing' && (
                      <Alert variant="warning" appearance="light" size="sm">
                        <AlertIcon>
                          <AlertTriangle className="size-4" />
                        </AlertIcon>
                        <AlertContent className="space-y-2 text-xs leading-relaxed">
                          <p>{redirectDiag.message}</p>
                          <div className="text-[11px] text-muted-foreground break-all">
                            当前访问：<code>{redirectDiag.currentOrigin}</code>{' '}
                            · 服务端回调：
                            <code>{redirectDiag.callbackOrigin}</code>
                          </div>
                          {redirectDiag.kind === 'origin_mismatch' && (
                            <div>
                              <a
                                href={`${redirectDiag.callbackOrigin}/app/admin/settings#settings-storage`}
                                className={buttonVariants({
                                  variant: 'outline',
                                  size: 'sm',
                                })}
                              >
                                切换到正式站点地址打开本页
                                <ExternalLink className="size-3.5" />
                              </a>
                            </div>
                          )}
                          {redirectDiag.commandHint && (
                            <CopyCodeRow
                              label="宿主机终端修复命令："
                              value={redirectDiag.commandHint}
                              toastLabel="命令已复制"
                            />
                          )}
                        </AlertContent>
                      </Alert>
                    )}
                </div>
              )}

              <div className="flex flex-wrap items-center justify-between gap-2">
                <Label>
                  <Switch checked={manual} onCheckedChange={setManual} />
                  高级：手动粘贴令牌
                </Label>
                {kind === 'gdrive' && !manual && (
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    onClick={() => fileRef.current?.click()}
                  >
                    <FileJson className="size-3.5" />
                    导入 Google 客户端 JSON
                  </Button>
                )}
              </div>

              {jsonNotice && (
                <Alert
                  variant={jsonNotice.tone}
                  appearance="light"
                  size="sm"
                >
                  <AlertContent className="text-xs leading-relaxed">
                    {jsonNotice.text}
                  </AlertContent>
                </Alert>
              )}

              <div
                key={String(manual)}
                className="grid min-w-0 gap-3 sm:grid-cols-2"
              >
                {secret('client_id', 'Client ID', !manual)}
                {secret('client_secret', 'Client Secret', !manual)}
                {suspectAzureSecretId && (
                  <p className="sm:col-span-2 rounded-lg border border-amber-500/35 bg-amber-500/10 px-2.5 py-2 text-xs text-amber-800 dark:text-amber-300 leading-relaxed">
                    提示：当前输入的 Client Secret 格式像 UUID（机密 ID）。在微软后台请复制<strong>「值 (Value)」</strong>列，切勿复制「机密 ID (Secret ID)」，否则换取令牌会失败。
                  </p>
                )}
                {manual ? (
                  secret('refresh_token', 'Refresh Token')
                ) : (
                  <div className="sm:col-span-2 space-y-1.5">
                    <Button
                      variant="outline"
                      type="button"
                      className="w-full"
                      onClick={(e) => void authorize(e.currentTarget.form!)}
                    >
                      跳转浏览器 OAuth 授权
                    </Button>
                    {!storageId && (
                      <p className="text-[11px] text-muted-foreground text-center">
                        提示：首次添加请先点击上方按钮完成浏览器授权，跳回本弹窗后再填写名称并点击底部「保存存储实例」。
                      </p>
                    )}
                  </div>
                )}
              </div>
            </div>
          )}
        </>
      )}

      {problem && (
        <p
          role="alert"
          className="sm:col-span-2 break-words text-sm text-destructive"
        >
          {problem}
        </p>
      )}
    </div>
  );
}
