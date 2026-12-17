// Theme preference: auto (follow system) / light / dark. The first screen is protected against flashing by an inline script in index.html setting data-theme;
// this module only handles "read preference -> switch -> write back", and resolves auto into a concrete light/dark state for components.
export type ThemeMode = 'auto' | 'light' | 'dark';

const STORAGE_KEY = 'zhiwei_theme';
const THEME_CYCLE: readonly ThemeMode[] = ['auto', 'light', 'dark'];

function isThemeMode(v: unknown): v is ThemeMode {
  return typeof v === 'string' && (THEME_CYCLE as readonly string[]).includes(v);
}

function readPreference(): ThemeMode {
  try {
    const saved = localStorage.getItem(STORAGE_KEY);
    if (isThemeMode(saved)) return saved;
  } catch {
    // private mode or storage disabled: keep the default
  }
  return 'auto';
}

function systemIsDark(): boolean {
  try {
    return window.matchMedia('(prefers-color-scheme: dark)').matches;
  } catch {
    return false;
  }
}

// 系统深浅色在页面打开期间翻转时，auto 模式必须实时跟随：否则内联 colorScheme（原生控件/滚动条）
// 会滞留旧值，直到用户手动切一次主题才纠正。这里注册一次性监听，仅当偏好为 auto 时刷新 colorScheme。
let themeWatcherAttached = false;
export function watchTheme(): () => void {
  let mq: MediaQueryList;
  try {
    mq = window.matchMedia('(prefers-color-scheme: dark)');
  } catch {
    return () => {};
  }
  if (themeWatcherAttached) return () => {};
  themeWatcherAttached = true;
  const onChange = () => {
    if (readPreference() !== 'auto') return; // light/dark 是显式选择，不跟随系统
    document.documentElement.style.colorScheme = mq.matches ? 'dark' : 'light';
  };
  mq.addEventListener('change', onChange);
  return () => {
    mq.removeEventListener('change', onChange);
    themeWatcherAttached = false;
  };
}
// 主题模块是全局单例，加载即挂监听（幂等，重复导入不会叠加）。
watchTheme();

export function getThemeMode(): ThemeMode {
  return readPreference();
}

export function applyThemeMode(mode: ThemeMode): void {
  try {
    localStorage.setItem(STORAGE_KEY, mode);
  } catch {
    // apply this switch even when it cannot be persisted
  }
  const root = document.documentElement;
  root.dataset.theme = mode;
  // Sync the color-scheme hint for native form controls/scrollbars; in auto mode this resolves by following the system.
  root.style.colorScheme = resolveDark(mode) ? 'dark' : 'light';
}

export function nextThemeMode(current: ThemeMode): ThemeMode {
  const at = THEME_CYCLE.indexOf(current);
  return THEME_CYCLE[(at + 1) % THEME_CYCLE.length] ?? 'auto';
}

export function resolveDark(mode: ThemeMode): boolean {
  if (mode === 'dark') return true;
  if (mode === 'light') return false;
  return systemIsDark();
}
