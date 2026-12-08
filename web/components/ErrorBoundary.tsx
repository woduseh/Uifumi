import { Component, type ErrorInfo, type ReactNode } from 'react';

interface ErrorBoundaryProps {
  children: ReactNode;
  resetKey?: string;
  title?: string;
  onReset?: () => void;
}

interface ErrorBoundaryState {
  error: Error | null;
}

export class ErrorBoundary extends Component<ErrorBoundaryProps, ErrorBoundaryState> {
  state: ErrorBoundaryState = { error: null };

  static getDerivedStateFromError(error: Error): ErrorBoundaryState {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error('Uifumi Studio render error:', error, info.componentStack);
  }

  componentDidUpdate(prevProps: ErrorBoundaryProps) {
    if (this.state.error && prevProps.resetKey !== this.props.resetKey) {
      this.setState({ error: null });
    }
  }

  handleRetry = () => {
    this.setState({ error: null });
    this.props.onReset?.();
  };

  render() {
    if (this.state.error) {
      return (
        <div
          className="empty-state"
          role="alert"
          style={{
            flexDirection: 'column',
            gap: 12,
            padding: 28,
            maxWidth: 520,
            margin: '48px auto',
            textAlign: 'center',
          }}
        >
          <h2 style={{ margin: 0, fontSize: 16 }}>
            {this.props.title ?? '화면을 표시하는 중 오류가 발생했습니다'}
          </h2>
          <p
            style={{
              margin: 0,
              color: 'var(--ink-muted)',
              fontSize: 13,
              wordBreak: 'break-word',
            }}
          >
            {this.state.error.message || String(this.state.error)}
          </p>
          <div style={{ display: 'flex', gap: 8, justifyContent: 'center' }}>
            <button type="button" className="btn-primary" onClick={this.handleRetry}>
              다시 시도
            </button>
            <button type="button" className="btn-ghost" onClick={() => window.location.reload()}>
              창 새로고침
            </button>
          </div>
        </div>
      );
    }
    return this.props.children;
  }
}
