import { useEffect, useState } from 'react';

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
  const joined = values.join(', ');
  const [draft, setDraft] = useState(joined);
  const [focused, setFocused] = useState(false);

  useEffect(() => {
    if (!focused) {
      setDraft(joined);
    }
  }, [joined, focused]);

  const commit = (raw: string) => {
    const parsed = parseList(raw, preserveEmpty);
    onCommit(parsed);
    setDraft(parsed.join(', '));
  };

  return (
    <input
      id={id}
      aria-label={ariaLabel}
      className={className}
      value={draft}
      placeholder={placeholder}
      onFocus={() => setFocused(true)}
      onChange={(e) => setDraft(e.target.value)}
      onBlur={() => {
        setFocused(false);
        commit(draft);
      }}
      onKeyDown={(e) => {
        if (e.key === 'Enter') {
          e.preventDefault();
          commit(draft);
        }
      }}
    />
  );
}
