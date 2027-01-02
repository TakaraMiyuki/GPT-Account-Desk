// Run from the repository root with node tools/icon.mjs.
import { run } from '@tauri-apps/cli';
import { mkdir, readFile, writeFile } from 'node:fs/promises';

const icons = 'src-tauri/icons';
const output = '.qa/windows-icons';
const sizes = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256];
await mkdir(output, {recursive: true});
await run(['icon', `${icons}/icon.svg`, '--output', output,
  ...[...sizes, 512].flatMap(size => ['--png', String(size)])]);

// Keep the Windows DPI variants. ICO stores a 16-byte directory entry per PNG.
const directory = Buffer.alloc(6 + 16 * sizes.length);
directory.writeUInt16LE(1, 2);
directory.writeUInt16LE(sizes.length, 4);
const frames = [];
let offset = directory.length;
for (const [index, size] of sizes.entries()) {
  const png = await readFile(`${output}/${size}x${size}.png`);
  const entry = 6 + 16 * index;
  directory[entry] = directory[entry + 1] = size === 256 ? 0 : size;
  directory.writeUInt16LE(1, entry + 4);
  directory.writeUInt16LE(32, entry + 6);
  directory.writeUInt32LE(png.length, entry + 8);
  directory.writeUInt32LE(offset, entry + 12);
  offset += png.length;
  frames.push(png);
}
await writeFile(`${icons}/icon.ico`, Buffer.concat([directory, ...frames]));
await writeFile(`${icons}/icon.png`, await readFile(`${output}/512x512.png`));
