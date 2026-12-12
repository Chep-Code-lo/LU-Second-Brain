// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { MemorySettings } from '../MemorySettings'
import { useChatStore } from '../../../stores/chatStore'
import { useCloudAuthStore } from '../../../stores/cloudAuthStore'
import { useMemoryStore, __setMemoryEmbedFn } from '../../../stores/memoryStore'
import { useSettingsStore } from '../../../stores/settingsStore'
import { setRoomMemoryMode, useMemoryBindings } from '../../../lib/memory-policy-session'
import { DEFAULT_SETTINGS } from '../../../lib/constants'
import type { MemoryFile } from '../../../types/agent-mode'

const note = (id: string, scope?: string): MemoryFile => ({id,scope,type:'user',title:id,content:`Synthetic note ${id}`,
  description:'',tags:[],source:'manual',createdAt:1,updatedAt:1})

beforeEach(() => {
  localStorage.clear()
  __setMemoryEmbedFn(async () => [])
  useCloudAuthStore.getState().setSignedOut()
  useMemoryStore.setState({entries:[note('global'),note('a','A'),note('b','B')],activeMemoryOwner:null,memoryCollectionRevision:0})
  useMemoryBindings.setState({rooms:{}})
  useSettingsStore.setState({settings:{...DEFAULT_SETTINGS},personas:[],activePersonaId:undefined})
  useChatStore.setState({activeConversationId:'synthetic',conversations:[{id:'synthetic',model:'fixture',title:'Re-embed test',
    systemPrompt:'',messages:[],createdAt:1,updatedAt:1,memoryScope:'A'}]})
})
afterEach(() => {cleanup();vi.restoreAllMocks();__setMemoryEmbedFn()})

it('keeps transient account revocation sticky throughout the asynchronous re-embed gesture', async () => {
  let release!: () => void
  const pending = new Promise<void>(resolve => {release=resolve})
  let eligible: ((entry:MemoryFile)=>boolean)|undefined
  vi.spyOn(useMemoryStore.getState(),'ensureMemoryEmbeddings').mockImplementation(async (_size,filter) => {
    eligible=filter
    await pending
    return 0
  })
  render(<MemorySettings />)
  fireEvent.click(screen.getByText('Re-embed all'))
  expect(eligible?.(note('global'))).toBe(true)
  await act(async () => {
    useCloudAuthStore.setState({status:'probing',user:null})
    useCloudAuthStore.getState().setSignedOut()
  })
  expect(eligible?.(note('global'))).toBe(false)
  await act(async () => {release();await pending})
  await waitFor(() => expect(screen.getByText('Re-embed all')).toBeTruthy())
  expect(screen.queryByText('Embeddings updated')).toBeNull()
})

it('preserves exact scoped filtering for a bound re-embed gesture', async () => {
  expect(setRoomMemoryMode('synthetic',false)).toBe(true)
  let eligible: ((entry:MemoryFile)=>boolean)|undefined
  vi.spyOn(useMemoryStore.getState(),'ensureMemoryEmbeddings').mockImplementation(async (_size,filter) => {
    eligible=filter
    expect(filter?.(note('a','A'))).toBe(true)
    expect(filter?.(note('b','B'))).toBe(false)
    expect(filter?.(note('global'))).toBe(false)
    return 0
  })
  render(<MemorySettings />)
  fireEvent.click(screen.getByText('Re-embed all'))
  await waitFor(() => expect(screen.getByText('Embeddings updated')).toBeTruthy())
  // The per-gesture capability is closed even after a successful completion.
  expect(eligible?.(note('a','A'))).toBe(false)
})
