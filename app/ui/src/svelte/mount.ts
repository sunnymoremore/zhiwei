// P7 Svelte 引擎挂载点。入口 main.tsx 动态 import 本模块，只有走 /login 时才加载 Svelte 代码。
import { mount } from 'svelte';
import Login from './Login.svelte';

function requireMountHost(): HTMLElement {
  const host = document.getElementById('root');
  if (!host) throw new Error('挂载点 #root 不存在：检查 index.html');
  return host;
}

export function mountSvelteLogin(): void {
  const host = requireMountHost();
  // 防御叠加：若 #root 已有残留（上次 React/Svelte 未卸载），先清空再挂载，保证单实例。
  host.replaceChildren();
  mount(Login, { target: host });
}
