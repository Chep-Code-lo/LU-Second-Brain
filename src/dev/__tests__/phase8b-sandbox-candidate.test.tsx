// @vitest-environment jsdom
import { Component, type ReactNode } from 'react'
import { cleanup, render, screen } from '@testing-library/react'
import { afterEach, expect, test, vi } from 'vitest'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

const calls = vi.hoisted(() => ({ panel: vi.fn() }))
vi.mock('../../components/second-brain/SecondBrainPanel', () => ({ SecondBrainPanel: () => { calls.panel(); return <section aria-label="Existing Second Brain panel" /> } }))
import { Phase8BSandboxBoundary, Phase8BSandboxCandidate } from '../Phase8BSandboxCandidate'

afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.clearAllMocks() })

test('candidate shell reuses the actual workspace and reports synthetic/HOLD/BLOCKED limits', () => {
  const network = vi.spyOn(globalThis, 'fetch')
  render(<Phase8BSandboxCandidate />)
  expect(screen.getByRole('heading', { name: 'LU · Second Brain Sandbox candidate' })).toBeTruthy()
  expect(screen.getByRole('region', { name: 'Existing Second Brain panel' })).toBeTruthy()
  expect(screen.getByText(/Synthetic guest-local profile only/)).toBeTruthy()
  expect(screen.getByText(/GUI acceptance remains HOLD/)).toBeTruthy()
  expect(screen.getByText(/OpenSSL security acceptance remains BLOCKED/)).toBeTruthy()
  expect(calls.panel).toHaveBeenCalledTimes(1)
  expect(network).not.toHaveBeenCalled()
  const source = readFileSync(resolve(__dirname, '../Phase8BSandboxCandidate.tsx'), 'utf8')
  expect(source).toContain("import { SecondBrainPanel } from '../components/second-brain/SecondBrainPanel'")
  expect(source).not.toContain('hydrateProviderKeys')
  expect(source).not.toContain('useCloudAuth(')
})

test('candidate owns a root-height scroll container compatible with the existing app zoom', () => {
  // jsdom has no layout engine: this guards the container contract behind the
  // observed Sandbox clipping defect; the guest screenshot verifies geometry.
  const css = readFileSync(resolve(__dirname, '../../index.css'), 'utf8')
  expect(css).toMatch(/#root,[\s\S]*?zoom:\s*var\(--ui-scale\)/)
  expect(css).toMatch(/#root\s*>\s*\*\s*\{[^}]*height:\s*100%/)
  render(<Phase8BSandboxCandidate />)
  const main = screen.getByRole('main')
  for (const token of ['h-full', 'min-h-0', 'overflow-auto']) expect(main.classList.contains(token)).toBe(true)
  // A viewport minimum can exceed the zoom-adjusted #root even when its
  // explicit height is 100%, making the final graph controls unreachable.
  expect(main.classList.contains('min-h-screen')).toBe(false)
})

test('candidate render failure is visible without resetting profile or automatically retrying', () => {
  vi.spyOn(console, 'error').mockImplementation(() => {})
  class Broken extends Component<{ children?: ReactNode }> { render(): ReactNode { throw new Error('SYNTHETIC render failure') } }
  render(<Phase8BSandboxBoundary><Broken /></Phase8BSandboxBoundary>)
  expect(screen.getByRole('alert').textContent).toContain('No profile reset or automatic retry')
  expect(screen.queryByRole('button', { name: /reset|retry/i })).toBeNull()
  const fallback = screen.getByRole('main')
  for (const token of ['h-full', 'min-h-0', 'overflow-auto']) expect(fallback.classList.contains(token)).toBe(true)
  expect(fallback.classList.contains('min-h-screen')).toBe(false)
})
