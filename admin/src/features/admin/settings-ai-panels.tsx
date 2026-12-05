import { lazy, Suspense, useEffect, useState, type FormEvent } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { BookOpen, RefreshCw } from 'lucide-react';
import { toast } from 'sonner';
import { Alert, AlertDescription } from '@/components/ui/alert';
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
import { api, errorMessage, type AiConfig, type SmartConfig } from '@/lib/api';

const AdminConfigGuides = lazy(() => import('./admin-config-guides'));

export function AiSettingsPanel() {
  const client = useQueryClient();
  const query = useQuery({
    queryKey: ['ai-config'],
    queryFn: () => api<AiConfig>('/admin/ai'),
  });

  if (query.isPending) {
    return (
      <Card>
        <CardContent className="py-12 text-center text-sm text-muted-foreground" role="status">
          正在读取 AI 配置…
        </CardContent>
      </Card>
    );
  }

  if (query.isError) {
    return (
      <Card>
        <CardContent className="py-12 text-center space-y-3" role="alert">
          <p className="text-sm text-destructive">{errorMessage(query.error)}</p>
          <Button variant="outline" onClick={() => void query.refetch()}>
            重试
          </Button>
        </CardContent>
      </Card>
    );
  }

  return (
    <AiSettingsForm
      config={query.data}
      onSaved={() => {
        void client.invalidateQueries({ queryKey: ['ai-config'] });
        void client.invalidateQueries({ queryKey: ['ai-status'] });
      }}
    />
  );
}

function AiSettingsForm({
  config,
  onSaved,
}: {
  config: AiConfig;
  onSaved: () => void;
}) {
  const [mode, setMode] = useState<'images' | 'responses'>(
    config.generation_mode,
  );
  const [genUrl, setGenUrl] = useState(config.generation.base_url);
  const [modUrl, setModUrl] = useState(config.moderation.base_url);
  const [moderationEnabled, setModerationEnabled] = useState(
    config.moderation_enabled,
  );
  const [clsEnabled, setClsEnabled] = useState(
    config.classification_enabled ?? false,
  );
  const [clsUseModeration, setClsUseModeration] = useState(
    config.classification_use_moderation ?? true,
  );
  const [clsUrl, setClsUrl] = useState(
    config.classification?.base_url || '',
  );
  const genUrlChanged =
    genUrl.trim().replace(/\/+$/, '') !==
    config.generation.base_url.trim().replace(/\/+$/, '');
  const modUrlChanged =
    modUrl.trim().replace(/\/+$/, '') !==
    config.moderation.base_url.trim().replace(/\/+$/, '');
  const clsUrlChanged =
    clsUrl.trim().replace(/\/+$/, '') !==
    (config.classification?.base_url || '').trim().replace(/\/+$/, '');
  const [beforePublish, setBeforePublish] = useState(config.before_publish);
  const [models, setModels] = useState<Record<string, string[]>>({});
  const [fetchingProvider, setFetchingProvider] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [guideOpen, setGuideOpen] = useState(false);

  async function discoverModels(
    provider: 'generation' | 'moderation' | 'classification',
    form: HTMLFormElement,
  ) {
    const values = new FormData(form);
    setFetchingProvider(provider);
    try {
      const list = await api<string[]>('/admin/ai/models', 'POST', {
        provider,
        base_url: String(values.get(`${provider}_url`) || '').trim(),
        key: String(values.get(`${provider}_key`) || ''),
      });
      setModels((prev) => ({ ...prev, [provider]: list }));
      if (list.length) {
        toast.success(`已拉取 ${list.length} 个可用模型`);
      } else {
        toast.info('上游未返回模型列表，请直接输入模型 ID');
      }
    } catch (error) {
      setModels((prev) => ({ ...prev, [provider]: [] }));
      toast.error(`${errorMessage(error)}（可直接手动填写模型 ID）`);
    } finally {
      setFetchingProvider(null);
    }
  }

  async function handleSubmit(e: FormEvent<HTMLFormElement>) {
    e.preventDefault();
    if (saving) return;
    const el = e.currentTarget;
    const form = new FormData(el);

    const generation = {
      base_url: String(form.get('generation_url') || '').trim(),
      key: String(form.get('generation_key') || ''),
      model: String(form.get('generation_model') ?? config.generation.model ?? '').trim(),
    };
    const moderation = {
      base_url: String(form.get('moderation_url') || '').trim(),
      key: String(form.get('moderation_key') || ''),
      model: String(form.get('moderation_model') || '').trim(),
    };
    const classification = {
      base_url: String(
        form.get('classification_url') ?? config.classification?.base_url ?? '',
      ).trim(),
      key: String(form.get('classification_key') || ''),
      model: String(
        form.get('classification_model') ?? config.classification?.model ?? '',
      ).trim(),
    };
    const imageModel = String(form.get('image_model') || '').trim();

    setSaving(true);
    try {
      await api('/admin/ai', 'PATCH', {
        generation,
        moderation,
        classification,
        classification_enabled: clsEnabled,
        classification_use_moderation: clsUseModeration,
        generation_mode: mode,
        image_model: imageModel,
        moderation_enabled: moderationEnabled,
        before_publish: beforePublish,
        daily_limit: Number(form.get('daily_limit')),
        concurrent_limit: Number(form.get('concurrent_limit')),
        ban_threshold: Number(form.get('ban_threshold')),
      });
      for (const fieldName of [
        'generation_key',
        'moderation_key',
        'classification_key',
      ]) {
        const input = el.elements.namedItem(
          fieldName,
        ) as HTMLInputElement | null;
        if (input) input.value = '';
      }
      toast.success('AI 设置已保存');
      onSaved();
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setSaving(false);
    }
  }

  return (
    <form onSubmit={(e) => void handleSubmit(e)} className="space-y-5">
      <Card>
        <CardHeader>
          <CardHeading>
            <CardTitle>AI 图片生成接口</CardTitle>
            <CardDescription>
              配置 OpenAI 兼容图片接口与模型，清空基础地址可停用生图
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
              配置指引
            </Button>
          </CardToolbar>
        </CardHeader>
        <CardContent className="space-y-4">
          <div className="space-y-2 max-w-sm">
            <Label>生图调用协议</Label>
            <Select
              value={mode}
              onValueChange={(v) => setMode(v as 'images' | 'responses')}
            >
              <SelectTrigger aria-label="生图方式">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="images">独立图片模型（推荐）</SelectItem>
                <SelectItem value="responses">
                  Responses 对话工具调用模式
                </SelectItem>
              </SelectContent>
            </Select>
          </div>

          <div className="grid sm:grid-cols-2 gap-4">
            <div className="space-y-2">
              <Label htmlFor="gen-url">API 基础地址</Label>
              <Input
                id="gen-url"
                name="generation_url"
                type="url"
                value={genUrl}
                placeholder="https://api.example.com/v1"
                onChange={(e) => {
                  setGenUrl(e.target.value);
                  setModels((prev) => ({ ...prev, generation: [] }));
                }}
              />
            </div>
            <div className="space-y-2">
              <Label htmlFor="gen-key">
                API 密钥
                {config.generation_key_set && !genUrlChanged && (
                  <span className="text-xs font-normal text-muted-foreground ms-1.5">
                    （已保存，留空不修改）
                  </span>
                )}
              </Label>
              <Input
                id="gen-key"
                name="generation_key"
                type="password"
                required={
                  !!genUrl.trim() &&
                  (!config.generation_key_set || genUrlChanged)
                }
                autoComplete="new-password"
                maxLength={4096}
                placeholder={
                  config.generation_key_set && !genUrlChanged
                    ? '••••••••'
                    : 'sk-...'
                }
                onChange={() =>
                  setModels((prev) => ({ ...prev, generation: [] }))
                }
              />
            </div>
          </div>

          <div className="flex flex-wrap items-center gap-2.5">
            <Button
              type="button"
              size="sm"
              variant="outline"
              disabled={!!fetchingProvider || saving}
              onClick={(e) => {
                if (e.currentTarget.form)
                  void discoverModels('generation', e.currentTarget.form);
              }}
            >
              <RefreshCw
                className={
                  fetchingProvider === 'generation' ? 'animate-spin' : undefined
                }
              />
              拉取模型列表
            </Button>
            {models.generation?.length ? (
              <span className="text-xs text-muted-foreground">
                已读取 {models.generation.length} 个模型
              </span>
            ) : null}
          </div>

          <datalist id="generation-models">
            {models.generation?.map((id) => (
              <option key={id} value={id} />
            ))}
          </datalist>

          <div className="grid sm:grid-cols-2 gap-4">
            <div className="space-y-2">
              <Label htmlFor="gen-image-model">图片模型 ID</Label>
              <Input
                id="gen-image-model"
                name="image_model"
                list="generation-models"
                required={!!genUrl.trim()}
                defaultValue={config.image_model}
                maxLength={200}
                placeholder="例如 gpt-image-1.5"
              />
            </div>
            {mode === 'responses' && (
              <div className="space-y-2">
                <Label htmlFor="gen-chat-model">主对话模型 ID</Label>
                <Input
                  id="gen-chat-model"
                  name="generation_model"
                  list="generation-models"
                  required={!!genUrl.trim()}
                  defaultValue={config.generation.model}
                  maxLength={200}
                  placeholder="例如 gpt-4.1"
                />
              </div>
            )}
          </div>
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <CardHeading>
            <CardTitle>内容视觉审核</CardTitle>
            <CardDescription>
              自动拦截明确违规内容并计次，疑似内容转入人工复核队列
            </CardDescription>
          </CardHeading>
          <CardToolbar>
            <Label htmlFor="mod-enable-switch" className="text-xs">
              启用审核
            </Label>
            <Switch
              id="mod-enable-switch"
              checked={moderationEnabled}
              onCheckedChange={setModerationEnabled}
              aria-label="开启新增图片审核"
            />
          </CardToolbar>
        </CardHeader>
        <CardContent className="space-y-4">
          <div className="grid sm:grid-cols-2 gap-4">
            <div className="space-y-2">
              <Label htmlFor="mod-url">审核 API 基础地址</Label>
              <Input
                id="mod-url"
                name="moderation_url"
                type="url"
                required={moderationEnabled}
                value={modUrl}
                placeholder="https://api.example.com/v1"
                onChange={(e) => {
                  setModUrl(e.target.value);
                  setModels((prev) => ({ ...prev, moderation: [] }));
                }}
              />
            </div>
            <div className="space-y-2">
              <Label htmlFor="mod-key">
                API 密钥
                {config.moderation_key_set && !modUrlChanged && (
                  <span className="text-xs font-normal text-muted-foreground ms-1.5">
                    （已保存，留空不修改）
                  </span>
                )}
              </Label>
              <Input
                id="mod-key"
                name="moderation_key"
                type="password"
                required={
                  moderationEnabled &&
                  (!config.moderation_key_set || modUrlChanged)
                }
                autoComplete="new-password"
                maxLength={4096}
                placeholder={
                  config.moderation_key_set && !modUrlChanged
                    ? '••••••••'
                    : 'sk-...'
                }
                onChange={() =>
                  setModels((prev) => ({ ...prev, moderation: [] }))
                }
              />
            </div>
          </div>

          <div className="flex flex-wrap items-center gap-2.5">
            <Button
              type="button"
              size="sm"
              variant="outline"
              disabled={!!fetchingProvider || saving}
              onClick={(e) => {
                if (e.currentTarget.form)
                  void discoverModels('moderation', e.currentTarget.form);
              }}
            >
              <RefreshCw
                className={
                  fetchingProvider === 'moderation' ? 'animate-spin' : undefined
                }
              />
              拉取模型列表
            </Button>
            {models.moderation?.length ? (
              <span className="text-xs text-muted-foreground">
                已读取 {models.moderation.length} 个模型
              </span>
            ) : null}
          </div>

          <datalist id="moderation-models">
            {models.moderation?.map((id) => (
              <option key={id} value={id} />
            ))}
          </datalist>

          <div className="grid sm:grid-cols-2 gap-4">
            <div className="space-y-2">
              <Label htmlFor="mod-model">视觉审核模型 ID</Label>
              <Input
                id="mod-model"
                name="moderation_model"
                list="moderation-models"
                required={moderationEnabled}
                defaultValue={config.moderation.model}
                maxLength={200}
                placeholder="输入支持视觉输入的模型 ID"
              />
            </div>
            <div className="space-y-2">
              <Label htmlFor="ban-threshold">累计违规自动封禁阈值</Label>
              <Input
                id="ban-threshold"
                type="number"
                name="ban_threshold"
                required
                min={1}
                max={10000}
                defaultValue={config.ban_threshold}
              />
            </div>
          </div>

          <div className="flex items-center justify-between gap-3 rounded-xl border border-border bg-muted/30 p-3.5">
            <div>
              <p className="text-sm font-medium text-mono">先审后发模式</p>
              <p className="text-xs text-muted-foreground">
                开启后新上传图片需审核通过才允许匿名外链访问（关闭则为先发后审）
              </p>
            </div>
            <Switch
              checked={beforePublish}
              onCheckedChange={setBeforePublish}
              aria-label="先审后发"
            />
          </div>
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <CardHeading>
            <CardTitle>AI 智能相册分类与标签</CardTitle>
            <CardDescription>
              自动将图片归入人物、景色、截图、美食等智能相册并生成中文检索标签（与违规审核互不影响）
            </CardDescription>
          </CardHeading>
          <CardToolbar>
            <Label htmlFor="cls-enable-switch" className="text-xs">
              启用智能分类
            </Label>
            <Switch
              id="cls-enable-switch"
              checked={clsEnabled}
              onCheckedChange={setClsEnabled}
              aria-label="开启 AI 智能相册分类"
            />
          </CardToolbar>
        </CardHeader>
        <CardContent className="space-y-4">
          <div className="flex items-center justify-between gap-3 rounded-xl border border-border bg-muted/30 p-3.5">
            <div>
              <p className="text-sm font-medium text-mono">
                直接复用上方视觉审核接口
              </p>
              <p className="text-xs text-muted-foreground">
                开启后共享视觉审核的 API 地址、密钥与模型（关闭可单独指定更轻量的分类模型）
              </p>
            </div>
            <Switch
              checked={clsUseModeration}
              onCheckedChange={setClsUseModeration}
              aria-label="复用视觉审核接口"
            />
          </div>

          {!clsUseModeration && (
            <div className="space-y-4 pt-1">
              <div className="grid sm:grid-cols-2 gap-4">
                <div className="space-y-2">
                  <Label htmlFor="cls-url">分类 API 基础地址</Label>
                  <Input
                    id="cls-url"
                    name="classification_url"
                    type="url"
                    required={clsEnabled && !clsUseModeration}
                    value={clsUrl}
                    placeholder="https://api.example.com/v1"
                    onChange={(e) => {
                      setClsUrl(e.target.value);
                      setModels((prev) => ({ ...prev, classification: [] }));
                    }}
                  />
                </div>
                <div className="space-y-2">
                  <Label htmlFor="cls-key">
                    API 密钥
                    {config.classification_key_set && !clsUrlChanged && (
                      <span className="text-xs font-normal text-muted-foreground ms-1.5">
                        （已保存，留空不修改）
                      </span>
                    )}
                  </Label>
                  <Input
                    id="cls-key"
                    name="classification_key"
                    onChange={() => setModels((prev) => ({ ...prev, classification: [] }))}
                    type="password"
                    required={
                      clsEnabled &&
                      !clsUseModeration &&
                      (!config.classification_key_set || clsUrlChanged)
                    }
                    autoComplete="new-password"
                    maxLength={4096}
                    placeholder={
                      config.classification_key_set && !clsUrlChanged
                        ? '••••••••'
                        : 'sk-...'
                    }
                  />
                </div>
              </div>

              <Button size="sm" type="button" variant="outline" disabled={!!fetchingProvider || saving}
                onClick={(e) => { if (e.currentTarget.form) void discoverModels('classification', e.currentTarget.form); }}>
                <RefreshCw className={fetchingProvider === 'classification' ? 'animate-spin' : undefined} />拉取模型列表
              </Button>
              <datalist id="classification-models">{models.classification?.map((id) => <option key={id} value={id} />)}</datalist>
              <div className="space-y-2 max-w-md">
                <Label htmlFor="cls-model">视觉分类模型 ID</Label>
                <Input
                  id="cls-model"
                  list="classification-models"
                  name="classification_model"
                  required={clsEnabled && !clsUseModeration}
                  defaultValue={config.classification?.model || ''}
                  maxLength={200}
                  placeholder="例如 gpt-4o-mini 或 gemini-2.5-flash"
                />
              </div>
            </div>
          )}
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <CardHeading>
            <CardTitle>用户生图配额限制</CardTitle>
            <CardDescription>控制普通用户的每日生图上限与并发数</CardDescription>
          </CardHeading>
        </CardHeader>
        <CardContent className="grid sm:grid-cols-2 gap-4">
          <div className="space-y-2">
            <Label htmlFor="ai-daily-limit">每日图片生成上限（UTC）</Label>
            <Input
              id="ai-daily-limit"
              type="number"
              name="daily_limit"
              required
              min={1}
              max={10000}
              defaultValue={config.daily_limit}
            />
          </div>
          <div className="space-y-2">
            <Label htmlFor="ai-concurrent-limit">单用户最大并发任务数</Label>
            <Input
              id="ai-concurrent-limit"
              type="number"
              name="concurrent_limit"
              required
              min={1}
              max={4}
              defaultValue={config.concurrent_limit}
            />
          </div>
        </CardContent>
      </Card>

      <div className="flex justify-end">
        <Button type="submit" disabled={saving}>
          {saving ? '正在保存…' : '保存 AI 设置'}
        </Button>
      </div>
      {guideOpen && (
        <Suspense fallback={null}>
          <AdminConfigGuides
            open={guideOpen}
            onOpenChange={setGuideOpen}
            topic="ai"
          />
        </Suspense>
      )}
    </form>
  );
}

export function SmartSettingsPanel() {
  const client = useQueryClient();
  const [draft, setDraft] = useState<Partial<Omit<SmartConfig['geocoder'], 'key_set'>>>({});
  const [guideOpen, setGuideOpen] = useState(false);
  const query = useQuery({
    queryKey: ['smart-config'],
    queryFn: () => api<SmartConfig>('/admin/smart-config'),
    refetchInterval: ({ state }) => state.status !== 'error' && state.data?.downloading ? 2000 : false,
  });
  const downloadError = query.data?.download_error;
  useEffect(() => {
    if (downloadError) {
      const error = new Error(downloadError);
      toast.error(errorMessage(error));
    }
  }, [downloadError]);

  const refreshSettings = () => Promise.all([
    client.invalidateQueries({ queryKey: ['smart-config'] }),
    client.invalidateQueries({ queryKey: ['smart-albums'] }),
  ]);
  const toggleFaces = useMutation({
    mutationFn: (enabled: boolean) => api<SmartConfig>('/admin/smart-config', 'PATCH', { face_enabled: enabled }),
    onSuccess: refreshSettings,
    onError: (error) => toast.error(errorMessage(error)),
  });
  const download = useMutation({
    mutationFn: () => api<void>('/admin/smart-config/models/download', 'POST'),
    onError: (error) => toast.error(errorMessage(error)),
    onSettled: () => client.invalidateQueries({ queryKey: ['smart-config'] }),
  });
  const saveGeocoder = useMutation({
    mutationFn: (geocoder: Omit<SmartConfig['geocoder'], 'key_set'>) =>
      api<void>('/admin/smart-config', 'PATCH', { geocoder }),
    onError: (error) => toast.error(errorMessage(error)),
    onSuccess: async () => {
      await refreshSettings();
      setDraft({});
      toast.success('多级地理位置设置已保存');
    },
  });
  const config = query.data;
  const readError = query.isError && (
    <Alert variant="destructive" appearance="light">
      <AlertDescription>读取智能配置失败：{errorMessage(query.error)}</AlertDescription>
      <Button size="sm" variant="outline" onClick={() => void query.refetch()}>重新读取</Button>
    </Alert>
  );
  if (!config) return readError || <p role="status" className="text-sm text-muted-foreground">正在读取智能配置…</p>;

  const saved = config.geocoder;
  const { enabled, provider, base_url, key } = { ...saved, ...draft };
  const sameProvider = provider === saved.provider && base_url.trim().replace(/\/+$/, '') === saved.base_url.replace(/\/+$/, '');
  return (
    <div className="space-y-5">
      {readError}
      <Card>
        <CardHeader>
          <CardHeading>
            <CardTitle>本地分人像聚类</CardTitle>
            <CardDescription>在本地识别照片中的面孔，归入各自的人物相册。</CardDescription>
          </CardHeading>
          <CardToolbar>
            <Button
              type="button"
              size="sm"
              variant="outline"
              onClick={() => setGuideOpen(true)}
            >
              <BookOpen className="size-3.5" />
              离线模型指引
            </Button>
            <Label htmlFor="smart-faces-enable">启用人物聚类</Label>
            <Switch id="smart-faces-enable" checked={config.face_enabled} disabled={toggleFaces.isPending}
              onCheckedChange={(value) => toggleFaces.mutate(value)} />
          </CardToolbar>
        </CardHeader>
        <CardContent className="space-y-3">
          <div className="flex flex-wrap items-center gap-2 text-sm">
            <span>本地 ONNX 模型</span>
            <Badge variant={config.models_ready ? 'success' : 'warning'} appearance="light">{config.models_ready ? '已就绪' : '缺失模型文件'}</Badge>
          </div>
          <p className="break-all text-sm text-muted-foreground">
            离线安装目录 <code>{config.model_dir}</code>{config.model_dir !== '/data/models' && '（容器默认 /data/models）'}
          </p>
          <div aria-live="polite" className="space-y-1 text-sm">
            {config.downloading && <p>正在下载并校验，尚待就绪 {config.missing_models.length} 个模型文件。</p>}
            {config.missing_models.length > 0 && <p className="break-all text-muted-foreground">待就绪文件：{config.missing_models.join('、')}</p>}
          </div>
          {downloadError && <Alert variant="destructive" appearance="light"><AlertDescription className="break-all">{downloadError}</AlertDescription></Alert>}
          <Button variant="outline" disabled={download.isPending || config.downloading || query.isError}
            onClick={() => download.mutate()}>
            <RefreshCw className={download.isPending || config.downloading ? 'animate-spin' : undefined} />
            一键下载并校验模型
          </Button>
        </CardContent>
      </Card>

      <form onSubmit={(e) => {
        e.preventDefault();
        saveGeocoder.mutate({ enabled, provider, base_url: base_url.trim(), key });
      }}>
        <Card>
          <CardHeader>
            <CardHeading>
              <CardTitle>多级地理位置（逆地理编码）</CardTitle>
              <CardDescription>将照片的 GPS 坐标发送给所选服务商，补全城市、区县和街道。</CardDescription>
            </CardHeading>
            <CardToolbar>
              <Button
                type="button"
                size="sm"
                variant="outline"
                onClick={() => setGuideOpen(true)}
              >
                <BookOpen className="size-3.5" />
                Key 申请防坑指引
              </Button>
              <Label htmlFor="geocoder-enable">启用逆地理编码</Label>
              <Switch id="geocoder-enable" checked={enabled} disabled={saveGeocoder.isPending}
                onCheckedChange={(value) => setDraft({ ...draft, enabled: value })} />
            </CardToolbar>
          </CardHeader>
          <CardContent className="space-y-4">
            <div className="space-y-2">
              <Label htmlFor="geocoder-provider">服务商</Label>
              <Select value={provider} disabled={saveGeocoder.isPending} onValueChange={(value) =>
                setDraft({ ...draft, provider: value as SmartConfig['geocoder']['provider'] })}>
                <SelectTrigger id="geocoder-provider"><SelectValue /></SelectTrigger>
                <SelectContent>
                  <SelectItem value="amap">高德地图 Web API</SelectItem>
                  <SelectItem value="tencent">腾讯位置服务</SelectItem>
                  <SelectItem value="nominatim">OpenStreetMap Nominatim</SelectItem>
                </SelectContent>
              </Select>
            </div>
            <div className="grid gap-4 sm:grid-cols-2">
              <div className="space-y-2">
                <Label htmlFor="geocoder-url">自定义接口地址（可选）</Label>
                <Input id="geocoder-url" type="url" value={base_url} disabled={saveGeocoder.isPending}
                  placeholder="留空使用服务商默认地址" onChange={(e) => setDraft({ ...draft, base_url: e.target.value })} />
              </div>
              <div className="space-y-2">
                <Label htmlFor="geocoder-key">API Key</Label>
                <Input id="geocoder-key" type="password" autoComplete="new-password" disabled={saveGeocoder.isPending} value={key}
                  placeholder={saved.key_set && sameProvider ? '••••••••' : '输入服务商密钥'}
                  onChange={(e) => setDraft({ ...draft, key: e.target.value })} />
                <p className="text-xs text-muted-foreground">{saved.key_set && sameProvider
                  ? '已设置密钥，留空保持原密钥不变。'
                  : provider === 'nominatim' ? 'Nominatim 无需 API Key。' : '启用此服务商时需填写对应的密钥。'}</p>
              </div>
            </div>
            <Button type="submit" disabled={saveGeocoder.isPending}>{saveGeocoder.isPending ? '保存中…' : '保存地点设置'}</Button>
          </CardContent>
        </Card>
      </form>
      {guideOpen && (
        <Suspense fallback={null}>
          <AdminConfigGuides
            open={guideOpen}
            onOpenChange={setGuideOpen}
            topic="smart"
            modelDir={config.model_dir}
          />
        </Suspense>
      )}
    </div>
  );
}
