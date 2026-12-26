import { mkdirSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { generate, generatedDir, readSchema } from './protocol-codegen.ts';

const files = await generate(readSchema());
mkdirSync(generatedDir, { recursive: true });
for (const [name, contents] of Object.entries(files)) {
  writeFileSync(resolve(generatedDir, name), contents);
}
