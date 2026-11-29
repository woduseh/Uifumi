interface ResizeHandleProps {
  label: string;
  width: number;
  minWidth: number;
  maxWidth: number;
  dragging: boolean;
  onPointerDown: (e: React.PointerEvent<HTMLDivElement>) => void;
  onDoubleClick: () => void;
  onKeyDown: (e: React.KeyboardEvent<HTMLDivElement>) => void;
}

export function ResizeHandle({
  label,
  width,
  minWidth,
  maxWidth,
  dragging,
  onPointerDown,
  onDoubleClick,
  onKeyDown,
}: ResizeHandleProps) {
  return (
    <div
      role="separator"
      aria-orientation="vertical"
      aria-label={label}
      aria-valuemin={minWidth}
      aria-valuemax={maxWidth}
      aria-valuenow={width}
      tabIndex={0}
      title="드래그해 폭 조절 (더블 클릭 시 기본 폭 복원)"
      className={`resize-handle${dragging ? ' dragging' : ''}`}
      onPointerDown={onPointerDown}
      onDoubleClick={onDoubleClick}
      onKeyDown={onKeyDown}
    />
  );
}
