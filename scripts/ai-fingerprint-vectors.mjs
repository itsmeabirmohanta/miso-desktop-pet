// Prints AI fingerprint test vectors computed with the Electron build's own
// normalizeBaseUrl and the configFingerprint algorithm from src/main/index.ts.
// Usage: node scripts/ai-fingerprint-vectors.mjs > src-tauri/tests/fingerprint-vectors.json
import { createHash } from "node:crypto";
import { normalizeBaseUrl } from "../src/shared/ai.ts";

// Same body as configFingerprint() in src/main/index.ts.
function configFingerprint(config, key) {
  try {
    if (!config.model || (config.keyRequired && !key)) return "";
    return createHash("sha256")
      .update(
        JSON.stringify({
          provider: config.provider,
          model: config.model,
          baseUrl: normalizeBaseUrl(config.baseUrl),
          keyRequired: config.keyRequired,
          key: key ?? "",
        }),
      )
      .digest("hex");
  } catch {
    return "";
  }
}
const cases = [
  [
    "anthropic",
    "claude-sonnet-4-6",
    "https://api.anthropic.com/v1",
    true,
    "sk-ant-synthetic",
  ],
  [
    "openai",
    "gpt-5-mini",
    "https://API.OpenAI.com/v1/",
    true,
    "sk-proj-synthetic",
  ],
  [
    "gemini",
    "gemini-2.5-flash",
    "https://generativelanguage.googleapis.com/v1beta",
    true,
    "AIzaSynthetic",
  ],
  ["ollama", "llama3.2", "http://localhost:11434/v1", false, null],
  [
    "compatible",
    "my-model",
    "https://example.com:443/api/v1",
    true,
    "k\u00e9y-\u2028",
  ],
  ["openai", "", "https://api.openai.com/v1", true, "sk-x"],
  ["openai", "gpt-5", "https://api.openai.com/v1", true, null],
  ["compatible", "m", "http://example.com/v1", false, null],
];
const vectors = cases.map(([provider, model, baseUrl, keyRequired, key]) => ({
  provider,
  model,
  baseUrl,
  keyRequired,
  key,
  fingerprint: configFingerprint(
    { provider, model, baseUrl, keyRequired },
    key ?? undefined,
  ),
}));
console.log(JSON.stringify(vectors, null, 2));
