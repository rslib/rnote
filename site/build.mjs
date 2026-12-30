// Builds each version of the site in dist/, which GitHub Pages serves at /rnote.
//
// The newest stable version is at the root and each one has its own folder. Trunk is in nightly/,
// and also at the root until the first stable version.
import { execFileSync } from 'node:child_process';
import { cpSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';

const OUT = 'dist';
const WORK = '.build';
const NIGHTLY = 'nightly';

const run = (program, args, env = {}) =>
  execFileSync(program, args, { stdio: 'inherit', env: { ...process.env, ...env } });

function build(version, from, folder) {
  const DOCS_BASE = folder ? `/rnote/${folder}` : '/rnote';
  run('npx', ['astro', 'build'], { DOCS_VERSION: version, DOCS_FROM: from, DOCS_BASE, DOCS_OUT: `${WORK}/site` });
  cpSync(`${WORK}/site`, `${OUT}/${folder}`, { recursive: true });
  rmSync(`${WORK}/site`, { recursive: true });
}

/** The docs and the start page of a version, from its tag. */
function treeOf(version) {
  const to = `${WORK}/${version}`;
  mkdirSync(to, { recursive: true });
  const paths = ['docs', 'site/home', 'README.md'];
  const tar = execFileSync('git', ['archive', `v${version}`, ...paths], { cwd: '..', maxBuffer: 2 ** 28 });
  execFileSync('tar', ['-x', '-C', to], { input: tar });
  return to;
}

rmSync(OUT, { recursive: true, force: true });
rmSync(WORK, { recursive: true, force: true });
mkdirSync(OUT);

// GitHub Actions gives the tags of the published versions, one in each line.
const tags = (process.env.DOCS_RELEASES ?? '').matchAll(/^v(\d+\.\d+\.\d+)$/gm);
const stable = [...tags].map(([, version]) => version);
stable.sort((a, b) => b.localeCompare(a, 'en', { numeric: true }));

build(stable[0] ?? NIGHTLY, stable.length ? treeOf(stable[0]) : '..', '');
build(NIGHTLY, '..', NIGHTLY);
for (const version of stable) build(version, treeOf(version), version);

const versions = [
  ...stable.slice(0, 1).map((name) => ({ name, path: './' })),
  { name: NIGHTLY, path: './nightly/' },
  ...stable.slice(1).map((name) => ({ name, path: `./${name}/` })),
];
writeFileSync(`${OUT}/versions.json`, `${JSON.stringify({ stable: stable[0] ?? null, versions }, null, 2)}\n`);
rmSync(WORK, { recursive: true });
run('node', ['check.mjs', OUT]);
