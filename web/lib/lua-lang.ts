import { StreamLanguage, type StringStream } from '@codemirror/language';

const LUA_KEYWORDS = new Set([
  'and',
  'break',
  'do',
  'else',
  'elseif',
  'end',
  'for',
  'function',
  'goto',
  'if',
  'in',
  'local',
  'not',
  'or',
  'repeat',
  'return',
  'then',
  'until',
  'while',
]);

const LUA_BOOLEANS = new Set(['true', 'false']);
const LUA_ATOMS = new Set(['nil']);
const LUA_BUILTINS = new Set([
  'assert',
  'coroutine',
  'error',
  'ipairs',
  'load',
  'next',
  'os',
  'pairs',
  'pcall',
  'print',
  'rawequal',
  'rawget',
  'rawlen',
  'rawset',
  'require',
  'select',
  'tonumber',
  'tostring',
  'type',
  'xpcall',
  'math',
  'string',
  'table',
  'utf8',
  'json',
  'async',
  'cbs',
  'hash',
  'getTokens',
  'sleep',
  'log',
  'logMain',
  'getChatVar',
  'setChatVar',
  'setChatVarChanged',
  'getGlobalVar',
  'getState',
  'setState',
  'setStateChanged',
  'getChat',
  'getChatData',
  'getChatRole',
  'getChatLength',
  'getFullChat',
  'getRecentChats',
  'getChatMain',
  'getFullChatMain',
  'getRecentChatsMain',
  'getUserLastMessage',
  'getCharacterLastMessage',
  'getCharacterFirstMessage',
  'setChat',
  'setChatRole',
  'addChat',
  'insertChat',
  'removeChat',
  'cutChat',
  'setFullChat',
  'setFullChatMain',
  'getName',
  'getDescription',
  'getBackgroundEmbedding',
  'getPersonaName',
  'getPersonaDescription',
  'getAuthorsNote',
  'getLoreBooks',
  'loadLoreBooks',
  'upsertLocalLoreBook',
  'getCharacterImage',
  'getPersonaImage',
  'alertNormal',
  'alertError',
  'alertInput',
  'alertSelect',
  'alertConfirm',
  'LLM',
  'axLLM',
  'simpleLLM',
  'stopChat',
  'reloadDisplay',
  'reloadChat',
  'listenEdit',
  'onStart',
  'onOutput',
  'onInput',
  'onButtonClick',
  'onFormSubmit',
]);

interface LuaState {
  longBracket: number | null;
  longKind: 'comment' | 'string' | null;
}

function matchLongBracketOpen(stream: StringStream): number | null {
  const match = stream.match(/^\[(=*)\[/);
  if (!match || !Array.isArray(match)) return null;
  return match[1]?.length ?? 0;
}

function readUntilLongClose(stream: StringStream, level: number): boolean {
  const closing = `]${'='.repeat(level)}]`;
  while (!stream.eol()) {
    if (stream.match(closing)) return true;
    stream.next();
  }
  return false;
}

export const luaLanguage = StreamLanguage.define<LuaState>({
  name: 'lua',
  startState: () => ({ longBracket: null, longKind: null }),
  token(stream, state) {
    if (state.longBracket !== null && state.longKind) {
      const kind = state.longKind;
      if (readUntilLongClose(stream, state.longBracket)) {
        state.longBracket = null;
        state.longKind = null;
      }
      return kind;
    }

    if (stream.eatSpace()) return null;

    if (stream.match('--')) {
      const level = matchLongBracketOpen(stream);
      if (level !== null) {
        if (!readUntilLongClose(stream, level)) {
          state.longBracket = level;
          state.longKind = 'comment';
        }
        return 'comment';
      }
      stream.skipToEnd();
      return 'comment';
    }

    if (stream.peek() === '[') {
      const level = matchLongBracketOpen(stream);
      if (level !== null) {
        if (!readUntilLongClose(stream, level)) {
          state.longBracket = level;
          state.longKind = 'string';
        }
        return 'string';
      }
    }

    const ch = stream.peek();
    if (ch === '"' || ch === "'") {
      stream.next();
      let escaped = false;
      while (!stream.eol()) {
        const next = stream.next();
        if (escaped) {
          escaped = false;
        } else if (next === '\\') {
          escaped = true;
        } else if (next === ch) {
          break;
        }
      }
      return 'string';
    }

    if (stream.match(/^0[xX][0-9a-fA-F]+(?:\.[0-9a-fA-F]*)?(?:[pP][+-]?[0-9]+)?/)) {
      return 'number';
    }
    if (stream.match(/^(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?/)) {
      return 'number';
    }

    if (stream.match(/^[A-Za-z_][A-Za-z0-9_]*/)) {
      const word = stream.current();
      if (LUA_KEYWORDS.has(word)) return 'keyword';
      if (LUA_BOOLEANS.has(word)) return 'bool';
      if (LUA_ATOMS.has(word)) return 'atom';
      if (LUA_BUILTINS.has(word)) return 'variableName.special';
      return 'variableName';
    }

    if (stream.match(/^(?:\.\.\.|\.\.|==|~=|<=|>=|<<|>>|\/\/|::|[+\-*/%^#&~|<>=])/)) {
      return 'operator';
    }

    if (stream.match(/^[()[\]{},.;:]/)) {
      return 'punctuation';
    }

    stream.next();
    return null;
  },
  languageData: {
    commentTokens: { line: '--' },
  },
});
