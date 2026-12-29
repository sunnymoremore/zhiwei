import type { AppKind } from './client';
import { APP_GLYPHS } from './assets/glyphs.js';

// App icons: three sources, taken by priority —
//   1) custom uploaded/cropped image -> icon = "data:image/...;base64,..."
//   2) builtin glyph -> icon = "builtin:<key>" (the key is also the asset key in assets/glyphs.tsx)
//   3) default -> glyph chosen by app type
// All glyph data lives in assets/glyphs.tsx; this file only picks the icon and draws the frame.
const DEFAULT_GLYPH: Record<AppKind, string> = {
  wechat: 'wechat',
  chromium: 'chromium',
  github: 'github',
  qq: 'qq',
  thunderbird: 'thunderbird',
  betterbird: 'betterbird',
  workbuddy: 'workbuddy',
  custom: 'app',
};

/** Entries for the builtin icon picker; the order is the UI order. */
export const APP_GLYPH_CHOICES: { key: string; label: string }[] = [
  { key: 'wechat', label: '微信' },
  { key: 'chromium', label: 'Chromium' },
  { key: 'github', label: 'GitHub' },
  { key: 'qq', label: 'QQ' },
  { key: 'thunderbird', label: 'Thunderbird' },
  { key: 'betterbird', label: 'Betterbird' },
  { key: 'workbuddy', label: 'WorkBuddy' },
  { key: 'xiaohongshu', label: '小红书' },
  { key: 'douyin', label: '抖音' },
  { key: 'bilibili', label: 'B站' },
  { key: 'weibo', label: '微博' },
  { key: 'zhihu', label: '知乎' },
  { key: 'youtube', label: 'YouTube' },
  { key: 'globe', label: '通用' },
];

export function InstanceIcon({
  icon,
  appType,
  size = 36,
  radius = 12,
}: {
  icon?: string;
  appType?: AppKind;
  size?: number;
  radius?: number;
}) {
  if (icon?.startsWith('data:')) {
    return <img src={icon} width={size} height={size} alt="" style={{ borderRadius: radius, objectFit: 'cover', display: 'block' }} />;
  }

  const key = icon?.startsWith('builtin:') ? icon.slice(8) : DEFAULT_GLYPH[appType ?? 'wechat'];
  const glyph = APP_GLYPHS[key] ?? APP_GLYPHS.app;
  return (
    <svg width={size} height={size} viewBox="0 0 48 48" style={{ display: 'block' }} aria-hidden="true">
      <rect width="48" height="48" rx={(radius / size) * 48} fill={glyph.background} />
      {glyph.shape}
    </svg>
  );
}
