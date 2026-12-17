// 知微 PWA / Apple 图标生成器（纯 Node，无外部工具，构建期与 Docker/CI 一致）。
// 设计：把「PNG 编码」「形状覆盖(SDF)」「图标清单」拆开；同一套渲染同时产出常规图标与
// Android 自适应所需的 maskable 图标（内容缩到安全区内、背景满铺），比原先只出 3 张更完整。
// 视觉与 public/favicon.svg 对齐（青碧渐变底 + 对话气泡 + AI 四角星），坐标基于 100×100 视图。
import { deflateSync } from 'node:zlib';
import { mkdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const OUT = join(dirname(fileURLToPath(import.meta.url)), '..', 'public');

// —— 品牌常量 ——
const GRAD_A = [0x14, 0xb8, 0xa6]; // 左上亮青碧
const GRAD_B = [0x0f, 0x5e, 0x66]; // 右下深青
const INK = [255, 255, 255];

// —— 最小 PNG 编码器（8-bit RGBA）——
const crcTable = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    table[n] = c >>> 0;
  }
  return table;
})();

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i += 1) c = crcTable[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length, 0);
  const body = Buffer.concat([Buffer.from(type, 'ascii'), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(body), 0);
  return Buffer.concat([length, body, crc]);
}

function encodePng(size, rgba) {
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(size, 0);
  ihdr.writeUInt32BE(size, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  const signature = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
  return Buffer.concat([signature, pngChunk('IHDR', ihdr), pngChunk('IDAT', deflateSync(rgba)), pngChunk('IEND', Buffer.alloc(0))]);
}

// —— 几何覆盖工具（返回 0..1 的覆盖率）——
const clamp01 = (v) => (v < 0 ? 0 : v > 1 ? 1 : v);

function segDist(px, py, ax, ay, bx, by) {
  const abx = bx - ax;
  const aby = by - ay;
  const lenSq = abx * abx + aby * aby || 1;
  const t = Math.max(0, Math.min(1, ((px - ax) * abx + (py - ay) * aby) / lenSq));
  return Math.hypot(px - (ax + abx * t), py - (ay + aby * t));
}

// 圆角矩形的有符号距离（<0 在内部）
function roundedRectSdf(px, py, x0, y0, x1, y1, r) {
  const cx = Math.max(x0 + r, Math.min(x1 - r, px));
  const cy = Math.max(y0 + r, Math.min(y1 - r, py));
  if (px >= x0 + r && px <= x1 - r) return Math.max(y0 - py, py - y1);
  if (py >= y0 + r && py <= y1 - r) return Math.max(x0 - px, px - x1);
  return Math.hypot(px - cx, py - cy) - r;
}

/** 图标几何：以 100×100 视图定义，渲染时按 scale 放大。maskable 时整体缩进安全区。 */
class ZhiweiIcon {
  constructor(size, maskable) {
    this.size = size;
    this.maskable = maskable;
    // maskable 内容缩到 80%（Android safe zone），常规图标 100%
    this.contentScale = maskable ? 0.8 : 1;
  }

  // 把 100 视图坐标映射到实际像素；maskable 时围绕中心收缩
  map(v) {
    return (this.maskable ? 50 + (v - 50) * this.contentScale : v) * (this.size / 100);
  }

  /** 圆角底 + 内容；maskable 时底满铺（无圆角裁剪，让系统自己裁）。 */
  paint() {
    const { size } = this;
    const rowLen = size * 4 + 1;
    const raw = Buffer.alloc(rowLen * size);
    const s = size / 100;
    const cornerR = 23 * s;

    // 形状锚点（100 视图 → 像素）
    const bubble = [this.map(22), this.map(22), this.map(78), this.map(64)];
    const tail = [
      [this.map(48), this.map(64)],
      [this.map(35), this.map(76)],
      [this.map(35), this.map(64)],
    ];
    const star = [this.map(50), this.map(48)];
    const stroke = 3.25 * s;

    for (let y = 0; y < size; y += 1) {
      raw[y * rowLen] = 0; // filter: none
      const py = y + 0.5;
      for (let x = 0; x < size; x += 1) {
        const px = x + 0.5;
        // 斜向渐变底
        const t = clamp01((px / size + py / size) / 2);
        const bgR = Math.round(GRAD_A[0] + (GRAD_B[0] - GRAD_A[0]) * t);
        const bgG = Math.round(GRAD_A[1] + (GRAD_B[1] - GRAD_A[1]) * t);
        const bgB = Math.round(GRAD_A[2] + (GRAD_B[2] - GRAD_A[2]) * t);

        // 内容覆盖率：气泡描边 ∪ 尾巴 ∪ 星芒
        let cov = clamp01(stroke - Math.abs(roundedRectSdf(px, py, bubble[0], bubble[1], bubble[2], bubble[3], 9 * s)) + 0.5);
        const dTail = Math.min(
          segDist(px, py, tail[0][0], tail[0][1], tail[1][0], tail[1][1]),
          segDist(px, py, tail[1][0], tail[1][1], tail[2][0], tail[2][1]),
          segDist(px, py, tail[2][0], tail[2][1], tail[0][0], tail[0][1]),
        );
        cov = Math.max(cov, clamp01(stroke - dTail + 0.5));
        const dx = px - star[0];
        const dy = py - star[1];
        const dStar = Math.hypot(dx, dy);
        if (dStar < 1) cov = 1;
        else {
          const theta = Math.atan2(dy, dx);
          const r = (1.4 + 9.2 * Math.abs(Math.cos(2 * theta)) ** 3.2) * s * this.contentScale;
          cov = Math.max(cov, clamp01(r - dStar + 0.5 * s));
        }

        // 圆角裁剪的 alpha（maskable 底满铺 → 不裁）
        let alpha = 255;
        if (!this.maskable) {
          const cx = px < cornerR ? cornerR : px > size - cornerR ? size - cornerR : px;
          const cy = py < cornerR ? cornerR : py > size - cornerR ? size - cornerR : py;
          alpha = cx === px && cy === py ? 255 : Math.round(255 * clamp01(cornerR - Math.hypot(px - cx, py - cy) + 0.5));
        }

        const o = y * rowLen + 1 + x * 4;
        raw[o] = Math.round(bgR + (INK[0] - bgR) * cov);
        raw[o + 1] = Math.round(bgG + (INK[1] - bgG) * cov);
        raw[o + 2] = Math.round(bgB + (INK[2] - bgB) * cov);
        raw[o + 3] = alpha;
      }
    }
    return encodePng(size, raw);
  }
}

// —— 图标清单（常规 + maskable）——
const ICONS = [
  ['icon-192.png', 192, false],
  ['icon-512.png', 512, false],
  ['icon-180.png', 180, false],
  ['icon-maskable-512.png', 512, true],
];

mkdirSync(OUT, { recursive: true });
for (const [name, size, maskable] of ICONS) {
  writeFileSync(join(OUT, name), new ZhiweiIcon(size, maskable).paint());
  console.log('generated', name, maskable ? '(maskable)' : '');
}
