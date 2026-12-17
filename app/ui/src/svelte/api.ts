// P7 Svelte 登录页的 API 门面：只依赖网络层 client/http，不引入 React 会话上下文。
// 登录成功后服务端下发 httpOnly cookie，整页跳回 '/' 由 React 主应用的 AuthProvider 读取会话——
// 两套 UI 通过 cookie 解耦，互不共享运行时状态。
import { sendRequest } from '../client/http';

export const HIGHLIGHTS = ['多端共享会话', 'AI 辅助', '私有化部署'];

/** 无需登录即可读取的版本号；拿不到就留空，绝不阻塞登录。 */
export async function getPublicVersion(): Promise<string> {
  try {
    const v = await sendRequest<{ current: string }>('/api/public/version');
    return v.current || '';
  } catch {
    return '';
  }
}

export async function login(username: string, password: string): Promise<void> {
  await sendRequest('/api/session/open', {
    method: 'POST',
    body: JSON.stringify({ username, password }),
  });
}

export function readLastUser(): string {
  try {
    return localStorage.getItem('zw-last-user') || '';
  } catch {
    return '';
  }
}

export function rememberUser(username: string): void {
  try {
    localStorage.setItem('zw-last-user', username);
  } catch {
    /* 隐私模式禁用存储时忽略，不影响登录 */
  }
}
