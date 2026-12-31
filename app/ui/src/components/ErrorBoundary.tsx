import { Component, type ErrorInfo, type ReactNode } from 'react';

interface Props {
  children: ReactNode;
}

interface State {
  error: Error | null;
}

// Render error boundary: if any component throws during rendering in React, the whole tree is unmounted — there used to be no boundary at all,
// which ended in a blank white panel, leaving users to refresh on their own (with no idea what happened).
// This catches it and offers "Retry / Back to home"; it resets automatically when the route changes (children change), so a broken page never drags down the others.
export class ErrorBoundary extends Component<Props, State> {
  state: State = { error: null };

  static getDerivedStateFromError(error: Error): State {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error('[知微] 页面渲染异常', error, info.componentStack);
    // 面板升级后，旧页面按旧 index.html 的清单去动态 import chunk（如 FilesPanel-xxx.js），
    // 服务器上已换成新 dist → 404 → 「页面出错了」。这类失败自动整页刷新一次加载新前端，
    // 不让用户面对错误卡片；60 秒内只自动刷一次，防止异常循环刷新。
    const msg = error?.message || String(error);
    if (/Failed to fetch dynamically imported module|Importing a module script failed/i.test(msg)) {
      try {
        const last = Number(sessionStorage.getItem('zw_chunk_reload') || 0);
        if (Date.now() - last > 60_000) {
          sessionStorage.setItem('zw_chunk_reload', String(Date.now()));
          window.location.reload();
        }
      } catch {
        // 隐私模式忽略，退回手动「重试 / 返回首页」
      }
    }
  }

  componentDidUpdate(prev: Props) {
    // Once we leave the broken page (children changed), clear the error state and render normally again
    if (this.state.error && prev.children !== this.props.children) this.setState({ error: null });
  }

  render() {
    if (!this.state.error) return this.props.children;
    return (
      <div className="center-screen">
        <div className="card error-card" role="alert">
          <h2>页面出错了</h2>
          <p className="muted error-sub">某个数据状态没处理好导致的，应用本身不受影响。重试或返回首页一般即可恢复。</p>
          <pre className="error-detail">{this.state.error.message || String(this.state.error)}</pre>
          <div className="modal-actions">
            <button type="button" className="btn" onClick={() => this.setState({ error: null })}>
              重试
            </button>
            <button type="button" className="btn btn-primary" onClick={() => window.location.assign('/')}>
              返回首页
            </button>
          </div>
        </div>
      </div>
    );
  }
}
