// 面板升级启动后的后台守望：轮询公开版本端点，检测到「重启中断 → 恢复可达」后整页刷新一次，
// 让浏览器加载新版本前端 bundle（旧页面内存中的 JS 已随升级过时，新功能 / 新 chunk 依赖新 bundle）。
// 面板重启期间公开版本端点不可达（连接失败）→ 置 sawDown；恢复可达且见过中断 → 刷新一次并停止守望。
export function watchPanelRestartThenReload(timeoutMs = 10 * 60_000): void {
  const started = Date.now();
  let sawDown = false;
  const timer = window.setInterval(async () => {
    if (Date.now() - started > timeoutMs) {
      window.clearInterval(timer);
      return;
    }
    try {
      const r = await fetch('/api/public/version', { cache: 'no-store' });
      if (r.ok && sawDown) {
        window.clearInterval(timer);
        window.location.reload();
      }
    } catch {
      sawDown = true;
    }
  }, 2000);
}