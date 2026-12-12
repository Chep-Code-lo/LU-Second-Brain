// @vitest-environment jsdom
import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, render, screen } from '@testing-library/react'

const native = vi.hoisted(() => ({ invoke: vi.fn(() => { throw new Error('Unexpected native dispatch') }) }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: native.invoke }))

import { SecondBrainStatus } from '../SecondBrainStatus'
import { SECOND_BRAIN_AVAILABILITY } from '../../../lib/second-brain-availability'

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
  vi.clearAllMocks()
})

test('candidate status explains the locked scope and every disabled automatic path', () => {
  render(<SecondBrainStatus />)
  const status = screen.getByRole('region', { name: 'Second Brain candidate status' })
  expect(status.getAttribute('data-product-profile')).toBe('MANUAL_FIRST_C')
  expect(screen.getByRole('heading', { name: 'Second Brain · Manual-first C' })).toBeTruthy()
  expect(screen.getByRole('status').textContent).toContain('Unavailable · Locked')
  expect(status.textContent).toContain('Encrypted native storage is not ready')
  expect(status.textContent).toContain('No native access grant is active here')
  expect(status.textContent).toContain('production account ownership is not established')
  expect(status.textContent).toContain('Semantic search is unavailable')
  expect(status.textContent).toContain('Lexical fallback requires unlocked encrypted storage')
  expect(status.textContent).toContain('native authorization for the selected scope and an explicit search action')
  expect(status.textContent).toContain('Explicit user review')
  expect(status.textContent).toContain('HOLD')
  for (const path of ['automatic extraction', 'automatic context injection', 'model Dreaming',
    'background model inference', 'remote memory enrichment', 'cloud memory sync']) {
    expect(status.textContent).toContain(path)
  }
  expect(status.textContent).toContain('are disabled')
  expect(status.querySelectorAll('button, input, select, textarea, a').length).toBe(0)
})

test('opening and rerendering candidate status performs no transport or protected storage access', () => {
  const fetcher = vi.fn(() => { throw new Error('Unexpected network dispatch') })
  const database = vi.fn(() => { throw new Error('Unexpected database access') })
  vi.stubGlobal('fetch', fetcher)
  vi.stubGlobal('indexedDB', { open: database })
  const read = vi.spyOn(Storage.prototype, 'getItem')
  const write = vi.spyOn(Storage.prototype, 'setItem')
  native.invoke.mockClear()
  const view = render(<SecondBrainStatus />)
  view.rerender(<SecondBrainStatus />)
  expect(native.invoke).not.toHaveBeenCalled()
  expect(fetcher).not.toHaveBeenCalled()
  expect(database).not.toHaveBeenCalled()
  expect(read).not.toHaveBeenCalled()
  expect(write).not.toHaveBeenCalled()
})

test('availability stays closed without renderer state or a fabricated active scope', () => {
  expect(Object.isFrozen(SECOND_BRAIN_AVAILABILITY)).toBe(true)
  expect(SECOND_BRAIN_AVAILABILITY.access).toBe('unavailable')
  expect(SECOND_BRAIN_AVAILABILITY.encryption).toBe('not-ready')
  expect(SECOND_BRAIN_AVAILABILITY.lock).toBe('locked')
  expect(SECOND_BRAIN_AVAILABILITY.authorizedScope).toBeNull()
  expect(SECOND_BRAIN_AVAILABILITY.semanticSearch).toBe('unavailable')
  expect(SECOND_BRAIN_AVAILABILITY.lexicalFallback).toBe('unavailable-until-native-unlock-and-scope-authorization')
  expect(SECOND_BRAIN_AVAILABILITY.automaticExtraction).toBe('disabled')
  expect(SECOND_BRAIN_AVAILABILITY.automaticContextInjection).toBe('disabled')
  expect(SECOND_BRAIN_AVAILABILITY.modelDreaming).toBe('disabled')
  expect(SECOND_BRAIN_AVAILABILITY.backgroundInference).toBe('disabled')
  expect(SECOND_BRAIN_AVAILABILITY.remoteEnrichment).toBe('disabled')
  expect(SECOND_BRAIN_AVAILABILITY.cloudSync).toBe('disabled')
  expect(SECOND_BRAIN_AVAILABILITY.guiRuntime).toBe('hold')
})
