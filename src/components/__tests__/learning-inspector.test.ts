// @vitest-environment jsdom
import {afterEach,beforeEach,expect,test,vi} from 'vitest'
import template from '../../../src-tauri/memory-pilot/ui/inspector.html?raw'
import {bindInspector} from '../../../src-tauri/memory-pilot/ui/inspector.js'
const get = (id:string) => document.getElementById(id) as HTMLInputElement
let lock:(()=>Promise<unknown>)|undefined
const settle=async()=>{for(let i=0;i<8;i++)await Promise.resolve()}
const click=async(id:string)=>{get(id).click();await settle()}
beforeEach(()=>{document.body.innerHTML=new DOMParser().parseFromString(template,'text/html').body.innerHTML})
afterEach(async()=>{await lock?.()})
const panel={owner:'synthetic',scope:{project:'pilot'},mode:'review',events:[{
  id:'event-one',revision:3,state:'pending',input:{topic:'Study method',kind:'preference',statement:'<i>example</i>'},
  source:{role:'user',room:'alpha-a',id:'msg-one',revision:1,digest:'fixture-digest'},verification:'unverified',versions:[],audit:[]
}]}
test('learning requires a distinct opt-in and only shows the authorized room',async()=>{
  const invoke=vi.fn(async(name:string,_args:Record<string,unknown>)=>name==='chat_open'?{generation:1}:panel)
  lock=bindInspector(document,invoke);await click('approve')
  expect(get('learning').hidden).toBe(true)
  get('learnOpt').checked=true;get('index').checked=true;await click('approve')
  expect(invoke).toHaveBeenCalledWith('chat_open',expect.objectContaining({learning:true,index:true,room:'alpha-a'}))
  expect(get('learning').hidden).toBe(false);expect(get('records').textContent).toContain('fixture-digest')
  expect(get('records').querySelector('i')).toBeNull()
  expect(get('notice').textContent).toContain('pilot')
  get('eventFilter').value='rejected';get('eventFilter').dispatchEvent(new Event('change'));await settle()
  expect(get('records').children.length).toBe(0)
})
test('review sends CAS and preserves the idempotency key across a failed submit',async()=>{
  const keys:unknown[]=[]
  const invoke=vi.fn(async(name:string,args:Record<string,unknown>)=>{
    if(name==='chat_open')return {generation:2}
    if(name==='learning_submit'){keys.push(args.key);throw Error('fixture interruption')}
    return panel
  })
  lock=bindInspector(document,invoke);get('learnOpt').checked=true;get('index').checked=true;await click('approve')
  const reject=Array.from(get('records').querySelectorAll('button')).find(b=>b.textContent==='Reject candidate')!
  reject.click();await settle()
  expect(invoke).toHaveBeenCalledWith('learning_review',{lease:{generation:2},id:'event-one',revision:3,accept:false})
  get('learnTopic').value='Reading';get('learnText').value='Parallel examples'
  await click('learnSubmit');await click('learnSubmit')
  expect(keys.length).toBe(2);expect(typeof keys[0]).toBe('string');expect(keys[0]).toEqual(keys[1])
  get('room').dispatchEvent(new Event('change'));expect(get('learning').hidden).toBe(true);expect(get('learnText').value).toBe('')
})
test('late learning history is discarded after a change to privacy or room',async()=>{
  let finish!: (v:unknown)=>void
  lock=bindInspector(document,async name=>name==='chat_open'?{generation:3}:name==='learning_panel'?new Promise(r=>{finish=r}):null)
  get('learnOpt').checked=true;get('index').checked=true;await click('approve')
  get('room').value='private';get('room').dispatchEvent(new Event('change'));finish(panel);await settle()
  expect(get('records').textContent).toBe('');expect(get('learning').hidden).toBe(true)
})
