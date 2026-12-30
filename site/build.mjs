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

/** The pages of a version, from its tag. */
function pagesOf(version) {
  const to = `${WORK}/${version}`;
  mkdirSync(to, { recursive: true });
  const tar = execFileSync('git', ['archive', `v${version}`, 'docs', 'README.md'], { cwd: '..', maxBuffer: 2 ** 28 });
  execFileSync('tar', ['-x', '-C', to], { input: tar });
  return `${to}/docs`;
}

rmSync(OUT, { recursive: true, force: true });
rmSync(WORK, { recursive: true, force: true });
mkdirSync(OUT);

const tags = execFileSync('git', ['tag', '--list', 'v*', '--sort=-v:refname'], { encoding: 'utf8' });
const stable = [...tags.matchAll(/^v(\d+\.\d+\.\d+)$/gm)].map(([, version]) => version);

build(stable[0] ?? NIGHTLY, stable.length ? pagesOf(stable[0]) : '../docs', '');
build(NIGHTLY, '../docs', NIGHTLY);
for (const version of stable) build(version, pagesOf(version), version);

const versions = [
  ...stable.slice(0, 1).map((name) => ({ name, path: './' })),
  { name: NIGHTLY, path: './nightly/' },
  ...stable.slice(1).map((name) => ({ name, path: `./${name}/` })),
];
writeFileSync(`${OUT}/versions.json`, `${JSON.stringify({ stable: stable[0] ?? null, versions }, null, 2)}\n`);
rmSync(WORK, { recursive: true });
run('node', ['check.mjs', OUT]);
