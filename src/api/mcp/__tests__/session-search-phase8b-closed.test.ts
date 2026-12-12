// @vitest-environment jsdom
import { afterEach, expect, it, vi } from 'vitest'
vi.mock('../../../lib/phase8b-build', () => ({PHASE8B_MANUAL_FIRST:true}))
import { executeSessionSearch } from '../builtin-tools'
import { beginAgentRun, endAgentRun } from '../../agent-context'
import { useChatStore } from '../../../stores/chatStore'

afterEach(() => vi.restoreAllMocks())
it('retains the synthetic candidate history-search closure even with an open run', async () => {
  const run=beginAgentRun({conversationId:'synthetic-run',chatId:'synthetic-run'})
  run.abortSignal=new AbortController().signal
  const check=vi.fn(()=>{throw new Error('A synthetic candidate must never inspect ordinary history authority')})
  run.continuation={model:'synthetic',check}
  const read=vi.spyOn(useChatStore,'getState')
  try {
    expect(await executeSessionSearch({query:'synthetic-marker'},run)).toMatch(/disabled/)
    expect(check).not.toHaveBeenCalled()
    expect(read).not.toHaveBeenCalled()
  } finally {endAgentRun(run)}
})
