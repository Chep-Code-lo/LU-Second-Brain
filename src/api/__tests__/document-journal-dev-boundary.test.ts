import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { Connect } from 'vite'
import { createLocalApiGuard } from '../../../dev-server/guard'
import { registerRemoteStubs } from '../../../dev-server/remote-stubs'
import { anfrage, sammleRouten } from '../../../dev-server/__tests__/echte-anfrage'

const fixture = vi.hoisted(() => ({ native: false, invoke: vi.fn() }))
vi.mock('../in-tauri', () => ({ isTauri: () => fixture.native }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: (...args: unknown[]) => fixture.invoke(...args) }))

import { backendCall } from '../backend'

const routes = sammleRouten(registerRemoteStubs)
const error = 'This needs the installed desktop app. The plain vite dev server has no Rust backend.'
const cases = [
  ['read_document_journal', '/local-api/read-document-journal'],
  ['replace_document_journal', '/local-api/replace-document-journal'],
] as const

function guarded(path: string): Connect.NextHandleFunction {
  const handler = routes.get(path)
  if (!handler) throw new Error(`Missing journal dev route: ${path}`)
  const guard = createLocalApiGuard(5273)
  return (req, res, next) => guard(req, res, () => handler(req, res, next))
}

beforeEach(() => {
  fixture.native = false
  fixture.invoke.mockReset()
})
afterEach(() => vi.unstubAllGlobals())

describe.each(cases)('%s stays native-only in browser development', (command, path) => {
  it('maps the real backendCall to that HTTP 501 and surfaces the desktop requirement', async () => {
    const fetchMock = vi.fn(async (input: string, options: RequestInit) => {
      expect(input).toBe(path)
      const response = await anfrage(guarded(input), {
        method: options.method, headers: options.headers as Record<string, string>, body: options.body as string,
      })
      return new Response(response.text, { status: response.status })
    })
    vi.stubGlobal('fetch', fetchMock)
    await expect(backendCall(command, { scope: 'synthetic-room', generation: 1 })).rejects.toThrow(error)
    expect(fetchMock).toHaveBeenCalledExactlyOnceWith(path, expect.objectContaining({ method: 'POST' }))
    expect(fixture.invoke).not.toHaveBeenCalled()
  })

  it('preserves a native authority denial without a browser fallback', async () => {
    fixture.native = true
    fixture.invoke.mockRejectedValue(new Error('Native journal identity unavailable'))
    const fetchMock = vi.fn()
    vi.stubGlobal('fetch', fetchMock)
    const args = { scope: 'synthetic-room', generation: 1 }
    await expect(backendCall(command, args)).rejects.toThrow('Native journal identity unavailable')
    expect(fixture.invoke).toHaveBeenCalledExactlyOnceWith(command, args)
    expect(fetchMock).not.toHaveBeenCalled()
  })
})
