// 网络层：fetch 封装、身份网关重定向处理、原始二进制上传、后台任务轮询。
// 端点集合见 ./api.ts，数据模型见 ./types.ts。
import { VIEWER_TAG, type PushIssue, type ShareProgress } from './types';

// When behind an identity gateway (Cloudflare Access / Authelia etc.), an expired gateway session 302-redirects API calls to its login page.
// fetch would follow it by default and the browser blocks it as cross-origin, leaving the page with just "Failed to fetch" — it looks like the panel is down.
// The panel's own API never returns redirects, so we use explicit redirect:'manual': an opaqueredirect means the gateway intercepted the call,
// and we hand the whole page over to the gateway for re-authentication before coming back.
// Network errors are not treated as "session expired": the API is briefly unreachable anyway while the panel restarts or pulls a new image, and navigating away then would only land on the browser's
// error page with no way to self-recover.
const REAUTH_KEY = 'zhiwei_gateway_reauth_ts';
// Unregister the PWA service worker before reloading: it intercepts the navigation and serves cache directly, so the call never reaches the gateway and auth can never complete.
// Unregister only at this step; the SW registers itself again on the next normal load, so users who installed it as a desktop app are unaffected.
function reloadViaGateway() {
  const go = () => window.location.reload();
  if (!('serviceWorker' in navigator)) return go();
  navigator.serviceWorker
    .getRegistrations()
    .then((rs) => Promise.all(rs.map((r) => r.unregister())))
    .catch(() => {})
    .finally(go);
}
export async function apiRequest(input: string, init: RequestInit = {}): Promise<Response> {
  const res = await fetch(input, { ...init, redirect: 'manual' });
  if (res.type === 'opaqueredirect') {
    let last = 0;
    try {
      last = Number(sessionStorage.getItem(REAUTH_KEY) || 0);
      if (Date.now() - last > 10_000) sessionStorage.setItem(REAUTH_KEY, String(Date.now()));
    } catch {}
    // Reload at most once per 10s: even if a misconfigured gateway keeps 302-ing, we won't loop forever
    if (Date.now() - last > 10_000) reloadViaGateway();
    throw new Error('访问会话已失效，正在重新验证…');
  }
  return res;
}

function shareHttpError(status: number): string {
  if (status === 413) return '文件太大：超过了上传上限，或反向代理限制了上传大小（nginx 需调大 client_max_body_size）';
  if (status === 502 || status === 504) return `上传失败（HTTP ${status}）：反向代理超时，或面板正在重启`;
  return `上传失败（HTTP ${status}）`;
}

// Raw binary upload (File sent directly as application/octet-stream) with upload progress (fetch has no upload progress, so we use XHR)
export async function sendRawFile(url: string, file: Blob, onProgress?: ShareProgress): Promise<any> {
  // Probe with a regular call first: if the session is stale or the identity gateway demands re-auth (apiRequest handles it with a full-page redirect), abort before the export starts,
  // instead of uploading several GB only to learn the call could never get through
  const probe = await apiRequest('/api/session/whoami', { credentials: 'same-origin' });
  if (probe.status === 401) {
    location.assign('/login');
    throw new Error('登录已失效，请重新登录');
  }
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    xhr.open('POST', url);
    xhr.setRequestHeader('content-type', 'application/octet-stream');
    xhr.upload.onprogress = (e) => {
      if (e.lengthComputable) onProgress?.(e.loaded, e.total);
    };
    xhr.onload = () => {
      let data: any = null;
      try {
        data = JSON.parse(xhr.responseText || 'null');
      } catch {
        /* the proxy's error page is not JSON */
      }
      if (xhr.status >= 200 && xhr.status < 300) {
        // 2xx but not a panel response (the gateway swapped in a login page etc.): cannot count as success
        if (data && data.ok) resolve(data);
        else reject(new Error('上传结果未知（收到的不是面板的响应），请刷新页面后检查'));
        return;
      }
      const err = new Error(data?.error || shareHttpError(xhr.status)) as Error & { status?: number; data?: any };
      err.status = xhr.status;
      err.data = data;
      reject(err);
    };
    xhr.onerror = () => reject(new Error('上传失败：连接中断（网络断开，或反向代理限制了上传大小 / 时长）'));
    xhr.onabort = () => reject(new Error('上传已取消'));
    xhr.send(file);
  });
}

// Extraction and full-volume restore run as background tasks: upload first to get a task id, then poll until done
export async function pollVolumeJob(id: string, job: string, onStage?: (stage: string) => void): Promise<void> {
  let misses = 0;
  for (;;) {
    await new Promise((r) => setTimeout(r, 1000));
    let st: { state: 'running' | 'done' | 'error'; stage: string; error: string | null };
    try {
      st = await sendRequest(`/api/admin/apps/${id}/volume/jobs/${job}`);
      misses = 0;
    } catch (e: any) {
      const msg = e?.message || '';
      if (/任务不存在/.test(msg)) throw new Error('任务状态丢失（面板可能重启过），请检查数据后决定是否重试');
      if (++misses > 60) throw new Error(`查询进度失败：${msg}`); // network jitter / panel restarting: wait a bit longer
      continue;
    }
    onStage?.(st.stage);
    if (st.state === 'done') return;
    if (st.state === 'error') throw new Error(st.error || '操作失败');
  }
}

export const viewerHeader = { 'x-zhiwei-viewer': VIEWER_TAG };

export async function sendRequest<T = any>(path: string, opts: RequestInit = {}): Promise<T> {
  // Declare the JSON content-type only when there is a body: otherwise Fastify returns 400 for "empty body + application/json"
  const headers = opts.body ? { 'content-type': 'application/json', ...opts.headers } : opts.headers;
  const res = await apiRequest(path, {
    credentials: 'same-origin',
    ...opts,
    headers,
  });
  const data = await res.json().catch(() => ({}));
  if (!res.ok) {
    // Any 401 (except login/health endpoints) means the session is dead: redirect the whole page to login instead of leaving the user on an error screen
    const isAuthProbe = path.includes('/api/session/open') || path.includes('/api/session/whoami');
    if (res.status === 401 && !isAuthProbe && location.pathname !== '/login') {
      location.assign('/login');
    }
    throw new Error((data as any).error || `请求失败 (${res.status})`);
  }
  return data as T;
}

export function pushIssue(message: string, extra: Partial<PushIssue>): PushIssue {
  return Object.assign(new Error(message), extra);
}
