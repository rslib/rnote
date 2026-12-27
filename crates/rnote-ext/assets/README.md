# Bundled Runtime Assets

- `effect.mjs`: minified ESM build of `effect@4.2.2`, for extensions and canvas blocks.
- `rnote.mjs`: embedded SDK module exposed as `"rnote"`.
- `marks.mjs`: the marks of a plot, such as `bar`. Both runtimes load it.
- `state.mjs`: `state`. Both runtimes load it.
- `views.mjs`: `flamegraph`, which rnote draws by itself, and `sunburst`, made from `partition`, `rect` and `state`.
- `canvas.mjs`: the script side of canvas blocks: their fibers and `canvas.plot`.
- `rnote.d.ts`: TypeScript declarations for `"rnote"`.
- `effect.d.ts.zst`: TypeScript declarations for `"effect"`, only of what `effect-entry.js` exports.

## Rebuilding the Effect files

Copy `effect-entry.js` and `effect-types.mjs` to an empty directory. Then install and build:

```sh
npm install effect@4.2.2 esbuild@0.28.2 typescript@5.9
npx esbuild effect-entry.js --bundle --minify --format=esm --target=es2022 --outfile=effect.mjs
node effect-types.mjs
zstd --ultra -22 effect.d.ts
```

Current pinned artifact: `effect@4.2.2` (224,595 bytes), built with `esbuild 0.28.2`.
