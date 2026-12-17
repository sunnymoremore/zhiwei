<!--
  P7 首个 Svelte 5 页面：登录页。行为/文案/a11y 逐项对齐 React 版 pages/SignIn.tsx，
  复用同一套样式类（.login-screen/.login-card/...），因此视觉零差异。
  依赖通过 props 注入，便于 vitest 用假实现测试，不碰真实网络。
-->
<script lang="ts">
import { untrack } from 'svelte';
import PasswordField from './PasswordField.svelte';
import { HIGHLIGHTS, getPublicVersion, login, readLastUser, rememberUser } from './api';

interface LoginDeps {
  getVersion: () => Promise<string>;
  login: (u: string, p: string) => Promise<void>;
  readLastUser: () => string;
  rememberUser: (u: string) => void;
  goHome: () => void;
}

let {
  deps = {
    getVersion: getPublicVersion,
    login,
    readLastUser,
    rememberUser,
    goHome: () => window.location.assign('/'),
  },
}: { deps?: LoginDeps } = $props();

let usernameInput: HTMLInputElement;
$effect(() => {
  usernameInput?.focus();
});

const version = $state({ value: '' });
// 用户名只在挂载时回填一次（后续编辑不应被 deps 变化重置），untrack 明确表达只读一次。
const initialUser = untrack(() => deps.readLastUser());
let username = $state(initialUser);
let password = $state('');
let error = $state('');
let submitting = $state(false);
let capsLock = $state(false);

const canSubmit = $derived(Boolean(username && password) && !submitting);
const versionLabel = $derived(version.value ? (/^\d/.test(version.value) ? `v${version.value}` : version.value) : '');

$effect(() => {
  let alive = true;
  // 版本号是装饰性信息：任何失败都静默留空，绝不让它影响登录页可用性。
  Promise.resolve()
    .then(() => deps.getVersion())
    .then((v) => {
      if (alive) version.value = v;
    })
    .catch(() => undefined);
  return () => {
    alive = false;
  };
});

const trackCaps = (event: KeyboardEvent) => setCapsLock(event.getModifierState?.('CapsLock') ?? false);
function setCapsLock(on: boolean) {
  capsLock = on;
}

async function onSubmit(event: SubmitEvent) {
  event.preventDefault();
  if (!canSubmit) return;
  error = '';
  submitting = true;
  try {
    await deps.login(username.trim(), password);
    deps.rememberUser(username.trim());
    deps.goHome();
  } catch (cause: unknown) {
    error = (cause as Error)?.message || '登录失败';
  } finally {
    submitting = false;
  }
}
</script>

<div class="login-screen">
  <section class="login-hero" aria-hidden="true">
    <div class="hero-brand">
      <img src="/favicon.svg" class="hero-logo" alt="" />
      <h1 class="hero-name">知微</h1>
      <p class="hero-slogan">见微知著 · 云上桌面</p>
      <div class="hero-features">
        {#each HIGHLIGHTS as text}
          <span>{text}</span>
        {/each}
      </div>
    </div>
  </section>

  <section class="login-pane">
    <form class="login-card" onsubmit={onSubmit} aria-busy={submitting} novalidate>
      <h2 class="login-title">欢迎回来</h2>
      <p class="login-sub">登录以访问你的云上桌面</p>
      <input
        class="input"
        placeholder="用户名"
        aria-label="用户名"
        autocapitalize="off"
        autocorrect="off"
        autocomplete="username"
        bind:this={usernameInput}
        aria-invalid={Boolean(error) || undefined}
        aria-describedby={error ? 'login-error' : undefined}
        bind:value={username}
        oninput={() => (error = '')}
      />
      <PasswordField
        placeholder="密码"
        autocomplete="current-password"
        bind:value={password}
        invalid={Boolean(error)}
        describedby={error ? 'login-error' : capsLock ? 'login-caps' : undefined}
        onkeydown={trackCaps}
        onkeyup={trackCaps}
        oninput={() => (error = '')}
      />
      {#if capsLock}
        <div class="login-caps" id="login-caps" role="status" style="font-size:13px;opacity:0.85;margin:-4px 0 2px">
          大写锁定（Caps Lock）已开启
        </div>
      {/if}
      {#if error}
        <div class="error" id="login-error" role="alert" aria-live="assertive">{error}</div>
      {/if}
      <button type="submit" class="btn btn-primary" disabled={!canSubmit}>
        {submitting ? '登录中…' : '登录'}
      </button>
    </form>
    <footer class="login-foot">
      <span class="login-brand">
        知微 · ZHIWEI
        {#if versionLabel}<span class="login-ver">{versionLabel}</span>{/if}
      </span>
      <span>建议仅在内网 / 可信网络访问</span>
    </footer>
  </section>
</div>
