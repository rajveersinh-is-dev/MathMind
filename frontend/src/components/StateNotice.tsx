interface StateNoticeProps {
  kind: "loading" | "empty" | "error";
  message: string;
  onRetry?: () => void;
}

export function StateNotice({ kind, message, onRetry }: StateNoticeProps) {
  const role = kind === "error" ? "alert" : "status";
  const cls =
    kind === "error"
      ? "notice notice-error"
      : kind === "loading"
      ? "notice notice-loading"
      : "notice notice-empty";

  return (
    <div className={cls} role={role} aria-live="polite">
      <span>{message}</span>
      {onRetry && (
        <button type="button" className="btn btn-sm" onClick={onRetry}>
          Retry
        </button>
      )}
    </div>
  );
}
