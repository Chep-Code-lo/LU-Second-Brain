// @vitest-environment jsdom
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import html from '../../../src-tauri/memory-pilot/ui/dashboard.html?raw';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
const css = readFileSync(resolve('src-tauri/memory-pilot/ui/dashboard.css'), 'utf8');
import { bindDashboard } from '../../../src-tauri/memory-pilot/ui/dashboard.js';
import { createClient } from '../../../src-tauri/memory-pilot/ui/dashboard-client.js';
let app: ReturnType<typeof bindDashboard> | undefined;
const el = (id: string) => document.getElementById(id)!;
const buttons = () => Array.from(document.querySelectorAll<HTMLButtonElement>('button'));
const button = (name: string) => buttons().find(n => n.textContent === name)!;
const settle = async () => {
  for (let i = 0; i < 40; i++) await Promise.resolve();
};
const click = async (name: string) => {
  button(name).click();
  await settle();
};
const def = {
  owner: 'owner-A',
  room: 'alpha-a',
  scope: {
    kind: 'project',
    project: 'pilot'
  },
  generation: 1,
  remainingMs: 60000,
  schema: 5,
  fts: true,
  private: false,
  purposes: {
    memory: true,
    index: true,
    learn: true,
    dream: true,
    library: true
  }
};
beforeEach(() => {
  document.body.innerHTML = new DOMParser().parseFromString(html, 'text/html').body.innerHTML;
  document.documentElement.dataset.theme = 'dark';
});
afterEach(async () => {
  await app?.dispose();
  app = undefined;
  vi.useRealTimers();
});
type Args = Record<string, unknown>;
function setup(overrides: Record<string, (v: Args) => unknown> = {}) {
  const fixtures: Record<string, unknown> = {
    chat_open: {
      token: 'opaque-fixture-only',
      generation: 1
    },
    dashboard_session: def,
    dashboard_overview: {
      memories: 7,
      learning: {
        confirmed: 1,
        pending: 2,
        conflicts: 0,
        experiences: 1
      },
      library: {
        nodes: 3,
        edges: 1,
        documents: 1
      },
      dream: [['paused', '1']]
    },
    dashboard_feed: {
      rows: [],
      head: 'head',
      next: null
    },
    learning_panel: {
      mode: 'review',
      events: []
    },
    dashboard_memories: {
      rows: [],
      head: 'head',
      next: null
    },
    dream_panel: {
      mode: 'manual',
      task: 'summary',
      interval: 60000,
      next: 0,
      budget: {
        workers: 1,
        records: 128,
        candidates: 50,
        milliseconds: 60000
      },
      jobs: [],
      proposals: []
    },
    graph_search: [],
    library_files: ['atlas.md'],
    library_list: {
      documents: [],
      bytes: 0
    },
    memory_lock: null,
    chat_cancel: null
  };
  const invoke = vi.fn(async (k: string, args: Args) => overrides[k] ? await overrides[k](args) : fixtures[k]);
  app = bindDashboard(document, invoke);
  return invoke;
}
async function approve() {
  app!.go('privacy');
  for (const cb of document.querySelectorAll<HTMLInputElement>('#content input[type=checkbox]')) {
    cb.checked = true;
    cb.dispatchEvent(new Event('change'));
  }
  await click('Request native approval');
}
test('overview uses native counts, independent purposes and local navigation', async () => {
  const invoke = setup({
    dashboard_overview: () => ({
      memories: 17,
      learning: null,
      dream: null,
      library: null
    })
  });
  await approve();
  app!.go('overview');
  await settle();
  expect(el('content').textContent).toContain('17');
  expect(el('content').textContent).toContain('Permission required');
  expect(el('content').textContent).not.toContain('opaque-fixture-only');
  app!.go('health');
  await settle();
  expect(el('content').textContent).toContain('HOLD');
  el('back').click();
  await settle();
  expect(el('title').textContent).toBe('Overview');
  expect(invoke.mock.calls.filter(([cmd]) => cmd === 'chat_open')).toHaveLength(1);
});
test('v5 backup and model settings are inert when locked', async () => {
  const invoke = setup();
  app!.go('backup');
  await settle();
  expect(button('Restore').disabled).toBe(true);
  expect(el('content').textContent).toContain('v5');
  app!.go('settings');
  await settle();
  expect(el('content').textContent).toContain('NOT_CONFIGURED');
  expect(invoke.mock.calls).toHaveLength(0);
  app!.go('graph');
  await settle();
  expect(el('content').textContent).toContain('Authorization required');
  expect(invoke.mock.calls).toHaveLength(0);
});
test('lock and navigation discard late protected responses and metrics', async () => {
  let deliver: (v: unknown) => void = () => {};
  const invoke = setup({
    dashboard_memories: () => new Promise(resolve => {
      deliver = resolve;
    })
  });
  await approve();
  app!.go('memory');
  await settle();
  await app!.lock();
  deliver({
    rows: [{
      id: 'stale',
      title: 'previous-owner-only'
    }],
    head: 'old',
    next: null
  });
  await settle();
  expect(document.body.textContent).not.toContain('previous-owner-only');
  expect(el('content').textContent).toContain('Authorization required');
  expect(invoke.mock.calls.some(([cmd]) => cmd === 'chat_cancel')).toBe(true);
});
test('memory details, revision actions and proposed corrections use native CAS', async () => {
  const invoke = setup({
    dashboard_memory: () => ({
      id: 'm',
      revision: 4,
      title: 'Color',
      content: 'Amber',
      class: 'decision',
      status: 'verified',
      editable: true,
      sources: [['src', 1, 'hash']],
      versions: [[4, 1]]
    })
  });
  await approve();
  app!.go('memory', {
    id: 'm',
    revision: 4
  });
  await settle();
  expect(el('content').textContent).toContain('hash');
  const edit = document.querySelector('textarea')!;
  edit.value = 'Blue';
  await click('Submit correction for review');
  expect(invoke).toHaveBeenCalledWith('chat_correct', expect.objectContaining({
    id: 'm',
    revision: 4,
    content: 'Blue'
  }));
  expect(el('title').textContent).toBe('Review Center');
});
test('review renders evidence as inert text and propagates stale decisions', async () => {
  const input = {
    kind: 'hypothesis',
    topic: 'Study',
    statement: '<em>synthetic</em>'
  };
  const invoke = setup({
    dashboard_feed: () => ({
      rows: [{
        id: 'evt',
        channel: 'learning',
        revision: 3,
        action: 'hypothesis',
        label: 'Study',
        state: 'pending',
        source: 's'
      }],
      head: 'head',
      next: null
    }),
    dashboard_learning: () => ({
      id: 'evt',
      revision: 3,
      input,
      verification: 'unverified',
      source: {
        id: 's',
        digest: 'fakehash'
      }
    }),
    learning_review: () => {
      throw Error('stale review');
    }
  });
  await approve();
  app!.go('review');
  await settle();
  await click('Inspect and review');
  expect(el('content').textContent).toContain('<em>synthetic</em>');
  expect(el('content').querySelector('em')).toBeNull();
  await click('Confirm');
  expect(invoke).toHaveBeenCalledWith('learning_review', expect.objectContaining({
    revision: 3,
    id: 'evt',
    accept: true
  }));
  expect(el('content').textContent).toContain('Record changed');
});
test('experience data and feedback remain reviewed records without execution', async () => {
  setup({
    learning_panel: () => ({
      mode: 'review',
      events: [{
        id: 'obs',
        revision: 2,
        state: 'confirmed',
        verification: 'user-confirmed',
        input: {
          kind: 'experience',
          topic: 'Example',
          statement: 'Recorded outcome',
          observation: {
            problem: 'Cold start',
            possible_cause: 'Cache',
            validation: 'Measured locally'
          }
        },
        source: {
          id: 'm',
          revision: 1
        },
        audit: []
      }]
    })
  });
  await approve();
  app!.go('experiences');
  await settle();
  expect(el('content').textContent).toContain('Measured locally');
  expect(el('content').textContent).toContain('Possible cause');
  expect(buttons().some(b => /execute solution/i.test(b.textContent || ''))).toBe(false);
});
test('graph expansion enforces client bounds and document import remains catalog-only', async () => {
  const invoke = setup({
    graph_node: () => ({
      id: 'n',
      revision: 1,
      label: 'Java',
      kind: 'technology',
      sense: 'language',
      sources: [],
      edges: []
    }),
    graph_walk: () => ({
      nodes: [{
        id: 'n',
        label: 'Java',
        kind: 'technology'
      }],
      edges: []
    })
  });
  await approve();
  app!.go('graph', {
    id: 'n',
    depth: 2
  });
  await settle();
  expect(invoke).toHaveBeenCalledWith('graph_walk', expect.objectContaining({
    limits: {
      depth: 2,
      nodes: 64,
      edges: 128,
      items: 12,
      budget: 4096
    }
  }));
  app!.go('documents');
  await settle();
  expect(document.querySelector('input[type=file]')).toBeNull();
  await click('Import or update');
  expect(invoke).toHaveBeenCalledWith('library_import', expect.objectContaining({
    file: 'atlas.md',
    expected: 0
  }));
});
test('Dreaming resume uses the job revision and performance counts local requests', async () => {
  const invoke = setup({
    dream_panel: () => ({
      mode: 'manual',
      task: 'summary',
      interval: 60000,
      budget: {},
      jobs: [{
        id: 'job',
        revision: '4',
        task: 'summary',
        state: 'paused',
        reason: 'foreground',
        processed: 2,
        generated: 0
      }],
      proposals: []
    })
  });
  await approve();
  app!.go('dreaming');
  await settle();
  await click('Resume');
  expect(invoke).toHaveBeenCalledWith('dream_control', expect.objectContaining({
    id: 'job',
    revision: 4,
    action: 'resume'
  }));
  app!.go('performance');
  await settle();
  expect(el('content').textContent).toContain('dream_control');
  expect(el('content').textContent).toContain('Historical synthetic benchmark');
});
test('expiry clears authority without renewing; unknown operations never dispatch', async () => {
  vi.useFakeTimers();
  const invoke = vi.fn(async (k: string) => k === 'chat_open' ? {
    token: 'fixture',
    generation: 1
  } : k === 'dashboard_session' ? {
    ...def,
    remainingMs: 50
  } : null);
  const client = createClient(invoke, () => {}, () => 0);
  await client.open({
    room: 'alpha-a',
    index: true,
    learn: false,
    dream: false,
    library: false
  });
  await expect(client.call('unregistered')).rejects.toThrow('authorization');
  await vi.advanceTimersByTimeAsync(60);
  expect(client.session).toBeUndefined();
  expect(invoke.mock.calls.filter(([cmd]) => cmd === 'chat_open')).toHaveLength(1);
});
test.each([[1024, 768], [1280, 720], [1366, 768], [1920, 1080]])('structural layout %i × %i keeps navigation, keyboard and localized controls', async (width, height) => {
  Object.defineProperty(window, 'innerWidth', {
    configurable: true,
    value: width
  });
  Object.defineProperty(window, 'innerHeight', {
    configurable: true,
    value: height
  });
  setup();
  expect(document.querySelectorAll('nav button')).toHaveLength(14);
  expect(el('skip').getAttribute('href')).toBe('#workspace');
  el('lang').click();
  await settle();
  expect(el('title').textContent).toBe('Tổng quan');
  el('theme').click();
  expect(document.documentElement.dataset.theme).toBe('light');
  app!.go('backup');
  expect(document.activeElement).toBe(el('workspace'));
  expect(css).toContain('minmax(0,1fr)');
  expect(css).toContain('prefers-reduced-motion');
});
test('late response from an explicitly replaced owner never returns to the new session', async () => {
  const choice = {
    room: 'alpha-a',
    index: true,
    learn: false,
    dream: false,
    library: false
  };
  let active = 0,
    finish: ((data: unknown) => void) = () => {};
  const invoke = vi.fn(async (k: string) => {
    if (k === 'chat_open') return {
      token: 'fixture-' + ++active,
      generation: active
    };
    if (k === 'dashboard_session') return {
      ...def,
      owner: 'owner-' + active,
      generation: active
    };
    if (k === 'dashboard_memory') return new Promise(r => {
      finish = r;
    });
  });
  const client = createClient(invoke, () => {});
  await client.open(choice);
  const pending = client.call('dashboard_memory', {
    id: 'x',
    revision: 1
  });
  await client.open({
    ...choice,
    room: 'other-owner'
  });
  finish({
    title: 'prior owner'
  });
  await expect(pending).rejects.toThrow('stale');
  expect(client.session?.owner).toBe('owner-2');
  expect(client.measurements()).toEqual([]);
  await client.lock();
});
test('loss of native authority clears protected DOM without a fallback request', async () => {
  const invoke = setup({
    dashboard_memories: () => {
      throw Error('untrusted pilot caller');
    }
  });
  await approve();
  app!.go('memory');
  await settle();
  expect(el('content').textContent).toContain('Authorization required');
  expect(invoke.mock.calls.filter(([k]) => k === 'chat_open')).toHaveLength(1);
});
test('document review uses the cited native revision and sends a single scoped decision', async () => {
  const invoke = setup({
    dashboard_feed: () => ({
      rows: [{
        id: 'ref',
        revision: 2,
        channel: 'document',
        label: 'Index',
        source: 'guide',
        sourceRevision: '4',
        state: 'pending',
        action: 'candidate'
      }],
      head: 'x',
      next: null
    }),
    dashboard_library_evidence: () => ({
      label: 'Index',
      kind: 'concept',
      verification: 'pending-review',
      proof: {
        document: 'guide',
        name: 'Guide',
        revision: 4,
        hash: 'digest',
        text: 'Example citation',
        start: 1,
        end: 18
      }
    })
  });
  await approve();
  app!.go('review');
  await settle();
  await click('Inspect and review');
  expect(invoke).toHaveBeenCalledWith('dashboard_library_evidence', expect.objectContaining({
    id: 'ref',
    revision: 2,
    edge: false
  }));
  expect(el('content').textContent).toContain('Example citation');
  await click('Confirm');
  expect(invoke).toHaveBeenCalledWith('graph_change', expect.objectContaining({
    action: {
      op: 'review-source',
      id: 'ref',
      revision: 2,
      accept: true
    }
  }));
});
test('unavailable repository never enables a model or remote transport', async () => {
  const invoke = setup({
    dashboard_overview: () => {
      throw Error('worker unavailable');
    }
  });
  await approve();
  app!.go('overview');
  await settle();
  expect(el('content').textContent).toContain('View unavailable');
  app!.go('settings');
  await settle();
  expect(el('content').textContent).toContain('NOT_CONFIGURED');
  expect(invoke.mock.calls.every(([cmd]) => ['memory_lock', 'chat_open', 'dashboard_session', 'dashboard_overview'].includes(cmd))).toBe(true);
});

test('leaving approval discards a delayed grant without displaying the old workspace', async () => {
  let finish: (value: unknown) => void = () => {};
  const invoke = setup({chat_open: () => new Promise(resolve => { finish = resolve; })});
  await approve();
  expect(el('content').textContent).toContain('Waiting for native approval');
  app!.go('settings');
  finish({token: 'delayed-fixture', generation: 7});
  await settle();
  expect(invoke).toHaveBeenCalledWith('chat_cancel', {lease: {token: 'delayed-fixture', generation: 7}});
  expect(invoke.mock.calls.some(([cmd]) => cmd === 'dashboard_session')).toBe(false);
  expect(el('title').textContent).toBe('Settings');
});

test('offline settings identify the measured encoder without requesting access', async () => {
  const invoke = setup({});
  app!.go('settings');
  await settle();
  expect(el('content').textContent).toContain('multilingual-e5-small');
  expect(el('content').textContent).toContain('NOT_CONFIGURED');
  expect(invoke.mock.calls.some(([cmd]) => cmd === 'chat_open' || cmd === 'library_preview')).toBe(false);
});
