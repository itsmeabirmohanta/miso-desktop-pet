// Writes a synthetic MISO Electron profile (Local State + butler.json) encrypted
// with Electron safeStorage, for the Rust vault-migration tests. Synthetic data
// only. The output is bound to the current Windows user by DPAPI; never commit it.
// Usage: node scripts/make-synthetic-vault.mjs <empty-output-dir>
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createRequire } from "node:module";

const out = process.argv[2] && resolve(process.argv[2]);
if (!out) {
  console.error(
    "Usage: node scripts/make-synthetic-vault.mjs <empty-output-dir>",
  );
  process.exit(2);
}
if (existsSync(out) && readdirSync(out).length) {
  console.error(`Refusing to write into non-empty directory: ${out}`);
  process.exit(2);
}
mkdirSync(out, { recursive: true });
// Every Settings field (src/shared/types.ts) holds a non-default value of the
// type patchSchema allows, so migration is checked field by field.
const account = (id, n) => ({
  id,
  email: `${id}@example.com`,
  petCalendars: {
    task: `acct:${id}:task-${n}`,
    date: `acct:${id}:date-${n}`,
    reminder: `acct:${id}:reminder-${n}`,
  },
});
const expected = {
  settings: {
    googleClientId: "synthetic-client.apps.googleusercontent.com",
    model: "synthetic-model",
    selectedCalendars: ["acct:synthetic:primary", "acct:second:team"],
    petCalendars: account("synthetic", 1).petCalendars,
    aiProvider: "openai",
    aiBaseUrl: "https://api.openai.com/v1",
    aiKeyRequired: false,
    aiValidationFingerprint: "0".repeat(64),
    aiEnabled: true,
    assistantMode: "manual",
    onboardingCompleted: true,
    accounts: [account("synthetic", 1), account("second", 2)],
    defaultAccountId: "synthetic",
    hotkey: "Ctrl+Shift+M",
    meetingLead: 15,
    pollMinutes: 5,
    sound: true,
    startAtLogin: true,
    skin: "midnight",
    quietStart: "22:00",
    quietEnd: "07:30",
    paused: true,
    position: { x: 1200.5, y: 640.25 },
  },
  secrets: {
    "googleRefreshToken:synthetic": "synthetic-refresh-token",
    "googleRefreshToken:second": "second-refresh-token",
    googleClientSecret: "synthetic-client-secret",
    "ai:openai:https://api.openai.com/v1": "sk-synthetic",
    anthropicKey: "sk-ant-synthetic",
  },
  cache: [
    {
      id: "evt1",
      calendarId: "acct:synthetic:task-1",
      calendarZone: "Asia/Kolkata",
      defaultOffsets: [10],
      summary: "Synthetic standup",
      description: "dropped by the cache allow-list",
      start: { dateTime: "2026-12-16T10:00:00+05:30" },
      end: { dateTime: "2026-12-16T10:15:00+05:30" },
      status: "confirmed",
      reminders: {
        useDefault: false,
        overrides: [{ method: "popup", minutes: 5 }],
      },
      extendedProperties: {
        private: { petApp: "miso", petCategory: "task", other: "x" },
      },
    },
    {
      id: "evt2",
      calendarId: "acct:second:date-2",
      summary: "Synthetic birthday",
      start: { date: "2026-12-20" },
      end: { date: "2026-12-21" },
      recurrence: ["RRULE:FREQ=YEARLY"],
    },
  ],
  fired: { "evt1:2026-12-15T10:00:00.000Z": 1797325344000 },
};
const main = join(tmpdir(), `miso-synthetic-vault-${process.pid}.cjs`);
writeFileSync(
  main,
  `const { app, safeStorage } = require("electron");
const { writeFileSync } = require("node:fs");
const { join } = require("node:path");
const out = ${JSON.stringify(out)};
app.setPath("userData", out);
app.whenReady().then(() => {
  const enc = (s) => safeStorage.encryptString(s).toString("base64");
  const expected = ${JSON.stringify(expected)};
  const secrets = Object.fromEntries(
    Object.entries(expected.secrets).map(([name, value]) => [name, enc(value)]),
  );
  const data = { ...expected, secrets };
  writeFileSync(join(out, "butler.json"), JSON.stringify({ vault: enc(JSON.stringify(data)) }));
  app.quit();
});
`,
);
const electron = createRequire(import.meta.url)("electron");
const env = { ...process.env };
delete env.ELECTRON_RUN_AS_NODE;
const result = spawnSync(electron, [main], { stdio: "inherit", env });
if (result.status !== 0 || !existsSync(join(out, "Local State"))) {
  console.error("Electron did not write the synthetic profile.");
  process.exit(1);
}
// Plaintext expectation for the Rust tests (synthetic values only).
writeFileSync(join(out, "expected.json"), JSON.stringify(expected, null, 2));
console.log(`Synthetic profile written to ${out}`);
