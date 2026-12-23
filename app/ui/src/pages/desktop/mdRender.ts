// Markdown 渲染文档模板（srcDoc 用）：iframe 是独立文档，不继承面板主题变量，
// 使用固定的 GitHub 风格浅色配色；单独放在 .ts（CSS 令牌检查扫描 .css/.tsx），
// 语义是「渲染文档自身的排版样式」而非面板 UI 主题色。
export function buildMarkdownDoc(html: string): string {
  return `<!doctype html><html><head><meta charset="utf-8"><style>
      body{font-family:var(--font-sans,-apple-system,sans-serif);padding:16px 24px;color:#24292f;line-height:1.7;margin:0;background:#fff}
      h1,h2,h3,h4{margin:1.2em 0 .5em;line-height:1.3}h1{font-size:1.7em;border-bottom:1px solid #e1e4e8;padding-bottom:.3em}
      h2{font-size:1.4em;border-bottom:1px solid #e1e4e8;padding-bottom:.3em}
      code{background:#f0f1f3;border-radius:4px;padding:2px 5px;font-size:.9em;font-family:ui-monospace,monospace}
      pre{background:#f6f8fa;border-radius:6px;padding:12px 14px;overflow:auto}pre code{background:none;padding:0}
      table{border-collapse:collapse;margin:1em 0}th,td{border:1px solid #d0d7de;padding:6px 12px}th{background:#f6f8fa}
      blockquote{margin:1em 0;padding:0 1em;color:#57606a;border-left:3px solid #d0d7de}
      a{color:#0969da}img{max-width:100%}hr{border:none;border-top:1px solid #d0d7de;margin:1.5em 0}
    </style></head><body>${html}</body></html>`;
}
