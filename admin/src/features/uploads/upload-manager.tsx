import {
  createContext,
  useContext,
  useCallback,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { useBlocker } from 'react-router-dom';
import { toast } from 'sonner';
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
import { api, ApiError, errorMessage, isConvertibleStillImage, isVideoFile, limitSize, mediaLimits, transcodeStillImageIfNeeded, useSettings, type Page, type Picture, type PictureScene, type Settings } from '@/lib/api';
import { invalidateImageQueries } from '@/lib/image-actions';
import { uploadImage, uploadHash, uploadTimeout, SMALL_UPLOAD_BYTES, UploadError } from '@/lib/upload';
import { deleteUploads, loadUploads, saveUploadsBatch } from './upload-store';

import { videoPoster } from './staged-preview';
const UPLOAD_CONCURRENCY = 3;
const AUTO_UPLOAD_KEY = 'piccove.upload.auto_start';

export type UploadItem = {
  id: string;
  batchId?: string;
  orderIndex: number;
  parallel?: boolean;
  file?: File;
  name: string;
  queuedAt: number;
  hash?: string;
  uncertain?: boolean;
  targetAlbum: string;
  targetScene?: PictureScene;
  storageId?: string;
  targetPrivate?: boolean;
  stripMetadata?: boolean;
  status: string;
  progress: number;
  error?: string;
  image?: Picture;
};

type UploadContextValue = {
  queue: UploadItem[];
  activeBatchId: string;
  startNewBatch: () => string;
  autoUpload: boolean;
  setAutoUpload: (auto: boolean) => void;
  busy: boolean;
  retryAfter: number;
  stageFiles: (
    files: FileList | File[],
    targetAlbum: string,
    targetPrivate?: boolean,
    stripMetadata?: boolean,
    storageId?: string,
    targetScene?: PictureScene,
  ) => Promise<number>;
  updateStagedOptions: (
    targetAlbum: string,
    targetPrivate: boolean,
    stripMetadata: boolean,
    storageId?: string,
    targetScene?: PictureScene,
  ) => void;
  commitStaged: (
    targetAlbum: string,
    targetPrivate: boolean,
    stripMetadata: boolean,
    storageId?: string,
    targetScene?: PictureScene,
  ) => void;
  reorderBatch: (batchId: string, orderedIds: string[]) => void;
  clearStaged: (batchId?: string) => void;
  upload: (
    files: FileList | File[],
    targetAlbum: string,
    targetPrivate?: boolean,
    stripMetadata?: boolean,
    parallel?: boolean,
    storageId?: string,
    targetScene?: PictureScene,
  ) => void;
  retryFailed: () => void;
  clearQueue: () => void;
  clearCompleted: () => void;
  removeImage: (id: string) => void;
  removePending: (id: string) => void;
  stopWaiting: () => void;
  ready: boolean;
  storageError: string;
  prepareLeave: () => Promise<boolean>;
  resetLeave: () => void;
  updateImages: (images: Picture[]) => void;
};

const UploadContext = createContext<UploadContextValue | null>(null);

function makeId() {
  return globalThis.crypto?.randomUUID?.() || `${Date.now()}-${Math.random()}`;
}

function isUnfinishedItem(item: UploadItem) {
  return (
    !item.image &&
    item.status !== '暂缓' &&
    !(item.status === '失败' && !item.file)
  );
}

export function UploadProvider({
  children,
  owner,
}: {
  children: ReactNode;
  owner: string;
}) {
  const client = useQueryClient();
  const settings = useSettings();
  function fileProblem(file: File) {
    if (!file.size) return '文件为空';
    const policy = client.getQueryData<Settings>(['settings']);
    // The server still enforces the current limits when settings are unavailable.
    if (!policy) return undefined;
    const video = isVideoFile(file);
    const limits = mediaLimits(policy);
    if (video && !limits.videoEnabled) return '站点已关闭视频上传';
    const max = video ? limits.videoBytes : limits.imageBytes;
    if (file.size > max) return `${video ? '单个视频' : '单张图片'}超过 ${limitSize(max)} 限制`;
  }
  const [queue, setQueue] = useState<UploadItem[]>([]);
  const [activeBatchId, setActiveBatchId] = useState<string>(() => makeId());
  const activeBatchRef = useRef<string>(activeBatchId);
  activeBatchRef.current = activeBatchId;

  const [autoUpload, setAutoUploadState] = useState<boolean>(() => {
    try {
      return localStorage.getItem(AUTO_UPLOAD_KEY) === '1';
    } catch {
      return false;
    }
  });
  const setAutoUpload = (value: boolean) => {
    setAutoUploadState(value);
    try {
      localStorage.setItem(AUTO_UPLOAD_KEY, value ? '1' : '0');
    } catch {
      // Ignore storage failures.
    }
  };

  const [busy, setBusy] = useState(false);
  const [retryAfter, setRetryAfter] = useState(0);
  const queueRef = useRef<UploadItem[]>([]);
  const busyRef = useRef(false);
  const mounted = useRef(true);
  const [ready, setReady] = useState(false);
  const readyGateRef = useRef<{
    owner: string;
    promise: Promise<void>;
    resolve: () => void;
  } | null>(null);
  if (!readyGateRef.current || readyGateRef.current.owner !== owner) {
    let resolve!: () => void;
    const promise = new Promise<void>((r) => {
      resolve = r;
    });
    readyGateRef.current = { owner, promise, resolve };
  }
  const [storageError, setStorageError] = useState('');
  const writes = useRef(Promise.resolve());
  const persistenceFailed = useRef(false);
  const leaveAllowed = useRef(false);
  const [leavePrompt, setLeavePrompt] = useState<{
    message: string;
    resolve: (ok: boolean) => void;
  } | null>(null);

  const askConfirm = useCallback((message: string) =>
    new Promise<boolean>((resolve) => {
      setLeavePrompt({ message, resolve });
    }), []);

  const blocker = useBlocker(
    ({ nextLocation }) =>
      !leaveAllowed.current &&
      (!ready || queueRef.current.some(isUnfinishedItem)) &&
      nextLocation.pathname !== '/app' &&
      !nextLocation.pathname.startsWith('/app/'),
  );

  useEffect(() => {
    let cancelled = false;
    void loadUploads(owner)
      .then((items) => {
        if (cancelled) return;
        const now = Date.now();
        const expiredFinished = items
          .filter((item) => !!item.image && now - item.queuedAt > 86_400_000)
          .map((item) => item.id);
        if (expiredFinished.length > 0) {
          void deleteUploads(owner, expiredFinished).catch(() => {
            if (!cancelled) setStorageError('过期上传记录未能清理，刷新后可能重新出现。');
          });
        }
        const restored = items
          .filter((item) => !(item.image && now - item.queuedAt > 86_400_000))
          .sort(
            (a, b) =>
              (a.orderIndex ?? a.queuedAt) - (b.orderIndex ?? b.queuedAt) ||
              a.queuedAt - b.queuedAt,
          )
          .map((item, idx) => {
            const normalizedOrder =
              typeof item.orderIndex === 'number' ? item.orderIndex : idx;
            if (item.image || item.status === '暂缓') {
              return { ...item, orderIndex: normalizedOrder };
            }
            return {
              ...item,
              orderIndex: normalizedOrder,
              status: item.status === '失败' && !item.file ? '失败' : '等待重试',
              progress: 0,
              uncertain:
                item.uncertain ||
                ['上传中', '服务器处理中', '核对结果'].includes(item.status),
            };
          });
        queueRef.current = restored;
        setQueue(restored);
        // Restore active batch if there is an existing staged draft batch
        const stagedItem = [...restored]
          .reverse()
          .find((item) => item.status === '暂缓' && item.batchId);
        if (stagedItem?.batchId) {
          activeBatchRef.current = stagedItem.batchId;
          setActiveBatchId(stagedItem.batchId);
        }
      })
      .catch(() => {
        persistenceFailed.current = true;
        if (!cancelled)
          setStorageError('浏览器本地队列不可用，本页仍可正常上传。');
      })
      .finally(() => {
        if (!cancelled) {
          setReady(true);
          readyGateRef.current?.resolve();
        }
      });
    return () => {
      cancelled = true;
    };
  }, [owner]);

  const prepareLeave = useCallback(async () => {
    if (!ready) {
      toast.info('正在读取上传状态，请稍候');
      return false;
    }
    await writes.current;
    const hasUnfinished = queueRef.current.some(isUnfinishedItem);
    const hasUnsavedDraft =
      persistenceFailed.current &&
      queueRef.current.some((item) => item.status === '暂缓' && item.file);
    const failedBeforeLeaving = persistenceFailed.current;
    if (hasUnfinished || hasUnsavedDraft) {
      const confirmed = await askConfirm(
        failedBeforeLeaving
          ? '本地队列保存不可用，现在离开可能丢失待上传图片。确定离开工作台吗？'
          : '当前仍有未完成的上传任务，离开工作台后将暂停（重新进入后可继续）。确定离开吗？',
      );
      if (!confirmed) return false;
    }
    controller.current?.abort();
    await Promise.resolve();
    await writes.current;
    if (
      !failedBeforeLeaving &&
      persistenceFailed.current &&
      queueRef.current.some((item) => !item.image && item.file)
    ) {
      const forceLeave = await askConfirm(
        '本地队列保存失败，离开后未完成的图片将无法自动恢复。仍要离开吗？',
      );
      if (!forceLeave) return false;
    }
    leaveAllowed.current = true;
    return true;
  }, [ready, askConfirm]);

  useEffect(() => {
    if (blocker.state !== 'blocked') return;
    void prepareLeave().then((allowed) => {
      if (allowed) blocker.proceed();
      else blocker.reset();
    });
  }, [blocker, prepareLeave]);

  useEffect(() => {
    const timer = retryAfter
      ? window.setTimeout(
          () => setRetryAfter(0),
          Math.max(0, retryAfter - Date.now()),
        )
      : undefined;
    return () => {
      if (timer) window.clearTimeout(timer);
    };
  }, [retryAfter]);

  useEffect(() => {
    mounted.current = true;
    const warn = (event: BeforeUnloadEvent) => {
      const needsWarn =
        queueRef.current.some(isUnfinishedItem) ||
        (persistenceFailed.current &&
          queueRef.current.some((item) => item.status === '暂缓' && item.file));
      if (!needsWarn) return;
      event.preventDefault();
      event.returnValue = '';
    };
    window.addEventListener('beforeunload', warn);
    return () => {
      mounted.current = false;
      window.removeEventListener('beforeunload', warn);
    };
  }, []);

  function update(
    updater: (items: UploadItem[]) => UploadItem[],
    persist = true,
  ) {
    if (!mounted.current) return Promise.resolve();
    const before = queueRef.current;
    const next = updater(queueRef.current);
    queueRef.current = next;
    setQueue(next);
    if (persist && !persistenceFailed.current) {
      const beforeIds = new Set(before.map((item) => item.id));
      const nextIds = new Set(next.map((item) => item.id));
      const removed = before
        .filter((item) => !nextIds.has(item.id))
        .map((item) => item.id);
      const changed = next
        .filter(
          (item) =>
            !before.includes(item) && !(item.status === '失败' && !item.file),
        )
        .map((item) => ({ item, create: !beforeIds.has(item.id) }));
      writes.current = writes.current
        .then(async () => {
          if (persistenceFailed.current) return;
          await saveUploadsBatch(owner, changed, removed);
        })
        .catch(() => {
          persistenceFailed.current = true;
          if (mounted.current)
            setStorageError('本地队列空间不足，本页仍可继续上传。');
        });
    }
    return writes.current;
  }

  const inFlightHashesRef = useRef<Map<string, Promise<string>>>(new Map());
  const wakeWorkersRef = useRef<(() => void) | null>(null);

  async function hashFile(id: string, file: File, signal?: AbortSignal): Promise<string> {
    const hashes = inFlightHashesRef.current;
    for (;;) {
      const pending = hashes.get(id);
      if (pending) return pending;
      const saved = queueRef.current.find((item) => item.id === id)?.hash;
      if (saved) return saved;
      if (hashes.size < 2) break;
      await Promise.race(hashes.values()).catch(() => undefined);
    }
    const pending = uploadHash(file, signal)
      .then((hash) => {
        void update((items) => items.map((row) => row.id === id ? { ...row, hash } : row), false);
        return hash;
      })
      .finally(() => hashes.delete(id));
    hashes.set(id, pending);
    return pending;
  }

  function prehashPending() {
    if (!mounted.current || !globalThis.crypto?.subtle) return;
    for (const row of queueRef.current) {
      if (inFlightHashesRef.current.size >= 2) break;
      if (!row.file || row.file.size > SMALL_UPLOAD_BYTES || row.hash || !['暂缓', '等待'].includes(row.status) || inFlightHashesRef.current.has(row.id)) continue;
      void hashFile(row.id, row.file).catch((error: Error) => {
        // An upload worker reports its own errors after claiming the row.
        if (mounted.current && queueRef.current.some((i) => i.id === row.id && ['暂缓', '等待'].includes(i.status))) {
          toast.error(`${row.name}：无法计算文件摘要`);
          void update((items) => items.map((i) => i.id === row.id ? { ...i, status: '失败', error: error.message } : i));
        }
      }).finally(prehashPending);
    }
  }

  async function process(signal: AbortSignal) {
    const errors: string[] = [];
    let paused = false;
    let uploadedAny = false;
    let uploadedVideo = false;

    const claimNextWaiting = (parallelOnly: boolean): UploadItem | undefined => {
      if (!mounted.current || signal.aborted || paused) return undefined;
      // Strictly claim by lowest orderIndex first!
      let candidate: UploadItem | undefined;
      for (const row of queueRef.current) {
        if (row.status === '等待' && (!parallelOnly || row.parallel)) {
          if (!candidate || row.orderIndex < candidate.orderIndex) {
            candidate = row;
          }
        }
      }
      if (!candidate) return undefined;
      const itemId = candidate.id;
      const nextStatus = candidate.uncertain ? '核对结果' : '上传中';
      const claimed = {
        ...candidate,
        status: nextStatus,
        progress: 0,
        error: undefined,
      };
      void update((items) => items.map((row) => row.id === itemId ? claimed : row));
      return claimed;
    };

    const runWorker = async (item: UploadItem) => {
      const itemId = item.id;
      await writes.current;
      if (signal.aborted || !mounted.current) return;
      let submitted = false;
      try {
        if (!item.file) throw new Error('本地队列缺少文件');
        const video = isVideoFile(item.file);
        // New large files stream immediately. Only an interrupted transfer needs its local hash.
        const needHash = item.uncertain || (item.file.size <= SMALL_UPLOAD_BYTES && globalThis.crypto?.subtle);
        const hash = item.hash || (needHash ? await hashFile(itemId, item.file, signal) : undefined);
        if (signal.aborted || !mounted.current) return;
        let existing: Picture | undefined;
        if (item.uncertain && hash) {
          const lookup = new AbortController();
          const timeout = setTimeout(() => lookup.abort(), 15000);
          const abort = () => lookup.abort();
          signal.addEventListener('abort', abort, { once: true });
          try {
            existing = (
              await api<Page<Picture>>(
                `/images?content_hash=${hash}&expected_user_id=${owner}&stripped=${Boolean(item.stripMetadata && !video)}`,
                'GET',
                undefined,
                lookup.signal,
              )
            ).items[0];
          } catch (err) {
            if (err instanceof ApiError) {
              throw new UploadError(
                [401, 409].includes(err.status)
                  ? err.message
                  : `暂时无法核对上次上传状态，请稍后重试（未重复上传）：${err.message}`,
                err.status,
              );
            }
            throw new Error(
              `暂时无法核对上次上传状态，请稍后重试（未重复上传）：${errorMessage(err)}`,
            );
          } finally {
            clearTimeout(timeout);
            signal.removeEventListener('abort', abort);
          }
        }
        if (signal.aborted || !mounted.current) return;
        const body = new FormData();
        if (!existing) {
          const problem = fileProblem(item.file);
          if (problem) throw new Error(problem);
          body.append('file', item.file);
          if (video) {
            const poster = await videoPoster(item.file);
            if (poster) body.append('poster', poster, 'poster.jpg');
          }
          if (signal.aborted || !mounted.current) return;
        }
        await update((items) =>
          items.map((row) =>
            row.id === itemId
              ? { ...row, hash, uncertain: true, status: '上传中' }
              : row,
          ),
        );
        if (signal.aborted || !mounted.current) return;
        const query = [
          `expected_user_id=${owner}`,
          item.targetAlbum !== 'all' ? `album_id=${item.targetAlbum}` : '',
          item.targetScene && item.targetScene !== 'both' ? `scene=${item.targetScene}` : '',
          item.storageId ? `storage_id=${encodeURIComponent(item.storageId)}` : '',
          item.targetPrivate ? 'private=true' : '',
          item.stripMetadata ? 'strip_metadata=true' : '',
        ]
          .filter(Boolean)
          .join('&');
        submitted = !existing;
        const result = existing
          ? { ...existing, duplicate: true }
          : await uploadImage(
              `/images?${query}`,
              body,
              (progress) =>
                update(
                  (items) =>
                    items.map((row) =>
                      row.id === itemId
                        ? {
                            ...row,
                            progress,
                            status:
                              progress === 100 ? '服务器处理中' : '上传中',
                          }
                        : row,
                    ),
                  false,
                ),
              signal,
              uploadTimeout(item.file.size),
            );
        // Backfill strictly in-place by itemId — orderIndex never changes!
        await update((items) =>
          items.map((row) =>
            row.id === itemId
              ? {
                  ...row,
                  status: result.duplicate ? '已存在' : '完成',
                  image: result,
                  file: undefined,
                  uncertain: false,
                }
              : row,
          ),
        );
        uploadedAny = true;
        if (video) uploadedVideo = true;
      } catch (error) {
        const text = error instanceof Error ? error.message : '操作失败';
        await update((items) =>
          items.map((row) =>
            row.id === itemId
              ? {
                  ...row,
                  status: signal.aborted ? '等待重试' : '失败',
                  error: text,
                  uncertain:
                    submitted && error instanceof UploadError &&
                    error.status >= 400 &&
                    error.status < 500
                      ? false
                      : row.uncertain,
                }
              : row,
          ),
        );
        if (signal.aborted) return;
        errors.push(`${item.name}：${text}`);
        if (
          error instanceof UploadError &&
          [401, 409, 429, 503].includes(error.status)
        ) {
          paused = true;
          await update((items) =>
            items.map((row) =>
              row.status === '等待' ? { ...row, status: '等待重试' } : row,
            ),
          );
          if (error.status === 429) setRetryAfter(Date.now() + 60_000);
          return;
        }
      }
    };

    await new Promise<void>((resolve) => {
      let active = 0;
      let serialRunning = false;
      const wake = () => {
        while (active < UPLOAD_CONCURRENCY) {
          const item = claimNextWaiting(serialRunning);
          if (!item) break;
          active++;
          if (!item.parallel) serialRunning = true;
          void runWorker(item).finally(() => {
            active--;
            if (!item.parallel) serialRunning = false;
            wake();
          });
        }
        if (!active) {
          wakeWorkersRef.current = null;
          resolve();
        }
      };
      wakeWorkersRef.current = wake;
      wake();
    });

    if (mounted.current) {
      if (signal.aborted || paused)
        await update((items) =>
          items.map((item) =>
            !item.image &&
            ['等待', '上传中', '服务器处理中', '核对结果'].includes(item.status)
              ? { ...item, status: '等待重试' }
              : item,
          ),
        );
      setBusy(false);
      busyRef.current = false;
      if (uploadedAny) {
        await invalidateImageQueries(client);
      }
      if (!mounted.current || busyRef.current) return;
      // Check if more '等待' items arrived right as workers finished
      if (!paused && !signal.aborted && queueRef.current.some((i) => i.status === '等待')) {
        start();
        return;
      }
      if (paused || queueRef.current.some((item) => item.status === '等待重试'))
        toast.error('上传已暂停，可在上传工作台或右上角队列中点击重试');
      else if (errors.length)
        toast.error('部分文件上传未成功，请查看卡片错误原因');
      else if (uploadedAny) toast.success(uploadedVideo ? '媒体上传完成' : '图片上传完成');
    }
  }

  const controller = useRef<AbortController | null>(null);
  useEffect(() => () => controller.current?.abort(), []);

  function start() {
    if (busyRef.current) {
      wakeWorkersRef.current?.();
      return;
    }
    busyRef.current = true;
    setBusy(true);
    controller.current = new AbortController();
    void process(controller.current.signal);
  }

  function startNewBatch() {
    const id = makeId();
    activeBatchRef.current = id;
    setActiveBatchId(id);
    return id;
  }

  async function enqueueInternal(
    files: FileList | File[],
    targetAlbum: string,
    targetPrivate: boolean,
    stripMetadata: boolean,
    initialStatus: '暂缓' | '等待',
    parallel: boolean,
    storageId?: string,
    targetScene?: PictureScene,
  ): Promise<number> {
    const selectedFiles = Array.from(files);
    if (!selectedFiles.length) return 0;
    await readyGateRef.current?.promise;
    if (!mounted.current) return 0;
    if (initialStatus === '等待' && retryAfter > Date.now()) {
      toast.info('上传过于频繁，请稍后再试');
      return 0;
    }

    const batchId = activeBatchRef.current;
    const baseTime = Math.max(
      Date.now(),
      queueRef.current.reduce((m, row) => Math.max(m, row.queuedAt), 0) + 1,
    );
    const baseOrder =
      queueRef.current.reduce((m, row) => Math.max(m, row.orderIndex ?? 0), -1) +
      1;

    const prepared = await Promise.all(
      selectedFiles.map(async (rawFile) => {
        if (!isConvertibleStillImage(rawFile)) {
          return { file: rawFile, displayName: rawFile.webkitRelativePath || rawFile.name };
        }
        try {
          const converted = await transcodeStillImageIfNeeded(rawFile);
          return { file: converted, displayName: converted.name };
        } catch (err) {
          return {
            file: rawFile,
            displayName: rawFile.webkitRelativePath || rawFile.name,
            convertError: errorMessage(err),
          };
        }
      }),
    );

    const items: UploadItem[] = prepared.map(({ file, displayName, convertError }, index) => {
      const problem = convertError || fileProblem(file);
      return {
        id: makeId(),
        batchId,
        orderIndex: baseOrder + index,
        parallel,
        file: problem ? undefined : file,
        name: displayName,
        queuedAt: baseTime + index,
        storageId,
        targetAlbum,
        targetScene,
        targetPrivate,
        stripMetadata,
        status: problem ? '失败' : initialStatus,
        progress: 0,
        error: problem,
      };
    });

    const validItems = items.filter((item) => item.file);
    await update((current) => [...current, ...items], validItems.length > 0);
    prehashPending();

    const rejected = items.filter(item => item.error);
    if (rejected.length) {
      const message = [...new Set(rejected.map(item => item.error))].join('；');
      if (!validItems.length) { toast.error(message); return 0; }
      toast.warning(`已跳过 ${rejected.length} 个文件：${message}`);
    }
    if (
      initialStatus === '等待' &&
      mounted.current &&
      !leaveAllowed.current &&
      validItems.length > 0
    ) {
      setRetryAfter(0);
      start();
    }
    return validItems.length;
  }

  async function stageFiles(
    files: FileList | File[],
    targetAlbum: string,
    targetPrivate = false,
    stripMetadata = false,
    storageId?: string,
    targetScene?: PictureScene,
  ) {
    return enqueueInternal(
      files,
      targetAlbum,
      targetPrivate,
      stripMetadata,
      '暂缓',
      true,
      storageId,
      targetScene,
    );
  }

  function updateStagedOptions(
    targetAlbum: string,
    targetPrivate: boolean,
    stripMetadata: boolean,
    storageId?: string,
    targetScene?: PictureScene,
  ) {
    const batchId = activeBatchRef.current;
    void update((items) =>
      items.map((item) =>
        item.batchId === batchId && item.status === '暂缓'
          ? { ...item, targetAlbum, targetPrivate, stripMetadata, storageId, targetScene: targetScene ?? item.targetScene }
          : item,
      ),
    );
  }

  function commitStaged(
    targetAlbum: string,
    targetPrivate: boolean,
    stripMetadata: boolean,
    storageId?: string,
    targetScene?: PictureScene,
  ) {
    if (retryAfter > Date.now()) {
      toast.info('上传过于频繁，请稍后再试');
      return;
    }
    const batchId = activeBatchRef.current;
    const hasStaged = queueRef.current.some(
      (item) => item.batchId === batchId && item.status === '暂缓' && item.file,
    );
    if (!hasStaged) return;
    setRetryAfter(0);
    void update((items) =>
      items.map((item) =>
        item.batchId === batchId && item.status === '暂缓' && item.file
          ? {
              ...item,
              parallel: true,
              storageId,
              targetAlbum,
              targetScene: targetScene ?? item.targetScene,
              targetPrivate,
              stripMetadata,
              status: '等待',
              error: undefined,
            }
          : item,
      ),
    ).then(() => {
      if (mounted.current && !leaveAllowed.current) {
        start();
      }
    });
  }

  function reorderBatch(batchId: string, orderedIds: string[]) {
    const posMap = new Map<string, number>();
    orderedIds.forEach((id, idx) => posMap.set(id, idx));
    void update((items) => {
      const batchItems = items.filter((i) => i.batchId === batchId);
      if (batchItems.length <= 1) return items;
      const minOrder = Math.min(...batchItems.map((i) => i.orderIndex));
      return items
        .map((item) => {
          if (item.batchId !== batchId) return item;
          const pos = posMap.get(item.id);
          return pos !== undefined ? { ...item, orderIndex: minOrder + pos } : item;
        })
        .sort((a, b) => a.orderIndex - b.orderIndex || a.queuedAt - b.queuedAt);
    });
  }

  function clearStaged(batchId?: string) {
    const target = batchId || activeBatchRef.current;
    void update((items) =>
      items.filter(
        (item) =>
          !(
            item.batchId === target &&
            (item.status === '暂缓' || (item.status === '失败' && !item.file))
          ),
      ),
    );
  }

  function upload(
    files: FileList | File[],
    targetAlbum: string,
    targetPrivate = false,
    stripMetadata = false,
    parallel = false,
    storageId?: string,
    targetScene?: PictureScene,
  ) {
    void enqueueInternal(
      files,
      targetAlbum,
      targetPrivate,
      stripMetadata,
      '等待',
      parallel,
      storageId,
      targetScene,
    );
  }

  function retryFailed() {
    if (busyRef.current) return;
    if (retryAfter > Date.now()) {
      toast.info('上传过于频繁，请稍后再试');
      return;
    }
    void update((items) =>
      items.map((item) =>
        ['失败', '等待重试'].includes(item.status) && item.file
          ? { ...item, status: '等待', error: undefined }
          : item,
      ),
    );
    if (queueRef.current.some((item) => item.status === '等待')) start();
  }

  async function clearQueue() {
    if (!busyRef.current) {
      // Preserve uncommitted staged drafts when clearing finished/failed history!
      const ids = queueRef.current
        .filter((item) => item.status !== '暂缓')
        .map((item) => item.id);
      if (!ids.length) return;
      writes.current = writes.current
        .then(() => deleteUploads(owner, ids))
        .then(() => {})
        .catch(() => {
          persistenceFailed.current = true;
          if (mounted.current)
            setStorageError('本地队列记录清理失败，刷新后可能重新出现。');
        });
      await writes.current;
      await update((items) => items.filter((item) => !ids.includes(item.id)), false);
    }
  }

  function clearCompleted() {
    void update((items) => items.filter((item) => !item.image));
  }

  function removeImage(imageId: string) {
    void update((items) => items.filter((item) => item.image?.id !== imageId));
  }

  function removePending(itemId: string) {
    void update((items) =>
      items.filter(
        (item) =>
          item.id !== itemId ||
          !['暂缓', '等待', '失败', '等待重试'].includes(item.status),
      ),
    );
  }

  function stopWaiting() {
    void update((items) =>
      items.map((item) =>
        item.status === '等待' ? { ...item, status: '等待重试' } : item,
      ),
    );
    toast.info('已暂停后续排队项，当前传输中的图片将继续完成');
  }

  return (
    <UploadContext.Provider
      value={{
        queue,
        activeBatchId,
        startNewBatch,
        autoUpload,
        setAutoUpload,
        busy,
        retryAfter,
        stageFiles,
        updateStagedOptions,
        commitStaged,
        reorderBatch,
        clearStaged,
        upload,
        retryFailed,
        clearQueue,
        clearCompleted,
        removeImage,
        removePending,
        stopWaiting,
        ready,
        storageError: [storageError, settings.isError ? `读取上传限制失败：${errorMessage(settings.error)}。上传时由服务器校验。` : ''].filter(Boolean).join(' '),
        prepareLeave,
        resetLeave: () => {
          leaveAllowed.current = false;
        },
        updateImages: (images) => {
          void update((items) =>
            items.map((item) => {
              const found = images.find((img) => img.id === item.image?.id);
              return found ? { ...item, image: found } : item;
            }),
          );
        },
      }}
    >
      {children}
      {leavePrompt && (
        <AlertDialog
          open
          onOpenChange={(open) => {
            if (!open) {
              leavePrompt.resolve(false);
              setLeavePrompt(null);
            }
          }}
        >
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>离开工作台？</AlertDialogTitle>
              <AlertDialogDescription>
                {leavePrompt.message}
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel
                onClick={() => {
                  leavePrompt.resolve(false);
                  setLeavePrompt(null);
                }}
              >
                继续留在工作台
              </AlertDialogCancel>
              <AlertDialogAction
                onClick={() => {
                  leavePrompt.resolve(true);
                  setLeavePrompt(null);
                }}
              >
                确认离开
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      )}
    </UploadContext.Provider>
  );
}

export function useUploads() {
  const value = useContext(UploadContext);
  if (!value) throw new Error('useUploads must be used inside UploadProvider');
  return value;
}
