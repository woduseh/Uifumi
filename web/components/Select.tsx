import { Check, ChevronDown } from 'lucide-react';
import {
  type CSSProperties,
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import { createPortal } from 'react-dom';

export interface SelectOption {
  value: string;
  label: string;
}

interface SelectProps {
  id?: string;
  ariaLabel?: string;
  className?: string;
  style?: CSSProperties;
  value: string;
  options: readonly SelectOption[];
  onChange: (value: string) => void;
  disabled?: boolean;
}

interface PopoverPos {
  left: number;
  width: number;
  top?: number;
  bottom?: number;
  maxHeight: number;
}

export function Select({
  id,
  ariaLabel,
  className,
  style,
  value,
  options,
  onChange,
  disabled = false,
}: SelectProps) {
  const [open, setOpen] = useState(false);
  const [highlightIdx, setHighlightIdx] = useState(0);
  const [pos, setPos] = useState<PopoverPos | null>(null);
  const fallbackId = useId();
  const menuId = `${id || fallbackId}-menu`;
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const listRef = useRef<HTMLDivElement | null>(null);

  const selectedIndex = useMemo(
    () =>
      Math.max(
        0,
        options.findIndex((o) => o.value === value),
      ),
    [options, value],
  );
  const selectedOption = options.find((o) => o.value === value) ?? options[0];

  const computePos = useCallback(() => {
    const el = triggerRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const gap = 6;
    const margin = 12;
    const spaceBelow = window.innerHeight - rect.bottom - margin;
    const spaceAbove = rect.top - margin;
    const openUp = spaceBelow < 210 && spaceAbove > spaceBelow;
    const width = Math.max(rect.width, 160);
    const maxLeft = Math.max(margin, window.innerWidth - width - margin);
    const left = Math.min(Math.max(margin, rect.left), maxLeft);

    if (openUp) {
      setPos({
        left,
        width,
        bottom: window.innerHeight - rect.top + gap,
        maxHeight: Math.min(280, Math.max(120, spaceAbove - gap)),
      });
    } else {
      setPos({
        left,
        width,
        top: rect.bottom + gap,
        maxHeight: Math.min(280, Math.max(120, spaceBelow - gap)),
      });
    }
  }, []);

  useLayoutEffect(() => {
    if (!open) return;
    setHighlightIdx(selectedIndex);
    computePos();
  }, [open, selectedIndex, computePos]);

  useEffect(() => {
    if (!open) return;
    const onMouseDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (triggerRef.current?.contains(target) || listRef.current?.contains(target)) {
        return;
      }
      setOpen(false);
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        e.stopImmediatePropagation();
        setOpen(false);
        triggerRef.current?.focus();
      }
    };
    const onScrollOrResize = (e: Event) => {
      if (e.type === 'scroll' && listRef.current?.contains(e.target as Node)) return;
      computePos();
    };
    window.addEventListener('mousedown', onMouseDown);
    window.addEventListener('keydown', onKeyDown, true);
    window.addEventListener('resize', onScrollOrResize);
    window.addEventListener('scroll', onScrollOrResize, true);
    return () => {
      window.removeEventListener('mousedown', onMouseDown);
      window.removeEventListener('keydown', onKeyDown, true);
      window.removeEventListener('resize', onScrollOrResize);
      window.removeEventListener('scroll', onScrollOrResize, true);
    };
  }, [open, computePos]);

  const commit = (nextVal: string) => {
    onChange(nextVal);
    setOpen(false);
    triggerRef.current?.focus();
  };

  const handleTriggerKeyDown = (e: React.KeyboardEvent<HTMLButtonElement>) => {
    if (disabled || options.length === 0) return;
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      if (!open) {
        setOpen(true);
      } else {
        setHighlightIdx((i) => Math.min(i + 1, options.length - 1));
      }
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      if (!open) {
        setOpen(true);
      } else {
        setHighlightIdx((i) => Math.max(i - 1, 0));
      }
    } else if (e.key === 'Home' && open) {
      e.preventDefault();
      setHighlightIdx(0);
    } else if (e.key === 'End' && open) {
      e.preventDefault();
      setHighlightIdx(options.length - 1);
    } else if ((e.key === 'Enter' || e.key === ' ') && open) {
      e.preventDefault();
      const chosen = options[highlightIdx];
      if (chosen) commit(chosen.value);
    } else if (e.key === 'Tab' && open) {
      setOpen(false);
    }
  };

  return (
    <>
      <button
        ref={triggerRef}
        id={id}
        type="button"
        aria-label={ariaLabel}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? menuId : undefined}
        disabled={disabled}
        className={`custom-select${open ? ' open' : ''}${className ? ` ${className}` : ''}`}
        style={style}
        onClick={() => setOpen((v) => !v)}
        onKeyDown={handleTriggerKeyDown}
      >
        <span className="custom-select-label">{selectedOption?.label ?? value}</span>
        <ChevronDown size={15} className="custom-select-chevron" aria-hidden="true" />
      </button>

      {open &&
        pos &&
        createPortal(
          <div
            ref={listRef}
            id={menuId}
            role="menu"
            className="select-popover"
            style={{
              left: pos.left,
              width: pos.width,
              top: pos.top,
              bottom: pos.bottom,
              maxHeight: pos.maxHeight,
            }}
          >
            {options.map((opt, idx) => {
              const isSelected = opt.value === value;
              const isHighlighted = idx === highlightIdx;
              return (
                <button
                  key={`${opt.value}-${idx}`}
                  type="button"
                  role="menuitemradio"
                  aria-checked={isSelected}
                  className={`select-option${isSelected ? ' selected' : ''}${isHighlighted ? ' highlighted' : ''}`}
                  onMouseEnter={() => setHighlightIdx(idx)}
                  onClick={() => commit(opt.value)}
                >
                  <span className="select-option-label">{opt.label}</span>
                  {isSelected && <Check size={14} className="select-option-check" />}
                </button>
              );
            })}
          </div>,
          document.body,
        )}
    </>
  );
}
