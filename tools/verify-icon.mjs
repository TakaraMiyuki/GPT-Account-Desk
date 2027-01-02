// Windows embeds ICO frames individually as RT_ICON resources. Check each
// payload so that an incremental build cannot ship with a cached icon.
import { readFileSync } from 'node:fs';

const icon = readFileSync(new URL('../src-tauri/icons/icon.ico', import.meta.url));
const exe = readFileSync(process.argv[2]);
const count = icon.readUInt16LE(4);
if (icon.readUInt32LE(0) !== 0x10000 || !count || 6 + count * 16 > icon.length) {
  throw new Error('Invalid Windows icon directory.');
}
for (let i = 0; i < count; i++) {
  const entry = 6 + 16 * i;
  const bytes = icon.readUInt32LE(entry + 8);
  const start = icon.readUInt32LE(entry + 12);
  if (!bytes || start + bytes > icon.length || !exe.includes(icon.subarray(start, start + bytes))) {
    throw new Error(`Windows executable is missing the current ${icon[entry] || 256}px icon. Rebuild the application resources.`);
  }
}
console.log(`PASS: all ${count} Windows icon frames match the current icon.ico`);
