interface PaginationProps {
  total: number;
  limit: number;
  offset: number;
  onChange: (nextOffset: number) => void;
}

export function Pagination({ total, limit, offset, onChange }: PaginationProps) {
  const safeLimit = Math.max(1, limit);
  const totalPages = Math.max(1, Math.ceil(total / safeLimit));
  const page = Math.min(totalPages, Math.floor(offset / safeLimit) + 1);
  if (total <= 0) return null;
  const start = offset + 1;
  const end = Math.min(total, offset + safeLimit);
  return (
    <>
      <div className="pager-info">
        第 <strong>{start}-{end}</strong> 条 / 共 <strong>{total}</strong> 条（{page}/{totalPages} 页）
      </div>
      <div className="pager-controls">
        <button type="button" className="btn xs" disabled={page <= 1} onClick={() => onChange(0)}>
          首页
        </button>
        <button
          type="button"
          className="btn xs"
          disabled={page <= 1}
          onClick={() => onChange(Math.max(0, offset - safeLimit))}
        >
          上一页
        </button>
        <button
          type="button"
          className="btn xs"
          disabled={page >= totalPages}
          onClick={() => onChange(offset + safeLimit)}
        >
          下一页
        </button>
        <button
          type="button"
          className="btn xs"
          disabled={page >= totalPages}
          onClick={() => onChange((totalPages - 1) * safeLimit)}
        >
          末页
        </button>
      </div>
    </>
  );
}
