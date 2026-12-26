import { describe, expect, it } from 'vite-plus/test';
import { insecureHubUrl, validName } from './state';

describe('validName', () => {
  it('matches the hub rules', () => {
    for (const good of ['mac-mini', 'Main Profile', 'é', 'x'.repeat(64)]) {
      expect(validName(good), good).toBe(true);
    }
    for (const bad of ['', ' lead', 'trail ', 'a/b', 'tab\there', 'x'.repeat(65)]) {
      expect(validName(bad), bad).toBe(false);
    }
  });
});

describe('insecureHubUrl', () => {
  it('flags plain ws:// to other hosts only', () => {
    expect(insecureHubUrl('ws://192.168.1.5:47831/ws#X')).toBe(true);
    expect(insecureHubUrl('ws://hub.example/ws#X')).toBe(true);
    expect(insecureHubUrl('ws://127.example.org/ws#X')).toBe(true);
    for (const ok of [
      'ws://127.0.0.1:47831/ws#X',
      'ws://127.1.2.3/ws#X',
      'ws://localhost:47831/ws#X',
      'ws://[::1]:47831/ws#X',
      'wss://hub.example/ws#X',
      'not a url',
    ]) {
      expect(insecureHubUrl(ok), ok).toBe(false);
    }
  });
});
