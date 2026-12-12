import type { ExecutionResult } from '../api/agents/tool-executor'
import { resultFailed } from '../api/agents/tool-executor'

/** Monotonic run-local fence: owner callback may stop only its own generation. */
export function createRejectionFence(onLatch: (result?: ExecutionResult) => void) {
  let first: ExecutionResult | undefined
  let stopped = false
  const stop = () => {
    if (stopped) return
    stopped = true
    onLatch(first)
  }
  return {
    get terminal() { return first },
    get stopped() { return stopped },
    stop,
    latch(result: ExecutionResult) {
      if (first || result.status !== 'rejected' || result.outcome === 'blocked_after_terminal') return
      first = result
      stop()
    },
  }
}
export function successfulToolRound(results: ExecutionResult[]): boolean {
  return results.some(r => r.status === 'completed' && !resultFailed(r))
}
