import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const fixture = vi.hoisted(() => ({ native: false, invoke: vi.fn() }))
vi.mock('../in-tauri', () => ({ isTauri: () => fixture.native }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: (...args: unknown[]) => fixture.invoke(...args) }))

import { localFetch } from '../backend'

const url = 'http://127.0.0.1:8128/v1/embeddings'
const fetchMock = vi.fn()
beforeEach(() => {
  fixture.native = false
  fixture.invoke.mockReset()
  fetchMock.mockReset()
  vi.stubGlobal('fetch', fetchMock)
})
afterEach(() => vi.unstubAllGlobals())

describe('strict bundled embedding transport', () => {
  it('uses real fetch with redirects refused and credentials omitted in development', async () => {
    fetchMock.mockResolvedValue(new Response('{}'))
    const controller = new AbortController()
    await localFetch(url, { method: 'POST', body: 'synthetic evidence', signal: controller.signal, bundledEmbeddingOnly: true })
    expect(fetchMock).toHaveBeenCalledOnce()
    expect(fetchMock).toHaveBeenCalledWith(url, expect.objectContaining({
      method: 'POST', body: 'synthetic evidence', signal: controller.signal, credentials: 'omit', redirect: 'error',
    }))
  })

  it.each([
    ['http://example.invalid:8128/v1/embeddings', 'POST'],
    ['http://localhost:8128/v1/embeddings', 'POST'],
    ['http://127.0.0.1:8128/v1/chat/completions', 'POST'],
    [url + '?redirect=1', 'POST'],
    [url, 'GET'],
  ])('rejects a different endpoint or method before transport (%s %s)', async (endpoint, method) => {
    await expect(localFetch(endpoint, { method, body: 'synthetic evidence', bundledEmbeddingOnly: true })).rejects.toThrow(/exact local POST endpoint/)
    expect(fetchMock).not.toHaveBeenCalled()
    expect(fixture.invoke).not.toHaveBeenCalled()
  })

  it('requests native process validation in Tauri without a renderer fallback', async () => {
    fixture.native = true
    fixture.invoke.mockResolvedValue('{}')
    await localFetch(url, { method: 'POST', body: 'synthetic evidence', bundledEmbeddingOnly: true })
    expect(fixture.invoke).toHaveBeenCalledWith('proxy_localhost', expect.objectContaining({ url, method: 'POST', bundledEmbeddingOnly: true }))
    expect(fetchMock).not.toHaveBeenCalled()
  })

  it('never retries a native refusal or transport failure with direct fetch', async () => {
    fixture.native = true
    fixture.invoke.mockRejectedValue(new Error('Bundled embedding process is not running.'))
    await expect(localFetch(url, { method: 'POST', body: 'synthetic evidence', bundledEmbeddingOnly: true })).rejects.toThrow(/not running/)
    expect(fixture.invoke).toHaveBeenCalledOnce()
    expect(fetchMock).not.toHaveBeenCalled()
  })

  it('rejects an already cancelled request before native or renderer transport', async () => {
    fixture.native = true
    const controller = new AbortController()
    controller.abort()
    await expect(localFetch(url, { method: 'POST', signal: controller.signal, bundledEmbeddingOnly: true })).rejects.toThrow()
    expect(fixture.invoke).not.toHaveBeenCalled()
    expect(fetchMock).not.toHaveBeenCalled()
  })
})
