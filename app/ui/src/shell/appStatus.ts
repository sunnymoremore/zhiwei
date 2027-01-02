import type { AppWithStatus } from '../client';

// Phases during which the app status is "busy" (install in flight).
const BUSY = ['downloading', 'extracting', 'installing'];

// App status dot (color + label), shared by sidebar / topbar / home cards.
export function appStatusOf(inst: AppWithStatus): { cls: string; text: string } {
  if (inst.provision?.state === 'creating') return { cls: 'st-busy', text: '创建中' };
  if (inst.provision?.state === 'failed') return { cls: 'st-fail', text: '创建失败' }; // only real failures use red
  // 1.4.0 空闲自动休眠：容器已停但登录态与数据保留，语义不同于「已停止」，单列状态供列表快速唤醒
  if (inst.sleeping) return { cls: 'st-sleep', text: '已休眠' };
  const offline = inst.guest !== 'running';
  if (offline) return { cls: 'st-off', text: inst.guest === 'missing' ? '未创建' : '已停止' };
  if (BUSY.includes(inst.appStatus.phase)) return { cls: 'st-busy', text: '处理中' };
  if (inst.appStatus.installed) return { cls: 'st-on', text: '在线' };
  return { cls: 'st-warn', text: '待安装' };
}
