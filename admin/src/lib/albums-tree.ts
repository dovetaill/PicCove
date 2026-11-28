import type { Album } from './api';

export type AlbumTreeOption = {
  album: Album;
  depth: number;
  pathLabel: string;
};

export function buildAlbumMap(albums: Album[] = []): Map<string, Album> {
  const map = new Map<string, Album>();
  for (const album of albums) {
    map.set(album.id, album);
  }
  return map;
}

export function getAlbumBreadcrumbs(
  albums: Album[] = [],
  albumId: string | null | undefined,
): Album[] {
  if (!albumId) return [];
  const map = buildAlbumMap(albums);
  const trail: Album[] = [];
  const seen = new Set<string>();
  let curr = map.get(albumId);
  while (curr && !seen.has(curr.id)) {
    seen.add(curr.id);
    trail.unshift(curr);
    curr = curr.parent_id ? map.get(curr.parent_id) : undefined;
  }
  return trail;
}

export function getAlbumPathLabel(
  albums: Album[] = [],
  albumId: string | null | undefined,
): string {
  const trail = getAlbumBreadcrumbs(albums, albumId);
  return trail.map((a) => a.name).join(' / ');
}

export function getAlbumChildren(
  albums: Album[] = [],
  parentId: string | null,
): Album[] {
  const map = buildAlbumMap(albums);
  return albums
    .filter((a) => {
      const normalizedParent =
        a.parent_id && map.has(a.parent_id) ? a.parent_id : null;
      return normalizedParent === parentId;
    })
    .sort((a, b) => a.name.localeCompare(b.name, 'zh-CN'));
}

export function buildAlbumTreeOptions(
  albums: Album[] = [],
  excludeSubtreeOf?: string,
  maxAllowedDepth = 5,
): AlbumTreeOption[] {
  const result: AlbumTreeOption[] = [];
  const visited = new Set<string>();

  function walk(parentId: string | null, depth: number, prefix: string) {
    if (depth > maxAllowedDepth) return;
    const children = getAlbumChildren(albums, parentId);
    for (const child of children) {
      if (visited.has(child.id) || child.id === excludeSubtreeOf) continue;
      visited.add(child.id);
      const pathLabel = prefix ? `${prefix} / ${child.name}` : child.name;
      result.push({ album: child, depth, pathLabel });
      walk(child.id, depth + 1, pathLabel);
    }
  }

  walk(null, 1, '');
  return result;
}

export function getMaxSubtreeDepth(
  albums: Album[] = [],
  albumId: string,
): number {
  const seen = new Set<string>([albumId]);
  function depthOf(id: string): number {
    let maxChild = 0;
    for (const item of albums) {
      if (item.parent_id === id && !seen.has(item.id)) {
        seen.add(item.id);
        maxChild = Math.max(maxChild, depthOf(item.id));
      }
    }
    return 1 + maxChild;
  }
  return depthOf(albumId);
}
