# The website of rnote

[rslib.github.io/rnote](https://rslib.github.io/rnote/) is made from the pages in `docs/`, with Astro, Starlight and the [Harbor](https://github.com/rslib/misc/tree/trunk/starlight-harbor) theme.

You need Node 22.23.4 or newer.

```bash
cd site
npm run theme
npm ci
npm run dev
```

`npm run theme` gets Harbor at the commit in `theme.sh`, because it is not on npm.
The address is in the output, and the page follows each change in `docs/`.

- **The menu** comes from the tables in `docs/README.md`, so a new page needs a row there.
- **The start page** is `home/index.mdx`.
- **The install script** is `public/install.sh`.
- **Starlight stays at 0.42**, because Harbor shows no icons in the menu with 0.43.

`npm run build` makes each version in `dist/` and checks the links.
The newest stable version is at the root and trunk is in `nightly/`.
Until the first stable version, trunk is at the root too.
On your computer it builds trunk only, or also the tags in `DOCS_RELEASES`.
GitHub publishes the site after each change on trunk and after each release.
