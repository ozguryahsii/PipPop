// Talks to the App Store Connect API for .github/workflows/appstore.yml.
//   node scripts/appstore.mjs check   reads the state of the app, changes nothing
//   node scripts/appstore.mjs fill    fills the store page from docs/appstore/listing.json
//   node scripts/appstore.mjs testers gives the newest build to the TestFlight groups
//   node scripts/appstore.mjs submit  hands the page and its build to App Review
// Only "submit" sends the app for review, and only when the owner said so.
//
// Needs APPLE_API_KEY (key id), APPLE_API_ISSUER and APPLE_API_KEY_P8 (the
// key itself) in the environment. The repository's logs are public: print
// nothing about the account, its people or its other apps.
import { sign, createPrivateKey } from "node:crypto";
import { appendFileSync, readFileSync, readdirSync } from "node:fs";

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

async function send(method, path, body) {
  const r = await fetch("https://api.appstoreconnect.apple.com" + path, {
    method,
    headers: { authorization: "Bearer " + token(), ...(body && { "content-type": "application/json" }) },
    body: body && JSON.stringify(body),
  });
  const j = await r.json().catch(() => ({}));
  if (!r.ok) {
    const why = (j.errors || []).map((e) => `${e.title} ${e.source?.pointer || ""}` +
      Object.values(e.meta?.associatedErrors || {}).flat().map((x) => ` [${x.code}: ${x.detail || x.title}]`).join("")).join("; ");
    throw new Error(`Apple answered ${r.status} to ${method} ${path.split("?")[0].replace(/\/[0-9a-zA-Z=_-]{10,}(?=\/|$)/g, (m) => /\d/.test(m) ? "/…" : m)}: ${why}`);
  }
  return j;
}
const api = (path) => send("GET", path);
async function all(path) {
  const out = [];
  for (let p = path; p; ) {
    const j = await api(p);
    out.push(...j.data);
    p = j.links?.next ? j.links.next.replace("https://api.appstoreconnect.apple.com", "") : null;
  }
  return out;
}
const patch = (type, id, attributes, relationships) => send("PATCH", `/v1/${type}/${id}`, { data: { type, id, attributes, relationships } });
const post = (type, attributes, relationships) => send("POST", `/v1/${type}`, { data: { type, attributes, relationships } });
const one = (type, id) => ({ data: { type, id } });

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
  const draft = versions.data[0];
  if (draft) {
    const b = (await api(`/v1/appStoreVersions/${draft.id}/build`).catch(() => ({}))).data;
    note(`Build on the page: ${b ? `${b.attributes.version}, encryption ${b.attributes.usesNonExemptEncryption === null ? "not answered" : "answered"}` : "none"}`);
    for (const l of (await api(`/v1/appStoreVersions/${draft.id}/appStoreVersionLocalizations`)).data) {
      const shots = (await api(`/v1/appStoreVersionLocalizations/${l.id}/placements?filter[placementType]=APP_SCREENSHOT`)).data;
      note(`Page ${l.attributes.locale}: description ${(l.attributes.description || "").length} characters, ${shots.length} screenshots`);
    }
    const review = (await api(`/v1/appStoreVersions/${draft.id}/appStoreReviewDetail`).catch(() => ({}))).data?.attributes || {};
    note(`Copyright ${draft.attributes.copyright ? "set" : "MISSING"}, contact ${review.contactEmail && review.contactPhone ? "set" : "MISSING"}, notes ${(review.notes || "").length} characters`);
  }
  for (const i of (await api(`/v1/apps/${app.id}/appInfos`)).data) {
    const d = (await api(`/v1/appInfos/${i.id}/ageRatingDeclaration`)).data.attributes;
    note(`Age rating ${i.attributes.appStoreAgeRating}: ` + Object.entries(d).filter(([, v]) => v !== false && v !== "NONE").map(([k, v]) => `${k}=${v}`).join(", "));
  }
  note("Newest builds: " + (builds.data.map((b) => `${b.attributes.version} ${b.attributes.processingState}`).join(", ") || "none"));
}


async function fill() {
  const dir = new URL("../docs/appstore/", import.meta.url);
  const L = JSON.parse(readFileSync(new URL("listing.json", dir), "utf8"));
  const text = (lines) => lines.join("\n");
  let bad = 0;
  const step = async (name, fn) => {
    try { const more = await fn(); note(`${name}: ok${more ? ` (${more})` : ""}`); }
    catch (e) { bad++; console.log(`::error::${name}: ${e.message}`); }
  };

  const app = (await api(`/v1/apps?filter[bundleId]=${BUNDLE}`)).data.find((x) => x.attributes.bundleId === BUNDLE);
  if (!app) fail(`No app with ${BUNDLE} in App Store Connect`);
  // Only a page that has not been sent to Apple is touched.
  const editable = ["PREPARE_FOR_SUBMISSION", "DEVELOPER_REJECTED", "REJECTED", "METADATA_REJECTED", "INVALID_BINARY"];
  const state = (x) => x.attributes.appVersionState || x.attributes.appStoreState || x.attributes.state;
  const version = (await api(`/v1/apps/${app.id}/appStoreVersions?limit=10`)).data.find((v) => editable.includes(state(v)));
  if (!version) fail("There is no store version that can be edited");
  const info = (await api(`/v1/apps/${app.id}/appInfos`)).data.find((x) => editable.includes(state(x)));
  if (!info) fail("There is no app information that can be edited");

  // The owner asked to reuse the contact details and copyright line of their
  // other apps. They go from Apple to Apple and are never printed.
  let contact, copyright;
  await step("Contact details from another app", async () => {
    for (const other of await all("/v1/apps?limit=50")) {
      if (other.id === app.id) continue;
      for (const v of (await api(`/v1/apps/${other.id}/appStoreVersions?limit=5`)).data) {
        copyright ||= v.attributes.copyright;
        const d = (await api(`/v1/appStoreVersions/${v.id}/appStoreReviewDetail`).catch(() => ({}))).data?.attributes;
        if (d?.contactEmail && d.contactPhone && d.contactFirstName && d.contactLastName) contact ||= d;
        if (contact && copyright) return;
      }
    }
    if (!contact) throw new Error("no other app has them; fill them by hand");
    if (!copyright) return "no copyright line found";
  });

  await step(`Version ${L.version}, released by hand`, () =>
    patch("appStoreVersions", version.id, { versionString: L.version, releaseType: "MANUAL", ...(copyright && { copyright }) }).then(() => {}));
  await step("Categories", () => patch("appInfos", info.id, undefined, {
    primaryCategory: one("appCategories", L.categories[0]),
    secondaryCategory: one("appCategories", L.categories[1]),
  }).then(() => {}));
  await step("Content rights", () => patch("apps", app.id, { contentRightsDeclaration: "DOES_NOT_USE_THIRD_PARTY_CONTENT" }).then(() => {}));
  await step("Age rating", async () => {
    const d = (await api(`/v1/appInfos/${info.id}/ageRatingDeclaration`)).data;
    await patch("ageRatingDeclarations", d.id, L.ageRating);
    return (await api(`/v1/appInfos/${info.id}`)).data.attributes.appStoreAgeRating || "";
  });

  const infoLocs = await all(`/v1/appInfos/${info.id}/appInfoLocalizations`);
  const verLocs = await all(`/v1/appStoreVersions/${version.id}/appStoreVersionLocalizations`);
  for (const [locale, t] of Object.entries(L.locales)) {
    await step(`${locale}: subtitle and privacy policy`, async () => {
      const a = { ...(t.name && { name: t.name }), subtitle: t.subtitle, privacyPolicyUrl: L.privacyPolicyUrl };
      const have = infoLocs.find((x) => x.attributes.locale === locale);
      if (have) await patch("appInfoLocalizations", have.id, a);
      else await post("appInfoLocalizations", { locale, name: t.name || app.attributes.name, ...a }, { appInfo: one("appInfos", info.id) });
    });
    await step(`${locale}: description`, async () => {
      const a = { description: text(t.description), keywords: t.keywords, promotionalText: t.promotionalText, supportUrl: L.supportUrl, marketingUrl: L.marketingUrl };
      let have = (await all(`/v1/appStoreVersions/${version.id}/appStoreVersionLocalizations`)).find((x) => x.attributes.locale === locale);
      if (have) await patch("appStoreVersionLocalizations", have.id, a);
      else {
        have = (await post("appStoreVersionLocalizations", { locale, ...a }, { appStoreVersion: one("appStoreVersions", version.id) })).data;
        verLocs.push(have);
      }
    });
  }

  await step("Review notes", async () => {
    const a = { notes: text(L.reviewNotes), demoAccountRequired: false };
    if (contact) for (const k of ["contactFirstName", "contactLastName", "contactPhone", "contactEmail"]) a[k] = contact[k];
    const have = (await api(`/v1/appStoreVersions/${version.id}/appStoreReviewDetail`).catch(() => ({}))).data;
    if (have) await patch("appStoreReviewDetails", have.id, a);
    else await post("appStoreReviewDetails", a, { appStoreVersion: one("appStoreVersions", version.id) });
  });

  await step("Screenshots", async () => {
    const loc = verLocs.find((x) => x.attributes.locale === app.attributes.primaryLocale);
    if (!loc) throw new Error("no page in the main language");
    const group = "IPHONE_DYNAMIC_ISLAND_LARGE_PROFILE";
    const placed = await all(`/v1/appStoreVersionLocalizations/${loc.id}/placements?filter[placementType]=APP_SCREENSHOT`);
    if (placed.length) return `${placed.length} already there, left alone`;
    const library = (await api(`/v1/apps/${app.id}/assetLibrary`)).data.id;
    const files = readdirSync(new URL("screenshots/", dir)).filter((f) => f.endsWith(".png")).sort();
    for (const f of files) {
      const bytes = readFileSync(new URL("screenshots/" + f, dir));
      const img = (await post("appAssetLibraryImages", { fileName: f, fileSize: bytes.length, category: "APP_SCREENSHOTS_AND_PREVIEWS" }, { assetLibrary: one("appAssetLibraries", library) })).data;
      for (const op of img.attributes.uploadOperations) {
        const r = await fetch(op.url, { method: op.method, headers: Object.fromEntries((op.requestHeaders || []).map((h) => [h.name, h.value])), body: bytes.subarray(op.offset, op.offset + op.length) });
        if (!r.ok) throw new Error(`upload of ${f} answered ${r.status}`);
      }
      await patch("appAssetLibraryImages", img.id, { uploaded: true });
      for (let i = 0; ; i++) {
        const st = (await api(`/v1/appAssetLibraryImages/${img.id}`)).data.attributes.state;
        if (st === "PREPARE_FOR_SUBMISSION") break;
        if (st === "FAILED" || i > 40) throw new Error(`${f} is ${st}`);
        await new Promise((ok) => setTimeout(ok, 3000));
      }
      await post("appAssetLibraryPlacements", { placementType: "APP_SCREENSHOT", placementGroup: group }, { image: one("appAssetLibraryImages", img.id), appStoreVersionLocalization: one("appStoreVersionLocalizations", loc.id) });
    }
    return `${files.length} uploaded`;
  });

  await step("Free", async () => {
    const points = await all(`/v1/apps/${app.id}/appPricePoints?filter[territory]=USA&limit=200`);
    const free = points.find((p) => Number(p.attributes.customerPrice) === 0);
    if (!free) throw new Error("no free price point");
    await send("POST", "/v1/appPriceSchedules", {
      data: { type: "appPriceSchedules", relationships: { app: one("apps", app.id), baseTerritory: one("territories", "USA"), manualPrices: { data: [{ type: "appPrices", id: "${p0}" }] } } },
      included: [{ type: "appPrices", id: "${p0}", attributes: { startDate: null, endDate: null }, relationships: { appPricePoint: one("appPricePoints", free.id) } }],
    });
  });
  await step("Countries", async () => {
    const have = (await api(`/v1/apps/${app.id}/appAvailabilityV2`).catch(() => ({}))).data;
    if (have) return leaveCountries(app, L.excludedTerritories);
    const territories = await all("/v1/territories?limit=200");
    const items = territories.map((t, i) => ({ type: "territoryAvailabilities", id: `\${t${i}}`, attributes: { available: !L.excludedTerritories.includes(t.id) }, relationships: { territory: one("territories", t.id) } }));
    await send("POST", "/v2/appAvailabilities", {
      data: { type: "appAvailabilities", attributes: { availableInNewTerritories: true }, relationships: { app: one("apps", app.id), territoryAvailabilities: { data: items.map(({ type, id }) => ({ type, id })) } } },
      included: items,
    });
    return `${items.filter((x) => x.attributes.available).length} of ${items.length}`;
  });

  // The owner answers Apple's encryption question once per version; the same
  // answer is given for its next builds. A first answer is never made up.
  await step("Encryption answer", async () => {
    const builds = (await api(`/v1/builds?filter[app]=${app.id}&filter[preReleaseVersion.version]=${L.version}&sort=-uploadedDate&limit=20`)).data;
    const answer = (b) => b.attributes.usesNonExemptEncryption;
    const [b, ...older] = builds;
    if (!b) throw new Error("no build");
    if (b.attributes.processingState !== "VALID") throw new Error(`build ${b.attributes.version} is ${b.attributes.processingState}`);
    if (typeof answer(b) === "boolean") return "already answered";
    const last = older.find((x) => typeof answer(x) === "boolean");
    if (!last) throw new Error("no earlier build has an answer to repeat");
    const declaration = answer(last) ? (await api(`/v1/builds/${last.id}/appEncryptionDeclaration`)).data : null;
    if (answer(last) && !declaration) throw new Error("the earlier build has no declaration to repeat");
    await patch("builds", b.id, { usesNonExemptEncryption: answer(last) }, declaration ? { appEncryptionDeclaration: one("appEncryptionDeclarations", declaration.id) } : undefined);
    return `same as build ${last.attributes.version}`;
  });
  await step("Newest build on the page", async () => {
    const b = (await api(`/v1/builds?filter[app]=${app.id}&filter[preReleaseVersion.version]=${L.version}&sort=-uploadedDate&limit=1`)).data[0];
    if (!b) throw new Error("no build");
    if (b.attributes.processingState !== "VALID") throw new Error(`build ${b.attributes.version} is ${b.attributes.processingState}`);
    await send("PATCH", `/v1/appStoreVersions/${version.id}/relationships/build`, one("builds", b.id));
    return b.attributes.version;
  });
  if (bad) process.exit(1);
}

// Gives the newest build to the TestFlight groups that have an earlier build
// of the same version: the ones the owner chose. Group names stay unprinted.
async function testers() {
  const app = (await api(`/v1/apps?filter[bundleId]=${BUNDLE}`)).data.find((x) => x.attributes.bundleId === BUNDLE);
  if (!app) fail(`No app with ${BUNDLE} in App Store Connect`);
  const [b, ...older] = (await api(`/v1/builds?filter[app]=${app.id}&sort=-uploadedDate&limit=10`)).data;
  if (b?.attributes.processingState !== "VALID") fail("the newest build is not ready");
  let given = 0;
  for (const g of await all(`/v1/apps/${app.id}/betaGroups`)) {
    const kind = g.attributes.isInternalGroup ? "team group" : "friends group";
    const has = (await all(`/v1/betaGroups/${g.id}/relationships/builds?limit=200`)).map((x) => x.id);
    if (g.attributes.hasAccessToAllBuilds || has.includes(b.id)) { given++; note(`${kind}: already has build ${b.attributes.version}`); continue; }
    const before = older.find((x) => has.includes(x.id));
    if (!before) { note(`${kind}: has no earlier build, left alone`); continue; }
    await send("POST", `/v1/betaGroups/${g.id}/relationships/builds`, { data: [{ type: "builds", id: b.id }] });
    given++;
    note(`${kind}: had ${before.attributes.version}, now has ${b.attributes.version}`);
  }
  const detail = async () => (await api(`/v1/builds/${b.id}/buildBetaDetail`)).data.attributes;
  // Friends outside the team: Apple wants each build handed in, and lets
  // later builds of a version it has already seen through at once.
  if ((await detail()).externalBuildState === "READY_FOR_BETA_SUBMISSION") await post("betaAppReviewSubmissions", undefined, { build: one("builds", b.id) });
  const d = await detail();
  note(`TestFlight: team ${d.internalBuildState}, friends ${d.externalBuildState}`);
  if (!given) fail("no TestFlight group got the build");
}

// Takes the app out of the listed countries where it is still offered.
async function leaveCountries(app, excluded) {
  const av = (await api(`/v1/apps/${app.id}/appAvailabilityV2`)).data;
  const read = () => all(`/v2/appAvailabilities/${av.id}/territoryAvailabilities?include=territory&limit=200`);
  const country = (x) => x.relationships.territory.data.id;
  for (const x of await read())
    if (excluded.includes(country(x)) && x.attributes.available) await patch("territoryAvailabilities", x.id, { available: false });
  const open = (await read()).filter((x) => x.attributes.available).map(country);
  if (open.some((c) => excluded.includes(c))) throw new Error("a country that was to be left is still on");
  return `${open.length} countries, without ${excluded.join(", ")}`;
}

// Hands the prepared version to App Review. Release stays by hand.
async function submit() {
  const { version: wanted, excludedTerritories } = JSON.parse(readFileSync(new URL("../docs/appstore/listing.json", import.meta.url), "utf8"));
  const app = (await api(`/v1/apps?filter[bundleId]=${BUNDLE}`)).data.find((x) => x.attributes.bundleId === BUNDLE);
  if (!app) fail(`No app with ${BUNDLE} in App Store Connect`);
  const v = (await api(`/v1/apps/${app.id}/appStoreVersions?limit=10`)).data.find((x) => x.attributes.versionString === wanted);
  if (!v) fail(`no store version ${wanted}`);
  if (v.attributes.releaseType !== "MANUAL") fail("the version would be released by itself");
  const newest = (await api(`/v1/builds?filter[app]=${app.id}&sort=-uploadedDate&limit=1`)).data[0];
  const b = (await api(`/v1/appStoreVersions/${v.id}/build`)).data;
  if (!b || b.id !== newest.id) fail("the page does not have the newest build");
  note(await leaveCountries(app, excludedTerritories));
  const subs = await all(`/v1/reviewSubmissions?filter[app]=${app.id}&filter[platform]=IOS`);
  if (subs.some((x) => ["WAITING_FOR_REVIEW", "IN_REVIEW"].includes(x.attributes.state))) fail("already with Apple");
  const sub = subs.find((x) => x.attributes.state === "READY_FOR_REVIEW") || (await post("reviewSubmissions", { platform: "IOS" }, { app: one("apps", app.id) })).data;
  const items = await all(`/v1/reviewSubmissions/${sub.id}/items`);
  if (!items.length) await post("reviewSubmissionItems", undefined, { reviewSubmission: one("reviewSubmissions", sub.id), appStoreVersion: one("appStoreVersions", v.id) });
  await patch("reviewSubmissions", sub.id, { submitted: true });
  note(`Handed in ${wanted}, build ${b.attributes.version}: ${(await api(`/v1/reviewSubmissions/${sub.id}`)).data.attributes.state}`);
}

const action = { check, fill, testers, submit }[process.argv[2]];
if (!action) fail("usage: appstore.mjs check | fill | testers | submit");
try { await action(); } catch (e) { fail(e.message); }
