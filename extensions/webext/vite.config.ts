import { defineConfig } from 'vite-plus';

// Vite+ owns format, lint, type check, and tests. WXT owns dev and the MV3
// bundle (`wxt`, `wxt build`) and does not read this file.
export default defineConfig({
  fmt: {
    ignorePatterns: ['.output/**', '.wxt/**', 'src/generated/**'],
    singleQuote: true,
  },
  lint: {
    ignorePatterns: ['.output/**', '.wxt/**', 'src/generated/**'],
    options: {
      typeAware: true,
      typeCheck: true,
    },
  },
  test: {
    include: ['src/**/*.test.ts'],
  },
});
