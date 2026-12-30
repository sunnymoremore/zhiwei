// 应用状态筛选（v1.3.0 反馈收敛）：
// - 侧栏「应用」列表固定只显示在线应用（st-on），不再提供筛选下拉；
// - 主页「你好，admin」下的状态统计栏目（应用 / 在线 / 离线-其它）改为可点击，
//   点击对应统计即按该状态筛选「我的应用」网格，再点一次取消筛选。
// 纯本地状态，不再持久化 localStorage；不影响系统管理页的应用列表。
import type { AppWithStatus } from '../client';
import { appStatusOf } from './appStatus';

/** 主页统计筛选口径：all=全部应用；on=在线；off=离线/其它（非 st-on 的全部状态） */
export type HomeStatFilter = 'all' | 'on' | 'off';

// 纯函数：按统计口径过滤应用列表。
export function filterAppInstances(instances: AppWithStatus[], mode: HomeStatFilter): AppWithStatus[] {
  if (mode === 'on') return instances.filter((i) => appStatusOf(i).cls === 'st-on');
  if (mode === 'off') return instances.filter((i) => appStatusOf(i).cls !== 'st-on');
  return instances;
}
