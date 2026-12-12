// @vitest-environment jsdom
import { beforeEach, afterEach, expect, test, vi } from 'vitest'
import template from '../../../src-tauri/memory-pilot/ui/inspector.html?raw'
import { bindInspector } from '../../../src-tauri/memory-pilot/ui/inspector.js'

const element = (id: string) => document.getElementById(id) as HTMLButtonElement
const click = async (id: string) => {
  element(id).click()
  await Promise.resolve()
  await Promise.resolve()
}
const item = {
  id: 'synthetic-1', revision: 3, class: 'decision', status: 'verified',
  content: '<b>fixture only</b>', topic: 'editor', score: 98, scope: {project: 'alpha'},
  source: 'chat/alpha-a/msg/1', reasons: ['verified','lexical match'], pinned: false,
}
let cleanup: (() => Promise<unknown>) | undefined
beforeEach(() => {
  document.body.innerHTML = new DOMParser().parseFromString(template,'text/html').body.innerHTML
})
afterEach(async () => {await cleanup?.(); cleanup = undefined})
test('renders budget, lineage and scores as text and binds mutations to revision', async () => {
  const invoke = vi.fn(async (name: string, _args: Record<string, unknown>) => {
    if (name === 'chat_open') return {generation: 1}
    if (name === 'chat_search') return {evidence:[item],budget:1024,used:370,exclusion:null}
    return null
  })
  cleanup = bindInspector(document,invoke)
  await click('approve'); await click('search')
  expect(element('notice').textContent).toContain('370 / 1024')
  expect(element('records').textContent).toContain('chat/alpha-a/msg/1')
  expect(element('records').textContent).toContain('Score 98')
  expect(element('records').querySelector('b')).toBeNull()
  const pin = Array.from(element('records').querySelectorAll('button')).find(x=>x.textContent==='Pin')!
  pin.click()
  expect(invoke).toHaveBeenCalledWith('chat_pin',{lease:{generation:1},id:'synthetic-1',revision:3,pinned:true})
})
test('discards delayed search output when switching rooms', async () => {
  let resolve!: (value: unknown) => void
  const invoke = vi.fn(async (name: string) => name === 'chat_open' ? {generation: 1} :
    name === 'chat_search' ? new Promise(r=>{resolve=r}) : null)
  cleanup = bindInspector(document,invoke)
  await click('approve'); await click('search')
  element('room').dispatchEvent(new Event('change'))
  resolve({evidence:[item],used:370,budget:1024}); await Promise.resolve(); await Promise.resolve()
  expect((element('controls') as unknown as HTMLFieldSetElement).disabled).toBe(true)
  expect(element('records').textContent).toBe('')
  expect(invoke).toHaveBeenCalledWith('memory_lock',{})
})
test('confirms a selected pending revision and clears output when disabled', async () => {
  const invoke=vi.fn(async (name:string,_args:Record<string,unknown>)=> name==='chat_open'?{generation:2}:
    name==='chat_queue'?[{...item,status:'pending'}]:name==='chat_confirm'?item:null)
  cleanup=bindInspector(document,invoke); await click('approve');await click('review')
  const confirm=Array.from(element('records').querySelectorAll('button')).find(b=>b.textContent==='Confirm')!
  confirm.click();await Promise.resolve()
  expect(invoke).toHaveBeenCalledWith('chat_confirm',{lease:{generation:2},id:item.id,revision:3})
  await click('disable');expect(element('records').textContent).toBe('')
  expect(invoke).toHaveBeenCalledWith('chat_enable',{enabled:false,lease:{generation:2}})
})
test('read-only grant disables remembering and denial displays no evidence',async()=>{
  cleanup=bindInspector(document,async command=>{
    if(command==='chat_open')return {generation:3}
    if(command==='chat_search')throw new Error('memory disabled for this conversation')
    return null
  })
  await click('approve');expect(element('remember').disabled).toBe(true)
  await click('search');expect(element('notice').textContent).toContain('memory disabled')
  expect(element('records').children).toHaveLength(0)
})
