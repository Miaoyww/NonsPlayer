import { Component, type ReactNode } from 'react'
import { Button } from '@/components/ui/button'
import { reportCaughtError } from '@/lib/diagnostics'

interface PageErrorBoundaryProps {
  resetKey: string
  onBack: () => void
  children: ReactNode
}

interface PageErrorBoundaryState {
  error: Error | null
}

/**
 * Prevents a render crash inside a secondary detail page from tearing down the
 * entire React tree into an unrecoverable black screen.
 */
export class PageErrorBoundary extends Component<PageErrorBoundaryProps, PageErrorBoundaryState> {
  state: PageErrorBoundaryState = { error: null }

  static getDerivedStateFromError(error: Error): PageErrorBoundaryState {
    return { error }
  }

  componentDidCatch(error: Error) {
    reportCaughtError('workspace.pageErrorBoundary', error)
  }

  componentDidUpdate(prevProps: PageErrorBoundaryProps) {
    if (this.state.error && prevProps.resetKey !== this.props.resetKey) {
      this.setState({ error: null })
    }
  }

  render() {
    if (!this.state.error) return this.props.children
    return (
      <div
        role="alert"
        className="flex flex-1 flex-col items-center justify-center gap-4 bg-background p-6 text-center text-foreground"
      >
        <p className="text-base font-semibold">页面加载出现异常</p>
        <p className="max-w-full break-all text-xs text-muted-foreground">
          {this.state.error.message || String(this.state.error)}
        </p>
        <Button
          variant="outline"
          onClick={() => {
            this.setState({ error: null })
            this.props.onBack()
          }}
        >
          返回上一页
        </Button>
      </div>
    )
  }
}
