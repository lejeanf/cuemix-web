import { vi } from 'vitest';

class NoResize {
  observe(): void {}
  unobserve(): void {}
  disconnect(): void {}
}

vi.stubGlobal('ResizeObserver', NoResize);
vi.stubGlobal('fetch', () => Promise.reject(new Error('no network in tests')));
HTMLCanvasElement.prototype.getContext = () => null;
Element.prototype.setPointerCapture = () => {};
Element.prototype.releasePointerCapture = () => {};
Element.prototype.hasPointerCapture = () => false;
