// Graphic asset layer: every panel linear icon and app glyph is registered here.
// Structure: shape data (this file) is separated from the render shell (LineGlyph / icons.tsx) —
// component files keep only semantic-name-to-shape mappings, so stroke, size and accessibility can be tuned in one place instead of editing JSX everywhere.
// Convention: linear icons use a 24 grid with a 2px stroke; app glyphs use a 48 grid placed on a brand-colored rounded block.
import type { ReactNode } from 'react';

export type IconProps = { size?: number; className?: string };

const p = (d: string) => <path d={d} />;
const rect = (x: number, y: number, w: number, h: number, r: number) => <rect x={x} y={y} width={w} height={h} rx={r} />;
const dot = (cx: number, cy: number, r: number) => <circle cx={cx} cy={cy} r={r} />;

/** Linear icons: semantic name -> 24x24 shape. Ordered by semantic grouping for easy lookup. */
export const LINE_SHAPES: Record<string, ReactNode> = {
  plus: p('M5 12h14M12 5v14'),
  chevronRight: p('M9 6l6 6-6 6'),
  chevronDown: p('M6 9l6 6 6-6'),
  check: p('M20 6 9 17l-5-5'),
  close: p('M18 6 6 18M6 6l12 12'),
  alert: (
    <>
      {p('M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z')}
      {p('M12 9v4M12 17h.01')}
    </>
  ),
  shield: (
    <>
      {p('M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z')}
      {p('M12 8v4M12 16h.01')}
    </>
  ),
  monitor: (
    <>
      {rect(2, 3, 20, 14, 2)}
      {p('M8 21h8M12 17v4')}
    </>
  ),
  users: (
    <>
      {p('M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2')}
      {dot(9, 7, 4)}
      {p('M22 21v-2a4 4 0 0 0-3-3.87M16 3.13a4 4 0 0 1 0 7.75')}
    </>
  ),
  external: p('M15 3h6v6M10 14 21 3M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6'),
  folder: p('M3 7a2 2 0 0 1 2-2h3.5l2 2H19a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z'),
  keyboard: (
    <>
      {rect(2, 5, 20, 14, 2)}
      {p('M6 9h.01M10 9h.01M14 9h.01M18 9h.01M8 13h.01M12 13h.01M16 13h.01M7 16h10')}
    </>
  ),
  clipboard: (
    <>
      {rect(8, 2, 8, 4, 1)}
      {p('M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2')}
    </>
  ),
  volume: (
    <>
      {p('M11 5 6 9H2v6h4l5 4z')}
      {p('M15.5 8.5a5 5 0 0 1 0 7M19 5a10 10 0 0 1 0 14')}
    </>
  ),
  volumeOff: (
    <>
      {p('M11 5 6 9H2v6h4l5 4z')}
      {p('m22 9-6 6M16 9l6 6')}
    </>
  ),
  mic: (
    <>
      {rect(9, 2, 6, 12, 3)}
      {p('M19 10v1a7 7 0 0 1-14 0v-1M12 18v4')}
    </>
  ),
  image: (
    <>
      {rect(3, 3, 18, 18, 2)}
      {dot(9, 9, 2)}
      {p('m21 15-3.1-3.1a2 2 0 0 0-2.8 0L6 21')}
    </>
  ),
  settings: p(
    'M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 0 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z',
  ),
  bell: (
    <>
      {p('M18 8A6 6 0 0 0 6 8c0 7-3 9-3 9h18s-3-2-3-9')}
      {p('M13.73 21a2 2 0 0 1-3.46 0')}
    </>
  ),
  bolt: p('M13 2 3 14h9l-1 8 10-12h-9l1-8z'),
  touch: (
    <>
      {p('M9 11V5.5a1.5 1.5 0 0 1 3 0V11')}
      {p('M12 11V4.5a1.5 1.5 0 0 1 3 0V11')}
      {p('M15 11V6.5a1.5 1.5 0 0 1 3 0V13c0 4-2.5 7-6.5 7S6 17.5 6 14v-2a1.5 1.5 0 0 1 3 0')}
    </>
  ),
  restart: (
    <>
      {p('M3 12a9 9 0 1 0 3-6.7L3 8')}
      {p('M3 3v5h5')}
    </>
  ),
  upload: p('M12 15V3M7 8l5-5 5 5M5 21h14'),
  download: p('M12 3v12M7 10l5 5 5-5M5 21h14'),
  file: (
    <>
      {p('M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z')}
      {p('M14 2v6h6')}
    </>
  ),
  video: (
    <>
      {rect(2, 5, 16, 14, 2)}
      {p('m22 8-4 3v2l4 3z')}
    </>
  ),
  audio: (
    <>
      {p('M9 18V5l12-2v13')}
      {dot(6, 18, 3)}
      {dot(18, 16, 3)}
    </>
  ),
  archive: (
    <>
      {rect(3, 3, 18, 18, 2)}
      {p('M3 9h18M11 13h2')}
    </>
  ),
  search: (
    <>
      {dot(11, 11, 7)}
      {p('m20 20-4-4')}
    </>
  ),
  trash: p('M3 6h18M8 6V4a1 1 0 0 1 1-1h6a1 1 0 0 1 1 1v2M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6M10 11v6M14 11v6'),
  eye: (
    <>
      {p('M2 12s3.6-7 10-7 10 7 10 7-3.6 7-10 7-10-7-10-7z')}
      {dot(12, 12, 3)}
    </>
  ),
};

/** Render shell for 24-grid linear icons: stroke and accessibility maintained in one place. */
export function LineGlyph({ name, size = 16, className }: IconProps & { name: string }) {
  return (
    <svg
      className={'ic' + (className ? ' ' + className : '')}
      viewBox="0 0 24 24"
      width={size}
      height={size}
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      {LINE_SHAPES[name] ?? LINE_SHAPES.file}
    </svg>
  );
}

// ---------- 48-grid app glyphs ----------

const chatGlyph = (
  <g>
    <path
      fill="#fff"
      d="M20 11C13.4 11 8 15.9 8 22c0 3.8 2.2 7.1 5.6 9.1L12.4 35.6l4.8-2.6c.9.2 1.8.3 2.8.3C26.6 33.3 32 28.4 32 22 32 15.9 26.6 11 20 11Z"
    />
    <circle cx="15.8" cy="19.6" r="1.9" fill="#07c160" />
    <circle cx="24.2" cy="19.6" r="1.9" fill="#07c160" />
    <path
      fill="#fff"
      d="M33.5 21.5c-5.5 0-10 3.5-10 7.9s4.5 7.9 10 7.9c1 0 2-.1 2.9-.3l4.4 2.2-1.1-3.6c2.4-1.5 3.8-3.7 3.8-6.2 0-4.4-4.5-7.9-10-7.9Z"
    />
    <circle cx="31" cy="28.6" r="1.5" fill="#07c160" />
    <circle cx="36" cy="28.6" r="1.5" fill="#07c160" />
  </g>
);
const chromiumGlyph = (
  <g>
    <circle cx="24" cy="24" r="15" fill="#fff" />
    <g stroke="#4285f4" strokeWidth="2.4" strokeLinecap="round">
      <path d="M29.5 24h9.5" />
      <path d="m21.3 19.2-4.8-8.3" />
      <path d="M21.3 28.8 16.5 37" />
    </g>
    <circle cx="24" cy="24" r="5.5" fill="#4285f4" />
  </g>
);
const globeGlyph = (
  <g fill="none" stroke="#fff" strokeWidth="2.6" strokeLinecap="round">
    <circle cx="24" cy="24" r="15" />
    <path d="M9 24h30" />
    <path d="M24 9c4.5 4 4.5 26 0 30M24 9c-4.5 4-4.5 26 0 30" />
  </g>
);
const dotsGlyph = (
  <g fill="#fff">
    <circle cx="15" cy="24" r="2.6" />
    <circle cx="24" cy="24" r="2.6" />
    <circle cx="33" cy="24" r="2.6" />
  </g>
);
const playGlyph = <path fill="#fff" d="M20 17l12 7-12 7z" />;
const labelGlyph = (text: string, fontSize = 22) => (
  <text
    x="24"
    y="25"
    fill="#fff"
    fontSize={fontSize}
    fontWeight="700"
    textAnchor="middle"
    dominantBaseline="central"
    fontFamily="-apple-system, system-ui, sans-serif"
  >
    {text}
  </text>
);

export type AppGlyph = { background: string; shape: ReactNode };

const githubGlyph = (
  <g fill="none" stroke="#fff" strokeWidth="2.4" strokeLinecap="round" strokeLinejoin="round">
    <path d="M15 15c-1.5-1.5-1.5-3.5-1-5 2 0 3.8 1 5 2.5a15 15 0 0 1 10 0c1.2-1.5 3-2.5 5-2.5.5 1.5.5 3.5-1 5 1.8 2 2.8 4.6 2.8 7.3 0 5.2-3.2 8.7-9.3 9.7-1 .2-1.6-.3-1.6-1.1v-3c0-1.2-.6-2-1.8-2.4 3-.3 5.1-1.4 5.1-4.6 0-1.1-.4-2-1.1-2.7.1-1.1-.3-2.4-1.1-3.2-1 .1-2.1.7-2.9 1.6a11 11 0 0 0-5.8 0c-.8-.9-1.9-1.5-2.9-1.6-.8.8-1.2 2.1-1.1 3.2-.7.7-1.1 1.6-1.1 2.7 0 3.2 2.1 4.3 5.1 4.6-1.2.4-1.8 1.2-1.8 2.4v3c0 .8-.6 1.3-1.6 1.1-6.1-1-9.3-4.5-9.3-9.7 0-2.7 1-5.3 2.8-7.3Z" />
    <circle cx="20.5" cy="25" r="1.2" fill="#fff" stroke="none" />
    <circle cx="27.5" cy="25" r="1.2" fill="#fff" stroke="none" />
  </g>
);

/** Builtin app icons: key -> brand background + glyph. The key also backs the `builtin:<key>` persisted value. */
export const APP_GLYPHS: Record<string, AppGlyph> = {
  wechat: { background: '#07c160', shape: chatGlyph },
  chromium: { background: '#4285f4', shape: chromiumGlyph },
  github: { background: '#24292f', shape: githubGlyph },
  qq: { background: '#12b7f5', shape: labelGlyph('QQ', 17) },
  thunderbird: { background: '#0053a4', shape: labelGlyph('邮', 22) },
  betterbird: { background: '#4a5ba8', shape: labelGlyph('鸟', 22) },
  workbuddy: { background: '#4f6ef7', shape: labelGlyph('W', 24) },
  xiaohongshu: { background: '#ff2442', shape: labelGlyph('书') },
  douyin: { background: '#111111', shape: labelGlyph('抖') },
  bilibili: { background: '#fb7299', shape: labelGlyph('B', 26) },
  weibo: { background: '#e6162d', shape: labelGlyph('微') },
  zhihu: { background: '#0084ff', shape: labelGlyph('知') },
  youtube: { background: '#ff0000', shape: playGlyph },
  globe: { background: '#5b8def', shape: globeGlyph },
  app: { background: '#8a9099', shape: dotsGlyph },
};
