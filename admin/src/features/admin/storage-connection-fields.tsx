import { useState } from 'react';
import {
  api,
  errorMessage,
  STORAGE_TYPES,
  type StorageConfig,
  type StorageKind,
} from '@/lib/api';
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
import { Textarea } from '@/components/ui/textarea';

export function StorageConnectionFields({
  kind,
  provider,
  config,
  change,
  storageId,
  authorized,
  setPending,
}: {
  kind: StorageKind;
  provider: string;
  config: StorageConfig;
  change: (key: string, value: string | number | boolean) => void;
  storageId?: string;
  authorized: boolean;
  setPending: (value: boolean) => void;
}) {
  const [auth, setAuth] = useState(
    kind === 'openlist'
      ? 'token'
      : kind === 'webdav' && !config.username
        ? 'bearer_token'
        : 'password',
  );
  const [manual, setManual] = useState(false);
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
          onChange={(e) =>
            change(
              key,
              key === 'port' && e.target.value !== ''
                ? Number(e.target.value)
                : e.target.value,
            )
          }
        />
      </div>
    );
  }
  function secret(key: string, label: string, oauth = false) {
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
        ) : (
          <Input
            {...props}
            type={
              ['client_id', 'access_key_id'].includes(key) ? 'text' : 'password'
            }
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
                  onClick={fetchKey}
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
              大视频以流式上传至
              OpenList。播放百度网盘等来源的视频时会自动透传网盘要求的请求头。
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
      {(kind === 'gdrive' || kind === 'onedrive') && (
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
          {!authorized && (
            <div className="sm:col-span-2 space-y-3">
              <Label>
                <Switch checked={manual} onCheckedChange={setManual} />
                高级：手动粘贴令牌
              </Label>
              <div
                key={String(manual)}
                className="grid min-w-0 gap-3 sm:grid-cols-2"
              >
                {secret('client_id', 'Client ID', !manual)}
                {secret('client_secret', 'Client Secret', !manual)}
                {manual ? (
                  secret('refresh_token', 'Refresh Token')
                ) : (
                  <Button
                    variant="outline"
                    type="button"
                    className="sm:col-span-2"
                    onClick={(e) => void authorize(e.currentTarget.form!)}
                  >
                    跳转浏览器 OAuth 授权
                  </Button>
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
