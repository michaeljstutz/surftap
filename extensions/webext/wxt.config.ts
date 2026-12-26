import { defineConfig } from 'wxt';

export default defineConfig({
  manifest: {
    name: 'SurfTap',
    description:
      'Connects live browser capabilities to a local or self-hosted SurfTap MCP hub under user-controlled approval leases.',
    // Chrome 137 adds Ed25519 to WebCrypto, which signs the hub handshake.
    minimum_chrome_version: '137',
    permissions: ['bookmarks', 'storage', 'alarms', 'notifications'],
  },
});
