// 启动装配：React 根组件挂载（Provider/Router 层级见 Root.tsx）。
// PWA 自更新激活在入口 main.tsx 统一执行，Svelte/React 两条分支都覆盖且不重复注册。
import React from 'react';
import { createRoot } from 'react-dom/client';
import Root from './Root';

function requireMountHost(): HTMLElement {
  const host = document.getElementById('root');
  if (!host) throw new Error('挂载点 #root 不存在：检查 index.html');
  return host;
}

// 挂载彻底失败时给出可见回退，而不是静默白屏：旧写法直接抛错，用户只看到空白页、无从判断原因。
// 用 textContent 写错误文本（不 innerHTML），避免异常消息里的内容被当 HTML 注入。
function showFatalFallback(error: unknown): void {
  const message = error instanceof Error ? error.message : String(error);
  const box = document.createElement('div');
  box.setAttribute('role', 'alert');
  box.style.cssText = 'max-width:32rem;margin:18vh auto;padding:1.25rem 1.5rem;font:14px/1.6 system-ui,sans-serif;text-align:center';
  const title = document.createElement('h1');
  title.textContent = '知微面板启动失败';
  const detail = document.createElement('p');
  detail.textContent = `${message}。请刷新页面或清除站点缓存后重试；若反复出现，请检查面板服务状态。`;
  box.append(title, detail);
  const host = document.getElementById('root') ?? document.body;
  host.replaceChildren(box);
}

export function bootApp(): void {
  try {
    const host = requireMountHost();
    // 防御叠加：若 #root 已有残留（上次 Svelte/React 未卸载），先清空再挂载，保证单实例。
    host.replaceChildren();
    createRoot(host).render(
      <React.StrictMode>
        <Root />
      </React.StrictMode>,
    );
  } catch (error) {
    showFatalFallback(error);
  }
}
