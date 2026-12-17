// 应用入口：按 pathname 决定挂载 Svelte 还是 React（逐页迁移中）。
// 当前仅 /login 由 Svelte 5 承载；其余路径仍走 React。两套 UI 通过 httpOnly cookie 共享会话。
// 应急回退：localStorage.setItem('zw-ui-engine', 'react') 后刷新，即强制回到 React 登录页。
import './styles/index.css';

const KILL_SWITCH_KEY = 'zw-ui-engine';
// 挂载幂等守卫：某些 WebView（如微信 XWeb 内核）可能对同一入口模块重复求值，
// 若不防重，Svelte 与 React 会先后挂到同一 #root，造成「两套 UI 同页叠加」（页面嵌套，卡片/登录页/主页堆叠）。
// 同一页面生命周期内只允许挂载一次；挂载前清空 #root 残留，保证单实例。
const MOUNT_FLAG = '__zhiwei_mounted__';

declare global {
  interface Window {
    __zhiwei_mounted__?: boolean;
  }
}

function svelteEngineEnabled(): boolean {
  if (window.location.pathname.replace(/\/+$/, '') !== '/login') return false;
  try {
    return localStorage.getItem(KILL_SWITCH_KEY) !== 'react';
  } catch {
    return true;
  }
}

/** 清空 #root 残留 DOM（上一次 Svelte/React 未卸载的内容），防同页叠加。返回宿主元素（不存在返回 null）。 */
function resetMountHost(): HTMLElement | null {
  const host = document.getElementById('root');
  if (host) host.replaceChildren();
  return host;
}

async function start(): Promise<void> {
  // PWA 自更新激活对两套引擎都要生效，提到分流之前执行。
  const { enableSelfReloadOnUpdate } = await import('./pwaAutoReload');
  enableSelfReloadOnUpdate();

  // 幂等守卫：已挂载过则直接返回，绝不再次挂载（双引擎/双实例叠加的直接来源）。
  if (window[MOUNT_FLAG]) return;
  window[MOUNT_FLAG] = true;
  resetMountHost();

  if (svelteEngineEnabled()) {
    try {
      const { mountSvelteLogin } = await import('./svelte/mount');
      mountSvelteLogin();
      return;
    } catch (error) {
      // Svelte 分包加载/挂载失败不应让登录页白屏：静默回退到 React 引擎。
      console.error('[zhiwei] Svelte 登录页加载失败，回退 React：', error);
    }
  }

  const { bootApp } = await import('./boot');
  bootApp();
}

void start();
