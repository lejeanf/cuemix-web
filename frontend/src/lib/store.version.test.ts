import { describe, expect, it } from 'vitest';
import { wsUrl } from './store.svelte';
import { apiUrl } from './update';

describe('relative URLs (reverse-proxy subpaths)', () => {
  it('health URL follows the page path like the WebSocket URL', () => {
    expect(apiUrl('api/health', { pathname: '/' })).toBe('/api/health');
    expect(apiUrl('api/health', { pathname: '/mixer/' })).toBe('/mixer/api/health');
    expect(apiUrl('api/health', { pathname: '/mixer/index.html' })).toBe('/mixer/api/health');
    expect(wsUrl({ protocol: 'https:', host: 'example.com', pathname: '/mixer/' })).toBe(
      'wss://example.com/mixer/ws',
    );
  });
});
