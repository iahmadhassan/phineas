// Builds the page into ../page, which is committed, so that nobody needs Node to install
// phineas. Run `npm run build` after any change here. A Rust test fails if you forget.
import { createHash } from "node:crypto";
import { copyFileSync, readFileSync, readdirSync, writeFileSync } from "node:fs";

import { build } from "esbuild";

process.chdir(import.meta.dirname);
const page = "../page";

const result = await build({
  entryPoints: ["src/app.ts"],
  outfile: `${page}/app.js`,
  bundle: true,
  minify: true,
  format: "esm",
  target: "es2022",
  legalComments: "none", // They are in licences.txt.
  metafile: true,
});
copyFileSync("src/index.html", `${page}/index.html`);
copyFileSync("src/app.css", `${page}/app.css`);
const font = "node_modules/@fontsource/b612";
copyFileSync(`${font}/files/b612-latin-400-normal.woff2`, `${page}/b612.woff2`);
copyFileSync(`${font}/files/b612-latin-700-normal.woff2`, `${page}/b612-bold.woff2`);

const version = (name) => JSON.parse(readFileSync(`node_modules/${name}/package.json`, "utf8")).version;
const licences = [
  ["three.js", version("three"), "node_modules/three/LICENSE"],
  ["B612 typeface", version("@fontsource/b612"), `${font}/LICENSE`],
].map(([name, number, file]) => `${name} ${number}\n\n${readFileSync(file, "utf8").trim()}\n`);
writeFileSync(`${page}/licences.txt`, `The page contains these works by others.\n\n${licences.join("\n\n")}`);

// A fingerprint of everything that the page is built from. `tests/page.rs` makes the same.
const sources = ["build.mjs", "package-lock.json", ...readdirSync("src").map((name) => `src/${name}`)].sort();
const hash = createHash("sha256");
for (const name of sources) hash.update(`${name}\n`).update(readFileSync(name));
writeFileSync(`${page}/built-from.txt`, `${hash.digest("hex")}\n`);

for (const [name, { bytes }] of Object.entries(result.metafile.outputs)) console.log(`${name}: ${bytes} bytes`);
