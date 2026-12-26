import { describe, expect, it } from 'vite-plus/test';
import { browserFromBrands } from './meta';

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
