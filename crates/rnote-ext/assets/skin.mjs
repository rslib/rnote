import { Effect } from "effect";

const GeneratorFunction = Object.getPrototypeOf(function* () {}).constructor;
const FORM = 'skin("Quiet", { *setup(ui) { yield* ui.theme({ base: "Paper" }); } })';
const PARTS = ["theme", "file", "tab", "button"];

/** What `rnote` gives this module: how to add a part to the config, and the line that asks. */
let host = null;
export const connect = (given) => (host = given);

/** The setup that runs now. */
let running = null;

const isChoice = (option) =>
  Array.isArray(option) && option.length > 0 && option.every((v) => typeof v === "string");

function optionsOf(name, options, given) {
  const out = {};
  for (const [key, option] of Object.entries(options)) out[key] = isChoice(option) ? option[0] : option;
  if (given === null || typeof given !== "object") throw new TypeError("the options must be an object");
  for (const [key, value] of Object.entries(given)) {
    if (!Object.hasOwn(options, key)) {
      const names = Object.keys(options).join(", ") || "none";
      throw new Error(`it has no option "${key}". Its options: ${names}`);
    }
    if (value === undefined) continue;
    const values = isChoice(options[key]) ? options[key] : [true, false];
    if (!values.includes(value)) {
      throw new Error(`${key} must be ${values.map((v) => JSON.stringify(v)).join(" or ")}`);
    }
    out[key] = value;
  }
  return Object.freeze(out);
}

/** Runs the setup of a skin and gives what it adds to `out`. */
function run(name, options, setup, given, out) {
  const unused = new Set();
  const part = (title, add) => {
    const it = { title, at: host.line() };
    unused.add(it);
    return Effect.sync(() => {
      unused.delete(it);
      add(it.at);
    });
  };
  const ui = Object.fromEntries(
    PARTS.map((id) => [
      id,
      (values) =>
        part(`ui.${id}`, (at) =>
          out.push({ values: values ?? null, at, ...(id === "theme" ? {} : { part: id }) }),
        ),
    ]),
  );
  const before = running;
  running = { part, out };
  try {
    const values = optionsOf(name, options, given);
    Effect.runSync(Effect.gen(() => setup(Object.freeze(ui), values)));
  } finally {
    running = before;
  }
  if (unused.size > 0) {
    const lost = [...unused].map((it) => `${it.title} (${it.at})`).join(", ");
    throw new Error(`not added: ${lost}. Write yield* before each`);
  }
}

/** Makes a skin. Call what it gives with the options, in a config or in another skin. */
export function skin(name, parts) {
  if (typeof name !== "string" || name.trim() === "") throw new TypeError("a skin needs a name");
  const { options = {}, setup } = parts ?? {};
  if (!(setup instanceof GeneratorFunction)) {
    throw new TypeError(`the skin "${name}" needs a function* with the name setup, such as: ${FORM}`);
  }
  for (const [key, option] of Object.entries(options)) {
    if (typeof option !== "boolean" && !isChoice(option)) {
      throw new TypeError(`the option ${key} of the skin "${name}" must be true, false or a list of texts`);
    }
  }
  if (/^config\.m?[jt]s:/.test(host.line())) {
    throw new Error(`put the skin "${name}" in a file of its own and import it in the config`);
  }
  return (given = {}) => {
    const outer = running;
    if (outer) return outer.part(name, () => run(name, options, setup, given, outer.out));
    return host.add(name, () => {
      const out = [];
      run(name, options, setup, given, out);
      return out;
    });
  };
}
