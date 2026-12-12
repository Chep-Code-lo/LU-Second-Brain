import { describe, it, expect, vi, afterEach } from 'vitest'
import { executeParallel, resultFailed, type ExecutorOptions, type ExecutorRuntime } from '../tool-executor'
import { raceWithToolTimeout, ToolTimeoutError } from '../../../lib/tool-timeout'
import { codexStallVerdict } from '../../../hooks/codex/stall-verdict'
import { createRejectionFence, successfulToolRound } from '../../../lib/post-rejection'
import { codingRejectedCallNote, REJECTED_CALL_FOR_MODEL } from '../../../lib/rejected-call'
import { planNudgeDue } from '../../../lib/plan-gate'

const req = (id: string, toolName = 'lab_status') => ({ id, toolName, args: {} })
const runtime = (extra: Partial<ExecutorRuntime> = {}): ExecutorRuntime => ({
  getTool: () => ({ name: 'lab_status', inputSchema: { type: 'object', properties: {} } }),
  execute: vi.fn(async () => '{"session_id":"fixture"}'), awaitApproval: vi.fn(async () => false), ...extra,
})
const serial = { serialStopOnRejection: true } as ExecutorOptions
afterEach(() => vi.useRealTimers())

describe('Post-Rejection production boundaries', () => {
  it('R06/R07/R09 blocks same-batch siblings including pre-dispatch IO', async () => {
    let answer!: (allow: boolean) => void
    const beforeDispatch = vi.fn(async () => {})
    const rt = runtime({ awaitApproval: vi.fn(() => new Promise<boolean>(r => { answer = r })) })
    const work = executeParallel([req('a'), req('b', 'file_write')], rt, { ...serial, beforeDispatch } as ExecutorOptions)
    await vi.waitFor(() => expect(answer).toBeTypeOf('function'))
    expect(rt.awaitApproval).toHaveBeenCalledTimes(1)
    expect(rt.execute).not.toHaveBeenCalled()
    answer(false)
    const out = await work
    expect(rt.execute).not.toHaveBeenCalled()
    expect(beforeDispatch).not.toHaveBeenCalled()
    expect(out[1]).toMatchObject({ status: 'rejected', outcome: 'blocked_after_terminal', originatingCallId: 'a', dispatchStarted: false })
  })
  it('R03/R04 terminal context suppresses stall and plan nudges', () => {
    expect(codexStallVerdict('I will ask you. Please provide your next instruction.', '', { terminal: true }).nudgeWorthy).toBe(false)
    expect(planNudgeDue({ rounds: 3, todos: [], alreadyNudged: false, readOnly: false, reviewMode: false, terminal: true })).toBe(false)
  })
  it('R22 timeout has typed provenance and compatible message', async () => {
    const error = await raceWithToolTimeout('lab_status', 1, () => new Promise(() => {})).catch(e => e)
    expect(error).toBeInstanceOf(ToolTimeoutError)
    expect(error.message).toBe('Tool execution timed out: lab_status (0s)')
    const out = await executeParallel([req('a')], runtime({ awaitApproval: async () => true, execute: async () => { throw error } }), serial)
    expect(out[0]).toMatchObject({ status: 'failed', outcome: 'timed_out', dispatchStarted: true })
  })
  it('R10/R12 Error text is not user denial or successful progress', async () => {
    const rt = runtime({ awaitApproval: async () => true, execute: vi.fn(async () => 'Error: rejected fixture') })
    const out = await executeParallel([req('a'), req('b')], rt, serial)
    expect(rt.execute).toHaveBeenCalledTimes(2)
    expect(out[0].status).toBe('completed')
    expect(resultFailed(out[0])).toBe(true)
    expect(out[0]).toMatchObject({ outcome: 'execution_error' })
  })
  it('R24/R25 preserves completed and cached prefix; skips cache lookups after denial', async () => {
    const lookupCache = vi.fn((r) => r.id === 'cache' ? 'old evidence' : undefined)
    const rt = runtime({ lookupCache, awaitApproval: vi.fn(async r => r.id !== 'deny') })
    const out = await executeParallel([req('done'), req('cache'), req('deny'), req('tail')], rt, serial)
    expect(out.map(r => r.status)).toEqual(['completed', 'cached', 'rejected', 'rejected'])
    expect(rt.execute).toHaveBeenCalledTimes(1)
    expect(lookupCache).toHaveBeenCalledTimes(3)
    expect(out[3]).toMatchObject({ outcome: 'blocked_after_terminal', originatingCallId: 'deny' })
  })
  it('R20 leaves default callers parallel and independent after rejection', async () => {
    const rt = runtime({ awaitApproval: async r => r.id === 'b' })
    const out = await executeParallel([req('a'), req('b')], rt)
    expect(out.map(r => r.status)).toEqual(['rejected', 'completed'])
    expect(rt.execute).toHaveBeenCalledTimes(1)
  })
})

describe('Additional post-rejection outcomes and races', () => {
  it('R21 deny, unknown and abort are distinguished without error text matching', async () => {
    const denied = await executeParallel([req('a')], runtime({ denialOutcome: () => 'user_denied' }), serial)
    const unknown = await executeParallel([req('b')], runtime(), serial)
    const ac = new AbortController(); ac.abort()
    const aborted = await executeParallel([req('c')], runtime(), { ...serial, abortSignal: ac.signal })
    expect([denied[0].outcome, unknown[0].outcome, aborted[0].outcome]).toEqual(['user_denied', 'rejection_unknown', 'aborted_before_dispatch'])
  })
  it('R23 approval true after Stop cannot dispatch', async () => {
    const ac = new AbortController()
    const rt = runtime({ awaitApproval: async () => { ac.abort(); return true } })
    const out = await executeParallel([req('a')], rt, { ...serial, abortSignal: ac.signal })
    expect(rt.execute).not.toHaveBeenCalled()
    expect(out[0].outcome).toBe('aborted_before_dispatch')
  })
  it('R23/R27 abort while running preserves prefix and ignores late tool completion', async () => {
    const ac = new AbortController()
    let finish!: (s: string) => void
    const rt = runtime({ awaitApproval: async () => true, execute: vi.fn(async (_name, _args, run) => {
      void run
      return new Promise<string>(r => { finish = r })
    }) })
    const work = executeParallel([req('a'), req('tail')], rt, { ...serial, abortSignal: ac.signal })
    await vi.waitFor(() => expect(finish).toBeTypeOf('function'))
    ac.abort()
    const out = await work
    expect(out[0]).toMatchObject({ status: 'rejected', outcome: 'aborted_while_running', dispatchStarted: true })
    finish('late success')
    await Promise.resolve()
    expect(out[0].status).toBe('rejected')
    expect(rt.execute).toHaveBeenCalledTimes(1)
    expect(codingRejectedCallNote(out[0])).toContain('effects may already have occurred')
  })
  it('R16/R23 monotonic fence callbacks cannot stop a different owner', async () => {
    let owner = 'old'; const stopped: string[] = []
    const fence = createRejectionFence(() => { if (owner === 'old') stopped.push(owner) })
    const results = await executeParallel([req('a'), req('b')], runtime(), serial)
    owner = 'new'
    fence.latch(results[0]); fence.latch(results[1]); fence.latch({ ...results[0], id: 'late' })
    expect(fence.terminal?.id).toBe('a')
    expect(stopped).toEqual([])
  })
  it('R26 latches before audit failure and returns balanced ordered results', async () => {
    let fenced = false
    const rt = runtime({ recordAudit: e => { if (e.kind === 'complete') { expect(fenced).toBe(true); throw Error('fixture audit failure') } } })
    const out = await executeParallel([req('a'), req('b')], rt, { ...serial, onTerminal: () => { fenced = true } })
    expect(out).toHaveLength(2)
    expect(out[0].auditError).toContain('fixture audit failure')
    expect(out[1].outcome).toBe('blocked_after_terminal')
    expect(rt.execute).not.toHaveBeenCalled()
  })
  it('R04/R25 progress uses successful completed work only, never cached/rejected/failed', async () => {
    const out = await executeParallel([req('a')], runtime(), serial)
    expect(successfulToolRound(out)).toBe(false)
    expect(successfulToolRound([{ ...out[0], status: 'cached', result: 'data' }])).toBe(false)
    expect(successfulToolRound([{ ...out[0], status: 'completed', result: 'Error: failed' }])).toBe(false)
    expect(successfulToolRound([{ ...out[0], status: 'completed', result: 'real data' }, ...out])).toBe(true)
  })
  it('R10 forged timeout message is execution_error, not timed_out', async () => {
    const out = await executeParallel([req('a')], runtime({ awaitApproval: async () => true, execute: async () => { throw Error('Tool execution timed out: lab_status (0s)') } }), serial)
    expect(out[0].outcome).toBe('execution_error')
  })
  it('R20 keeps legacy shared rejection wording unchanged', () => {
    expect(REJECTED_CALL_FOR_MODEL).toContain('tools are still')
    expect(codingRejectedCallNote({ outcome: 'user_denied' })).toContain('current turn has stopped')
  })
  it('R22 deadline aborts before rejection and clears timer/listeners after completion', async () => {
    vi.useFakeTimers()
    const ac = new AbortController()
    const add = vi.spyOn(ac.signal, 'addEventListener'), remove = vi.spyOn(ac.signal, 'removeEventListener')
    let toolSignal!: AbortSignal
    const work = raceWithToolTimeout('lab_status', 100, signal => { toolSignal = signal; return new Promise(() => {}) }, ac.signal).catch(e => e)
    await vi.advanceTimersByTimeAsync(100)
    const err = await work
    expect(err).toBeInstanceOf(ToolTimeoutError)
    expect(toolSignal.aborted).toBe(true)
    expect(err.message).toBe('Tool execution timed out: lab_status (0s)')
    expect(remove).toHaveBeenCalledWith('abort', add.mock.calls[0][1])
    expect(vi.getTimerCount()).toBe(0)
    expect(await raceWithToolTimeout('lab_status', 100, async () => 'fast')).toBe('fast')
    expect(vi.getTimerCount()).toBe(0)
  })
  it('R23 Stop wins over timeout attribution when run abort arrives first', async () => {
    vi.useFakeTimers()
    const ac = new AbortController()
    const work = executeParallel([req('a'), req('b')], runtime({ awaitApproval: async () => true, execute: async () => raceWithToolTimeout('lab_status', 50, () => new Promise(() => {}), ac.signal) }), { ...serial, abortSignal: ac.signal })
    await vi.advanceTimersByTimeAsync(0)
    ac.abort()
    const out = await work
    expect(out[0].outcome).toBe('aborted_while_running')
    await vi.advanceTimersByTimeAsync(50)
    expect(out[0].outcome).toBe('aborted_while_running')
    expect(vi.getTimerCount()).toBe(0)
  })
  it('R12 completed payload with word rejected is not terminal', async () => {
    const terminal = vi.fn()
    const out = await executeParallel([req('a'), req('b')], runtime({ awaitApproval: async () => true, execute: async () => 'record: rejected' }), { ...serial, onTerminal: terminal })
    expect(out.map(r => r.status)).toEqual(['completed', 'completed'])
    expect(terminal).not.toHaveBeenCalled()
  })
})

describe('Positive scheduling and validation controls', () => {
  it('R23 timeout first stays timed_out when Stop later rejects the next approval', async () => {
    vi.useFakeTimers()
    const ac = new AbortController()
    let answer!: (allow: boolean) => void
    const rt = runtime({
      awaitApproval: async r => r.id === 'a' ? true : new Promise<boolean>(resolve => { answer = resolve }),
      execute: vi.fn(async () => raceWithToolTimeout('lab_status', 50, () => new Promise(() => {}), ac.signal)),
    })
    const work = executeParallel([req('a'), req('b'), req('c')], rt, { ...serial, abortSignal: ac.signal })
    await vi.advanceTimersByTimeAsync(50)
    expect(answer).toBeTypeOf('function')
    ac.abort(); answer(false)
    const out = await work
    expect(out.map(r => r.outcome)).toEqual(['timed_out', 'aborted_before_dispatch', 'blocked_after_terminal'])
    expect(rt.execute).toHaveBeenCalledTimes(1)
    expect(vi.getTimerCount()).toBe(0)
  })
  it('R22/R23 cancellation response winning Promise.race still carries deadline provenance', async () => {
    vi.useFakeTimers()
    let deadline: ToolTimeoutError | undefined
    const outPromise = executeParallel([req('a')], runtime({
      awaitApproval: async () => true,
      executionTimeout: () => deadline,
      execute: async () => raceWithToolTimeout('lab_status', 50, signal => new Promise(resolve => {
        signal.addEventListener('abort', () => resolve('Cancelled: fixture'), { once: true })
      }), undefined, error => { deadline = error }),
    }), serial)
    await vi.advanceTimersByTimeAsync(50)
    const out = await outPromise
    expect(deadline).toBeInstanceOf(ToolTimeoutError)
    expect(out[0].status).toBe('failed')
    expect(out[0].outcome).toBe('timed_out')
    expect(resultFailed(out[0])).toBe(true)
    expect(successfulToolRound(out)).toBe(false)
    expect(vi.getTimerCount()).toBe(0)
  })
  it('R07 Run preserves serial input order and snapshots after permission', async () => {
    const events: string[] = []
    const out = await executeParallel([req('a'), req('b')], runtime({ awaitApproval: async r => { events.push(`ask:${r.id}`); return true }, execute: async () => { events.push('execute'); return 'done' } }), { ...serial, beforeDispatch: async r => { events.push(`snapshot:${r.id}`) } })
    expect(events).toEqual(['ask:a', 'snapshot:a', 'execute', 'ask:b', 'snapshot:b', 'execute'])
    expect(out.every(r => r.status === 'completed')).toBe(true)
  })
  it('R19 invalid schema cannot reach approval or execution', async () => {
    const rt = runtime({ getTool: () => ({ name: 'lab_status', inputSchema: { type: 'object', properties: { target: { type: 'string' } }, required: ['target'] } }) })
    const out = await executeParallel([req('a')], rt, serial)
    expect(out[0]).toMatchObject({ status: 'failed', schemaValidated: false, dispatchStarted: false })
    expect(rt.awaitApproval).not.toHaveBeenCalled()
    expect(rt.execute).not.toHaveBeenCalled()
  })
  it('R24 denial at end does not erase completed prefix and has one terminal notification', async () => {
    const terminal = vi.fn()
    const rt = runtime({ awaitApproval: async r => r.id === 'a' })
    const out = await executeParallel([req('a'), req('b')], rt, { ...serial, onTerminal: terminal })
    expect(out.map(r => r.status)).toEqual(['completed', 'rejected'])
    expect(out[0].result).toContain('session_id')
    expect(terminal).toHaveBeenCalledTimes(1)
  })
})
