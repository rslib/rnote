// Finds links of the built site that go to no page or to no place in it.
import { existsSync, readFileSync, readdirSync, statSync } from 'node:fs';
import { join } from 'node:path';

const out = process.argv[2];
const HOST = 'https://rslib.github.io';
const pages = readdirSync(out, { recursive: true }).filter((name) => name.endsWith('.html'));
const read = new Map();

function page(path) {
  if (!read.has(path)) read.set(path, readFileSync(path, 'utf8'));
  return read.get(path);
}

const bad = [];
let count = 0;
for (const name of pages) {
  const from = new URL(`/rnote/${name.replace(/index\.html$/, '')}`, HOST);
  for (const [, link] of page(join(out, name)).matchAll(/ (?:href|src)="([^"]+)"/g)) {
    const url = new URL(link.replaceAll('&amp;', '&'), from);
    if (url.origin !== HOST || !url.pathname.startsWith('/rnote') || url.pathname.endsWith('/404/')) continue;
    count += 1;
    let to = join(out, decodeURIComponent(url.pathname.slice('/rnote'.length)));
    if (existsSync(to) && statSync(to).isDirectory()) to = join(to, 'index.html');
    const place = decodeURIComponent(url.hash.slice(1));
    if (!existsSync(to) || (place && !page(to).includes(` id="${place}"`))) bad.push(`${name}: ${link}`);
  }
}
console.log(`${count} links on ${pages.length} pages, ${bad.length} bad`);
if (bad.length) {
  console.error(bad.join('\n'));
  process.exit(1);
}
