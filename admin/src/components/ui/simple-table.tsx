import type { ReactNode } from 'react';
import { Button } from './button';
import { Skeleton } from './skeleton';

export type TableColumn<T> = {
  id: string;
  header: ReactNode;
  cell: (item: T) => ReactNode;
  size?: number;
};

export function SimpleTable<T>({
  columns, items, rowKey, loading, emptyMessage,
}: {
  columns: TableColumn<T>[];
  items: T[];
  rowKey: (item: T) => string;
  loading: boolean;
  emptyMessage: string;
}) {
  return (
    <div className="overflow-x-auto">
      <table className="w-full text-start text-sm" aria-busy={loading}>
        <thead className="border-y bg-muted/40 text-muted-foreground">
          <tr>
            {columns.map((column) => (
              <th key={column.id} scope="col" style={{ width: column.size }} className="px-4 py-2.5 text-start font-medium">{column.header}</th>
            ))}
          </tr>
        </thead>
        <tbody className="divide-y divide-border">
          {loading ? Array.from({ length: 4 }, (_, i) => (
            <tr key={i} aria-hidden="true">
              {columns.map((col) => <td key={col.id} className="px-4 py-4"><Skeleton className="h-4 w-full" /></td>)}
            </tr>
          )) : items.length ? items.map((item) => (
            <tr key={rowKey(item)}>
              {columns.map((col) => <td key={col.id} className="px-4 py-3">{col.cell(item)}</td>)}
            </tr>
          )) : (
            <tr><td colSpan={columns.length} className="py-12 text-center text-muted-foreground">{emptyMessage}</td></tr>
          )}
        </tbody>
      </table>
    </div>
  );
}

export function TablePagination({
  page, total, onPageChange,
}: {
  page: number;
  total: number;
  onPageChange: (page: number) => void;
}) {
  const pages = Math.max(1, Math.ceil(total / 48));
  const first = Math.floor((page - 1) / 5) * 5 + 1;
  return (
    <nav aria-label="列表分页" className="flex w-full flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
      <span>显示 {total ? (page - 1) * 48 + 1 : 0} - {Math.min(page * 48, total)} 条，共 {total} 条</span>
      {pages > 1 && <div className="flex items-center gap-1">
        <Button size="sm" variant="ghost" disabled={page === 1} onClick={() => onPageChange(page - 1)}>上一页</Button>
        {Array.from({ length: Math.min(5, pages - first + 1) }, (_, i) => first + i).map((n) => (
          <Button key={n} size="sm" variant={n === page ? 'secondary' : 'ghost'} aria-current={n === page ? 'page' : undefined} onClick={() => onPageChange(n)}>{n}</Button>
        ))}
        <Button size="sm" variant="ghost" disabled={page === pages} onClick={() => onPageChange(page + 1)}>下一页</Button>
      </div>}
    </nav>
  );
}
