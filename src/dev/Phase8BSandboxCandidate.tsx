import { Component, type ReactNode } from 'react'
import { SecondBrainPanel } from '../components/second-brain/SecondBrainPanel'

/** The existing workspace, without the normal app's service/provider boot.
 * This build choice is presentation only and grants no native authority. */
export function Phase8BSandboxCandidate() {
  return <main className="h-full min-h-0 overflow-auto bg-white p-5 text-gray-900 dark:bg-[#171717] dark:text-gray-100">
    <div className="mx-auto max-w-5xl space-y-4">
      <header className="space-y-2 border-b border-gray-300 pb-3 dark:border-white/20">
        <h1 className="text-xl font-semibold">LU · Second Brain Sandbox candidate</h1>
        <p className="text-sm">Synthetic guest-local profile only. Native runtime preflight and explicit native approval are required.</p>
        <p className="text-sm">GUI acceptance remains HOLD. OpenSSL security acceptance remains BLOCKED.</p>
        <p className="text-sm">This window does not start the normal LU cloud, provider, model, MCP or background services.</p>
      </header>
      <SecondBrainPanel />
    </div>
  </main>
}

/** Candidate recovery never imports normal app loggers, clears state or
 * retries a protected action. Preserve the guest evidence and close instead. */
export class Phase8BSandboxBoundary extends Component<{ children: ReactNode; root?: boolean }, { failed: boolean }> {
  state = { failed: false }
  static getDerivedStateFromError() { return { failed: true } }
  render() {
    if (this.state.failed) return <main className="h-full min-h-0 overflow-auto bg-white p-5 text-gray-900 dark:bg-[#171717] dark:text-gray-100">
      <h1 className="text-xl font-semibold">Second Brain candidate could not render</h1>
      <p role="alert">Keep runtime acceptance HOLD. Capture the guest evidence and close the candidate. No profile reset or automatic retry was performed.</p>
    </main>
    return this.props.children
  }
}
