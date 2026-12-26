import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import Ajv2020 from 'ajv/dist/2020.js';
import standaloneCode from 'ajv/dist/standalone/index.js';
import { compile, type JSONSchema } from 'json-schema-to-typescript';

const webextDir = resolve(dirname(fileURLToPath(import.meta.url)), '..');

export const schemaPath = resolve(webextDir, '../../protocol/schema/protocol.schema.json');
export const generatedDir = resolve(webextDir, 'src/generated');

const BANNER =
  '// Generated from protocol/schema/protocol.schema.json by `mise run protocol:generate`.\n// Do not edit.\n';

export interface GeneratedFiles {
  'protocol.ts': string;
  'validators.js': string;
  'validators.d.ts': string;
}

type ProtocolSchema = JSONSchema & { $defs: Record<string, JSONSchema> };

export function readSchema(): ProtocolSchema {
  return JSON.parse(readFileSync(schemaPath, 'utf8')) as ProtocolSchema;
}

export async function generate(schema: ProtocolSchema): Promise<GeneratedFiles> {
  const names = Object.keys(schema.$defs).sort();
  return {
    'protocol.ts': await generateTypes(schema),
    'validators.js': generateValidators(schema, names),
    'validators.d.ts': generateValidatorTypes(names),
  };
}

async function generateTypes(schema: ProtocolSchema): Promise<string> {
  const types = await compile(schema, 'SurfTapProtocol', {
    bannerComment: '',
    additionalProperties: false,
    unreachableDefinitions: true,
  });
  const body = types
    // The root only collects $defs; drop its placeholder type.
    .replace(/export interface SurfTapProtocol \{[\s\S]*?\n\}\n/, '')
    // Drop the generator's "referenced by" notes, keeping any doc comment.
    .replace(
      /\/\*\*\n \* This interface was referenced by [^\n]*\n \* via the [^\n]*\n \*\/\n/g,
      '',
    )
    .replace(/ \*\n \* This interface was referenced by [^\n]*\n \* via the [^\n]*\n/g, '');
  return BANNER + '\n' + body;
}

function generateValidators(schema: ProtocolSchema, names: string[]): string {
  const ajv = new Ajv2020({
    code: { source: true, esm: true },
    strict: true,
    allowUnionTypes: true,
  });
  // `uint32` is informational; `type: integer` and `minimum: 0` still apply.
  ajv.addFormat('uint32', true);
  ajv.addSchema(schema, 'protocol');
  const refs = Object.fromEntries(names.map((name) => [name, `protocol#/$defs/${name}`]));
  return BANNER + standaloneCode(ajv, refs) + '\n';
}

function generateValidatorTypes(names: string[]): string {
  const lines = [
    BANNER,
    "import type * as Protocol from './protocol';",
    '',
    'export interface ValidationError {',
    '  instancePath: string;',
    '  message?: string;',
    '}',
    '',
    'export interface Validator<T> {',
    '  (data: unknown): data is T;',
    '  errors?: ValidationError[] | null;',
    '}',
    '',
    ...names.map((name) => `export declare const ${name}: Validator<Protocol.${name}>;`),
    '',
  ];
  return lines.join('\n');
}
