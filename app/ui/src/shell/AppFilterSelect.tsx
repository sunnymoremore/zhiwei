// 应用列表筛选器（侧栏「应用」菜单 / 主页「我的应用」共享）：全部 / 仅已启动 / 隐藏已停用。
// 紧凑下拉，选中项即当前筛选口径；状态持久化并跨组件同步。
import { useAppFilter, type AppFilterMode } from './appFilter';

export function AppFilterSelect({ className = '' }: { className?: string }) {
  const [mode, setMode] = useAppFilter();
  return (
    <select
      className={'app-filter-select' + (className ? ' ' + className : '')}
      value={mode}
      aria-label="筛选应用列表"
      title="筛选应用列表：全部 / 仅已启动 / 隐藏已停用"
      onChange={(e) => setMode(e.target.value as AppFilterMode)}
    >
      <option value="all">全部</option>
      <option value="running">仅已启动</option>
      <option value="hideStopped">隐藏已停用</option>
    </select>
  );
}
