# Bundled Runtime Assets

- `effect.mjs`: minified ESM build of `effect@3.22.6` built with `bun 1.4.3`.
- `rnote.mjs`: embedded SDK module exposed as `"rnote"`.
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
