// @vitest-environment jsdom
import { afterEach, expect, test, vi } from 'vitest'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

const calls = vi.hoisted(() => ({
  render: vi.fn(), detectHost: vi.fn(() => false), mcp: vi.fn(), background: vi.fn(),
  candidateImport: vi.fn(), appImport: vi.fn(), ordinaryBoundary: vi.fn(), textMenu: vi.fn(),
}))
vi.mock('react-dom/client', () => ({ createRoot: () => ({ render: calls.render }) }))
vi.mock('../../lib/mobile-host', () => ({ isMobileHost: calls.detectHost }))
vi.mock('../../api/mcp/shutdown', () => ({ installMcpShutdown: calls.mcp }))
vi.mock('../../lib/background-shutdown', () => ({ installBackgroundShutdown: calls.background }))
vi.mock('../Phase8BSandboxCandidate', () => {
  calls.candidateImport()
  return { Phase8BSandboxCandidate: () => null, Phase8BSandboxBoundary: ({ children }: { children: unknown }) => children }
})
vi.mock('../../App.tsx', () => { calls.appImport(); throw new Error('Candidate must not import ordinary App') })
vi.mock('../../components/ui/ErrorBoundary', () => { calls.ordinaryBoundary(); throw new Error('Candidate must not import ordinary logger boundary') })
vi.mock('../../components/ui/TextContextMenu', () => { calls.textMenu(); throw new Error('Candidate must not import ordinary context menu') })

afterEach(() => { vi.unstubAllGlobals(); vi.resetModules(); vi.clearAllMocks(); document.body.innerHTML = '' })

test('candidate boot imports only its workspace branch before normal app, credentials and service boot', async () => {
  vi.stubGlobal('__LU_PHASE8B_MANUAL_FIRST__', true)
  document.body.innerHTML = '<div id="root"></div>'
  const network = vi.fn(() => { throw new Error('No candidate boot network') })
  vi.stubGlobal('fetch', network)
  await import('../../main')
  await vi.waitFor(() => expect(calls.render).toHaveBeenCalledTimes(1))
  expect(calls.candidateImport).toHaveBeenCalledTimes(1)
  expect(calls.detectHost).not.toHaveBeenCalled()
  expect(calls.mcp).not.toHaveBeenCalled()
  expect(calls.background).not.toHaveBeenCalled()
  expect(calls.appImport).not.toHaveBeenCalled()
  expect(calls.ordinaryBoundary).not.toHaveBeenCalled()
  expect(calls.textMenu).not.toHaveBeenCalled()
  expect(network).not.toHaveBeenCalled()
})

test('candidate selection is compile-time presentation and keeps the normal onboarding/provider ordering', () => {
  const source = readFileSync(resolve(__dirname, '../../main.tsx'), 'utf8')
  const boot = source.slice(source.indexOf('async function boot()'))
  expect(boot.indexOf('if (PHASE8B_MANUAL_FIRST)')).toBeLessThan(boot.indexOf('treeForThisWindow(),'))
  expect(source.indexOf('await awaitOnboardingHandover()')).toBeLessThan(source.indexOf("import('./stores/providerStore')"))
  expect(source).toContain("import { PHASE8B_MANUAL_FIRST } from './lib/phase8b-build'")
  expect((source.match(/<LucideProvider/g) ?? []).length).toBe(1)
  expect(source).not.toContain('localStorage.getItem(\'phase8b')
})
