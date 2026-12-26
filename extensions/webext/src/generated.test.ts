import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { expect, it } from 'vite-plus/test';
import { generate, generatedDir, readSchema } from '../scripts/protocol-codegen.ts';

it('generated protocol files match protocol/schema', async () => {
  const files = await generate(readSchema());
  for (const [name, contents] of Object.entries(files)) {
    const committed = readFileSync(resolve(generatedDir, name), 'utf8');
    expect(
      committed === contents,
      `src/generated/${name} is stale; run \`mise run protocol:generate\``,
    ).toBe(true);
  }
});
