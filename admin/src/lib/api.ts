import { useQuery } from '@tanstack/react-query';
import { Cable, Cloud, Database, FolderSync, HardDrive, Network, Server, UploadCloud } from 'lucide-react';
export { formatDuration } from './duration';

export type User = {
  id: string;
  username: string;
  is_admin: boolean;
  disabled: boolean;
  quota_bytes: number;
  violation_count: number;
  moderation_exempt: boolean;
  content_ban: 'auto' | 'manual' | null;
  totp_enabled?: boolean;
  created_at?: string;
};

export type Account = {
  user: User;
  used_bytes: number;
};

export type PictureScene = 'album' | 'hosting' | 'both';

export const SCENE_LABELS: Record<PictureScene, string> = {
  album: '家庭相册',
  hosting: '图床外链',
  both: '相册+图床',
};

export type ExifMeta = {
  make?: string;
  model?: string;
  lens_model?: string;
  focal_length?: number;
  focal_length_35mm?: number;
  f_number?: number;
  exposure_time?: string;
  iso?: number;
};

export type Picture = {
  media_kind?: 'image' | 'video';
  duration_ms?: number | null;
  storage_id?: string;
  storage_name?: string;
  storage_kind?: StorageKind;
  id: string;
  user_id: string;
  username?: string;
  album_id: string | null;
  album_ids?: string[];
  scene?: PictureScene;
  original_name: string;
  content_type?: string;
  size_bytes: number;
  width: number;
  height: number;
  created_at?: string;
  taken_at?: string | null;
  location_name?: string | null;
  exif_meta?: ExifMeta | null;
  ai_category?: string | null;
  ai_tags?: string[];
  ai_status?: string | null;
  url: string;
  legacy_key?: string | null;
  legacy_url?: string | null;
  thumbnail_url: string;
  deleted_at: string | null;
  trashed_at?: string | null;
  purge_at?: string | null;
  is_public: boolean;
  moderation_status: string;
  moderation_reason: string;
  moderation_hold: boolean;
  duplicate?: boolean;
  is_favorite?: boolean;
  active_shares?: number;
};

export type Album = {
  default_storage_id?: string | null;
  cover_image_id?: string | null;
  id: string;
  parent_id?: string | null;
  name: string;
  description: string | null;
  image_count?: number;
  cover_id?: string | null;
};

export type Settings = {
  video_upload_enabled?: boolean;
  max_image_bytes?: number;
  max_video_bytes?: number;
  registration_open: boolean;
  contact_url: string | null;
  private_images?: boolean;
  trash_retention_days?: number;
};

export type Page<T> = {
  items: T[];
  has_more: boolean;
  total?: number;
};

export type TrashPageResponse = Page<Picture> & {
  retention_days: number;
  trash_bytes: number;
};

export type AdminOverview = {
  users_total: number;
  users_disabled: number;
  users_banned: number;
  images_total: number;
  images_public: number;
  used_bytes: number;
  registration_open: boolean;
  reviews_pending: number;
  jobs_active: number;
};

export type ReviewItem = {
  id: string;
  username: string;
  status: string;
  reason: string;
  categories: string[];
  counted: boolean;
  attempts: number;
  image_id: string | null;
  created_at: string;
};

export type AiProvider = {
  base_url: string;
  key: string;
  model: string;
};

export type AiConfig = {
  generation: AiProvider;
  generation_mode: 'images' | 'responses';
  moderation: AiProvider;
  image_model: string;
  moderation_enabled: boolean;
  before_publish: boolean;
  daily_limit: number;
  concurrent_limit: number;
  ban_threshold: number;
  generation_key_set?: boolean;
  moderation_key_set?: boolean;
  classification_enabled?: boolean;
  classification_use_moderation?: boolean;
  classification?: AiProvider;
  classification_key_set?: boolean;
};

export type AiStatus = {
  enabled: boolean;
  used: number;
  daily_limit: number;
  unlimited: boolean;
};

export type AiConversation = {
  id: string;
  title: string;
};

export type AiInputMode = 'auto' | 'none' | 'image' | 'mask';

export type AiMessage = {
  id: string;
  prompt: string;
  text: string;
  reference_id: string | null;
  input_mode?: AiInputMode;
  has_mask?: boolean;
  had_image?: boolean;
  image_id: string | null;
  image_status: string | null;
  image_reason: string | null;
  reference_status: string | null;
  status: string;
  error: string;
};

export const STORAGE_CATEGORIES = {
  local: '本机磁盘',
  remote_server: '远程服务器与 OpenList',
  object_storage: '对象存储',
  cloud_drive: '授权云盘',
} as const;
export type StorageCategory = keyof typeof STORAGE_CATEGORIES;
export type StorageConfig = Record<string, string | number | boolean>;
export type StorageTemplate = {
  label: string;
  defaults: StorageConfig;
  endpointHint?: string;
};
export type StorageKind =
  | 'local'
  | 'sftp'
  | 'openlist'
  | 'webdav'
  | 'ftp'
  | 's3'
  | 'gdrive'
  | 'onedrive';
export const STORAGE_TYPES: Record<
  StorageKind,
  {
    label: string;
    category: StorageCategory;
    icon: typeof Cloud;
    templates: Record<string, StorageTemplate>;
  }
> = {
  local: {
    label: '本机磁盘（当前宿主机）',
    category: 'local',
    icon: HardDrive,
    templates: { local_fs: { label: '本机磁盘', defaults: {} } },
  },
  sftp: {
    label: '远程 SFTP 大盘鸡',
    category: 'remote_server',
    icon: Server,
    templates: {
      sftp: { label: '远程 SFTP', defaults: { port: 22, root_path: '/' } },
    },
  },
  openlist: {
    label: 'OpenList 聚合网盘',
    category: 'remote_server',
    icon: FolderSync,
    templates: {
      openlist: {
        label: 'OpenList (百度/夸克等)',
        defaults: { mount_path: '/' },
      },
    },
  },
  webdav: {
    label: '远程 WebDAV',
    category: 'remote_server',
    icon: Network,
    templates: {
      webdav: {
        label: 'WebDAV',
        defaults: { mount_path: '/', direct_put: false },
      },
    },
  },
  ftp: {
    label: '远程 FTP/FTPS',
    category: 'remote_server',
    icon: Cable,
    templates: {
      ftps_explicit: {
        label: '显式 FTPS (推荐)',
        defaults: { port: 21, root_path: '/', insecure_skip_verify: false },
      },
      ftps_implicit: {
        label: '隐式 FTPS',
        defaults: { port: 990, root_path: '/', insecure_skip_verify: false },
      },
      ftp_plain: {
        label: '明文 FTP',
        defaults: { port: 21, root_path: '/', insecure_skip_verify: false },
      },
    },
  },
  s3: {
    label: '对象存储（R2/OSS/COS/S3）',
    category: 'object_storage',
    icon: Database,
    templates: {
      cloudflare_r2: {
        label: 'Cloudflare R2',
        defaults: { region: 'auto', path_style: true },
        endpointHint: 'https://<account-id>.r2.cloudflarestorage.com',
      },
      aliyun_oss: {
        label: '阿里云 OSS',
        defaults: { region: 'cn-hangzhou', path_style: false },
        endpointHint: 'https://oss-cn-hangzhou.aliyuncs.com',
      },
      tencent_cos: {
        label: '腾讯云 COS',
        defaults: { region: 'ap-guangzhou', path_style: false },
        endpointHint: 'https://cos.ap-guangzhou.myqcloud.com',
      },
      aws_s3: {
        label: 'AWS S3',
        defaults: { region: 'us-east-1', path_style: false },
        endpointHint: 'https://s3.us-east-1.amazonaws.com',
      },
      custom_s3: {
        label: '通用 S3',
        defaults: { region: 'us-east-1', path_style: true },
        endpointHint: 'https://storage.example.com:9000',
      },
    },
  },
  gdrive: {
    label: 'Google Drive',
    category: 'cloud_drive',
    icon: Cloud,
    templates: { google_drive: { label: 'Google Drive', defaults: {} } },
  },
  onedrive: {
    label: 'Microsoft OneDrive',
    category: 'cloud_drive',
    icon: UploadCloud,
    templates: {
      microsoft_onedrive: {
        label: 'OneDrive',
        defaults: { root_path: '/PicCove', tenant: 'common' },
      },
    },
  },
};

export function storageTemplate(kind: StorageKind, provider?: string) {
  const templates = STORAGE_TYPES[kind].templates;
  const first = Object.keys(templates)[0];
  // Single-protocol instances may use the server's historical provider name.
  return {
    provider: provider || first,
    ...(templates[provider || first] ?? templates[first]),
  };
}

export type SelectableStorage = {
  id: string;
  name: string;
  kind: StorageKind;
  category: StorageCategory;
  provider: string;
  default: boolean;
};
export type StorageLocation = SelectableStorage & {
  path: string | null;
  host_path?: string | null;
  backing_kind?: 'host_bind' | 'docker_volume' | null;
  config: StorageConfig;
  has_credentials: boolean;
  auth_mode?: 'password' | 'private_key' | 'bearer_token' | 'token' | null;
  enabled: boolean;
  allow_user_select: boolean;
  max_bytes: number | null;
  delivery_mode: 'proxy' | 'public_cdn_redirect' | 'presigned_redirect';
  public_base_url: string | null;
  health_status: 'ok' | 'error' | 'untested' | 'auth_expired';
  checked_at: string | null;
  last_latency_ms: number | null;
  total_bytes: number | null;
  count: number;
  used_bytes: number;
  available_bytes: number | null;
  error: string | null;
};

export type FileJob = {
  id: string;
  kind: string;
  status: string;
  total: number;
  completed: number;
  failed: number;
  created_at?: string;
};

export type FileJobItem = {
  id: string;
  source_key: string;
  status: string;
  error: string | null;
};

export type ImportCandidate = {
  key: string;
  size: number;
  signature: string;
};

export type SystemStatus = {
  version: string;
  manager: { state: string; message?: string } | null;
  manager_error: string | null;
};

export type ReleaseCheck = {
  latest: string;
  update_available: boolean;
  url: string;
};

export type ApiTokenItem = {
  default_storage_id: string | null;
  default_storage_name?: string;
  id: string;
  name: string;
  token_prefix: string | null;
  scopes: TokenScope[];
  expires_at: string | null;
  rate_limit_per_min: number | null;
  default_album_id: string | null;
  default_album_name: string | null;
  default_public: boolean;
  default_scene: PictureScene;
  last_used_at: string | null;
  created_at: string;
};

export const TOKEN_SCOPES = ['images:upload', 'images:read', 'images:trash', 'albums:read', 'albums:create'] as const;
export type TokenScope = (typeof TOKEN_SCOPES)[number];
export const TOKEN_PRESETS = { upload: [TOKEN_SCOPES[0]], spiderflow: TOKEN_SCOPES } as const;

export function tokenExpired(expiresAt: string | null, now = Date.now()) {
  return expiresAt !== null && Date.parse(expiresAt) <= now;
}

export type CreatedApiToken = ApiTokenItem & {
  token: string;
};

export type ImageShareItem = {
  id: string;
  url: string;
  expires_at: string | null;
  max_views?: number | null;
  view_count?: number;
  read_mode?: 'direct' | 'confirm';
  has_password?: boolean;
  allow_download?: boolean;
  created_at: string;
};

export type OwnedImageShareItem = ImageShareItem & {
  image_id: string;
  original_name: string;
  thumbnail_url: string;
};

export type AlbumShareItem = {
  id: string;
  album_id: string;
  album_name?: string;
  url: string;
  expires_at: string | null;
  max_views?: number | null;
  view_count?: number;
  has_password?: boolean;
  allow_download?: boolean;
  created_at: string;
};

export type MySharesResponse = {
  image_shares: OwnedImageShareItem[];
  album_shares: AlbumShareItem[];
};

export type TimelineDayBucket = {
  date: string;
  count: number;
  cover_id: string | null;
};

export type PersonCluster = {
  id: string;
  name: string | null;
  image_count: number;
  cover_face_id: string | null;
  is_singleton: boolean;
  hidden?: boolean;
};

export type SessionItem = {
  id: string;
  kind: 'web' | 'device';
  device_name: string;
  created_at: string;
  last_used_at: string;
  expires_at: string;
  is_current: boolean;
};

export type DevicePairTicket = {
  pair_code: string;
  expires_at: string;
  qr_uri: string;
};

export type PersonPatch = {
  name?: string | null;
  hidden?: boolean;
  cover_face_id?: string | null;
};

export type PersonMerge = { target_id: string };

export type ImageFaceItem = {
  id: string;
  bbox: [number, number, number, number];
  score: number;
  person_id: string | null;
  person_name: string | null;
  decision: 'auto' | 'manual' | 'ignored';
};

export type ImageFaceAction =
  | { action: 'split'; name?: string | null }
  | { action: 'assign'; person_id: string }
  | { action: 'ignore' };

export type PlaceBucket = {
  name: string;
  place_path: string;
  count: number;
  child_count: number;
  cover_id: string | null;
};

export type SmartConfig = {
  face_config: { enabled: boolean };
  face_enabled: boolean;
  models_ready: boolean;
  model_dir: string;
  missing_models: string[];
  downloading: boolean;
  download_error: string | null;
  geocoder: {
    enabled: boolean;
    provider: 'amap' | 'tencent' | 'nominatim';
    base_url: string;
    key: string;
    key_set: boolean;
  };
};

export type SmartBackfillResult = { queued: number };

export type SmartAlbumsSummary = {
  ai_enabled: boolean;
  pending_count: number;
  unclassified_count: number;
  categories: { category: string; count: number; cover_id: string | null }[];
  locations: { location: string; count: number; cover_id: string | null }[];
  people_summary: {
    ready_count: number;
    singleton_count: number;
    pending_count: number;
    enabled: boolean;
    models_ready: boolean;
  };
  places_summary: {
    cities: PlaceBucket[];
    pending_count: number;
    geocoder_enabled: boolean;
  };
};

export const AI_CATEGORY_LABELS: Record<string, string> = {
  people: '人物人像',
  scenery: '自然景色',
  screenshot: '屏幕截图',
  document: '文档与票据',
  food: '美食餐饮',
  animal: '萌宠动物',
  architecture: '建筑空间',
  illustration: '插画与 AI',
  other: '其他素材',
};

export type BatchImageResult = {
  processed: number;
  skipped: number;
};

export const LINK_FORMATS = [
  ['url', '图片地址（直链）'],
  ['markdown', 'Markdown 外链'],
  ['bbcode', 'BBCode 外链'],
  ['html', 'HTML 外链'],
  ['markdown-thumbnail', 'Markdown 缩略图链接'],
  ['bbcode-thumbnail', 'BBCode 缩略图链接'],
  ['html-thumbnail', 'HTML 缩略图链接'],
] as const;

export const REVIEW_LABELS: Record<string, string> = {
  unreviewed: '未审核',
  exempt: '免审',
  pending: '待审核',
  running: '审核中',
  passed: '已通过',
  blocked: '违规拦截',
  review: '待复核',
  failed: '审核失败',
};

export function reviewBadgeVariant(
  status?: string | null,
): 'success' | 'warning' | 'destructive' | 'info' | 'secondary' {
  switch (status) {
    case 'passed':
      return 'success';
    case 'exempt':
      return 'info';
    case 'pending':
    case 'running':
    case 'review':
      return 'warning';
    case 'blocked':
    case 'failed':
      return 'destructive';
    default:
      return 'secondary';
  }
}

export class ApiError extends Error {
  constructor(
    message: string,
    public status: number,
  ) {
    super(message);
  }
}

export function errorMessage(error: unknown, fallback = '操作失败'): string {
  return error instanceof Error && error.message ? error.message : fallback;
}

export async function api<T>(
  path: string,
  method = 'GET',
  body?: unknown,
  signal?: AbortSignal,
): Promise<T> {
  const effectiveSignal =
    signal ??
    (typeof AbortSignal !== 'undefined' && 'timeout' in AbortSignal
      ? AbortSignal.timeout(30_000)
      : undefined);
  const response = await fetch(`/api/v1${path}`, {
    method,
    credentials: 'same-origin',
    signal: effectiveSignal,
    headers:
      body && !(body instanceof FormData)
        ? { 'Content-Type': 'application/json' }
        : undefined,
    body:
      body instanceof FormData
        ? body
        : body === undefined
          ? undefined
          : JSON.stringify(body),
  });
  if (!response.ok) {
    const data = await response.json().catch(() => ({}));
    throw new ApiError(
      data.error || `请求失败 (${response.status})`,
      response.status,
    );
  }
  return response.headers.get('content-type')?.includes('application/json')
    ? response.json()
    : (undefined as T);
}

export function useMe() {
  return useQuery({
    queryKey: ['me'],
    queryFn: () =>
      api<Account>('/me').catch((error) => {
        if (error instanceof ApiError && error.status === 401) return null;
        throw error;
      }),
    retry: false,
    staleTime: 0,
    refetchOnWindowFocus: true,
  });
}

export function useSettings() {
  return useQuery({
    queryKey: ['settings'],
    queryFn: () => api<Settings>('/settings'),
    retry: false,
  });
}

export function useStorageLocations(enabled = true) {
  return useQuery({
    queryKey: ['storage-locations'],
    queryFn: async () => {
      const data = await api<{
        items: StorageLocation[];
        allowed_roots: string[];
        oauth_redirect_uri?: string;
      }>('/storage-locations');
      // Before the multi-storage migration every list entry described a host directory.
      return {
        ...data,
        items: data.items.map((loc) =>
          loc.kind ? loc : { ...loc, kind: 'local' as const, config: {} },
        ),
      };
    },
    enabled,
    retry: false,
  });
}

export const MiB = 1024 ** 2;
export const GiB = 1024 * MiB;
export const MEDIA_PRESETS = [
  { name: '轻量图床', image: 10, video: 100 },
  { name: '均衡相册', image: 25, video: 500 },
  { name: '高清原片', image: 50, video: (2 * GiB) / MiB },
  { name: '影音大盘', image: 100, video: (10 * GiB) / MiB },
] as const;

export function mediaLimits(settings?: Settings) {
  return {
    videoEnabled: settings?.video_upload_enabled === true,
    imageBytes: settings?.max_image_bytes ?? MEDIA_PRESETS[0].image * MiB,
    videoBytes: settings?.max_video_bytes ?? MEDIA_PRESETS[1].video * MiB,
  };
}

export function limitSize(bytes: number) {
  return bytes >= GiB && bytes % GiB === 0
    ? `${bytes / GiB} GiB`
    : `${bytes / MiB} MiB`;
}

const IMAGE_ACCEPT =
  'image/jpeg,image/png,image/webp,image/gif,image/avif,image/heic,image/heif,.avif,.heic,.heif';
const VIDEO_ACCEPT = 'video/mp4,video/webm,video/quicktime,.mp4,.webm,.mov';
export function mediaAccept(video: boolean) {
  return video ? IMAGE_ACCEPT + ',' + VIDEO_ACCEPT : IMAGE_ACCEPT;
}
export function isVideoFile(file: Pick<File, 'name' | 'type'>) {
  return file.type.startsWith('video/') || /\.(mp4|webm|mov)$/i.test(file.name);
}
export function isConvertibleStillImage(file: Pick<File, 'name' | 'type'>) {
  return (
    /\.(heic|heif|avif)$/i.test(file.name) ||
    /^image\/(heic|heif|avif)$/i.test(file.type)
  );
}
export function isMediaFile(file: File) {
  return (
    /\.(jpe?g|png|webp|gif|heic|heif|avif)$/i.test(file.name) ||
    isConvertibleStillImage(file) ||
    isVideoFile(file)
  );
}

export async function transcodeStillImageIfNeeded(file: File): Promise<File> {
  if (!isConvertibleStillImage(file)) return file;
  if (typeof createImageBitmap !== 'function' || typeof document === 'undefined') {
    return file;
  }
  let bitmap: ImageBitmap;
  try {
    bitmap = await createImageBitmap(file);
  } catch {
    throw new Error(
      `当前浏览器无法解码 ${file.name}（HEIC 仅在 Safari / macOS / iOS 或移动端客户端原生支持自动转换，其他桌面浏览器请先转为 WebP 或 JPEG）`,
    );
  }
  try {
    const canvas = document.createElement('canvas');
    canvas.width = bitmap.width;
    canvas.height = bitmap.height;
    const ctx = canvas.getContext('2d');
    if (!ctx) throw new Error('浏览器画布初始化失败');
    ctx.drawImage(bitmap, 0, 0);
    const blob = await new Promise<Blob>((resolve, reject) => {
      canvas.toBlob(
        (b) => (b ? resolve(b) : reject(new Error('WebP 编码失败'))),
        'image/webp',
        0.92,
      );
    });
    const stem = file.name.replace(/\.(heic|heif|avif)$/i, '') || 'image';
    return new File([blob], `${stem}.webp`, {
      type: 'image/webp',
      lastModified: file.lastModified,
    });
  } finally {
    bitmap.close();
  }
}

export function size(bytes: number): string {
  if (bytes < MiB) return `${(bytes / 1024).toFixed(1)} KiB`;
  if (bytes < GiB) return `${(bytes / MiB).toFixed(1)} MiB`;
  return `${(bytes / GiB).toFixed(2)} GiB`;
}

export function isRestrictedImage(status: string | null): boolean {
  return status === 'blocked' || status === 'review';
}

export function canUseAiReference(image: Picture, ownerId: string | undefined): boolean {
  return (
    image.user_id === ownerId &&
    image.media_kind !== 'video' &&
    !image.deleted_at &&
    !image.trashed_at &&
    !isRestrictedImage(image.moderation_status)
  );
}

export function sharingProblem(image: Picture): string | null {
  if (image.deleted_at) return '图片已删除，外链已失效';
  if (image.trashed_at) return '图片在回收站中，外链已停用';
  if (isRestrictedImage(image.moderation_status))
    return '图片受审核限制，暂不能公开分享';
  if (
    image.moderation_hold &&
    ['pending', 'running', 'failed'].includes(image.moderation_status)
  )
    return '图片尚未通过审核，暂不能公开分享';
  if (!image.is_public) return '这是私有图片，设为公开后即可分享外链';
  return null;
}

export async function latestPictures(
  pictures: Picture[],
  all = false,
  signal?: AbortSignal,
): Promise<Picture[]> {
  const request = new AbortController();
  const abort = () => request.abort();
  if (signal?.aborted) abort();
  else signal?.addEventListener('abort', abort, { once: true });
  const timeout = setTimeout(abort, 15000);
  const ids = [...new Set(pictures.map((item) => item.id))];
  const current = new Map<string, Picture>();
  try {
    for (let index = 0; index < ids.length; index += 48) {
      const page = await api<Page<Picture>>(
        `/images?all=${all}&ids=${ids.slice(index, index + 48).join(',')}`,
        'GET',
        undefined,
        request.signal,
      );
      page.items.forEach((item) => current.set(item.id, item));
    }
    return pictures.map(
      (item) =>
        current.get(item.id) || {
          ...item,
          deleted_at: item.deleted_at || new Date().toISOString(),
        },
    );
  } finally {
    clearTimeout(timeout);
    signal?.removeEventListener('abort', abort);
  }
}

export function imageLink(image: Picture, format: string): string {
  if (format === 'legacy') return image.legacy_url || image.url;
  const isVideo = image.media_kind === 'video';
  if (format === 'bbcode' || format === 'bbcode-thumbnail') {
    const esc = (v: string) =>
      v.replace(/[\[\]]/g, (c) => (c === '[' ? '%5B' : '%5D'));
    if (isVideo && format === 'bbcode') {
      return `[url=${esc(image.url)}]${image.original_name}[/url]`;
    }
    const img = `[img]${esc(format === 'bbcode-thumbnail' ? image.thumbnail_url || image.url : image.url)}[/img]`;
    return format === 'bbcode-thumbnail'
      ? `[url=${esc(image.url)}]${img}[/url]`
      : img;
  }
  if (format === 'markdown' || format === 'markdown-thumbnail' || format === 'markdown-link') {
    const alt = image.original_name
      .replace(/[\r\n]/g, ' ')
      .replace(/[\\[\]]/g, '\\$&');
    const url = (value: string) =>
      value.replace(/[\s()\\<>]/g, (c) =>
        encodeURIComponent(c).replace(/\(/g, '%28').replace(/\)/g, '%29'),
      );
    if (format === 'markdown-link') return `[${alt}](${url(image.url)})`;
    if (isVideo && format === 'markdown') return `[▶ ${alt}](${url(image.url)})`;
    const preview = `![${alt}](${url(format === 'markdown-thumbnail' ? image.thumbnail_url || image.url : image.url)})`;
    return format === 'markdown-thumbnail'
      ? `[${preview}](${url(image.url)})`
      : preview;
  }
  if (format === 'html' || format === 'html-thumbnail') {
    const escape = (value: string) =>
      value.replace(
        /[&<>"']/g,
        (char) =>
          ({
            '&': '&amp;',
            '<': '&lt;',
            '>': '&gt;',
            '"': '&quot;',
            "'": '&#39;',
          })[char]!,
      );
    if (isVideo && format === 'html') {
      const poster = image.thumbnail_url
        ? ` poster="${escape(image.thumbnail_url)}"`
        : '';
      return `<video controls preload="metadata"${poster} src="${escape(image.url)}"></video>`;
    }
    const img = `<img src="${escape(format === 'html-thumbnail' ? image.thumbnail_url || image.url : image.url)}" alt="${escape(image.original_name)}" />`;
    return format === 'html-thumbnail'
      ? `<a href="${escape(image.url)}">${img}</a>`
      : img;
  }
  return image.url;
}
