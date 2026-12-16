// Code signing changes the installer's bytes after electron-builder wrote
// latest.yml and the blockmap. Rebuild both from the signed installer, the
// same way electron-builder does, so installed copies accept the download.
import { readFile, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { join } from "node:path";
import assert from "node:assert/strict";
const require = createRequire(import.meta.url);
const {
  buildBlockMap,
} = require("app-builder-lib/out/targets/blockmap/blockmap");
const releaseDir = process.env.MISO_RELEASE_DIR || "release";
const installer = "MISO-Setup.exe";
const { version } = JSON.parse(await readFile("package.json", "utf8"));
const tauri = process.argv.includes("--tauri");
assert.match(
  version,
  /^\d+\.\d+\.\d+$/,
  "A stable release version is required",
);
let releaseDate = new Date().toISOString();
if (!tauri) {
  const previous = await readFile(join(releaseDir, "latest.yml"), "utf8");
  assert.match(
    previous,
    new RegExp(`^version: ${version.replaceAll(".", "\\.")}$`, "m"),
    "latest.yml belongs to a different version",
  );
  releaseDate = previous.match(/^releaseDate: '([^']+)'$/m)?.[1] ?? releaseDate;
}
const file = join(releaseDir, installer);
if (tauri) {
  const signature = (await readFile(`${file}.sig`, "utf8")).trim();
  const signatureLines = Buffer.from(signature, "base64")
    .toString("utf8")
    .split(/\r?\n/);
  const publicKeyLines = Buffer.from(
    process.env.MISO_UPDATER_PUBLIC_KEY?.trim() ?? "",
    "base64",
  )
    .toString("utf8")
    .split(/\r?\n/);
  const publicKey = Buffer.from(publicKeyLines[1] ?? "", "base64");
  const signed = Buffer.from(signatureLines[1] ?? "", "base64");
  assert.equal(publicKey.length, 42, "Invalid MISO_UPDATER_PUBLIC_KEY");
  assert.equal(signed.length, 74, "Invalid Tauri signature");
  assert.deepEqual(
    signed.subarray(2, 10),
    publicKey.subarray(2, 10),
    "The installer signature key ID does not match the embedded Tauri public key",
  );
  assert.ok(
    signatureLines.some(
      (line) =>
        line.startsWith("trusted comment: ") &&
        line.split("\t").includes(`version:${version}`),
    ),
    "Tauri signature must be bound to this release version",
  );
  const update = {
    version,
    pub_date: releaseDate,
    platforms: {
      "windows-x86_64": {
        signature,
        url: `https://github.com/itsmeabirmohanta/miso-desktop-pet/releases/download/v${version}/${installer}`,
      },
    },
  };
  await writeFile(
    join(releaseDir, "latest.json"),
    `${JSON.stringify(update, null, 2)}\n`,
  );
}
const { size, sha512 } = await buildBlockMap(file, "gzip", `${file}.blockmap`);
await writeFile(
  join(releaseDir, "latest.yml"),
  [
    `version: ${version}`,
    "files:",
    `  - url: ${installer}`,
    `    sha512: ${sha512}`,
    `    size: ${size}`,
    `path: ${installer}`,
    `sha512: ${sha512}`,
    `releaseDate: '${releaseDate}'`,
    "",
  ].join("\n"),
);
console.log(`Update manifest refreshed for ${installer} ${version}.`);
