import { afterEach, describe, expect, it, vi } from 'vite-plus/test';
import { fakeBrowser } from 'wxt/testing/fake-browser';
import { browserFromBrands, extensionVersion } from './meta';

vi.mock('wxt/browser', () => ({ browser: fakeBrowser }));

describe('extensionVersion', () => {
  afterEach(() => vi.restoreAllMocks());

  it('prefers the full version name', () => {
    const manifest = { manifest_version: 3 as const, name: 'SurfTap', version: '0.0.1' };
    const getManifest = vi.spyOn(fakeBrowser.runtime, 'getManifest');
    getManifest.mockReturnValue({ ...manifest, version_name: '0.0.1-nightly.20270102.42' });
    expect(extensionVersion()).toBe('0.0.1-nightly.20270102.42');
    getManifest.mockReturnValue(manifest);
    expect(extensionVersion()).toBe('0.0.1');
  });
});

describe('browserFromBrands', () => {
  it('names well-known Chromium browsers', () => {
    expect(
      browserFromBrands([
        { brand: 'Not)A;Brand', version: '8' },
        { brand: 'Chromium', version: '143' },
        { brand: 'Google Chrome', version: '143' },
      ]),
    ).toEqual({ name: 'chrome', version: '143' });
    expect(
      browserFromBrands([
        { brand: 'Brave', version: '143' },
        { brand: 'Chromium', version: '143' },
      ]),
    ).toEqual({ name: 'brave', version: '143' });
  });

  it('slugs unknown brands and falls back to chromium', () => {
    expect(browserFromBrands([{ brand: 'Some Browser/2', version: '1' }])).toEqual({
      name: 'some-browser-2',
      version: '1',
    });
    expect(browserFromBrands([{ brand: 'Chromium', version: '143' }])).toEqual({
      name: 'chromium',
      version: '143',
    });
    expect(browserFromBrands([])).toEqual({ name: 'chromium' });
  });
});
