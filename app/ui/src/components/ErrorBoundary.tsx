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
