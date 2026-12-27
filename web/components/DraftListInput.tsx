import { useState } from 'react';
import { deepEq } from '../lib/doc-diff';

interface DraftListInputProps {
  id?: string;
  ariaLabel?: string;
  className?: string;
  values: string[];
  placeholder?: string;
  preserveEmpty?: boolean;
  onCommit: (next: string[]) => void;
}

function parseList(raw: string, preserveEmpty: boolean): string[] {
  if (preserveEmpty) {
    if (raw.trim() === '') return [];
    return raw.split(',').map((s) => s.trim());
  }
  return raw
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean);
}

export function DraftListInput({
  id,
  ariaLabel,
  className = 'text-input',
  values,
  placeholder,
  preserveEmpty = false,
  onCommit,
}: DraftListInputProps) {
  const [draft, setDraft] = useState<{ raw: string; parsed: string[] } | null>(null);

  return (
    <input
      id={id}
      aria-label={ariaLabel}
      className={className}
      value={draft && deepEq(draft.parsed, values) ? draft.raw : values.join(', ')}
      placeholder={placeholder}
      onChange={(e) => {
        const raw = e.target.value;
        const parsed = parseList(raw, preserveEmpty);
        setDraft({ raw, parsed });
        if (!deepEq(parsed, values)) onCommit(parsed);
      }}
      onBlur={() => setDraft(null)}
      onKeyDown={(e) => {
        if (e.key === 'Enter' && !e.nativeEvent.isComposing) {
          e.preventDefault();
          setDraft(null);
        }
      }}
    />
  );
}
