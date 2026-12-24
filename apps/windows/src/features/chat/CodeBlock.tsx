import { memo, useMemo, useState } from 'react';
import { Check, Copy } from 'lucide-react';

export const STREAM_CARET_SENTINEL = '\uE000';

type TokenKind = 'plain' | 'kw' | 'str' | 'num' | 'fn' | 'comment' | 'type' | 'prop' | 'op';
type Token = { kind: TokenKind; text: string };

const KEYWORDS: Record<string, Set<string>> = {
  common: new Set([
    'if', 'else', 'elif', 'for', 'while', 'do', 'switch', 'case', 'default', 'break', 'continue',
    'return', 'try', 'catch', 'finally', 'throw', 'raise', 'new', 'delete', 'typeof', 'instanceof',
    'in', 'of', 'as', 'is', 'from', 'import', 'export', 'const', 'let', 'var', 'function', 'class',
    'extends', 'implements', 'interface', 'type', 'enum', 'struct', 'trait', 'impl', 'pub', 'mod',
    'use', 'fn', 'mut', 'ref', 'match', 'loop', 'async', 'await', 'yield', 'def', 'lambda', 'with',
    'pass', 'None', 'True', 'False', 'true', 'false', 'null', 'undefined', 'this', 'self', 'super',
    'void', 'static', 'final', 'public', 'private', 'protected', 'val', 'fun', 'object', 'package',
    'where', 'unsafe', 'extern', 'crate', 'move', 'dyn', 'and', 'or', 'not', 'global', 'nonlocal',
    'select', 'insert', 'update', 'create', 'table', 'index', 'join', 'left', 'right', 'inner',
    'outer', 'group', 'order', 'by', 'limit', 'offset', 'having', 'distinct', 'values', 'into',
    'set', 'drop', 'alter', 'begin', 'commit', 'rollback', 'union', 'all', 'exists', 'between',
    'go', 'defer', 'chan', 'range', 'func', 'map', 'make', 'local', 'then', 'fi', 'esac', 'done',
    'param', 'foreach', 'process', 'filter',
  ]),
  types: new Set([
    'string', 'number', 'boolean', 'any', 'unknown', 'never', 'int', 'float', 'bool', 'str', 'bytes',
    'list', 'dict', 'tuple', 'set', 'i8', 'i16', 'i32', 'i64', 'i128', 'isize', 'u8', 'u16', 'u32',
    'u64', 'u128', 'usize', 'f32', 'f64', 'char', 'String', 'Vec', 'Option', 'Result', 'Box', 'Arc',
    'Mutex', 'HashMap', 'BTreeMap', 'HashSet', 'Promise', 'Array', 'Record', 'Map', 'Set', 'Error',
    'Date', 'RegExp', 'Uint8Array', 'ReactNode', 'JSX', 'Int', 'Long', 'Double', 'Boolean', 'List',
    'Unit', 'Any', 'Throwable', 'UUID', 'INTEGER', 'TEXT', 'BLOB', 'REAL', 'VARCHAR', 'PRIMARY', 'KEY',
  ]),
};

function normalizeLang(raw?: string): string {
  if (!raw) return 'text';
  const cleaned = raw.replace(/^language-/i, '').trim().toLowerCase();
  const aliases: Record<string, string> = {
    py: 'python',
    rs: 'rust',
    js: 'javascript',
    jsx: 'jsx',
    ts: 'typescript',
    tsx: 'tsx',
    sh: 'bash',
    shell: 'bash',
    zsh: 'bash',
    ps1: 'powershell',
    pwsh: 'powershell',
    kt: 'kotlin',
    yml: 'yaml',
    md: 'markdown',
    cs: 'csharp',
    'c++': 'cpp',
  };
  return aliases[cleaned] ?? (cleaned || 'text');
}

function tokenizeLine(line: string, lang: string): Token[] {
  if (!line || lang === 'text' || lang === 'plain') {
    return [{ kind: 'plain', text: line }];
  }

  const hashComment = ['python', 'bash', 'yaml', 'toml', 'powershell', 'ruby', 'r', 'dockerfile'].includes(lang);
  const slashComment = ['rust', 'javascript', 'typescript', 'jsx', 'tsx', 'java', 'kotlin', 'go', 'c', 'cpp', 'csharp', 'css', 'scss', 'json'].includes(lang);
  const dashComment = lang === 'sql';

  const tokens: Token[] = [];
  let i = 0;
  const n = line.length;

  const push = (kind: TokenKind, text: string) => {
    if (!text) return;
    const prev = tokens[tokens.length - 1];
    if (prev && prev.kind === kind) prev.text += text;
    else tokens.push({ kind, text });
  };

  while (i < n) {
    const ch = line[i];
    const rest = line.slice(i);

    // Line comments
    if (
      (slashComment && ch === '/' && line[i + 1] === '/') ||
      (hashComment && ch === '#') ||
      (dashComment && ch === '-' && line[i + 1] === '-')
    ) {
      push('comment', rest);
      break;
    }

    // Block comment inline /* ... */
    if (slashComment && ch === '/' && line[i + 1] === '*') {
      const end = line.indexOf('*/', i + 2);
      if (end >= 0) {
        push('comment', line.slice(i, end + 2));
        i = end + 2;
        continue;
      }
      push('comment', rest);
      break;
    }

    // Strings ("...", '...', `...`)
    if (ch === '"' || ch === "'" || ch === '`') {
      // Rust lifetime like 'a
      if (lang === 'rust' && ch === "'" && /^[a-zA-Z_][a-zA-Z0-9_]*(?!')/.test(line.slice(i + 1))) {
        const m = /^'[a-zA-Z_][a-zA-Z0-9_]*/.exec(rest);
        if (m) {
          push('type', m[0]);
          i += m[0].length;
          continue;
        }
      }
      let j = i + 1;
      while (j < n) {
        if (line[j] === '\\' && j + 1 < n) {
          j += 2;
          continue;
        }
        if (line[j] === ch) {
          j += 1;
          break;
        }
        j += 1;
      }
      const lit = line.slice(i, j);
      // JSON keys vs values
      if (lang === 'json' && ch === '"') {
        const after = line.slice(j).trimStart();
        push(after.startsWith(':') ? 'prop' : 'str', lit);
      } else {
        push('str', lit);
      }
      i = j;
      continue;
    }

    // Numbers
    if (/\d/.test(ch) && (i === 0 || !/[a-zA-Z0-9_$]/.test(line[i - 1]))) {
      const m = /^(?:0x[0-9a-fA-F_]+|0b[01_]+|\d[\d_]*(?:\.[\d_]+)?(?:[eE][+-]?\d+)?[a-zA-Z]*)/.exec(rest);
      if (m) {
        push('num', m[0]);
        i += m[0].length;
        continue;
      }
    }

    // HTML/JSX tags or XML
    if ((lang === 'html' || lang === 'xml') && ch === '<') {
      const m = /^<\/?[a-zA-Z][a-zA-Z0-9:-]*/.exec(rest);
      if (m) {
        push('kw', m[0]);
        i += m[0].length;
        continue;
      }
    }

    // PowerShell / Bash variables ($foo) or Decorators (@foo)
    if ((ch === '$' || ch === '@') && /^[a-zA-Z_][a-zA-Z0-9_-]*/.test(line.slice(i + 1))) {
      const m = /^[$@][a-zA-Z_][a-zA-Z0-9_-]*/.exec(rest);
      if (m) {
        push('prop', m[0]);
        i += m[0].length;
        continue;
      }
    }

    // Identifiers / keywords / types / function calls
    if (/[a-zA-Z_]/.test(ch)) {
      const m = /^[a-zA-Z_][a-zA-Z0-9_]*/.exec(rest);
      if (m) {
        const word = m[0];
        const nextChar = line[i + word.length];
        const afterSpaces = line.slice(i + word.length).trimStart();
        const lower = word.toLowerCase();
        if (lang === 'sql' && KEYWORDS.common.has(lower)) {
          push('kw', word);
        } else if (KEYWORDS.common.has(word)) {
          push('kw', word);
        } else if (KEYWORDS.types.has(word) || (/^[A-Z][a-zA-Z0-9_]*$/.test(word) && word.length > 1 && word !== word.toUpperCase())) {
          push('type', word);
        } else if (nextChar === '(' || (lang === 'rust' && nextChar === '!')) {
          push('fn', word);
        } else if ((lang === 'yaml' || lang === 'toml' || lang === 'css') && afterSpaces.startsWith(':')) {
          push('prop', word);
        } else {
          push('plain', word);
        }
        i += word.length;
        continue;
      }
    }

    // Operators / punctuation
    if (/[=<>!+\-*/%&|^~?:]/.test(ch)) {
      push('op', ch);
      i += 1;
      continue;
    }

    push('plain', ch);
    i += 1;
  }

  return tokens;
}

export const CodeBlock = memo(function CodeBlock({
  code,
  language,
}: {
  code: string;
  language?: string;
}) {
  const [copied, setCopied] = useState(false);
  const lang = useMemo(() => normalizeLang(language), [language]);
  const hasStreamCaret = code.includes(STREAM_CARET_SENTINEL);
  const cleanCode = useMemo(() => code.replaceAll(STREAM_CARET_SENTINEL, '').replace(/\n$/, ''), [code]);
  const lines = useMemo(() => {
    const rawLines = cleanCode.split('\n');
    // Cap syntax highlighting line count for gigantic dumps so UI stays 60fps
    if (rawLines.length > 400) {
      return rawLines.map(line => [{ kind: 'plain' as TokenKind, text: line }]);
    }
    return rawLines.map(line => tokenizeLine(line, lang));
  }, [cleanCode, lang]);

  async function copyCode() {
    try {
      await navigator.clipboard.writeText(cleanCode);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 2000);
    } catch {
      // clipboard unavailable
    }
  }

  return (
    <div className="md-code-block" data-lang={lang}>
      <div className="md-code-header">
        <span className="md-code-lang">{lang}</span>
        <button
          type="button"
          className="md-code-copy"
          data-copied={copied}
          onClick={() => void copyCode()}
          aria-label={copied ? '已复制代码' : '复制代码'}
        >
          {copied ? <Check size={13} strokeWidth={2} aria-hidden="true" /> : <Copy size={13} strokeWidth={1.75} aria-hidden="true" />}
          <span>{copied ? '已复制' : '复制代码'}</span>
        </button>
      </div>
      <div className="md-code-scroll">
        <pre>
          <code>
            {lines.map((lineTokens, lineIdx) => (
              <span key={lineIdx} className="md-code-line">
                {lineTokens.length === 0 || (lineTokens.length === 1 && !lineTokens[0].text)
                  ? (lineIdx < lines.length - 1 ? '\n' : hasStreamCaret ? <span className="stream-caret chat-stream-caret" aria-hidden="true" /> : '')
                  : <>
                      {lineTokens.map((tok, tokIdx) =>
                        tok.kind === 'plain' ? (
                          tok.text
                        ) : (
                          <span key={tokIdx} className={`tok-${tok.kind}`}>
                            {tok.text}
                          </span>
                        ),
                      )}
                      {lineIdx < lines.length - 1 ? '\n' : hasStreamCaret ? <span className="stream-caret chat-stream-caret" aria-hidden="true" /> : ''}
                    </>}
              </span>
            ))}
          </code>
        </pre>
      </div>
    </div>
  );
});
