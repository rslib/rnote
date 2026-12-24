# Bundled Runtime Assets

- `effect.mjs`: minified ESM build of `effect@4.2.2`, for extensions and canvas blocks.
- `rnote.mjs`: embedded SDK module exposed as `"rnote"`.
- `marks.mjs`: the marks of a plot, such as `bar`. Both runtimes load it.
- `state.mjs`: `state` of a canvas block.
- `views.mjs`: `flamegraph` and `sunburst`, made from `partition`, `rect` and `state`.
- `canvas.mjs`: the script side of canvas blocks: their fibers and `canvas.plot`.
- `rnote.d.ts`: TypeScript declarations for `"rnote"`.

## Rebuilding `effect.mjs`

Write `entry.js` in an empty directory:

```js
export {
  Cause,
  Context,
  Data,
  Deferred,
  Duration,
  Effect,
  Exit,
  Fiber,
  Layer,
  Option,
  Queue,
  Ref,
  Result,
  Schedule,
  Scheduler,
  Scope,
  Stream,
  SubscriptionRef,
  flow,
  pipe,
} from "effect";
```

Then install and bundle:

```sh
npm install effect@4.2.2 esbuild@0.28.2
npx esbuild entry.js --bundle --minify --format=esm --target=es2022 --outfile=effect.mjs
```

Current pinned artifact: `effect@4.2.2` (224,595 bytes), built with `esbuild 0.28.2`.

A new major version can rename calls.
`MOVED` in `rnote.mjs` holds the old names, and a script that uses one gets an error with the new name.
