# Bundled Runtime Assets

- `effect.mjs`: minified ESM build of `effect@3.22.6` built with `bun 1.4.3`.
- `rnote.mjs`: embedded SDK module exposed as `"rnote"`.
- `effect-canvas.mjs`: the same `effect` with `Stream`, `SubscriptionRef` and `Scheduler`, for canvas blocks. Built with `esbuild 0.28.2`.
- `marks.mjs`: the marks of a plot, such as `bar`. Both runtimes load it.
- `state.mjs`: `state` of a canvas block.
- `views.mjs`: `flamegraph` and `sunburst`, made from `partition`, `rect` and `state`.
- `canvas.mjs`: the script side of canvas blocks: their fibers and `canvas.plot`.
- `rnote.d.ts`: TypeScript declarations for `"rnote"`.

## Rebuilding `effect.mjs`

Create a temporary directory with `package.json`:

```json
{
  "name": "rnote-effect-bundle",
  "private": true,
  "dependencies": {
    "effect": "3"
  }
}
```

And `entry.js`:

```js
export {
  Effect,
  Context,
  Layer,
  Schedule,
  Scope,
  Fiber,
  Exit,
  Cause,
  Option,
  Either,
  Duration,
  Data,
  Ref,
  Queue,
  Deferred,
  pipe,
  flow,
} from "effect";
```

Then install and bundle:

```sh
bun install
bun build entry.js --minify --format=esm --target=browser --outfile=effect.mjs
```

Current pinned artifact: `effect@3.22.6` (252,763 bytes), built with `bun 1.4.3`.

## Rebuilding `effect-canvas.mjs`

Add `Stream`, `SubscriptionRef` and `Scheduler` to the exports of `entry.js`, then:

```sh
npm install effect@3.22.6 esbuild@0.28.2
npx esbuild entry.js --bundle --minify --format=esm --target=es2022 --outfile=effect-canvas.mjs
```

Current pinned artifact: `effect@3.22.6` (396,077 bytes), built with `esbuild 0.28.2`.
