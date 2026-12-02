import { useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import {
  api,
  errorMessage,
  STORAGE_CATEGORIES,
  useMe,
  useSettings,
  useStorageLocations,
  type SelectableStorage,
} from '@/lib/api';
import { Label } from '@/components/ui/label';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';

export function StorageSelect({
  value,
  onChange,
  upload = false,
  multipleOnly = false,
}: {
  value?: string;
  onChange: (id?: string) => void;
  upload?: boolean;
  multipleOnly?: boolean;
}) {
  const me = useMe();
  const settings = useSettings();
  const locations = useQuery({
    queryKey: ['storage-locations', 'selectable', me.data?.user.id],
    queryFn: () =>
      api<{ items: SelectableStorage[] }>('/storage-locations/selectable'),
    enabled:
      !!me.data &&
      settings.isSuccess &&
      settings.data?.max_image_bytes !== undefined,
    retry: false,
  });
  if (settings.isError)
    return (
      <p role="alert" className="text-xs text-destructive">
        {errorMessage(settings.error)}
      </p>
    );
  if (locations.isError)
    return (
      <p role="alert" className="text-xs text-destructive">
        {errorMessage(locations.error)}
      </p>
    );
  const items = locations.data?.items;
  if (!items || (!value && items.length < (multipleOnly ? 2 : 1))) return null;
  const label = upload ? '存储位置' : '默认存储位置';
  return (
    <div className="min-w-0 max-w-full space-y-1">
      <Label>{label}</Label>
      <Select
        value={value || 'default'}
        onValueChange={(v) => onChange(v === 'default' ? undefined : v)}
      >
        <SelectTrigger className="w-full max-w-72" aria-label={label}>
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          <SelectItem value="default">
            {upload ? '跟随相册/系统默认' : '跟随系统默认'}
          </SelectItem>
          {value && !items.some((loc) => loc.id === value) && (
            <SelectItem value={value} disabled>
              原存储位置（已不可选）
            </SelectItem>
          )}
          {items.map((loc) => (
            <SelectItem value={loc.id} key={loc.id}>
              {loc.name} · {STORAGE_CATEGORIES[loc.category]}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
    </div>
  );
}

export function AdminStorageFilter({
  value,
  onChange,
}: {
  value: string;
  onChange: (id: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const locations = useStorageLocations(open || !!value);
  return (
    <>
      <Select
        open={open}
        onOpenChange={setOpen}
        value={value || 'all'}
        onValueChange={(v) => onChange(v === 'all' ? '' : v)}
      >
        <SelectTrigger size="sm" className="max-w-48" aria-label="筛选存储位置">
          <SelectValue placeholder="全部存储位置" />
        </SelectTrigger>
        <SelectContent>
          <SelectItem value="all">全部存储位置</SelectItem>
          {locations.data?.items.map((loc) => (
            <SelectItem value={loc.id} key={loc.id}>
              {loc.name || loc.path}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
      {locations.isError && (
        <span role="alert" className="text-xs text-destructive">
          {errorMessage(locations.error)}
        </span>
      )}
    </>
  );
}
