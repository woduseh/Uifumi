import { describe, expect, it } from 'vitest';
import { parseDefaultVars, parseToggleLines, serializeToggleLines } from '../toggle-model';

describe('toggle-model', () => {
  it('roundtrips groups, dividers, captions, select, text, textarea, toggle, and raw comments', () => {
    const raw = [
      '# header comment',
      '=일반 설정=group',
      'mode=출력 모드=select=RP,소설,요약',
      'empty_sel=빈 선택=select',
      'empty_sel_eq=빈 구분=select=',
      'cot=추론 활성화',
      'flag_tog=토글 명시=toggle',
      'flag_chk=체크박스=check',
      'style=문체=text',
      'extra=추가 지침=textarea',
      '=세부=divider',
      '=안내 문구=caption',
      '=그룹종료=groupEnd',
      '==groupEnd',
      'unstructured raw line',
    ].join('\n');

    const parsed = parseToggleLines(raw);
    expect(parsed.map((item) => item.type)).toEqual([
      'raw',
      'group',
      'select',
      'select',
      'select',
      'toggle',
      'toggle',
      'toggle',
      'text',
      'textarea',
      'divider',
      'caption',
      'groupEnd',
      'groupEnd',
      'raw',
    ]);

    const modeItem = parsed[2];
    expect(modeItem.type === 'select' && modeItem.options).toEqual(['RP', '소설', '요약']);
    const flagTog = parsed[6];
    expect(flagTog.type === 'toggle' && flagTog.label).toBe('토글 명시');
    const flagChk = parsed[7];
    expect(flagChk.type === 'toggle' && flagChk.label).toBe('체크박스');
    expect(serializeToggleLines(parsed)).toBe(raw);
  });

  it('parses default variables ignoring comments and blanks while preserving = in values', () => {
    const vars = parseDefaultVars('# comment\n\nhp = 100\nexpr=a=b\nmalformed\n');
    expect(vars).toEqual({ hp: '100', expr: 'a=b' });
  });
});
