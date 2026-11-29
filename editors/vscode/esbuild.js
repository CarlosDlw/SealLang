#!/usr/bin/env node
/**
 * Bundles the extension into `dist/extension.js`.
 *
 * VS Code loads one entry file, and `vsce package --no-dependencies` ships
 * neither `node_modules` nor the TypeScript sources, so the client and its
 * dependencies are bundled here.
 */
const esbuild = require('esbuild');

const watch = process.argv.includes('--watch');
const options = {
  entryPoints: ['src/extension.ts'],
  bundle: true,
  outfile: 'dist/extension.js',
  external: ['vscode'],
  format: 'cjs',
  platform: 'node',
  target: 'node18',
  sourcemap: true,
  logLevel: 'info',
};

async function main() {
  if (watch) {
    const context = await esbuild.context(options);
    await context.watch();
    return;
  }
  await esbuild.build(options);
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});
