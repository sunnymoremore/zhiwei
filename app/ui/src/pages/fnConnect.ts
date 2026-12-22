// FN Connect（飞牛统一远程代理）域名形态识别（对本机 fnOS 实测结论）：
// - 桌面统一代理主域名：<user>.fnos.net（两段，如 zx6658.fnos.net）——代理整个 5666 web 网关，
//   /app/<应用>/、/#/应用 路径全部可达，是合法的深链目标（浏览器需已登录该域名的飞牛桌面）；
// - 面板应用隧道子域名：<hash>-<n>.<user>.fnos.net（三段）——只代理面板这一个应用，
//   访问 /app/*、5666 网关一律 403「FN Connect 访问提示」，不能做深链主机。
export const FNOS_SUFFIX = '.fnos.net';

export function isFnosHost(host: string): boolean {
  return host.trim().toLowerCase().endsWith(FNOS_SUFFIX);
}

function fnosLabels(host: string): string[] {
  const s = host.trim().toLowerCase();
  return s.slice(0, -FNOS_SUFFIX.length).split('.');
}

/** 是否为面板应用隧道子域名（三段式，只代理单个应用，深链必然 403）。 */
export function isAppTunnelHost(host: string): boolean {
  const s = host.trim().toLowerCase();
  if (!isFnosHost(s)) return false;
  const labels = fnosLabels(s);
  return labels.length >= 2 || /^[0-9a-f]{6,}-\d+$/.test(labels[0] || '');
}

/** 从面板访问主机名推导 FN Connect 桌面主域名：863e…-0.zx6658.fnos.net → zx6658.fnos.net；已是主域名则原样返回。 */
export function desktopDomainFrom(host: string): string {
  const s = host.trim().toLowerCase();
  if (!isFnosHost(s)) return '';
  const labels = fnosLabels(s);
  return labels.length >= 2 ? `${labels[labels.length - 1]}${FNOS_SUFFIX}` : s;
}
