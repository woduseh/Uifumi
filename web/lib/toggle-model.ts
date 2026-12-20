export type ToggleItem =
  | { type: 'group'; value: string }
  | { type: 'groupEnd'; groupEndLabel?: string }
  | { type: 'divider'; value: string }
  | { type: 'caption'; value: string }
  | {
      type: 'select';
      key: string;
      label: string;
      options: string[];
      hasOptionsDelimiter?: boolean;
    }
  | { type: 'text' | 'textarea'; key: string; label: string }
  | { type: 'toggle'; key: string; label: string; suffix?: 'toggle' | 'check' }
  | { type: 'raw'; line: string };

export function parseToggleLines(raw: string): ToggleItem[] {
  if (!raw) return [];
  const items: ToggleItem[] = [];
  for (const rawLine of raw.replace(/\r\n/g, '\n').split('\n')) {
    const line = rawLine.trim();
    if (!line || line.startsWith('#')) {
      items.push({ type: 'raw', line: rawLine });
      continue;
    }
    if (line === '==groupEnd') {
      items.push({ type: 'groupEnd' });
      continue;
    }
    if (line.startsWith('=')) {
      if (line.endsWith('=groupEnd')) {
        items.push({ type: 'groupEnd', groupEndLabel: line.slice(1, -'=groupEnd'.length) });
        continue;
      }
      if (line.endsWith('=group')) {
        items.push({ type: 'group', value: line.slice(1, -'=group'.length) });
        continue;
      }
      if (line.endsWith('=divider')) {
        items.push({ type: 'divider', value: line.slice(1, -'=divider'.length) });
        continue;
      }
      if (line.endsWith('=caption')) {
        items.push({ type: 'caption', value: line.slice(1, -'=caption'.length) });
        continue;
      }
    }
    const eq = line.indexOf('=');
    if (eq <= 0) {
      items.push({ type: 'raw', line: rawLine });
      continue;
    }
    const key = line.slice(0, eq);
    const rest = line.slice(eq + 1);
    if (rest.endsWith('=groupEnd')) {
      items.push({ type: 'raw', line: rawLine });
    } else if (rest.endsWith('=textarea')) {
      items.push({ type: 'textarea', key, label: rest.slice(0, -'=textarea'.length) });
    } else if (rest.endsWith('=text')) {
      items.push({ type: 'text', key, label: rest.slice(0, -'=text'.length) });
    } else if (rest.endsWith('=toggle')) {
      items.push({
        type: 'toggle',
        key,
        label: rest.slice(0, -'=toggle'.length),
        suffix: 'toggle',
      });
    } else if (rest.endsWith('=check')) {
      items.push({
        type: 'toggle',
        key,
        label: rest.slice(0, -'=check'.length),
        suffix: 'check',
      });
    } else {
      const selIdx = rest.lastIndexOf('=select');
      if (selIdx >= 0) {
        const after = rest.slice(selIdx + '=select'.length);
        const hasDelim = after.startsWith('=');
        const rawOpts = hasDelim ? after.slice(1) : '';
        const opts = rawOpts === '' ? [] : rawOpts.split(',').map((s) => s.trim());
        items.push({
          type: 'select',
          key,
          label: rest.slice(0, selIdx),
          options: opts,
          hasOptionsDelimiter: hasDelim,
        });
      } else {
        items.push({ type: 'toggle', key, label: rest });
      }
    }
  }
  return items;
}

export function serializeToggleLines(items: ToggleItem[]): string {
  return items
    .map((item) => {
      switch (item.type) {
        case 'group':
          return `=${item.value}=group`;
        case 'groupEnd':
          return item.groupEndLabel ? `=${item.groupEndLabel}=groupEnd` : '==groupEnd';
        case 'divider':
          return `=${item.value}=divider`;
        case 'caption':
          return `=${item.value}=caption`;
        case 'text':
          return `${item.key}=${item.label}=text`;
        case 'textarea':
          return `${item.key}=${item.label}=textarea`;
        case 'select':
          if (item.options.length === 0 && item.hasOptionsDelimiter === false) {
            return `${item.key}=${item.label}=select`;
          }
          return `${item.key}=${item.label}=select=${item.options.join(',')}`;
        case 'toggle':
          return item.suffix
            ? `${item.key}=${item.label}=${item.suffix}`
            : `${item.key}=${item.label}`;
        case 'raw':
          return item.line;
      }
    })
    .join('\n');
}

export function parseDefaultVars(raw: string): Record<string, string> {
  const map: Record<string, string> = {};
  for (const line of raw.replace(/\r\n/g, '\n').split('\n')) {
    const t = line.trim();
    if (!t || t.startsWith('#')) continue;
    const eq = t.indexOf('=');
    if (eq > 0) {
      map[t.slice(0, eq).trim()] = t.slice(eq + 1).trim();
    }
  }
  return map;
}
