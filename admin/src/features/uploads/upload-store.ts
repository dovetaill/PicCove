import type { UploadItem } from './upload-manager';

type StoredUpload = UploadItem & { owner: string };

let connection: Promise<IDBDatabase> | undefined;

function openDatabase(): Promise<IDBDatabase> {
  if (connection) return connection;
  const pending = new Promise<IDBDatabase>((resolve, reject) => {
    const open = indexedDB.open('piccove-uploads', 1);
    const timer = setTimeout(() => reject(new Error('打开本地上传记录超时')), 15000);
    open.onupgradeneeded = () => {
      open.result.createObjectStore('uploads', { keyPath: ['owner', 'id'] }).createIndex('owner', 'owner');
    };
    open.onerror = () => {
      clearTimeout(timer);
      reject(open.error);
    };
    open.onblocked = () => {
      clearTimeout(timer);
      reject(new Error('本地上传记录被其他页面占用'));
    };
    open.onsuccess = () => {
      clearTimeout(timer);
      const db = open.result;
      if (connection !== pending) { db.close(); return; }
      const clear = () => { if (connection === pending) connection = undefined; };
      db.onclose = clear;
      db.onversionchange = () => { clear(); db.close(); };
      resolve(db);
    };
  });
  connection = pending;
  void pending.catch(() => { if (connection === pending) connection = undefined; });
  return pending;
}

async function transaction<T>(
  mode: IDBTransactionMode,
  action: (store: IDBObjectStore) => IDBRequest<T> | void,
): Promise<T> {
  const db = await openDatabase();
  return new Promise((resolve, reject) => {
    const tx = db.transaction('uploads', mode);
    const timer = setTimeout(() => {
      try {
        tx.abort();
        reject(new Error('本地上传记录操作超时'));
      } catch {
        // Already committed. The pending completion event carries the result.
      }
    }, mode === 'readwrite' ? 15000 : 4000);
    tx.onabort = tx.onerror = () => {
      clearTimeout(timer);
      reject(tx.error || new Error('本地上传记录操作失败'));
    };
    try {
      const request = action(tx.objectStore('uploads'));
      tx.oncomplete = () => {
        clearTimeout(timer);
        resolve(request?.result as T);
      };
    } catch (error) {
      clearTimeout(timer);
      tx.abort();
      reject(error);
    }
  });
}

export function loadUploads(owner: string) {
  return transaction<StoredUpload[]>('readonly', (store) =>
    store.index('owner').getAll(owner),
  );
}

export function saveUploadsBatch(
  owner: string,
  items: Array<{ item: UploadItem; create: boolean }>,
  removedIds: string[] = [],
) {
  if (items.length === 0 && removedIds.length === 0) {
    return Promise.resolve();
  }
  return transaction('readwrite', (store) => {
    for (const id of removedIds) {
      store.delete([owner, id]);
    }
    for (const { item, create } of items) {
      if (create) {
        store.add({ ...item, owner });
      } else {
        const current = store.get([owner, item.id]);
        current.onsuccess = () => {
          if (current.result) store.put({ ...item, owner });
        };
      }
    }
  });
}

export function deleteUploads(owner: string, ids: string[]) {
  return transaction('readwrite', (store) => {
    ids.forEach((id) => store.delete([owner, id]));
  });
}
