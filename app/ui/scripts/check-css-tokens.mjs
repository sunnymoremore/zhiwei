#!/usr/bin/env node
// CSS 令牌一致性检查（P2-14）：防止在样式里继续散落裸 hex 颜色。
// 设计约定见 DESIGN.md / styles.css 顶部：颜色优先用 :root 的令牌（var(--xxx)），
// 但存量代码里有大量合理硬编码（SVG 品牌色、渐变、阴影、#fff/#000），全量重构风险高，
// 故采用「基线 + 防新增」的渐进治理：当前存量记为基线，新增裸 hex 会让 CI 失败。
//
// 扫描范围：src 下 .css / .tsx；排除：
//   - CSS 变量定义行（--x: #...）——令牌本身
//   - 整行注释与注释块内的内容（issue #125 之类不是颜色）
//   - 纯 #fff / #ffffff / #000 / #000000（黑白中性色，令牌里也没有对应项）
//   - 图形资产文件 AppIcon.tsx / assets/glyphs.tsx（品牌色是设计本身，非样式泄漏）
// 用法：node scripts/check-css-tokens.mjs [--update]（--update 重设基线）

import { readFileSync, writeFileSync, existsSync, readdirSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = dirname(dirname(fileURLToPath(import.meta.url))); // app/ui
const baselinePath = join(root, 'scripts', 'css-token-baseline.json');
const srcDir = join(root, 'src');

// 递归列出 src 下的目标文件
function listFiles(dir, out = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, entry.name);
    if (entry.isDirectory()) listFiles(p, out);
    else if (/\.(css|tsx)$/.test(entry.name)) out.push(p);
  }
  return out;
}

// 去掉 /* ... */ 块注释与 // 行注释（粗略：仅用于计数，不追求词法精确）
function stripComments(src) {
  return src.replace(/\/\*[\s\S]*?\*\//g, '').replace(/(^|[^:])\/\/.*$/gm, '$1');
}

const NEUTRAL = new Set(['#fff', '#ffffff', '#000', '#000000', '#fff8', '#ffffff88', '#0008', '#00000088']);

function countBareHex(file) {
  const raw = readFileSync(file, 'utf8');
  if (file.endsWith('AppIcon.tsx') || file.endsWith('assets/glyphs.tsx')) return 0; // 图形资产品牌色
  const src = stripComments(raw);
  let n = 0;
  for (const line of src.split('\n')) {
    const t = line.trim();
    if (/^--/.test(t)) continue; // CSS 变量定义
    for (const m of t.matchAll(/#([0-9a-fA-F]{3,8})\b/g)) {
      if (NEUTRAL.has(m[0].toLowerCase())) continue;
      n++;
    }
  }
  return n;
}

const files = listFiles(srcDir).sort();
const counts = {};
for (const f of files) {
  const rel = f.slice(root.length + 1).replace(/\\/g, '/');
  const n = countBareHex(f);
  if (n > 0) counts[rel] = n;
}
const total = Object.values(counts).reduce((a, b) => a + b, 0);

if (process.argv.includes('--update')) {
  writeFileSync(baselinePath, JSON.stringify({ total, counts }, null, 2) + '\n');
  console.log(`[css-tokens] 基线已更新：${total} 处裸 hex，${Object.keys(counts).length} 个文件`);
  process.exit(0);
}

if (!existsSync(baselinePath)) {
  console.error('[css-tokens] 缺少基线文件，请先运行 node scripts/check-css-tokens.mjs --update');
  process.exit(1);
}
const baseline = JSON.parse(readFileSync(baselinePath, 'utf8'));

const added = [];
for (const [file, n] of Object.entries(counts)) {
  const base = baseline.counts[file] ?? 0;
  if (n > base) added.push(`${file}: ${base} → ${n} (+${n - base})`);
}
for (const file of Object.keys(baseline.counts)) {
  if (!(file in counts) && baseline.counts[file] > 0) added.push(`${file}: ${baseline.counts[file]} → 0`);
}

if (added.length) {
  console.error('[css-tokens] 检测到新增裸 hex 颜色（应改用 var(--令牌)）：');
  for (const line of added) console.error('  ' + line);
  console.error('若确为合理硬编码，请确认后运行 node scripts/check-css-tokens.mjs --update 更新基线。');
  process.exit(1);
}
console.log(`[css-tokens] 通过：裸 hex ${total} 处，与基线一致（${Object.keys(counts).length} 个文件）`);
