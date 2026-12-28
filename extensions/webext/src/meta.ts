import { browser } from 'wxt/browser';
import type { ExtensionMeta } from './protocol';

interface Brand {
  brand: string;
  version: string;
}

const KNOWN_BRANDS: Record<string, string> = {
  'Google Chrome': 'chrome',
  'Microsoft Edge': 'edge',
  Brave: 'brave',
  Opera: 'opera',
  Vivaldi: 'vivaldi',
};

/**
 * Slug-safe browser name and major version from Chromium's
 * `navigator.userAgentData.brands`, skipping the generic and GREASE entries.
 */
export function browserFromBrands(brands: readonly Brand[]): { name: string; version?: string } {
  const specific = brands.find((b) => b.brand !== 'Chromium' && !/not.a.brand/i.test(b.brand));
  if (specific) {
    const name =
      KNOWN_BRANDS[specific.brand] ?? specific.brand.toLowerCase().replace(/[^a-z0-9]+/g, '-');
    return { name, version: specific.version };
  }
  const chromium = brands.find((b) => b.brand === 'Chromium');
  return { name: 'chromium', ...(chromium ? { version: chromium.version } : {}) };
}

/** The full version. `version` allows only numbers, so Chromium builds keep a
 * nightly's suffix in `version_name`; Firefox has no such key. */
export function extensionVersion(): string {
  const manifest = browser.runtime.getManifest();
  return manifest.version_name ?? manifest.version;
}

/** Informational metadata sent to the hub; it never grants access. */
export async function collectMeta(): Promise<ExtensionMeta> {
  const runtime = browser.runtime as typeof browser.runtime & {
    getBrowserInfo?: () => Promise<{ name: string; version: string }>;
  };
  let detected: { name: string; version?: string };
  if (runtime.getBrowserInfo) {
    const info = await runtime.getBrowserInfo();
    detected = { name: info.name.toLowerCase(), version: info.version };
  } else {
    const brands =
      (navigator as Navigator & { userAgentData?: { brands: Brand[] } }).userAgentData?.brands ??
      [];
    detected = browserFromBrands(brands);
  }
  const platform = await browser.runtime.getPlatformInfo();
  return {
    extensionVersion: extensionVersion(),
    browser: detected.name,
    ...(detected.version ? { browserVersion: detected.version } : {}),
    os: platform.os,
  };
}
