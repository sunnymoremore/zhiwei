// 应用状态筛选（1.4.0 休眠应用独立分区）：
// - 侧栏「应用」列表分「在线 / 休眠中」两组，停用不列出；
// - 主页「你好，admin」下的状态统计栏目（应用 / 在线 / 休眠）改为可点击，
//   点击对应统计即按该状态筛选，再点一次取消筛选。
// 纯本地状态，不再持久化 localStorage；不影响系统管理页的应用列表。
import type { AppWithStatus } from '../client';
import { appStatusOf } from './appStatus';

/** 主页统计筛选口径：all=全部应用；on=仅在线；sleep=仅休眠 */
export type HomeStatFilter = 'all' | 'on' | 'sleep';

// 纯函数：按统计口径过滤应用列表。
export function filterAppInstances(instances: AppWithStatus[], mode: HomeStatFilter): AppWithStatus[] {
  if (mode === 'on') return instances.filter((i) => appStatusOf(i).cls === 'st-on');
  if (mode === 'sleep') return instances.filter((i) => appStatusOf(i).cls === 'st-sleep');
  return instances;
}
