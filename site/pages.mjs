// Makes the pages of the site from docs/, which stays plain Markdown for GitHub and for `rnote-mcp`,
// and from site/home/, which has the start page and its pictures.
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { basename, join, posix } from 'node:path';

const REPO = 'https://github.com/rslib/rnote';
const OUT = new URL('./src/content/docs/', import.meta.url).pathname;

const plain = (text) => text.replace(/\[([^\]]+)\]\([^)]*\)/g, '$1').replaceAll('`', '');

/** The groups of the menu, from the tables in docs/README.md. */
function readMenu(docs) {
  const groups = [];
  const about = new Map();
  for (const line of readFileSync(join(docs, 'README.md'), 'utf8').split('\n')) {
    if (line.startsWith('## ')) groups.push({ label: line.slice(3), items: [] });
    const row = line.match(/^\| \[([^\]]+)\]\(([\w-]+)\.md\) \| (.+) \|$/);
    if (!row) continue;
    const [, label, slug, text] = row;
    groups.at(-1).items.push({ label, slug });
    about.set(slug, plain(text));
    // A page with no row of its own comes after the page whose row links to it.
    for (const [, name, more] of text.matchAll(/\[([^\]]+)\]\(([\w-]+)\.md\)/g)) {
      groups.at(-1).items.push({ label: name[0].toUpperCase() + name.slice(1), slug: more });
      about.set(more, plain(text));
    }
  }
  return { groups, about };
}

/** Changes each link that is not in code. */
function moveLinks(text, docs, slugs, page) {
  let fence = '';
  return text
    .split('\n')
    .map((line) => {
      const mark = line.match(/^\s*(`{3,}|~{3,})/)?.[1];
      if (mark && !fence) fence = mark;
      else if (mark?.startsWith(fence) && line.trim() === mark) fence = '';
      if (fence) return line;
      return line.replace(/`+[^`]*`+|\]\((?!https?:|#)([^)#\s]+)(#[^)]*)?\)/g, (all, link, anchor = '') => {
        if (!link) return all;
        const to = posix.normalize(link);
        const slug = basename(to, '.md');
        if (to === 'README.md') return `](../${anchor})`;
        if (to === `${slug}.md` && slugs.has(slug)) return `](../${slug}/${anchor})`;
        if (!existsSync(join(docs, to))) throw new Error(`docs/${page}.md links to ${to}, which is not there`);
        // The README and the design notes stay on GitHub.
        return `](${REPO}/blob/trunk/${posix.join('docs', to)}${anchor})`;
      });
    })
    .join('\n');
}

/** Writes the pages of the repository at `root` and gives the menu. */
export function makePages(root) {
  const docs = join(root, 'docs');
  const home = join(root, 'site/home');
  const { groups, about } = readMenu(docs);
  const files = readdirSync(docs).filter((name) => name.endsWith('.md') && name !== 'README.md');
  const slugs = new Set(files.map((name) => basename(name, '.md')));
  for (const slug of slugs) {
    if (!about.has(slug)) throw new Error(`docs/README.md has no row for ${slug}.md`);
  }
  const names = new Set([...readdirSync(home), ...[...slugs].map((slug) => `${slug}.md`)]);
  mkdirSync(OUT, { recursive: true });
  for (const name of readdirSync(OUT)) {
    if (!names.has(name)) rmSync(join(OUT, name));
  }
  cpSync(home, OUT, { recursive: true });
  for (const slug of slugs) {
    const page = readFileSync(join(docs, `${slug}.md`), 'utf8');
    const [, title, body] = page.match(/^---\n[\s\S]*?\n---\n+# (.+)\n([\s\S]*)$/) ?? [];
    if (!title) throw new Error(`docs/${slug}.md has no title after its front matter`);
    const front = {
      title: plain(title),
      description: about.get(slug),
      editUrl: `${REPO}/edit/trunk/docs/${slug}.md`,
    };
    const lines = Object.entries(front).map(([key, value]) => `${key}: ${JSON.stringify(value)}`);
    writeFileSync(join(OUT, `${slug}.md`), `---\n${lines.join('\n')}\n---\n${moveLinks(body, docs, slugs, slug)}`);
  }
  return groups;
}
