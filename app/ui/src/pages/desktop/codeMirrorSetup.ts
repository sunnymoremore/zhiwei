// CodeMirror 6 懒加载装配：仅当进入在线编辑态时由 CodeEditor.tsx 动态 import，
// 主包零增重。内置行号、括号匹配、查找替换、历史撤销、Tab 缩进、Mod+S 保存与按扩展名语法高亮。
import { EditorState, type Extension } from '@codemirror/state';
import { EditorView, drawSelection, highlightActiveLine, highlightActiveLineGutter, keymap, lineNumbers } from '@codemirror/view';
import { defaultKeymap, history, historyKeymap, indentWithTab } from '@codemirror/commands';
import { highlightSelectionMatches, searchKeymap } from '@codemirror/search';
import { StreamLanguage, bracketMatching, defaultHighlightStyle, indentOnInput, syntaxHighlighting } from '@codemirror/language';
import { javascript } from '@codemirror/lang-javascript';
import { json } from '@codemirror/lang-json';
import { markdown } from '@codemirror/lang-markdown';
import { html } from '@codemirror/lang-html';
import { css } from '@codemirror/lang-css';
import { python } from '@codemirror/lang-python';
import { sql } from '@codemirror/lang-sql';
import * as shellMode from '@codemirror/legacy-modes/mode/shell';
import * as yamlMode from '@codemirror/legacy-modes/mode/yaml';
import * as xmlMode from '@codemirror/legacy-modes/mode/xml';
import * as propertiesMode from '@codemirror/legacy-modes/mode/properties';
import * as tomlMode from '@codemirror/legacy-modes/mode/toml';
import * as clikeMode from '@codemirror/legacy-modes/mode/clike';

export function languageFor(name: string): Extension {
  const ext = name.split('.').pop()?.toLowerCase() || '';
  switch (ext) {
    case 'js':
    case 'mjs':
    case 'jsx':
      return javascript({ jsx: true });
    case 'ts':
    case 'tsx':
      return javascript({ typescript: true, jsx: true });
    case 'json':
      return json();
    case 'md':
      return markdown();
    case 'html':
    case 'htm':
      return html();
    case 'css':
      return css();
    case 'py':
      return python();
    case 'sql':
      return sql();
    case 'sh':
    case 'bat':
      return StreamLanguage.define(shellMode.shell);
    case 'yaml':
    case 'yml':
      return StreamLanguage.define(yamlMode.yaml);
    case 'xml':
    case 'svg':
      return StreamLanguage.define(xmlMode.xml);
    case 'ini':
    case 'conf':
    case 'properties':
    case 'env':
      return StreamLanguage.define(propertiesMode.properties);
    case 'toml':
      return StreamLanguage.define(tomlMode.toml);
    case 'c':
    case 'cpp':
    case 'h':
    case 'java':
    case 'go':
    case 'rs':
      return StreamLanguage.define(clikeMode.clike({ name: 'clike' }));
    default:
      return [];
  }
}

// 主题完全使用面板既有语义 CSS 变量，亮/暗双主题自动适配。
const panelTheme = EditorView.theme(
  {
    '&': { height: '100%', fontSize: '13px', backgroundColor: 'var(--surface)', color: 'var(--text)' },
    '.cm-scroller': {
      fontFamily: 'ui-monospace, SFMono-Regular, Menlo, Consolas, monospace',
      lineHeight: '1.6',
      overflow: 'auto',
    },
    '.cm-content': { padding: '10px 12px', caretColor: 'var(--accent)' },
    '.cm-gutters': {
      backgroundColor: 'var(--base)',
      color: 'var(--muted)',
      borderRight: '1px solid var(--separator)',
    },
    '.cm-activeLine': { backgroundColor: 'rgba(var(--green-rgb) / 0.06)' },
    '.cm-activeLineGutter': { backgroundColor: 'rgba(var(--green-rgb) / 0.06)' },
    '.cm-selectionBackground, &.cm-focused .cm-selectionBackground': {
      backgroundColor: 'rgba(var(--green-rgb) / 0.2)',
    },
    '.cm-cursor': { borderLeftColor: 'var(--accent)' },
    '&.cm-focused': { outline: 'none' },
  },
  { dark: false },
);

export function mountCodeEditor(
  host: HTMLElement,
  initial: string,
  name: string,
  onChange: (value: string) => void,
  onSave: () => void,
): EditorView {
  const state = EditorState.create({
    doc: initial,
    extensions: [
      lineNumbers(),
      highlightActiveLineGutter(),
      highlightActiveLine(),
      drawSelection(),
      history(),
      indentOnInput(),
      bracketMatching(),
      highlightSelectionMatches(),
      syntaxHighlighting(defaultHighlightStyle, { fallback: true }),
      languageFor(name),
      panelTheme,
      keymap.of([
        {
          key: 'Mod-s',
          run: () => {
            onSave();
            return true;
          },
        },
        indentWithTab,
        ...defaultKeymap,
        ...historyKeymap,
        ...searchKeymap,
      ]),
      EditorView.updateListener.of((u) => {
        if (u.docChanged) onChange(u.state.doc.toString());
      }),
    ],
  });
  return new EditorView({ state, parent: host });
}
