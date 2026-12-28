import { connect, draw } from "rnote:skin";

const PLACE = /rnote-mod:\/([^/\s]+\/([^():\n]+)):(\d+)/;
const place = () => PLACE.exec(new Error().stack ?? "");

connect({
  line: () => {
    const at = place();
    return at ? `${at[2]}:${at[3]}` : "the skin";
  },
  module: () => place()?.[1] ?? "",
  inConfig: () => false,
  // A config that a skin imports adds nothing here.
  add: () => undefined,
  picture: (module, path) => {
    const [image, stamp] = globalThis.__rnote_skin_picture(module, path);
    return { image, stamp };
  },
  said: (error) => {
    const at = PLACE.exec(error?.stack ?? "");
    const why = String(error?.message ?? error);
    return at ? `${at[2]}:${at[3]}: ${why}` : why;
  },
});

let sources = [];
globalThis.__rnote_skin_load = (given) => {
  sources = JSON.parse(given);
  draw(sources, "file", []);
};
globalThis.__rnote_skin_draw = (part, items) => JSON.stringify(draw(sources, part, JSON.parse(items)));
