#!/usr/bin/env node
// Build-time patch for the bundled KasmVNC 1.5.x web client (Node 版，替代旧 perl 实现）。
// 作用对象：镜像里 Vite 压缩产物 assets/ui-*.js（见 Dockerfile）。四条补丁：
//   1. enable_ime 默认 false→true：中文用宿主输入法，只把成字转发进容器，容器内无需输入法。
//   2. _handleCompositionUpdate 在输入法组合期间早退：上游每 compositionupdate 就发拼音再退格，
//      而面板在 compositionend 后经 xclip/xdotool 转发成字，二者会重复插入且大串超 keysym 上限。
//   3. _handleInput 对 composition 事件早退：Safari 会在 composing 标志外补发 insertFromComposition。
//   4. clipboardData.getType() 加 .catch(()=>null)：个别条目 getType 抛错会触发 KasmVNC 全局致命遮罩。
// 压缩后的局部标识符每次构建都可能变，故只匹配稳定的方法/属性名，并复用从原文捕获到的形参名。
// 每条补丁必须恰好命中一次——上游若改结构就让构建失败，而不是悄悄丢补丁。
//
// 与旧 perl 实现逐字节等价（用逆向还原的真实包验证过 node==perl==线上文件）。ZW_WWW_DIR 可指向解包目录在宿主 dry-run。
import { readFileSync, writeFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';

const WWW = process.env.ZW_WWW_DIR || '/usr/share/kasmvnc/www';
const assetsDir = join(WWW, 'assets');

const bundles = readdirSync(assetsDir).filter((n) => /^ui-.*\.js$/.test(n));
if (bundles.length !== 1) {
  console.error(`FATAL: 需要恰好一个 ${assetsDir}/ui-*.js，找到 ${bundles.length} 个`);
  process.exit(1);
}
const bundle = join(assetsDir, bundles[0]);

// 幂等：已打过补丁（含 ZW-IME 标记）则跳过。
let content = readFileSync(bundle, 'utf8');
if (content.includes('ZW-IME')) {
  console.log(`webview-tune: ${bundle} 已补丁，跳过`);
  process.exit(0);
}

// 每条补丁：命名 + 正则 + 替换串（$1/$2 复用捕获的形参名）。命中数必须为 1。
const PATCHES = [
  { name: 'enable_ime', re: /initSetting\("enable_ime",!1\)/g, to: 'initSetting("enable_ime",!0)' },
  {
    name: 'compositionupdate',
    re: /(_handleCompositionUpdate\((\w+)\)\{)/g,
    to: '$1if(this._enableIME){/*ZW-IME*/this._lastKeyboardInput=$2.data;this._imeStarted=!1;return}',
  },
  {
    name: 'input',
    re: /(_handleInput\((\w+)\)\{)/g,
    to: '$1if(this._enableIME&&($2.isComposing||/Composition/.test($2.inputType||""))){/*ZW-IME*/return}',
  },
  { name: 'clipboard_getType', re: /(await \w+\[\w+\]\.getType\(\w+\))/g, to: '$1.catch(()=>null)/*ZW-CLIP*/' },
];

const bad = [];
for (const p of PATCHES) {
  const hits = (content.match(p.re) || []).length;
  console.error(`  patch ${p.name.padEnd(20)} => ${hits}`);
  if (hits !== 1) bad.push(p.name);
  content = content.replace(p.re, p.to);
}
if (bad.length) {
  console.error(`FATAL: 以下补丁命中数不为 1: ${bad.join(' ')}`);
  process.exit(1);
}
writeFileSync(bundle, content);
console.log(`webview-tune: patched ${bundle}`);
