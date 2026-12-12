// @vitest-environment jsdom
import { test, expect } from 'vitest';
import { writeFileSync } from 'node:fs';
import { resolve, dirname, basename } from 'node:path';
import html from '../../../src-tauri/memory-pilot/ui/dashboard.html?raw';
import { bindDashboard } from '../../../src-tauri/memory-pilot/ui/dashboard.js';
test.skipIf(!process.env.LU_DASHBOARD_MEASUREMENT)('bounded DOM refresh at synthetic repository sizes', async () => {
  const root = dirname(resolve(process.env.LU_DASHBOARD_MEASUREMENT!));
  expect(basename(root)).toBe('results');
  expect(basename(dirname(root))).toBe('phase-7-profile');
  document.body.innerHTML = new DOMParser().parseFromString(html, 'text/html').body.innerHTML;
  const settle = async () => {
    for (let i = 0; i < 25; i++) await Promise.resolve();
  };
  let count = 1000,
    offset = 0;
  const dashboard = bindDashboard(document, async cmd => {
    switch (cmd) {
      case 'chat_open':
        return {
          token: 'fixture',
          generation: 1
        };
      case 'dashboard_session':
        return {
          owner: 'measurement',
          room: 'alpha-a',
          scope: {
            kind: 'project'
          },
          generation: 1,
          remainingMs: 60000,
          purposes: {
            memory: true
          }
        };
      case 'dashboard_memories':
        return {
          rows: Array.from({
            length: Math.min(20, count - offset)
          }, (_, j) => ({
            id: 'm' + (j + offset),
            title: 'Ghi chú ' + (j + offset),
            revision: 1,
            status: 'verified',
            updated: 1,
            class: 'fact'
          })),
          head: 'fixture',
          next: offset + 20 < count ? offset + 20 : null
        };
    }
  });
  try {
    dashboard.go('privacy');
    const approve = Array.from(document.querySelectorAll('button')).find(b => b.textContent === 'Request native approval')!;
    approve.click();
    await settle();
    const results = [];
    for (count of [1000, 10000, 100000]) {
      const times = [],
        start = process.memoryUsage();
      let peak = start.heapUsed;
      for (let i = 0; i < 25; i++) {
        offset = i * 20;
        const t = performance.now();
        dashboard.go('memory', {
          page: {
            offset,
            head: 'fixture'
          }
        }, false);
        await settle();
        times.push(performance.now() - t);
        expect(document.querySelectorAll('#content article')).toHaveLength(20);
        expect(document.getElementById('content')?.textContent).toContain('Ghi chú ' + (offset + 19));
        peak = Math.max(peak, process.memoryUsage().heapUsed);
      }
      times.sort((a, b) => a - b);
      results.push({
        records: count,
        rows: 20,
        samples: times.length,
        p50_ms: times[12],
        p95_ms: times[23],
        heap_start_bytes: start.heapUsed,
        heap_sampled_peak_bytes: peak,
        process_rss_bytes: process.memoryUsage().rss
      });
    }
    writeFileSync(resolve(root, 'dashboard-dom-benchmark.json'), JSON.stringify(results, null, 2));
  } finally {
    await dashboard.dispose();
  }
});
