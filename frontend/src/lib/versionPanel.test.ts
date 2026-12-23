import { afterEach, describe, expect, it } from 'vitest';
import { render } from 'svelte/server';
import VersionPanel from '../components/VersionPanel.svelte';
import { updates } from './updates.svelte';
import type { UpdateInfo } from './update';

function panel(checkNow: boolean): string {
  updates.info = { enabled: true, check_now: checkNow, installed: '1.0.0', channel: 'stable', releases: [] } as unknown as UpdateInfo;
  return render(VersionPanel).body;
}

describe('the version tab', () => {
  afterEach(() => {
    updates.info = null;
  });

  it('offers to check for updates next to the installed version', () => {
    expect(panel(true)).toMatch(/v1\.0\.0[\s\S]{0,400}<button[^>]*class="chk/);
  });

  it('offers no check when the server cannot run one', () => {
    expect(panel(false)).not.toContain('class="chk');
  });
});
