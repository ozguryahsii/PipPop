// Talks to the App Store Connect API for .github/workflows/appstore.yml.
//   node scripts/appstore.mjs check   reads the state of the app, changes nothing
//
// Needs APPLE_API_KEY (key id), APPLE_API_ISSUER and APPLE_API_KEY_P8 (the
// key itself) in the environment. The repository's logs are public: print
// nothing about the account, its people or its other apps.
import { sign, createPrivateKey } from "node:crypto";
import { appendFileSync } from "node:fs";

const BUNDLE = "app.pippop.messenger";
const env = (name) => {
  const v = (process.env[name] || "").trim();
  if (!v) fail(`${name} is missing (Settings → Secrets and variables → Actions)`);
  return v;
};
function fail(text) {
  console.log(`::error::${text}`);
  process.exit(1);
}
const note = (text) => console.log(`::notice::${text}`);

function token() {
  const b64 = (o) => Buffer.from(JSON.stringify(o)).toString("base64url");
  const now = Math.floor(Date.now() / 1000);
  const body = b64({ alg: "ES256", kid: env("APPLE_API_KEY"), typ: "JWT" }) + "." +
    b64({ iss: env("APPLE_API_ISSUER"), iat: now, exp: now + 600, aud: "appstoreconnect-v1" });
  let key;
  try { key = createPrivateKey(env("APPLE_API_KEY_P8")); }
  catch { fail("APPLE_API_KEY_P8 is not a .p8 key: paste the whole file, BEGIN and END lines included"); }
  return body + "." + sign("sha256", Buffer.from(body), { key, dsaEncoding: "ieee-p1363" }).toString("base64url");
}

async function api(path) {
  const r = await fetch("https://api.appstoreconnect.apple.com" + path, { headers: { authorization: "Bearer " + token() } });
  const j = await r.json().catch(() => ({}));
  if (!r.ok) fail(`Apple answered ${r.status} to ${path.split("?")[0]}: ${(j.errors || []).map((e) => e.title).join("; ")}`);
  return j;
}

async function check() {
  const ids = await api(`/v1/bundleIds?filter[identifier]=${BUNDLE}&limit=200`);
  const id = ids.data.find((x) => x.attributes.identifier === BUNDLE);
  if (!id) fail(`${BUNDLE} is not registered in this team`);
  const team = id.attributes.seedId;
  console.log(`::add-mask::${team}`);
  if (process.env.GITHUB_OUTPUT) appendFileSync(process.env.GITHUB_OUTPUT, `team=${team}\n`);

  const app = (await api(`/v1/apps?filter[bundleId]=${BUNDLE}`)).data.find((x) => x.attributes.bundleId === BUNDLE);
  if (!app) fail(`No app with ${BUNDLE} in App Store Connect`);
  note(`The key works. App: ${app.attributes.name}, main language ${app.attributes.primaryLocale}`);
  const versions = await api(`/v1/apps/${app.id}/appStoreVersions?limit=10`);
  note("Store versions: " + (versions.data.map((v) => `${v.attributes.versionString} ${v.attributes.appVersionState || v.attributes.appStoreState}`).join(", ") || "none"));
  const builds = await api(`/v1/builds?filter[app]=${app.id}&sort=-uploadedDate&limit=5`);
  note("Newest builds: " + (builds.data.map((b) => `${b.attributes.version} ${b.attributes.processingState}`).join(", ") || "none"));
}

if (process.argv[2] === "check") await check();
else fail("usage: appstore.mjs check");
