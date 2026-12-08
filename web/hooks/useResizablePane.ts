import { useCallback, useEffect, useRef, useState } from 'react';

interface UseResizablePaneOptions {
  storageKey: string;
  defaultWidth: number;
  minWidth: number;
  maxWidth: number;
  direction: 'right' | 'left';
}

function readStoredWidth(key: string, fallback: number, min: number, max: number): number {
  try {
    const raw = localStorage.getItem(key);
    if (!raw) return fallback;
    const n = Number(raw);
    if (!Number.isFinite(n)) return fallback;
    return Math.min(max, Math.max(min, Math.round(n)));
  } catch {
    return fallback;
  }
}

export function useResizablePane({
  storageKey,
  defaultWidth,
  minWidth,
  maxWidth,
  direction,
}: UseResizablePaneOptions) {
  const [width, setWidth] = useState<number>(() =>
    readStoredWidth(storageKey, defaultWidth, minWidth, maxWidth),
  );
  const [dragging, setDragging] = useState(false);
  const widthRef = useRef(width);
  const cleanupDragRef = useRef<(() => void) | null>(null);
  widthRef.current = width;

  const persist = useCallback(
    (val: number) => {
      try {
        localStorage.setItem(storageKey, String(Math.round(val)));
      } catch {
        // ignore storage errors
      }
    },
    [storageKey],
  );

  const clamp = useCallback(
    (val: number) => {
      const viewportCap =
        typeof window !== 'undefined'
          ? Math.max(minWidth, Math.floor(window.innerWidth * 0.42))
          : maxWidth;
      const effectiveMax = Math.min(maxWidth, viewportCap);
      return Math.min(effectiveMax, Math.max(minWidth, Math.round(val)));
    },
    [minWidth, maxWidth],
  );

  const onPointerDown = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) => {
      if (e.button !== 0) return;
      e.preventDefault();
      if (e.detail >= 2) {
        const next = clamp(defaultWidth);
        widthRef.current = next;
        setWidth(next);
        persist(next);
        return;
      }
      cleanupDragRef.current?.();
      const target = e.currentTarget;
      target.setPointerCapture?.(e.pointerId);
      const startX = e.clientX;
      const startWidth = widthRef.current;
      setDragging(true);
      document.body.classList.add('resizing-pane');

      const onMove = (ev: PointerEvent) => {
        const delta = direction === 'right' ? ev.clientX - startX : startX - ev.clientX;
        const next = clamp(startWidth + delta);
        widthRef.current = next;
        setWidth(next);
      };

      const finish = () => {
        cleanupDragRef.current = null;
        setDragging(false);
        document.body.classList.remove('resizing-pane');
        persist(widthRef.current);
        window.removeEventListener('pointermove', onMove);
        window.removeEventListener('pointerup', finish);
        window.removeEventListener('pointercancel', finish);
      };

      cleanupDragRef.current = finish;
      window.addEventListener('pointermove', onMove);
      window.addEventListener('pointerup', finish);
      window.addEventListener('pointercancel', finish);
    },
    [clamp, defaultWidth, direction, persist],
  );

  const onDoubleClick = useCallback(() => {
    const next = clamp(defaultWidth);
    widthRef.current = next;
    setWidth(next);
    persist(next);
  }, [clamp, defaultWidth, persist]);

  const onKeyDown = useCallback(
    (e: React.KeyboardEvent<HTMLDivElement>) => {
      const step = e.shiftKey ? 32 : 16;
      if (e.key === 'ArrowLeft') {
        e.preventDefault();
        const next = clamp(widthRef.current + (direction === 'right' ? -step : step));
        setWidth(next);
        persist(next);
      } else if (e.key === 'ArrowRight') {
        e.preventDefault();
        const next = clamp(widthRef.current + (direction === 'right' ? step : -step));
        setWidth(next);
        persist(next);
      } else if (e.key === 'Home') {
        e.preventDefault();
        const next = clamp(defaultWidth);
        setWidth(next);
        persist(next);
      }
    },
    [clamp, defaultWidth, direction, persist],
  );

  useEffect(() => {
    const onResize = () => {
      const clamped = clamp(widthRef.current);
      if (clamped !== widthRef.current) {
        widthRef.current = clamped;
        setWidth(clamped);
      }
    };
    window.addEventListener('resize', onResize);
    return () => {
      window.removeEventListener('resize', onResize);
      cleanupDragRef.current?.();
      document.body.classList.remove('resizing-pane');
    };
  }, [clamp]);

  return {
    width,
    dragging,
    handleProps: {
      onPointerDown,
      onDoubleClick,
      onKeyDown,
      width,
      minWidth,
      maxWidth,
      dragging,
    },
  };
}
