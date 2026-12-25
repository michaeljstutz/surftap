import { defineConfig } from 'wxt';

export default defineConfig({
  manifest: {
    name: 'SurfTap',
    description:
      'Connects live browser capabilities to a local or self-hosted SurfTap MCP hub under user-controlled approval leases.',
    // Chrome 116+ resets the 30-second MV3 service worker idle timer on active WebSocket traffic.
    minimum_chrome_version: '116',
    permissions: ['bookmarks', 'storage', 'alarms', 'notifications'],
  },
});
